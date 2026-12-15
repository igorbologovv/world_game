use std::{fs, path::PathBuf, time::Duration};

use bevy::{
    app::PluginsState,
    camera::RenderTarget,
    diagnostic::DiagnosticsStore,
    render::{
        diagnostic::RenderDiagnosticsPlugin, pipelined_rendering::PipelinedRenderingPlugin,
        render_resource::TextureFormat,
    },
    time::TimeUpdateStrategy,
    window::ExitCondition,
    winit::WinitPlugin,
};
use world_terrain::PresentationSun;

use super::cloud_render::{capture, press_key, render_frame, set_camera};
use super::*;

#[test]
#[ignore = "requires a Vulkan adapter and writes game screenshots"]
fn geography_orbit_sweep() {
    use crate::ocean_planet::{self, GeographyOrbit};
    use std::time::Instant;
    use world_water::OceanPlanetCamera;

    let output = std::env::var_os("OCEAN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(WORKSPACE_ROOT).join("target/geography-orbits"));
    fs::create_dir_all(&output).unwrap();
    let seed = std::env::var("GEOGRAPHY_SEED").unwrap_or_else(|_| "42".into());
    let view = std::env::var("GEOGRAPHY_VIEW").unwrap_or_else(|_| "orbit".into());
    let geology = std::env::var("GEOGRAPHY_CAPTURE_GEOLOGY").as_deref() == Ok("1");
    let launch = ocean_planet::Launch::parse(
        [
            "geography".into(),
            "--seed".into(),
            seed.clone(),
            "--view".into(),
            view.clone(),
        ]
        .into_iter(),
    )
    .unwrap();
    let eye_radius = launch.planet.sea_level_radius_m() + launch.pose.altitude_m;
    let (mut app, target) = new_planet_app(launch);
    let paths = [
        "render/igor_terrain_visibility/elapsed_gpu",
        "render/igor_terrain_material/elapsed_gpu",
        "render/igor_ocean_prepare/elapsed_gpu",
        "render/igor_ocean_draw/elapsed_gpu",
    ];
    let measurements = |app: &App| {
        let diagnostics = app.world().resource::<DiagnosticsStore>();
        paths.map(|path| {
            diagnostics
                .iter()
                .find(|diagnostic| diagnostic.path().as_str() == path)
                .and_then(|diagnostic| diagnostic.measurement())
                .map(|sample| sample.time)
        })
    };
    let views = if let Ok(coordinates) = std::env::var("GEOGRAPHY_CENTER") {
        let (latitude, longitude) = coordinates.split_once(',').expect("use LAT,LON");
        vec![(
            "custom",
            latitude.parse().unwrap(),
            longitude.parse().unwrap(),
        )]
    } else {
        vec![
            ("east", 15.0, 60.0),
            ("west", -30.0, -112.0),
            ("north", 90.0, 0.0),
        ]
    };
    for (name, latitude_deg, longitude_deg) in views {
        let previous = measurements(&app);
        app.insert_resource(GeographyOrbit {
            latitude_deg,
            longitude_deg,
        });
        let start = Instant::now();
        // Let the camera move and the tiles of its new region finish.
        for _ in 0..3 {
            render_frame(&mut app);
        }
        let ready = |app: &App| {
            app.world()
                .resource::<world_terrain::OrbitalGeographyResidency>()
                .ready
        };
        while !ready(&app)
            || measurements(&app)
                .iter()
                .zip(previous)
                .any(|(&current, previous)| current.is_none() || current == previous)
        {
            assert!(
                start.elapsed() < Duration::from_secs(120),
                "terrain or ocean never reached the renderer"
            );
            render_frame(&mut app);
        }
        for _ in 0..8 {
            render_frame(&mut app);
        }
        let prefix = format!("geography-{seed}-{view}-{name}");
        let normal = output.join(format!("{prefix}.png"));
        capture(&mut app, &target, normal.clone());
        if geology {
            use igor_renderer::terrain_gpu::GeologyDebugMode;
            let normal_bytes = fs::read(&normal).unwrap();
            let mut last = normal_bytes.clone();
            for mode in GeologyDebugMode::CYCLE
                .into_iter()
                .skip(1)
                .chain([GeologyDebugMode::Normal])
            {
                press_key(&mut app, KeyCode::F4, Key::F4);
                let path = output.join(format!("{prefix}-{}.png", mode.label()));
                let start = Instant::now();
                let current = loop {
                    capture(&mut app, &target, path.clone());
                    let current = fs::read(&path).unwrap();
                    if !matches!(
                        mode,
                        GeologyDebugMode::Bedrock
                            | GeologyDebugMode::Uplift
                            | GeologyDebugMode::Relief
                            | GeologyDebugMode::Background
                            | GeologyDebugMode::MountainRelief
                    ) || current != normal_bytes
                    {
                        break current;
                    }
                    assert!(
                        start.elapsed() < Duration::from_secs(120),
                        "{} tiles never reached the renderer",
                        mode.label()
                    );
                };
                assert!(last != current, "F4 failed to change the terrain to {}", mode.label());
                if mode == GeologyDebugMode::Normal {
                    assert!(current == normal_bytes, "F4 did not restore normal terrain");
                }
                if mode == GeologyDebugMode::RidgeTree {
                    assert!(current != normal_bytes, "ridge-tree overlay was not visible");
                }
                last = current;
            }
        }
        let camera_eye = app
            .world_mut()
            .query::<&OceanPlanetCamera>()
            .single(app.world())
            .unwrap()
            .0;
        assert!((camera_eye.length() - eye_radius).abs() < 1e-8);
    }
}

#[test]
#[ignore = "requires a Vulkan adapter and writes game screenshots"]
fn ocean_planet_sweep() {
    use crate::ocean_planet::{self, Pose};

    let output = std::env::var_os("OCEAN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(WORKSPACE_ROOT).join("target/ocean-planet"));
    fs::create_dir_all(&output).unwrap();
    let launch =
        ocean_planet::Launch::parse(["ocean", "--seed", "42"].map(str::to_owned).into_iter())
            .unwrap();
    let (mut app, target) = new_planet_app(launch);
    let paths = [
        "render/igor_ocean_prepare/elapsed_gpu",
        "render/igor_ocean_draw/elapsed_gpu",
    ];
    for (name, pose) in [
        ("surface", Pose::SURFACE),
        (
            "handoff-low",
            Pose {
                altitude_m: 1199.0,
                tilt_deg: -22.0,
            },
        ),
        (
            "handoff-high",
            Pose {
                altitude_m: 1201.0,
                tilt_deg: -22.0,
            },
        ),
        ("orbit", Pose::ORBIT),
    ] {
        app.insert_resource(pose);
        for _ in 0..40 {
            render_frame(&mut app);
        }
        let mut timestamps = [None; 2];
        let mut timings = [Vec::new(), Vec::new()];
        for _ in 0..36 {
            render_frame(&mut app);
            let diagnostics = app.world().resource::<DiagnosticsStore>();
            for (index, path) in paths.iter().enumerate() {
                let measurement = diagnostics
                    .iter()
                    .find(|diagnostic| diagnostic.path().as_str() == *path)
                    .and_then(|diagnostic| diagnostic.measurement());
                if let Some(sample) =
                    measurement.filter(|sample| Some(sample.time) != timestamps[index])
                {
                    timestamps[index] = Some(sample.time);
                    timings[index].push(sample.value);
                }
            }
        }
        let medians = timings.each_mut().map(|samples| {
            assert!(
                samples.len() >= 30,
                "missing production ocean GPU timestamps for {name}"
            );
            samples.sort_by(f64::total_cmp);
            samples[samples.len() / 2]
        });
        println!(
            "ocean-planet-gpu-ms,{name},prepare={:.5},draw={:.5}",
            medians[0], medians[1]
        );
        capture(&mut app, &target, output.join(format!("{name}.png")));
    }

    app.insert_resource(Pose::SURFACE);
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        1.0 / 60.0,
    )));
    for _ in 0..60 {
        render_frame(&mut app);
    }
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    let animated = output.join("surface-after-1s.png");
    capture(&mut app, &target, animated.clone());
    assert_ne!(
        fs::read(output.join("surface.png")).unwrap(),
        fs::read(animated).unwrap()
    );
}

