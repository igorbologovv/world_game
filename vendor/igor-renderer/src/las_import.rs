//! Offline conversion of color LAS scans to Colibri's existing packed cache.
pub mod albedo;

use crate::dense_points::{Cloud, Point};
use glam::{DVec3, Vec3};
use std::collections::{hash_map::DefaultHasher, VecDeque};
use std::error::Error;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

const LOD0: usize = 60_000_000;
const PAGE_POINTS: usize = 8_388_608;
const PAGE_BLOCKS: usize = 65_535;
const TILE: f32 = 0.24;
const MICRO: usize = 8;
const CELL: f32 = TILE / MICRO as f32;
const CELL_COUNT: usize = MICRO * MICRO * MICRO;
const FID_MAGIC: &[u8; 8] = b"IGLAS001";
const FID_HEADER: u64 = 64;
const FID_RECORD: u64 = 20;
type Result<T> = std::result::Result<T, Box<dyn Error>>;

struct Las {
    count: usize,
    record_size: usize,
    data_start: u64,
    format: u8,
    rgb_start: usize,
    scale: DVec3,
    offset: DVec3,
    lo: DVec3,
    hi: DVec3,
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap())
}
fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}

impl Las {
    fn open(path: &Path) -> Result<(Self, BufReader<File>)> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        let mut reader = BufReader::with_capacity(2 * 1024 * 1024, file);
        let mut h = [0; 375];
        reader.read_exact(&mut h[..227])?;
        if &h[..4] != b"LASF" || h[24] != 1 || !(2..=4).contains(&h[25]) {
            return Err("expected an uncompressed LAS 1.2–1.4 file".into());
        }
        let header_size = u16_at(&h, 94) as usize;
        let version = h[25];
        let min_header = match version {
            2 => 227,
            3 => 235,
            _ => 375,
        };
        if header_size < min_header {
            return Err("truncated LAS header".into());
        }
        if version == 4 {
            reader.read_exact(&mut h[227..])?;
        }
        let format = h[104];
        let (rgb_start, min_record) = match format {
            2 => (20, 26),
            3 => (28, 34),
            5 => (28, 63),
            7 => (30, 36),
            8 => (30, 38),
            10 => (30, 67),
            _ => {
                return Err(
                    "expected uncompressed LAS color point format 2, 3, 5, 7, 8 or 10".into(),
                )
            }
        };
        if (format >= 7 && version < 4) || (format == 5 && version < 3) {
            return Err("LAS point format is incompatible with its header version".into());
        }
        let record_size = u16_at(&h, 105) as usize;
        let data_start = u32_at(&h, 96) as u64;
        let extended = if version == 4 { u64_at(&h, 247) } else { 0 };
        let count = if extended > 0 {
            extended
        } else {
            u32_at(&h, 107) as u64
        };
        if count == 0
            || count > LOD0 as u64
            || record_size < min_record
            || data_start < header_size as u64
            || data_start + count * record_size as u64 > size
        {
            return Err("LAS point count or record layout is invalid for this 60M importer".into());
        }
        let get = |i| f64::from_bits(u64_at(&h, i));
        let scale = DVec3::new(get(131), get(139), get(147));
        let offset = DVec3::new(get(155), get(163), get(171));
        let hi = DVec3::new(get(179), get(195), get(211));
        let lo = DVec3::new(get(187), get(203), get(219));
        if !scale.is_finite()
            || scale.min_element() <= 0.0
            || !offset.is_finite()
            || !lo.is_finite()
            || !hi.is_finite()
            || !lo.cmple(hi).all()
        {
            return Err("invalid scale, origin, or bounds in LAS header".into());
        }
        Ok((
            Self {
                count: count as usize,
                record_size,
                data_start,
                format,
                rgb_start,
                scale,
                offset,
                lo,
                hi,
            },
            reader,
        ))
    }

    fn keep(&self, record: &[u8]) -> bool {
        let class = if self.format < 6 {
            if record[15] & 128 != 0 {
                return false;
            }
            record[15] & 31
        } else {
            if record[15] & 4 != 0 {
                return false;
            }
            record[16]
        };
        // Created/unclassified and low/medium/high vegetation.
        matches!(class, 0..=1 | 3..=5)
    }

    fn local(&self, p: Sample) -> Vec3 {
        (DVec3::from_array(p.xyz.map(f64::from)) * self.scale + (self.offset - self.lo)).as_vec3()
    }
}

