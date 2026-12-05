//! Fixed Palm Coast sky poses at four solar times for weather-realism reviews.
//!
//! Run with `CLOUD_CASE=sky`, or through `tools/capture_sky_baseline.sh`. The
//! weather clock is held fixed, so the four times of day change the lighting
//! but not the cloud field.

use std::{collections::BTreeMap, fmt::Write as _};

use bevy::{
    asset::RenderAssetUsages,
    image::{CompressedImageFormats, ImageSampler, ImageType},
};
use world_core::planet::WATER_SURFACE_ELEVATION;

use super::*;

const DAY: f64 = 86_400.0;
/// Eye height above the local ground or sea surface for the ground poses.
const EYE_HEIGHT: f64 = 2.0;
/// The spawn looks over a 17 m dune; the beach this far seaward sees the open sea.
const SHORE_OFFSET: f64 = 2_000.0;
/// Absolute altitude above the reference sphere for the flight pose.
const FLIGHT_ALTITUDE: f64 = 2_000.0;
/// A luma change above this (sRGB, 0–1) counts a pixel as changed by clouds.
const CLOUD_LUMA_THRESHOLD: f64 = 0.03;

#[derive(Clone, Copy)]
enum Heading {
    Land,
    Sea,
    /// The game's spawn look direction.
    Spawn,
}

struct Pose {
    name: &'static str,
    heading: Heading,
    /// Degrees above the local horizontal. 90 looks straight up.
    pitch: f64,
    /// Meters from the spawn along the heading before placing the eye.
    offset: f64,
    flight: bool,
}

const POSES: [Pose; 6] = [
    Pose {
        name: "horizon-land",
        heading: Heading::Land,
        pitch: 2.0,
        offset: 0.0,
        flight: false,
    },
    Pose {
        name: "horizon-sea",
        heading: Heading::Sea,
        pitch: 2.0,
        offset: SHORE_OFFSET,
        flight: false,
    },
    Pose {
        name: "up-45",
        heading: Heading::Sea,
        pitch: 45.0,
        offset: 0.0,
        flight: false,
    },
    Pose {
        name: "zenith",
        heading: Heading::Sea,
        pitch: 90.0,
        offset: 0.0,
        flight: false,
    },
    // The game's spawn view, raised to put the mid sky in frame: the view in
    // which instance clipping (square notches in clouds) was first seen.
    Pose {
        name: "spawn-mid",
        heading: Heading::Spawn,
        pitch: 15.0,
        offset: 0.0,
        flight: false,
    },
    Pose {
        name: "altitude-2km",
        heading: Heading::Sea,
        pitch: -5.0,
        offset: 0.0,
        flight: true,
    },
];

