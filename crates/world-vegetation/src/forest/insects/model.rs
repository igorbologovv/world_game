//! Analytic surfaces in meters, with the head toward +Z and the back toward +Y.

use std::{
    f32::consts::{PI, TAU},
    sync::Arc,
};

use bevy::prelude::*;
use igor_renderer::plant_gpu::{PlantGeometry, PlantPoint};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Bee,
    Dragonfly,
}

impl Kind {
    pub(super) const fn variants(self) -> usize {
        match self {
            Self::Bee => 3,
            Self::Dragonfly => 4,
        }
    }
}

pub(super) struct Model {
    pub(super) thorax: Arc<PlantGeometry>,
    pub(super) head: Arc<PlantGeometry>,
    pub(super) abdomen: Arc<PlantGeometry>,
    pub(super) legs: Arc<PlantGeometry>,
    pub(super) hinges: [Vec3; 4],
}

pub(super) struct Models {
    pub(super) bodies: Vec<Model>,
    pub(super) wings: [Arc<PlantGeometry>; 2],
}

#[derive(Clone, Copy)]
struct Form {
    kind: Kind,
    variant: usize,
    primary: Vec3,
    accent: Vec3,
    dark: Vec3,
    thorax: Vec3,
    head: Vec3,
    abdomen: Vec3,
    eye: Vec3,
}

impl Form {
    fn new(kind: Kind, variant: usize) -> Self {
        let ((primary, accent, dark), (thorax, head, abdomen, eye)) = match kind {
            Kind::Bee => (
                [
                    // Amber honeybee, buff-tailed bumblebee, red-tailed bumblebee.
                    (
                        [0.76, 0.30, 0.042],
                        [0.98, 0.64, 0.24],
                        [0.045, 0.021, 0.012],
                    ),
                    (
                        [0.96, 0.62, 0.063],
                        [0.83, 0.81, 0.61],
                        [0.020, 0.015, 0.012],
                    ),
                    (
                        [0.78, 0.45, 0.040],
                        [0.87, 0.125, 0.028],
                        [0.028, 0.019, 0.014],
                    ),
                ][variant],
                [
                    (
                        [0.012, 0.012, 0.016],
                        [0.0075, 0.008, 0.008],
                        [0.013, 0.012, 0.025],
                        [0.0038, 0.0061, 0.0058],
                    ),
                    (
                        [0.018, 0.016, 0.019],
                        [0.009, 0.010, 0.010],
                        [0.019, 0.016, 0.027],
                        [0.0045, 0.0071, 0.0065],
                    ),
                    (
                        [0.016, 0.015, 0.018],
                        [0.0085, 0.009, 0.009],
                        [0.017, 0.015, 0.025],
                        [0.0043, 0.0068, 0.0063],
                    ),
                ][variant],
            ),
            Kind::Dragonfly => (
                [
                    // Emerald, sapphire, copper and violet.
                    (
                        [0.027, 0.49, 0.21],
                        [0.44, 0.82, 0.24],
                        [0.012, 0.066, 0.038],
                    ),
                    (
                        [0.026, 0.29, 0.74],
                        [0.18, 0.75, 0.83],
                        [0.012, 0.033, 0.10],
                    ),
                    (
                        [0.69, 0.23, 0.053],
                        [0.94, 0.54, 0.19],
                        [0.11, 0.028, 0.020],
                    ),
                    (
                        [0.37, 0.087, 0.58],
                        [0.80, 0.37, 0.78],
                        [0.083, 0.024, 0.085],
                    ),
                ][variant],
                (
                    [0.011, 0.014, 0.024],
                    [0.013, 0.011, 0.012],
                    [0.007, 0.0071, 0.075],
                    [0.011, 0.013, 0.012],
                ),
            ),
        };
        Self {
            kind,
            variant,
            primary: primary.into(),
            accent: accent.into(),
            dark: dark.into(),
            thorax: thorax.into(),
            head: head.into(),
            abdomen: abdomen.into(),
            eye: eye.into(),
        }
    }