#[derive(Clone, Copy)]
struct Sample {
    xyz: [i32; 3],
    rgb: [u16; 3],
    normal: u16,
}

struct Tile {
    xyz: [usize; 3],
    points: Vec<Sample>,
    links: Vec<Link>,
    capacity: usize,
    estimated: usize,
    extras: usize,
}

#[derive(Clone, Copy)]
struct Link {
    from: u32,
    to: u32,
    capacity: u8,
}

fn index([x, y, z]: [usize; 3], [nx, ny, _]: [usize; 3]) -> usize {
    x + nx * (y + ny * z)
}
fn coords(i: usize, [nx, ny, _]: [usize; 3]) -> [usize; 3] {
    [i % nx, (i / nx) % ny, i / (nx * ny)]
}

fn neighbors(p: [usize; 3], size: [usize; 3]) -> impl Iterator<Item = [usize; 3]> {
    let [rx, ry, rz] =
        std::array::from_fn(|i| p[i].saturating_sub(1)..=(p[i] + 1).min(size[i] - 1));
    rz.flat_map(move |z| {
        let rx = rx.clone();
        ry.clone()
            .flat_map(move |y| rx.clone().map(move |x| [x, y, z]))
    })
}

fn read_tiles(las: &Las, mut reader: BufReader<File>) -> Result<(Vec<Tile>, usize, usize)> {
    let extent = las.hi - las.lo;
    let dims = (extent / f64::from(TILE))
        .floor()
        .to_array()
        .map(|n| (n as usize).saturating_add(1));
    let len = dims
        .into_iter()
        .try_fold(1usize, usize::checked_mul)
        .filter(|&n| n <= 8_000_000)
        .ok_or("LAS bounds exceed the spatial index limit")?;
    let mut grid: Vec<Vec<Sample>> = (0..len).map(|_| Vec::new()).collect();
    reader.seek(SeekFrom::Start(las.data_start))?;
    let batch = (2 * 1024 * 1024 / las.record_size).max(1);
    let mut buf = vec![0; batch * las.record_size];
    let mut accepted = 0;
    for start in (0..las.count).step_by(batch) {
        let bytes = &mut buf[..(las.count - start).min(batch) * las.record_size];
        reader.read_exact(bytes)?;
        for rec in bytes.chunks_exact(las.record_size) {
            if !las.keep(rec) {
                continue;
            }
            let point = Sample {
                xyz: std::array::from_fn(|i| u32_at(rec, 4 * i) as i32),
                rgb: std::array::from_fn(|i| u16_at(rec, las.rgb_start + 2 * i)),
                normal: 0,
            };
            let pos = las.local(point);
            if !pos.cmpge(Vec3::splat(-0.002)).all()
                || !pos.cmple(extent.as_vec3() + Vec3::splat(0.002)).all()
            {
                return Err("LAS point falls outside its declared bounds".into());
            }
            let tile = (pos / TILE).as_uvec3().to_array();
            let tile = std::array::from_fn(|i| (tile[i] as usize).min(dims[i] - 1));
            grid[index(tile, dims)].push(point);
            accepted += 1;
        }
    }

    // The survey already isolated the trees. Select the dominant occupied
    // component without a height cut through buttresses or a density cut
    // through sparse foliage.
    let mut labels = vec![0u32; len];
    let mut queue = VecDeque::new();
    let mut next = 0u32;
    let (mut best, mut retained) = (0, 0);
    for seed in 0..len {
        if grid[seed].is_empty() || labels[seed] != 0 {
            continue;
        }
        next += 1;
        labels[seed] = next;
        queue.push_back(seed);
        let mut points = 0;
        while let Some(i) = queue.pop_front() {
            points += grid[i].len();
            for neighbor in neighbors(coords(i, dims), dims) {
                let j = index(neighbor, dims);
                if labels[j] == 0 && !grid[j].is_empty() {
                    labels[j] = next;
                    queue.push_back(j);
                }
            }
        }
        if points > retained {
            (best, retained) = (next, points);
        }
    }
    if retained < 3 {
        return Err("LAS has no usable tree component".into());
    }
    let tiles = grid
        .into_iter()
        .enumerate()
        .filter(|(i, _)| labels[*i] == best)
        .map(|(i, points)| Tile {
            xyz: coords(i, dims),
            points,
            links: Vec::new(),
            capacity: 0,
            estimated: 0,
            extras: 0,
        })
        .collect();
    Ok((tiles, las.count - accepted, accepted - retained))
}

