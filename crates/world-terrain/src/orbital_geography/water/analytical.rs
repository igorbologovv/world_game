//! Water at the saved hydraulic stage on the actual terrain triangles.
//! Shoreline intersections are clipped at zero depth; the water is never
//! lifted to make unresolved channels visible.

use igor_renderer::planet_generation::rivers::WaterReach;

use super::{bevy_vec, DVec2, DVec3, Tile, WaterMesh, GRID};

#[derive(Clone, Copy)]
struct Segment {
    a: DVec3,
    delta: DVec3,
    length2: f64,
    stage: [f64; 2],
    half_width: [f64; 2],
    current: DVec3,
}

impl Segment {
    fn project(self, p: DVec3) -> (f64, f64) {
        let d = p - self.a;
        let t = (d.dot(self.delta) / self.length2).clamp(0.0, 1.0);
        ((d - t * self.delta).length(), t)
    }
}

#[derive(Clone, Copy)]
struct Vertex {
    direction: DVec3,
    stage: f64,
    depth: f64,
    wet: f64,
    current: DVec3,
}

impl Vertex {
    fn interpolate(self, other: Self, t: f64) -> Self {
        Self {
            direction: self.direction.lerp(other.direction, t).normalize(),
            stage: self.stage + t * (other.stage - self.stage),
            depth: self.depth + t * (other.depth - self.depth),
            wet: 0.0,
            current: self.current.lerp(other.current, t),
        }
    }
}

/// Clip a terrain triangle by its signed wet depth. The same interpolation
/// along shared terrain edges makes adjacent sections meet at the shore.
fn wet_polygon(triangle: [Vertex; 3]) -> Vec<Vertex> {
    let mut polygon = Vec::with_capacity(4);
    let mut a = triangle[2];
    for b in triangle {
        if (a.wet > 0.0) != (b.wet > 0.0) {
            polygon.push(a.interpolate(b, a.wet / (a.wet - b.wet)));
        }
        if b.wet > 0.0 {
            polygon.push(b);
        }
        a = b;
    }
    polygon
}

fn local_segments(center: DVec3, radius: f64, cap_m: f64, reaches: &[WaterReach]) -> Vec<Segment> {
    let mut segments = Vec::new();
    for reach in reaches {
        for w in reach.vertices.windows(2) {
            let a = bevy_vec(w[0].point) * radius;
            let delta = bevy_vec(w[1].point) * radius - a;
            let length2 = delta.length_squared();
            if length2 <= 1e-12 {
                continue;
            }
            // Bankfull width defines the search corridor. The wetted
            // boundary itself is the intersection of stage and terrain.
            let half_width = [
                f64::from(w[0].half_bankfull_m),
                f64::from(w[1].half_bankfull_m),
            ];
            let segment = Segment {
                a,
                delta,
                length2,
                stage: [
                    f64::from(w[0].water_surface_m),
                    f64::from(w[1].water_surface_m),
                ],
                half_width,
                // Visual advection speed derived from discharge per unit
                // width. The geometry and depth come from the saved stage.
                current: delta.normalize()
                    * (f64::from(w[0].discharge_m3_s) / (half_width[0] + half_width[1]).max(0.1))
                        .clamp(0.0, 4.0),
            };
            if segment.project(center).0 <= cap_m + 1.5 * half_width[0].max(half_width[1]) {
                segments.push(segment);
            }
        }
    }
    segments
}

fn sample_vertex(direction: DVec3, radius: f64, bed: f64, segments: &[Segment]) -> Vertex {
    let point = direction * radius;
    let mut nearest = f64::INFINITY;
    let mut vertex = Vertex {
        direction,
        stage: bed,
        depth: 0.0,
        wet: -1.0,
        current: DVec3::ZERO,
    };
    for segment in segments {
        let (distance, t) = segment.project(point);
        if distance >= nearest {
            continue;
        }
        nearest = distance;
        let stage = segment.stage[0] + t * (segment.stage[1] - segment.stage[0]);
        let half_width =
            1.5 * (segment.half_width[0] + t * (segment.half_width[1] - segment.half_width[0]));
        let depth = stage - bed;
        vertex = Vertex {
            direction,
            stage,
            depth,
            wet: depth.min(half_width - distance),
            current: segment.current,
        };
    }
    vertex
}

