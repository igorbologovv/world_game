//! Offscreen altitude sweep and steady-state frame timing on the active adapter.

use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

use bevy::time::TimeUpdateStrategy;

use bevy::{
    app::PluginsState,
    camera::RenderTarget,
    diagnostic::{DiagnosticPath, DiagnosticsStore},
    math::DVec3,
    render::{
        diagnostic::RenderDiagnosticsPlugin,
        pipelined_rendering::PipelinedRenderingPlugin,
        render_resource::{PollType, TextureFormat},
        renderer::RenderDevice,
        view::screenshot::{save_to_disk, Screenshot, ScreenshotCaptured},
        RenderApp,
    },
    ui::IsDefaultUiCamera,
    window::ExitCondition,
    winit::WinitPlugin,
};

use world_core::canopy::ForestCanopy;
use world_vegetation::ForestRenderStats;

use super::*;

#[test]
#[ignore = "requires a Vulkan adapter and writes Colibri validation screenshots"]
fn colibri_fauna_horizon_sweep() {
    let active = |flag| std::env::var(flag).as_deref() == Ok("1");
    let birds = active("IGOR_BIRDS");
    let cover = active("IGOR_GROUND_COVER_HORIZON");
    let inspect = active("IGOR_BIRD_INSPECT");
    let variant = match (birds, cover, inspect) {
        (_, _, true) => "inspect",
        (false, false, _) => "baseline",
        (true, false, _) if !active("IGOR_PLANT_POINTS") => "bird-pass",
        (true, false, _) => "birds",
        (false, true, _) => "cover",
        (true, true, _) => "both",
    };
    let output = Path::new(WORKSPACE_ROOT)
        .join("target/fauna-horizon")
        .join(variant);
    fs::create_dir_all(&output).unwrap();
    let (mut app, target) = render_app_with_size(
        if inspect { 1440 } else { 960 },
        if inspect { 900 } else { 540 },
    );
    for mut node in app
        .world_mut()
        .query_filtered::<&mut Node, Without<ChildOf>>()
        .iter_mut(app.world_mut())
    {
        node.display = Display::None;
    }
    let up = terrain_aligned_direction(PALM_COAST_REGION.spawn.direction);
    let toward = terrain_aligned_direction(PALM_COAST_REGION.spawn.look_at);
    let forward = (toward - up * toward.dot(up)).normalize();
    let across = forward.cross(up);
    let move_by = |a: f64, b: f64| (up + (forward * a + across * b) / RADIUS).normalize();
    let mountain = DVec3::new(-0.3628517435, 0.8249897523, 0.4332788026).normalize();
    set_camera(app.world_mut(), up, 2.2, 0.04);
    move_explorer(app.world_mut(), up);
    for _ in 0..110 {
        render_frame(&mut app);
    }
    if inspect {
        if active("IGOR_POINT_FOREST") {
            wait_for_forest(&mut app);
        }
        capture(&mut app, &target, &output, "species");
        return;
    }
    let first_cell = camera_cell(app.world_mut());
    for (scene, frames) in [
        ("ground", 54),
        ("flight", 66),
        ("mountain", 48),
        ("origin", 72),
    ] {
        let camera_pose = |frame: usize| {
            let t = frame as f64;
            match scene {
                "ground" => (move_by(t * 0.12, 0.0), 2.2, 0.04),
                "flight" => (move_by(t * 1.65, 16.0), 43.0, 0.28),
                "mountain" => (mountain, 430.0, 0.41),
                _ => (move_by(85.0 + t * 7.5, 26.0 + t * 0.64), 74.0, 0.30),
            }
        };
        let (direction, height, tilt) = camera_pose(0);
        set_camera(app.world_mut(), direction, height, tilt);
        move_explorer(app.world_mut(), direction);
        for _ in 0..50 {
            render_frame(&mut app);
        }
        let mut cpu = Vec::new();
        let mut pacing = Vec::new();
        let mut opaque = Vec::new();
        let mut points = Vec::new();
        let mut last_opaque = None;
        let mut last_points = None;
        for frame in 0..frames {
            let (direction, height, tilt) = camera_pose(frame);
            set_camera(app.world_mut(), direction, height, tilt);
            move_explorer(app.world_mut(), direction);
            let start = Instant::now();
            app.update();
            cpu.push(start.elapsed().as_secs_f64() * 1000.0);
            app.sub_app(RenderApp)
                .world()
                .resource::<RenderDevice>()
                .poll(PollType::wait_indefinitely())
                .unwrap();
            pacing.push(start.elapsed().as_secs_f64() * 1000.0);
            let diagnostics = app.world().resource::<DiagnosticsStore>();
            for (name, last, samples) in [
                (
                    "render/main_opaque_pass_3d/elapsed_gpu",
                    &mut last_opaque,
                    &mut opaque,
                ),
                (
                    "render/igor_plant_material/elapsed_gpu",
                    &mut last_points,
                    &mut points,
                ),
            ] {
                if let Some(sample) = diagnostics
                    .get(&DiagnosticPath::new(name))
                    .and_then(|d| d.measurement())
                {
                    if *last != Some(sample.time) {
                        *last = Some(sample.time);
                        samples.push(sample.value);
                    }
                }
            }
        }
        assert!(
            !opaque.is_empty(),
            "opaque pass must provide GPU timestamps"
        );
        let percentiles = |mut samples: Vec<f64>| {
            samples.sort_by(f64::total_cmp);
            let at = |q| {
                samples
                    .get((samples.len() as f64 * q) as usize)
                    .copied()
                    .unwrap_or(0.0)
            };
            format!("{:.3},{:.3}", at(0.50), at(0.95))
        };
        println!(
            "COLIBRI_SWEEP,{variant},{scene},{},{},{},{}",
            percentiles(cpu),
            percentiles(pacing),
            percentiles(opaque),
            percentiles(points)
        );
        capture(&mut app, &target, &output, scene);
    }
    assert_ne!(camera_cell(app.world_mut()), first_cell);
    if cover {
        let atlas = app
            .world()
            .resource::<world_core::canopy::GroundCoverAtlas>();
        assert!(atlas.layout.fade.z > 0.0);
        assert!(atlas.layout.layers.iter().any(|layer| layer.center.w > 0.0));
        if !birds {
            set_camera(app.world_mut(), up, 92.0, 0.24);
            move_explorer(app.world_mut(), up);
            for _ in 0..55 {
                render_frame(&mut app);
            }
            measure_cover_shader(&mut app);
        }
    }
}

