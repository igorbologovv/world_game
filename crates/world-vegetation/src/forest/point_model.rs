//! Shared mathematical surfaces and progressive packing for the Colibri fauna.

use bevy::prelude::*;
use igor_renderer::plant_gpu::{PlantGeometry, PlantPoint};
use std::{
    f32::consts::{PI, TAU},
    sync::Arc,
};

pub(super) const MATTE: u32 = 0;
pub(super) const SHELL: u32 = 1;
pub(super) const EYE: u32 = 2;
pub(super) const MEMBRANE: u32 = 3;
pub(super) const VEIN: u32 = 4;
pub(super) const METAL: u32 = 5;

#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub(super) point: Vec3,
    pub(super) normal: Vec3,
    pub(super) color: Vec3,
    pub(super) material: u32,
    pub(super) coverage: f32,
}

impl Sample {
    pub(super) fn new(point: Vec3, normal: Vec3, color: Vec3, material: u32) -> Self {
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
pub(super) struct Cloud(pub(super) Vec<Sample>);

impl Cloud {
    pub(super) fn sample(
        &mut self,
        count: usize,
        mut surface: impl FnMut(f32, f32, f32) -> Sample,
    ) {
        let start = self.0.len() as u32;
        self.0.extend((0..count as u32).map(|i| {
            let key = (i + start).wrapping_mul(0x9e3779b9);
            surface(unit(key ^ 11), unit(key ^ 37), unit(key ^ 85))
        }));
    }

    pub(super) fn ellipsoid(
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

    pub(super) fn tube(
        &mut self,
        count: usize,
        joints: &[Vec3],
        radius: f32,
        color: Vec3,
        material: u32,
    ) {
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

    pub(super) fn hairs(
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

    pub(super) fn finish(mut self, area: f32) -> Arc<PlantGeometry> {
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
            dna: None,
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

pub(super) fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn sphere(u: f32, v: f32) -> Vec3 {
    let z = 2.0 * u - 1.0;
    let r = (1.0 - z * z).sqrt();
    let (sin, cos) = (TAU * v).sin_cos();
    Vec3::new(r * cos, r * sin, z)
}

pub(super) fn ellipsoid(center: Vec3, radii: Vec3, direction: Vec3) -> (Vec3, Vec3) {
    (center + direction * radii, (direction / radii).normalize())
}
