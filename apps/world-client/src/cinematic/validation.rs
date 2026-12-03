use super::*;
use crate::tests::forest_render::{render_app_with_size, render_frame};
use bevy::{input::InputSystems, time::TimeUpdateStrategy};

#[test]
fn camera_track_and_sunset_have_continuous_endpoints() {
    let coast = Coast::palm_coast();
    let route = Route::preview(coast);
    let initial = route.sample(0.0);
    assert!((RADIUS / initial.eye.length()).asin().to_degrees() < 24.5);
    assert!(route.sample(-1.0).eye.distance(initial.eye) < 1e-8);
    let final_pose = route.sample(END);
    assert_eq!(route.sample(END + 60.0).eye, final_pose.eye);
    assert_eq!(route.sample(END + 60.0).rotation, final_pose.rotation);
    assert_eq!(route.sample(END + 60.0).sun, final_pose.sun);
    let sun_angle = |t| {
        coast
            .up
            .dot(world_terrain::sun_direction_at(route.sample(t).sun))
            .asin()
            .to_degrees()
    };
    assert!((sun_angle(120.0) - 12.5).abs() < 0.1);
    assert!((sun_angle(END) + 1.65).abs() < 0.1);
    let mut previous = initial;
    for n in 1..=(END * 40.0) as usize {
        let pose = route.sample(n as f64 / 40.0);
        assert!(pose.eye.is_finite() && pose.rotation.is_normalized());
        if n as f64 / 40.0 <= 25.0 {
            let forward = (pose.rotation * Vec3::NEG_Z).as_dvec3();
            let radial = pose.eye.normalize();
            let horizon = (RADIUS / pose.eye.length()).clamp(0.0, 1.0).acos();
            assert!(forward.dot(-radial) > horizon.sin(), "descent center ray misses planet at frame {n}");
        }
        assert!(pose.rotation.angle_between(previous.rotation) < 0.018);
        assert!(pose.sun >= previous.sun);
        previous = pose;
    }
}

#[derive(Resource, Default)]
struct KeyPress(Option<KeyCode>);

fn inject(mut input: ResMut<ButtonInput<KeyCode>>, mut command: ResMut<KeyPress>) {
    if let Some(key) = command.0.take() {
        input.press(key);
    } else {
        for key in [KeyCode::F10, KeyCode::Escape] {
            input.release(key);
        }
    }
}

