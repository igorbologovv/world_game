//! Mesh the regional solver's cell-centered water field. Clip its wet
//! triangles to each drawn terrain tile, retaining the native 10 m data
//! regardless of the terrain tile's level.

use bevy::math::{DVec2, DVec3};
use igor_renderer::planet_generation::surface_water::{RegionalWater, SIDE, SPACING_M};

use super::{bevy_vec, color, glam, WaterMesh};
use crate::terrain_surface::{Tile, GRID};

// Exclude the diffuse rainfall film from the opaque water pass. All depths
// (including this film) remain in the cached mass and discharge ledger.
const WET_DEPTH_M: f64 = 0.03;

// The 10 m drainage mesh is subpixel at this terrain spacing.
const MAX_FOOTPRINT_M: f64 = 1000.0;

#[derive(Clone, Copy, Debug)]
struct Vertex {
    local: DVec2,
    depth: f64,
    stage: f64,
    discharge: f64,
}

impl Vertex {
    fn lerp(self, other: Self, t: f64) -> Self {
        Self {
            local: self.local.lerp(other.local, t),
            depth: self.depth + t * (other.depth - self.depth),
            stage: self.stage + t * (other.stage - self.stage),
            discharge: self.discharge + t * (other.discharge - self.discharge),
        }
    }
}

// Sutherland-Hodgman clipping for the depth contour and four tile edges.
// Keep the cached stage and depth interpolated along exactly the same edges.
fn clip(polygon: &mut Vec<Vertex>, scratch: &mut Vec<Vertex>, distance: impl Fn(Vertex) -> f64) {
    scratch.clear();
    let Some(mut previous) = polygon.last().copied() else {
        return;
    };
    let mut previous_d = distance(previous);
    for &current in polygon.iter() {
        let d = distance(current);
        if (previous_d >= 0.0) != (d >= 0.0) {
            scratch.push(previous.lerp(current, previous_d / (previous_d - d)));
        }
        if d >= 0.0 {
            scratch.push(current);
        }
        previous = current;
        previous_d = d;
    }
    std::mem::swap(polygon, scratch);
}

// Reconstruct each shoreline on its shared simulation edge using the wet
// endpoint's hydraulic head. A dry bank contributes its bed to the
// intersection test, never a water-surface height. Adjacent triangles
// therefore agree even when a dry cell is many meters above the water.
fn hydraulic_shore(triangle: [Vertex; 3], polygon: &mut Vec<Vertex>) {
    polygon.clear();
    let mut previous = triangle[2];
    for current in triangle {
        let p_wet = previous.depth >= WET_DEPTH_M;
        let c_wet = current.depth >= WET_DEPTH_M;
        if p_wet != c_wet {
            let (wet, dry) = if p_wet {
                (previous, current)
            } else {
                (current, previous)
            };
            let bank = dry.stage - dry.depth;
            let bank_depth = (wet.stage - bank).min(dry.depth.min(WET_DEPTH_M - 1e-9));
            let t = (wet.depth - WET_DEPTH_M) / (wet.depth - bank_depth);
            polygon.push(Vertex {
                local: wet.local.lerp(dry.local, t),
                depth: WET_DEPTH_M,
                stage: wet.stage,
                discharge: wet.discharge,
            });
        }
        if c_wet {
            polygon.push(current);
        }
        previous = current;
    }
}

// Same diagonal and vertex elevations as the terrain tile, for showing the
// simulated wet footprint over coarse terrain that cannot resolve its bed.
fn tile_height(heights: &[f64], local: DVec2) -> f64 {
    let g =
        (local.clamp(DVec2::ZERO, DVec2::ONE) * GRID as f64).min(DVec2::splat(GRID as f64 - 1e-9));
    let (x, y) = (g.x as usize, g.y as usize);
    let (fx, fy) = (g.x - x as f64, g.y - y as f64);
    let a = heights[y * (GRID + 1) + x];
    let b = heights[y * (GRID + 1) + x + 1];
    let c = heights[(y + 1) * (GRID + 1) + x];
    let d = heights[(y + 1) * (GRID + 1) + x + 1];
    if fx + fy <= 1.0 {
        a + fx * (b - a) + fy * (c - a)
    } else {
        d + (1.0 - fx) * (c - d) + (1.0 - fy) * (b - d)
    }
}

