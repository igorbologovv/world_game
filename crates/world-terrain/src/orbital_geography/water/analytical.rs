//! Water of an analytical landscape on the actual terrain triangles.
//!
//! Every vertex of a tile's terrain grid samples the baked water field of
//! the saved landscape ([`EvolvedSurface::water_at`]): the hydraulically
//! consistent water level of rivers, confluences and lakes, the local
//! current and the surface turbulence. A triangle keeps the part where the
//! level lies above the rendered terrain; the shoreline is the terrain
//! intersection, never a width or corridor limit. Where the water is in
//! free fall the field has no attached surface (the point renderer draws
//! the jet), and the water is never lifted to make an unresolved channel
//! visible.

use igor_renderer::planet_generation::hydrology::landscape::{EvolvedSurface, FlowRegime};

use super::{planet_point, DVec2, DVec3, Tile, WaterMesh, GRID};

#[derive(Clone, Copy)]
struct Vertex {
    direction: DVec3,
    stage: f64,
    depth: f64,
    /// Signed wetness: the depth where the field holds water, negative
    /// where it does not.
    wet: f64,
    current: DVec3,
    whitewater: f64,
    turbulence: f64,
}

impl Vertex {
    fn interpolate(self, other: Self, t: f64) -> Self {
        Self {
            direction: self.direction.lerp(other.direction, t).normalize(),
            stage: self.stage + t * (other.stage - self.stage),
            depth: self.depth + t * (other.depth - self.depth),
            wet: 0.0,
            current: self.current.lerp(other.current, t),
            whitewater: self.whitewater + t * (other.whitewater - self.whitewater),
            turbulence: self.turbulence + t * (other.turbulence - self.turbulence),
        }
    }
}

/// Clip a terrain triangle by its signed wet depth. The same interpolation
/// along shared terrain edges makes adjacent triangles meet at the shore.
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

/// The water at a terrain vertex with rendered bed elevation `bed`.
/// `reach_m` is the vertex spacing: a vertex beyond the field's shore ring
/// takes the nearest level within it, so that a coarse grid still clips at
/// rising terrain, and is never wet itself.
fn sample_vertex(evolved: &EvolvedSurface, direction: DVec3, bed: f64, reach_m: f64) -> Vertex {
    let dry = Vertex { direction, stage: bed, depth: 0.0, wet: -1.0, current: DVec3::ZERO, whitewater: 0.0, turbulence: 0.0 };
    let point = planet_point(direction);
    if let Some(w) = evolved.water_at(point) {
        if w.regime == FlowRegime::Fall {
            return dry;
        }
        let depth = w.stage_m - bed;
        return Vertex { direction, stage: w.stage_m, depth, wet: if w.shore { depth.min(-1e-3) } else { depth }, current: super::bevy_vec(w.current), whitewater: w.whitewater, turbulence: w.turbulence };
    }
    match evolved.water_level_near(point, reach_m) {
        Some(stage) => Vertex { stage, depth: stage - bed, wet: (stage - bed).min(-1e-3), ..dry },
        None => dry,
    }
}