fn measure_cover_shader(app: &mut App) {
    use world_core::canopy::GroundCoverAtlas;
    let path = DiagnosticPath::const_new("render/main_opaque_pass_3d/elapsed_gpu");
    let fade = app.world().resource::<GroundCoverAtlas>().layout.fade.y;
    let mut samples = [Vec::new(), Vec::new()];
    let mut last = None;
    // Alternate on the same planet and warmed GPU, with identical plant placement.
    for (i, enabled) in [false, true, true, false, true, false, false, true]
        .into_iter()
        .enumerate()
    {
        app.world_mut()
            .resource_mut::<GroundCoverAtlas>()
            .layout
            .fade
            .y = if enabled { fade } else { 0.0 };
        for frame in 0..12 {
            render_frame(app);
            let diagnostics = app.world().resource::<DiagnosticsStore>();
            if let Some(sample) = diagnostics.get(&path).and_then(|d| d.measurement()) {
                if last != Some(sample.time) && frame >= 4 {
                    samples[usize::from(enabled)].push(sample.value);
                }
                last = Some(sample.time);
            }
        }
        if i == 0 {
            assert!(!samples[0].is_empty());
        }
    }
    let median = |times: &mut Vec<f64>| {
        times.sort_by(f64::total_cmp);
        times[times.len() / 2]
    };
    let [mut off, mut on] = samples;
    println!(
        "COLIBRI_COVER_PASS,opaque_gpu_off={:.3},opaque_gpu_on={:.3}",
        median(&mut off),
        median(&mut on)
    );
}

