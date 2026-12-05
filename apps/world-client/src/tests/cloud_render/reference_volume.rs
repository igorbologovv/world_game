use std::io::Read;

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    Les,
    Disney,
    Parametric,
}

pub(super) fn capture_cloud(
    app: &mut App,
    target: &Handle<Image>,
    output: &Path,
    case: Option<&str>,
    source: Source,
) {
    let disney = source == Source::Disney;
    let parametric = source == Source::Parametric;
    let comparison = (disney || parametric) && std::env::var("CLOUD_COMPARE").as_deref() == Ok("1");
    let (size, altitude, peak, path) = if parametric {
        // These are photographic framing defaults. Runtime generation has
        // its own conservative box and the camera never affects that box.
        let (width, height) = match std::env::var("IGOR_CLOUD_STYLE").as_deref() {
            Ok("humilis") => (2850.0, 870.0),
            Ok("congestus") => (3750.0, 3200.0),
            Ok("dissipating") => (3400.0, 1500.0),
            _ => (3200.0, 1860.0),
        };
        let scalar = |name, default: f64, min, max| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| v.is_finite())
                .unwrap_or(default)
                .clamp(min, max)
        };
        let width = scalar("IGOR_CLOUD_PARAM_WIDTH", width, 500.0, 9000.0);
        let height = scalar("IGOR_CLOUD_PARAM_HEIGHT", height, 200.0, 7500.0);
        let base = scalar("IGOR_CLOUD_PARAM_BASE", 1250.0, 200.0, 8000.0);
        let size = DVec3::new(1.05 * width, 1.05 * width, 0.94 * height);
        (size, base, size * 0.5, None)
    } else {
        let path = if disney {
            let directory = std::env::var_os("IGOR_CLOUD_DISNEY_DIR").map_or_else(
                || PathBuf::from("target/colibri-disney/volumes"),
                PathBuf::from,
            );
            let lod = std::env::var("IGOR_CLOUD_DISNEY_LOD").unwrap_or_else(|_| "quarter".into());
            directory.join(format!("{lod}.volume"))
        } else {
            std::env::var_os("IGOR_CLOUD_LES_PATH").map_or_else(
                || PathBuf::from("target/colibri-les/cloud.les"),
                PathBuf::from,
            )
        };
        let mut header = [0; 48];
        fs::File::open(&path)
            .unwrap()
            .read_exact(&mut header)
            .unwrap();
        assert_eq!(&header[..8], if disney { b"COLDIS01" } else { b"COLLES01" });
        let read = |offset| {
            f64::from(f32::from_le_bytes(
                header[offset..offset + 4].try_into().unwrap(),
            ))
        };
        (
            DVec3::new(read(20), read(24), read(28)),
            read(32),
            DVec3::new(read(36), read(40), read(44)),
            Some(path),
        )
    };
    let (size, altitude) = if comparison {
        // Common camera rig for both modes, in meters.
        (DVec3::new(3333.0, 4100.0, 2267.0), 1100.0)
    } else {
        (size, altitude)
    };

    let spawn = terrain_aligned_direction(PALM_COAST_REGION.spawn.direction);
    let target_direction = terrain_aligned_direction(PALM_COAST_REGION.spawn.look_at);
    let forward = (target_direction - spawn * target_direction.dot(spawn)).normalize();
    let distance = if disney || parametric {
        3_300.0
    } else {
        1_400.0
    };
    let up = (spawn + forward * (distance / RADIUS)).normalize();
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
    let flyby = if parametric && !comparison {
        size.x * 0.67
    } else if disney || comparison {
        size.x * 0.53
    } else {
        diameter * 0.65
    };
    let mut eyes = vec![
        ("01-ground", spawn * (RADIUS + ground + 2.0), daylight),
        (
            "02-side",
            center - (forward * 1.30 + right * 0.35 - up * 0.08) * diameter,
            daylight,
        ),
        (
            "03-above",
            center
                + (up
                    * (if parametric && !comparison {
                        1.42
                    } else {
                        1.20
                    })
                    + forward * 0.25)
                    * diameter,
            daylight,
        ),
        (
            "04-flyby",
            center
                + right * flyby
                + up * (if parametric && !comparison {
                    0.24
                } else {
                    0.08
                } * diameter),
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
    let matched =
        (disney && !comparison).then(|| reference_pose(path.as_deref().unwrap(), origin, basis));
    if parametric || comparison {
        eyes.retain(|(name, _, _)| *name != "05-inside");
    }
    if let Some(pose) = &matched {
        eyes.push(("09-orbit", up * (RADIUS + 200_000.0), daylight));
        let elevation = pose.sun.dot(up).asin().to_degrees();
        eyes.push(("10-mitsuba-match", pose.eye, sunset_angle_at(up, elevation)));
    }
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
        let matched_pose = matched.as_ref().filter(|_| name == "10-mitsuba-match");
        let (aim, hint, fov) = match name {
            "03-above" => (center, forward, 54.0),
            "05-inside" => (eye + forward * 100.0, up, 54.0),
            "09-orbit" => (center, forward, 18.0),
            "10-mitsuba-match" => {
                let pose = matched_pose.unwrap();
                (pose.target, pose.up, pose.fov)
            }
            _ => (center, up, 54.0),
        };
        app.world_mut()
            .insert_resource(world_terrain::PresentationSun {
                seconds: Some(seconds),
            });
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
        if let Some(pose) = matched_pose {
            render_frame(app);
            let world = app.world_mut();
            let mut suns = world.query::<(&bevy::light::SunDisk, &mut Transform)>();
            let (_, mut sun) = suns
                .iter_mut(world)
                .find(|(disk, _)| disk.intensity > 0.0)
                .unwrap();
            sun.rotation = Transform::IDENTITY
                .looking_to(-pose.sun.as_vec3(), Vec3::Y)
                .rotation;
        }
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
        assert!(
            !frames.is_empty(),
            "Isolated cloud GPU march timestamp missing"
        );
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
            to_local
                * matched_pose.map_or_else(|| world_terrain::sun_direction_at(seconds), |p| p.sun),
        ] {
            poses.push_str(&format!(",{:.8},{:.8},{:.8}", vector.x, vector.y, vector.z));
        }
        poses.push_str(&format!(",{fov}\n"));
    }
    assert!(poses.lines().count() > 1, "No pose matches CLOUD_CASE");
    fs::write(output.join("poses.csv"), poses).unwrap();
}

struct MatchedPose {
    eye: DVec3,
    target: DVec3,
    up: DVec3,
    sun: DVec3,
    fov: f32,
}

fn reference_pose(path: &Path, origin: DVec3, basis: bevy::math::DMat3) -> MatchedPose {
    let path = path.with_extension("pose.csv");
    let csv =
        fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let values: Vec<f64> = csv
        .lines()
        .nth(1)
        .unwrap()
        .split(',')
        .skip(1)
        .map(|column| column.parse().unwrap())
        .collect();
    assert_eq!(values.len(), 13);
    let direction = |offset| basis * DVec3::from_slice(&values[offset..offset + 3]);
    MatchedPose {
        eye: origin + direction(0),
        target: origin + direction(3),
        up: direction(6),
        sun: direction(9),
        fov: values[12] as f32,
    }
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
