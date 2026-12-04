//! Shared bilinear finite elements and their dual control volumes.

use std::collections::BTreeMap;

use bevy::prelude::*;
use world_core::{coordinates::CUBE_CORRECTION, planet::RADIUS};

pub(super) const MODES: usize = 9;
pub(super) const WARP: f32 = CUBE_CORRECTION as f32;

// GPU cubemap layer order. Integer cube coordinates weld edges and corners
// before projection, so every incident panel uses the same coefficients.
fn cube(face: usize, u: i32, v: i32, n: i32) -> IVec3 {
    match face {
        0 => IVec3::new(n, -v, -u),
        1 => IVec3::new(-n, -v, u),
        2 => IVec3::new(u, n, v),
        3 => IVec3::new(u, -n, -v),
        4 => IVec3::new(u, -v, n),
        _ => IVec3::new(-u, -v, -n),
    }
}

fn project(cube: Vec3) -> Vec3 {
    (cube / (Vec3::splat(1.0 + WARP) - WARP * cube * cube).sqrt()).normalize()
}

#[derive(Clone, Copy)]
pub(super) struct Basis {
    pub values: [f32; MODES],
    pub gradient: [Vec3; MODES],
}

impl Basis {
    pub fn new(p: Vec3) -> Self {
        let Vec3 { x, y, z } = p;
        // Real, unnormalized degree 0, 1 and 2 spherical harmonics.
        let values = [
            1.0,
            x,
            y,
            z,
            y * y - 1.0 / 3.0,
            x * y,
            y * z,
            z * x,
            x * x - z * z,
        ];
        let gradient = [
            Vec3::ZERO,
            Vec3::X,
            Vec3::Y,
            Vec3::Z,
            Vec3::Y * (2.0 * y),
            Vec3::new(y, x, 0.0),
            Vec3::new(0.0, z, y),
            Vec3::new(z, 0.0, x),
            Vec3::new(2.0 * x, 0.0, -2.0 * z),
        ]
        .map(|g| g - p * p.dot(g));
        Self { values, gradient }
    }
}

pub(super) struct Vertex {
    pub up: Vec3,
    pub basis: Basis,
    pub area: f32,
    pub links: Vec<Link>,
}

pub(super) struct Link {
    pub edge: usize,
    pub other: usize,
    pub tangent: Vec3,
    pub inverse_distance: f32,
    // +1 at the first endpoint (positive flux leaves it), -1 at the second.
    pub sign: f32,
}

pub(super) struct Edge {
    pub ends: [usize; 2],
    pub tangent: Vec3,
    pub dual_width: f32,
}

pub(super) struct Grid {
    pub side: usize,
    pub faces: Vec<u32>,
    pub vertices: Vec<Vertex>,
    pub edges: Vec<Edge>,
    pub min_spacing: f32,
}

impl Grid {
    pub fn new(side: usize) -> Self {
        let mut faces = Vec::with_capacity(6 * (side + 1).pow(2));
        let mut vertices = Vec::new();
        let mut welded = BTreeMap::new();
        let n = side as i32;
        for face in 0..6 {
            for y in 0..=n {
                for x in 0..=n {
                    let p = cube(face, 2 * x - n, 2 * y - n, n);
                    let index = *welded.entry(p.to_array()).or_insert_with(|| {
                        let up = project(p.as_vec3() / n as f32);
                        let index = vertices.len() as u32;
                        vertices.push(Vertex {
                            up,
                            basis: Basis::new(up),
                            area: 0.0,
                            links: Vec::with_capacity(4),
                        });
                        index
                    });
                    faces.push(index);
                }
            }
        }
        let mut grid = Self {
            side,
            faces,
            vertices,
            edges: Vec::new(),
            min_spacing: f32::INFINITY,
        };
        let mut widths = BTreeMap::new();
        let radius = RADIUS as f32;
        for face in 0..6 {
            for y in 0..side {
                for x in 0..side {
                    let corners = [
                        grid.index(face, x, y),
                        grid.index(face, x + 1, y),
                        grid.index(face, x + 1, y + 1),
                        grid.index(face, x, y + 1),
                    ];
                    let [a, b, c, d] = corners.map(|i| grid.vertices[i].up);
                    let area = (solid_angle(a, b, c) + solid_angle(a, c, d)) * radius * radius;
                    let center = (a + b + c + d).normalize();
                    for i in 0..4 {
                        let a = corners[i];
                        let b = corners[(i + 1) % 4];
                        let middle = (grid.vertices[a].up + grid.vertices[b].up).normalize();
                        *widths.entry((a.min(b), a.max(b))).or_insert(0.0) +=
                            center.distance(middle) * radius;
                        grid.vertices[a].area += 0.25 * area;
                    }
                }
            }
        }
        for ((a, b), dual_width) in widths {
            let from = grid.vertices[a].up;
            let to = grid.vertices[b].up;
            let distance = from.distance(to) * radius;
            grid.min_spacing = grid.min_spacing.min(distance);
            let edge = grid.edges.len();
            grid.edges.push(Edge {
                ends: [a, b],
                tangent: (to - from).normalize(),
                dual_width,
            });
            for (here, other, sign) in [(a, b, 1.0), (b, a, -1.0)] {
                let up = grid.vertices[here].up;
                let neighbor = grid.vertices[other].up;
                let tangent = (neighbor - up * up.dot(neighbor)).normalize();
                grid.vertices[here].links.push(Link {
                    edge,
                    other,
                    tangent,
                    inverse_distance: distance.recip(),
                    sign,
                });
            }
        }
        grid
    }

