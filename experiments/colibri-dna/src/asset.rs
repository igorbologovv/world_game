use crate::{failure, Result, ROOT};
use igor_renderer::glam::{Mat3, Quat, Vec3};
use std::path::Path;

use igor_renderer::PointCylinder as Cylinder;

struct Segment {
    start: Vec3,
    end: Vec3,
    radius: [f32; 2],
    parent: u32,
    material: u32,
}

pub(crate) struct Asset {
    pub cylinders: Vec<Cylinder>,
    pub low: Vec3,
    pub high: Vec3,
    pub file_bytes: u64,
    pub material: u32,
}

fn records<'a>(data: &'a [u8], signature: &[u8; 4], stride: usize) -> Result<&'a [u8]> {
    if data.len() < 12 || &data[..4] != signature {
        return Err(failure("wrong parametric binary signature"));
    }
    let version = u16::from_le_bytes(data[4..6].try_into()?);
    let actual_stride = u16::from_le_bytes(data[6..8].try_into()?) as usize;
    let count = u32::from_le_bytes(data[8..12].try_into()?) as usize;
    if version != 1
        || actual_stride != stride
        || count == 0
        || count.checked_mul(stride) != Some(data.len() - 12)
    {
        return Err(failure("invalid parametric binary version, stride or size"));
    }
    Ok(&data[12..])
}

fn integer(record: &[u8], component: usize) -> u32 {
    u32::from_le_bytes(record[component * 4..component * 4 + 4].try_into().unwrap())
}

fn float(record: &[u8], component: usize) -> f32 {
    f32::from_bits(integer(record, component))
}

fn transport(e: Vec3, n0: Vec3, n1: Vec3) -> Vec3 {
    let v = n0.cross(n1);
    let cosine = n0.dot(n1);
    let e = if cosine > -1.0 + 1e-6 {
        e + v.cross(e) + v.cross(v.cross(e)) / (1.0 + cosine)
    } else {
        e
    };
    (e - e.dot(n1) * n1).normalize()
}

fn packed_frame(e: Vec3, n: Vec3) -> [u32; 2] {
    let quat = Quat::from_mat3(&Mat3::from_cols(e, n.cross(e), n)).normalize();
    let [x, y, z, w] = quat
        .to_array()
        .map(|x| (x * 32767.0).round() as i16 as u16 as u32);
    [x | y << 16, z | w << 16]
}

