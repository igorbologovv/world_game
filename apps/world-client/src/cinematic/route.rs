use bevy::{math::DVec3, prelude::*};
use world_core::{SurfaceHeights, coordinates::terrain_aligned_direction, planet::RADIUS};
use world_regions::PALM_COAST_REGION;
use world_terrain::sun_direction_at;
use world_vegetation::TreeClearance;

pub(super) const CHAPTERS: [(f64, &str); 7] = [
    (0.0, "planet"),
    (25.0, "coast"),
    (50.0, "forest-entry"),
    (70.0, "living-forest"),
    (100.0, "ocean"),
    (120.0, "sunset"),
    (145.0, "hold"),
];
pub(super) const END: f64 = CHAPTERS[6].0;
const APPROACH_END: f64 = CHAPTERS[1].0;
const HORIZON: f64 = 86_400.0;
const TREE_MARGIN: f32 = 0.65;

#[derive(Clone, Copy)]
pub(super) struct Coast {
    pub up: DVec3,
    along: DVec3,
    offshore: DVec3,
}

impl Coast {
    pub(super) fn palm_coast() -> Self {
        let start = terrain_aligned_direction(PALM_COAST_REGION.spawn.direction);
        let direction = terrain_aligned_direction(PALM_COAST_REGION.spawn.look_at);
        let sea = (direction - start * direction.dot(start)).normalize();
        let along = start.cross(sea);
        let up = (start * RADIUS - along * 500.0 + sea * 2630.0).normalize();
        let offshore = (sea - up * up.dot(sea)).normalize();
        Self {
            up,
            offshore,
            along: up.cross(offshore),
        }
    }

    pub(super) fn direction(self, x: f64, z: f64) -> DVec3 {
        (self.up * RADIUS + self.along * x + self.offshore * z).normalize()
    }

    pub(super) fn forest_center(self) -> DVec3 {
        self.direction(-215.0, -350.0)
    }
}

#[derive(Clone, Copy)]
struct Key {
    seconds: f64,
    x: f64,
    z: f64,
    height: f64,
    yaw: f64,
    pitch: f64,
    ground: bool,
}

const fn key(seconds: f64, x: f64, z: f64, height: f64, yaw: f64, pitch: f64) -> Key {
    Key {
        seconds,
        x,
        z,
        height,
        yaw,
        pitch,
        ground: false,
    }
}

const fn walk(seconds: f64, x: f64, z: f64, yaw: f64, pitch: f64) -> Key {
    Key {
        ground: true,
        ..key(seconds, x, z, 2.1, yaw, pitch)
    }
}

// x is along the shoreline survey axis, z is offshore, and height is in meters.
// Yaw 0 looks along +x, 90 out to sea, and -90 inland. Pitch is positive upward.
const LOCAL: &[Key] = &[
    key(25.0, -560.0, 100.0, 75.0, 31.0, -12.0),
    key(34.0, -330.0, 30.0, 44.0, 9.0, -9.0),
    key(42.0, -199.0, -66.0, 34.0, -21.0, -7.0),
    key(50.0, -154.0, -160.0, 29.0, -77.0, -6.0),
    key(56.0, -181.0, -252.0, 26.0, -88.0, -9.0),
    key(61.0, -216.0, -320.0, 23.0, -92.0, -10.0),
    key(66.0, -230.0, -348.0, 15.0, -87.0, -6.0),
    walk(70.0, -236.0, -355.0, -62.0, -3.0),
    walk(76.0, -229.0, -365.0, -47.0, -3.0),
    walk(82.0, -222.0, -368.0, -12.0, 2.0),
    walk(87.0, -215.0, -369.0, 12.0, 3.0),
    walk(92.0, -206.0, -366.0, 29.0, -2.0),
    walk(97.0, -200.0, -360.0, 57.0, 0.0),
    key(101.0, -173.0, -323.0, 24.0, 45.0, -6.0),
    key(105.5, 37.0, -124.0, 33.0, 51.0, -9.0),
    key(109.0, 153.0, 64.0, 14.0, 80.0, -10.0),
    key(112.0, 219.0, 122.0, 4.8, 113.0, -7.0),
    key(119.0, 219.0, 122.0, 4.8, 113.0, -7.0),
    key(122.0, 210.0, 110.0, 10.0, 109.0, -6.0),
    key(128.0, 55.0, -58.0, 43.0, 65.0, -6.0),
    key(135.0, -225.0, -305.0, 74.0, 20.0, -3.0),
    key(END, -225.0, -305.0, 74.0, 20.0, -3.0),
];

#[derive(Clone, Copy, Debug)]
pub(super) struct Pose {
    pub eye: DVec3,
    pub rotation: Quat,
    pub sun: f64,
}