    fn abdomen_color(self, t: f32, angle: f32) -> Vec3 {
        if self.kind == Kind::Dragonfly {
            let edge = (t * 10.0).fract();
            let joint = 1.0 - smoothstep(0.03, 0.18, edge);
            let stripe = smoothstep(0.81, 0.995, angle.sin());
            return self
                .primary
                .lerp(self.accent, stripe * 0.56)
                .lerp(self.dark, joint * 0.75);
        }
        let band = match self.variant {
            0 => {
                smoothstep(0.06, 0.18, (t * 5.2).fract())
                    * (1.0 - smoothstep(0.52, 0.72, (t * 5.2).fract()))
                    * (1.0 - smoothstep(0.76, 0.95, t))
            }
            1 => 1.0 - smoothstep(0.20, 0.28, t),
            _ => (1.0 - smoothstep(0.15, 0.23, t)) * 0.60,
        };
        let tail = smoothstep(0.60, 0.69, t) * f32::from(self.variant != 0);
        self.dark.lerp(self.primary, band).lerp(self.accent, tail)
    }

    fn abdomen_surface(self, t: f32, angle: f32) -> (Vec3, Vec3) {
        let length = self.abdomen.z * 2.0;
        let width = match self.kind {
            Kind::Bee => {
                let bulge = (PI * (t * 0.89 + 0.11)).sin().max(0.0).powf(0.63) * (1.18 - 0.37 * t);
                bulge * (0.955 + 0.045 * (TAU * t * 5.2).cos())
            }
            Kind::Dragonfly => {
                let joint = (t * 10.0).fract();
                let plate = 0.76 + 0.24 * smoothstep(0.0, 0.20, joint);
                let taper = 0.46 + 0.54 * (1.0 - t).powi(3) + 0.14 * smoothstep(0.77, 0.98, t);
                plate * taper
            }
        };
        let (sin, cos) = angle.sin_cos();
        let profile = Vec3::new(cos * self.abdomen.x, sin * self.abdomen.y, 0.0);
        let point = profile * width + Vec3::new(0.0, -0.003 * t * t, -length * t);
        let normal = Vec3::new(
            cos / self.abdomen.x,
            sin / self.abdomen.y,
            -t.powi(6) * 55.0,
        );
        (point, normal.normalize())
    }
}

const MATTE: u32 = 0;
const SHELL: u32 = 1;
const EYE: u32 = 2;
const MEMBRANE: u32 = 3;
const VEIN: u32 = 4;
const METAL: u32 = 5;

#[derive(Clone, Copy)]
struct Sample {
    point: Vec3,
    normal: Vec3,
    color: Vec3,
    material: u32,
    coverage: f32,
}

impl Sample {
    fn new(point: Vec3, normal: Vec3, color: Vec3, material: u32) -> Self {
        Self {
            point,
            normal,
            color,
            material,
            coverage: 1.0,
        }
    }
}

#[derive(Default)]
struct Cloud(Vec<Sample>);

impl Cloud {
    fn sample(&mut self, count: usize, mut surface: impl FnMut(f32, f32, f32) -> Sample) {
        let start = self.0.len() as u32;
        self.0.extend((0..count as u32).map(|i| {
            let key = (i + start).wrapping_mul(0x9e3779b9);
            surface(unit(key ^ 11), unit(key ^ 37), unit(key ^ 85))
        }));
    }

    fn ellipsoid(
        &mut self,
        count: usize,
        center: Vec3,
        radii: Vec3,
        material: u32,
        mut color: impl FnMut(Vec3, f32) -> Vec3,
    ) {
        self.sample(count, |u, v, r| {
            let direction = sphere(u, v);
            let (point, normal) = ellipsoid(center, radii, direction);
            Sample::new(point, normal, color(direction, r), material)
        });
    }