pub(super) fn build(
    tile: Tile,
    anchor: DVec3,
    radius: f64,
    cap_m: f64,
    heights: &[f64],
    reaches: &[WaterReach],
    mesh: &mut WaterMesh,
) {
    let segments = local_segments(
        tile.direction(DVec2::splat(0.5)) * radius,
        radius,
        cap_m,
        reaches,
    );
    if segments.is_empty() {
        return;
    }
    let n = GRID + 1;
    let vertices: Vec<_> = heights
        .iter()
        .enumerate()
        .map(|(i, &bed)| {
            let direction =
                tile.direction(DVec2::new((i % n) as f64, (i / n) as f64) / GRID as f64);
            sample_vertex(direction, radius, bed, &segments)
        })
        .collect();
    // The existing water shader uses periodic texture coordinates in local
    // metres; snap the origin to 128 m so ripples meet across tile edges.
    let snapped = (anchor / 128.0).round() * 128.0;
    for y in 0..GRID {
        for x in 0..GRID {
            let i = y * n + x;
            // Match the triangles of the terrain grid exactly.
            for ids in [[i, i + n, i + 1], [i + 1, i + n, i + n + 1]] {
                let polygon = wet_polygon(ids.map(|i| vertices[i]));
                if polygon.len() < 3 {
                    continue;
                }
                let base = mesh.positions.len() as u32;
                for v in &polygon {
                    mesh.positions.push(
                        (v.direction * (radius + v.stage) - snapped)
                            .as_vec3()
                            .to_array(),
                    );
                    mesh.normals.push(v.direction.as_vec3().to_array());
                    mesh.colors.push(
                        v.current
                            .as_vec3()
                            .extend(v.depth.max(0.0) as f32)
                            .to_array(),
                    );
                    mesh.optical_uv.push([0.0, 0.0]);
                }
                for j in 1..polygon.len() as u32 - 1 {
                    mesh.indices
                        .extend_from_slice(&[base, base + j, base + j + 1]);
                }
            }
        }
    }
    if !mesh.indices.is_empty() {
        mesh.origin_offset = snapped - anchor;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use igor_renderer::planet_generation::{
        hydrology::landscape::EvolvedSurface, SEA_LEVEL_RADIUS_M,
    };

    #[test]
    fn wet_triangle_ends_at_terrain_intersection() {
        let a = Vertex {
            direction: DVec3::X,
            stage: 10.0,
            depth: 2.0,
            wet: 2.0,
            current: DVec3::ZERO,
        };
        let b = Vertex {
            direction: DVec3::Y,
            stage: 10.0,
            depth: -2.0,
            wet: -2.0,
            current: DVec3::ZERO,
        };
        let c = Vertex {
            direction: DVec3::Z,
            stage: 10.0,
            depth: -2.0,
            wet: -2.0,
            current: DVec3::ZERO,
        };
        let clipped = wet_polygon([a, b, c]);
        assert_eq!(clipped.len(), 3);
        assert!(clipped.iter().all(|v| v.depth >= 0.0 && v.stage == 10.0));
        assert_eq!(clipped.iter().filter(|v| v.depth == 0.0).count(), 2);
        assert!(wet_polygon([b, c, b]).is_empty());
    }

    #[test]
    #[ignore = "requires the saved analytical deformation demonstration"]
    fn inspect_demo_water_geometry() {
        let dir = std::env::var_os("ANALYTICAL_DEMO_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../.igor-cache/analytical-deformation-demo")
            });
        let evolved = EvolvedSurface::load(&dir).unwrap();
        let lattice = evolved.lattice();
        let radius = SEA_LEVEL_RADIUS_M;
        let reaches = evolved.water_reaches(lattice.point(32.0, 32.0), 4000.0, 0.0);
        assert!(!reaches.is_empty(), "the demonstration has no water");
        let bed_at = |direction: DVec3| {
            evolved
                .sample(super::super::super::planet_point(direction))
                .unwrap()
                .0
        };
        // Where each reach ends, its water surface should continue into
        // another reach (a confluence or lake) at the same stage, or end
        // at the sea.
        let mut targets = Vec::new();
        for (i, reach) in reaches.iter().enumerate() {
            let end = reach.vertices.last().unwrap();
            let p = bevy_vec(end.point);
            let other = reaches
                .iter()
                .enumerate()
                .filter(|&(j, _)| j != i)
                .flat_map(|(_, r)| r.vertices.iter())
                .min_by(|a, b| {
                    bevy_vec(a.point)
                        .distance_squared(p)
                        .total_cmp(&bevy_vec(b.point).distance_squared(p))
                });
            match other {
                Some(o) => println!(
                    "Reach {i} end: stage {:.3} m; nearest other reach {:.3} m away at stage {:.3} m",
                    end.water_surface_m,
                    bevy_vec(o.point).distance(p) * radius,
                    o.water_surface_m
                ),
                None => println!("Reach {i} end: stage {:.3} m", end.water_surface_m),
            }
            targets.push((format!("reach {i} end"), p));
        }
        for (name, target) in targets {
            let (face, uv) = world_core::coordinates::surface_uv(target);
            for level in [16, 17, 18, 19] {
                let center_tile = Tile::containing(face, uv, level);
                let mut max_bed_error = 0.0f64;
                let mut wet_sign_errors = 0;
                let mut checked_wet = 0;
                let mut caps = 0;
                let mut cap_depth = 0.0f64;
                let mut max_slope = 0.0f64;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let (face, uv) = center_tile
                            .locate(DVec2::new(f64::from(dx) + 0.5, f64::from(dy) + 0.5));
                        let tile = Tile::containing(face, uv, level);
                        let anchor = tile.direction(DVec2::splat(0.5)) * radius;
                        let cap = [DVec2::ZERO, DVec2::ONE, DVec2::X, DVec2::Y]
                            .into_iter()
                            .map(|p| anchor.distance(tile.direction(p) * radius))
                            .fold(0.0, f64::max)
                            + 10.0;
                        let segments = local_segments(anchor, radius, cap, &reaches);
                        if segments.is_empty() {
                            continue;
                        }
                        let n = GRID + 1;
                        let directions: Vec<_> = (0..n * n)
                            .map(|i| {
                                tile.direction(
                                    DVec2::new((i % n) as f64, (i / n) as f64) / GRID as f64,
                                )
                            })
                            .collect();
                        let beds: Vec<_> = directions.iter().map(|&d| bed_at(d)).collect();
                        let vertices: Vec<_> = directions
                            .iter()
                            .zip(&beds)
                            .map(|(&d, &h)| sample_vertex(d, radius, h, &segments))
                            .collect();
                        for y in 0..GRID {
                            for x in 0..GRID {
                                let i = y * n + x;
                                for ids in [[i, i + n, i + 1], [i + 1, i + n, i + n + 1]] {
                                    let d = (directions[ids[0]]
                                        + directions[ids[1]]
                                        + directions[ids[2]])
                                        .normalize();
                                    let exact_bed = bed_at(d);
                                    let grid_bed = ids.iter().map(|&i| beds[i]).sum::<f64>() / 3.0;
                                    let actual = sample_vertex(d, radius, exact_bed, &segments);
                                    let sampled = sample_vertex(d, radius, grid_bed, &segments);
                                    if actual.wet > 0.0 || sampled.wet > 0.0 {
                                        max_bed_error =
                                            max_bed_error.max((exact_bed - grid_bed).abs());
                                        checked_wet += 1;
                                        wet_sign_errors +=
                                            usize::from((actual.wet > 0.0) != (sampled.wet > 0.0));
                                    }
                                    let polygon = wet_polygon(ids.map(|i| vertices[i]));
                                    if polygon.len() < 3 {
                                        continue;
                                    }
                                    for v in &polygon {
                                        if v.wet == 0.0 && v.depth > 0.05 {
                                            caps += 1;
                                            cap_depth = cap_depth.max(v.depth);
                                        }
                                    }
                                    for j in 0..polygon.len() {
                                        let (a, b) = (polygon[j], polygon[(j + 1) % polygon.len()]);
                                        let length = a.direction.distance(b.direction) * radius;
                                        if length > 0.05 {
                                            max_slope =
                                                max_slope.max((a.stage - b.stage).abs() / length);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                println!("{name}, LOD {level}: max interpolated bed error {max_bed_error:.3} m; wet classification changes {wet_sign_errors}/{checked_wet}; positive-depth corridor cuts {caps}, max depth {cap_depth:.3} m; max mesh stage slope {max_slope:.3} m/m");
            }
        }
    }
}
