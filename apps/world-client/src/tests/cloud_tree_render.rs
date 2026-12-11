//! Planetary Cloud Tree captures and measurements (`IGOR_CLOUD_TREE=1`).
//!
//! ```sh
//! cargo test --release -p world-client cloud_tree_planetary_sweep -- --ignored --nocapture
//! ```
//!
//! `CLOUD_CAPTURE_DIR` (default `target/cloud-tree-m3`), `CLOUD_CAPTURE_SIZE`
//! (default `1280x720`) and `CLOUD_CASE` (substring of a case name) select the
//! output, its size and a subset of the poses. `IGOR_CLOUD_SET` selects the
//! renderer configuration, e.g. `config=A` (Milestone 3) or `config=F`.
//! For a matched material comparison, use `IGOR_CLOUD_TIME_SCALE=0`
//! and `CLOUD_SUN_SECONDS=0` with `config=S,material=cone` and
//! `config=S,material=hierarchical`. Set `CLOUD_SUN_STEP` to celestial
//! seconds per measured frame to exercise lighting during sun movement.
//! `CLOUD_CASE=flight` instead flies from the ground to orbit in small
//! altitude steps (`flight-NN.png`) to check that the transition from
//! instances to the far field is continuous.

use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

use bevy::{
    app::PluginsState,
    camera::RenderTarget,
    render::{pipelined_rendering::PipelinedRenderingPlugin, render_resource::TextureFormat},
    time::TimeUpdateStrategy,
    window::ExitCondition,
    winit::WinitPlugin,
};
use world_terrain::{CloudTreeDiagnostics, CloudTreeReport, PresentationSun};

use super::cloud_render::{aim_near_sun, capture, press_key, render_frame, set_camera};
use super::*;

fn report(app: &App) -> CloudTreeReport {
    *app.world().resource::<CloudTreeDiagnostics>().0.lock().unwrap()
}