fn camera_cell(world: &mut World) -> world_core::runtime::GridCell {
    *world
        .query_filtered::<&world_core::runtime::GridCell, With<WorldCamera>>()
        .single(world)
        .unwrap()
}

fn move_explorer(world: &mut World, direction: DVec3) {
    let elevation = world
        .resource::<SurfaceHeights>()
        .sample(direction)
        .unwrap();
    let root = world.resource::<PlanetRoot>().entity();
    let (cell, translation) = world
        .get::<ReferenceFrame>(root)
        .unwrap()
        .translation_to_grid(direction * (RADIUS + elevation));
    let mut explorers = world.query_filtered::<GridTransform, With<Explorer>>();
    let mut explorer = explorers.single_mut(world).unwrap();
    *explorer.cell = cell;
    explorer.transform.translation = translation;
}

#[test]
#[ignore = "requires a Vulkan adapter and Colibri insect inspection flags"]
fn colibri_insect_inspection() {
    let enabled = |flag| std::env::var(flag).as_deref() == Ok("1");
    let label = match (enabled("IGOR_BEES"), enabled("IGOR_DRAGONFLIES")) {
        (true, true) => "inspect",
        (true, false) => "bees",
        (false, true) => "dragonflies",
        (false, false) => panic!("enable IGOR_BEES or IGOR_DRAGONFLIES"),
    };
    assert!(enabled("IGOR_INSECT_INSPECT"));
    let output = Path::new(WORKSPACE_ROOT).join("target/insect-validation");
    fs::create_dir_all(&output).unwrap();
    let (mut app, target) = render_app_with_size(1440, 900);
    let up = terrain_aligned_direction(PALM_COAST_REGION.spawn.direction);
    set_camera(app.world_mut(), up, 1.9, 0.07);
    for mut node in app
        .world_mut()
        .query_filtered::<&mut Node, Without<ChildOf>>()
        .iter_mut(app.world_mut())
    {
        node.display = Display::None;
    }
    for _ in 0..110 {
        render_frame(&mut app);
    }
    let path = DiagnosticPath::const_new("render/igor_plant_material/elapsed_gpu");
    assert!(app.world().resource::<DiagnosticsStore>().get(&path).is_some());
    capture(&mut app, &target, &output, label);
}