impl Asset {
    pub fn load(directory: &Path) -> Result<Self> {
        let data = std::fs::read(directory.join("tree.bin"))?;
        let uv_data = std::fs::read(directory.join("tree.uv.bin"))?;
        let segment_data = records(&data, b"PTRE", 40)?;
        let uv_records = records(&uv_data, b"PTUV", 20)?;
        if segment_data.len() / 40 != uv_records.len() / 20 {
            return Err(failure("geometry and UV counts differ"));
        }
        let mut segments = Vec::new();
        let mut low = Vec3::splat(f32::INFINITY);
        let mut high = Vec3::splat(f32::NEG_INFINITY);
        for (i, s) in segment_data.chunks_exact(40).enumerate() {
            let start = Vec3::from_array(std::array::from_fn(|j| float(s, j)));
            let end = Vec3::from_array(std::array::from_fn(|j| float(s, j + 3)));
            let radius = [float(s, 6), float(s, 7)];
            let parent = integer(s, 8);
            if !start.is_finite()
                || !end.is_finite()
                || (end - start).length_squared() <= 1e-12
                || radius.iter().any(|r| !r.is_finite() || *r < 0.0)
                || (parent != ROOT && parent as usize >= i)
            {
                return Err(failure(format!("invalid segment {i}")));
            }
            segments.push(Segment {
                start,
                end,
                radius,
                parent,
                material: integer(s, 9),
            });
        }

        let material = segments[0].material;
        if segments.iter().any(|s| s.material != material) {
            return Err(failure("the demo expects a single wood material"));
        }
        let axes: Vec<_> = segments
            .iter()
            .map(|s| (s.end - s.start).normalize())
            .collect();
        let mut next = vec![None; segments.len()];
        for (i, segment) in segments.iter().enumerate() {
            if segment.parent == ROOT {
                continue;
            }
            let p = segment.parent as usize;
            let a = axes[p].dot(axes[i]);
            if segments[p].end == segment.start
                && segments[p].radius[1] == segment.radius[0]
                && a > -0.95
                && next[p].is_none_or(|old: usize| a > axes[p].dot(axes[old]))
            {
                next[p] = Some(i);
            }
        }
        let mut normals: Vec<_> = axes.iter().map(|axis| [*axis; 2]).collect();
        for (i, child) in next.iter().enumerate() {
            if let Some(j) = child {
                let bisector = (axes[i] + axes[*j]).normalize();
                normals[i][1] = bisector;
                normals[*j][0] = bisector;
            }
        }

        let mut cylinders = Vec::new();
        let mut ends = Vec::new();
        let mut overlap_balls = Vec::new();
        for (i, (s, uv)) in segments.iter().zip(uv_records.chunks_exact(20)).enumerate() {
            let [n0, n1] = normals[i];
            for (p, r, n) in [(s.start, s.radius[0], n0), (s.end, s.radius[1], n1)] {
                let extent = (Vec3::ONE - n * n).max(Vec3::ZERO).powf(0.5) * r;
                low = low.min(p - extent);
                high = high.max(p + extent);
            }
            let continuation = s.parent != ROOT && next[s.parent as usize] == Some(i);
            let e0 = if s.parent == ROOT {
                let axis = [Vec3::X, Vec3::Y, Vec3::Z]
                    .into_iter()
                    .min_by(|a, b| a.dot(n0).abs().total_cmp(&b.dot(n0).abs()))
                    .unwrap();
                n0.cross(axis).normalize()
            } else if continuation {
                ends[s.parent as usize]
            } else {
                transport(ends[s.parent as usize], normals[s.parent as usize][1], n0)
            };
            let e1 = transport(e0, n0, n1);
            let [x, y] = packed_frame(e0, n0);
            let [z, w] = packed_frame(e1, n1);
            let axial_uv: [f32; 4] = std::array::from_fn(|j| float(uv, j));
            let repeats = integer(uv, 4);
            if axial_uv.iter().any(|v| !v.is_finite()) || (repeats as i32).unsigned_abs() > 64 {
                return Err(failure(format!("invalid UV record {i}")));
            }
            let caps = u32::from(!continuation && s.radius[0] > 0.0)
                | (u32::from(next[i].is_none() && s.radius[1] > 0.0) << 1);
            cylinders.push(Cylinder {
                start: s.start.extend(s.radius[0]).to_array(),
                end: s.end.extend(s.radius[1]).to_array(),
                frames: [x, y, z, w],
                uv: axial_uv,
                options: [repeats, caps, 0, s.material],
            });
            ends.push(e1);

            if s.parent != ROOT && !continuation {
                let p = s.parent as usize;
                let parent = &segments[p];
                let parent_continuation =
                    parent.parent != ROOT && next[parent.parent as usize] == Some(p);
                let radius = if next[p].is_none() && s.start == parent.end {
                    parent.radius[1]
                } else if !parent_continuation && s.start == parent.start {
                    parent.radius[0]
                } else {
                    0.0
                };
                let radius = radius.min(s.radius[0]).min(s.start.distance(s.end) * 0.5);
                if radius > 0.0 {
                    low = low.min(s.start - radius);
                    high = high.max(s.start + radius);
                    overlap_balls.push(Cylinder {
                        start: s.start.extend(radius).to_array(),
                        end: s.start.extend(radius).to_array(),
                        frames: [x, y, x, y],
                        uv: [
                            axial_uv[0],
                            axial_uv[0],
                            axial_uv[2] - radius / 3.0,
                            axial_uv[2] + radius / 3.0,
                        ],
                        options: [repeats, 0, 1, s.material],
                    });
                }
            }
        }

        // Prefix LODs keep broad, long surfaces first. Include the root in every prefix.
        let mut ranks: Vec<_> = (0..segments.len()).collect();
        let score = |i: usize| {
            let s = &segments[i];
            if s.parent == ROOT {
                f32::INFINITY
            } else {
                s.start.distance(s.end) * (s.radius[0] + s.radius[1])
            }
        };
        ranks.sort_by(|&a, &b| score(b).total_cmp(&score(a)));
        let mut ranked: Vec<_> = ranks.into_iter().map(|i| cylinders[i]).collect();
        ranked.extend(overlap_balls);
        Ok(Self {
            cylinders: ranked,
            low,
            high,
            file_bytes: (data.len() + uv_data.len()) as u64,
            material,
        })
    }

    pub fn area(&self) -> f32 {
        use std::f32::consts::PI;
        self.cylinders
            .iter()
            .map(|s| {
                let r0 = s.start[3];
                let r1 = s.end[3];
                if s.options[2] == 1 {
                    return 4.0 * PI * r0 * r0;
                }
                let length = Vec3::from_slice(&s.start).distance_squared(Vec3::from_slice(&s.end));
                let lateral = PI * (r0 + r1) * (length + (r1 - r0).powi(2)).sqrt();
                lateral
                    + PI * (r0 * r0 * f32::from(s.options[1] & 1 != 0)
                        + r1 * r1 * f32::from(s.options[1] & 2 != 0))
            })
            .sum()
    }

    pub fn segment_count(&self) -> u32 {
        self.cylinders.iter().filter(|s| s.options[2] == 0).count() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_baked_oak_and_prepares_its_joint() {
        let asset = Asset::load(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/parametric-trees/hero-oak"),
        )
        .unwrap();
        assert_eq!(asset.file_bytes, 79_584);
        assert_eq!(asset.segment_count(), 1326);
        assert_eq!(asset.cylinders.len(), 1327);
        assert!(asset.area() > 0.0);
    }

    #[test]
    fn rejects_bad_binary_headers() {
        assert!(records(b"PTRE", b"PTRE", 40).is_err());
        assert!(records(b"PTRE\x01\0\x28\0\xff\xff\xff\xff", b"PTRE", 40).is_err());
    }
}
