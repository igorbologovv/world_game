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
    let deformation = std::env::var("GEOGRAPHY_DEFORMATION").unwrap_or_else(|_| "multiscale".into());
    let geology = std::env::var("GEOGRAPHY_CAPTURE_GEOLOGY").as_deref() == Ok("1");
    let launch = ocean_planet::Launch::parse(
        [
            "geography".into(),
            "--seed".into(),
            seed.clone(),
            "--view".into(),
            view.clone(),
            "--terrain-deformation".into(),
            deformation,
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
                    if !(matches!(
                        mode,
                        GeologyDebugMode::Bedrock
                            | GeologyDebugMode::Uplift
                            | GeologyDebugMode::Relief
                            | GeologyDebugMode::Background
                            | GeologyDebugMode::MountainRelief
                    ) || mode.is_coastal()) || current != normal_bytes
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
#[ignore = "requires a Vulkan adapter and writes continuous coastal flight captures"]
fn geography_coast_flight() {
    use crate::ocean_planet::{self, Pose};
    use bevy::math::DVec3;
    use igor_renderer::planet_generation::PlanetPoint;
    use world_terrain::OrbitalGeographyResidency;
    use world_water::OceanPlanetCamera;

    let output = std::env::var_os("OCEAN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(WORKSPACE_ROOT).join("target/geography-coast"));
    fs::create_dir_all(&output).unwrap();
    let coast =
        std::env::var("GEOGRAPHY_COAST_CENTER").unwrap_or_else(|_| "26.36,-100.4295882".into());
    let (latitude, longitude) = coast.split_once(',').expect("use LAT,LON");
    let seed = std::env::var("GEOGRAPHY_SEED").unwrap_or_else(|_| "42".into());
    let mut launch = ocean_planet::Launch::parse(
        [
            "geography",
            "--seed",
            &seed,
            "--latitude-deg",
            latitude,
            "--longitude-deg",
            longitude,
        ]
        .map(str::to_owned)
        .into_iter(),
    )
    .unwrap();
    launch.pose = Pose {
        altitude_m: 180.0,
        tilt_deg: -90.0,
        heading_deg: None,
    };
    let (sin_lat, cos_lat) = latitude.parse::<f64>().unwrap().to_radians().sin_cos();
    let (sin_lon, cos_lon) = longitude.parse::<f64>().unwrap().to_radians().sin_cos();
    let surveyed = DVec3::new(cos_lat * cos_lon, sin_lat, cos_lat * sin_lon);
    let east = DVec3::new(-sin_lon, 0.0, cos_lon);
    let planet = launch.planet.clone();
    let radius = planet.sea_level_radius_m();
    let point = |direction: DVec3| {
        PlanetPoint::from_cartesian(igor_renderer::glam::DVec3::from_array(direction.to_array()))
            .unwrap()
    };
    let heading = |bearing: f64| {
        let (sin, cos) = bearing.to_radians().sin_cos();
        east * sin + east.cross(surveyed) * cos
    };
    let bearing = match std::env::var("GEOGRAPHY_COAST_BEARING").as_deref() {
        Ok("auto") => (0..16)
            .map(|index| f64::from(index) * 22.5)
            .filter_map(|bearing| {
                let tangent = heading(bearing);
                let sample = |d: f64| {
                    planet.sample_baseline(point(surveyed + tangent * (d / radius)))
                };
                let land = sample(-1_000.0);
                let sea = sample(1_000.0);
                (!land.marine && sea.marine)
                    .then_some((bearing, land.bed_elevation_m - sea.bed_elevation_m))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .expect("no coast crossing within 1 km of survey center")
            .0,
        Ok(value) => value.parse::<f64>().unwrap(),
        Err(_) => 90.0,
    };
    let across = heading(bearing);
    let at = |d: f64| {
        let (sin, cos) = (d / radius).sin_cos();
        surveyed * cos + across * sin
    };
    let (mut land, mut sea) = (-1_000.0, 1_000.0);
    assert!(!planet.sample_baseline(point(at(land))).marine);
    assert!(planet.sample_baseline(point(at(sea))).marine);
    for _ in 0..28 {
        let mid = 0.5 * (land + sea);
        if planet.sample_baseline(point(at(mid))).marine {
            sea = mid;
        } else {
            land = mid;
        }
    }
    let offset = 0.5 * (land + sea);
    println!("coast crossing {offset:.2} m from survey center on bearing {bearing}°");
    let radial = at(offset);
    let across = (across - radial * radial.dot(across)).normalize();
    let (mut app, target) = new_planet_app(launch);
    render_frame(&mut app);
    let frame_time = || TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(1.0 / 30.0));
    let pause = || TimeUpdateStrategy::ManualDuration(Duration::ZERO);
    let altitude_filter = std::env::var("GEOGRAPHY_COAST_ALTITUDE").ok();
    let sequence = std::env::var_os("GEOGRAPHY_COAST_SEQUENCE").is_some();
    // FRAMES,STEP_M of a slow time-frozen pass before each coast crossing.
    let flicker = std::env::var("GEOGRAPHY_COAST_FLICKER").ok().map(|value| {
        let (frames, step) = value.split_once(',').unwrap_or((&value, "0.02"));
        (frames.parse::<usize>().unwrap(), step.parse::<f64>().unwrap())
    });

    for (altitude, mut span, sign, pitch, boost) in [
        (3.0_f64, 120.0, 1.0, -12.0_f64, true),
        (14.0, 360.0, 1.0, -18.0_f64, true),
        (85.0, 720.0, -1.0, -21.0, false),
        (700.0, 3_000.0, 1.0, -28.0, false),
        (1_500.0, 5_000.0, -1.0, -35.0, false),
    ] {
        let label = format!("{altitude:.0}");
        if altitude == 3.0 && altitude_filter.as_deref() != Some("3") {
            continue;
        }
        if altitude_filter
            .as_ref()
            .is_some_and(|filter| filter != &label)
        {
            continue;
        }
        // Survey the whole crossing for intervening ridges. Free-flight
        // speed scales with clearance, so a long low-clearance route can
        // exhaust the flight budget even when the eye clears the terrain.
        let travel_per_clearance = if boost { 48.0 } else { 12.0 };
        while span > 80.0 && (-32..=32).any(|i| {
            let clearance = f64::max(span / travel_per_clearance, 3.0);
            let distance = offset + f64::from(i) * span / 32.0;
            planet.sample_terrain(point(at(distance)), 2.6).surface.bed_elevation_m
                > altitude - clearance
        }) {
            span *= 0.75;
        }
        let (sin, cos) = (-sign * span / radius).sin_cos();
        let up = radial * cos + across * sin;
        let along = (across - up * up.dot(across)).normalize() * sign;
        let (sin, cos) = pitch.to_radians().sin_cos();
        // Strafe perpendicular to the view at a fixed sea-relative altitude.
        let bearing = up.cross(along);
        let forward = bearing * cos + up * sin;
        let frame_up = up * cos - bearing * sin;
        let mut query = app
            .world_mut()
            .query::<(&mut OceanPlanetCamera, &mut Transform)>();
        let (mut eye, mut pose) = query.single_mut(app.world_mut()).unwrap();
        eye.0 = up * (radius + altitude);
        *pose = Transform::IDENTITY.looking_to(forward.as_vec3(), frame_up.as_vec3());
        app.insert_resource(pause());
        for _ in 0..24 {
            render_frame(&mut app);
        }
        if let Some((frames, step)) = flicker {
            // Frozen ocean time and small sideways steps. Beyond about 20 m
            // the image moves by under a pixel per frame, so a change that
            // lasts one or two frames at the shore is flicker, not motion.
            let position = |m: f64| {
                let (sin, cos) = (m / radius).sin_cos();
                (radial * cos + across * sin) * (radius + altitude)
            };
            let start = std::env::var("GEOGRAPHY_COAST_FLICKER_START")
                .map_or(-sign * 0.22 * span, |value| value.parse::<f64>().unwrap());
            let (mut eye, _) = query.single_mut(app.world_mut()).unwrap();
            eye.0 = position(start);
            // Measure steady state: let the teleport's tile streaming finish.
            let mut settled = 0;
            for _ in 0..900 {
                render_frame(&mut app);
                let tiles = app.world().resource::<OrbitalGeographyResidency>();
                settled = if tiles.ready && tiles.pending == 0 { settled + 1 } else { 0 };
                if settled == 30 {
                    break;
                }
            }
            assert_eq!(settled, 30, "terrain streaming did not settle");
            for frame in 0..frames {
                let (mut eye, _) = query.single_mut(app.world_mut()).unwrap();
                eye.0 = position(start + sign * step * frame as f64);
                capture(&mut app, &target, output.join(format!("flicker-{label}-{frame:03}.png")));
            }
            println!("coast flicker sequence {label} m: {frames} frames, {step} m per frame");
            let (mut eye, _) = query.single_mut(app.world_mut()).unwrap();
            eye.0 = up * (radius + altitude);
            for _ in 0..8 {
                render_frame(&mut app);
            }
        }
        {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.press(KeyCode::KeyD);
            if boost {
                keys.press(KeyCode::ShiftLeft);
            }
        }
        let mut captures = [-0.75, -0.22, 0.0, 0.22, 0.75]
            .into_iter()
            .enumerate()
            .peekable();
        let mut crossed = [false; 2];
        let mut crossings = 0;
        let mut previous = None;
        let mut motion_frame = 0;
        app.insert_resource(frame_time());
        for _ in 0..900 {
            render_frame(&mut app);
            let (eye, _) = query.single_mut(app.world_mut()).unwrap();
            let marine = planet.sample_baseline(point(eye.0)).marine;
            crossed[usize::from(marine)] = true;
            crossings += usize::from(previous.is_some_and(|last| last != marine));
            previous = Some(marine);
            let progress = sign * radius * eye.0.dot(across) / eye.0.length() / span;
            let tiles = app.world().resource::<OrbitalGeographyResidency>();
            assert!(tiles.leaves <= 1_200 && tiles.drawn > 0);
            if sequence && altitude == 14.0 && (-0.26..=0.26).contains(&progress) {
                app.insert_resource(pause());
                capture(&mut app, &target, output.join(format!("motion-{motion_frame:03}.png")));
                app.insert_resource(frame_time());
                motion_frame += 1;
            }
            let Some(&(index, position)) = captures.peek() else {
                break;
            };
            if progress >= position {
                let tiles = app.world().resource::<OrbitalGeographyResidency>();
                println!(
                    "coast,{altitude},{index},marine={marine},progress={progress:.3},tiles={}",
                    tiles.drawn
                );
                app.insert_resource(pause());
                capture(
                    &mut app,
                    &target,
                    output.join(format!("{label}m-{index}.png")),
                );
                app.insert_resource(frame_time());
                captures.next();
            }
        }
        // An irregular coast may be crossed more than once; land to sea
        // is an odd number of crossings.
        let (eye, _) = query.single_mut(app.world_mut()).unwrap();
        let progress = sign * radius * eye.0.dot(across) / eye.0.length() / span;
        assert!(
            captures.next().is_none() && crossed == [true; 2] && crossings % 2 == 1,
            "{label} m did not cross the coast (span {span:.0} m, progress {progress:.3}, crossings {crossings})"
        );
        if sequence && altitude == 14.0 {
            assert!(motion_frame > 16, "coastal motion sequence was too short");
        }
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.release(KeyCode::KeyD);
        keys.release(KeyCode::ShiftLeft);
    }

    if altitude_filter
        .as_deref()
        .is_none_or(|filter| filter == "1500")
    {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.press(KeyCode::KeyA);
        keys.press(KeyCode::KeyQ);
        let mut query = app.world_mut().query::<&OceanPlanetCamera>();
        let mut milestones = [(1_250.0, "above"), (1_150.0, "below")].into_iter();
        let mut next = milestones.next();
        for _ in 0..180 {
            render_frame(&mut app);
            let altitude = query.single(app.world()).unwrap().0.length() - radius;
            let Some((limit, label)) = next else { break };
            if altitude < limit {
                app.insert_resource(pause());
                capture(
                    &mut app,
                    &target,
                    output.join(format!("handoff-{label}.png")),
                );
                app.insert_resource(frame_time());
                next = milestones.next();
            }
        }
        assert!(next.is_none(), "flight did not cross the ocean LOD handoff");
    }

    // Ascent from the coast to orbital scales over the same crossing, with
    // streaming settled at each height. GEOGRAPHY_COAST_DEBUG=1 also
    // captures the coastal inspection modes at each height. Use "relief"
    // to show the terrain and seabed in Hillshade and Clay.
    if altitude_filter
        .as_deref()
        .is_none_or(|filter| filter == "ascent")
    {
        use igor_renderer::terrain_gpu::GeologyDebugMode;
        let debug = std::env::var("GEOGRAPHY_COAST_DEBUG").ok();
        app.insert_resource(pause());
        let settle = |app: &mut App| {
            let mut settled = 0;
            for _ in 0..1_500 {
                render_frame(app);
                let tiles = app.world().resource::<OrbitalGeographyResidency>();
                settled = if tiles.ready && tiles.pending == 0 { settled + 1 } else { 0 };
                if settled == 12 {
                    return true;
                }
            }
            false
        };
        let mut mode = GeologyDebugMode::Normal;
        let mut hidden = false;
        for (altitude, pitch) in [
            (3_000.0, -40.0_f64),
            (15_000.0, -55.0),
            (60_000.0, -70.0),
            (250_000.0, -85.0),
            (1_200_000.0, -89.0),
        ] {
            // Stand back over the land so the view looks across the shore.
            let back = altitude / pitch.to_radians().tan().abs();
            let (sin, cos) = (-back / radius).sin_cos();
            let up = radial * cos + across * sin;
            let along = (across - up * up.dot(across)).normalize();
            let (sin, cos) = pitch.to_radians().sin_cos();
            let forward = along * cos + up * sin;
            let frame_up = up * cos - along * sin;
            let mut query = app
                .world_mut()
                .query::<(&mut OceanPlanetCamera, &mut Transform)>();
            let (mut eye, mut pose) = query.single_mut(app.world_mut()).unwrap();
            eye.0 = up * (radius + altitude);
            *pose = Transform::IDENTITY.looking_to(forward.as_vec3(), frame_up.as_vec3());
            let label = format!("ascent-{:.0}km", altitude / 1_000.0);
            let modes: Vec<GeologyDebugMode> = match debug.as_deref() {
                Some("relief") => vec![
                    GeologyDebugMode::Normal,
                    GeologyDebugMode::Hillshade,
                    GeologyDebugMode::Clay,
                ],
                Some(_) => std::iter::once(GeologyDebugMode::Normal)
                    .chain(GeologyDebugMode::CYCLE.into_iter().filter(|m| m.is_coastal()))
                    .collect(),
                None => vec![GeologyDebugMode::Normal],
            };
            for wanted in modes {
                while mode != wanted {
                    press_key(&mut app, KeyCode::F4, Key::F4);
                    mode = mode.next();
                }
                // Coastal inspection hides the water (F6) to show the
                // seabed; contact is also captured under the water.
                let variants: &[bool] = match wanted {
                    GeologyDebugMode::Normal => &[false],
                    GeologyDebugMode::CoastContact => &[true, false],
                    _ => &[true],
                };
                for &hide in variants {
                    if hide != hidden {
                        press_key(&mut app, KeyCode::F6, Key::F6);
                        hidden = hide;
                    }
                    let ready = settle(&mut app);
                    let name = match (wanted, hide) {
                        (GeologyDebugMode::Normal, _) => format!("{label}.png"),
                        (_, true) => format!("{label}-{}.png", wanted.label()),
                        (_, false) => format!("{label}-{}-water.png", wanted.label()),
                    };
                    println!("coast ascent {label} {}: settled={ready}", wanted.label());
                    capture(&mut app, &target, output.join(name));
                }
            }
        }
        while mode != GeologyDebugMode::Normal {
            press_key(&mut app, KeyCode::F4, Key::F4);
            mode = mode.next();
        }
        if hidden {
            press_key(&mut app, KeyCode::F6, Key::F6);
        }
    }
}

#[test]
#[ignore = "requires a Vulkan adapter and writes game screenshots"]
fn geography_free_flight() {
    use crate::ocean_planet;
    use igor_renderer::terrain_gpu::GeologyDebugMode;
    use std::time::Instant;
    use world_terrain::OrbitalGeographyResidency;
    use world_water::OceanPlanetCamera;

    let output = std::env::var_os("OCEAN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(WORKSPACE_ROOT).join("target/geography-flight"));
    fs::create_dir_all(&output).unwrap();
    let seed = std::env::var("GEOGRAPHY_SEED").unwrap_or_else(|_| "42".into());
    let center = std::env::var("GEOGRAPHY_CENTER").unwrap_or_else(|_| "26.36,-108.68".into());
    let (latitude, longitude) = center.split_once(',').expect("use LAT,LON");
    let launch = ocean_planet::Launch::parse(
        [
            "geography", "--seed", &seed, "--view", "orbit", "--latitude-deg", latitude,
            "--longitude-deg", longitude,
        ]
        .map(str::to_owned)
        .into_iter(),
    )
    .unwrap();
    let planet = launch.planet.clone();
    let radius = planet.sea_level_radius_m();
    let (mut app, target) = new_planet_app(launch);
    // Height above the bed, or above the sea surface over the ocean.
    let altitude = |app: &mut App| {
        let eye = app
            .world_mut()
            .query::<&OceanPlanetCamera>()
            .single(app.world())
            .unwrap()
            .0;
        let point = igor_renderer::planet_generation::PlanetPoint::from_cartesian(
            igor_renderer::glam::DVec3::from_array(eye.to_array()),
        )
        .unwrap();
        let surface = planet.sample_terrain(point, 2.6).surface;
        let ground = if surface.marine {
            surface.bed_elevation_m.max(0.0)
        } else {
            surface.bed_elevation_m
        };
        eye.length() - radius - ground
    };
    let residency = |app: &App| {
        let residency = app.world().resource::<OrbitalGeographyResidency>();
        (
            residency.ready,
            residency.pending,
            residency.leaves,
            residency.drawn,
            residency.finest_level,
        )
    };
    let settle = |app: &mut App, name: &str| {
        let start = Instant::now();
        let mut frames = 0;
        while !residency(app).0 || frames < 3 {
            assert!(start.elapsed() < Duration::from_secs(120), "{name} never settled");
            render_frame(app);
            frames += 1;
        }
        let (_, _, leaves, drawn, finest) = residency(app);
        println!(
            "geography-flight,{name},settled,altitude={:.1},leaves={leaves},drawn={drawn},finest={finest},frames={frames},seconds={:.2}",
            altitude(app),
            start.elapsed().as_secs_f64()
        );
    };
    let hold = |app: &mut App, keys: &[KeyCode], pressed: bool| {
        let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        for &key in keys {
            if pressed {
                input.press(key);
            } else {
                input.release(key);
            }
        }
    };
    let frame = |app: &mut App| {
        render_frame(app);
        let (_, pending, leaves, drawn, _) = residency(app);
        assert!(leaves <= 1_200, "{leaves} leaves");
        (pending, drawn)
    };

    settle(&mut app, "orbit");
    capture(&mut app, &target, output.join("00-orbit.png"));
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(1.0 / 60.0)));

    // Descend straight down at the altitude-proportional speed, without
    // waiting for the terrain, capturing in motion.
    hold(&mut app, &[KeyCode::KeyQ], true);
    let mut milestones = vec![
        (400_000.0, "01-descent-400km"),
        (40_000.0, "02-descent-40km"),
        (4_000.0, "03-descent-4km"),
        (400.0, "04-descent-400m"),
        (40.0, "05-descent-40m"),
    ];
    let mut frames = 0;
    let mut previous = f64::INFINITY;
    loop {
        let (_, drawn) = frame(&mut app);
        frames += 1;
        let height = altitude(&mut app);
        assert!(drawn > 0, "no terrain drawn at {height} m");
        if let Some(&(limit, name)) = milestones.first() {
            if height < limit {
                let (_, pending, leaves, drawn, finest) = residency(&app);
                println!(
                    "geography-flight,{name},moving,altitude={height:.1},leaves={leaves},drawn={drawn},finest={finest},pending={pending},frames={frames}"
                );
                capture(&mut app, &target, output.join(format!("{name}.png")));
                milestones.remove(0);
            }
        }
        // Stop once the ground clearance holds the eye.
        if milestones.is_empty() && (previous - height).abs() < 1e-3 {
            break;
        }
        previous = height;
        assert!(frames < 3_000, "descent did not reach the ground");
    }
    hold(&mut app, &[KeyCode::KeyQ], false);
    settle(&mut app, "ground-down");
    capture(&mut app, &target, output.join("06-ground-down.png"));

    // Look up to the horizon, then fly forward low over the ground.
    hold(&mut app, &[KeyCode::ArrowUp], true);
    for _ in 0..75 {
        frame(&mut app);
    }
    hold(&mut app, &[KeyCode::ArrowUp], false);
    hold(&mut app, &[KeyCode::KeyE], true);
    for _ in 0..90 {
        frame(&mut app);
    }
    hold(&mut app, &[KeyCode::KeyE], false);
    settle(&mut app, "ground-horizon");
    capture(&mut app, &target, output.join("07-ground-horizon.png"));
    hold(&mut app, &[KeyCode::KeyW, KeyCode::ShiftLeft], true);
    for _ in 0..120 {
        frame(&mut app);
    }
    capture(&mut app, &target, output.join("08-low-flight-moving.png"));
    hold(&mut app, &[KeyCode::KeyW, KeyCode::ShiftLeft], false);
    for _ in 0..30 {
        frame(&mut app);
    }

    // Every diagnostic stays available in flight: switch to mountain relief
    // and keep flying.
    for _ in GeologyDebugMode::CYCLE
        .iter()
        .take_while(|&&mode| mode != GeologyDebugMode::MountainRelief)
    {
        press_key(&mut app, KeyCode::F4, Key::F4);
    }
    settle(&mut app, "mountain-relief");
    capture(&mut app, &target, output.join("09-mountain-relief.png"));
    hold(&mut app, &[KeyCode::KeyE, KeyCode::KeyW], true);
    for _ in 0..120 {
        frame(&mut app);
    }
    hold(&mut app, &[KeyCode::KeyE, KeyCode::KeyW], false);
    capture(&mut app, &target, output.join("10-mountain-relief-climbing.png"));
    let modes = GeologyDebugMode::CYCLE.len();
    let current = GeologyDebugMode::CYCLE
        .iter()
        .position(|&mode| mode == GeologyDebugMode::MountainRelief)
        .unwrap();
    for _ in 0..modes - current {
        press_key(&mut app, KeyCode::F4, Key::F4);
    }
    settle(&mut app, "climb");
    capture(&mut app, &target, output.join("11-climb.png"));

    // Climb to a low oblique inspection height and look slightly down.
    hold(&mut app, &[KeyCode::KeyE, KeyCode::ShiftLeft], true);
    let mut frames = 0;
    while altitude(&mut app) < 2_500.0 {
        frame(&mut app);
        frames += 1;
        assert!(frames < 600, "climb did not reach 2.5 km");
    }
    hold(&mut app, &[KeyCode::KeyE, KeyCode::ShiftLeft], false);
    hold(&mut app, &[KeyCode::ArrowDown], true);
    for _ in 0..8 {
        frame(&mut app);
    }
    hold(&mut app, &[KeyCode::ArrowDown], false);
    for _ in 0..30 {
        frame(&mut app);
    }
    settle(&mut app, "low-oblique");
    capture(&mut app, &target, output.join("12-low-oblique.png"));
}

/// River terrain and preliminary river water in the game: for every view
/// in `RIVER_VIEWS` (`name:lat:lon:heading[:eye]` separated by `;`, as
/// written by the renderer's `river_terrain` example) capture a regional
/// oblique, a valley oblique and a ground view looking along the river,
/// after one orbit and one continental view over the first site. Prints
/// settle times, frame times and GPU pass timings.
#[test]
#[ignore = "requires a Vulkan adapter, builds the river network and writes game screenshots"]
fn geography_rivers() {
    use crate::ocean_planet::{self, GeographyOrbit, Pose};
    use std::time::Instant;
    use world_terrain::OrbitalGeographyResidency;

    let output = std::env::var_os("OCEAN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(WORKSPACE_ROOT).join("target/geography-rivers"));
    fs::create_dir_all(&output).unwrap();
    let seed = std::env::var("GEOGRAPHY_SEED").unwrap_or_else(|_| "42".into());
    let views: Vec<(String, f64, f64, f64, f64)> = std::env::var("RIVER_VIEWS")
        .expect("RIVER_VIEWS=name:lat:lon:heading[:eye];…")
        .split(';')
        .filter(|view| !view.trim().is_empty())
        .map(|view| {
            let parts: Vec<&str> = view.trim().split(':').collect();
            let number = |i: usize, default: f64| parts.get(i).map_or(default, |v| v.parse().expect("number"));
            (parts[0].to_owned(), number(1, 0.0), number(2, 0.0), number(3, 0.0), number(4, 30.0))
        })
        .collect();
    assert!(!views.is_empty());
    let ground_tilt = std::env::var("RIVER_GROUND_TILT")
        .map_or(-6.0, |value| value.parse().expect("RIVER_GROUND_TILT in degrees"));
    // HYDROLOGY=off captures the same views on the native planet.
    let hydrology = std::env::var("HYDROLOGY").unwrap_or_else(|_| "on".into());
    let clock = Instant::now();
    let launch = ocean_planet::Launch::parse(
        [
            "geography".into(),
            "--seed".into(),
            seed.clone(),
            "--view".into(),
            "orbit".into(),
            "--latitude-deg".into(),
            views[0].1.to_string(),
            "--longitude-deg".into(),
            views[0].2.to_string(),
            "--river-morphology".into(),
            std::env::var("RIVER_MORPHOLOGY").unwrap_or_else(|_| "baseline".into()),
            "--river-routing".into(),
            std::env::var("RIVER_ROUTING").unwrap_or_else(|_| "skeleton".into()),
            "--hydrology".into(),
            hydrology.clone(),
            "--watershed-erosion".into(),
            std::env::var("WATERSHED_EROSION").unwrap_or_else(|_| "evolved".into()),
        ]
        .into_iter(),
    )
    .unwrap();
    println!("geography-rivers,launch,seconds={:.1}", clock.elapsed().as_secs_f64());
    assert_eq!(launch.planet.rivers().is_some(), hydrology == "on");
    assert_eq!(launch.planet.watershed_pilot().is_some(), hydrology == "watershed");
    let planet = launch.planet.clone();
    let native = planet.without_rivers();
    if let Some(pilot) = planet.watershed_pilot() {
        let stats = pilot.stats();
        assert!(stats.reaches >= 20 && stats.trunk_km > 35.0);
        if std::env::var("WATERSHED_EROSION").as_deref() != Ok("analytical") {
            assert_eq!(stats.reaches, 48);
            assert!((stats.trunk_km - 50.08675).abs() < 0.002);
        }
        assert!((stats.outlet_discharge_m3_s - 37.21642).abs() < 0.001);
        let reaches = pilot.water_reaches(stats.mouth.at_radius(1.0), 115_000.0, 0.0);
        assert_eq!(reaches.len(), stats.reaches);
        let mut springs = 0;
        for reach in reaches {
            let head = reach.vertices.last().unwrap();
            assert_eq!(
                head.half_wet_m, 0.0,
                "river {:?} has an open cap", reach.river
            );
            let first_wet = reach.vertices.iter().rfind(|v| v.half_wet_m > 0.0).unwrap();
            springs += usize::from(head.distance_m - first_wet.distance_m > 12.0);
            for vertex in &reach.vertices {
                if vertex.half_wet_m < 0.5 {
                    continue;
                }
                let point = igor_renderer::planet_generation::PlanetPoint::from_cartesian(vertex.point).unwrap();
                let bed = planet.sample_terrain(point, 0.0).surface.bed_elevation_m;
                assert!(bed < f64::from(vertex.water_surface_m) + 0.01,
                    "river {:?} has a dry centerline at {} m", reach.river, vertex.distance_m);
            }
            for pair in reach.vertices.windows(2) {
                assert!(pair[0].water_surface_m <= pair[1].water_surface_m,
                    "river {:?} climbs downstream", reach.river);
                if head.distance_m - pair[0].distance_m <= 620.0
                    && pair.iter().all(|v| v.half_wet_m >= 0.5)
                {
                    let mid = pair[0].point.lerp(pair[1].point, 0.5);
                    let point = igor_renderer::planet_generation::PlanetPoint::from_cartesian(mid).unwrap();
                    let bed = planet.sample_terrain(point, 0.0).surface.bed_elevation_m;
                    let stage = f64::from(pair[0].water_surface_m + pair[1].water_surface_m) * 0.5;
                    assert!(bed < stage + 0.01,
                        "river {:?} has a dry gap after {} m", reach.river, pair[0].distance_m);
                }
            }
        }
        assert!(springs > 0 && springs < stats.reaches, "expected springs and diffuse headwaters");
        let mouth = native.sample_terrain(stats.mouth, 16.0).surface;
        assert!(!mouth.marine && mouth.bed_elevation_m.abs() < 0.5);
        for j in 0..600 {
            let lat = f64::from(j % 60).to_radians() - 0.8;
            let lon = (f64::from(j) * 2.39996323).rem_euclid(std::f64::consts::TAU);
            let dir = igor_renderer::glam::DVec3::new(lat.cos() * lon.cos(), lat.sin(), lat.cos() * lon.sin());
            let p = igor_renderer::planet_generation::PlanetPoint::from_cartesian(dir).unwrap();
            if p.at_radius(1.0).angle_between(stats.mouth.at_radius(1.0)) < 0.04 {
                continue;
            }
            for footprint in [2.6, 42.0, 210.0, 4_000.0] {
                assert_eq!(native.sample_terrain(p, footprint), planet.sample_terrain(p, footprint));
            }
        }
    }
    let (mut app, target) = new_planet_app(launch);
    let paths = [
        "render/igor_terrain_visibility/elapsed_gpu",
        "render/igor_terrain_material/elapsed_gpu",
        "render/igor_ocean_prepare/elapsed_gpu",
        "render/igor_ocean_draw/elapsed_gpu",
    ];
    let gpu = |app: &App| {
        let diagnostics = app.world().resource::<DiagnosticsStore>();
        paths.map(|path| {
            diagnostics
                .iter()
                .find(|diagnostic| diagnostic.path().as_str() == path)
                .and_then(|diagnostic| diagnostic.average())
                .unwrap_or(f64::NAN)
        })
    };
    let shoot = |app: &mut App, name: &str| {
        let start = Instant::now();
        let mut frames = 0;
        loop {
            render_frame(app);
            frames += 1;
            let residency = app.world().resource::<OrbitalGeographyResidency>();
            if residency.ready && frames >= 4 {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(240), "{name} never settled");
        }
        let settle = start.elapsed().as_secs_f64();
        let start = Instant::now();
        for _ in 0..30 {
            render_frame(app);
        }
        let frame_ms = start.elapsed().as_secs_f64() * 1e3 / 30.0;
        let residency = app.world().resource::<OrbitalGeographyResidency>();
        let [visibility, material, ocean_prepare, ocean_draw] = gpu(app);
        println!(
            "geography-rivers,{name},settle_s={settle:.2},frame_ms={frame_ms:.2},leaves={},drawn={},water_tiles={},finest={},gpu_terrain_ms={:.2},gpu_ocean_ms={:.2}",
            residency.leaves,
            residency.drawn,
            residency.water_tiles,
            residency.finest_level,
            visibility + material,
            ocean_prepare + ocean_draw,
        );
        capture(app, &target, output.join(format!("{name}.png")));
    };
    // Fix the camera elevation to the native bed for the watershed A/B.
    let camera_bed = if hydrology == "watershed" { &native } else { &planet };
    let ground_height = |lat: f64, lon: f64| {
        let (sin_lat, cos_lat) = lat.to_radians().sin_cos();
        let (sin_lon, cos_lon) = lon.to_radians().sin_cos();
        let point = igor_renderer::planet_generation::PlanetPoint::from_cartesian(igor_renderer::glam::DVec3::new(
            cos_lat * cos_lon,
            sin_lat,
            cos_lat * sin_lon,
        ))
        .unwrap();
        let surface = camera_bed.sample_terrain(point, 2.6).surface;
        if surface.marine { surface.bed_elevation_m.max(0.0) } else { surface.bed_elevation_m }
    };
    let (_, lat0, lon0, _, _) = views[0].clone();
    app.insert_resource(GeographyOrbit { latitude_deg: lat0, longitude_deg: lon0 });
    app.insert_resource(Pose::ORBIT);
    shoot(&mut app, &format!("{seed}-00-orbit"));
    app.insert_resource(Pose { altitude_m: 1_150_000.0, tilt_deg: -90.0, heading_deg: None });
    shoot(&mut app, &format!("{seed}-01-continental"));
    for (name, lat, lon, heading, eye) in &views {
        app.insert_resource(GeographyOrbit { latitude_deg: *lat, longitude_deg: *lon });
        app.insert_resource(Pose { altitude_m: 90_000.0, tilt_deg: -55.0, heading_deg: None });
        shoot(&mut app, &format!("{seed}-{name}-1-regional"));
        app.insert_resource(Pose { altitude_m: ground_height(*lat, *lon).max(0.0) + 7_000.0, tilt_deg: -28.0, heading_deg: None });
        shoot(&mut app, &format!("{seed}-{name}-2-valley"));
        app.insert_resource(Pose { altitude_m: ground_height(*lat, *lon) + eye, tilt_deg: ground_tilt, heading_deg: Some(*heading) });
        shoot(&mut app, &format!("{seed}-{name}-3-ground"));
    }
}

#[test]
#[ignore = "requires a Vulkan adapter and the regional surface-water snapshot"]
fn regional_surface_water() {
    use crate::ocean_planet;
    use igor_renderer::planet_generation::{surface_water, PlanetPoint};
    use world_terrain::OrbitalGeographyResidency;

    let launch = ocean_planet::Launch::parse([
        "geography", "--seed", "42", "--terrain-deformation", "legacy",
        "--hydrology", "regional-water", "--view", "ground", "--eye-height-m", "28000",
        "--tilt-deg", "-90", "--latitude-deg", "44.759469", "--longitude-deg", "140.132351",
    ].map(str::to_owned).into_iter()).unwrap();
    let planet = launch.planet.clone();
    let native = planet.without_rivers();
    let water = planet.regional_water().unwrap();
    assert!(planet.rivers().is_none() && planet.watershed_pilot().is_none());
    assert_eq!(water.cells().len(), surface_water::SIDE * surface_water::SIDE);
    assert!(water.stats().residual_m3.abs() < 0.01);
    for y in (0..surface_water::SIDE).step_by(200) {
        for x in (0..surface_water::SIDE).step_by(200) {
            let p = PlanetPoint::from_cartesian(water.direction(x as f64, y as f64)).unwrap();
            for footprint in [0.0, 0.65, 10.0, 100.0, 1000.0] {
                assert_eq!(planet.sample_terrain(p, footprint), native.sample_terrain(p, footprint));
            }
        }
    }

    let (mut app, target) = new_planet_app(launch);
    let start = std::time::Instant::now();
    loop {
        render_frame(&mut app);
        let residency = app.world().resource::<OrbitalGeographyResidency>();
        if residency.ready {
            assert!(residency.water_tiles > 0, "no regional water meshes were drawn");
            println!("regional surface water: {} drawn water tiles", residency.water_tiles);
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(180), "regional terrain never settled");
    }
    let output = Path::new(WORKSPACE_ROOT).join("target/regional-surface-water.png");
    capture(&mut app, &target, output);
}

#[test]
#[ignore = "requires a Vulkan adapter and the regional erosion snapshot"]
fn regional_erosion_render() {
    use crate::ocean_planet::{self, GeographyOrbit, Pose};
    use igor_renderer::planet_generation::{surface_water, PlanetPoint};
    use world_terrain::OrbitalGeographyResidency;

    let launch = |hydrology| ocean_planet::Launch::parse([
        "geography", "--seed", "42", "--terrain-deformation", "legacy",
        "--erosion-iterations", "20", "--erosion-time-scale", "40",
        "--hydrology", hydrology, "--view", "ground", "--eye-height-m", "28000",
        "--tilt-deg", "-90", "--latitude-deg", "44.759469", "--longitude-deg", "140.132351",
    ].map(str::to_owned).into_iter()).unwrap();
    let dry = launch("off");
    let wet = launch("regional-water");
    let evolved = wet.planet.regional_erosion().unwrap();
    assert!(dry.planet.regional_water().is_none());
    assert!(wet.planet.regional_water().is_some());
    assert_eq!(dry.planet.regional_erosion().unwrap().stats(), evolved.stats());
    let water = evolved.water().clone();
    let mut changed = 0;
    for y in (0..surface_water::SIDE).step_by(100) {
        for x in (0..surface_water::SIDE).step_by(100) {
            let p = PlanetPoint::from_cartesian(water.direction(x as f64, y as f64)).unwrap();
            let cell = water.cells()[y * surface_water::SIDE + x];
            assert!((wet.planet.sample(p).bed_elevation_m - cell.bed_m).abs() < 1e-6);
            changed += usize::from(evolved.displacement_m(p, 0.0).abs() > 0.01);
            for footprint in [0.0, 0.65, 10.0, 100.0, 1000.0] {
                assert_eq!(wet.planet.sample_terrain(p, footprint), dry.planet.sample_terrain(p, footprint));
            }
        }
    }
    assert!(changed > 20);
    assert!(water.persistent_mask().unwrap().iter().any(|&v| v == 1));
    assert!(water.persistent_mask().unwrap().iter().any(|&v| v == 0));
    drop(dry);
    let wet_planet = wet.planet.clone();
    let (mut app, target) = new_planet_app(wet);
    let start = std::time::Instant::now();
    loop {
        render_frame(&mut app);
        let residency = app.world().resource::<OrbitalGeographyResidency>();
        if residency.ready {
            assert!(residency.water_tiles > 0);
            println!("evolved regional surface water: {} drawn water tiles", residency.water_tiles);
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(180), "evolved terrain never settled");
    }
    capture(&mut app, &target, Path::new(WORKSPACE_ROOT).join("target/regional-erosion-coupled-20.png"));
    // Inspect an actual flowing cell near the survey center from an oblique,
    // ground-adjacent view, where the old water triangles were most evident.
    let p = PlanetPoint::from_cartesian(water.direction(990.0, 1059.0)).unwrap();
    let ground = wet_planet.sample(p).bed_elevation_m;
    app.insert_resource(GeographyOrbit { latitude_deg: 44.769527, longitude_deg: 140.130089 });
    app.insert_resource(Pose { altitude_m: ground + 350.0, tilt_deg: -25.0, heading_deg: Some(185.0) });
    let start = std::time::Instant::now();
    loop {
        render_frame(&mut app);
        let residency = app.world().resource::<OrbitalGeographyResidency>();
        if residency.ready {
            assert!(residency.water_tiles > 0);
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(180), "close evolved terrain never settled");
    }
    capture(&mut app, &target, Path::new(WORKSPACE_ROOT).join("target/regional-erosion-coupled-20-close.png"));
}

#[test]
#[ignore = "requires a Vulkan adapter and builds or loads the global hydrology cache"]
fn global_hydrology_render() {
    use crate::ocean_planet;
    use igor_renderer::planet_generation::{surface_water, PlanetPoint};
    use world_terrain::OrbitalGeographyResidency;

    let launch = |extra: &[&str]| {
        let mut args = vec![
            "geography", "--seed", "42", "--terrain-deformation", "legacy", "--view", "regional",
            "--latitude-deg", "44.759469", "--longitude-deg", "140.132351",
        ];
        args.extend_from_slice(extra);
        ocean_planet::Launch::parse(args.into_iter().map(str::to_owned)).unwrap()
    };
    let global = launch(&["--hydrology", "global"]);
    let native = launch(&["--hydrology", "off"]);
    let hydrology = global.planet.global_hydrology().unwrap().clone();
    let report = hydrology.validate().unwrap();
    assert!(report.closure_m3_s.abs() < 1e-6);
    assert!(hydrology.stats().lakes > 0);
    // Analysis only: the terrain and the marine domain are untouched.
    for y in (0..surface_water::SIDE).step_by(400) {
        for x in (0..surface_water::SIDE).step_by(400) {
            let p = PlanetPoint::from_cartesian(
                igor_renderer::glam::DVec3::new(0.3 + x as f64 * 1e-4, 0.7, 0.6 + y as f64 * 1e-4),
            )
            .unwrap();
            for footprint in [0.0, 0.65, 100.0, 10_000.0] {
                assert_eq!(global.planet.sample_terrain(p, footprint), native.planet.sample_terrain(p, footprint));
            }
        }
    }
    // The regional erosion experiment stays available and composes: the
    // global drainage is built on the native terrain before erosion.
    let eroded = launch(&["--hydrology", "global", "--erosion-iterations", "20", "--erosion-time-scale", "40"]);
    assert!(eroded.planet.regional_erosion().is_some());
    assert_eq!(eroded.planet.global_hydrology().unwrap().fingerprint(), hydrology.fingerprint());
    drop((native, eroded));

    let (mut app, target) = new_planet_app(global);
    let start = std::time::Instant::now();
    loop {
        render_frame(&mut app);
        let residency = app.world().resource::<OrbitalGeographyResidency>();
        if residency.ready {
            assert!(residency.water_tiles > 0, "no global lake meshes were drawn");
            println!("global hydrology: {} drawn lake tiles", residency.water_tiles);
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(180), "global hydrology view never settled");
    }
    capture(&mut app, &target, Path::new(WORKSPACE_ROOT).join("target/global-hydrology.png"));
}

/// Integration check against a saved landscape simulation (the
/// `landscape_lab run` output). The test loads the saved result and never
/// starts a simulation. Inside the window, the drawn terrain and water are
/// the simulation's: every river vertex lies on the simulated surface with
/// its water above it, and lakes stand above their beds.
#[test]
#[ignore = "requires a saved landscape simulation and a Vulkan adapter"]
fn evolved_window_water_streaming() {
    use crate::ocean_planet::{self, GeographyOrbit, Pose};
    use igor_renderer::planet_generation::PlanetPoint;
    use world_terrain::OrbitalGeographyResidency;

    let dir = std::env::var_os("LANDSCAPE_WINDOW_TEST").map(PathBuf::from)
        .unwrap_or_else(|| Path::new(WORKSPACE_ROOT).join(".igor-cache/landscape-island"));
    let mut launch = ocean_planet::Launch::parse([
        "geography".into(), "--seed".into(), "42".into(),
        "--terrain-deformation".into(), "revised".into(),
        "--hydrology".into(), "off".into(),
        "--landscape-window".into(), dir.to_string_lossy().into_owned(),
    ].into_iter()).unwrap();
    let planet = launch.planet.clone();
    let evolved = planet.evolved_surface().unwrap().clone();
    let lattice = evolved.lattice();
    let center = lattice.point(0.5 * lattice.columns() as f64, 0.5 * lattice.rows() as f64);
    let reaches = evolved.water_reaches(center, 1.0e7, 0.0);
    assert!(!reaches.is_empty());
    let (mut checked, mut dry) = (0, 0);
    for reach in &reaches {
        for v in &reach.vertices {
            let p = PlanetPoint::from_cartesian(v.point).unwrap();
            if evolved.weight(p) < 1.0 {
                continue;
            }
            let terrain = planet.sample_terrain(p, 0.65).surface;
            if !terrain.marine {
                checked += 1;
                dry += usize::from(terrain.bed_elevation_m > f64::from(v.water_surface_m) + 0.01);
            }
        }
    }
    println!("simulated rivers: {} reaches, {checked} land vertices, {dry} above their water", reaches.len());
    assert_eq!(dry, 0);
    let (lake_point, lake_stage) = evolved.largest_lake().unwrap();
    let bed = planet.sample_terrain(lake_point, 0.65).surface.bed_elevation_m;
    assert!(bed < lake_stage, "lake bed {bed} not below its level {lake_stage}");
    let biggest = reaches.iter().max_by(|a, b| a.vertices.last().unwrap().discharge_m3_s.total_cmp(&b.vertices.last().unwrap().discharge_m3_s)).unwrap();
    let river = biggest.vertices[biggest.vertices.len() / 2];
    let river_point = PlanetPoint::from_cartesian(river.point).unwrap();
    let river_stage = f64::from(river.water_surface_m);
    let mouth = reaches.iter().filter_map(|r| r.vertices.last()).filter(|v| {
        let point = PlanetPoint::from_cartesian(v.point).unwrap();
        planet.sample_baseline(point).marine
    }).max_by(|a, b| a.discharge_m3_s.total_cmp(&b.discharge_m3_s)).unwrap();
    let mouth_point = PlanetPoint::from_cartesian(mouth.point).unwrap();
    let orbit_at = |p: PlanetPoint| {
        let v = p.at_radius(1.0);
        GeographyOrbit { latitude_deg: v.y.asin().to_degrees(), longitude_deg: v.z.atan2(v.x).to_degrees() }
    };
    let pose_at = |altitude_m| Pose { altitude_m, tilt_deg: -90.0, heading_deg: Some(0.0) };
    launch.orbit = Some(orbit_at(lake_point));
    launch.pose = pose_at(lake_stage + 20_000.0);
    let (mut app, target) = new_planet_app(launch);
    let settle = |app: &mut App, label: &str, water: bool| {
        let start = std::time::Instant::now();
        let mut frames = 0;
        loop {
            render_frame(app);
            frames += 1;
            let state = app.world().resource::<OrbitalGeographyResidency>();
            if state.ready && frames >= 4 {
                println!("window-water {label}: {} tiles, LOD {}, {:.2}s", state.water_tiles, state.finest_level, start.elapsed().as_secs_f64());
                assert_eq!(state.water_tiles > 0, water, "{label}");
                return state.finest_level;
            }
            assert!(start.elapsed() < Duration::from_secs(240), "{label} never settled");
        }
    };
    let output = Path::new(WORKSPACE_ROOT).join("target/evolved-window-water");
    fs::create_dir_all(&output).unwrap();
    let coarse = settle(&mut app, "lake aerial", true);
    capture(&mut app, &target, output.join("lake-aerial.png"));
    // Move over the lake at successive closer altitudes, exercising the
    // same incremental tile requests as normal camera movement.
    let mut orbit = orbit_at(lake_point);
    for i in 1..=4 {
        orbit.longitude_deg += 0.002;
        app.insert_resource(orbit);
        app.insert_resource(pose_at(lake_stage + 20_000.0 / 2.0_f64.powi(i)));
        render_frame(&mut app);
    }
    app.insert_resource(pose_at(lake_stage + 1_000.0));
    let fine = settle(&mut app, "lake descent", true);
    assert!(fine > coarse);
    capture(&mut app, &target, output.join("lake-close.png"));
    app.insert_resource(orbit_at(river_point));
    app.insert_resource(pose_at(river_stage + 400.0));
    settle(&mut app, "river teleport", true);
    capture(&mut app, &target, output.join("river-close.png"));
    app.insert_resource(orbit_at(mouth_point));
    app.insert_resource(pose_at(20_000.0));
    settle(&mut app, "river mouth and ocean", true);
    capture(&mut app, &target, output.join("coast.png"));
    app.insert_resource(orbit_at(PlanetPoint::from_cartesian(-center).unwrap()));
    app.insert_resource(pose_at(5_000.0));
    settle(&mut app, "outside window", false);
    app.insert_resource(orbit_at(lake_point));
    app.insert_resource(pose_at(lake_stage + 1_500.0));
    settle(&mut app, "return to lake", true);
}

/// Capture the synthetic analytical deformation example using the same
/// landscape-window launch arguments as the interactive client.
/// `DEFORMATION_INLAND_WATER=water` draws the inland water with the Colibri
/// water renderer and writes `<view>-water.png`.
#[test]
#[ignore = "requires the generated analytical deformation demo and a Vulkan adapter"]
fn analytical_deformation_demo_render() {
    use crate::ocean_planet::{self, Pose};
    use world_terrain::OrbitalGeographyResidency;

    let output = Path::new(WORKSPACE_ROOT).join(".igor-cache/analytical-deformation-demo");
    let inland = std::env::var("DEFORMATION_INLAND_WATER").ok();
    let suffix = inland.as_ref().map_or(String::new(), |mode| format!("-{mode}"));
    let launch = ocean_planet::Launch::parse([
        "geography".into(),
        "--seed".into(), "42".into(),
        "--terrain-deformation".into(), "revised".into(),
        "--hydrology".into(), "off".into(),
        "--landscape-window".into(), output.to_string_lossy().into_owned(),
        "--latitude-deg".into(), "-18.379028320312".into(),
        "--longitude-deg".into(), "95.265747070312".into(),
        "--view".into(), "ground".into(),
        "--eye-height-m".into(), "1450".into(),
        "--tilt-deg".into(), "-90".into(),
        "--heading-deg".into(), "0".into(),
    ].into_iter().chain(inland.iter().flat_map(|mode| ["--inland-water".into(), mode.clone()]))).unwrap();
    let overview = launch.pose;
    let (mut app, target) = new_planet_app(launch);
    for (name, pose) in [
        ("overview", overview),
        ("close-up", Pose { altitude_m: overview.altitude_m - 950.0, ..overview }),
        ("water-oblique", Pose { altitude_m: overview.altitude_m - 1320.0, tilt_deg: -48.0, ..overview }),
    ] {
        let name = format!("{name}{suffix}.png");
        app.insert_resource(pose);
        let start = std::time::Instant::now();
        let mut frames = 0;
        loop {
            render_frame(&mut app);
            frames += 1;
            let state = app.world().resource::<OrbitalGeographyResidency>();
            if state.ready && frames >= 4 {
                assert!(state.water_tiles > 0, "analytical channels have no water meshes");
                println!("{name}: terrain LOD {}, {} water tiles, {:.2}s", state.finest_level, state.water_tiles, start.elapsed().as_secs_f64());
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(240), "demo terrain never settled");
        }
        capture(&mut app, &target, output.join(name));
    }
}

/// Compare the inland water meshes with the Colibri water renderer on the
/// original analytical deformation demo: the oblique view of
/// `analytical_deformation_demo_render` and every close view the demo
/// writes to `views.txt` (steepest attached reach, spill crests,
/// confluences, a calm reach), each captured as `<view>-mesh.png`,
/// `<view>-water.png` and `<view>-regimes.png` (coloured by flow regime).
/// `WATER_VIEWS=a,b` limits the views; `WATER_TIMES=0.5,1,2` also
/// captures the water at those animation times (`<view>-water-<t>s.png`).
#[test]
#[ignore = "requires the generated analytical deformation demo and a Vulkan adapter"]
fn analytical_water_modes_render() {
    use crate::ocean_planet::{self, Pose};
    use world_terrain::{HydraulicWaterMeshes, OrbitalGeographyResidency};
    use world_water::InlandWaterPoints;

    let output = Path::new(WORKSPACE_ROOT).join(".igor-cache/analytical-deformation-demo");
    let base = [
        "geography", "--seed", "42", "--terrain-deformation", "revised", "--hydrology", "off",
        "--landscape-window", &output.to_string_lossy(), "--view", "ground",
    ]
    .map(str::to_owned);
    let parse = |extra: Vec<String>| ocean_planet::Launch::parse(base.clone().into_iter().chain(extra)).unwrap();
    let words = |s: &str| s.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
    let launch = parse(words("--latitude-deg -18.379028320312 --longitude-deg 95.265747070312 --eye-height-m 1450 --tilt-deg -90 --heading-deg 0"));
    let overview = launch.pose;
    let mut views = vec![(
        "water-oblique".to_owned(),
        Pose { altitude_m: overview.altitude_m - 1320.0, tilt_deg: -48.0, ..overview },
        launch.orbit.unwrap(),
    )];
    let list = fs::read_to_string(output.join("views.txt")).expect("run landscape_deformation_demo first");
    for line in list.lines() {
        let (name, args) = line.split_once(' ').unwrap();
        let view = parse(words(args));
        views.push((name.to_owned(), view.pose, view.orbit.unwrap()));
    }
    let only = std::env::var("WATER_VIEWS").ok();
    let (mut app, target) = new_planet_app(launch);
    for (name, pose, orbit) in views {
        if only.as_ref().is_some_and(|only| !only.split(',').any(|v| v == name)) {
            continue;
        }
        app.insert_resource(pose);
        app.insert_resource(orbit);
        let start = std::time::Instant::now();
        let mut frames = 0;
        loop {
            render_frame(&mut app);
            frames += 1;
            let state = app.world().resource::<OrbitalGeographyResidency>();
            if state.ready && frames >= 4 {
                println!("{name}: terrain LOD {}, {} water tiles, {:.2}s", state.finest_level, state.water_tiles, start.elapsed().as_secs_f64());
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(240), "demo terrain never settled");
        }
        for (mode, water, regimes) in [("mesh", false, false), ("water", true, false), ("regimes", true, true)] {
            app.insert_resource(InlandWaterPoints { enabled: water, regimes });
            app.insert_resource(HydraulicWaterMeshes { visible: !water });
            render_frame(&mut app);
            render_frame(&mut app);
            capture(&mut app, &target, output.join(format!("{name}-{mode}.png")));
        }
        if let Ok(times) = std::env::var("WATER_TIMES") {
            app.insert_resource(InlandWaterPoints { enabled: true, regimes: false });
            app.insert_resource(HydraulicWaterMeshes { visible: false });
            let mut now = 0.0;
            for time in times.split(',').map(|t| t.parse::<f64>().unwrap()) {
                advance_time(&mut app, time - now);
                now = time;
                capture(&mut app, &target, output.join(format!("{name}-water-{time}s.png")));
            }
        }
    }
}

/// Capture every view of the controlled regime scene (calm reach, rapids,
/// cascade, waterfall and confluence) written by `landscape_regimes_demo`
/// to its `views.txt`. `REGIME_VIEWS=a,b` limits the views; `REGIME_TIME_S`
/// sets the animation time of the captures, `REGIME_TIMES=0.5,1` adds
/// captures at those times (`<view>[-mode]-<t>s.png`);
/// `REGIME_INLAND_WATER=water` draws the inland water with the Colibri
/// water renderer (`<view>-water.png`), and `=regimes` coloured by flow
/// regime (`<view>-regimes.png`).
#[test]
#[ignore = "requires the generated analytical regimes demo and a Vulkan adapter"]
fn analytical_regimes_demo_render() {
    use crate::ocean_planet;
    use world_terrain::OrbitalGeographyResidency;

    let output = Path::new(WORKSPACE_ROOT).join(".igor-cache/analytical-regimes-demo");
    let views = fs::read_to_string(output.join("views.txt")).expect("run landscape_regimes_demo first");
    let only = std::env::var("REGIME_VIEWS").ok();
    let time = std::env::var("REGIME_TIME_S").ok().map_or(0.0, |t| t.parse::<f64>().unwrap());
    for line in views.lines() {
        let mut words = line.split_whitespace().map(str::to_owned);
        let name = words.next().unwrap();
        if only.as_ref().is_some_and(|only| !only.split(',').any(|v| v == name)) {
            continue;
        }
        let args = [
            "geography", "--seed", "42", "--terrain-deformation", "revised", "--hydrology", "off",
            "--landscape-window", &output.to_string_lossy(), "--view", "ground",
        ];
        let inland = std::env::var("REGIME_INLAND_WATER").ok();
        let extra = inland.iter().flat_map(|_| ["--inland-water".to_owned(), "water".to_owned()]);
        let launch = ocean_planet::Launch::parse(args.into_iter().map(str::to_owned).chain(words).chain(extra)).unwrap();
        let (mut app, target) = new_planet_app(launch);
        if inland.as_deref() == Some("regimes") {
            app.insert_resource(world_water::InlandWaterPoints { enabled: true, regimes: true });
        }
        let start = std::time::Instant::now();
        let mut frames = 0;
        loop {
            render_frame(&mut app);
            frames += 1;
            let state = app.world().resource::<OrbitalGeographyResidency>();
            if state.ready && frames >= 4 {
                println!("{name}: terrain LOD {}, {} water tiles, {:.2}s", state.finest_level, state.water_tiles, start.elapsed().as_secs_f64());
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(240), "regime scene never settled");
        }
        if time > 0.0 {
            app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(time)));
            render_frame(&mut app);
            app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
            render_frame(&mut app);
        }
        let suffix = inland.as_ref().map_or(String::new(), |mode| format!("-{mode}"));
        capture(&mut app, &target, output.join(format!("{name}{suffix}.png")));
        if let Ok(times) = std::env::var("REGIME_TIMES") {
            let mut now = time;
            for t in times.split(',').map(|t| t.parse::<f64>().unwrap()) {
                advance_time(&mut app, t - now);
                now = t;
                capture(&mut app, &target, output.join(format!("{name}{suffix}-{t}s.png")));
            }
        }
    }
}

#[test]
#[ignore = "requires the generated analytical deformation demo and a Vulkan adapter"]
fn analytical_flow_debug_render() {
    use crate::ocean_planet;
    use world_terrain::OrbitalGeographyResidency;
    let output = Path::new(WORKSPACE_ROOT).join(".igor-cache/analytical-deformation-demo");
    let launch = ocean_planet::Launch::parse([
        "geography".into(),
        "--seed".into(), "42".into(),
        "--terrain-deformation".into(), "revised".into(),
        "--hydrology".into(), "off".into(),
        "--landscape-window".into(), output.to_string_lossy().into_owned(),
        "--flow-debug".into(), "on".into(),
        "--latitude-deg".into(), "-18.379028320312".into(),
        "--longitude-deg".into(), "95.265747070312".into(),
        "--view".into(), "ground".into(),
        "--eye-height-m".into(), "1450".into(),
        "--tilt-deg".into(), "-90".into(),
        "--heading-deg".into(), "180".into(),
    ].into_iter()).unwrap();
    let (mut app, target) = new_planet_app(launch);
    let start = std::time::Instant::now();
    loop {
        render_frame(&mut app);
        let state = app.world().resource::<OrbitalGeographyResidency>();
        if state.ready && state.water_tiles > 0 { break; }
        assert!(start.elapsed() < Duration::from_secs(240), "demo terrain never settled");
    }
    let legend_visible = |app: &mut App| {
        app.world_mut().query::<(&Text, &Visibility)>().iter(app.world())
            .find(|(text, _)| text.0.starts_with("FLOW DEBUG"))
            .is_some_and(|(_, visibility)| *visibility == Visibility::Visible)
    };
    assert!(legend_visible(&mut app));
    capture(&mut app, &target, output.join("flow-debug.png"));
    press_key(&mut app, KeyCode::F5, Key::F5);
    assert!(!legend_visible(&mut app));
    press_key(&mut app, KeyCode::F5, Key::F5);
    assert!(legend_visible(&mut app));
}

#[test]
#[ignore = "requires a Vulkan adapter and writes game screenshots"]
fn geography_inspection_flight() {
    use crate::ocean_planet;
    use igor_renderer::terrain_gpu::GeologyDebugMode;
    use std::time::Instant;
    use world_terrain::OrbitalGeographyResidency;
    use world_water::OceanPlanetCamera;

    let output = std::env::var_os("OCEAN_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(WORKSPACE_ROOT).join("target/geography-inspection"));
    fs::create_dir_all(&output).unwrap();
    let seed = std::env::var("GEOGRAPHY_SEED").unwrap_or_else(|_| "42".into());
    let center = std::env::var("GEOGRAPHY_CENTER").unwrap_or_else(|_| "26.36,-108.68".into());
    let deformation = std::env::var("GEOGRAPHY_DEFORMATION").unwrap_or_else(|_| "multiscale".into());
    let (latitude, longitude) = center.split_once(',').expect("use LAT,LON");
    for mode in [GeologyDebugMode::Normal, GeologyDebugMode::Hillshade, GeologyDebugMode::Clay] {
        let launch = ocean_planet::Launch::parse(
            [
                "geography", "--seed", &seed, "--view", "orbit", "--latitude-deg", latitude,
                "--longitude-deg", longitude,
                "--terrain-deformation", &deformation,
            ]
            .map(str::to_owned)
            .into_iter(),
        )
        .unwrap();
        let planet = launch.planet.clone();
        let radius = planet.sea_level_radius_m();
        let (mut app, target) = new_planet_app(launch);
        let label = mode.label();
        let path = |name: &str| output.join(format!("{label}-{name}.png"));
        let altitude = |app: &mut App| {
            let eye = app
                .world_mut()
                .query::<&OceanPlanetCamera>()
                .single(app.world())
                .unwrap()
                .0;
            let point = igor_renderer::planet_generation::PlanetPoint::from_cartesian(
                igor_renderer::glam::DVec3::from_array(eye.to_array()),
            )
            .unwrap();
            let surface = planet.sample_terrain(point, 2.6).surface;
            let ground = if surface.marine {
                surface.bed_elevation_m.max(0.0)
            } else {
                surface.bed_elevation_m
            };
            eye.length() - radius - ground
        };
        // Every frame after selection draws the inspection mode, with no
        // fallback to production materials while tiles stream.
        let frame = |app: &mut App| {
            render_frame(app);
            let residency = app.world().resource::<OrbitalGeographyResidency>();
            assert!(residency.leaves <= 1_200, "{} leaves", residency.leaves);
            assert!(residency.drawn > 0, "no terrain drawn");
            assert_eq!(residency.drawn_mode, mode, "{label} was not drawn");
        };
        let settle = |app: &mut App, name: &str| {
            let start = Instant::now();
            let mut frames = 0;
            while !app.world().resource::<OrbitalGeographyResidency>().ready || frames < 3 {
                assert!(start.elapsed() < Duration::from_secs(120), "{name} never settled");
                frame(app);
                frames += 1;
            }
            let residency = app.world().resource::<OrbitalGeographyResidency>();
            let (leaves, drawn, finest) =
                (residency.leaves, residency.drawn, residency.finest_level);
            println!(
                "geography-inspection,{label},{name},settled,altitude={:.1},leaves={leaves},drawn={drawn},finest={finest}",
                altitude(app)
            );
        };
        let hold = |app: &mut App, keys: &[KeyCode], pressed: bool| {
            let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            for &key in keys {
                if pressed {
                    input.press(key);
                } else {
                    input.release(key);
                }
            }
        };
        let fly = |app: &mut App, keys: &[KeyCode], frames: usize| {
            hold(app, keys, true);
            for _ in 0..frames {
                frame(app);
            }
            hold(app, keys, false);
        };

        // Select the mode from normal rendering at orbit.
        let start = Instant::now();
        while !app.world().resource::<OrbitalGeographyResidency>().ready {
            assert!(start.elapsed() < Duration::from_secs(120), "orbit never settled");
            render_frame(&mut app);
        }
        let presses = GeologyDebugMode::CYCLE.iter().position(|&m| m == mode).unwrap();
        for _ in 0..presses {
            press_key(&mut app, KeyCode::F4, Key::F4);
        }
        settle(&mut app, "orbit");
        capture(&mut app, &target, path("00-orbit"));
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(1.0 / 60.0)));

        // Descend without waiting for the terrain, capturing in motion.
        hold(&mut app, &[KeyCode::KeyQ], true);
        let mut milestones = vec![
            (400_000.0, "01-descent-400km"),
            (40_000.0, "02-descent-40km"),
            (4_000.0, "03-descent-4km"),
            (400.0, "04-descent-400m"),
        ];
        let mut frames = 0;
        let mut previous = f64::INFINITY;
        loop {
            frame(&mut app);
            frames += 1;
            let height = altitude(&mut app);
            if let Some(&(limit, name)) = milestones.first() {
                if height < limit {
                    let residency = app.world().resource::<OrbitalGeographyResidency>();
                    println!(
                        "geography-inspection,{label},{name},moving,altitude={height:.1},leaves={},drawn={},finest={},pending={}",
                        residency.leaves, residency.drawn, residency.finest_level, residency.pending
                    );
                    capture(&mut app, &target, path(name));
                    milestones.remove(0);
                }
            }
            if milestones.is_empty() && (previous - height).abs() < 1e-3 {
                break;
            }
            previous = height;
            assert!(frames < 3_000, "descent did not reach the ground");
        }
        hold(&mut app, &[KeyCode::KeyQ], false);

        // Ground level: look to the horizon over the ridge and fly low.
        fly(&mut app, &[KeyCode::ArrowUp], 75);
        fly(&mut app, &[KeyCode::KeyE], 90);
        settle(&mut app, "05-ground");
        capture(&mut app, &target, path("05-ground"));
        fly(&mut app, &[KeyCode::KeyW, KeyCode::ShiftLeft], 120);
        capture(&mut app, &target, path("06-ground-moving"));

        // Mountain level: a low oblique view over the ranges. Then turn the
        // light a quarter turn and lower it, which must change the shading.
        hold(&mut app, &[KeyCode::KeyE, KeyCode::ShiftLeft], true);
        while altitude(&mut app) < 2_500.0 {
            frame(&mut app);
        }
        hold(&mut app, &[KeyCode::KeyE, KeyCode::ShiftLeft], false);
        fly(&mut app, &[KeyCode::ArrowDown], 8);
        fly(&mut app, &[], 30);
        settle(&mut app, "07-mountains");
        capture(&mut app, &target, path("07-mountains"));
        if mode != GeologyDebugMode::Normal {
            let original = fs::read(path("07-mountains")).unwrap();
            for _ in 0..6 {
                press_key(&mut app, KeyCode::BracketRight, Key::Character("]".into()));
            }
            frame(&mut app);
            capture(&mut app, &target, path("08-mountains-light-45"));
            let turned = fs::read(path("08-mountains-light-45")).unwrap();
            assert!(turned != original, "turning the light did not change {label}");
            hold(&mut app, &[KeyCode::ShiftLeft], true);
            for _ in 0..3 {
                press_key(&mut app, KeyCode::BracketLeft, Key::Character("[".into()));
            }
            hold(&mut app, &[KeyCode::ShiftLeft], false);
            frame(&mut app);
            capture(&mut app, &target, path("09-mountains-light-45-low"));
            let lowered = fs::read(path("09-mountains-light-45-low")).unwrap();
            assert!(lowered != turned, "lowering the light did not change {label}");
            for _ in 0..6 {
                press_key(&mut app, KeyCode::BracketLeft, Key::Character("[".into()));
            }
            hold(&mut app, &[KeyCode::ShiftLeft], true);
            for _ in 0..3 {
                press_key(&mut app, KeyCode::BracketRight, Key::Character("]".into()));
            }
            hold(&mut app, &[KeyCode::ShiftLeft], false);
        }

        // Aerial: climb to an oblique regional view.
        hold(&mut app, &[KeyCode::KeyE, KeyCode::ShiftLeft], true);
        while altitude(&mut app) < 40_000.0 {
            frame(&mut app);
        }
        hold(&mut app, &[KeyCode::KeyE, KeyCode::ShiftLeft], false);
        settle(&mut app, "10-aerial");
        capture(&mut app, &target, path("10-aerial"));

        // F4 leaves the inspection modes for the next view in the cycle.
        if mode == GeologyDebugMode::Normal {
            continue;
        }
        let leave = GeologyDebugMode::CYCLE.len() - presses;
        for _ in 0..leave {
            press_key(&mut app, KeyCode::F4, Key::F4);
        }
        let start = Instant::now();
        while !app.world().resource::<OrbitalGeographyResidency>().ready {
            assert!(start.elapsed() < Duration::from_secs(120), "normal view never settled");
            render_frame(&mut app);
        }
        assert_eq!(
            app.world().resource::<OrbitalGeographyResidency>().drawn_mode,
            GeologyDebugMode::Normal
        );
        capture(&mut app, &target, path("11-normal"));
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
                heading_deg: None,
            },
        ),
        (
            "handoff-high",
            Pose {
                altitude_m: 1201.0,
                tilt_deg: -22.0,
                heading_deg: None,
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

/// Advance the frozen test clock by `seconds` (back for negative values is
/// not possible: Bevy time only grows, so a negative step is ignored).
fn advance_time(app: &mut App, seconds: f64) {
    if seconds > 0.0 {
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(seconds)));
        render_frame(app);
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    }
    render_frame(app);
    render_frame(app);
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
            .set(ocean_planet::planet_asset_plugin())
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