#[test]
#[ignore = "requires a GPU adapter and writes gameplay screenshots"]
fn tree_library_pilot() {
    let output = std::env::var_os("FOREST_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(WORKSPACE_ROOT).join("target/tree-library-pilot"));
    fs::create_dir_all(&output).unwrap();
    let (mut app, target) = render_app();
    for mut hud in app
        .world_mut()
        .query_filtered::<&mut Node, Without<ChildOf>>()
        .iter_mut(app.world_mut())
    {
        hud.display = Display::None;
    }
    for (species, direction, height) in [
        (
            "norway-spruce",
            DVec3::new(-0.6533087936, 0.7499886686, 0.1034631195),
            20.0,
        ),
        (
            "european-beech",
            DVec3::new(-0.4677238208, 0.7499886686, -0.4677086960),
            16.0,
        ),
        (
            "umbrella-thorn",
            DVec3::new(-0.9918296980, 0.0499786832, 0.1173711264),
            10.8,
        ),
    ] {
        let up = direction.normalize();
        set_camera(app.world_mut(), up, 2.5, 0.0);
        wait_for_forest(&mut app);
        for (label, distance) in [("detail", height * 1.7), ("distance", height * 8.0)] {
            set_camera(app.world_mut(), up, distance, 0.85);
            for _ in 0..80 {
                render_frame(&mut app);
            }
            measure(&mut app, &target, &output, &format!("{species}-{label}"));
        }
    }
}

#[test]
#[ignore = "requires a GPU adapter and writes screenshots"]
fn forest_altitude_sweep() {
    let output = std::env::var_os("FOREST_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(WORKSPACE_ROOT).join("target/forest-sweep"));
    fs::create_dir_all(&output).unwrap();
    let (mut app, target) = render_app();
    let world = app.world_mut();
    let mut visibility = world.query::<(&Name, &mut Visibility)>();
    let (_, mut clouds) = visibility
        .iter_mut(world)
        .find(|(name, _)| name.as_str() == "Planetary clouds")
        .expect("expected a planetary cloud mesh");
    *clouds = Visibility::Hidden;
    let mut hud = world.query_filtered::<&mut Node, Without<ChildOf>>();
    for mut root in hud.iter_mut(world) {
        root.display = Display::None;
    }
    let coast = terrain_aligned_direction(PALM_COAST_REGION.spawn.direction);
    // This inland direction looks over a boreal river valley and broken ridges.
    let woodland = DVec3::new(
        -0.36285174347169147,
        0.8249897523299634,
        0.43327880263186114,
    );
    for (label, up, height, tilt, warmup) in [
        ("ground", coast, 2.2, 0.025, 220),
        ("grazing", woodland, 320.0, 0.16, 120),
        ("handoff", woodland, 1_700.0, 0.78, 75),
        ("aerial", woodland, 24_000.0, 0.87, 65),
        ("orbit", woodland, 1_450_000.0, 1.0, 90),
    ] {
        set_camera(app.world_mut(), up, height, tilt);
        if label == "ground" {
            wait_for_forest(&mut app);
        }
        for _ in 0..warmup {
            render_frame(&mut app);
        }
        measure(&mut app, &target, &output, label);
        match label {
            "ground" | "grazing" | "handoff" => assert_forest_drawn(&app),
            "aerial" | "orbit" => {
                assert!(!forest_drawn(&app), "{label} uses the terrain canopy");
            }
            _ => unreachable!(),
        }
    }
    let layout = app.world().resource::<ForestCanopy>().layout;
    assert_eq!(layout.fade.z, 0.0, "the 1024² faces must finish uploading");
    assert_eq!(
        layout.fade.w, 1.0,
        "the orbital canopy must finish fading in"
    );

    // Compare the same woodland with detailed points and terrain canopy.
    // Changing only the forest range keeps the camera, air path and lighting fixed.
    set_camera(app.world_mut(), woodland, 1_250.0, 0.94);
    let settings = *app
        .world()
        .resource::<world_vegetation::VegetationSettings>();
    for (label, forest_range, expect_points) in [
        ("reference-points", 3_000.0, true),
        ("reference-canopy", 1_000.0, false),
    ] {
        app.insert_resource(world_vegetation::VegetationSettings {
            forest_range,
            ..settings
        });
        for _ in 0..180 {
            render_frame(&mut app);
        }
        capture(&mut app, &target, &output, label);
        assert_eq!(forest_drawn(&app), expect_points, "{label}");
    }
}

#[test]
#[ignore = "requires a GPU adapter and writes screenshots"]
fn tree_lod_sweep() {
    let output = std::env::var_os("FOREST_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(WORKSPACE_ROOT).join("target/tree-lod-sweep"));
    fs::create_dir_all(&output).unwrap();
    let (mut app, target) = render_app();
    wait_for_forest(&mut app);
    let world = app.world_mut();
    let root = world.resource::<PlanetRoot>().entity();
    let origin = terrain_aligned_direction(PALM_COAST_REGION.spawn.direction) * RADIUS;
    let mut palms = world.query_filtered::<GridTransform, With<world_vegetation::CoconutPalm>>();
    let positions: Vec<_> = palms
        .iter(world)
        .map(|grid| (*grid.cell, *grid.transform))
        .collect();
    let frame = world.get::<ReferenceFrame>(root).unwrap();
    let tree = positions
        .iter()
        .map(|(cell, transform)| frame.grid_position_double(cell, transform))
        .min_by(|a, b| {
            a.distance_squared(origin)
                .total_cmp(&b.distance_squared(origin))
        })
        .expect("the Palm Coast fixture must stream a palm");
    println!("Tracked palm at {tree:?}");
    let up = tree.normalize();
    let tangent = DVec3::Y.cross(up).normalize();
    let focus = tree + up * 6.5;
    for (label, distance, azimuth, elevation) in [
        ("points-close", 17.0, 0.0_f64, 0.06_f64),
        ("points-near-oblique", 33.0, 0.0, 0.06),
        ("points-near-distance", 51.0, 0.0, 0.06),
        ("points-near-edge", 62.0, 0.0, 0.06),
        ("points-middle", 165.0, 0.0, 0.06),
        ("points-middle-side", 165.0, 1.4, 0.06),
        ("points-middle-above", 165.0, 1.4, 0.8),
        ("points-far", 490.0, 1.4, 0.45),
    ] {
        let horizontal = tangent * azimuth.cos() + up.cross(tangent) * azimuth.sin();
        let eye = focus + distance * (horizontal * elevation.cos() + up * elevation.sin());
        aim_at_tree(app.world_mut(), eye, focus, up);
        for _ in 0..75 {
            render_frame(&mut app);
        }
        measure(&mut app, &target, &output, label);
    }

    let close_eye = focus + tangent * 17.0 + up;
    aim_at_tree(app.world_mut(), close_eye, focus, up);
    let world = app.world_mut();
    let camera = world
        .query_filtered::<Entity, With<WorldCamera>>()
        .single(world)
        .unwrap();
    let samples = *world.get::<Msaa>(camera).unwrap();
    if std::env::var("IGOR_NATIVE_VIEW").as_deref() == Ok("0") {
        for msaa in [Msaa::Off, samples] {
            app.world_mut().entity_mut(camera).insert(msaa);
            verify_shared_depth(&mut app, &target, close_eye, focus, up);
        }
    }

    // Fly away from the same palm and back through coarser point LODs.
    let view = (origin - tree - up * (origin - tree).dot(up)).normalize();
    let position = |distance| focus + distance * (view * 0.97 + up * 0.24);
    aim_at_tree(app.world_mut(), position(30.0), focus, up);
    for _ in 0..50 {
        render_frame(&mut app);
    }
    let mut seen_levels = [false; 3];
    for frame in 0..=240 {
        let distance = 30.0 + 6.1 * f64::from(frame.min(240 - frame));
        aim_at_tree(app.world_mut(), position(distance), focus, up);
        render_frame(&mut app);
        let stats = app.world().resource::<ForestRenderStats>();
        for (seen, count) in seen_levels.iter_mut().zip(stats.levels()) {
            *seen |= count != 0;
        }
        if frame % 40 == 0 {
            capture(&mut app, &target, &output, &format!("dolly-{frame:03}"));
        }
    }
    assert!(seen_levels[1] || seen_levels[2], "Igor must select a coarser point LOD");
    assert_forest_drawn(&app);
}

#[test]
#[ignore = "requires a GPU adapter and writes screenshots"]
fn broadleaf_lighting_sweep() {
    let output = std::env::var_os("FOREST_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(WORKSPACE_ROOT).join("target/broadleaf-lighting"));
    fs::create_dir_all(&output).unwrap();
    let (mut app, target) = render_app();
    let up = terrain_aligned_direction(PALM_COAST_REGION.spawn.direction);
    set_camera(app.world_mut(), up, 35.0, 0.85);
    wait_for_forest(&mut app);
    let ground = app.world().resource::<SurfaceHeights>().sample(up).unwrap();
    let focus = up * (RADIUS + ground + 6.0);
    let world = app.world_mut();
    let sun = world
        .query::<(&DirectionalLight, &GlobalTransform)>()
        .iter(world)
        .max_by(|(a, _), (b, _)| a.illuminance.total_cmp(&b.illuminance))
        .map(|(_, transform)| transform.back().as_dvec3())
        .expect("terrain supplies a directional sun");
    let toward_sun = (sun - up * sun.dot(up)).normalize();
    for (side, direction) in [("sunward", toward_sun), ("leeward", -toward_sun)] {
        for (label, distance) in [("near", 52.0), ("distance", 250.0)] {
            aim_at_tree(
                app.world_mut(),
                focus + direction * distance + up * 20.0,
                focus,
                up,
            );
            for _ in 0..80 {
                render_frame(&mut app);
            }
            assert_forest_drawn(&app);
            capture(&mut app, &target, &output, &format!("{side}-{label}"));
        }
    }
}

#[test]
#[ignore = "requires the 16-model Igor cache and a GPU adapter"]
fn packed_60m_close_palm() {
    assert!(std::env::var("IGOR_PACKED_60M").as_deref() == Ok("1") || std::env::var_os("IGOR_PACKED_60M_CACHE").is_some());
    assert_eq!(std::env::var("IGOR_NATIVE_VIEW").as_deref(), Ok("0"));
    let output = std::env::var_os("FOREST_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(WORKSPACE_ROOT).join("target/packed-60m"));
    fs::create_dir_all(&output).unwrap();
    let (mut app, target) = render_app();
    wait_for_forest(&mut app);
    let origin = terrain_aligned_direction(PALM_COAST_REGION.spawn.direction) * RADIUS;
    let palm = closest_palm(app.world_mut(), origin);
    let up = palm.normalize();
    let tangent = DVec3::Y.cross(up).normalize();
    let focus = palm + up * 2.4;
    let eye = focus + tangent * 1.35;
    aim_at_tree(app.world_mut(), eye, focus, up);
    render_frame(&mut app);
    assert_forest_drawn(&app);
    let stats = app.world().resource::<ForestRenderStats>();
    assert!(
        stats.levels()[0] > 0,
        "expected a 60M-point LOD, got {:?}",
        stats.levels()
    );
    capture(&mut app, &target, &output, "packed-60m-close-palm");
    verify_shared_depth(&mut app, &target, eye, focus, up);
}

fn closest_palm(world: &mut World, origin: DVec3) -> DVec3 {
    let root = world.resource::<PlanetRoot>().entity();
    let mut palms = world.query_filtered::<GridTransform, With<world_vegetation::CoconutPalm>>();
    let positions: Vec<_> = palms
        .iter(world)
        .map(|grid| (*grid.cell, *grid.transform))
        .collect();
    let frame = world.get::<ReferenceFrame>(root).unwrap();
    positions
        .iter()
        .map(|(cell, transform)| frame.grid_position_double(cell, transform))
        .min_by(|a, b| {
            a.distance_squared(origin)
                .total_cmp(&b.distance_squared(origin))
        })
        .expect("the Palm Coast fixture must stream a palm")
}

fn verify_shared_depth(app: &mut App, target: &Handle<Image>, eye: DVec3, focus: DVec3, up: DVec3) {
    render_frame(app);
    let world = app.world_mut();
    let forward = (focus - eye).normalize().as_vec3();
    let camera = world
        .query_filtered::<&GlobalTransform, With<WorldCamera>>()
        .single(world)
        .unwrap();
    let translation = camera.translation() + forward * 2.0;
    let mesh = world
        .resource_mut::<Assets<Mesh>>()
        .add(Cuboid::new(10.0, 10.0, 0.2));
    let material = world
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.0, 1.0),
            unlit: true,
            ..default()
        });
    let occluder = world
        .spawn((
            Transform::from_translation(translation).looking_to(forward, up.as_vec3()),
            Mesh3d(mesh),
            MeshMaterial3d(material),
        ))
        .id();
    for _ in 0..24 {
        render_frame(app);
    }
    assert_forest_drawn(app);
    let (tx, rx) = std::sync::mpsc::channel();
    app.world_mut()
        .spawn(Screenshot::image(target.clone()))
        .observe(move |capture: On<ScreenshotCaptured>| {
            tx.send(capture.image.clone()).unwrap();
        });
    let image = (0..20)
        .find_map(|_| {
            render_frame(app);
            rx.try_recv().ok()
        })
        .expect("shared depth screenshot");
    let center = UVec2::new(image.width() / 2, image.height() / 2);
    for y in center.y - 16..center.y + 16 {
        for x in center.x - 16..center.x + 16 {
            let p = image.get_color_at(x, y).unwrap().to_srgba();
            assert!(
                p.red > p.green + 0.35 && p.blue > p.green + 0.35,
                "forest drew through an opaque foreground mesh at ({x}, {y}): {p:?}"
            );
        }
    }
    app.world_mut().entity_mut(occluder).despawn();
}

pub(super) fn wait_for_forest(app: &mut App) {
    let start = Instant::now();
    render_frame(app);
    while !forest_drawn(app) {
        assert!(
            start.elapsed() < Duration::from_secs(90),
            "Igor forest did not stream"
        );
        render_frame(app);
    }
}

fn assert_forest_drawn(app: &App) {
    assert!(forest_drawn(app));
}

fn forest_drawn(app: &App) -> bool {
    app.world().resource::<ForestRenderStats>().levels().into_iter().any(|count| count > 0)
}

fn aim_at_tree(world: &mut World, eye: DVec3, focus: DVec3, up: DVec3) {
    let root = world.resource::<PlanetRoot>().entity();
    let (cell, translation) = world
        .get::<ReferenceFrame>(root)
        .unwrap()
        .translation_to_grid(eye);
    let mut cameras = world.query::<(GridTransform, &mut WorldCamera)>();
    let (mut camera, mut mode) = cameras.single_mut(world).unwrap();
    *camera.cell = cell;
    *camera.transform =
        Transform::from_translation(translation).looking_to((focus - eye).as_vec3(), up.as_vec3());
    *mode = WorldCamera::Map;
}

fn render_app() -> (App, Handle<Image>) {
    render_app_with_size(832, 468)
}

pub(crate) fn render_app_with_size(width: u32, height: u32) -> (App, Handle<Image>) {
    let override_root = std::env::var_os("BEVY_ASSET_ROOT").map(PathBuf::from);
    let assets = client_assets(Path::new(WORKSPACE_ROOT), None, override_root.as_deref());
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .build()
            .disable::<TransformPlugin>()
            .disable::<WinitPlugin>()
            .disable::<PipelinedRenderingPlugin>()
            .set(asset_plugin(&assets))
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            }),
    );
    if std::env::var("FOREST_GPU_TIMESTAMPS").as_deref() != Ok("0")
        && !app.is_plugin_added::<RenderDiagnosticsPlugin>()
    {
        app.add_plugins(RenderDiagnosticsPlugin);
    }
    install_world(&mut app, assets, PALM_COAST_REGION);
    while app.plugins_state() == PluginsState::Adding {
        bevy::tasks::tick_global_task_pools_on_main_thread();
        std::thread::yield_now();
    }
    app.finish();
    app.cleanup();
    let target = app
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(Image::new_target_texture(
            width,
            height,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
    let camera_target = target.clone();
    app.add_systems(
        PostStartup,
        move |mut commands: Commands, camera: Query<Entity, With<WorldCamera>>| {
            commands.entity(camera.single().unwrap()).insert((
                RenderTarget::Image(camera_target.clone().into()),
                IsDefaultUiCamera,
            ));
        },
    );
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        1.0 / 60.0,
    )));
    render_frame(&mut app);
    (app, target)
}

