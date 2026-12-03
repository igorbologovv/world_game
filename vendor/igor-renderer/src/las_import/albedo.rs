//! Offline RGB reconstruction for the importer's full-precision samples.
use super::{
    u32_at, write_sample, Moments, Result, Sample, FID_HEADER, FID_MAGIC, FID_RECORD, LOD0,
};
use glam::{DVec3, IVec3, Vec3};
use image::{Rgb, RgbImage};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

mod repack;
pub use repack::rebuild;

struct Samples {
    header: [u8; FID_HEADER as usize],
    measured: usize,
    scale: DVec3,
    offset: DVec3,
    records: Vec<Sample>,
}

impl Samples {
    fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        if file.metadata()?.len() != FID_HEADER + FID_RECORD * LOD0 as u64 {
            return Err("invalid 60M sample file size".into());
        }
        let mut reader = BufReader::with_capacity(2 * 1024 * 1024, file);
        let mut header = [0; FID_HEADER as usize];
        reader.read_exact(&mut header)?;
        let measured = u32_at(&header, 8) as usize;
        if &header[..8] != FID_MAGIC
            || u32_at(&header, 12) as usize != LOD0
            || !(1..=LOD0).contains(&measured)
        {
            return Err("invalid 60M sample header".into());
        }
        let get = |i| f64::from_le_bytes(header[i..i + 8].try_into().unwrap());
        let scale = DVec3::new(get(16), get(24), get(32));
        let offset = DVec3::new(get(40), get(48), get(56));
        if !scale.is_finite() || scale.min_element() <= 0.0 || !offset.is_finite() {
            return Err("invalid sample transform".into());
        }
        let mut records = Vec::with_capacity(LOD0);
        let mut block = vec![0; 32_768 * FID_RECORD as usize];
        while records.len() < LOD0 {
            let count = (LOD0 - records.len()).min(32_768);
            let block = &mut block[..count * FID_RECORD as usize];
            reader.read_exact(block)?;
            for bytes in block.chunks_exact(FID_RECORD as usize) {
                records.push(Sample {
                    xyz: std::array::from_fn(|i| {
                        i32::from_le_bytes(bytes[4 * i..4 * i + 4].try_into().unwrap())
                    }),
                    rgb: std::array::from_fn(|i| {
                        u16::from_le_bytes(bytes[12 + 2 * i..14 + 2 * i].try_into().unwrap())
                    }),
                    normal: u16::from_le_bytes(bytes[18..20].try_into().unwrap()),
                });
            }
        }
        Ok(Self {
            header,
            measured,
            scale,
            offset,
            records,
        })
    }

    fn extent(&self) -> (DVec3, Vec3) {
        let mut lo = DVec3::splat(f64::INFINITY);
        let mut hi = DVec3::splat(f64::NEG_INFINITY);
        for p in &self.records {
            let xyz = DVec3::from_array(p.xyz.map(f64::from));
            lo = lo.min(xyz);
            hi = hi.max(xyz);
        }
        (lo, ((hi - lo) * self.scale).as_vec3())
    }
}

fn position(p: Sample, origin: DVec3, scale: DVec3) -> Vec3 {
    ((DVec3::from_array(p.xyz.map(f64::from)) - origin) * scale).as_vec3()
}