#[derive(Clone, Copy, Default)]
struct Moments {
    n: u32,
    sum: Vec3,
    squares: Vec3,
    cross: Vec3,
}

impl Moments {
    fn add(&mut self, p: Vec3) {
        self.n += 1;
        self.sum += p;
        self.squares += p * p;
        self.cross += Vec3::new(p.x * p.y, p.x * p.z, p.y * p.z);
    }

    fn merge(&mut self, other: Self) {
        self.n += other.n;
        self.sum += other.sum;
        self.squares += other.squares;
        self.cross += other.cross;
    }

    fn plane(self) -> Option<(Vec3, bool)> {
        if self.n < 4 {
            return None;
        }
        let n = self.n as f32;
        let mean = self.sum / n;
        let d = self.squares / n - mean * mean;
        let c = self.cross / n - Vec3::new(mean.x * mean.y, mean.x * mean.z, mean.y * mean.z);
        let mut a = [[d.x, c.x, c.y], [c.x, d.y, c.z], [c.y, c.z, d.z]];
        let mut basis = [Vec3::X, Vec3::Y, Vec3::Z];
        for _ in 0..4 {
            for (p, q) in [(0, 1), (0, 2), (1, 2)] {
                let off = a[p][q];
                if off.abs() < 1e-10 {
                    continue;
                }
                let tau = (a[q][q] - a[p][p]) / (2.0 * off);
                let t = tau.signum() / (tau.abs() + (1.0 + tau * tau).sqrt());
                let cos = (1.0 + t * t).sqrt().recip();
                let sin = t * cos;
                (a[p][p], a[q][q]) = (a[p][p] - t * off, a[q][q] + t * off);
                a[p][q] = 0.0;
                a[q][p] = 0.0;
                let k = 3 - p - q;
                (a[k][p], a[k][q]) = (cos * a[k][p] - sin * a[k][q], sin * a[k][p] + cos * a[k][q]);
                (a[p][k], a[q][k]) = (a[k][p], a[k][q]);
                (basis[p], basis[q]) = (
                    cos * basis[p] - sin * basis[q],
                    sin * basis[p] + cos * basis[q],
                );
            }
        }
        let mut order = [0, 1, 2];
        order.sort_unstable_by(|&i, &j| a[i][i].total_cmp(&a[j][j]));
        let [lo, mid, hi] = order.map(|i| a[i][i].max(0.0));
        if mid < 1e-7 || mid - lo < 0.08 * hi {
            return None;
        }
        Some((basis[order[0]], self.n >= 5 && lo < mid * 0.18))
    }
}

fn orient(n: Vec3, prior: Vec3) -> Vec3 {
    let d = n.dot(prior);
    let axis = if n.z.abs() >= n.x.abs().max(n.y.abs()) {
        n.z
    } else if n.y.abs() >= n.x.abs() {
        n.y
    } else {
        n.x
    };
    if (if d.abs() >= 0.08 { d } else { axis }) < 0.0 {
        -n
    } else {
        n
    }
}

fn oct(n: Vec3) -> u16 {
    let p = n / n.abs().element_sum();
    let (mut x, mut y) = (p.x, p.y);
    if p.z < 0.0 {
        (x, y) = ((1.0 - y.abs()).copysign(x), (1.0 - x.abs()).copysign(y));
    }
    let q = |v: f32| ((v * 0.5 + 0.5) * 255.0).round() as u16;
    q(x) | (q(y) << 8)
}

fn to_colibri(p: Vec3) -> Vec3 {
    Vec3::new(p.x, p.z, -p.y)
}