fn measure(app: &mut App, target: &Handle<Image>, output: &std::path::Path, label: &str) {
    fn percentiles(mut samples: Vec<f64>) -> (f64, f64) {
        samples.sort_by(f64::total_cmp);
        (
            samples[samples.len() / 2],
            samples[samples.len() * 95 / 100],
        )
    }

    let forest_pass = DiagnosticPath::const_new("render/igor_packed_point_forest/elapsed_gpu");
    let gpu_measurement = |app: &App| {
        app.world()
            .get_resource::<DiagnosticsStore>()
            .and_then(|store| store.get(&forest_pass))
            .and_then(|diagnostic| diagnostic.measurement())
            .map(|sample| (sample.time, sample.value))
    };
    let mut last_gpu_measurement = gpu_measurement(app);
    let mut samples = Vec::with_capacity(36);
    let mut gpu_samples = Vec::with_capacity(36);
    for _ in 0..36 {
        let start = Instant::now();
        render_frame(app);
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
        if let Some((time, value)) = gpu_measurement(app) {
            if last_gpu_measurement.is_none_or(|(previous, _)| previous != time) {
                gpu_samples.push(value);
                last_gpu_measurement = Some((time, value));
            }
        }
    }
    let (median, p95) = percentiles(samples);
    println!("{label} median={median:.2} ms p95={p95:.2} ms",);
    if !gpu_samples.is_empty() {
        let (median, p95) = percentiles(gpu_samples);
        println!("{label} forest GPU median={median:.2} ms p95={p95:.2} ms");
    }

    capture(app, target, output, label);
}