/// Render until every prototype is lit and no geometry is being extracted.
fn settle(app: &mut App) -> usize {
    let mut quiet = 0;
    for frame in 0..400 {
        render_frame(app);
        let r = report(app).renderer;
        if std::env::var("CLOUD_TRACE").is_ok() && frame % 25 == 0 {
            println!("trace f{frame}: pending {} cached {} resident {} selected {} extracted {} fading {} traversed {}/{} upload {} mem {} MiB sel {:.2} ms", r.bricks_pending, r.bricks_cached, r.bricks_resident, r.bricks_selected, r.bricks_extracted, r.bricks_fading, r.instances_traversed, r.instances_drawn, r.upload_bytes, r.gpu_memory_bytes >> 20, r.cpu_select_ms);
        }
        let done = r.prototypes > 0 && r.prototypes_ready == r.prototypes && r.bricks_pending == 0 && r.bricks_fading * 50 <= r.instances_drawn.max(1) * 2;
        quiet = if done { quiet + 1 } else { 0 };
        if quiet >= 8 && frame >= 30 {
            return frame;
        }
    }
    400
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

#[test]
#[ignore = "requires a Vulkan adapter and writes screenshots"]
fn cloud_tree_planetary_sweep() {
    // Read by the terrain plugin when it is installed below.
    std::env::set_var("IGOR_CLOUD_TREE", "1");
    let output = Path::new(WORKSPACE_ROOT).join(std::env::var_os("CLOUD_CAPTURE_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("target/cloud-tree-m3")));
    fs::create_dir_all(&output).unwrap();
    let assets = WorldAssets::new(Path::new(WORKSPACE_ROOT).join("assets"));
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .build()
            .disable::<TransformPlugin>()
            .disable::<WinitPlugin>()
            .disable::<PipelinedRenderingPlugin>()
            .set(asset_plugin(&assets))
            .set(WindowPlugin { primary_window: None, exit_condition: ExitCondition::DontExit, ..default() }),
    );
    install_world(&mut app, assets, PALM_COAST_REGION);
    // `CLOUD_GPU_PASSES=1` reports Bevy's per-pass GPU times for each pose.
    let gpu_passes = std::env::var("CLOUD_GPU_PASSES").as_deref() == Ok("1");
    if gpu_passes {
        app.add_plugins(bevy::render::diagnostic::RenderDiagnosticsPlugin);
    }
    let sun_seconds = std::env::var("CLOUD_SUN_SECONDS").ok().map(|s| s.parse::<f64>().expect("CLOUD_SUN_SECONDS"));
    let sun_step = std::env::var("CLOUD_SUN_STEP").ok().map_or(0.0, |s| s.parse::<f64>().expect("CLOUD_SUN_STEP"));
    assert!(sun_step == 0.0 || sun_seconds.is_some(), "CLOUD_SUN_STEP needs CLOUD_SUN_SECONDS");
    if sun_seconds.is_some() {
        app.insert_resource(PresentationSun { seconds: sun_seconds });
    }
    // Fades and wind need time to advance.
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(1.0 / 60.0)));
    while app.plugins_state() == PluginsState::Adding {
        bevy::tasks::tick_global_task_pools_on_main_thread();
        std::thread::yield_now();
    }
    app.finish();
    app.cleanup();

    let (width, height) = std::env::var("CLOUD_CAPTURE_SIZE").ok().map_or((1280, 720), |size| {
        let (w, h) = size.split_once('x').expect("use WIDTHxHEIGHT");
        (w.parse().unwrap(), h.parse().unwrap())
    });
    let target = app.world_mut().resource_mut::<Assets<Image>>().add(Image::new_target_texture(width, height, TextureFormat::Rgba8UnormSrgb, None));
    let camera_target = target.clone();
    app.add_systems(PostStartup, move |mut commands: Commands, cameras: Query<Entity, With<WorldCamera>>, mut hud: Query<&mut Node, Without<ChildOf>>| {
        commands.entity(cameras.single().unwrap()).insert((RenderTarget::Image(camera_target.clone().into()), bevy::ui::IsDefaultUiCamera));
        for mut root in &mut hud {
            root.display = Display::None;
        }
    });
    render_frame(&mut app);
    println!("Cloud Tree sweep target: {width}x{height}");

    // The shoreline is about 9.2 km from the Palm Coast spawn toward its
    // look target; beyond it is open ocean.
    let case = std::env::var("CLOUD_CASE").ok();
    let cases: [(&str, f64, f64, f64, Option<f64>); 10] = [
        ("01-ground", 0.0, 40.0, 0.16, None),
        ("02-ground-horizon", 0.0, 40.0, 0.04, None),
        ("03-ocean", 15_000.0, 25.0, 0.07, None),
        ("04-ocean-backlit", 15_000.0, 25.0, 0.0, Some(0.0)),
        ("05-among-clouds", 4_000.0, 2_600.0, -0.02, None),
        ("06-above-clouds", 0.0, 9_000.0, -0.18, None),
        ("07-high-altitude", 0.0, 34_000.0, -0.5, None),
        ("08-near-space", 0.0, 400_000.0, -0.75, None),
        ("09-orbit", 0.0, 11_000_000.0, -1.0, None),
        // Cloud shadows on the land below (lighting validation).
        ("10-top-down", 0.0, 12_000.0, -1.0, None),
    ];
    let mut table = Vec::new();
    for (name, distance, altitude, tilt, sun) in cases {
        if case.as_ref().is_some_and(|c| !name.contains(c.as_str())) {
            continue;
        }
        if sun_seconds.is_some() {
            app.world_mut().resource_mut::<PresentationSun>().seconds = sun_seconds;
            render_frame(&mut app);
        }
        set_camera(app.world_mut(), distance, altitude, tilt);
        if let Some(offset) = sun {
            aim_near_sun(app.world_mut(), offset);
        }
        let settle_frames = settle(&mut app);
        if sun_step != 0.0 {
            capture(&mut app, &target, output.join(format!("{name}-sun-00.png")));
        }
        let (mut wall, mut gpu, mut prepare, mut population) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (mut raster, mut resolve, mut shadows, mut scattering, mut composite) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (mut shell, mut binning, mut shading) = (Vec::new(), Vec::new(), Vec::new());
        for frame in 1..=30 {
            if sun_step != 0.0 {
                app.world_mut().resource_mut::<PresentationSun>().seconds = sun_seconds.map(|s| s + f64::from(frame) * sun_step);
            }
            let start = Instant::now();
            render_frame(&mut app);
            wall.push(start.elapsed().as_secs_f64() * 1000.0);
            let r = report(&app);
            if let Some(g) = r.renderer.gpu {
                // The span from the first to the last cloud pass.
                gpu.push(f64::from(g.span_ms));
                raster.push(f64::from(g.raster_ms));
                resolve.push(f64::from(g.opaque_ms));
                shadows.push(f64::from(g.shadow_ms));
                scattering.push(f64::from(g.scatter_ms));
                composite.push(f64::from(g.composite_ms));
                shell.push(f64::from(g.translucent_ms));
                binning.push(f64::from(g.shell_bin_ms));
                shading.push(f64::from(g.shade_ms));
            }
            prepare.push(f64::from(r.renderer.cpu_prepare_ms));
            population.push(f64::from(r.population.cpu_ms));
        }
        let r = report(&app);
        if r.instances > 0 {
            let clearance = r.population.min_ground_clearance.expect("submitted cloud footprint clearance");
            assert!(clearance >= 349.99, "{name} cloud clearance {clearance}");
        }
        if let Some([low, high]) = r.population.flat_cumulus_agl {
            assert!(low >= 999.99 && high <= 2_000.01, "{name} flat cumulus AGL {low}–{high}");
        }
        let s = r.renderer;
        let line = format!(
            "{name:18} settle {settle_frames:3} | cpu split inst {:.2} sel {:.2} jobs {:.2} | submitted {:5} visible {:5} drawn {:5} (traversed {:4}) horizon-culled {:4} | tiers {:?} | points opq {:8} trn {:8} resident {:9} | covered {} | GPU span {:6.3} ms raster {:6.3} ms core {:6.3} ms shadow bake {:6.3} ms scatter bake {:6.3} ms composite {:6.3} ms shell {:6.3} ms (bin {:6.3} ms, point shade {:6.3} ms, last {}) | CPU prepare {:5.2} ms population {:5.2} ms | frame {:6.1} ms | mem {:5.0} MiB | cells {}",
            s.cpu_instances_ms,
            s.cpu_select_ms,
            s.cpu_jobs_ms,
            r.instances,
            s.instances_visible,
            s.instances_drawn,
            s.instances_traversed,
            s.instances_horizon_culled,
            r.population.per_tier,
            s.points_opaque,
            s.points_translucent,
            s.points_resident,
            s.counters.map_or("n/a".to_owned(), |c| c.covered.to_string()),
            median(gpu),
            median(raster),
            median(resolve),
            median(shadows),
            median(scattering),
            median(composite),
            median(shell),
            median(binning),
            median(shading),
            s.gpu.map_or("n/a".to_owned(), |g| format!("shade {:.2} raster {:.2} light {:.2} optics {:.2} core {:.2} trn {:.2} vol {:.2} cmp {:.2} far {:.2} (march {:.2}) at 1/{}", g.shade_ms, g.raster_ms, g.light_ms, g.optics_ms, g.opaque_ms, g.translucent_ms, g.volume_ms, g.composite_ms, g.far_ms, g.far_march_ms, s.far_scale.unwrap_or(0))),
            median(prepare),
            median(population),
            median(wall),
            s.gpu_memory_bytes as f64 / 1048576.0,
            r.population.cells_visited,
        );
        println!("{line}");
        table.push(line);
        let light = r.sunlight.map_or("cloud sunlight off".to_owned(), |l| {
            format!("cloud sunlight: casters {} entries {} max depth {:.2} bake CPU {:.2} ms GPU {:.3} ms | caster collection {:.2} ms", l.casters, l.entries, l.max_depth, l.cpu_ms, l.gpu_ms.unwrap_or(f32::NAN), r.caster_ms)
        });
        println!("{name:18} | {light}");
        table.push(format!("{name:18} | {light}"));
        if gpu_passes {
            let store = app.world().resource::<bevy::diagnostic::DiagnosticsStore>();
            let mut passes: Vec<_> = store
                .iter()
                .filter(|d| d.path().as_str().ends_with("/elapsed_gpu"))
                .filter_map(|d| Some((d.path().as_str().trim_start_matches("render/").trim_end_matches("/elapsed_gpu").to_owned(), d.average()?)))
                .collect();
            passes.sort_by(|a, b| a.0.cmp(&b.0));
            let total: f64 = passes.iter().filter(|(p, _)| !p.contains('/')).map(|(_, ms)| ms).sum();
            let line = format!("{name:18} | GPU passes total {total:.2} ms | {}", passes.iter().map(|(p, ms)| format!("{p} {ms:.3}")).collect::<Vec<_>>().join(", "));
            println!("{line}");
            table.push(line);
        }
        let clearance = format!("{name:18} | terrain clearance {:?} m | flat cumulus AGL {:?} m", r.population.min_ground_clearance, r.population.flat_cumulus_agl);
        println!("{clearance}");
        table.push(clearance);
        if sun_step != 0.0 {
            // Capture independently of timing without stepping the clock
            // during screenshot readback.
            for frame in [5, 10, 15, 20, 25, 30] {
                app.world_mut().resource_mut::<PresentationSun>().seconds = sun_seconds.map(|s| s + f64::from(frame) * sun_step);
                render_frame(&mut app);
                capture(&mut app, &target, output.join(format!("{name}-sun-{frame:02}.png")));
            }
        } else {
            capture(&mut app, &target, output.join(format!("{name}.png")));
        }
    }

    if case.as_deref() == Some("woodland") {
        // Cloud sunlight on the forest, ground cover and terrain of the
        // boreal valley used by the forest captures.
        let woodland = bevy::math::DVec3::new(-0.36285174347169147, 0.8249897523299634, 0.43327880263186114);
        for (name, height, tilt) in [("woodland-grazing", 320.0, 0.16), ("woodland-handoff", 1_700.0, 0.78), ("woodland-ground", 2.2, 0.025)] {
            super::forest_render::set_camera(app.world_mut(), woodland, height, tilt);
            if height < 5.0 {
                super::forest_render::wait_for_forest(&mut app);
            }
            settle(&mut app);
            for _ in 0..60 {
                render_frame(&mut app);
            }
            let r = report(&app);
            let light = r.sunlight.map_or("off".to_owned(), |l| format!("casters {} max depth {:.1} GPU {:.3} ms", l.casters, l.max_depth, l.gpu_ms.unwrap_or(f32::NAN)));
            let line = format!("{name} | instances {} | cloud sunlight {light} | span {:.2} ms", r.instances, r.renderer.gpu.map_or(0.0, |g| g.span_ms));
            println!("{line}");
            table.push(line);
            capture(&mut app, &target, output.join(format!("{name}.png")));
        }
    }

    if case.as_deref() == Some("flight") {
        // Ground to orbit in one simulation state: each step is a small,
        // geometric change of altitude, so a pop between instances and the
        // far field (or between far-field levels) shows as a spike in the
        // difference of consecutive frames.
        let steps = 28;
        for i in 0..steps {
            let f = f64::from(i) / f64::from(steps - 1);
            let altitude = 40.0 * (11_000_000.0f64 / 40.0).powf(f);
            let tilt = 0.12 - 1.12 * f.powf(1.5);
            set_camera(app.world_mut(), 0.0, altitude, tilt);
            settle(&mut app);
            let r = report(&app);
            let far = r.renderer.gpu.map_or("n/a".to_owned(), |g| format!("{:.2} ms at 1/{}", g.far_ms, r.renderer.far_scale.unwrap_or(0)));
            let line = format!("flight-{i:02} altitude {altitude:10.0} m tilt {tilt:+.2} | instances {:5} tiers {:?} | far {far} | span {:.2} ms", r.instances, r.population.per_tier, r.renderer.gpu.map_or(0.0, |g| g.span_ms));
            println!("{line}");
            table.push(line);
            capture(&mut app, &target, output.join(format!("flight-{i:02}.png")));
        }
    }

    if case.as_deref().is_none_or(|c| c == "wind") {
        // Wind: the same pose two simulated minutes apart.
        set_camera(app.world_mut(), 0.0, 40.0, 0.16);
        settle(&mut app);
        capture(&mut app, &target, output.join("10-wind-t0.png"));
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs(2)));
        for _ in 0..60 {
            render_frame(&mut app);
        }
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(1.0 / 60.0)));
        settle(&mut app);
        capture(&mut app, &target, output.join("11-wind-t120s.png"));
    }

    if case.as_deref().is_none_or(|c| c == "fallback") {
        // F6 switches to the previous volumetric renderer.
        set_camera(app.world_mut(), 0.0, 40.0, 0.16);
        press_key(&mut app, KeyCode::F6, Key::F6);
        for _ in 0..40 {
            render_frame(&mut app);
        }
        assert_eq!(report(&app).instances, 0, "the Cloud Tree population must stop in fallback mode");
        capture(&mut app, &target, output.join("12-fallback-volumetric.png"));
    }
    fs::write(output.join("measurements.txt"), table.join("\n") + "\n").unwrap();
}
