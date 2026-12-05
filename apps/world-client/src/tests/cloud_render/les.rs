use std::io::Read;

use super::*;

pub(super) fn capture_cloud(
    app: &mut App,
    target: &Handle<Image>,
    output: &Path,
    case: Option<&str>,
) {
    let path = std::env::var_os("IGOR_CLOUD_LES_PATH").map_or_else(
        || PathBuf::from("target/colibri-les/cloud.les"),
        PathBuf::from,
    );
    let mut header = [0; 48];
    fs::File::open(path)
        .unwrap()
        .read_exact(&mut header)
        .unwrap();
    assert_eq!(&header[..8], b"COLLES01");
    let read = |offset| {
        f64::from(f32::from_le_bytes(
            header[offset..offset + 4].try_into().unwrap(),
        ))
    };
    let size = DVec3::new(read(20), read(24), read(28));
    let altitude = read(32);
    let peak = DVec3::new(read(36), read(40), read(44));

    let spawn = terrain_aligned_direction(PALM_COAST_REGION.spawn.direction);
    let target_direction = terrain_aligned_direction(PALM_COAST_REGION.spawn.look_at);
    let forward = (target_direction - spawn * target_direction.dot(spawn)).normalize();
    let up = (spawn + forward * (1_400.0 / RADIUS)).normalize();
    let forward = (forward - up * forward.dot(up)).normalize();
    let right = forward.cross(up);
    let basis = bevy::math::DMat3::from_cols(right, forward, up);
    let origin = up * (RADIUS + altitude) - basis * DVec3::new(0.5 * size.x, 0.5 * size.y, 0.0);
    let midpoint = size * 0.5;
    let center = origin + basis * midpoint;
    let diameter = size.max_element();
    let ground = app
        .world()
        .resource::<SurfaceHeights>()
        .sample(spawn)
        .unwrap();
    let daylight = sunset_angle_at(up, 40.0);
    let backlight = sunset_angle_at(up, 14.0);
    let sunset = sunset_angle_at(up, 3.0);
    let sun = world_terrain::sun_direction_at(daylight);
    let eyes = [
        ("01-ground", spawn * (RADIUS + ground + 2.0), daylight),
        (
            "02-side",
            center - (forward * 1.30 + right * 0.35 - up * 0.08) * diameter,
            daylight,
        ),
        (
            "03-above",
            center + (up * 1.20 + forward * 0.25) * diameter,
            daylight,
        ),
        (
            "04-flyby",
            center + (right * 0.65 + up * 0.08) * diameter,
            daylight,
        ),
        ("05-inside", origin + basis * peak, daylight),
        (
            "06-direct",
            center + (sun * 1.40 + right * 0.22) * diameter,
            daylight,
        ),
        (
            "07-backlit",
            center - (world_terrain::sun_direction_at(backlight) * 1.55 - right * 0.14) * diameter,
            backlight,
        ),
        (
            "08-sunset",
            center - (world_terrain::sun_direction_at(sunset) * 1.65 - right * 0.29) * diameter,
            sunset,
        ),
    ];
    let mut poses = String::from(
        "pose,eye_x,eye_y,eye_z,target_x,target_y,target_z,up_x,up_y,up_z,sun_x,sun_y,sun_z,fov_y_deg\n",
    );
    for (name, eye, seconds) in eyes {
        if case.is_some_and(|case| {
            !case
                .split(',')
                .any(|part| name == part || &name[3..] == part)
        }) {
            continue;
        }
        let aim = if name == "05-inside" {
            eye + forward * 100.0
        } else {
            center
        };
        app.world_mut()
            .insert_resource(world_terrain::PresentationSun {
                seconds: Some(seconds),
            });
        let fov = 54.0_f32;
        let hint = if name == "03-above" { forward } else { up };
        if name == "04-flyby" {
            // Fly parallel to the cloud edge before settling at the timed pose.
            for step in (1..=16).rev() {
                let moving = eye - forward * (f64::from(step) * diameter * 0.045);
                place_camera(app.world_mut(), moving, aim, hint, fov);
                render_frame(app);
                if step == 8 {
                    capture(app, target, output.join("04-flyby-in-motion.png"));
                }
            }
        }
        place_camera(app.world_mut(), eye, aim, hint, fov);
        for _ in 0..36 {
            render_frame(app);
        }
        wait_for_cloud_pipelines(app);
        let mut frames = Vec::new();
        let mut last = None;
        for _ in 0..20 {
            render_frame(app);
            let current = app
                .world()
                .resource::<DiagnosticsStore>()
                .iter()
                .find(|diagnostic| {
                    diagnostic
                        .path()
                        .as_str()
                        .ends_with("/cloud_ray_march/elapsed_gpu")
                })
                .and_then(|diagnostic| diagnostic.measurement());
            if let Some(sample) = current.filter(|sample| Some(sample.time) != last) {
                last = Some(sample.time);
                frames.push(sample.value);
            }
        }
        assert!(!frames.is_empty(), "LES GPU march timestamp missing");
        frames.sort_by(f64::total_cmp);
        println!(
            "{name} cloud_ray_march median {:.3} ms ({} timestamps)",
            frames[frames.len() / 2],
            frames.len()
        );
        capture(app, target, output.join(format!("{name}.png")));
        poses.push_str(name);
        let to_local = basis.transpose();
        for vector in [
            to_local * (eye - origin),
            to_local * (aim - origin),
            to_local * hint,
            to_local * world_terrain::sun_direction_at(seconds),
        ] {
            poses.push_str(&format!(",{:.8},{:.8},{:.8}", vector.x, vector.y, vector.z));
        }
        poses.push_str(&format!(",{fov}\n"));
    }
    fs::write(output.join("poses.csv"), poses).unwrap();
}

fn place_camera(world: &mut World, eye: DVec3, aim: DVec3, up: DVec3, fov: f32) {
    let root = world.resource::<PlanetRoot>().entity();
    let (cell, translation) = world
        .get::<ReferenceFrame>(root)
        .unwrap()
        .translation_to_grid(eye);
    let mut cameras = world.query::<(GridTransform, &mut WorldCamera, &mut Projection)>();
    let (mut camera, mut mode, mut projection) = cameras.single_mut(world).unwrap();
    *camera.cell = cell;
    *camera.transform =
        Transform::from_translation(translation).looking_to((aim - eye).as_vec3(), up.as_vec3());
    *mode = WorldCamera::Map;
    let Projection::Perspective(projection) = &mut *projection else {
        panic!("expected a perspective camera");
    };
    projection.near = 0.1;
    projection.fov = fov.to_radians();
}
