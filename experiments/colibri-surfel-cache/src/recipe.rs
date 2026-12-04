use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3};
use std::f32::consts::{PI, TAU};

pub const DEFAULT_SEED: u32 = 238061;
pub const FELT_SIDE: u32 = 128;
pub const KINDS: [(u32, u32); 4] = [(0, 960), (960, 48), (1008, 12), (1020, 4)];

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Recipes {
    // Surface width and derivative, longitudinal bow and derivative. The
    // table is sampled at fixed rank-domain coordinates, not world positions.
    pub profile: [[f32; 4]; 32],
    // Azimuth cos/sin and two stable low-discrepancy domain coordinates.
    pub samples: [[f32; 4]; 16],
    // Circular basis for the six-bit in-plane surfel axis.
    pub orientation: [[f32; 4]; 64],
    // Height, lean, basal span, and half-width for each morphotype.
    pub shoots: [[f32; 4]; 12],
    // Reused studio palette in sRGB. Alpha carries local ambient visibility.
    pub pigment: [[f32; 4]; 16],
    // Per-species analytic control rows: center/width, longitudinal edge offset/edge heights.
    // Matches the LOD0 Python leaf equations, not sampled GLB geometry.
    pub leaf_rows: [[[[f32; 4]; 2]; 13]; 10],
    pub leaf_stems: [[[f32; 4]; 3]; 10],
}

pub fn hash(mut v: u32) -> u32 {
    v = (v ^ (v >> 16)).wrapping_mul(0x7feb_352d);
    v = (v ^ (v >> 15)).wrapping_mul(0x846c_a68b);
    v ^ (v >> 16)
}

fn unit(v: u32) -> f32 {
    (hash(v) >> 8) as f32 * (1.0 / 16_777_216.0)
}

fn grid(x: i32, z: i32, seed: u32) -> f32 {
    unit((x as u32).wrapping_mul(0x9e37_79b1) ^ (z as u32).wrapping_mul(0x85eb_ca77) ^ seed)
}

