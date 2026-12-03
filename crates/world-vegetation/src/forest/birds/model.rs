//! Meter-scale birds sampled from ellipsoids, tapered tubes and curved feather vanes.

use std::{
    f32::consts::{PI, TAU},
    sync::Arc,
};

use bevy::prelude::*;
use igor_renderer::plant_gpu::PlantGeometry;

use super::super::point_model::{ellipsoid, smoothstep, sphere, Cloud, Sample, EYE, MATTE, SHELL};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Species {
    Scarlet,
    BlueMacaw,
    Parakeet,
    Kingfisher,
    Tropicbird,
    Booby,
}

impl Species {
    pub(super) const ALL: [Self; 6] = [
        Self::Scarlet,
        Self::BlueMacaw,
        Self::Parakeet,
        Self::Kingfisher,
        Self::Tropicbird,
        Self::Booby,
    ];

    pub(super) fn seabird(self) -> bool {
        matches!(self, Self::Tropicbird | Self::Booby)
    }

    pub(super) fn flap_rate(self) -> f32 {
        match self {
            Self::Scarlet | Self::BlueMacaw => 3.8,
            Self::Parakeet => 6.7,
            Self::Kingfisher => 8.0,
            Self::Tropicbird => 3.2,
            Self::Booby => 2.8,
        }
    }

    fn parrot(self) -> bool {
        matches!(self, Self::Scarlet | Self::BlueMacaw | Self::Parakeet)
    }
}

struct Form {
    species: Species,
    body: Vec3,
    head: Vec3,
    wing: f32,
    chord: f32,
    tail: f32,
    bill: f32,
    back: Vec3,
    belly: Vec3,
    accent: Vec3,
    flight: Vec3,
    beak: Vec3,
}

impl Form {
    fn new(species: Species) -> Self {
        let (body, head, wing, chord, tail, bill, back, belly, accent, flight, beak) = match species
        {
            Species::Scarlet => (
                [0.112, 0.134, 0.247],
                [0.076, 0.082, 0.093],
                0.57,
                0.225,
                0.52,
                0.095,
                [0.61, 0.025, 0.012],
                [0.78, 0.044, 0.019],
                [0.87, 0.61, 0.041],
                [0.034, 0.17, 0.49],
                [0.64, 0.51, 0.35],
            ),
            Species::BlueMacaw => (
                [0.111, 0.128, 0.227],
                [0.075, 0.079, 0.083],
                0.55,
                0.232,
                0.47,
                0.092,
                [0.032, 0.30, 0.61],
                [0.88, 0.52, 0.04],
                [0.056, 0.37, 0.15],
                [0.028, 0.19, 0.48],
                [0.068, 0.055, 0.042],
            ),
            Species::Parakeet => (
                [0.047, 0.062, 0.113],
                [0.036, 0.041, 0.043],
                0.22,
                0.096,
                0.214,
                0.042,
                [0.039, 0.28, 0.079],
                [0.22, 0.49, 0.091],
                [0.72, 0.64, 0.12],
                [0.031, 0.21, 0.16],
                [0.65, 0.19, 0.044],
            ),
            Species::Kingfisher => (
                [0.042, 0.047, 0.092],
                [0.039, 0.040, 0.052],
                0.157,
                0.072,
                0.076,
                0.076,
                [0.028, 0.55, 0.64],
                [0.65, 0.23, 0.053],
                [0.80, 0.66, 0.48],
                [0.032, 0.24, 0.45],
                [0.035, 0.049, 0.056],
            ),
            Species::Tropicbird => (
                [0.086, 0.096, 0.20],
                [0.051, 0.056, 0.064],
                0.53,
                0.173,
                0.57,
                0.083,
                [0.83, 0.82, 0.76],
                [0.96, 0.94, 0.85],
                [0.074, 0.076, 0.084],
                [0.77, 0.79, 0.78],
                [0.84, 0.25, 0.047],
            ),
            Species::Booby => (
                [0.116, 0.129, 0.285],
                [0.058, 0.063, 0.081],
                0.74,
                0.226,
                0.26,
                0.128,
                [0.20, 0.129, 0.080],
                [0.81, 0.78, 0.66],
                [0.26, 0.173, 0.103],
                [0.095, 0.068, 0.063],
                [0.53, 0.50, 0.31],
            ),
        };
        Self {
            species,
            body: body.into(),
            head: head.into(),
            wing,
            chord,
            tail,
            bill,
            back: back.into(),
            belly: belly.into(),
            accent: accent.into(),
            flight: flight.into(),
            beak: beak.into(),
        }
    }