fn fit_tile(tile: &mut Tile, las: &Las, center: Vec3) {
    let origin = Vec3::from_array(tile.xyz.map(|x| x as f32 * TILE));
    let micro_dims = [MICRO; 3];
    let mut moments = [Moments::default(); CELL_COUNT];
    for point in &mut tile.points {
        let local = las.local(*point) - origin;
        let ijk = (local / CELL)
            .as_uvec3()
            .to_array()
            .map(|x| (x as usize).min(MICRO - 1));
        let cell = index(ijk, micro_dims);
        point.normal = cell as u16;
        moments[cell].add(local);
    }
    tile.points.sort_unstable_by_key(|p| p.normal);
    let mut start = 0;
    for (cell, pts) in moments.iter().enumerate().filter(|(_, c)| c.n != 0) {
        let end = start + pts.n as usize;
        let centroid = origin + pts.sum / pts.n as f32;
        let prior = (Vec3::new(centroid.x - center.x, centroid.y - center.y, 0.0)
            .normalize_or_zero()
            + Vec3::Z * 0.65)
            .normalize();
        let local = pts.plane();
        let estimate = local.filter(|(_, confident)| *confident).or_else(|| {
            let mut broader = Moments::default();
            for ijk in neighbors(coords(cell, micro_dims), micro_dims) {
                broader.merge(moments[index(ijk, micro_dims)]);
            }
            broader.plane().or(local)
        });
        let (normal, confident) = estimate.map_or((prior, false), |(n, c)| (orient(n, prior), c));
        let encoded = oct(to_colibri(normal));
        for p in &mut tile.points[start..end] {
            p.normal = encoded;
        }
        if estimate.is_some() {
            tile.estimated += end - start;
        }
        // Short, measured intervals on the same local plane. A hard
        // perpendicular gate helps keep separate leaf layers and gaps.
        if confident {
            for i in start..end {
                let p = tile.points[i];
                let mut best = None;
                let mut nearest = 0.022f32.powi(2);
                for j in i + 1..end.min(i + 13) {
                    let q = tile.points[j];
                    let raw = std::array::from_fn::<_, 3, _>(|k| {
                        i64::from(q.xyz[k]) - i64::from(p.xyz[k])
                    });
                    let d = (DVec3::from_array(raw.map(|v| v as f64)) * las.scale).as_vec3();
                    let distance = d.length_squared();
                    if distance >= nearest
                        || distance < 0.003f32.powi(2)
                        || normal.dot(d).abs() > 0.0015
                    {
                        continue;
                    }
                    if (0..3).any(|k| p.rgb[k].abs_diff(q.rgb[k]) > 12_288) {
                        continue;
                    }
                    let capacity = raw
                        .iter()
                        .map(|v| v.abs())
                        .max()
                        .unwrap()
                        .saturating_sub(1)
                        .min(8) as u8;
                    if capacity == 0 {
                        continue;
                    }
                    best = Some(Link {
                        from: i as u32,
                        to: j as u32,
                        capacity,
                    });
                    nearest = distance;
                }
                if let Some(link) = best {
                    tile.capacity += usize::from(link.capacity);
                    tile.links.push(link);
                }
            }
        }
        start = end;
    }
}

fn fit_tiles(tiles: &mut [Tile], las: &Las, workers: usize, center: Vec3) {
    thread::scope(|scope| {
        for chunk in tiles.chunks_mut(tiles.len().div_ceil(workers).max(1)) {
            scope.spawn(move || {
                for tile in chunk {
                    fit_tile(tile, las, center);
                }
            });
        }
    });
}

fn quota(prefix: usize, target: usize, capacity: usize) -> usize {
    if capacity == 0 {
        0
    } else {
        (prefix as u64 * target as u64 / capacity as u64) as usize
    }
}

fn subdivide(p: Sample, q: Sample, k: usize, n: usize) -> Sample {
    let t = k as f64 / (n + 1) as f64;
    let lerp = |a: f64, b: f64| (a + (b - a) * t).round();
    Sample {
        xyz: std::array::from_fn(|i| lerp(f64::from(p.xyz[i]), f64::from(q.xyz[i])) as i32),
        rgb: std::array::from_fn(|i| lerp(f64::from(p.rgb[i]), f64::from(q.rgb[i])) as u16),
        normal: p.normal,
    }
}

struct Export {
    lo: Vec3,
    hi: Vec3,
    scale: f32,
    rgb_shift: u32,
}

