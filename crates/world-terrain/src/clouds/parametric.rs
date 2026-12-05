//! Seeded isolated-cloud morphology in a planet-fixed tangent box.

use std::{f32::consts::TAU, sync::Arc, time::Instant};

use bevy::{prelude::*, render::render_resource::ShaderType};

use super::reference_volume::Placement;

const GRID: u32 = 12;
const CELLS: usize = GRID.pow(3) as usize;
const BASE_MARGIN: f32 = 36.0;

#[derive(Clone, Copy, Debug)]
struct Parameters {
    seed: u64,
    width: f32,
    height: f32,
    convection: f32,
    major: u32,
    spread: f32,
    depth: u32,
    base: f32,
    shear: f32,
    extinction: f32,
    erosion: f32,
    stage: f32,
    micro: bool,
    analytic: u32,
}

impl Parameters {
    fn from_env() -> Self {
        let style = match std::env::var("IGOR_CLOUD_STYLE").as_deref() {
            Ok("humilis") => "humilis",
            Ok("congestus") => "congestus",
            Ok("dissipating") => "dissipating",
            _ => "mediocris",
        };
        let mut p = Self::preset(style);
        p.seed = setting("IGOR_CLOUD_SEED", p.seed);
        p.width = scalar("WIDTH", p.width, 500.0, 9000.0);
        p.height = scalar("HEIGHT", p.height, 200.0, 7500.0);
        p.convection = scalar("CONVECTION", p.convection, 0.0, 1.0);
        p.major = setting("IGOR_CLOUD_PARAM_MAJOR", p.major).clamp(2, 8);
        p.spread = scalar("SPREAD", p.spread, 0.38, 1.18);
        p.depth = setting("IGOR_CLOUD_PARAM_DEPTH", p.depth).min(3);
        p.base = scalar("BASE", p.base, 200.0, 8000.0);
        p.shear = scalar("SHEAR", p.shear, -0.26, 0.26);
        p.extinction = scalar("EXTINCTION", p.extinction, 0.001, 0.18);
        p.erosion = scalar("EROSION", p.erosion, 0.0, 2.0);
        p.stage = scalar("STAGE", p.stage, 0.0, 1.0);
        p.micro = setting("IGOR_CLOUD_PARAM_MICRO", u32::from(p.micro)) != 0;
        // 1: exact additive light integrals; 2: same additive field with
        // ordinary light quadrature. Zero leaves the authored field intact.
        p.analytic = setting("IGOR_CLOUD_PARAM_ANALYTIC", 0u32).min(2);
        if p.analytic != 0 {
            p.shear = 0.0;
            p.micro = false;
        }
        info!("Colibri parametric {style}: {p:?}");
        p
    }

    fn preset(style: &str) -> Self {
        let (width, height, convection, major, spread, shear, erosion, stage) = match style {
            "humilis" => (2850.0, 870.0, 0.26, 5, 1.03, 0.045, 0.76, 0.56),
            "congestus" => (3750.0, 3200.0, 0.94, 4, 0.97, 0.10, 0.86, 0.68),
            "dissipating" => (3400.0, 1500.0, 0.41, 5, 1.10, 0.22, 1.46, 0.96),
            _ => (3200.0, 1860.0, 0.62, 4, 1.0, 0.085, 0.92, 0.64),
        };
        Self {
            seed: 42,
            width,
            height,
            convection,
            major,
            spread,
            depth: 3,
            base: 1250.0,
            shear,
            extinction: 0.056,
            erosion,
            stage,
            micro: true,
            analytic: 0,
        }
    }
}

fn setting<T: std::str::FromStr>(name: &str, fallback: T) -> T {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(fallback)
}