struct SolarTimes {
    noon: f64,
    noon_elevation: f64,
    times: [(&'static str, f64, f64); 4],
}

pub(super) fn capture_sky(app: &mut App, target: &Handle<Image>, output: &Path) {
    let up = terrain_aligned_direction(PALM_COAST_REGION.spawn.direction);
    let toward_look = terrain_aligned_direction(PALM_COAST_REGION.spawn.look_at);
    let north = (toward_look - up * toward_look.dot(up)).normalize();
    let east = up.cross(north);

    let (land, sea) = coastal_headings(app.world().resource::<SurfaceHeights>(), up, north, east);
    let solar = solar_times(up);
    let mut info = String::new();
    writeln!(info, "spawn_up\t{up:?}").unwrap();
    let heights = app.world().resource::<SurfaceHeights>();
    for (name, (azimuth, ocean)) in [("land", land), ("sea", sea)] {
        writeln!(
            info,
            "heading_{name}\t{azimuth:.1} deg from spawn look direction\tocean fraction within 30 km {ocean:.2}"
        )
        .unwrap();
        let direction = heading(north, east, azimuth);
        let profile: Vec<String> = [0.0, 1.0, 2.0, 5.0, 10.0, 15.0, 20.0, 30.0]
            .iter()
            .map(|km| {
                let point = (up + direction * (km * 1000.0 / RADIUS)).normalize();
                format!(
                    "{km} km {:.1} m{}",
                    heights.sample(point).unwrap_or(f64::NAN),
                    if heights.ocean_near_direction(point) {
                        " ocean"
                    } else {
                        ""
                    }
                )
            })
            .collect();
        writeln!(info, "profile_{name}\t{}", profile.join(", ")).unwrap();
    }
    writeln!(
        info,
        "water_surface_elevation\t{WATER_SURFACE_ELEVATION:.1} m"
    )
    .unwrap();
    writeln!(
        info,
        "solar_noon_elevation\t{:.1} deg",
        solar.noon_elevation
    )
    .unwrap();
    for (name, seconds, elevation) in solar.times {
        writeln!(
            info,
            "time_{name}\tclock {seconds:.0} s\tlocal solar {}\televation {elevation:.1} deg",
            local_solar_label(seconds, solar.noon)
        )
        .unwrap();
    }
    print!("{info}");
    fs::write(output.join("poses.txt"), &info).unwrap();
    assert!(sea.1 > 0.25, "no sea heading found near the spawn: {sea:?}");
    assert!(
        land.1 < 0.05,
        "no land heading found near the spawn: {land:?}"
    );

    let case_filter = std::env::var("CLOUD_SKY_CASE").ok();
    let mut timings = String::from("pose\ttime\tpass\tmedian_ms\n");
    let mut coverage = String::from("pose\ttime\tcloud_pixel_fraction\tmean_abs_luma_diff\n");
    // Terrain and the palm grove stream asynchronously. Let both ground
    // positions settle first so every capture sees the same scene.
    for pose in &POSES[..2] {
        let azimuth = match pose.heading {
            Heading::Land => land.0,
            Heading::Sea => sea.0,
            Heading::Spawn => 0.0,
        };
        place_camera(app.world_mut(), up, north, east, azimuth, pose);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(8) {
            render_frame(app);
        }
    }
    let mut first = true;
    for (time, seconds, _) in solar.times {
        app.world_mut()
            .insert_resource(world_terrain::PresentationSun {
                seconds: Some(seconds),
            });
        for pose in &POSES {
            let label = format!("{}-{time}", pose.name);
            if case_filter
                .as_ref()
                .is_some_and(|filter| !filter.split(',').any(|part| label.contains(part)))
            {
                continue;
            }
            let azimuth = match pose.heading {
                Heading::Land => land.0,
                Heading::Sea => sea.0,
                Heading::Spawn => 0.0,
            };
            place_camera(app.world_mut(), up, north, east, azimuth, pose);
            for _ in 0..65 {
                render_frame(app);
            }
            if first {
                wait_for_cloud_pipelines(app);
                first = false;
            }
            for (path, median) in measure(app) {
                println!("sky {label} {path} {median:.3} ms");
                writeln!(timings, "{}\t{time}\t{path}\t{median:.3}", pose.name).unwrap();
            }
            let clouds = output.join(format!("{label}.png"));
            capture(app, target, clouds.clone());

            // F6 cycles volumetric → legacy → clear → volumetric.
            toggle_renderer(app);
            toggle_renderer(app);
            for _ in 0..12 {
                render_frame(app);
            }
            let clear = output.join(format!("{label}-clear.png"));
            capture(app, target, clear.clone());
            toggle_renderer(app);

            let (fraction, mean) = cloud_difference(&clouds, &clear);
            println!(
                "sky {label} cloud pixels {:.1} % mean luma diff {mean:.4}",
                fraction * 100.0
            );
            writeln!(coverage, "{}\t{time}\t{fraction:.4}\t{mean:.4}", pose.name).unwrap();
        }
    }
    fs::write(output.join("timings.tsv"), timings).unwrap();
    fs::write(output.join("coverage.tsv"), coverage).unwrap();
}

/// Median GPU time of each pass over 24 frames, plus the CPU-side render and wait.
fn measure(app: &mut App) -> BTreeMap<String, f64> {
    for _ in 0..10 {
        render_frame(app);
    }
    let mut last: BTreeMap<String, Instant> = app
        .world()
        .resource::<DiagnosticsStore>()
        .iter()
        .filter_map(|d| {
            d.measurement()
                .map(|m| (d.path().as_str().to_owned(), m.time))
        })
        .collect();
    let mut samples: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for _ in 0..24 {
        let start = Instant::now();
        render_frame(app);
        samples
            .entry("render_plus_wait".to_owned())
            .or_default()
            .push(start.elapsed().as_secs_f64() * 1000.0);
        for diagnostic in app.world().resource::<DiagnosticsStore>().iter() {
            let path = diagnostic.path().as_str();
            let Some(measurement) = diagnostic.measurement() else {
                continue;
            };
            if !path.ends_with("elapsed_gpu") {
                continue;
            }
            if last.insert(path.to_owned(), measurement.time) == Some(measurement.time) {
                continue;
            }
            samples
                .entry(path.to_owned())
                .or_default()
                .push(measurement.value);
        }
    }
    samples
        .into_iter()
        .map(|(path, mut values)| {
            values.sort_by(f64::total_cmp);
            (path, values[values.len() / 2])
        })
        .collect()
}

/// Azimuths, in degrees from the spawn look direction, of the most inland and
/// most seaward 20° sectors, each with its ocean fraction along 30 km.
fn coastal_headings(
    heights: &SurfaceHeights,
    up: DVec3,
    north: DVec3,
    east: DVec3,
) -> ((f64, f64), (f64, f64)) {
    let ocean: Vec<f64> = (0..72)
        .map(|step| {
            let azimuth = f64::from(step) * 5.0;
            let direction = heading(north, east, azimuth);
            let hits = (1..=60)
                .filter(|&k| {
                    let point = (up + direction * (f64::from(k) * 500.0 / RADIUS)).normalize();
                    heights.ocean_near_direction(point)
                })
                .count();
            hits as f64 / 60.0
        })
        .collect();
    let sector = |step: usize| (0..5).map(|k| ocean[(step + 70 + k) % 72]).sum::<f64>() / 5.0;
    let pick = |better: fn(f64, f64) -> bool| {
        (0..72).fold((0usize, sector(0)), |best, step| {
            let value = sector(step);
            if better(value, best.1) {
                (step, value)
            } else {
                best
            }
        })
    };
    let (land, land_ocean) = pick(|a, b| a < b);
    let (sea, sea_ocean) = pick(|a, b| a > b);
    (
        (land as f64 * 5.0, land_ocean),
        (sea as f64 * 5.0, sea_ocean),
    )
}

fn heading(north: DVec3, east: DVec3, degrees: f64) -> DVec3 {
    let (sin, cos) = degrees.to_radians().sin_cos();
    north * cos + east * sin
}

fn place_camera(
    world: &mut World,
    up: DVec3,
    north: DVec3,
    east: DVec3,
    azimuth: f64,
    pose: &Pose,
) {
    let direction = heading(north, east, azimuth);
    let up = (up + direction * (pose.offset / RADIUS)).normalize();
    let horizontal = (direction - up * direction.dot(up)).normalize();
    let (sin, cos) = pose.pitch.to_radians().sin_cos();
    let forward = horizontal * cos + up * sin;
    let screen_up = if pose.pitch >= 89.9 { horizontal } else { up };
    let height = if pose.flight {
        FLIGHT_ALTITUDE
    } else {
        let ground = world.resource::<SurfaceHeights>().sample(up).unwrap();
        ground.max(WATER_SURFACE_ELEVATION) + EYE_HEIGHT
    };
    let root = world.resource::<PlanetRoot>().entity();
    let (cell, translation) = world
        .get::<ReferenceFrame>(root)
        .unwrap()
        .translation_to_grid(up * (RADIUS + height));
    let mut cameras = world.query::<(GridTransform, &mut WorldCamera, &mut Projection)>();
    let (mut camera, mut mode, mut projection) = cameras.single_mut(world).unwrap();
    *camera.cell = cell;
    *camera.transform =
        Transform::from_translation(translation).looking_to(forward.as_vec3(), screen_up.as_vec3());
    *mode = WorldCamera::Map;
    let Projection::Perspective(projection) = &mut *projection else {
        panic!("expected a perspective camera");
    };
    projection.near = (height * 0.0005).max(0.05) as f32;
}

/// Morning (rising through 15°), noon (maximum), afternoon (falling through
/// 40°, or 60 % of the noon elevation if lower) and evening (falling through 8°).
fn solar_times(up: DVec3) -> SolarTimes {
    let elevation = |seconds: f64| {
        up.dot(world_terrain::sun_direction_at(seconds))
            .asin()
            .to_degrees()
    };
    let mut noon = (0..1440)
        .map(|minute| f64::from(minute) * 60.0)
        .max_by(|&a, &b| elevation(a).total_cmp(&elevation(b)))
        .unwrap();
    if noon < DAY * 0.5 {
        noon += DAY;
    }
    let (mut lo, mut hi) = (noon - 120.0, noon + 120.0);
    for _ in 0..60 {
        let a = lo + (hi - lo) / 3.0;
        let b = hi - (hi - lo) / 3.0;
        if elevation(a) < elevation(b) {
            lo = a
        } else {
            hi = b
        }
    }
    noon = (lo + hi) * 0.5;
    let noon_elevation = elevation(noon);
    assert!(
        noon_elevation > 20.0,
        "the sun stays low at Palm Coast: {noon_elevation:.1}°"
    );

    let crossing = |target: f64, step: f64| {
        let mut far = noon;
        while elevation(far) >= target {
            far += step;
            assert!(
                (far - noon).abs() < DAY * 0.5,
                "sun never reaches {target}°"
            );
        }
        let (mut above, mut below) = (far - step, far);
        for _ in 0..40 {
            let mid = (above + below) * 0.5;
            if elevation(mid) >= target {
                above = mid
            } else {
                below = mid
            }
        }
        (above + below) * 0.5
    };
    let afternoon = 40.0f64.min(noon_elevation * 0.6);
    let times = [
        ("morning", crossing(15.0, -60.0)),
        ("noon", noon),
        ("afternoon", crossing(afternoon, 60.0)),
        ("evening", crossing(8.0, 60.0)),
    ]
    .map(|(name, seconds)| (name, seconds, elevation(seconds)));
    SolarTimes {
        noon,
        noon_elevation,
        times,
    }
}

fn local_solar_label(seconds: f64, noon: f64) -> String {
    let minutes = (12.0 * 60.0 + (seconds - noon) / 60.0).round() as i64;
    format!(
        "{:02}:{:02}",
        minutes.div_euclid(60),
        minutes.rem_euclid(60)
    )
}

/// Fraction of pixels whose luma the clouds changed, and the mean luma change.
fn cloud_difference(clouds: &Path, clear: &Path) -> (f64, f64) {
    let load = |path: &Path| {
        Image::from_buffer(
            &fs::read(path).unwrap(),
            ImageType::Extension("png"),
            CompressedImageFormats::NONE,
            true,
            ImageSampler::Default,
            RenderAssetUsages::MAIN_WORLD,
        )
        .unwrap()
        .data
        .unwrap()
    };
    let (a, b) = (load(clouds), load(clear));
    assert_eq!(a.len(), b.len());
    let luma = |p: &[u8]| {
        (0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2])) / 255.0
    };
    let (mut changed, mut total, mut sum) = (0usize, 0usize, 0.0);
    for (x, y) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
        let diff = (luma(x) - luma(y)).abs();
        changed += usize::from(diff > CLOUD_LUMA_THRESHOLD);
        sum += diff;
        total += 1;
    }
    (changed as f64 / total as f64, sum / total as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_solar_label_wraps_around_noon() {
        assert_eq!(local_solar_label(1_000.0, 1_000.0), "12:00");
        assert_eq!(local_solar_label(1_000.0 - 3.5 * 3600.0, 1_000.0), "08:30");
    }
}