impl Export {
    fn from_tiles(tiles: &[Tile], las: &Las) -> Result<Self> {
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        let mut max_rgb = 0;
        for &p in tiles.iter().flat_map(|t| &t.points) {
            let q = to_colibri(las.local(p));
            lo = lo.min(q);
            hi = hi.max(q);
            max_rgb = max_rgb.max(p.rgb[0].max(p.rgb[1]).max(p.rgb[2]));
        }
        if lo == hi {
            return Err("zero-size tree component".into());
        }
        let scale = (15.52 / (hi - lo).max_element()).min(1.0);
        if max_rgb == 0 {
            return Err("retained LAS points have no populated RGB channels".into());
        }
        // Some exporters place 8-bit colors in the low bits of the LAS fields.
        let rgb_shift = if max_rgb <= 255 { 0 } else { 8 };
        Ok(Self {
            lo,
            hi,
            scale,
            rgb_shift,
        })
    }

    fn push(&self, bins: &mut [Vec<Point>], las: &Las, p: Sample, center: Vec3) {
        self.push_local(bins, las.local(p), p.rgb, center);
    }

    fn push_local(&self, bins: &mut [Vec<Point>], local: Vec3, color: [u16; 3], center: Vec3) {
        let pos = (to_colibri(local) - self.lo) * self.scale;
        let q = (pos * 4096.0).round().as_uvec3();
        let rgb = color.map(|c| u32::from(c >> self.rgb_shift));
        let point = Point {
            xy: q.x | (q.y << 16),
            z: q.z,
            color: rgb[0] | (rgb[1] << 8) | (rgb[2] << 16),
        };
        let d = point.pos() - center;
        let sector = ((d.z.atan2(d.x).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU
            * 64.0) as usize)
            .min(63);
        let h = ((pos.y * 4.0) as usize).min(63);
        let r = ((d.x.hypot(d.z) * 2.0) as usize).min(31);
        bins[(sector * 64 + h) * 32 + r].push(point);
    }
}

fn write_sample(file: &mut impl Write, p: Sample) -> std::io::Result<()> {
    let mut record = [0; FID_RECORD as usize];
    for i in 0..3 {
        record[i * 4..i * 4 + 4].copy_from_slice(&p.xyz[i].to_le_bytes());
        record[12 + i * 2..14 + i * 2].copy_from_slice(&p.rgb[i].to_le_bytes());
    }
    record[18..20].copy_from_slice(&p.normal.to_le_bytes());
    file.write_all(&record)
}

fn make_cloud(
    mut tiles: Vec<Tile>,
    las: &Las,
    mapping: &Export,
    count: usize,
    file: File,
) -> Result<Cloud> {
    let original: usize = tiles.iter().map(|t| t.points.len()).sum();
    let added = count
        .checked_sub(original)
        .ok_or("cannot retain all returns within LOD0 budget")?;
    let capacity: usize = tiles.iter().map(|t| t.capacity).sum();
    if added > capacity {
        return Err(
            format!("only {capacity} supported insertions for {added} requested points").into(),
        );
    }
    let mut prefix = 0;
    for tile in &mut tiles {
        let previous = quota(prefix, added, capacity);
        prefix += tile.capacity;
        tile.extras = quota(prefix, added, capacity) - previous;
    }

    let mut writer = BufWriter::with_capacity(2 * 1024 * 1024, file);
    writer.write_all(FID_MAGIC)?;
    writer.write_all(&(original as u32).to_le_bytes())?;
    writer.write_all(&(count as u32).to_le_bytes())?;
    for v in las
        .scale
        .to_array()
        .into_iter()
        .chain(las.offset.to_array())
    {
        writer.write_all(&v.to_le_bytes())?;
    }

    let extent = (mapping.hi - mapping.lo) * mapping.scale;
    let center = extent * 0.5;
    let mut bins: Vec<Vec<Point>> = (0..64 * 64 * 32).map(|_| Vec::new()).collect();
    for &p in tiles.iter().flat_map(|tile| &tile.points) {
        write_sample(&mut writer, p)?;
        mapping.push(&mut bins, las, p, center);
    }
    // Companion records after the retained measured returns are generated.
    // Allocate exact, deterministic quotas over verified surface intervals.
    let mut generated = 0;
    for tile in tiles {
        let mut prefix = 0;
        for link in tile.links {
            let before = quota(prefix, tile.extras, tile.capacity);
            prefix += usize::from(link.capacity);
            let n = quota(prefix, tile.extras, tile.capacity) - before;
            for k in 1..=n {
                let p = subdivide(
                    tile.points[link.from as usize],
                    tile.points[link.to as usize],
                    k,
                    n,
                );
                write_sample(&mut writer, p)?;
                mapping.push(&mut bins, las, p, center);
                generated += 1;
            }
        }
    }
    if generated != added {
        return Err("incorrect densification count".into());
    }
    writer.flush()?;
    writer.get_ref().sync_all()?;
    // The source is deposited on a nominal 1 cm grid. Adjust the nominal
    // spacing by the square root of the increase in surface sample density.
    let spacing = 0.01 * mapping.scale * (original as f32 / count as f32).sqrt();
    Ok(Cloud {
        bins,
        count,
        center,
        height: extent.y,
        spacing,
    })
}