fn scalar(name: &str, fallback: f32, min: f32, max: f32) -> f32 {
    let value = setting(&format!("IGOR_CLOUD_PARAM_{name}"), fallback);
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

// SplitMix64. Draws depend on the authored seed and hierarchy only.
struct Random(u64);

impl Random {
    fn unit(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
        ((x ^ (x >> 31)) >> 40) as f32 * (1.0 / 16_777_216.0)
    }

    fn range(&mut self, min: f32, max: f32) -> f32 {
        min + (max - min) * self.unit()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Billow {
    center: Vec3,
    radius: Vec3,
    yaw: f32,
    weight: f32,
}

impl Billow {
    fn to_cloud(self, v: Vec3) -> Vec3 {
        let (s, c) = self.yaw.sin_cos();
        Vec3::new(c * v.x - s * v.y, s * v.x + c * v.y, v.z)
    }

    fn bounds(self) -> Vec3 {
        let (s, c) = self.yaw.sin_cos();
        let x = self.radius.x;
        let y = self.radius.y;
        Vec3::new((c * x).hypot(s * y), (s * x).hypot(c * y), self.radius.z)
    }

    fn expand(
        self,
        random: &mut Random,
        level: u32,
        vigor: f32,
        aspect: f32,
        billows: &mut Vec<Self>,
    ) {
        // Stratified azimuth with random gaps. Children lean out of the parent
        // and favor its upper shoulder. Nested buds are smaller and stronger
        // locally so they remain visible near the parent's dilute edge.
        let count = if level == 0 {
            4 + (random.unit() * 4.0) as u32
        } else {
            2 + (random.unit() * 3.0) as u32
        };
        let phase = random.range(0.0, TAU);
        for i in 0..count {
            let azimuth = phase + TAU * (i as f32 + random.range(-0.43, 0.43)) / count as f32;
            let z = random.range(if level == 0 { -0.25 } else { -0.60 }, 0.93);
            let r = (1.0 - z * z).sqrt();
            let axis = Vec3::new(r * azimuth.cos(), r * azimuth.sin(), z);
            let reach = random.range(0.73, 0.94);
            let offset = self.to_cloud(self.radius * axis * reach);
            let scale = random.range(0.28, 0.55);
            let mut radius = self.radius
                * scale
                * Vec3::new(
                    random.range(0.78, 1.27),
                    random.range(0.77, 1.22),
                    random.range(0.78, 1.22),
                );
            let horizontal = aspect * (radius.x * radius.y).sqrt();
            radius.z = radius.z.clamp(0.64 * horizontal, 1.36 * horizontal);
            billows.push(Self {
                center: self.center + offset,
                radius,
                yaw: self.yaw + random.range(-0.8, 0.8),
                weight: random.range(0.47, 0.77)
                    * vigor
                    * (0.32 + 0.68 * smooth(0.12, 0.68, self.weight)),
            });
        }
    }
}

fn skeleton(p: Parameters) -> (Vec<Billow>, Vec2, Vec3) {
    let mut random = Random(p.seed);
    let angle = random.range(0.0, TAU);
    let along = Vec2::from_angle(angle);
    let across = along.perp();
    let wind = Vec2::from_angle(random.range(0.0, TAU));
    let noise = Vec3::new(random.unit(), random.unit(), random.unit());
    let bend = random.range(-0.22, 0.22);
    let breadth = random.range(0.30, 0.72);
    let age = p.stage;
    let decay = smooth(0.69, 1.0, age);
    let growth = 0.45 + 0.55 * smooth(0.0, 0.65, age);
    let vertical = growth * (1.0 - 0.42 * decay);
    let dominant = random.range(0.0, p.major as f32) as u32;

    let deck = Billow {
        center: (across * bend * 0.3).extend(0.025 + 0.15 * decay),
        radius: Vec3::new(0.49 * p.spread, 0.24 + breadth * 0.17, 0.20 + 0.07 * growth),
        yaw: angle,
        weight: 0.70 * (1.0 - 0.79 * decay),
    };
    let mut billows = vec![deck];
    let mut shoulders = Vec::new();
    for i in 0..p.major {
        let u = (i as f32 + random.range(-0.27, 0.27)) / (p.major - 1) as f32;
        let x = (u - 0.5) * random.range(0.53, 0.73) * p.spread;
        let y = (bend * (1.0 - (2.0 * u - 1.0).powi(2)) + breadth * random.range(-0.42, 0.42))
            * p.spread;
        let foot = along * x + across * y;
        let wide = random.range(0.128, 0.235) * (1.0 + 0.15 * decay);
        let depth = wide * random.range(0.70, 1.34);
        let vigor = if i == dominant {
            1.0
        } else {
            random.range(0.40, 0.86)
        };
        let loft = (0.47 + 0.48 * p.convection) * (0.56 + 0.44 * vigor) * vertical;
        let yaw = angle + random.range(-0.68, 0.68);
        let evaporation = random.range(0.43, 0.97);
        let retention = if i == dominant { 0.52 } else { 1.0 };
        let dry = (1.0 - decay * evaporation * retention) * (0.62 + 0.38 * growth);
        let lean = Vec2::from_angle(random.range(0.0, TAU)) * random.range(0.075, 0.19);
        let flank = Vec2::from_angle(yaw + std::f32::consts::FRAC_PI_2 * random.range(0.7, 1.5))
            * random.range(-0.27, 0.27);
        let apron = Billow {
            center: (foot + flank).extend(0.13 + 0.23 * loft + 0.10 * decay),
            radius: Vec3::new(1.03 * wide, 1.20 * depth, 0.14 + 0.16 * loft),
            yaw: yaw + 0.60,
            weight: random.range(0.64, 0.91) * dry,
        };
        billows.push(apron);
        shoulders.push(apron);
        billows.push(Billow {
            center: foot.extend(0.048 + decay * random.range(0.0, 0.18)),
            radius: Vec3::new(1.52 * wide, 1.46 * depth, 0.14 + 0.09 * loft),
            yaw,
            weight: random.range(0.57, 0.85) * dry,
        });
        let trunk = Billow {
            center: (foot + lean * 0.35).extend(loft * 0.37),
            radius: Vec3::new(wide * 1.29, depth * 1.24, loft * 0.42 + 0.070),
            yaw: yaw + 0.22,
            weight: random.range(0.78, 1.10) * dry,
        };
        billows.push(trunk);
        shoulders.push(trunk);
        let crown = Billow {
            center: (foot + lean).extend(loft * 0.79),
            radius: Vec3::new(
                wide * random.range(0.82, 1.20),
                depth * random.range(0.82, 1.21),
                loft * random.range(0.20, 0.29) + 0.062,
            ),
            yaw: yaw - 0.45,
            weight: random.range(0.77, 1.14) * dry,
        };
        let collar = Billow {
            center: (foot + 0.72 * lean - 0.43 * flank).extend(loft * 0.63),
            radius: Vec3::new(wide * 1.07, depth * 1.16, loft * 0.24 + 0.055),
            yaw: yaw + 0.70,
            weight: random.range(0.68, 0.90) * dry,
        };
        billows.extend([collar, crown]);
        shoulders.extend([collar, crown]);
    }

    // Always consume the same random choices for a given seed at a given
    // hierarchy depth. Stage alters coefficients, not branch membership.
    let mut parents = shoulders;
    for level in 0..p.depth {
        let begin = billows.len();
        for parent in parents {
            parent.expand(
                &mut random,
                level,
                (0.86 + 0.14 * growth) * (1.0 - 0.37 * decay),
                p.width / p.height,
                &mut billows,
            );
        }
        // Branch only a seed-dependent subset of the buds to keep their
        // distribution patchy and the smallest accents inexpensive.
        parents = billows[begin..]
            .iter()
            .copied()
            .filter(|_| random.unit() < 0.55)
            .collect();
    }
    (billows, wind * p.shear, noise)
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[derive(ShaderType)]
pub(super) struct Layout {
    dimensions: Vec4,
    weather: Vec4,
    noise: Vec4,
    grid_min: Vec4,
    grid_scale: Vec4,
    cells: [UVec2; CELLS],
    #[shader(size(runtime))]
    records: Vec<UVec4>,
}

pub(super) fn generate() -> (Arc<Layout>, Placement) {
    let p = Parameters::from_env();
    let start = Instant::now();
    let (billows, shear, noise) = skeleton(p);
    let layout = compile(p, &billows, shear, noise);
    let low = layout.grid_min.truncate();
    let high = low + Vec3::splat(GRID as f32) / layout.grid_scale.truncate();
    let t = high.z.clamp(0.0, 1.15);
    let shift = shear * t * (0.32 + 0.68 * t);
    let half = (high.xy() + shift.max(Vec2::ZERO)).max(-low.xy() - shift.min(Vec2::ZERO));
    let size = (2.0 * p.width * half).extend(BASE_MARGIN + p.height * high.z);
    let placement = Placement::palm_coast(size, f64::from(p.base - BASE_MARGIN), 3_300.0);
    let bytes = 5 * 16 + CELLS * 8 + layout.records.len() * 16;
    info!(
        "Colibri parametric morphology: {} kernels, {} coefficient bytes, {bytes} indexed GPU bytes, {:.3} ms",
        billows.len(),
        billows.len() * 48,
        start.elapsed().as_secs_f64() * 1e3
    );
    (Arc::new(layout), placement)
}

fn compile(p: Parameters, billows: &[Billow], shear: Vec2, noise: Vec3) -> Layout {
    let low = billows.iter().fold(Vec3::splat(f32::INFINITY), |bound, b| {
        bound.min(b.center - b.bounds())
    }) - 0.001;
    let high = billows
        .iter()
        .fold(Vec3::splat(f32::NEG_INFINITY), |bound, b| {
            bound.max(b.center + b.bounds())
        })
        + 0.001;
    let grid_scale = Vec3::splat(GRID as f32) / (high - low);
    let cell_of = |v: Vec3| {
        ((v - low) * grid_scale)
            .as_uvec3()
            .min(UVec3::splat(GRID - 1))
    };
    let mut index: Vec<Vec<u32>> = vec![Vec::new(); CELLS];
    let mut records = Vec::new();
    let bits = |v: Vec4| UVec4::from_array(v.to_array().map(f32::to_bits));
    for (i, b) in billows.iter().enumerate() {
        let (s, c) = b.yaw.sin_cos();
        records.extend([
            bits(b.center.extend(b.weight)),
            bits(b.radius.recip().extend(0.0)),
            bits(Vec4::new(c, s, 0.0, 0.0)),
        ]);
        let a = cell_of(b.center - b.bounds());
        let b = cell_of(b.center + b.bounds());
        for z in a.z..=b.z {
            for y in a.y..=b.y {
                for x in a.x..=b.x {
                    index[(x + GRID * (y + GRID * z)) as usize].push((3 * i) as u32);
                }
            }
        }
    }
    let base_index = 4 * records.len() as u32;
    let mut cursor = base_index;
    let cells = std::array::from_fn(|i| {
        let count = index[i].len() as u32;
        let range = UVec2::new(cursor, cursor + count);
        cursor += count;
        range
    });
    let mut indices = index.into_iter().flatten();
    for _ in 0..(cursor - base_index).div_ceil(4) {
        records.push(UVec4::from_array(std::array::from_fn(|_| {
            indices.next().unwrap_or(0)
        })));
    }
    Layout {
        dimensions: Vec4::new(p.width, p.height, BASE_MARGIN, p.extinction),
        weather: Vec4::new(shear.x, shear.y, p.erosion, smooth(0.69, 1.0, p.stage)),
        noise: noise.extend(if p.micro { 1.0 } else { 0.0 }),
        grid_min: low.extend(p.analytic as f32),
        grid_scale: grid_scale.extend(0.0),
        cells,
        records,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hierarchy_is_seeded_and_stage_preserves_its_topology() {
        let mut p = Parameters::preset("mediocris");
        let (mature, wind, noise) = skeleton(p);
        assert_eq!(skeleton(p), (mature.clone(), wind, noise));
        p.depth = 0;
        let (macro_only, _, _) = skeleton(p);
        assert_eq!(&mature[..macro_only.len()], macro_only);
        p.depth = 3;
        p.stage = 0.96;
        let (fading, _, _) = skeleton(p);
        assert_eq!(mature.len(), fading.len());
        assert_ne!(mature, fading);
        assert!(
            fading.iter().map(|b| b.weight).sum::<f32>() < mature.iter().map(|b| b.weight).sum()
        );
        p.seed += 1;
        assert_ne!(skeleton(p).0, fading);
    }

    // CPU mirror of the shader's exact clipped quartic integral. This is
    // deliberately independent of the existing point-sampling function.
    fn kernel_integral(e: Vec3, v: Vec3, distance: f32, weight: f32) -> f32 {
        let speed2 = v.length_squared();
        if speed2 <= 0.0 {
            return weight * (1.0 - e.length_squared()).max(0.0).powi(2) * distance;
        }
        let center_t = -e.dot(v) / speed2;
        let h = 1.0 - (e + v * center_t).length_squared();
        if h <= 0.0 {
            return 0.0;
        }
        let half = (h / speed2).sqrt();
        let lo = 0.0_f32.max(center_t - half);
        let hi = distance.min(center_t + half);
        if hi <= lo {
            return 0.0;
        }
        let u = (((lo - center_t) + (hi - center_t)) / (2.0 * half)).clamp(-1.0, 1.0);
        let d2 = ((hi - lo) / (2.0 * half)).powi(2);
        let k = 1.0 - u * u - d2 / 3.0;
        weight * h * h * (hi - lo)
            * (k * k + (4.0 / 3.0) * u * u * d2 + (4.0 / 45.0) * d2 * d2)
    }

    #[test]
    fn exact_kernel_chords_and_clipping() {
        let integral = kernel_integral(-Vec3::X, Vec3::X, 2.0, 1.0);
        assert!((integral - 16.0 / 15.0).abs() < 1e-6);
        assert!((kernel_integral(Vec3::ZERO, Vec3::X, 1.0, 1.0) - 8.0 / 15.0).abs() < 1e-6);
        assert_eq!(kernel_integral(Vec3::Y, Vec3::X, 2.0, 1.0), 0.0);
        assert_eq!(kernel_integral(Vec3::X * 2.0, Vec3::X, 2.0, 1.0), 0.0);
        assert_eq!(kernel_integral(Vec3::ZERO, Vec3::ZERO, 3.0, 2.0), 6.0);
        let first = kernel_integral(-Vec3::X, Vec3::X, 0.7, 1.0);
        let second = kernel_integral(-Vec3::X + Vec3::X * 0.7, Vec3::X, 1.3, 1.0);
        assert!((first + second - integral).abs() < 1e-6);
    }

    #[test]
    fn exact_kernel_matches_dense_midpoint_quadrature() {
        let mut random = Random(231);
        let steps = 8192;
        for _ in 0..256 {
            let e = Vec3::new(random.range(-1.5, 1.5), random.range(-1.5, 1.5), random.range(-1.5, 1.5));
            let v = Vec3::new(random.range(-0.2, 0.2), random.range(-0.2, 0.2), random.range(-0.2, 0.2));
            let distance = random.range(0.1, 12.0);
            let weight = random.range(0.1, 2.0);
            let dt = distance / steps as f32;
            let numerical: f64 = (0..steps).map(|i| {
                let q = e + v * ((i as f32 + 0.5) * dt);
                f64::from(weight * (1.0 - q.length_squared()).max(0.0).powi(2) * dt)
            }).sum();
            let exact = f64::from(kernel_integral(e, v, distance, weight));
            assert!((exact - numerical).abs() < 2e-5 * numerical.max(1.0),
                "e={e:?} v={v:?} distance={distance} exact={exact} numerical={numerical}");
        }
    }

    #[test]
    fn grid_matches_an_unindexed_kernel_sum() {
        for (i, style) in ["humilis", "mediocris", "congestus", "dissipating"]
            .into_iter()
            .enumerate()
        {
            let mut p = Parameters::preset(style);
            p.seed += i as u64;
            let (billows, shear, noise) = skeleton(p);
            let layout = compile(p, &billows, shear, noise);
            let low = layout.grid_min.truncate();
            let cell_size = layout.grid_scale.truncate().recip();
            let mut random = Random(p.seed + 20);
            for i in 0..CELLS {
                let cell = UVec3::new(
                    i as u32 % GRID,
                    i as u32 / GRID % GRID,
                    i as u32 / GRID.pow(2),
                );
                let sample = low
                    + (cell.as_vec3() + Vec3::new(random.unit(), random.unit(), random.unit()))
                        * cell_size;
                let sum = |b: Billow| {
                    let d = sample - b.center;
                    let (s, c) = b.yaw.sin_cos();
                    let v = Vec3::new(c * d.x + s * d.y, -s * d.x + c * d.y, d.z) / b.radius;
                    let k = (1.0 - v.length_squared()).max(0.0);
                    b.weight * k * k
                };
                let range = layout.cells[i];
                let indexed: f32 = (range.x..range.y)
                    .map(|j| {
                        sum(billows
                            [layout.records[(j / 4) as usize][(j % 4) as usize] as usize / 3])
                    })
                    .sum();
                let full: f32 = billows.iter().copied().map(sum).sum();
                assert_eq!(indexed, full, "{style}, cell {cell:?}");
            }
        }
    }
}