    fn plumage(&self, n: Vec3, shade: f32) -> Vec3 {
        let t = smoothstep(-0.15, 0.32, n.y);
        let rows = n.z * 28.0 + 0.26 * (n.x * 32.0).sin();
        let texture = 0.85 + 0.14 * shade + 0.14 * smoothstep(0.06, 0.41, rows.fract());
        self.belly.lerp(self.back, t) * texture
    }

    fn tail_scale(&self, i: usize) -> f32 {
        let spread = i.abs_diff(3) as f32 / 3.0;
        match self.species {
            Species::Tropicbird => {
                if i == 2 || i == 4 {
                    1.0
                } else {
                    0.30 + spread * 0.08
                }
            }
            Species::Booby => 0.92 - spread * 0.29,
            _ => 1.0 - spread * 0.38,
        }
    }
}

pub(super) struct Model {
    pub(super) body: Arc<PlantGeometry>,
    pub(super) head: Arc<PlantGeometry>,
    pub(super) feet: Arc<PlantGeometry>,
    pub(super) coverts: Arc<PlantGeometry>,
    pub(super) wing: Arc<PlantGeometry>,
    pub(super) primary: Arc<PlantGeometry>,
    pub(super) tail: Arc<PlantGeometry>,
    pub(super) tail_fan: Arc<PlantGeometry>,
    pub(super) primaries: [Feather; 8],
    pub(super) tail_feathers: [Feather; 7],
    pub(super) head_root: Vec3,
    pub(super) wing_root: Vec3,
    pub(super) tail_root: Vec3,
    pub(super) foot_root: Vec3,
    pub(super) foot_drop: f32,
    pub(super) span: f32,
}

#[derive(Clone, Copy)]
pub(super) struct Feather {
    pub(super) root: Vec3,
    pub(super) length: f32,
    pub(super) width: f32,
    pub(super) sweep: f32,
}

impl Model {
    pub(super) fn new(species: Species) -> Self {
        let form = Form::new(species);
        let primaries = std::array::from_fn(|i| {
            let outer = i as f32 / 7.0;
            Feather {
                root: Vec3::new(
                    form.wing * (0.12 + 0.48 * outer),
                    -form.chord * 0.035,
                    -form.chord * 0.25 + 0.11 * form.chord * outer,
                ),
                length: form.wing * (0.42 + 0.10 * (PI * outer).sin() - 0.04 * outer),
                width: form.chord * (0.39 - 0.13 * outer),
                sweep: 1.07 - 0.86 * outer,
            }
        });
        let tail_feathers = std::array::from_fn(|i| {
            let index = i as f32 - 3.0;
            Feather {
                root: Vec3::new(index * form.body.x * 0.11, 0.0, 0.0),
                length: form.tail * form.tail_scale(i),
                width: form.body.x
                    * if species == Species::Tropicbird && (i == 2 || i == 4) {
                        0.22
                    } else {
                        0.51
                    },
                sweep: PI * 0.5 + index * 0.082,
            }
        });
        let head_root = Vec3::new(0.0, form.body.y * 0.66, form.body.z * 0.72);
        let wing_root = Vec3::new(form.body.x * 0.71, form.body.y * 0.51, form.body.z * 0.19);
        let tail_root = Vec3::new(0.0, -form.body.y * 0.14, -form.body.z * 0.82);
        let foot_root = Vec3::new(0.0, -form.body.y * 0.80, -form.body.z * 0.13);
        Self {
            body: body(&form),
            head: head(&form),
            feet: feet(&form),
            coverts: wings(&form, &[], false),
            wing: wings(&form, &primaries, true),
            primary: single_feather(&form, false),
            tail: single_feather(&form, true),
            tail_fan: feather_fan(&form, &tail_feathers, true),
            primaries,
            tail_feathers,
            head_root,
            wing_root,
            tail_root,
            foot_root,
            foot_drop: form.body.y * 1.53,
            span: form.wing * 2.0 + form.body.x * 1.42,
        }
    }
}

fn body(form: &Form) -> Arc<PlantGeometry> {
    let mut cloud = Cloud::default();
    cloud.sample(27_000, |u, v, r| {
        let n = sphere(u, v);
        let taper = 0.90 + 0.24 * n.z;
        let (point, normal) = ellipsoid(Vec3::ZERO, form.body * Vec3::new(taper, taper, 1.0), n);
        let bow = 0.048 * n.z * n.z;
        Sample::new(
            point - Vec3::Y * form.body.y * bow,
            normal,
            form.plumage(n, r),
            MATTE,
        )
    });
    let ruff = form.head * Vec3::new(0.83, 1.23, 1.03);
    let at = Vec3::new(0.0, form.body.y * 0.52, form.body.z * 0.62);
    cloud.ellipsoid(4800, at, ruff, MATTE, |n, r| form.plumage(n, r));
    cloud.finish(11.0 * form.body.y * form.body.z)
}