fn cache_key(input: &Path) -> Result<u64> {
    let mut hash = DefaultHasher::new();
    (
        LOD0,
        PAGE_POINTS,
        PAGE_BLOCKS,
        cfg!(target_endian = "little"),
    )
        .hash(&mut hash);
    for code in [
        include_str!("las_import.rs"),
        include_str!("packed_cache.rs"),
        include_str!("packed_points.rs"),
        include_str!("dense_points.rs"),
    ] {
        code.hash(&mut hash);
    }
    let mut reader = File::open(input)?;
    let mut buf = vec![0; 2 * 1024 * 1024];
    // Use fixed-size reads so the cache key never depends on short OS reads.
    let size = reader.metadata()?.len();
    size.hash(&mut hash);
    for start in (0..size).step_by(buf.len()) {
        let n = (size - start).min(buf.len() as u64) as usize;
        reader.read_exact(&mut buf[..n])?;
        hash.write(&buf[..n]);
    }
    Ok(hash.finish())
}

fn verify(directory: &Path) -> Result<Vec<usize>> {
    let (_, levels) = crate::packed_cache::load(
        &directory.join("model.igp"),
        LOD0,
        PAGE_POINTS,
        PAGE_BLOCKS,
        |_, _, _, _| Ok(()),
    )?;
    let mut expected = vec![LOD0];
    while *expected.last().unwrap() > 256 {
        expected.push(expected.last().unwrap().div_ceil(4));
    }
    if levels != expected {
        return Err("incomplete packed cache LODs".into());
    }
    let mut companion = File::open(directory.join("samples.iglas"))?;
    let mut h = [0; FID_HEADER as usize];
    companion.read_exact(&mut h)?;
    if &h[..8] != FID_MAGIC
        || u32_at(&h, 8) == 0
        || u32_at(&h, 8) > LOD0 as u32
        || u32_at(&h, 12) != LOD0 as u32
        || companion.metadata()?.len() != FID_HEADER + FID_RECORD * LOD0 as u64
        || !directory.join("manifest.txt").is_file()
    {
        return Err("incomplete LAS fidelity companion".into());
    }
    Ok(levels)
}