fn step(lo: f32, hi: f32, x: f32) -> f32 {
    let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn decode_normal(oct: u16) -> Vec3 {
    let x = f32::from(oct & 255) / 127.5 - 1.0;
    let y = f32::from(oct >> 8) / 127.5 - 1.0;
    let z = 1.0 - x.abs() - y.abs();
    let t = (-z).max(0.0);
    // Convert Colibri X, Y, Z back to LAS X, Y, Z.
    let n = Vec3::new(x - t.copysign(x), y - t.copysign(y), z).normalize();
    Vec3::new(n.x, -n.z, n.y)
}

fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

const LUMA: Vec3 = Vec3::new(0.2126, 0.7152, 0.0722);
const DETAIL: f32 = 0.06;
const SURFACE: f32 = DETAIL * 3.0;
const PATCH: f32 = SURFACE * 4.0;
const LEAF: usize = 0;
const WOOD: usize = 1;

// A model-space point grid with dense addressing and sparse payloads. Cells
// collect point statistics. Their centroids never replace output positions.
struct Grid<T> {
    dims: IVec3,
    width: f32,
    slots: Vec<u32>,
    populated: Vec<(IVec3, T)>,
}

impl<T> Grid<T> {
    fn new(extent: Vec3, width: f32) -> Result<Self> {
        let dims = (extent / width).as_ivec3() + IVec3::splat(2);
        let slots = dims
            .to_array()
            .into_iter()
            .try_fold(1usize, |n, d| n.checked_mul(usize::try_from(d).ok()?))
            .filter(|&n| n <= 400_000_000)
            .ok_or("sample extent exceeds grid limit")?;
        Ok(Self {
            dims,
            width,
            slots: vec![0; slots],
            populated: Vec::new(),
        })
    }

    fn slot(&self, cell: IVec3) -> usize {
        let [x, y, z] = cell.to_array().map(|n| n as usize);
        x + self.dims.x as usize * (y + self.dims.y as usize * z)
    }

    fn get(&self, cell: IVec3) -> Option<&T> {
        if cell.min_element() < 0 || !cell.cmplt(self.dims).all() {
            return None;
        }
        let index = self.slots[self.slot(cell)].checked_sub(1)? as usize;
        Some(&self.populated[index].1)
    }

    fn cell_at(&self, p: Vec3) -> IVec3 {
        (p / self.width).as_ivec3()
    }

    fn center(&self, cell: IVec3) -> Vec3 {
        (cell.as_vec3() + 0.5) * self.width
    }

    fn corners(&self, p: Vec3) -> impl Iterator<Item = (f32, &T)> {
        let t = p / self.width - 0.5;
        let base = t.floor().as_ivec3();
        let frac = t - base.as_vec3();
        (0..8).filter_map(move |i| {
            let d = IVec3::new(i & 1, (i >> 1) & 1, (i >> 2) & 1);
            let w = (Vec3::ONE - (frac - d.as_vec3()).abs()).element_product();
            self.get(base + d).map(|value| (w, value))
        })
    }

    fn neighbors(&self, p: Vec3, radius: i32) -> impl Iterator<Item = (Vec3, &T)> {
        let base = self.cell_at(p);
        (-radius..=radius).flat_map(move |z| {
            (-radius..=radius).flat_map(move |y| {
                (-radius..=radius).filter_map(move |x| {
                    let cell = base + IVec3::new(x, y, z);
                    self.get(cell).map(|value| (p - self.center(cell), value))
                })
            })
        })
    }
}

impl<T: Default> Grid<T> {
    fn at_mut(&mut self, p: Vec3) -> &mut T {
        let cell = self.cell_at(p);
        let slot = self.slot(cell);
        let index = &mut self.slots[slot];
        if *index == 0 {
            self.populated.push((cell, T::default()));
            *index = self.populated.len() as u32;
        }
        &mut self.populated[*index as usize - 1].1
    }
}

#[derive(Clone, Copy, Default)]
struct Average {
    sum: Vec3,
    weight: f32,
}

impl Average {
    fn add(&mut self, v: Vec3, w: f32) {
        self.sum += v * w;
        self.weight += w;
    }

    fn mean(self) -> Vec3 {
        self.sum / self.weight.max(1e-8)
    }

    fn estimate(self, fallback: Vec3, support: f32) -> Vec3 {
        self.add_prior(fallback, support).mean()
    }

    fn add_prior(mut self, prior: Vec3, support: f32) -> Self {
        self.add(prior, support);
        self
    }
}

struct Color {
    // Log linear luminance and log red/green, blue/green ratios. A scalar
    // exposure change leaves both ratios invariant before saturation.
    value: Vec3,
    quality: f32,
    green: f32,
    brown: f32,
}

fn observed(rgb: [u16; 3], white: f32, linear: &[f32]) -> Color {
    let rgb_srgb = Vec3::from_array(rgb.map(|v| f32::from(v) / white));
    let hi = rgb_srgb.max_element();
    let inv_hi = hi.max(0.05).recip();
    let r_g = (rgb_srgb.x - rgb_srgb.y) * inv_hi;
    let g_b = (rgb_srgb.y - rgb_srgb.z) * inv_hi;
    let rgb = Vec3::from_array(rgb.map(|v| linear[v as usize]));
    Color {
        value: log_color(rgb),
        quality: step(0.035, 0.14, hi)
            * (1.0 - step(0.73, 0.98, hi))
            * step(0.0, 0.028, rgb_srgb.min_element()),
        green: step(0.025, 0.15, -r_g) * step(0.035, 0.25, g_b),
        brown: step(0.014, 0.12, r_g) * step(0.025, 0.19, g_b),
    }
}

fn log_color(rgb: Vec3) -> Vec3 {
    let rgb = rgb.max(Vec3::splat(0.001));
    Vec3::new(
        rgb.dot(LUMA).ln(),
        (rgb.x / rgb.y).ln(),
        (rgb.z / rgb.y).ln(),
    )
}

#[derive(Default)]
struct Surface {
    moments: Moments,
    wood: f32,
}

fn translate(m: Moments, d: Vec3) -> Moments {
    Moments {
        n: m.n,
        sum: m.sum + m.n as f32 * d,
        squares: m.squares + 2.0 * d * m.sum + m.n as f32 * d * d,
        cross: m.cross
            + Vec3::new(
                d.x * m.sum.y + d.y * m.sum.x + m.n as f32 * d.x * d.y,
                d.x * m.sum.z + d.z * m.sum.x + m.n as f32 * d.x * d.z,
                d.y * m.sum.z + d.z * m.sum.y + m.n as f32 * d.y * d.z,
            ),
    }
}

fn wood_geometry(m: Moments) -> f32 {
    if m.n < 20 {
        return 0.0;
    }
    let mean = m.sum / m.n as f32;
    let var = (m.squares / m.n as f32 - mean * mean).max(Vec3::ZERO);
    let cross = m.cross / m.n as f32 - Vec3::new(mean.x * mean.y, mean.x * mean.z, mean.y * mean.z);
    // trace(C²)/trace(C)² rises from 1/3 for a ball to 1 for a line.
    let anisotropy = (var.length_squared() + 2.0 * cross.length_squared())
        / var.element_sum().powi(2).max(1e-10);
    let line = step(0.65, 0.85, anisotropy);
    let plane = m
        .plane()
        .filter(|(_, good)| *good)
        .map_or(0.0, |(normal, _)| 0.44 + 0.40 * (1.0 - normal.z.abs()));
    line.max(plane)
}

#[derive(Default)]
struct DetailCell {
    count: u32,
    position: Vec3,
    normal: Vec3,
    color: [Average; 2],
    neutral: Average,
    wood: f32,
    patch: PatchColor,
}

impl DetailCell {
    fn add(&mut self, p: Vec3, n: Vec3, color: Color) {
        self.count += 1;
        self.position += p;
        self.normal += if self.normal.dot(n) < 0.0 { -n } else { n };
        self.color[LEAF].add(color.value, color.green * color.quality);
        self.color[WOOD].add(color.value, color.brown * color.quality);
        self.neutral
            .add(color.value, color.quality * (1.0 - color.green));
    }
}

#[derive(Default)]
struct Patch {
    color: [Average; 2],
    leaf_light: Average,
}

#[derive(Clone, Copy, Default)]
struct PatchColor {
    color: [Vec3; 2],
    leaf_light: f32,
}

struct Neighborhoods {
    detail: Grid<DetailCell>,
    patches: Grid<Patch>,
    global: [Vec3; 2],
    linear: Vec<f32>,
    white: f32,
}

fn sample_rgb(p: Sample, white: f32) -> [u8; 3] {
    p.rgb
        .map(|v| (f32::from(v) * (255.0 / white)).round() as u8)
}

fn source_white(samples: &Samples) -> f32 {
    let high = samples.records[..samples.measured]
        .iter()
        .map(|p| p.rgb.into_iter().max().unwrap())
        .max()
        .unwrap();
    if high <= 255 {
        255.0
    } else {
        65535.0
    }
}

impl Neighborhoods {
    fn build(samples: &Samples, origin: DVec3, extent: Vec3) -> Result<Self> {
        let white = source_white(samples);
        let linear: Vec<_> = (0..=u16::MAX)
            .map(|v| srgb_to_linear(f32::from(v) / white))
            .collect();
        let mut detail = Grid::<DetailCell>::new(extent, DETAIL)?;
        let mut surface = Grid::<Surface>::new(extent, SURFACE)?;
        for &p in &samples.records[..samples.measured] {
            let at = position(p, origin, samples.scale);
            let cell = surface.cell_at(at);
            let center = surface.center(cell);
            surface.at_mut(at).moments.add(at - center);
            detail
                .at_mut(at)
                .add(at, decode_normal(p.normal), observed(p.rgb, white, &linear));
        }
        let wood: Vec<_> = surface
            .populated
            .iter()
            .map(|(key, cell)| {
                let center = surface.center(*key);
                let mut neighborhood = Moments::default();
                for (delta, nearby) in surface.neighbors(center, 1) {
                    neighborhood.merge(translate(nearby.moments, -delta));
                }
                0.36 * wood_geometry(cell.moments) + 0.64 * wood_geometry(neighborhood)
            })
            .collect();
        for ((_, cell), score) in surface.populated.iter_mut().zip(wood) {
            cell.wood = score;
        }
        let mut patches = Grid::<Patch>::new(extent, PATCH)?;
        let mut global = [Average::default(); 2];
        for (_, cell) in &mut detail.populated {
            cell.position /= cell.count as f32;
            cell.normal /= cell.count as f32;
            let mut score = 0.0;
            let mut support = 0.0;
            for (w, other) in surface.corners(cell.position) {
                score += w * other.wood;
                support += w;
            }
            let geometry = score / support.max(1e-6);
            let lower = 1.0 - step(0.31, 0.61, cell.position.z / extent.z.max(0.01));
            let green = cell.color[LEAF].weight;
            let brown = cell.color[WOOD].weight;
            // Color can override uncertain geometry when several adjacent
            // returns agree. Lower, contiguous surfaces favor woody material.
            let evidence = (brown - green) / (brown + green + 2.1);
            cell.wood = step(
                0.31,
                0.64,
                0.12 + 0.60 * geometry + 0.49 * lower + 0.69 * evidence,
            );
            let patch = patches.at_mut(cell.position);
            for (class, probability) in [1.0 - cell.wood, cell.wood].into_iter().enumerate() {
                let anchor = cell.color[class];
                let weight = probability * anchor.weight.min(9.0);
                patch.color[class].add(anchor.mean(), weight);
                global[class].add(anchor.mean(), weight);
            }
            // Neutral midtones contain useful exposure information on bark.
            // Their chroma has limited weight when chromatic bark is nearby.
            let neutral = cell.neutral;
            let weight = cell.wood * neutral.weight.min(8.0) * 0.17;
            patch.color[WOOD].add(neutral.mean(), weight);
            // Low-chroma foliage can still contribute local luminance detail.
            // It supplies no leaf chroma and does not determine overall exposure.
            patch
                .leaf_light
                .add(neutral.mean(), (1.0 - cell.wood) * neutral.weight.min(8.0));
        }
        let prior = [
            log_color(Vec3::new(0.071, 0.139, 0.036)),
            log_color(Vec3::new(0.144, 0.108, 0.077)),
        ];
        let global = std::array::from_fn(|i| {
            let measured = global[i].estimate(prior[i], 32.0);
            Vec3::new(measured.x, prior[i].y, prior[i].z).lerp(measured, 0.54)
        });
        Ok(Self {
            detail,
            patches,
            global,
            white,
            linear,
        })
    }

    fn patch_color(patches: &Grid<Patch>, global: [Vec3; 2], p: Vec3) -> PatchColor {
        let mut result = Patch::default();
        for (delta, other) in patches.neighbors(p, 1) {
            let w = (1.0 - delta.length_squared() / (2.1 * PATCH).powi(2))
                .max(0.0)
                .powi(2);
            for i in [LEAF, WOOD] {
                result.color[i].add(other.color[i].mean(), w * other.color[i].weight.min(44.0));
            }
            result.leaf_light.add(
                other.leaf_light.mean(),
                w * other.leaf_light.weight.min(44.0),
            );
        }
        PatchColor {
            color: std::array::from_fn(|i| result.color[i].estimate(global[i], 3.0)),
            leaf_light: result
                .leaf_light
                .estimate(Vec3::splat(global[LEAF].x), 3.0)
                .x,
        }
    }

    fn correct(&self, p: Sample, at: Vec3, patch: PatchColor, measured: bool) -> ([u16; 3], bool) {
        let mut fine = [Average::default(); 2];
        let mut leaf_light = Average::default();
        let mut wood = 0.0;
        let mut support = 0.0;
        let n = decode_normal(p.normal);
        for (w, other) in self.detail.corners(at) {
            let alignment = 0.18 + 0.82 * n.dot(other.normal).abs();
            let plane_distance = n.dot(at - other.position).abs();
            let w = w * alignment * (1.0 - 0.89 * step(0.008, 0.05, plane_distance));
            wood += w * other.wood;
            support += w;
            fine[LEAF].add(
                other.color[LEAF].mean(),
                w * (1.0 - other.wood) * other.color[LEAF].weight.min(4.0),
            );
            fine[WOOD].add(
                other.color[WOOD].mean(),
                w * other.wood * other.color[WOOD].weight.min(4.0),
            );
            fine[WOOD].add(
                other.neutral.mean(),
                w * other.wood * other.neutral.weight.min(4.0) * 0.31,
            );
            leaf_light.add(
                other.neutral.mean(),
                w * (1.0 - other.wood) * other.neutral.weight.min(4.0),
            );
        }
        // Every generated sample is on a measured interval shorter than one
        // detail cell. Its own interpolated RGB is never a measured anchor.
        let wood = if support > 1e-5 { wood / support } else { 0.33 };
        let observed = observed(p.rgb, self.white, &self.linear);
        let gray_leaf_detail =
            leaf_light.estimate(Vec3::splat(patch.leaf_light), 0.85).x - patch.leaf_light;
        let rgb: [Vec3; 2] = std::array::from_fn(|i| {
            let base = patch.color[i];
            let local = fine[i].estimate(base, 0.44);
            let source_weight = if measured {
                observed.quality
                    * if i == LEAF {
                        observed.green
                    } else {
                        0.27 * (1.0 - observed.green) + 0.73 * observed.brown
                    }
            } else {
                0.0
            };
            let delta = observed.value - local;
            // Large single-return deviations are usually mixed-pixel color
            // or bake noise. Retain the smaller residuals and real edges.
            let residual = 0.40 * source_weight * (1.0 - step(0.48, 1.82, delta.x.abs()));
            let target: f32 = if i == LEAF { 0.113 } else { 0.101 };
            let gray_detail = if i == LEAF {
                0.34 * gray_leaf_detail.clamp(-0.83, 0.83)
                    * (1.0 - step(0.0, 1.8, fine[LEAF].weight))
            } else {
                0.0
            };
            let lume = target.ln()
                + 0.22 * (base.x - self.global[i].x).clamp(-1.35, 1.35)
                + 0.43 * (local.x - base.x).clamp(-0.88, 0.88)
                + gray_detail
                + residual * delta.x.clamp(-0.56, 0.56);
            let chroma = self.global[i].lerp(base, 0.66).lerp(local, 0.42)
                + delta.clamp(Vec3::splat(-0.42), Vec3::splat(0.42)) * residual * 0.70;
            let ratios = Vec3::new(
                chroma.y.clamp(-1.38, 0.34).exp(),
                1.0,
                chroma.z.clamp(-2.2, 0.08).exp(),
            );
            ratios * (lume.exp() / ratios.dot(LUMA))
        });
        let result = rgb[LEAF].lerp(rgb[WOOD], step(0.26, 0.74, wood));
        (
            result
                .to_array()
                .map(|v| (linear_to_srgb(v.clamp(0.0, 1.0)) * 65535.0).round() as u16),
            wood >= 0.5,
        )
    }
}

#[derive(Clone, Copy)]
struct Pixel {
    depth: f32,
    before: [u8; 3],
    after: [u8; 3],
    material: [u8; 3],
}

impl Default for Pixel {
    fn default() -> Self {
        Self {
            depth: f32::NEG_INFINITY,
            before: [34, 37, 39],
            after: [34, 37, 39],
            material: [34, 37, 39],
        }
    }
}

struct Projection {
    side: usize,
    right: Vec3,
    up: Vec3,
    view: Vec3,
    center: Vec3,
    scale: f32,
    bounds: [f32; 2],
}

impl Projection {
    fn pixel(&self, at: Vec3) -> Option<(usize, f32)> {
        let at = at - self.center;
        let x = self.bounds[0] + self.scale * at.dot(self.right);
        let y = self.bounds[1] - self.scale * at.dot(self.up);
        if x < 0.0 || y < 0.0 || x >= self.side as f32 || y >= self.side as f32 {
            return None;
        }
        Some((y as usize * self.side + x as usize, at.dot(self.view)))
    }
}

fn preview(
    projection: &Projection,
    original: &Samples,
    corrected: &[([u16; 3], bool)],
    origin: DVec3,
    white: f32,
    path: &Path,
) -> Result<()> {
    let side = projection.side;
    let mut pixels = vec![Pixel::default(); side * side];
    for (&point, &(rgb, wood)) in original.records.iter().zip(corrected) {
        let Some((index, depth)) = projection.pixel(position(point, origin, original.scale)) else {
            continue;
        };
        if depth > pixels[index].depth {
            pixels[index] = Pixel {
                depth,
                before: sample_rgb(point, white),
                after: rgb.map(|c| (c >> 8) as u8),
                material: if wood { [175, 129, 83] } else { [91, 147, 63] },
            };
        }
    }
    let mut image = RgbImage::new(3 * side as u32, side as u32);
    for (i, p) in pixels.into_iter().enumerate() {
        let (x, y) = ((i % side) as u32, (i / side) as u32);
        for (panel, color) in [p.before, p.after, p.material].into_iter().enumerate() {
            image.put_pixel(x + panel as u32 * side as u32, y, Rgb(color));
        }
    }
    image.save(path)?;
    Ok(())
}

/// Reconstruct RGB on the existing 60M samples and write depth-tested point
/// previews. Each preview shows the source, reconstructed RGB and material
/// assignment from the same coordinates and camera. This stage writes no IGP.
pub fn reconstruct(input: &Path, output: &Path, workers: usize) -> Result<()> {
    if output.exists() {
        return Err(format!("{} already exists", output.display()).into());
    }
    let samples = Samples::open(input)?;
    let (origin, extent) = samples.extent();
    println!("{}: building measured-point neighborhoods", input.display());
    let mut neighborhoods = Neighborhoods::build(&samples, origin, extent)?;
    let global = neighborhoods.global;
    for (_, detail) in &mut neighborhoods.detail.populated {
        detail.patch = Neighborhoods::patch_color(&neighborhoods.patches, global, detail.position);
    }
    let mut corrected = vec![([0; 3], false); LOD0];
    let chunk_size = LOD0.div_ceil(workers.clamp(1, 16));
    println!("{}: reconstructing all {LOD0} RGB records", input.display());
    thread::scope(|scope| {
        for (chunk, values) in corrected.chunks_mut(chunk_size).enumerate() {
            let start = chunk * chunk_size;
            let (samples, neighborhoods) = (&samples, &neighborhoods);
            scope.spawn(move || {
                let global = neighborhoods.global;
                // Import records have spatial locality within each retained
                // run and within the separate run of interpolated points.
                let mut last_cell = IVec3::splat(-1);
                let mut patch = PatchColor::default();
                for (i, (out, &p)) in values.iter_mut().zip(&samples.records[start..]).enumerate() {
                    let at = position(p, origin, samples.scale);
                    let cell = neighborhoods.detail.cell_at(at);
                    if cell != last_cell {
                        patch = neighborhoods
                            .detail
                            .get(cell)
                            .map(|v| v.patch)
                            .unwrap_or_else(|| {
                                Neighborhoods::patch_color(
                                    &neighborhoods.patches,
                                    global,
                                    neighborhoods.detail.center(cell),
                                )
                            });
                        last_cell = cell;
                    }
                    *out = neighborhoods.correct(p, at, patch, start + i < samples.measured);
                }
            });
        }
    });
    let white = neighborhoods.white;
    drop(neighborhoods);
    let wood = corrected.iter().filter(|p| p.1).count();
    println!(
        "{}: {} foliage and {wood} woody points",
        input.display(),
        LOD0 - wood
    );

    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let stage = output.with_file_name(format!(".albedo-{}-{stamp}", std::process::id()));
    fs::create_dir(&stage)?;
    let result = (|| -> Result<()> {
        for (angle, name, detail) in [
            (0.23f32, "front", false),
            (1.93, "side", false),
            (1.93, "detail", true),
        ] {
            let (s, c) = angle.sin_cos();
            let extent_scale = 910.0 / extent.z.max(extent.x.hypot(extent.y) * 0.78);
            let projection = Projection {
                side: 1000,
                right: Vec3::new(c, s, 0.0),
                up: Vec3::Z,
                view: Vec3::new(-s, c, 0.0),
                center: extent
                    * if detail {
                        Vec3::new(0.5, 0.5, 0.51)
                    } else {
                        Vec3::splat(0.5)
                    },
                scale: if detail {
                    extent_scale * 2.45
                } else {
                    extent_scale
                },
                bounds: [500.0, 500.0],
            };
            preview(
                &projection,
                &samples,
                &corrected,
                origin,
                white,
                &stage.join(format!("{name}.png")),
            )?;
        }
        let mut file =
            BufWriter::with_capacity(2 * 1024 * 1024, File::create(stage.join("samples.iglas"))?);
        file.write_all(&samples.header)?;
        for (&point, (rgb, _)) in samples.records.iter().zip(corrected) {
            write_sample(&mut file, Sample { rgb, ..point })?;
        }
        file.flush()?;
        file.get_ref().sync_all()?;
        fs::rename(&stage, output)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    result
}
