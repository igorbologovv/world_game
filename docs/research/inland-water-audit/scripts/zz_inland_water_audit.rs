//! TEMPORARY read-only audit probe (not for commit). Builds the island-ch6
//! window planet exactly like the client and samples rendered terrain,
//! lake coverage and river cross-sections at several LOD footprints.
use igor_renderer::planet_generation::{
    hydrology::global::{GlobalRiverConfig, GlobalRivers, WindowTerrain},
    GeographyConfig, Planet, PlanetConfig, PlanetPoint, TerrainDeformation,
};
use igor_renderer::glam::DVec3;
use rayon::prelude::*;
use std::{fs, io::Write, path::PathBuf, sync::Arc};

const R: f64 = 3_389_501.1;
const FPS: [f64; 5] = [0.65, 20.7, 82.7, 331.0, 1324.0];

fn write_f32(path: PathBuf, v: &[f32]) {
    let mut f = fs::File::create(path).unwrap();
    for x in v {
        f.write_all(&x.to_le_bytes()).unwrap();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = PathBuf::from(&args[1]);
    let out = PathBuf::from(&args[2]);
    let part = args.get(3).map(String::as_str).unwrap_or("all");
    fs::create_dir_all(&out).unwrap();
    let base = Planet::new(PlanetConfig { seed: 42, ..Default::default() })
        .unwrap()
        .with_terrain_deformation(TerrainDeformation::Revised)
        .with_ground_detail(false)
        .with_geography(GeographyConfig::default())
        .unwrap();
    let window = WindowTerrain::load(&dir).unwrap();
    let mut planet = base.with_window_evolution(Arc::new(window));
    let hydrology = Arc::new(planet.window_evolution().unwrap().load_hydrology(&dir).unwrap());
    planet = planet.with_global_hydrology(hydrology.clone());
    let clock = std::time::Instant::now();
    let rivers = GlobalRivers::build(&planet, &hydrology, GlobalRiverConfig::for_window(hydrology.grid())).unwrap();
    eprintln!("rivers {:?} in {:.1}s", rivers.stats(), clock.elapsed().as_secs_f64());
    let full = planet.clone().with_global_rivers(Arc::new(rivers));
    let dry = full.without_rivers();
    let rivers = full.global_rivers().unwrap().clone();
    let window = full.window_evolution().unwrap().clone();
    let grid = hydrology.grid();
    let n = grid.len();
    let ground = |p: &Planet, q: DVec3, fp: f64| -> f64 {
        let s = p.sample_terrain(PlanetPoint::from_cartesian(q).unwrap(), fp).surface;
        if s.marine { f64::NAN } else { s.bed_elevation_m }
    };

    if part == "all" || part == "cells" {
        // A) cell-centre heights, dry and full, at each footprint.
        for (i, &fp) in FPS.iter().enumerate() {
            for (name, p) in [("dry", &dry), ("full", &full)] {
                let v: Vec<f32> = (0..n as u32).into_par_iter().map(|c| {
                    if hydrology.is_marine(c) { return f32::NAN; }
                    ground(p, grid.point(c).at_radius(1.0), fp) as f32
                }).collect();
                write_f32(out.join(format!("{name}_fp{i}.f32")), &v);
            }
            eprintln!("cells fp {fp} done {:.0}s", clock.elapsed().as_secs_f64());
        }
    }

    if part == "all" || part == "sub" {
        // B) 4x4 subcell stats per land cell at three footprints.
        let offsets: Vec<(f64, f64)> = (0..16).map(|k| ((k % 4) as f64 / 4.0 - 0.375, (k / 4) as f64 / 4.0 - 0.375)).collect();
        let spacing = grid.spacing_m();
        for (i, &fp) in [0.65, 82.7, 331.0].iter().enumerate() {
            let stats: Vec<[f32; 8]> = (0..n as u32).into_par_iter().map(|c| {
                if hydrology.is_marine(c) { return [f32::NAN; 8]; }
                let centre = grid.point(c).at_radius(1.0);
                let east = DVec3::new(-centre.z, 0.0, centre.x).normalize();
                let north = centre.cross(east);
                let (mut sd, mut sd2, mut mind, mut sf) = (0.0, 0.0, f64::INFINITY, 0.0);
                let (mut support, mut wet, mut depth) = (0.0, 0.0, 0.0);
                let mut cnt = 0.0;
                for &(u, v) in &offsets {
                    let q = (centre + (east * u + north * v) * spacing / R).normalize();
                    let d = ground(&dry, q, fp);
                    let f = ground(&full, q, fp);
                    if !d.is_finite() || !f.is_finite() { continue; }
                    cnt += 1.0;
                    sd += d; sd2 += d * d; mind = mind.min(d); sf += f;
                    if let Some((_, lake)) = window.lake_surface_at(PlanetPoint::from_cartesian(q).unwrap(), &hydrology) {
                        support += 1.0;
                        if f < lake.stage_m { wet += 1.0; depth += lake.stage_m - f; }
                    }
                }
                if cnt == 0.0 { return [f32::NAN; 8]; }
                let m = sd / cnt;
                [m as f32, (sd2 / cnt - m * m).max(0.0).sqrt() as f32, mind as f32, (sf / cnt) as f32,
                 (support / cnt) as f32, (wet / cnt) as f32, if wet > 0.0 { (depth / wet) as f32 } else { 0.0 }, cnt as f32]
            }).collect();
            let flat: Vec<f32> = stats.iter().flatten().copied().collect();
            write_f32(out.join(format!("sub_fp{i}.f32")), &flat);
            eprintln!("sub fp {fp} done {:.0}s", clock.elapsed().as_secs_f64());
        }
    }

    if part == "all" || part == "rivers" {
        // C) river cross-sections.
        let centre = grid.point(grid.id(grid.columns() / 2, grid.rows() / 2)).at_radius(1.0);
        let reaches = rivers.water_reaches(centre, 600_000.0, 0.0);
        let mut rows: Vec<(usize, usize, DVec3, DVec3, f64, f64, f64, f64, f64)> = Vec::new();
        for reach in &reaches {
            let profile = rivers.profile(reach.river.0 as usize);
            let v = &reach.vertices;
            for k in 0..v.len() {
                let t = if k + 1 < v.len() { v[k + 1].point - v[k].point } else { v[k].point - v[k - 1].point };
                let across = t.cross(v[k].point).normalize_or_zero();
                rows.push((reach.river.0 as usize, k, v[k].point, across, f64::from(v[k].discharge_m3_s), f64::from(v[k].water_surface_m), f64::from(v[k].half_wet_m), profile[k].1, f64::from(v[k].distance_m)));
            }
        }
        let fps = [0.65, 5.2, 20.7, 82.7, 331.0];
        let lines: Vec<String> = rows.par_iter().map(|&(ri, k, p, across, q, water, half, bed, dist)| {
            let w = 2.0 * half;
            let at = |off: f64| (p + across * off / R).normalize();
            let mut s = format!("{ri},{k},{dist:.1},{q:.3},{water:.3},{half:.3},{bed:.3}");
            let cell = PlanetPoint::from_cartesian(p).and_then(|pp| hydrology.cell_at_checked(pp));
            let (lake, cell_id) = match cell { Some(c) => (hydrology.lake_at_cell(c).map_or(-1i64, i64::from), c as i64), None => (-1, -1) };
            s += &format!(",{cell_id},{lake}");
            s += &format!(",{:.3},{:.3},{:.3}", ground(&dry, p, 0.65), ground(&dry, at(w), 0.65), ground(&dry, at(-w), 0.65));
            for &fp in &fps {
                let sample = full.sample_terrain(PlanetPoint::from_cartesian(p).unwrap(), fp);
                let has_water = sample.river_water.map_or(-1.0, |rw| rw.depth_m);
                s += &format!(",{:.3},{:.3}", if sample.surface.marine { f64::NAN } else { sample.surface.bed_elevation_m }, has_water);
                for off in [0.5 * w, w, 2.0 * w, 100.0, 300.0] {
                    s += &format!(",{:.3},{:.3}", ground(&full, at(off), fp), ground(&full, at(-off), fp));
                }
            }
            // Lateral extent of the rendered terrain below the water surface at fine LOD.
            let mut extent = [0.0f64; 2];
            for (j, sign) in [1.0, -1.0].iter().enumerate() {
                let mut off = 0.0;
                while off < 1500.0 {
                    let g = ground(&full, at(sign * (off + 2.0)), 0.65);
                    if !g.is_finite() || g >= water { break; }
                    off += 2.0;
                }
                extent[j] = off;
            }
            s += &format!(",{:.1},{:.1}", extent[0], extent[1]);
            s
        }).collect();
        let mut f = fs::File::create(out.join("rivers.csv")).unwrap();
        writeln!(f, "# reach,k,dist,q,water,half_wet,bed,cell,lake,dry0,dry_w,dry_-w,[fp: ground,riverdepth,(+-0.5w,+-w,+-2w,+-100,+-300)]x5,ext+,ext-").unwrap();
        for l in lines { writeln!(f, "{l}").unwrap(); }
        eprintln!("rivers done {:.0}s", clock.elapsed().as_secs_f64());
    }
}