#[derive(Clone)]
pub(super) struct Route {
    coast: Coast,
    keys: Vec<Key>,
    daylight: [f64; 4],
}

impl Route {
    pub(super) fn preview(coast: Coast) -> Self {
        let descending = |degrees: f64| {
            let target = degrees.to_radians().sin();
            let altitude = |time| coast.up.dot(sun_direction_at(time)) - target;
            let (mut lo, mut hi) = (0..288)
                .map(|n| n as f64 * HORIZON / 288.0)
                .map(|time| (time, time + HORIZON / 288.0))
                .find(|&(lo, hi)| altitude(lo) >= 0.0 && altitude(hi) <= 0.0)
                .expect("Palm Coast has a daily sunset");
            for _ in 0..28 {
                let mid = 0.5 * (lo + hi);
                if altitude(mid) > 0.0 {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            0.5 * (lo + hi)
        };
        let mut daylight = [52.0, 33.0, 12.5, -1.65].map(descending);
        for n in 1..daylight.len() {
            while daylight[n] < daylight[n - 1] {
                daylight[n] += HORIZON;
            }
        }
        let sun = sun_direction_at(daylight[3]);
        let sunset_yaw = sun
            .dot(coast.offshore)
            .atan2(sun.dot(coast.along))
            .to_degrees();
        let mut keys = LOCAL.to_vec();
        for key in &mut keys {
            let t = smooth(((key.seconds - 122.0) / 13.0).clamp(0.0, 1.0));
            let heading = (sunset_yaw - key.yaw + 180.0).rem_euclid(360.0) - 180.0;
            key.yaw += heading * t;
        }
        Self {
            coast,
            keys,
            daylight,
        }
    }

    pub(super) fn make_safe(
        &mut self,
        heights: &SurfaceHeights,
        trees: &[TreeClearance],
    ) -> Result<(), String> {
        let original = self.keys.clone();
        let mut first_failure = None;
        // Look for a natural gap around the planned walk, without moving any trees.
        for ring in 0_i32..=13 {
            for dx in -ring..=ring {
                for dz in -ring..=ring {
                    if dx.abs().max(dz.abs()) != ring {
                        continue;
                    }
                    self.keys.clone_from(&original);
                    for key in &mut self.keys {
                        let shift = smooth(((key.seconds - 56.0) / 11.0).clamp(0.0, 1.0))
                            * (1.0 - smooth(((key.seconds - 98.0) / 8.0).clamp(0.0, 1.0)));
                        key.x += f64::from(dx) * 4.0 * shift;
                        key.z += f64::from(dz) * 4.0 * shift;
                        if key.ground {
                            let up = self.coast.direction(key.x, key.z);
                            key.height += heights
                                .sample(up)
                                .ok_or("Missing terrain on the camera route")?;
                        }
                    }
                    match self.check_clearance(heights, trees) {
                        Ok(()) => {
                            info!(
                                "Cinematic forest corridor offset ({}, {}) m, checked {} tree bounds",
                                dx * 4,
                                dz * 4,
                                trees.len()
                            );
                            return Ok(());
                        }
                        Err(failure) => {
                            first_failure.get_or_insert(failure);
                        }
                    }
                }
            }
        }
        // Preserve the continuous take over unusually broad tree templates
        // or a changed grove. Clearance still has to pass for the upper route.
        self.keys = original;
        for key in &mut self.keys {
            if (50.0..=106.0).contains(&key.seconds) {
                key.ground = false;
                key.height = key.height.max(39.0);
            }
        }
        self.check_clearance(heights, trees).map_err(|fallback| {
            format!(
                "{}; higher route: {fallback}",
                first_failure.unwrap_or_else(|| "No clear forest corridor".into())
            )
        })?;
        warn!(
            "Cinematic route uses an elevated forest traverse because no ground-level corridor cleared"
        );
        Ok(())
    }

    pub(super) fn check_clearance(
        &self,
        heights: &SurfaceHeights,
        trees: &[TreeClearance],
    ) -> Result<(), String> {
        for sample in 0..=(END * 40.0) as usize {
            let t = sample as f64 / 40.0;
            let eye = self.sample(t).eye;
            if eye.length() - RADIUS > 280.0 {
                continue;
            }
            let up = eye.normalize();
            let altitude = eye.length() - RADIUS;
            let ground = heights
                .sample(up)
                .ok_or("Missing terrain on cinematic route")?;
            if altitude < ground + 1.15 {
                return Err(format!(
                    "Terrain clearance at {t:.2}s, eye {altitude:.2} m, ground {ground:.2} m"
                ));
            }
            if heights
                .water_at(up, ground)
                .is_some_and(|water| altitude < water.elevation + 3.1)
            {
                return Err(format!("Water clearance at {t:.2}s"));
            }
            if altitude < ground + 23.0
                && trees.iter().any(|tree| tree.intersects(eye, TREE_MARGIN))
            {
                return Err(format!("Tree clearance at {t:.2}s"));
            }
            if (70.0..=97.0).contains(&t)
                && self.keys.iter().any(|key| key.ground)
                && !(1.15..=3.5).contains(&(altitude - ground))
            {
                return Err(format!("Walking height at {t:.2}s"));
            }
        }
        Ok(())
    }

    pub(super) fn sample(&self, t: f64) -> Pose {
        let t = t.clamp(0.0, END);
        let sun = curve(t, &[0.0, 64.0, 120.0, END], |n| self.daylight[n]);
        let at = t.max(APPROACH_END);
        let local = |value: fn(Key) -> f64| {
            interpolate(
                at,
                self.keys.len(),
                |n| self.keys[n].seconds,
                |n| value(self.keys[n]),
            )
        };
        let (x, z) = (local(|k| k.x), local(|k| k.z));
        let height = local(|k| k.height);
        let (pitch_sin, pitch_cos) = local(|k| k.pitch).to_radians().sin_cos();
        let (yaw_sin, yaw_cos) = local(|k| k.yaw).to_radians().sin_cos();
        let up = self.coast.direction(x, z);
        let heading = self.coast.along * yaw_cos + self.coast.offshore * yaw_sin;
        let level = (heading - up * heading.dot(up)).normalize();
        let forward = level * pitch_cos + up * pitch_sin;
        let local_rotation = rotation(forward, up);
        if t >= APPROACH_END {
            return Pose {
                eye: up * (RADIUS + height),
                rotation: local_rotation,
                sun,
            };
        }

        // Logarithmic altitude knots keep the last kilometers readable.
        const ORBIT_TIMES: &[f64] = &[0.0, 2.8, 6.2, 10.4, 14.2, 18.0, 21.4, 23.4, 25.0];
        let altitude = curve(t, ORBIT_TIMES, |n| {
            [
                7_800_000.0_f64,
                7_550_000.0,
                4_800_000.0,
                1_140_000.0,
                116_000.0,
                8_100.0,
                820.0,
                165.0,
                height,
            ][n]
                .ln()
        })
        .exp();
        let orbit = 1.0 - smooth((t / 19.0).clamp(0.0, 1.0));
        let landing = 1.0 - smooth(((t - 17.0) / (APPROACH_END - 17.0)).clamp(0.0, 1.0));
        let up = (up
            + self.coast.along * (0.21 * orbit)
            + self.coast.offshore * (0.09 * orbit + 0.00005 * landing))
            .normalize();
        let orbit_rotation = rotation(-up, DVec3::Y);
        Pose {
            eye: up * (RADIUS + altitude),
            rotation: orbit_rotation.slerp(
                local_rotation,
                smooth(((t - 16.0) / 9.0).clamp(0.0, 1.0)) as f32,
            ),
            sun,
        }
    }

    pub(super) fn preload(&self) -> [Option<DVec3>; 3] {
        [36.0, 82.0, 114.0].map(|t| Some(self.sample(t).eye))
    }

    pub(super) fn forest_eye(&self) -> DVec3 {
        self.sample(76.0).eye
    }
}

fn rotation(forward: DVec3, up: DVec3) -> Quat {
    Transform::IDENTITY
        .looking_to(forward.as_vec3(), up.as_vec3())
        .rotation
}

fn smooth(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

fn curve(t: f64, times: &[f64], value: impl Fn(usize) -> f64) -> f64 {
    interpolate(t, times.len(), |n| times[n], value)
}

// Shape-preserving cubic Hermite interpolation with zero endpoint velocities.
// A stationary span has zero tangents on both sides, including the final hold.
fn interpolate(
    t: f64,
    count: usize,
    time: impl Fn(usize) -> f64,
    value: impl Fn(usize) -> f64,
) -> f64 {
    let n = (1..count).find(|&n| t <= time(n)).unwrap_or(count - 1) - 1;
    let slope = |i| (value(i + 1) - value(i)) / (time(i + 1) - time(i));
    let tangent = |i| {
        if i == 0 || i == count - 1 {
            return 0.0;
        }
        let (left, right) = (slope(i - 1), slope(i));
        if left * right <= 0.0 {
            0.0
        } else {
            2.0 * left * right / (left + right)
        }
    };
    let duration = time(n + 1) - time(n);
    let u = ((t - time(n)) / duration).clamp(0.0, 1.0);
    let u2 = u * u;
    let u3 = u2 * u;
    (1.0 - smooth(u)) * value(n)
        + smooth(u) * value(n + 1)
        + (u3 - 2.0 * u2 + u) * duration * tangent(n)
        + (u3 - u2) * duration * tangent(n + 1)
}