    fn tube(&mut self, count: usize, joints: &[Vec3], radius: f32, color: Vec3, material: u32) {
        let lengths: Vec<_> = joints
            .windows(2)
            .map(|pair| pair[0].distance(pair[1]))
            .collect();
        let length = lengths.iter().sum::<f32>();
        self.sample(count, |t, angle, shade| {
            let mut distance = t * length;
            let mut i = 0;
            while i + 1 < lengths.len() && distance > lengths[i] {
                distance -= lengths[i];
                i += 1;
            }
            let tangent = (joints[i + 1] - joints[i]).normalize();
            let axis = tangent.any_orthonormal_vector();
            let (sin, cos) = (TAU * angle).sin_cos();
            let normal = axis * cos + tangent.cross(axis) * sin;
            let taper = (1.0 - 0.88 * t) * (1.0 + 0.12 * (distance / lengths[i] * PI).sin());
            let point = joints[i] + tangent * distance + normal * radius * taper;
            Sample::new(point, normal, color * (0.8 + 0.36 * shade), material)
        });
    }

    fn hairs(
        &mut self,
        strands: usize,
        length: f32,
        mut root: impl FnMut(f32, f32) -> (Vec3, Vec3, Vec3),
    ) {
        for i in 0..strands as u32 {
            let seed = i.wrapping_mul(0x85ebca6b);
            let (point, normal, color) = root(unit(seed ^ 112), unit(seed ^ 201));
            let axis = normal.any_orthonormal_vector();
            let side = axis * (unit(seed ^ 196) - 0.5);
            let length = length * (0.35 + 0.80 * unit(seed ^ 59));
            for step in 1..=5 {
                let t = step as f32 * 0.2;
                let tip = point + (normal * t + (side + Vec3::NEG_Z * 0.5) * t * t) * length;
                self.0
                    .push(Sample::new(tip, axis, color * (0.65 + 0.50 * t), MATTE));
            }
        }
    }

    fn finish(mut self, area: f32) -> Arc<PlantGeometry> {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for sample in &self.0 {
            min = min.min(sample.point);
            max = max.max(sample.point);
        }
        let extent = (max - min).max(Vec3::splat(1e-6));
        // Shuffle across surfaces so every projected-density prefix includes the appendages
        // and contains the same relative mix of skin, hairs, veins and membrane.
        for i in (1..self.0.len()).rev() {
            let j = hash((i as u32).wrapping_mul(0x85ebca6b)) as usize % (i + 1);
            self.0.swap(i, j);
        }
        let q = |x: f32, steps: f32| (x.clamp(0.0, 1.0) * steps).round() as u32;
        let points = self
            .0
            .into_iter()
            .map(|sample| {
                let p = (sample.point - min) / extent;
                let n = sample.normal.normalize_or_zero() * 0.5 + Vec3::splat(0.5);
                let c = sample.color;
                PlantPoint([
                    q(p.x, 65535.0) | (q(p.y, 65535.0) << 16),
                    q(p.z, 65535.0),
                    q(n.x, 255.0)
                        | (q(n.y, 255.0) << 8)
                        | (q(n.z, 255.0) << 16)
                        | (sample.material << 24),
                    q(c.x, 255.0)
                        | (q(c.y, 255.0) << 8)
                        | (q(c.z, 255.0) << 16)
                        | (q(sample.coverage, 255.0) << 24),
                ])
            })
            .collect();
        Arc::new(PlantGeometry {
            points,
            min: igor_renderer::glam::Vec3::from_array(min.to_array()),
            extent: igor_renderer::glam::Vec3::from_array(extent.to_array()),
            area,
        })
    }
}

pub(super) fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846ca68b);
    x ^ (x >> 16)
}