pub(super) fn build(tile: Tile, anchor: DVec3, radius: f64, footprint_m: f64, heights: &[f64], evolved: &EvolvedSurface, mesh: &mut WaterMesh) {
    let n = GRID + 1;
    let vertices: Vec<_> = heights
        .iter()
        .enumerate()
        .map(|(i, &bed)| {
            let direction = tile.direction(DVec2::new((i % n) as f64, (i / n) as f64) / GRID as f64);
            sample_vertex(evolved, direction, bed, 1.5 * footprint_m)
        })
        .collect();
    if vertices.iter().all(|v| v.wet <= 0.0) {
        return;
    }
    // The water shader uses periodic texture coordinates in local metres;
    // snap the origin to 128 m so ripples meet across tile edges.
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
                    mesh.positions.push((v.direction * (radius + v.stage) - snapped).as_vec3().to_array());
                    mesh.normals.push(v.direction.as_vec3().to_array());
                    mesh.colors.push(v.current.as_vec3().extend(v.depth.max(0.0) as f32).to_array());
                    // Hydraulic water: whitewater cover, 3 + turbulence.
                    mesh.optical_uv.push([v.whitewater as f32, 3.0 + v.turbulence as f32]);
                }
                for j in 1..polygon.len() as u32 - 1 {
                    mesh.indices.extend_from_slice(&[base, base + j, base + j + 1]);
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
    use igor_renderer::planet_generation::SEA_LEVEL_RADIUS_M;

    fn vertex(direction: DVec3, depth: f64) -> Vertex {
        Vertex { direction, stage: 10.0, depth, wet: depth, current: DVec3::ZERO, whitewater: 0.0, turbulence: 0.0 }
    }

    #[test]
    fn wet_triangle_ends_at_terrain_intersection() {
        let (a, b, c) = (vertex(DVec3::X, 2.0), vertex(DVec3::Y, -2.0), vertex(DVec3::Z, -2.0));
        let clipped = wet_polygon([a, b, c]);
        assert_eq!(clipped.len(), 3);
        assert!(clipped.iter().all(|v| v.depth >= 0.0 && v.stage == 10.0));
        assert_eq!(clipped.iter().filter(|v| v.depth == 0.0).count(), 2);
        assert!(wet_polygon([b, c, b]).is_empty());
    }

    /// Mesh the saved demonstration's water at several levels of detail
    /// and report where the surface is cut with water still above the
    /// terrain (a wall), and how steep the stage is across triangles.
    #[test]
    #[ignore = "requires the saved analytical deformation demonstration"]
    fn inspect_demo_water_geometry() {
        let dir = std::env::var_os("ANALYTICAL_DEMO_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.igor-cache/analytical-deformation-demo")
        });
        let evolved = EvolvedSurface::load(&dir).unwrap();
        let field = evolved.water_field().expect("the demonstration bakes its water");
        let radius = SEA_LEVEL_RADIUS_M;
        let lattice = evolved.lattice();
        let bed_at = |direction: DVec3| evolved.sample(planet_point(direction)).unwrap().0;
        // Probe the water at every whitewater source and lake-like cell.
        let mut targets: Vec<(String, DVec3)> = field
            .whitewater
            .iter()
            .step_by((field.whitewater.len() / 6).max(1))
            .map(|s| (format!("{:?} at ({:.2}, {:.2})", s.regime, s.at.0, s.at.1), super::super::bevy_vec(lattice.point(s.at.0, s.at.1))))
            .collect();
        for w in &field.waterfalls {
            targets.push((format!("waterfall lip {:.1} m", w.fall_m), super::super::bevy_vec(lattice.point(w.lip.0, w.lip.1))));
        }
        for (name, target) in targets {
            let (face, uv) = world_core::coordinates::surface_uv(target);
            for level in [16, 17, 18, 19] {
                let tile = Tile::containing(face, uv, level);
                let footprint = tile.direction(DVec2::ZERO).angle_between(tile.direction(DVec2::new(1.0 / GRID as f64, 0.0))) * radius;
                let n = GRID + 1;
                let directions: Vec<_> = (0..n * n).map(|i| tile.direction(DVec2::new((i % n) as f64, (i / n) as f64) / GRID as f64)).collect();
                let vertices: Vec<_> = directions.iter().map(|&d| sample_vertex(&evolved, d, bed_at(d), 1.5 * footprint)).collect();
                let (mut walls, mut wall_depth, mut wet, mut max_slope) = (0, 0.0f64, 0, 0.0f64);
                for y in 0..GRID {
                    for x in 0..GRID {
                        let i = y * n + x;
                        for ids in [[i, i + n, i + 1], [i + 1, i + n, i + n + 1]] {
                            let polygon = wet_polygon(ids.map(|i| vertices[i]));
                            if polygon.len() < 3 {
                                continue;
                            }
                            wet += 1;
                            for v in &polygon {
                                if v.wet == 0.0 && v.depth > 0.05 {
                                    walls += 1;
                                    wall_depth = wall_depth.max(v.depth);
                                }
                            }
                            for j in 0..polygon.len() {
                                let (a, b) = (polygon[j], polygon[(j + 1) % polygon.len()]);
                                let length = a.direction.distance(b.direction) * radius;
                                if length > 0.05 {
                                    max_slope = max_slope.max((a.stage - b.stage).abs() / length);
                                }
                            }
                        }
                    }
                }
                println!("{name}, LOD {level} ({footprint:.2} m): {wet} wet triangles; {walls} clipped vertices above the terrain (max {wall_depth:.3} m); max stage slope {max_slope:.3} m/m");
            }
        }
    }
}