fn ease(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn noise(p: Vec2, rate: f32, seed: u32) -> f32 {
    let v = p * rate;
    let i = v.floor().as_ivec2();
    let f = v - i.as_vec2();
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    lerp(
        lerp(grid(i.x, i.y, seed), grid(i.x + 1, i.y, seed), ease(f.x)),
        lerp(
            grid(i.x, i.y + 1, seed),
            grid(i.x + 1, i.y + 1, seed),
            ease(f.y),
        ),
        ease(f.y),
    )
}

pub fn growth(p: Vec2, seed: u32) -> f32 {
    let q = p + Vec2::new(
        0.65 * (noise(p, 0.95, seed.wrapping_add(31)) - 0.5),
        0.61 * (noise(p, 1.08, seed.wrapping_add(57)) - 0.5),
    );
    0.55 * noise(q, 1.13, seed.wrapping_add(83))
        + 0.27
            * noise(
                Vec2::new(q.x + q.y * 0.28, q.y),
                2.45,
                seed.wrapping_add(191),
            )
        + 0.13 * noise(p, 9.9, seed.wrapping_add(101))
        + 0.05 * noise(p, 24.0, seed.wrapping_add(107))
}

/// Calibrate against the same central five-metre domain for every world size.
/// Enlarging the benchmark does not change any sample in their common area.
pub fn threshold(seed: u32, percent: u32) -> f32 {
    const N: usize = 180;
    let mut samples: Vec<_> = (0..N * N)
        .map(|i| {
            let p = (Vec2::new((i % N) as f32, (i / N) as f32) + 0.5) * (5.0 / N as f32) - 2.5;
            growth(p, seed)
        })
        .collect();
    let at = samples.len() * (100 - percent as usize) / 100;
    *samples.select_nth_unstable_by(at, f32::total_cmp).1
}

pub fn measured_coverage(seed: u32, limit: f32, size: u32) -> f32 {
    let side = size as f32;
    let lo = -((size / 2) as f32);
    let mut hits = 0;
    for z in 0..192 {
        for x in 0..192 {
            let p = (Vec2::new(x as f32, z as f32) + 0.5) * (side / 192.0) + lo;
            hits += u32::from(growth(p, seed) >= limit);
        }
    }
    hits as f32 * 100.0 / (192.0 * 192.0)
}

pub fn bed(p: Vec2, seed: u32) -> f32 {
    0.24 * (noise(p, 0.17, seed.wrapping_add(401)) - 0.5)
        + 0.038 * (noise(p, 0.63, seed.wrapping_add(403)) - 0.5)
        + 0.010 * (noise(p, 1.4, seed.wrapping_add(407)) - 0.5)
}

fn width(t: f32) -> f32 {
    (PI * (0.035 + t * 0.965)).sin().max(0.0).powf(0.73)
}
fn bow(t: f32) -> f32 {
    0.73 * t.powi(4) + 0.38 * (1. - t).powi(6) + 0.30 * (PI * t).sin().powi(2)
}


type LeafRows = [[[f32; 4]; 2]; 13];
type LeafStem = [[f32; 4]; 3];

// Python random.Random(integer).random() for the four litter-template
// coefficients. CPython's integer seeding uses MT19937 init_by_array with
// little-endian 32-bit words. No RNG state is uploaded to the GPU.
fn python_random4(seed: u64) -> [f64; 4] {
    let key = [seed as u32, (seed >> 32) as u32];
    let len = if key[1] == 0 { 1 } else { 2 };
    let mut mt = [0u32; 624];
    mt[0] = 19650218;
    for i in 1..624 {
        mt[i] = 1812433253u32
            .wrapping_mul(mt[i - 1] ^ (mt[i - 1] >> 30))
            .wrapping_add(i as u32);
    }
    let (mut i, mut j) = (1usize, 0usize);
    for _ in 0..624 {
        mt[i] = (mt[i] ^ (mt[i - 1] ^ (mt[i - 1] >> 30)).wrapping_mul(1664525))
            .wrapping_add(key[j]).wrapping_add(j as u32);
        i += 1;
        j += 1;
        if i >= 624 { mt[0] = mt[623]; i = 1; }
        if j >= len { j = 0; }
    }
    for _ in 0..623 {
        mt[i] = (mt[i] ^ (mt[i - 1] ^ (mt[i - 1] >> 30)).wrapping_mul(1566083941))
            .wrapping_sub(i as u32);
        i += 1;
        if i >= 624 { mt[0] = mt[623]; i = 1; }
    }
    mt[0] = 0x80000000;
    for i in 0..624 {
        let y = (mt[i] & 0x80000000) | (mt[(i + 1) % 624] & 0x7fffffff);
        mt[i] = mt[(i + 397) % 624] ^ (y >> 1) ^ if y & 1 != 0 { 0x9908b0df } else { 0 };
    }
    fn temper(mut y: u32) -> u32 {
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c5680;
        y ^= (y << 15) & 0xefc60000;
        y ^ (y >> 18)
    }
    std::array::from_fn(|i| {
        let a = (temper(mt[2*i]) >> 5) as f64;
        let b = (temper(mt[2*i+1]) >> 6) as f64;
        (a * 67108864.0 + b) / 9007199254740992.0
    })
}

// Port of litter_template(kind=0) -> fallen_leaf(index, lod=0) in
// tools/colibri_moss_surface.py and tools/colibri_surface_compiler.py.
// The row data retains the original lobes, asymmetric wrinkles and rib.
fn fallen_leaf_profile(seed: u32, index: usize) -> (LeafRows, LeafStem) {
    use std::f64::consts::{PI, TAU};
    const DIMS: [(f64, f64); 10] = [
        (0.103, 0.026), (0.096, 0.030), (0.076, 0.033), (0.122, 0.038),
        (0.072, 0.027), (0.106, 0.055), (0.091, 0.037), (0.125, 0.023),
        (0.110, 0.014), (0.113, 0.049),
    ];
    let (length, width) = DIMS[index];
    let [a,b,c,d] = python_random4(u64::from(seed) + 1921 * index as u64);
    let curl = 0.006 + 0.016 * a;
    let skew = -0.022 + 0.044 * b;
    let phase = TAU * c;
    let side_ripple = 0.10 + 0.21 * d;
    let lobes = match index { 3 => 3.6, 5 => 2.45, 9 => 2.8, _ => 0.0 };
    let segments = if lobes > 0.0 { 12 } else { 8 };
    // Blender (x,y,z) -> benchmark (x,z,y).
    let center = |t: f64| {
        let s = (PI*t).sin();
        [skew*s, 0.006 + curl*(0.73*t.powi(4) + 0.38*(1.0-t).powi(6) + 0.30*s*s), (t-0.49)*length]
    };
    let rows = std::array::from_fn(|row| {
        let t = row.min(segments) as f64 / segments as f64;
        let [x,y,z] = center(t);
        if row >= segments {
            return [[x as f32, y as f32, z as f32, 0.0], [0.0, y as f32, y as f32, 0.0]];
        }
        let envelope = (PI*(0.035+0.965*t)).sin().max(0.0)
            .powf(if index == 2 || index == 6 { 0.58 } else { 0.90 });
        let silhouette = if lobes > 0.0 {
            0.73 + 0.25*(t*lobes*TAU-0.3).sin()
        } else {
            1.0 + side_ripple*0.35*(row as f64*2.7+phase).sin()
        };
        let w = width * envelope * silhouette;
        let offset = -0.22 * skew/length * (PI*t).cos() * w;
        let edge = |column: usize| {
            (y - 0.24*w + 0.5*curl*((3*row+column) as f64*0.82+phase).sin()).max(0.002)
        };
        [[x as f32, y as f32, z as f32, w as f32],
         [offset as f32, edge(0) as f32, edge(2) as f32, 0.0]]
    });
    let [x,y,z] = center(0.12);
    let stems = [
        [0.0, 0.004, (-length*0.63) as f32, 0.00055],
        [0.0, 0.006, (-length*0.52) as f32, 0.00075],
        [x as f32, y as f32, z as f32, 0.00034],
    ];
    (rows, stems)
}

pub fn precompute(seed: u32) -> Recipes {
    let profile = std::array::from_fn(|i| {
        let t = (i as f32 + 0.5) / 32.0;
        [
            width(t),
            (width(t + 0.001) - width(t - 0.001)) * 500.0,
            bow(t),
            (bow(t + 0.001) - bow(t - 0.001)) * 500.0,
        ]
    });
    let samples = std::array::from_fn(|i| {
        let f = i as f32;
        let theta = 2.39996323 * f;
        [
            theta.cos(),
            theta.sin(),
            (0.43 + f * 0.61803395).fract(),
            (0.23 + f * 0.7548777).fract(),
        ]
    });
    let shoots = std::array::from_fn(|i| {
        let h = seed.wrapping_add(11939).wrapping_add(i as u32 * 97);
        let upright = i < 7;
        [
            if upright {
                0.012 + 0.011 * unit(h)
            } else {
                0.0065 + 0.0055 * unit(h)
            },
            if upright {
                0.002 + 0.007 * unit(h + 1)
            } else {
                0.007 + 0.006 * unit(h + 1)
            },
            0.014 + 0.009 * unit(h + 2),
            0.0007 + 0.00084 * unit(h + 3),
        ]
    });
    let codes = [
        0x537025, 0x5a7431, 0x77943a, 0x426431, 0x8b9b42, 0x527b2b, 0x455b2b, 0x718445, 0x8b623b,
        0x67452f, 0x986039, 0x77633b, 0x607a35, 0x8b8952, 0x665445, 0x4b3b2e,
    ];
    let pigment = codes.map(|rgb| {
        [
            ((rgb >> 16) & 255) as f32 / 255.0,
            ((rgb >> 8) & 255) as f32 / 255.0,
            (rgb & 255) as f32 / 255.0,
            0.84,
        ]
    });
    let orientation = std::array::from_fn(|i| {
        let a = TAU * i as f32 / 64.0;
        [a.cos(), a.sin(), 0.0, 0.0]
    });
    let leaves: [(LeafRows, LeafStem); 10] = std::array::from_fn(|i| fallen_leaf_profile(seed, i));
    Recipes {
        profile,
        samples,
        orientation,
        shoots,
        pigment,
        leaf_rows: leaves.map(|entry| entry.0),
        leaf_stems: leaves.map(|entry| entry.1),
    }
}

/// Small periodic pigment, fibre relief and local occlusion lookup. No
/// directional lighting is stored in either this tile or the material table.
pub fn felt(seed: u32) -> Vec<u8> {
    let n = FELT_SIDE as usize;
    let mut out = vec![0; n * n * 4];
    let mut hills = vec![0.0f32; n * n];
    for i in 0..3180_u32 {
        let key = seed.wrapping_add(i.wrapping_mul(0x51de_639b));
        let x = (hash(key) % FELT_SIDE) as i32;
        let z = (hash(key ^ 17) % FELT_SIDE) as i32;
        let (sin, cos) = (TAU * unit(key ^ 29)).sin_cos();
        let size = 1.0 + 2.8 * unit(key ^ 37);
        for b in -4..=4 {
            for a in -4..=4 {
                let t = (a as f32 * cos + b as f32 * sin) / size;
                let v = (b as f32 * cos - a as f32 * sin) / (0.65 + 0.29 * size);
                let profile = (1.0 - t.abs().powf(1.45) - v * v).max(0.0);
                let at = (z + b).rem_euclid(n as i32) as usize * n
                    + (x + a).rem_euclid(n as i32) as usize;
                hills[at] = hills[at].max(profile * (0.4 + 0.6 * unit(key ^ 83)));
            }
        }
    }
    for (i, dst) in out.chunks_exact_mut(4).enumerate() {
        let h = hills[i];
        let f = unit(seed ^ i as u32);
        *<&mut [u8; 4]>::try_from(dst).unwrap() = [
            (90.0 + 118.0 * h + 38.0 * f) as u8,
            (h * 255.0) as u8,
            (148.0 + 99.0 * h) as u8,
            (188.0 + 53.0 * f) as u8,
        ];
    }
    out
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
}

pub struct TriangleLibrary {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u16>,
    pub ranges: [std::ops::Range<u32>; 4],
}

/// Conventional mesh comparison only. The procedural paths never create or
/// read these buffers. All four species share a static indexed mesh library.
pub fn triangle_library() -> TriangleLibrary {
    let mut lib = TriangleLibrary {
        vertices: Vec::new(),
        indices: Vec::new(),
        ranges: Default::default(),
    };
    for kind in 0..4 {
        let start = lib.indices.len();
        match kind {
            0 => {
                for j in 0..7 {
                    let a = 2.39996323 * j as f32;
                    let dir = Vec3::new(a.cos(), 0.0, a.sin());
                    surface(&mut lib, 3, 2, |t, u| {
                        dir * (0.003 + 0.019 * t)
                            + Vec3::Y * (0.003 + 0.008 * t - 0.003 * t * t)
                            + dir.cross(Vec3::Y) * (u * 0.0026 * width(t))
                    });
                }
                surface(&mut lib, 4, 4, |t, u| {
                    let a = u * PI;
                    Vec3::new(
                        0.008 * t * t + 0.00043 * a.cos(),
                        t * 0.022,
                        0.00043 * a.sin(),
                    )
                });
            }
            1 => surface(&mut lib, 5, 2, |t, u| {
                Vec3::new(
                    0.033 * u * width(t),
                    0.003 + 0.016 * bow(t) - 0.005 * u.abs() * width(t),
                    0.090 * (t - 0.5),
                )
            }),
            2 => {
                for j in 0..5 {
                    let a = 2.39996323 * j as f32;
                    let dir = Vec3::new(a.cos(), 0.0, a.sin());
                    surface(&mut lib, 5, 2, |t, u| {
                        dir * (0.011 * t + 0.068 * t * t)
                            + Vec3::Y * (0.16 * t - 0.081 * t * t - 0.013 * t * t * t)
                            + dir.cross(Vec3::Y) * (u * 0.004 * width(t))
                    });
                }
            }
            _ => {
                for branch in [0, 1] {
                    surface(&mut lib, 6, 5, |t, u| {
                        let a = u * PI;
                        let r = 0.006 * (1.0 - 0.74 * t) * if branch == 0 { 1.0 } else { 0.63 };
                        Vec3::new(
                            0.015 * width(t) + r * a.cos(),
                            0.008 + 0.012 * width(t) + r * a.sin(),
                            0.19 * (t - 0.5),
                        ) + if branch == 0 {
                            Vec3::ZERO
                        } else {
                            Vec3::new(0.055 * t, 0.0, 0.015 - 0.125 * t)
                        }
                    });
                }
            }
        }
        lib.ranges[kind] = start as u32..lib.indices.len() as u32;
    }
    lib
}

fn surface(lib: &mut TriangleLibrary, rows: u16, cols: u16, uv: impl Fn(f32, f32) -> Vec3) {
    let base = lib.vertices.len() as u16;
    for r in 0..=rows {
        let t = (r as f32 / rows as f32).clamp(0.001, 0.999);
        for c in 0..=cols {
            let u = 2.0 * c as f32 / cols as f32 - 1.0;
            let position = uv(t, u);
            let dir = uv(t + 0.0005, u) - uv(t - 0.0005, u);
            let cross = uv(t, u + 0.0005) - uv(t, u - 0.0005);
            let n = cross.cross(dir).normalize_or_zero();
            lib.vertices.push(Vertex {
                position: position.to_array(),
                normal: n.to_array(),
            });
            if r < rows && c < cols {
                let a = base + r * (cols + 1) + c;
                lib.indices.extend_from_slice(&[
                    a,
                    a + 1,
                    a + cols + 2,
                    a,
                    a + cols + 2,
                    a + cols + 1,
                ]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn litter_rng_matches_cpython() {
        let cases = [
            (238061u64 + 1921 * 3, [0.588284943533618, 0.4493754237596843, 0.3407821903534406, 0.17204757895025846]),
            (u64::from(u32::MAX) + 1921 * 9, [0.15567992959588595, 0.4944152864028265, 0.6152918120382475, 0.3756669686592511]),
        ];
        for (seed, reference) in cases {
            assert_eq!(python_random4(seed), reference);
        }
    }

    #[test]
    fn litter_control_rows_match_python_lod0() {
        let (rows, _) = fallen_leaf_profile(DEFAULT_SEED, 3);
        let reference = [-0.0019290554, 0.010120904, -0.019113334, 0.032302294, 0.00006487544, 0.002, 0.009071390];
        for (actual, expected) in rows[4].iter().flatten().take(7).zip(reference) {
            assert!((*actual - expected).abs() < 1e-7, "{actual} != {expected}");
        }
        let (willow, _) = fallen_leaf_profile(DEFAULT_SEED, 8);
        assert!((willow[2][0][3] - 0.011372463).abs() < 1e-7);
        assert_eq!(willow[8][0][3], 0.0);
    }

    #[test]
    fn coverage_calibration_is_ordered() {
        let values = [30, 60, 90, 98].map(|p| threshold(DEFAULT_SEED, p));
        assert!(values.windows(2).all(|p| p[0] > p[1]));
        assert!((measured_coverage(DEFAULT_SEED, values[2], 5) - 90.0).abs() < 4.0);
    }
}