#[test]
#[ignore = "Needs Vulkan, world assets, and time for a complete cinematic run"]
fn cinematic_full_sequence() {
    let fast = std::env::var("CINEMATIC_TEST_FAST").as_deref() == Ok("1");
    let width = std::env::var("CINEMATIC_TEST_WIDTH")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1440);
    let height = width * 9 / 16;
    let output = PathBuf::from(
        std::env::var_os("CINEMATIC_TEST_OUTPUT").expect("absolute capture directory"),
    );
    std::fs::create_dir_all(&output).unwrap();
    let (mut app, _) = render_app_with_size(width, height);
    install_director(&mut app, if fast { 240 } else { 40 }, Some(output.clone()));
    app.init_resource::<KeyPress>()
        .add_systems(PreUpdate, inject.after(InputSystems));
    let world = app.world_mut();
    let hud = world.spawn(Node::default()).id();
    let marker = world.spawn((GameplayOverlay, Visibility::Visible)).id();
    let window = world
        .spawn((Window::default(), CursorOptions::default(), PrimaryWindow))
        .id();
    let original = *world.query::<&WorldCamera>().single(world).unwrap();
    assert_ne!(original, WorldCamera::Free);
    // F10 arrives before the first warm-up frame and must wait for residency.
    world.resource_mut::<KeyPress>().0 = Some(KeyCode::F10);
    let wait = Instant::now();
    loop {
        render_frame(&mut app);
        let world = app.world();
        let director = world.resource::<Director>();
        assert!(director.route_error.is_none(), "{:?}", director.route_error);
        if director.stage == Stage::Playing {
            break;
        }
        if wait.elapsed().as_secs() % 8 == 1 && director.stable_frames == 1 {
            let terrain = world.resource::<TerrainResidency>();
            println!("Preflight tiles={} jobs={}", terrain.tiles, terrain.pending);
        }
        assert!(
            wait.elapsed().as_secs() < 95,
            "warm-up stalled in stage {}",
            director.stage as u8
        );
    }
    assert_eq!(app.world().resource::<Director>().elapsed, 0.0);
    if fast {
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            0.20,
        )));
    } else {
        app.insert_resource(TimeUpdateStrategy::Automatic);
        render_frame(&mut app);
    }
    let started = Instant::now();
    let mut last_second = 0;
    let mut origin_transitions = 0;
    let mut previous_origin = None;
    loop {
        render_frame(&mut app);
        let world = app.world_mut();
        let director = world.resource::<Director>();
        let stage = director.stage;
        let elapsed = director.elapsed;
        let expected = director.route.sample(elapsed);
        let camera_entity = director.gameplay.as_ref().unwrap().camera;
        assert!(
            world
                .query::<&Node>()
                .iter(world)
                .all(|node| node.display == Display::None)
        );
        assert_eq!(
            *world.get::<Visibility>(marker).unwrap(),
            Visibility::Hidden
        );
        assert!(!world.get::<CursorOptions>(window).unwrap().visible);
        assert!(matches!(
            world.get::<Window>(window).unwrap().mode,
            WindowMode::BorderlessFullscreen(_)
        ));
        let cell = *world.get::<GridCell>(camera_entity).unwrap();
        if previous_origin
            .replace(cell)
            .is_some_and(|last| last != cell)
        {
            origin_transitions += 1;
        }
        if stage == Stage::Hold {
            let actual = world
                .get::<ReferenceFrame>(world.resource::<PlanetRoot>().entity())
                .unwrap()
                .grid_position_double(&cell, world.get::<Transform>(camera_entity).unwrap());
            assert!(actual.distance(expected.eye) < 0.01);
            break;
        }
        let second = elapsed as u32;
        if second / 10 != last_second / 10 {
            println!("Cinematic validation reached {second}s");
        }
        last_second = second;
        assert!(started.elapsed().as_secs() < 180, "playback timeout");
    }
    assert!(
        origin_transitions > 10,
        "{origin_transitions} floating-origin transitions"
    );
    if !fast {
        assert!((started.elapsed().as_secs_f64() - END).abs() < 2.0);
    }
    for _ in 0..20 {
        render_frame(&mut app);
    }
    for &(_, name) in CAPTURES {
        let path = output.join(format!("{name}.png"));
        assert!(
            path.metadata().is_ok_and(|info| info.len() > 1_000),
            "{path:?}"
        );
    }
    app.world_mut().resource_mut::<KeyPress>().0 = Some(KeyCode::F10);
    render_frame(&mut app);
    let world = app.world();
    assert!(world.resource::<Director>().elapsed < 0.3);
    assert_eq!(
        world.resource::<PresentationSun>().seconds,
        Some(world.resource::<Director>().route.sample(0.0).sun)
    );
    app.world_mut().resource_mut::<KeyPress>().0 = Some(KeyCode::Escape);
    render_frame(&mut app);
    let world = app.world_mut();
    assert!(!world.resource::<PresentationView>().active);
    assert_eq!(world.resource::<PresentationSun>().seconds, None);
    assert_eq!(
        *world.query::<&WorldCamera>().single(world).unwrap(),
        original
    );
    assert_eq!(world.get::<Node>(hud).unwrap().display, Display::Flex);
    assert_eq!(
        *world.get::<Visibility>(marker).unwrap(),
        Visibility::Visible
    );
    assert!(world.get::<CursorOptions>(window).unwrap().visible);
    assert_eq!(
        world.get::<Window>(window).unwrap().mode,
        WindowMode::Windowed
    );
}