pub(super) fn unit(x: u32) -> f32 {
    (hash(x) >> 8) as f32 / 16_777_216.0
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn sphere(u: f32, v: f32) -> Vec3 {
    let z = 2.0 * u - 1.0;
    let r = (1.0 - z * z).sqrt();
    let (sin, cos) = (TAU * v).sin_cos();
    Vec3::new(r * cos, r * sin, z)
}

fn ellipsoid(center: Vec3, radii: Vec3, direction: Vec3) -> (Vec3, Vec3) {
    (center + direction * radii, (direction / radii).normalize())
}

fn thorax(form: Form) -> Arc<PlantGeometry> {
    let mut cloud = Cloud::default();
    let tint = |n: Vec3, r: f32| {
        let shoulder = smoothstep(0.14, 0.72, n.y) * (0.38 + 0.62 * smoothstep(-0.3, 0.5, n.z));
        form.dark.lerp(form.primary, shoulder * 0.75) * (0.84 + 0.32 * r)
    };
    let material = if form.kind == Kind::Bee { SHELL } else { METAL };
    cloud.ellipsoid(4096, Vec3::ZERO, form.thorax, material, tint);
    if form.kind == Kind::Bee {
        let hair_length = if form.variant == 0 { 0.0026 } else { 0.0053 };
        cloud.hairs(
            if form.variant == 0 { 950 } else { 1900 },
            hair_length,
            |u, v| {
                let n = sphere(u, v);
                let (p, normal) = ellipsoid(Vec3::ZERO, form.thorax, n);
                let warm = 0.21 + 0.35 * smoothstep(-0.55, 0.8, n.y);
                (p, normal, tint(n, v).lerp(form.primary, warm))
            },
        );
    }
    cloud.finish(13.5 * form.thorax.x * form.thorax.z)
}

fn head(form: Form) -> Arc<PlantGeometry> {
    let mut cloud = Cloud::default();
    let bee = form.kind == Kind::Bee;
    cloud.ellipsoid(2400, Vec3::ZERO, form.head, SHELL, |n, r| {
        form.dark
            .lerp(form.primary, (n.y * 0.14 + 0.15) * (0.7 + 0.6 * r))
    });
    for side in [-1.0, 1.0] {
        let center = Vec3::new(
            side * form.head.x * 0.66,
            form.head.y * 0.26,
            form.head.z * 0.27,
        );
        let eye_color = if bee {
            Vec3::new(0.028, 0.019, 0.012)
        } else {
            form.dark.lerp(form.accent, 0.47)
        };
        cloud.sample(4000, |u, v, variation| {
            let direction = sphere(u, v);
            // Stagger the facets in latitude and taper the number of columns toward the poles.
            let row = direction.z.asin() * 10.0 + 20.0;
            let column = v * 42.0 * (1.0 - direction.z.powi(2)).sqrt().max(0.28)
                + row.floor().rem_euclid(2.0) * 0.5;
            let cell = Vec2::new(column.fract() - 0.5, row.fract() - 0.5);
            let edge = (cell.y.abs() * 1.6).max(cell.x.abs() + cell.y.abs() * 0.55);
            let facet = 1.0 - smoothstep(0.47, 0.73, edge);
            let (p, normal) = ellipsoid(center, form.eye, direction);
            let base = eye_color.lerp(
                form.accent,
                if bee {
                    0.02
                } else {
                    (direction.y + 1.0) * 0.13
                },
            );
            Sample::new(
                p + normal * (facet * 0.00017),
                normal,
                base * (0.58 + 0.42 * facet + 0.12 * variation),
                EYE,
            )
        });
        let reach = if bee { 1.0 } else { 0.36 };
        let root = Vec3::new(
            side * form.head.x * 0.43,
            form.head.y * 0.37,
            form.head.z * 0.80,
        );
        let joints = [
            root,
            root + reach * Vec3::new(side * 0.0020, 0.006, 0.004),
            root + reach * Vec3::new(side * 0.0075, 0.008, 0.010),
            root + reach * Vec3::new(side * 0.0090, 0.007, 0.014),
        ];
        cloud.tube(
            850,
            &joints,
            0.00105 * reach,
            form.dark.lerp(form.primary, 0.15),
            SHELL,
        );
    }
    cloud.finish(13.0 * form.head.x * form.head.z + 24.0 * form.eye.y * form.eye.z)
}

fn abdomen(form: Form) -> Arc<PlantGeometry> {
    let mut cloud = Cloud::default();
    let bee = form.kind == Kind::Bee;
    let material = if bee { SHELL } else { METAL };
    cloud.sample(8192, |t, a, r| {
        let angle = a * TAU;
        let (p, normal) = form.abdomen_surface(t, angle);
        Sample::new(
            p,
            normal,
            form.abdomen_color(t, angle) * (0.88 + 0.24 * r),
            material,
        )
    });
    if bee {
        cloud.hairs(
            if form.variant == 0 { 650 } else { 1800 },
            if form.variant == 0 { 0.0018 } else { 0.0043 },
            |t, a| {
                let angle = a * TAU;
                let (p, normal) = form.abdomen_surface(t, angle);
                (p, normal, form.abdomen_color(t, angle) * 1.25)
            },
        );
    } else {
        for side in [-1.0, 1.0] {
            let tail = Vec3::new(side * 0.0015, -0.003, -form.abdomen.z * 1.98);
            cloud.tube(
                420,
                &[
                    tail,
                    tail + Vec3::new(side * 0.002, 0.001, -0.006),
                    tail + Vec3::new(side * 0.0015, 0.002, -0.009),
                ],
                0.0014,
                form.dark,
                METAL,
            );
        }
    }
    cloud.finish(9.0 * form.abdomen.x * form.abdomen.z)
}

fn legs(form: Form) -> Arc<PlantGeometry> {
    let mut cloud = Cloud::default();
    let bee = form.kind == Kind::Bee;
    let size = form.thorax.x / 0.012;
    for side in [-1.0, 1.0] {
        for pair in 0..3 {
            let z = 0.010 - 0.0085 * pair as f32;
            let sweep = 0.012 - 0.010 * pair as f32;
            let joints = [
                Vec3::new(side * 0.006, 0.0, z) * size,
                Vec3::new(side * 0.013, -0.009, z + sweep * 0.50) * size,
                Vec3::new(side * 0.018, -0.022, z + sweep) * size,
                Vec3::new(side * 0.015, -0.030, z + sweep + 0.006) * size,
                Vec3::new(side * 0.016, -0.032, z + sweep + 0.009) * size,
            ];
            let radius = if pair == 2 && bee { 0.0026 } else { 0.00165 };
            cloud.tube(
                1000,
                &joints,
                radius * size,
                form.dark.lerp(form.primary, 0.16),
                SHELL,
            );
            for (i, start) in [joints[1], joints[2]].into_iter().enumerate() {
                let sign = i as f32 * 2.0 - 1.0;
                let tip = start + size * Vec3::new(side * 0.0023, -0.0030, sign * 0.0019);
                cloud.tube(100, &[start, tip], radius * 0.25, form.dark, SHELL);
            }
            if bee && pair == 2 {
                let pollen = if form.variant == 0 {
                    Vec3::new(0.93, 0.54, 0.070)
                } else {
                    form.primary * 0.79
                };
                cloud.ellipsoid(
                    540,
                    joints[1].lerp(joints[2], 0.66) + Vec3::X * side * 0.0015,
                    Vec3::new(0.0026, 0.0040, 0.0027) * size,
                    MATTE,
                    |_, r| pollen * (0.65 + 0.55 * r),
                );
            }
        }
    }
    cloud.finish(0.0024 * size * size)
}

fn wing(kind: Kind, hind: bool) -> Arc<PlantGeometry> {
    let mut cloud = Cloud::default();
    let bee = kind == Kind::Bee;
    let (span, width, sweep, exponent) = match (kind, hind) {
        (Kind::Bee, false) => (0.043, 0.0105, -0.018, 0.78),
        (Kind::Bee, true) => (0.031, 0.0078, -0.021, 0.85),
        (Kind::Dragonfly, false) => (0.113, 0.0123, -0.009, 0.72),
        (Kind::Dragonfly, true) => (0.107, 0.0181, -0.019, 0.98),
    };
    let mut i = 0u32;
    while cloud.0.len() < 18_432 {
        let seed = i.wrapping_mul(0x9e3779b9);
        i += 1;
        let s = unit(seed ^ 17);
        let t = unit(seed ^ 41) * 2.0 - 1.0;
        // A broad hindwing and a tapered forewing. Rejection keeps area density even.
        let w = (PI * s).sin().powf(exponent)
            * if hind {
                1.22 - 0.53 * s
            } else {
                0.77 + 0.46 * s
            };
        if unit(seed ^ 65) > w {
            continue;
        }
        let z = sweep * s + t * w * width;
        let y = 0.0017 * s * (1.0 - t * t) + 0.0013 * s * s;
        let normal = Vec3::new(-0.06 * s, 1.0, t * 0.15 * s);
        // Longitudinal veins fan out from the hinge. Offset the cross-veins in each
        // strip to form a lattice with staggered cells on the dragonfly.
        let fan = t * (if bee { 2.1 } else { 3.4 }) + 0.21 * (s * 6.0 + t).sin();
        let strip = fan.floor();
        let main = (fan - fan.round()).abs() * w;
        let cross = s * (if bee { 7.0 } else { 31.0 })
            + strip * 0.43
            + 0.17 * (fan * 5.0).sin()
            + 0.18 * (s * 41.0 + strip).sin();
        let rim = (1.0 - t.abs()) * w;
        let mark = !bee && (0.79..0.87).contains(&s) && t > 0.73;
        let major = main < 0.047 || rim < 0.044;
        let minor = (cross - cross.round()).abs() < if bee { 0.034 } else { 0.074 };
        let (color, material, coverage) = if mark {
            (Vec3::new(0.14, 0.077, 0.040), VEIN, 0.93)
        } else if major {
            (
                if bee {
                    Vec3::new(0.24, 0.15, 0.069)
                } else {
                    Vec3::new(0.24, 0.255, 0.24)
                },
                VEIN,
                0.92,
            )
        } else if minor && s > 0.13 {
            (Vec3::new(0.41, 0.43, 0.42), VEIN, 0.69)
        } else {
            let hue =
                Vec3::new(0.73, 0.82, 0.83).lerp(Vec3::new(0.77, 0.65, 0.55), (1.0 - s) * 0.38);
            (hue, MEMBRANE, if bee { 0.16 } else { 0.13 })
        };
        cloud.0.push(Sample {
            point: Vec3::new(s * span, y, z),
            normal,
            color,
            material,
            coverage,
        });
    }
    cloud.finish(1.48 * span * width)
}

impl Models {
    pub(super) fn new(kind: Kind) -> Self {
        let bodies = (0..kind.variants())
            .map(|variant| {
                let form = Form::new(kind, variant);
                Model {
                    thorax: thorax(form),
                    head: head(form),
                    abdomen: abdomen(form),
                    legs: legs(form),
                    hinges: [
                        Vec3::Z * (form.thorax.z + form.head.z * 0.45),
                        Vec3::NEG_Z * (form.thorax.z * 0.64),
                        Vec3::NEG_Y * (form.thorax.y * 0.48),
                        Vec3::new(
                            form.thorax.x * 0.54,
                            form.thorax.y * 0.58,
                            form.thorax.z * 0.30,
                        ),
                    ],
                }
            })
            .collect();
        Self {
            bodies,
            wings: [wing(kind, false), wing(kind, true)],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn procedural_models_have_bounded_stable_clouds_and_wing_coverage() {
        for kind in [Kind::Bee, Kind::Dragonfly] {
            let models = Models::new(kind);
            assert_eq!(models.bodies.len(), kind.variants());
            for model in &models.bodies {
                for part in [&model.head, &model.thorax, &model.abdomen, &model.legs] {
                    assert!(part.min.is_finite() && part.extent.is_finite());
                    assert!(part.area > 0.0 && part.points.len() > 2000);
                    assert!(part.extent.max_element() < 0.17);
                }
            }
            for wing in &models.wings {
                assert!(wing.min.x >= 0.0 && wing.min.y >= 0.0);
                assert!(wing.extent.y < 0.004);
                let prefix = &wing.points[..128];
                assert!(prefix.iter().any(|point| point.0[2] >> 24 == VEIN));
                assert!(prefix.iter().any(|point| point.0[2] >> 24 == MEMBRANE));
            }
            let old = &models.wings[0];
            let regenerated = wing(kind, false);
            assert!(old
                .points
                .iter()
                .zip(&regenerated.points)
                .all(|(a, b)| a.0 == b.0));
        }
    }
}
