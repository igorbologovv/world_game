use bevy::{math::DVec3, prelude::*};
use world_core::{SurfaceHeights, coordinates::terrain_aligned_direction, planet::{ExplorerSpawn, RADIUS, WATER_SURFACE_ELEVATION}};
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

    /// Locate an actual shoreline near the bookmark rather than translating
    /// the Palm Coast route blindly. All searches are local to the saved island.
    pub(super) fn near_spawn(spawn: ExplorerSpawn, heights: &SurfaceHeights) -> Result<Self, String> {
        let start = terrain_aligned_direction(spawn.direction);
        let look = terrain_aligned_direction(spawn.look_at);
        let tangent = (look - start * look.dot(start)).normalize_or_zero();
        let tangent = if tangent.length_squared() > 0.5 {
            tangent
        } else {
            start.any_orthonormal_vector()
        };
        let side = start.cross(tangent);
        let ocean = |up: DVec3| -> Option<bool> {
            let h = heights.sample(up)?;
            Some(h < WATER_SURFACE_ELEVATION && heights.ocean_near_direction(up))
        };
        let starts_at_sea = ocean(start).ok_or("Missing terrain at saved spawn")?;
        let mut best: Option<(f64, Coast)> = None;
        // Search outward along multiple headings, then refine the first
        // land/ocean transition. The maximum search distance is 8 km.
        for bearing in 0..32 {
            let a = f64::from(bearing) * std::f64::consts::TAU / 32.0;
            let ray = tangent * a.cos() + side * a.sin();
            let at = |d: f64| (start * RADIUS + ray * d).normalize();
            let mut last = 0.0;
            let mut distance = 25.0;
            while distance <= 8_000.0 {
                if let Some((score, _)) = best {
                    if distance > score + 900.0 { break; }
                }
                let Some(wet) = ocean(at(distance)) else { break; };
                if wet != starts_at_sea {
                    let (mut lo, mut hi) = (last, distance);
                    for _ in 0..10 {
                        let mid = (lo + hi) * 0.5;
                        if ocean(at(mid)) == Some(starts_at_sea) { lo = mid; }
                        else { hi = mid; }
                    }
                    let shore = at((lo + hi) * 0.5);
                    let sea = if starts_at_sea { -ray } else { ray };
                    let sea = (sea - shore * sea.dot(shore)).normalize();
                    let along = shore.cross(sea);
                    // The shoreline may be curved or the ray oblique. Try
                    // several locally rotated frames and small alongshore offsets.
                    for turn in [-60.0_f64, -30.0, 0.0, 30.0, 60.0] {
                        let (s, c) = turn.to_radians().sin_cos();
                        let offshore = sea * c + along * s;
                        let axis = shore.cross(offshore);
                        for offset in [0.0_f64, -180.0, 180.0, -360.0, 360.0] {
                            let up = (shore * RADIUS + axis * offset).normalize();
                            let offshore = (offshore - up * up.dot(offshore)).normalize();
                            let candidate = Self { up, offshore, along: up.cross(offshore) };
                            let mut score = start.distance(up) * RADIUS + turn.abs() * 0.5;
                            let mut valid = true;
                            // Require the wave shot to face actual ocean and the
                            // walking corridor to be dry and reasonably low.
                            let wave = candidate.direction(219.0, 122.0);
                            if ocean(wave) != Some(true) { continue; }
                            for key in LOCAL {
                                let dir = candidate.direction(key.x, key.z);
                                let Some(h) = heights.sample(dir) else { valid = false; break; };
                                if key.ground {
                                    if h < WATER_SURFACE_ELEVATION + 0.35
                                        || heights.open_water_at(dir, h).is_some()
                                        || h > 32.0 {
                                        valid = false;
                                        break;
                                    }
                                    score += (h - 5.0).abs() * 2.0;
                                } else if h + 1.5 > key.height {
                                    valid = false;
                                    break;
                                }
                            }
                            if valid && best.is_none_or(|(old, _)| score < old) {
                                best = Some((score, candidate));
                            }
                        }
                    }
                    break;
                }
                last = distance;
                distance += if distance < 500.0 { 25.0 } else if distance < 1500.0 { 75.0 } else { 200.0 };
            }
        }
        let (_, coast) = best.ok_or_else(|| "No suitable ocean/forest route within 8 km of the saved spawn".to_string())?;
        info!("Cinematic using saved spawn: coastline {:.0} m from bookmark; direction {:?}",
            start.distance(coast.up) * RADIUS, coast.up);
        Ok(coast)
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
    key(105.5, 37.0, -124.0, 36.0, 51.0, -9.0),
    key(109.0, 153.0, 64.0, 24.0, 118.0, -9.0),
    // Look diagonally out across the incoming waves, with beach and
    // forest on the right. The survey moves the hold closer to shore.
    key(112.0, 219.0, 122.0, 19.0, 140.0, -9.0),
    key(119.0, 219.0, 122.0, 19.0, 140.0, -9.0),
    key(122.0, 210.0, 110.0, 25.0, 135.0, -7.0),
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
                .unwrap_or_else(|| {
                    // A bookmark outside the tropics may not reach the
                    // requested solar elevation. Use the closest descending
                    // sample instead of panicking during route construction.
                    (0..288)
                        .map(|n| n as f64 * HORIZON / 288.0)
                        .map(|t| (t, t + HORIZON / 288.0))
                        .filter(|&(a, b)| altitude(a) >= altitude(b))
                        .min_by(|&(a, _), &(b, _)| altitude(a).abs().total_cmp(&altitude(b).abs()))
                        .map(|(a, _)| (a, a))
                        .unwrap_or((0.0, 0.0))
                });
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
        // Keep the selected coastline and find the nearest usable water
        // position along this shot's offshore axis. Prefer 65 m offshore
        // rather than the old 122 m, but never move the hold onto dry land.
        for offshore in [65.0_f64, 80.0, 95.0, 110.0, 122.0] {
            let up = self.coast.direction(219.0, offshore);
            let Some(h) = heights.sample(up) else { continue; };
            if h >= WATER_SURFACE_ELEVATION - 0.15 || !heights.ocean_near_direction(up) {
                continue;
            }
            // Preserve a small wet foreground on both sides of the camera.
            let wet = [-6.0_f64, 6.0].into_iter().all(|offset| {
                let d = self.coast.direction(219.0, offshore + offset);
                heights.sample(d).is_some_and(|v| v < WATER_SURFACE_ELEVATION)
                    && heights.ocean_near_direction(d)
            });
            if !wet { continue; }
            for key in &mut self.keys {
                if (112.0..=119.0).contains(&key.seconds) {
                    key.z = offshore;
                } else if key.seconds == 122.0 {
                    key.z = offshore - 12.0;
                }
            }
            info!("Cinematic wave shot: offshore axis {:.0} m, eye height 19 m, yaw 140 degrees", offshore);
            break;
        }
        let original = self.keys.clone();
        // First preserve the authored camera path if it is already safe.
        for key in &mut self.keys {
            if key.ground {
                let up = self.coast.direction(key.x, key.z);
                key.height += heights.sample(up).ok_or("Missing terrain on the camera route")?;
            }
        }
        let first_failure = match self.check_clearance(heights, trees) {
            Ok(()) => {
                info!("Cinematic original ground-level forest walk cleared");
                return Ok(());
            }
            Err(error) => {
                info!("Cinematic authored walk rejected: {error}; searching local forest paths");
                Some(error)
            }
        };

        // A rigid translation cannot adapt a walk to an irregular grove or
        // rising terrain. Search straight, short corridors in multiple
        // directions and rebuild only the forest section. The height of the
        // eye is sampled above the actual terrain every 1.5 seconds.
        // Keep the search inside the pre-surveyed forest clearance radius.
        for ring in 0_i32..=15 {
            for dx in -ring..=ring {
                for dz in -ring..=ring {
                    if dx.abs().max(dz.abs()) != ring { continue; }
                    let cx = -215.0 + f64::from(dx) * 8.0;
                    let cz = -350.0 + f64::from(dz) * 8.0;
                    // Search in the grove rather than a remote beach.
                    let up = self.coast.direction(cx, cz);
                    let Some(h) = heights.sample(up) else { continue; };
                    if h < WATER_SURFACE_ELEVATION + 0.35
                        || heights.water_at(up, h).is_some()
                        || trees.iter().any(|tree| tree.intersects(up * (RADIUS + h + 1.8), TREE_MARGIN))
                    { continue; }
                    for length in [26.0, 16.0, 8.0] {
                        for heading in [0.0_f64, -45.0, 45.0, -90.0, 90.0, -135.0, 135.0, 180.0] {
                            let Some(keys) = self.walk_keys(&original, heights, trees, cx, cz, heading, length) else {
                                continue;
                            };
                            self.keys = keys;
                            // Reject local failures cheaply; only a viable
                            // corridor needs the full 145-second survey.
                            if self.check_clearance_range(heights, trees, 56.0, 105.5, 10.0).is_err() {
                                continue;
                            }
                            if self.check_clearance(heights, trees).is_ok() {
                                info!("Cinematic ground-level forest walk: {:.0} m over 27 s, center ({:.0}, {:.0}), yaw {:.0}, {} tree bounds",
                                    length, cx, cz, heading, trees.len());
                                return Ok(());
                            }
                        }
                    }
                }
            }
        }
        // If a dense grove has no walkable corridor, prefer a stationary
        // ground-level observation of insects over an above-canopy pass.
        for ring in 0_i32..=15 {
            for dx in -ring..=ring {
                for dz in -ring..=ring {
                    if dx.abs().max(dz.abs()) != ring { continue; }
                    let cx = -215.0 + f64::from(dx) * 8.0;
                    let cz = -350.0 + f64::from(dz) * 8.0;
                    for heading in [0.0_f64, -90.0, 90.0, 180.0] {
                        let Some(keys) = self.walk_keys(&original, heights, trees, cx, cz, heading, 0.0) else {
                            continue;
                        };
                        self.keys = keys;
                        if self.check_clearance_range(heights, trees, 56.0, 105.5, 10.0).is_ok()
                            && self.check_clearance(heights, trees).is_ok() {
                            warn!("Cinematic forest corridor obstructed; using a ground-level observation instead");
                            return Ok(());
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

    /// Construct a terrain-following forest walk with smooth approach and
    /// departure. Coordinates outside 61–101 seconds remain unchanged.
    fn walk_keys(
        &self,
        original: &[Key],
        heights: &SurfaceHeights,
        trees: &[TreeClearance],
        cx: f64,
        cz: f64,
        heading: f64,
        length: f64,
    ) -> Option<Vec<Key>> {
        let (s, c) = heading.to_radians().sin_cos();
        let at = |distance: f64| (cx + c * distance, cz + s * distance);
        let sample = |x: f64, z: f64| {
            let up = self.coast.direction(x, z);
            heights.sample(up).map(|height| (up, height))
        };
        let mut keys: Vec<Key> = original.iter().copied().filter(|key| key.seconds < 61.0).collect();
        let first = -length * 0.5;
        let last = length * 0.5;
        for (seconds, distance, above, yaw, pitch) in [
            (61.0, first - 8.0, 26.0, heading - 20.0, -8.0),
            (66.0, first - 3.0, 10.0, heading - 10.0, -5.0),
        ] {
            let (x, z) = at(distance);
            let (_, h) = sample(x, z)?;
            keys.push(key(seconds, x, z, h + above, yaw, pitch));
        }
        for n in 0..=18 {
            let fraction = f64::from(n) / 18.0;
            let seconds = 70.0 + 27.0 * fraction;
            let (x, z) = at(first + length * smooth(fraction));
            let (up, h) = sample(x, z)?;
            if h < WATER_SURFACE_ELEVATION + 0.35
                || heights.water_at(up, h).is_some()
                || trees.iter().any(|tree| tree.intersects(up * (RADIUS + h + 1.8), TREE_MARGIN))
            { return None; }
            // Small, slow look-around; no close-up tracking or camera shake.
            let yaw = heading + 13.0 * (fraction * std::f64::consts::TAU).sin();
            let pitch = -5.0 + 4.0 * (fraction * std::f64::consts::TAU).sin();
            keys.push(Key { ground: true, ..key(seconds, x, z, h + 1.8, yaw, pitch) });
        }
        let (x, z) = at(last + 5.0);
        let (_, h) = sample(x, z)?;
        keys.push(key(101.0, x, z, h + 24.0, heading, -6.0));
        keys.extend(original.iter().copied().filter(|key| key.seconds > 101.0));
        // Avoid interpolating across a full revolution at the yaw seam.
        for n in 1..keys.len() {
            let previous = keys[n - 1].yaw;
            keys[n].yaw = previous + (keys[n].yaw - previous + 180.0).rem_euclid(360.0) - 180.0;
        }
        Some(keys)
    }

    pub(super) fn check_clearance(
        &self,
        heights: &SurfaceHeights,
        trees: &[TreeClearance],
    ) -> Result<(), String> {
        self.check_clearance_range(heights, trees, 0.0, END, 40.0)
    }

    fn check_clearance_range(
        &self,
        heights: &SurfaceHeights,
        trees: &[TreeClearance],
        start: f64,
        end: f64,
        hz: f64,
    ) -> Result<(), String> {
        let has_walk = self.keys.iter().any(|key| key.ground);
        for sample in 0..=((end - start) * hz).ceil() as usize {
            let t = (start + sample as f64 / hz).min(end);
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
                && has_walk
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