pub(super) fn build(
    water: &RegionalWater,
    tile: Tile,
    footprint_m: f64,
    anchor: DVec3,
    heights: &[f64],
    hydraulic_surface: bool,
) -> Option<WaterMesh> {
    if footprint_m > MAX_FOOTPRINT_M {
        return None;
    }
    // Project the four tile corners into the simulation's gnomonic frame.
    // Tile and regional edges are straight in this projection.
    let mut low = DVec2::splat(f64::INFINITY);
    let mut high = DVec2::splat(f64::NEG_INFINITY);
    for corner in [DVec2::ZERO, DVec2::X, DVec2::Y, DVec2::ONE] {
        let uv = water.grid_coordinate(glam(tile.direction(corner)))?;
        let uv = DVec2::from_array(uv.to_array());
        low = low.min(uv);
        high = high.max(uv);
    }
    if high.min_element() < 0.0 || low.max_element() > (SIDE - 1) as f64 {
        return None;
    }
    let low = low
        .floor()
        .max(DVec2::ZERO)
        .min(DVec2::splat((SIDE - 1) as f64));
    let high = high
        .ceil()
        .max(DVec2::ZERO)
        .min(DVec2::splat((SIDE - 1) as f64));
    let radius = water.radius_m();
    // This is a render-only counterpart to the existing coarse river ribbon
    // lift. At resolved LODs the mesh uses the stored absolute water stages.
    // At coarse LODs it displays the same wet footprint and depth against the
    // tile's filtered ground, which would otherwise bury narrow streams.
    let coarse = if hydraulic_surface {
        0.0
    } else {
        (footprint_m / SPACING_M - 1.0).clamp(0.0, 1.0)
    };
    let lift = 0.3 + 0.03 * footprint_m;
    let mut mesh = WaterMesh {
        positions: Vec::new(),
        normals: Vec::new(),
        colors: Vec::new(),
        indices: Vec::new(),
    };
    let mut polygon = Vec::with_capacity(8);
    let mut scratch = Vec::with_capacity(8);
    let cells = water.cells();

    for y in low.y as usize..high.y as usize {
        for x in low.x as usize..high.x as usize {
            let coords = [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)];
            let indices = coords.map(|(x, y)| y * SIDE + x);
            let depths = indices.map(|i| water.display_depth_m(i));
            if depths.iter().all(|&depth| depth < WET_DEPTH_M) {
                continue;
            }
            let corners = std::array::from_fn::<_, 4, _>(|i| {
                let (x, y) = coords[i];
                let cell = cells[indices[i]];
                Vertex {
                    local: tile.local_of(bevy_vec(water.direction(x as f64, y as f64))),
                    depth: depths[i],
                    stage: cell.bed_m + depths[i],
                    discharge: water.mean_discharge_m3_s(indices[i]),
                }
            });
            // Alternate diagonals to avoid imposing a preferred drawing
            // direction on water contours within the simulation grid.
            let triangles = if (x + y) % 2 == 0 {
                [[0, 2, 1], [1, 2, 3]]
            } else {
                [[0, 2, 3], [0, 3, 1]]
            };
            for triangle in triangles {
                let vertices = triangle.map(|i| corners[i]);
                if hydraulic_surface {
                    hydraulic_shore(vertices, &mut polygon);
                } else {
                    polygon.clear();
                    polygon.extend(vertices);
                    clip(&mut polygon, &mut scratch, |v| v.depth - WET_DEPTH_M);
                }
                clip(&mut polygon, &mut scratch, |v| v.local.x);
                clip(&mut polygon, &mut scratch, |v| 1.0 - v.local.x);
                clip(&mut polygon, &mut scratch, |v| v.local.y);
                clip(&mut polygon, &mut scratch, |v| 1.0 - v.local.y);
                if polygon.len() < 3 {
                    continue;
                }
                let base = mesh.positions.len() as u32;
                for &v in &polygon {
                    let p = tile.direction(v.local);
                    let level = if coarse > 0.0 {
                        let displayed = tile_height(heights, v.local) + v.depth + lift;
                        v.stage + coarse * (displayed - v.stage)
                    } else {
                        v.stage
                    };
                    mesh.positions
                        .push((p * (radius + level) - anchor).as_vec3().to_array());
                    mesh.normals.push(p.as_vec3().to_array());
                    // Depth and discharge are simulated values; deep pools
                    // retain the deeper existing river-water palette.
                    let mut rgba = color(v.discharge);
                    let deep = (v.depth / 2.0).clamp(0.0, 1.0) as f32;
                    for k in 0..3 {
                        rgba[k] += deep * ([0.025, 0.075, 0.11][k] - rgba[k]);
                    }
                    mesh.colors.push(rgba);
                }
                for k in 1..polygon.len() as u32 - 1 {
                    mesh.indices
                        .extend_from_slice(&[base, base + k, base + k + 1]);
                }
            }
        }
    }
    (!mesh.indices.is_empty()).then_some(mesh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dry_bank_does_not_raise_hydraulic_surface() {
        let wet = Vertex {
            local: DVec2::ZERO,
            depth: 0.2,
            stage: 100.2,
            discharge: 1.0,
        };
        let bank = Vertex {
            local: DVec2::X,
            depth: 0.0,
            stage: 140.0,
            discharge: 0.0,
        };
        let other_bank = Vertex {
            local: DVec2::Y,
            depth: 0.0,
            stage: 120.0,
            discharge: 0.0,
        };
        let mut polygon = Vec::new();
        hydraulic_shore([wet, bank, other_bank], &mut polygon);
        assert_eq!(polygon.len(), 3);
        assert!(polygon.iter().all(|v| v.stage == wet.stage));
        assert!(polygon.iter().all(|v| v.local.length() < 0.01));
        // Sharing the same bank edge from a different triangle produces
        // exactly the same shoreline point.
        let mut adjacent = Vec::new();
        hydraulic_shore(
            [
                bank,
                wet,
                Vertex {
                    local: -DVec2::Y,
                    ..other_bank
                },
            ],
            &mut adjacent,
        );
        assert_eq!(
            polygon.iter().find(|v| v.local.x > 0.0).unwrap().local,
            adjacent.iter().find(|v| v.local.x > 0.0).unwrap().local
        );
    }

    #[test]
    fn wet_contour_and_tile_clip_interpolate_stage() {
        let vertex = |x, y, depth| Vertex {
            local: DVec2::new(x, y),
            depth,
            stage: 100.0 + x,
            discharge: 2.0,
        };
        let mut polygon = vec![
            vertex(-0.2, 0.5, 0.1),
            vertex(0.5, 1.2, 0.1),
            vertex(0.8, 0.5, 0.0),
        ];
        let mut scratch = Vec::new();
        clip(&mut polygon, &mut scratch, |v| v.depth - WET_DEPTH_M);
        clip(&mut polygon, &mut scratch, |v| v.local.x);
        clip(&mut polygon, &mut scratch, |v| 1.0 - v.local.y);
        assert!(polygon.len() >= 3);
        assert!(polygon.iter().all(|v| v.depth >= WET_DEPTH_M - 1e-12
            && v.local.x >= -1e-12
            && v.local.y <= 1.0 + 1e-12
            && (v.stage - 100.0 - v.local.x).abs() < 1e-12));
    }
}