/// Import one segmented RGB LAS scan to a persistent Colibri cache at 60M
/// points. The returned directory contains validated packed pages, the
/// full-precision samples with normals, and the conversion manifest.
/// Process one scan at a time. The worker count controls independent plane fits.
pub fn prepare(input: &Path, cache_root: &Path, workers: usize) -> Result<PathBuf> {
    if !cfg!(target_endian = "little") {
        return Err("IGP imports require little endian".into());
    }
    let (las, reader) = Las::open(input)?;
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("missing LAS filename")?;
    let key = cache_key(input)?;
    fs::create_dir_all(cache_root)?;
    let directory = cache_root.join(format!("{stem}-{key:016x}"));
    if directory.exists() {
        let counts = verify(&directory)?;
        println!("Cache hit {} (LOD counts {counts:?})", directory.display());
        return Ok(directory);
    }
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let staged = cache_root.join(format!(".import-{}-{stamp}", std::process::id()));
    fs::create_dir(&staged)?;
    let built = (|| -> Result<()> {
        let (mut tiles, classified, detached) = read_tiles(&las, reader)?;
        let retained = las.count - classified - detached;
        let mapping = Export::from_tiles(&tiles, &las)?;
        println!(
            "{stem}: {retained} retained, {classified} classified removals, {detached} detached"
        );
        let center = Vec3::new(
            (mapping.lo.x + mapping.hi.x) * 0.5,
            -(mapping.lo.z + mapping.hi.z) * 0.5,
            0.0,
        );
        fit_tiles(&mut tiles, &las, workers.clamp(1, 16), center);
        let estimated: usize = tiles.iter().map(|t| t.estimated).sum();
        let capacity: usize = tiles.iter().map(|t| t.capacity).sum();
        println!("{stem}: normals fitted at {estimated} returns, {capacity} supported insertions");
        let cloud = make_cloud(
            tiles,
            &las,
            &mapping,
            LOD0,
            File::create(staged.join("samples.iglas"))?,
        )?;
        let spacing = cloud.spacing;
        println!("{stem}: packing {LOD0} LOD0 points");
        let counts = crate::packed_cache::save_cloud(
            &staged.join("model.igp"),
            cloud,
            PAGE_POINTS,
            PAGE_BLOCKS,
        )?;
        let mut manifest = File::create(staged.join("manifest.txt"))?;
        writeln!(manifest,"source_file={stem}.las\nsource_key={key:016x}\nsource_points={}\nretained_points={retained}\nremoved_classified={classified}\nremoved_detached={detached}\nadded_points={}\nfit_normals={estimated}\nfallback_normals={}\nlod_counts={counts:?}\npage_points={PAGE_POINTS}\npage_blocks={PAGE_BLOCKS}\nspacing={spacing}\nlas_bounds_origin={:?}\ncolibri_local_min={:?}\ncolibri_uniform_scale={}\ncolibri_height={}",las.count,LOD0-retained,retained-estimated,las.lo.to_array(),mapping.lo.to_array(),mapping.scale,(mapping.hi.y-mapping.lo.y)*mapping.scale)?;
        manifest.sync_all()?;
        verify(&staged)?;
        match fs::rename(&staged, &directory) {
            Ok(()) => (),
            Err(_) if directory.is_dir() => {
                verify(&directory)?;
                fs::remove_dir_all(&staged)?;
            }
            Err(err) => return Err(err.into()),
        }
        println!(
            "Cache saved {} (LOD counts {counts:?})",
            directory.display()
        );
        Ok(())
    })();
    if built.is_err() {
        let _ = fs::remove_dir_all(&staged);
    }
    built?;
    Ok(directory)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_a_tilted_patch_and_rejects_line_support() {
        let mut patch = Moments::default();
        for x in 0..5 {
            for y in 0..5 {
                patch.add(Vec3::new(x as f32, y as f32, (x + 2 * y) as f32) * 0.003);
            }
        }
        let (normal, confident) = patch.plane().unwrap();
        assert!(confident);
        assert!(normal.dot(Vec3::new(-1.0, -2.0, 1.0).normalize()).abs() > 0.999);

        let mut line = Moments::default();
        for i in 0..10 {
            line.add(Vec3::new(1.0, 2.0, 3.0) * (i as f32 * 0.002));
        }
        assert!(line.plane().is_none());
    }

    #[test]
    fn density_budget_fills_only_original_intervals() {
        let capacity = [0, 8, 3, 5];
        let mut total = 0;
        let mut assigned = 0;
        for cap in capacity {
            let previous = quota(total, 13, 16);
            total += cap;
            let share = quota(total, 13, 16) - previous;
            assert!(share <= cap);
            assigned += share;
        }
        assert_eq!(assigned, 13);

        let first = Sample {
            xyz: [-10, 0, 5],
            rgb: [220, 130, 1],
            normal: 7,
        };
        let last = Sample {
            xyz: [10, 2, 5],
            rgb: [420, 230, 3],
            normal: 7,
        };
        let midpoint = subdivide(first, last, 1, 1);
        assert_eq!(midpoint.xyz, [0, 1, 5]);
        assert_eq!(midpoint.rgb, [320, 180, 2]);
        assert_eq!(midpoint.normal, first.normal);
    }
}
