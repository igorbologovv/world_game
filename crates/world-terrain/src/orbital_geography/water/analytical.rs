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

use igor_renderer::planet_generation::hydrology::landscape::{EvolvedSurface, FlowRegime, WaterField as EvolvedWaterField};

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

/// Coarsest level whose tiles are measured against the water: a coarser
/// tile near the water is split for its spacing anyway.
const ERROR_MIN_LEVEL: u8 = 14;
/// Share of the local water depth by which the drawn terrain may depart
/// from the analytic terrain under the water.
const DEPTH_SHARE: f64 = 0.25;

/// Height of a tile's drawn terrain at tile-local `local` (0 to 1 across
/// the tile): the planar triangle of its grid (`heights`, row-major) that
/// the GPU draws, split as [`build`] splits it.
pub(super) fn drawn_height(heights: &[f64], local: DVec2) -> f64 {
    let n = GRID + 1;
    let g = local * GRID as f64;
    let (x, y) = (g.x.floor().clamp(0.0, GRID as f64 - 1.0), g.y.floor().clamp(0.0, GRID as f64 - 1.0));
    let (fx, fy) = (g.x - x, g.y - y);
    let i = y as usize * n + x as usize;
    // Triangles [i, i + n, i + 1] and [i + 1, i + n, i + n + 1].
    if fx + fy <= 1.0 {
        heights[i] + fx * (heights[i + 1] - heights[i]) + fy * (heights[i + n] - heights[i])
    } else {
        let h = heights[i + n + 1];
        h + (1.0 - fx) * (heights[i + n] - h) + (1.0 - fy) * (heights[i + 1] - h)
    }
}