    pub fn index(&self, face: usize, x: usize, y: usize) -> usize {
        let stride = self.side + 1;
        self.faces[(face * stride + y) * stride + x] as usize
    }

    // Invert the horizontal warp in the same face coordinate convention as
    // hardware cube sampling. Used for cache tile dependency bounds.
    pub fn lattice(&self, uv: Vec2) -> Vec2 {
        let warp = ((1.0 + WARP) / (Vec2::ONE + WARP * uv * uv)).sqrt();
        ((uv * warp + 1.0) * (0.5 * self.side as f32))
            .clamp(Vec2::ZERO, Vec2::splat(self.side as f32))
    }

    pub fn stencil(&self, p: Vec3) -> ([usize; 4], Vec2) {
        let a = p.abs();
        let (face, uv) = if a.x >= a.y && a.x >= a.z {
            if p.x >= 0.0 {
                (0, Vec2::new(-p.z, -p.y) / a.x)
            } else {
                (1, Vec2::new(p.z, -p.y) / a.x)
            }
        } else if a.y >= a.z {
            if p.y >= 0.0 {
                (2, Vec2::new(p.x, p.z) / a.y)
            } else {
                (3, Vec2::new(p.x, -p.z) / a.y)
            }
        } else if p.z >= 0.0 {
            (4, Vec2::new(p.x, -p.y) / a.z)
        } else {
            (5, Vec2::new(-p.x, -p.y) / a.z)
        };
        let xy = self.lattice(uv);
        let ij = xy.as_uvec2().min(UVec2::splat(self.side as u32 - 1));
        let (x, y) = (ij.x as usize, ij.y as usize);
        (
            [
                self.index(face, x, y),
                self.index(face, x + 1, y),
                self.index(face, x, y + 1),
                self.index(face, x + 1, y + 1),
            ],
            xy - ij.as_vec2(),
        )
    }
}

fn solid_angle(a: Vec3, b: Vec3, c: Vec3) -> f32 {
    // The differenced cross product avoids cancellation for small panels.
    2.0 * a
        .dot((b - a).cross(c - a))
        .abs()
        .atan2(1.0 + a.dot(b) + b.dot(c) + c.dot(a))
}

pub(super) fn circulation(up: Vec3, spin_period: f32) -> Vec3 {
    // Trade winds, midlatitude westerlies, and polar easterlies. The Cartesian
    // cross products let the flow turn continuously through both poles.
    let y = up.y;
    let zonal = -9.0 + y * y * (91.0 - 92.0 * y * y);
    let meridional = (6.0 * y) * (1.0 - 6.5 * y * y + 7.0 * y.powi(4));
    let spin_factor = (86_400.0 / spin_period).sqrt();
    spin_factor * (Vec3::Y.cross(up) * zonal + (Vec3::Y - up * y) * meridional)
}