fn head(form: &Form) -> Arc<PlantGeometry> {
    let mut cloud = Cloud::default();
    cloud.ellipsoid(11_500, Vec3::ZERO, form.head, MATTE, |n, r| {
        let base = form.plumage(n, r);
        match form.species {
            Species::Scarlet | Species::BlueMacaw if n.x.abs() > 0.67 && n.z > -0.22 => {
                let fleck = smoothstep(0.83, 0.97, (n.y * 66.0 + n.z * 11.0).sin());
                Vec3::new(0.79, 0.73, 0.60).lerp(form.back, fleck * 0.61)
            }
            Species::BlueMacaw if n.y > 0.31 && n.z > 0.18 => form.accent,
            Species::Kingfisher if n.y < -0.20 && n.x.abs() > 0.50 => form.accent,
            Species::Tropicbird if n.x.abs() > 0.63 && (-0.08..0.49).contains(&n.y) => form.accent,
            _ => base,
        }
    });
    for side in [-1.0, 1.0] {
        let eye = Vec3::new(
            side * form.head.x * 0.84,
            form.head.y * 0.24,
            form.head.z * 0.33,
        );
        let r = form.head.x * 0.27;
        cloud.ellipsoid(1700, eye, Vec3::new(r * 0.53, r, r), EYE, |n, variation| {
            if n.x.abs() > 0.83 {
                Vec3::new(0.009, 0.007, 0.005)
            } else {
                Vec3::new(0.52, 0.35, 0.12) * (0.72 + variation * 0.48)
            }
        });
    }
    cloud.sample(6800, |t, angle, shade| {
        let (sin, cos) = (angle * TAU).sin_cos();
        let parrot = form.species.parrot();
        let radius = (1.0 - t).powf(if parrot { 0.61 } else { 0.93 });
        let width = form.head.x * if parrot { 0.62 } else { 0.54 };
        let depth = form.head.y * if parrot { 0.84 } else { 0.45 };
        let head_z = form.head.z * 0.66;
        let drop = if parrot {
            form.bill * 0.75 * t.powi(3)
        } else {
            form.bill * 0.12 * t
        };
        let z = if parrot {
            form.bill * (t - t.powi(4) * 0.12)
        } else {
            form.bill * t
        };
        let point = Vec3::new(
            cos * width * radius,
            depth * sin * radius - drop,
            head_z + z,
        );
        let seam = (sin + 0.35).abs() < 0.070 || (t < 0.20 && (sin - 0.46).abs() < 0.09);
        let tint = form.beak * if seam { 0.46 } else { 0.81 + shade * 0.26 };
        Sample::new(point, Vec3::new(cos, sin, t * 0.45), tint, SHELL)
    });
    cloud.finish(14.0 * form.head.x * form.head.y + form.bill * form.head.x * 2.0)
}

fn feet(form: &Form) -> Arc<PlantGeometry> {
    let mut cloud = Cloud::default();
    let size = form.body.y;
    let color = match form.species {
        Species::Kingfisher => Vec3::new(0.65, 0.24, 0.068),
        Species::Booby => Vec3::new(0.34, 0.30, 0.21),
        _ => Vec3::new(0.24, 0.19, 0.15),
    };
    for side in [-1.0, 1.0] {
        let hip = Vec3::new(side * size * 0.43, 0.0, 0.0);
        let ankle = hip + size * Vec3::new(side * 0.05, -0.46, -0.22);
        let foot = ankle + size * Vec3::new(0.0, -0.26, 0.30);
        cloud.tube(1400, &[hip, ankle, foot], size * 0.13, color, SHELL);
        for toe in 0..4 {
            let turn = toe as f32 - 1.0;
            let sign = if toe == 3 || (toe == 0 && form.species.parrot()) {
                -1.0
            } else {
                1.0
            };
            let tip = foot + size * Vec3::new(turn * 0.16, -0.07, 0.42 * sign);
            let bend = foot.lerp(tip, 0.55) + Vec3::Y * size * 0.055;
            let claw = tip + size * Vec3::new(0.0, -0.07, 0.08 * sign);
            cloud.tube(530, &[foot, bend, tip], size * 0.066, color * 1.14, MATTE);
            cloud.tube(220, &[tip, claw], size * 0.041, color * 0.35, SHELL);
        }
    }
    cloud.finish(3.0 * size * size)
}