fn capture(app: &mut App, target: &Handle<Image>, output: &std::path::Path, label: &str) {
    let path = output.join(format!("{label}.png"));
    if path.exists() {
        fs::remove_file(&path).unwrap();
    }
    app.world_mut()
        .spawn(Screenshot::image(target.clone()))
        .observe(save_to_disk(path.clone()));
    for _ in 0..15 {
        render_frame(app);
        if path.metadata().is_ok_and(|info| info.len() > 1_000) {
            break;
        }
    }
    assert!(path.metadata().unwrap().len() > 1_000, "{path:?}");
}

pub(super) fn set_camera(world: &mut World, up: DVec3, height: f64, tilt: f64) {
    let ground = world.resource::<SurfaceHeights>().sample(up).unwrap();
    let root = world.resource::<PlanetRoot>().entity();
    let (cell, translation) = world
        .get::<ReferenceFrame>(root)
        .unwrap()
        .translation_to_grid(up * (RADIUS + ground + height));
    let target = terrain_aligned_direction(PALM_COAST_REGION.spawn.look_at);
    let tangent = (target - up * target.dot(up)).normalize();
    let forward = tangent * (1.0 - tilt * tilt).sqrt() - up * tilt;
    let screen_up = if tilt < 1.0 { up.as_vec3() } else { Vec3::Y };
    let mut cameras = world.query::<(GridTransform, &mut WorldCamera, &mut Projection)>();
    let (mut camera, mut mode, mut projection) = cameras.single_mut(world).unwrap();
    *camera.cell = cell;
    *camera.transform =
        Transform::from_translation(translation).looking_to(forward.as_vec3(), screen_up);
    *mode = if height < 5.0 {
        WorldCamera::FirstPerson
    } else {
        WorldCamera::Map
    };
    let Projection::Perspective(camera) = &mut *projection else {
        panic!("expected a perspective camera");
    };
    camera.near = (height * 0.005).max(0.05) as f32;
    camera.far = (RADIUS * 20.0) as f32;
}

pub(crate) fn render_frame(app: &mut App) {
    app.update();
    app.sub_app(RenderApp)
        .world()
        .resource::<RenderDevice>()
        .poll(PollType::wait_indefinitely())
        .unwrap();
}