fn new_planet_app(launch: crate::ocean_planet::Launch) -> (App, Handle<Image>) {
    use crate::ocean_planet;
    use world_water::OceanPlanetCamera;
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .build()
            .disable::<WinitPlugin>()
            .disable::<PipelinedRenderingPlugin>()
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            }),
    );
    app.add_plugins(RenderDiagnosticsPlugin);
    ocean_planet::install(&mut app, launch);
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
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
            1920,
            1080,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
    let image = target.clone();
    app.add_systems(
        PostStartup,
        move |mut commands: Commands, camera: Single<Entity, With<OceanPlanetCamera>>| {
            commands
                .entity(*camera)
                .insert(RenderTarget::Image(image.clone().into()));
        },
    );
    (app, target)
}

#[test]
#[ignore = "requires a Vulkan adapter and writes game screenshots"]
fn ocean_distance_sweep() {
    let output = Path::new(WORKSPACE_ROOT).join(
        std::env::var_os("OCEAN_CAPTURE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("target/ocean-distance")),
    );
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
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            }),
    );
    app.add_plugins(RenderDiagnosticsPlugin);
    install_world(&mut app, assets, PALM_COAST_REGION);
    let sun = std::env::var("OCEAN_SUN_SECONDS")
        .ok()
        .map_or(0.0, |v| v.parse().unwrap());
    app.insert_resource(PresentationSun { seconds: Some(sun) });
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    while app.plugins_state() == PluginsState::Adding {
        bevy::tasks::tick_global_task_pools_on_main_thread();
        std::thread::yield_now();
    }
    app.finish();
    app.cleanup();

    let (width, height) = std::env::var("OCEAN_CAPTURE_SIZE")
        .ok()
        .map_or((1600, 900), |size| {
            let (w, h) = size.split_once('x').expect("use WIDTHxHEIGHT");
            (w.parse().unwrap(), h.parse().unwrap())
        });
    let target = app
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(Image::new_target_texture(
            width,
            height,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
    let image = target.clone();
    app.add_systems(
        PostStartup,
        move |mut commands: Commands,
              cameras: Query<Entity, With<WorldCamera>>,
              mut hud: Query<&mut Node, Without<ChildOf>>| {
            commands.entity(cameras.single().unwrap()).insert((
                RenderTarget::Image(image.clone().into()),
                bevy::ui::IsDefaultUiCamera,
            ));
            for mut root in &mut hud {
                root.display = Display::None;
            }
        },
    );
    render_frame(&mut app);

    let selected = std::env::var("OCEAN_CASE").ok();
    for (name, distance, altitude, tilt) in [
        ("01-open-ocean", 18_000.0, 18.0, -0.07),
        ("02-shore", 9_220.0, 15.0, -0.12),
        ("03-coast", 8_970.0, 390.0, -0.21),
        ("04-flight", 18_000.0, 5_000.0, -0.33),
        ("05-handoff-low", 18_000.0, 11_900.0, -0.23),
        ("06-handoff-high", 18_000.0, 12_100.0, -0.23),
        ("07-high", 18_000.0, 41_000.0, -0.45),
        ("08-orbit", 18_000.0, 5_000_000.0, -1.0),
        ("09-fast", 18_000.0, 470.0, -0.15),
        ("10-analytic-handoff-low", 18_000.0, 1_187.0, -0.20),
        ("11-analytic-handoff-high", 18_000.0, 1_214.0, -0.20),
        ("12-seams-coast", 7_400.0, 720.0, -0.20),
        ("13-seams-flight", 7_400.0, 1_500.0, -0.20),
        ("14-seams-offshore", 18_000.0, 1_500.0, -0.20),
    ] {
        if selected.as_ref().is_some_and(|s| !name.contains(s)) {
            continue;
        }
        set_camera(app.world_mut(), distance, altitude, tilt);
        for _ in 0..80 {
            render_frame(&mut app);
        }
        let paths = [
            "render/igor_ocean_prepare/elapsed_gpu",
            "render/igor_ocean_draw/elapsed_gpu",
            "render/main_opaque_pass_3d/elapsed_gpu",
            "render/render_sky/elapsed_gpu",
        ];
        let read = |app: &App, path: &str| {
            app.world()
                .resource::<DiagnosticsStore>()
                .iter()
                .find(|diagnostic| diagnostic.path().as_str() == path)
                .and_then(|diagnostic| diagnostic.measurement())
                .map(|sample| (sample.time, sample.value))
        };
        let mut last = paths.map(|path| read(&app, path).map(|sample| sample.0));
        let mut samples = paths.map(|_| Vec::new());
        for step in 0..36 {
            if name == "09-fast" {
                // A fixed 1/60 s step corresponds to 3.6 km/s of camera
                // travel, with the surface and lighting frozen.
                set_camera(
                    app.world_mut(),
                    distance + f64::from(step) * 60.0,
                    altitude,
                    tilt,
                );
            }
            render_frame(&mut app);
            for (i, path) in paths.iter().enumerate() {
                if let Some((time, value)) = read(&app, path) {
                    if last[i] != Some(time) {
                        samples[i].push(value);
                        last[i] = Some(time);
                    }
                }
            }
        }
        let medians = samples.each_mut().map(|samples| {
            samples.sort_by(f64::total_cmp);
            samples.get(samples.len() / 2).copied()
        });
        assert!(medians[2].is_some(), "missing opaque GPU timestamps");
        println!(
            "ocean-gpu-ms,{name},prepare={:?},draw={:?},opaque={:?},atmosphere={:?}",
            medians[0], medians[1], medians[2], medians[3]
        );
        capture(&mut app, &target, output.join(format!("{name}.png")));
        if name == "09-fast" {
            for step in [4, 12, 20, 28] {
                set_camera(
                    app.world_mut(),
                    distance + f64::from(step) * 60.0,
                    altitude,
                    tilt,
                );
                capture(
                    &mut app,
                    &target,
                    output.join(format!("{name}-{step:02}.png")),
                );
            }
        }
    }
}