// An asymmetric vane has a closed, swept tip, a raised rachis and oblique barbs.
fn vane(form: &Form, t: f32, u: f32, shade: f32, tail: bool) -> Sample {
    let width = (PI * t).sin().max(0.0).powf(0.48) * (0.64 + 0.36 * t);
    let v = u * 2.0 - 1.0;
    let z = width * v * if v < 0.0 { 0.65 } else { 0.36 };
    let y = 0.082 * (PI * t).sin() * (1.0 - v * v) - 0.047 * t * t;
    let stem = 1.0 - smoothstep(0.020, 0.077, v.abs());
    let barb = (t * 93.0 - v.abs() * 4.0).fract();
    let strip = 0.78 + 0.14 * shade + 0.13 * smoothstep(0.08, 0.55, barb);
    let light = match form.species {
        Species::Tropicbird if !tail => form.flight.lerp(form.accent, smoothstep(0.34, 0.81, t)),
        Species::Scarlet if tail => form.back.lerp(form.flight, smoothstep(0.24, 0.78, t)),
        _ => form.flight.lerp(form.back, 0.18 * (1.0 - t)),
    };
    Sample::new(
        Vec3::new(t, y, z),
        Vec3::new(0.0, 1.0, 0.22 * v),
        light * (strip + stem * 0.23),
        MATTE,
    )
}

fn point_on_feather(form: &Form, feather: Feather, t: f32, u: f32, r: f32, tail: bool) -> Sample {
    let sample = vane(form, t, u, r, tail);
    let rotation = Quat::from_rotation_y(feather.sweep);
    let scale = Vec3::new(feather.length, feather.width, feather.width);
    Sample::new(
        feather.root + rotation * (sample.point * scale),
        rotation * sample.normal,
        sample.color,
        MATTE,
    )
}

fn single_feather(form: &Form, tail: bool) -> Arc<PlantGeometry> {
    let mut cloud = Cloud::default();
    cloud.sample(2500, |t, u, r| vane(form, t, u, r, tail));
    cloud.finish(0.54)
}

fn feather_fan(form: &Form, feathers: &[Feather], tail: bool) -> Arc<PlantGeometry> {
    let mut cloud = Cloud::default();
    let mut area = 0.0;
    for &feather in feathers {
        cloud.sample(1550, |t, u, r| {
            point_on_feather(form, feather, t, u, r, tail)
        });
        area += feather.length * feather.width;
    }
    cloud.finish(area * 0.54)
}

fn wings(form: &Form, primaries: &[Feather], folded_cloud: bool) -> Arc<PlantGeometry> {
    let mut cloud = Cloud::default();
    cloud.sample(if folded_cloud { 12_500 } else { 13_500 }, |t, u, shade| {
        let x = form.wing * (0.03 + 0.69 * t);
        let chord = form.chord * (1.0 - t * 0.78);
        let y = chord * 0.38 * (PI * u).sin() * (1.0 - t * 0.7);
        let z = form.chord * (0.36 - 0.13 * t) - u * chord;
        let bow = (t * 18.0 + (u * 27.0).floor() * 0.51).fract();
        let mottled = 0.87 + 0.19 * shade + 0.13 * smoothstep(0.23, 0.68, bow);
        let band = smoothstep(0.19, 0.37, t) * (1.0 - smoothstep(0.54, 0.82, t));
        let color = form.back.lerp(
            form.accent,
            band * if form.species == Species::Tropicbird {
                0.83
            } else {
                0.60
            },
        );
        Sample::new(
            Vec3::new(x, y, z),
            Vec3::new(0.12 * t, 1.0, 0.28 * (u - 0.5)),
            color * mottled,
            MATTE,
        )
    });
    let mut area = form.wing * form.chord * 0.58;
    for &feather in primaries {
        cloud.sample(1600, |t, u, r| {
            point_on_feather(form, feather, t, u, r, false)
        });
        area += feather.length * feather.width * 0.54;
    }
    cloud.finish(area)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_species_have_analytic_parts_and_reusable_feathers() {
        for species in Species::ALL {
            let model = Model::new(species);
            let parts = [
                &model.body,
                &model.head,
                &model.feet,
                &model.wing,
                &model.primary,
                &model.tail,
            ];
            assert!(parts.iter().all(|part| part.extent.is_finite()
                && part.area > 0.0
                && part.points.len() >= 2500));
            assert!(model.wing.extent.x > model.coverts.extent.x && model.span > 0.30);
            assert!(model
                .primaries
                .windows(2)
                .all(|pair| pair[0].sweep > pair[1].sweep));
        }
    }
}