/// The most a tile's drawn terrain (grid `heights` at spacing
/// `footprint_m`) departs from the analytic terrain under the interior of
/// the baked water, counting only departures of more than a quarter of the
/// water's depth there (m); 0 if the tile resolves its water. Interior
/// cells of the field are checked (one per cell, or one per few cells on
/// coarse tiles); at the shore the depth vanishes and the drawn shoreline
/// is the intersection with the drawn terrain.
pub(super) fn terrain_error(tile: Tile, footprint_m: f64, heights: &[f64], evolved: &EvolvedSurface) -> f64 {
    if tile.level() < ERROR_MIN_LEVEL || heights.len() != (GRID + 1) * (GRID + 1) {
        return 0.0;
    }
    let Some(field) = evolved.water_field() else { return 0.0 };
    let (lattice, surface) = (evolved.lattice(), evolved.surface());
    let (mut lo, mut hi) = (DVec2::INFINITY, DVec2::NEG_INFINITY);
    for y in 0..=4 {
        for x in 0..=4 {
            let direction = tile.direction(DVec2::new(x as f64, y as f64) / 4.0);
            if let Some((u, v)) = lattice.of_point(planet_point(direction)) {
                lo = lo.min(DVec2::new(u, v));
                hi = hi.max(DVec2::new(u, v));
            }
        }
    }
    if !lo.x.is_finite() {
        return 0.0;
    }
    let (du, dv) = field.cell_position((1, 1));
    let (i0, i1) = ((lo.x / du).floor() as i32 - 1, (hi.x / du).ceil() as i32 + 1);
    let (j0, j1) = ((lo.y / dv).floor() as i32 - 1, (hi.y / dv).ceil() as i32 + 1);
    let stride = (footprint_m / (4.0 * field.cell_m())).floor().max(1.0) as i32;
    let block = EvolvedWaterField::BLOCK_CELLS;
    let interior = |c: (i32, i32)| field.field_cell(c).is_some_and(|c| !c.shore);
    let mut error = 0.0f64;
    for (bx, by) in field.block_keys() {
        let (bi, bj) = (bx * block, by * block);
        if bi > i1 || bi + block <= i0 || bj > j1 || bj + block <= j0 {
            continue;
        }
        for j in bj.max(j0)..(bj + block).min(j1 + 1) {
            if j.rem_euclid(stride) != 0 {
                continue;
            }
            for i in bi.max(i0)..(bi + block).min(i1 + 1) {
                if i.rem_euclid(stride) != 0 {
                    continue;
                }
                let Some(cell) = field.field_cell((i, j)) else { continue };
                if cell.shore || cell.regime == FlowRegime::Fall || ![(i - 1, j), (i + 1, j), (i, j - 1), (i, j + 1)].into_iter().all(interior) {
                    continue;
                }
                let (u, v) = field.cell_position((i, j));
                let ground = surface.height_at(u, v);
                let depth = f64::from(cell.stage_m) - ground;
                if depth <= 0.0 {
                    continue;
                }
                let local = tile.local_of(super::bevy_vec(lattice.point(u, v)));
                if local.min_element() < 0.0 || local.max_element() > 1.0 {
                    continue;
                }
                let departure = (drawn_height(heights, local) - ground).abs();
                if departure > DEPTH_SHARE * depth {
                    error = error.max(departure);
                }
            }
        }
    }
    error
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

    /// Height of the drawn terrain of `level` at a direction, from tile
    /// vertices that sample `bed_at` exactly as the tile builder does.
    fn drawn_height_at(bed_at: &dyn Fn(DVec3) -> f64, direction: DVec3, level: u8) -> f64 {
        thread_local! {
            static TILES: std::cell::RefCell<std::collections::HashMap<Tile, Vec<f64>>> = Default::default();
        }
        let (face, uv) = world_core::coordinates::surface_uv(direction);
        let tile = Tile::containing(face, uv, level);
        let n = GRID + 1;
        TILES.with(|tiles| {
            let mut tiles = tiles.borrow_mut();
            let heights = tiles.entry(tile).or_insert_with(|| {
                (0..n * n).map(|i| bed_at(tile.direction(DVec2::new((i % n) as f64, (i / n) as f64) / GRID as f64))).collect()
            });
            drawn_height(heights, tile.local_of(direction))
        })
    }

    /// Compare, along every path of the saved demonstration's flow network
    /// (`flow-debug.csv`), the analytic terrain, the drawn terrain at each
    /// level of detail, the network's section bed and level, and the baked
    /// field's stage: on the flow line, and across each wetted section.
    /// `PROFILE_PATH` prints one path's profile in full.
    #[test]
    #[ignore = "requires the saved analytical deformation demonstration"]
    fn inspect_demo_water_terrain_agreement() {
        let dir = std::env::var_os("ANALYTICAL_DEMO_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.igor-cache/analytical-deformation-demo")
        });
        let evolved = EvolvedSurface::load(&dir).unwrap();
        let lattice = evolved.lattice();
        let radius = SEA_LEVEL_RADIUS_M;
        let bed_at = |direction: DVec3| evolved.sample(planet_point(direction)).unwrap().0;
        let at = |u: f64, v: f64| super::super::bevy_vec(lattice.point(u, v));
        let stage_at = |d: DVec3| evolved.water_at(planet_point(d)).filter(|w| !w.shore).map(|w| w.stage_m);
        let text = std::fs::read_to_string(dir.join("flow-debug.csv")).unwrap();
        let mut lines = text.lines().filter(|l| !l.starts_with('#'));
        let header: Vec<_> = lines.next().unwrap().split(',').collect();
        let column = |name: &str| header.iter().position(|&h| h == name).unwrap();
        let (kind, path, u, v, bed, water) = (column("kind"), column("path"), column("u"), column("v"), column("bed_m"), column("water_m"));
        let edges = [column("left_u"), column("left_v"), column("right_u"), column("right_v")];
        let mut paths: std::collections::BTreeMap<u32, Vec<Vec<f64>>> = Default::default();
        for line in lines {
            let f: Vec<_> = line.split(',').collect();
            if f[kind] == "point" {
                let n = |i: usize| f[i].parse::<f64>().unwrap_or(f64::NAN);
                paths.entry(f[path].parse().unwrap()).or_default().push(vec![n(u), n(v), n(bed), n(water), n(edges[0]), n(edges[1]), n(edges[2]), n(edges[3])]);
            }
        }
        let levels = [16u8, 17, 18, 19];
        let profile: Option<u32> = std::env::var("PROFILE_PATH").ok().and_then(|p| p.parse().ok());
        for (p, sections) in &paths {
            let full = profile == Some(*p);
            if full {
                println!("path {p}: s m | analytic | net bed | net level | field stage | field depth | drawn L16 L17 L18 L19 (depth over drawn)");
            }
            // Flow line, every 0.25 m between section centres.
            let (mut length, mut s) = (0.0, 0.0);
            let mut buried = [0.0f64; 4];
            let mut worst = [0.0f64; 4];
            let mut bed_offset = 0.0f64;
            let (mut field_low, mut field_dry) = (0.0f64, 0.0);
            for w in sections.windows(2) {
                let (a, b) = (at(w[0][0], w[0][1]), at(w[1][0], w[1][1]));
                let span = a.distance(b) * radius;
                let steps = (span / 0.25).ceil().max(1.0) as usize;
                for k in 0..steps {
                    let t = k as f64 / steps as f64;
                    let d = a.lerp(b, t).normalize();
                    let analytic = bed_at(d);
                    let net_bed = w[0][2] + t * (w[1][2] - w[0][2]);
                    let net_level = w[0][3] + t * (w[1][3] - w[0][3]);
                    bed_offset = bed_offset.max((analytic - net_bed).abs());
                    let stage = stage_at(d);
                    let ds = span / steps as f64;
                    length += ds;
                    match stage {
                        Some(stage) => field_low = field_low.max(net_level - stage),
                        None => field_dry += ds,
                    }
                    let level = stage.unwrap_or(net_level);
                    let drawn = levels.map(|l| drawn_height_at(&bed_at, d, l));
                    for i in 0..4 {
                        let depth = level - drawn[i];
                        if depth <= 0.0 && level > analytic {
                            buried[i] += ds;
                        }
                        worst[i] = worst[i].max(drawn[i] - analytic);
                    }
                    if full && k % 4 == 0 && std::env::var_os("PROFILE_CELLS").is_some() {
                        // The four field cells around the point: stage − analytic
                        // terrain at the cell centre, s = shore ring.
                        let field = evolved.water_field().unwrap();
                        let (pu, pv) = lattice.of_point(planet_point(d)).unwrap();
                        let (du, dv) = field.cell_position((1, 1));
                        let (x, y) = ((pu / du).floor() as i32, (pv / dv).floor() as i32);
                        let cells: Vec<String> = [(0, 0), (1, 0), (0, 1), (1, 1)]
                            .iter()
                            .map(|&(dx, dy)| match field.field_cell((x + dx, y + dy)) {
                                Some(c) => {
                                    let (cu, cv) = field.cell_position((x + dx, y + dy));
                                    let ground = evolved.surface().height_at(cu, cv);
                                    format!("{:7.3}{:+.2}{}", c.stage_m, f64::from(c.stage_m) - ground, if c.shore { "s" } else { " " })
                                }
                                None => "   none     ".into(),
                            })
                            .collect();
                        println!("        cells {}", cells.join(" "));
                        // The same cells with the level the network's
                        // sections give at each cell centre (a section line
                        // swept between the two sections around it), and
                        // the point's stage from interpolated depths.
                        let surface = evolved.surface();
                        let metric = |q: (f64, f64)| (q.0 * surface.lattice.dx_m(q.1), q.1 * surface.lattice.dy_m());
                        let ideal = |q: (f64, f64)| -> Option<f64> {
                            let q = metric(q);
                            for w in sections.windows(2) {
                                let c = |s: &Vec<f64>| metric((s[0], s[1]));
                                let along = |s: &Vec<f64>| {
                                    let (l, r) = (metric((s[4], s[5])), metric((s[6], s[7])));
                                    let n = (r.0 - l.0, r.1 - l.1);
                                    let len = n.0.hypot(n.1);
                                    (-n.1 / len, n.0 / len)
                                };
                                let (ca, cb, ta, tb) = (c(&w[0]), c(&w[1]), along(&w[0]), along(&w[1]));
                                let f = |t: f64| {
                                    let p = (ca.0 + t * (cb.0 - ca.0), ca.1 + t * (cb.1 - ca.1));
                                    let n = (ta.0 + t * (tb.0 - ta.0), ta.1 + t * (tb.1 - ta.1));
                                    (q.0 - p.0) * n.0 + (q.1 - p.1) * n.1
                                };
                                let (mut lo, mut hi) = (0.0, 1.0);
                                if f(lo) * f(hi) > 0.0 {
                                    continue;
                                }
                                for _ in 0..40 {
                                    let mid = 0.5 * (lo + hi);
                                    if f(lo) * f(mid) <= 0.0 { hi = mid } else { lo = mid }
                                }
                                let t = 0.5 * (lo + hi);
                                let p = (ca.0 + t * (cb.0 - ca.0), ca.1 + t * (cb.1 - ca.1));
                                if (q.0 - p.0).hypot(q.1 - p.1) < 4.0 {
                                    return Some(w[0][3] + t * (w[1][3] - w[0][3]));
                                }
                            }
                            None
                        };
                        let mut interpolated = 0.0;
                        let (fx, fy) = (pu / du - f64::from(x), pv / dv - f64::from(y));
                        let ideals: Vec<String> = [(0, 0, (1.0 - fx) * (1.0 - fy)), (1, 0, fx * (1.0 - fy)), (0, 1, (1.0 - fx) * fy), (1, 1, fx * fy)]
                            .iter()
                            .map(|&(dx, dy, w)| {
                                let (cu, cv) = field.cell_position((x + dx, y + dy));
                                let ground = surface.height_at(cu, cv);
                                if let Some(c) = field.field_cell((x + dx, y + dy)) {
                                    interpolated += w * (f64::from(c.stage_m) - ground);
                                }
                                ideal((cu, cv)).map_or("   -        ".into(), |l| format!("{l:7.3}{:+.2} ", l - ground))
                            })
                            .collect();
                        println!("        ideal {}  depth-interpolated stage {:.3}", ideals.join(" "), analytic + interpolated);
                    }
                    if full && k % 4 == 0 {
                        println!(
                            "{s:6.2} | {analytic:7.3} | {net_bed:7.3} | {net_level:7.3} | {} | {} | {}",
                            stage.map_or("    dry".into(), |x| format!("{x:7.3}")),
                            stage.map_or("    -".into(), |x| format!("{:6.3}", x - analytic)),
                            drawn.iter().map(|h| format!("{h:7.3} ({:+.2})", level - h)).collect::<Vec<_>>().join(" "),
                        );
                    }
                    s += ds;
                }
            }
            // Cross-sections: share of the wetted width (water above the
            // analytic terrain) where the drawn terrain covers the water.
            let mut covered = [0.0f64; 4];
            let mut wet_width = 0.0;
            for sec in sections {
                if sec[4].is_nan() {
                    continue;
                }
                let (l, r) = (at(sec[4], sec[5]), at(sec[6], sec[7]));
                let width = l.distance(r) * radius;
                let steps = (width / 0.1).ceil().max(1.0) as usize;
                let mut row = Vec::new();
                for k in 0..=steps {
                    let d = l.lerp(r, k as f64 / steps as f64).normalize();
                    let analytic = bed_at(d);
                    if sec[3] <= analytic {
                        continue;
                    }
                    wet_width += width / steps as f64;
                    let drawn = levels.map(|lv| drawn_height_at(&bed_at, d, lv));
                    for i in 0..4 {
                        if drawn[i] >= sec[3] {
                            covered[i] += width / steps as f64;
                        }
                    }
                    if full {
                        row.push(format!("{:+.2}/{:+.2}", sec[3] - analytic, sec[3] - drawn[1]));
                    }
                }
                if full {
                    println!("section bed {:.3} level {:.3} width {width:.2} m, depth analytic/L17: {}", sec[2], sec[3], row.join(" "));
                }
            }
            println!(
                "path {p}: {length:.0} m; flow line under the drawn terrain while wet on the analytic one: {}; drawn above analytic at most {}; \
                 wet section width covered by drawn terrain: {}; |analytic − section bed| on the line ≤ {bed_offset:.3} m; field ≤ {field_low:.3} m below the net level, dry {field_dry:.1} m",
                levels.iter().zip(buried).map(|(l, b)| format!("L{l} {b:.1} m")).collect::<Vec<_>>().join(", "),
                levels.iter().zip(worst).map(|(l, w)| format!("L{l} {w:.2} m")).collect::<Vec<_>>().join(", "),
                levels.iter().zip(covered).map(|(l, c)| format!("L{l} {:.0} %", 100.0 * c / wet_width.max(1e-9))).collect::<Vec<_>>().join(", "),
            );
            // The level-of-detail water error of the tiles the flow line
            // crosses (what the terrain planner refines on).
            let mut tiles = std::collections::HashMap::new();
            for sec in sections {
                let d = at(sec[0], sec[1]);
                let (face, uv) = world_core::coordinates::surface_uv(d);
                for level in 14..=19u8 {
                    let tile = Tile::containing(face, uv, level);
                    tiles.entry(tile).or_insert_with(|| {
                        let n = GRID + 1;
                        let heights: Vec<f64> = (0..n * n).map(|i| bed_at(tile.direction(DVec2::new((i % n) as f64, (i / n) as f64) / GRID as f64))).collect();
                        let footprint = tile.direction(DVec2::ZERO).angle_between(tile.direction(DVec2::new(1.0 / GRID as f64, 0.0))) * radius;
                        terrain_error(tile, footprint, &heights, &evolved)
                    });
                }
            }
            let by_level: Vec<String> = (14..=19u8)
                .map(|level| {
                    let errors: Vec<f64> = tiles.iter().filter(|(t, _)| t.level() == level).map(|(_, &e)| e).collect();
                    let flagged = errors.iter().filter(|&&e| e > 0.0).count();
                    format!("L{level} {flagged}/{} tiles, max {:.2} m", errors.len(), errors.iter().copied().fold(0.0, f64::max))
                })
                .collect();
            println!("path {p}: tile water error {}", by_level.join("; "));
        }
    }
}
