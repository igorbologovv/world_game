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
const WALK_MARGIN: f32 = 0.35;
const WALK_START: f64 = 70.0;
const WALK_END: f64 = 97.0;
const WALK_EYE: f64 = 2.2;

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
        ..key(seconds, x, z, WALK_EYE, yaw, pitch)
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
    ground_insert: Option<Vec<Key>>,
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
            ground_insert: None,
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
        self.ground_insert = None;
        let original = self.keys.clone();

        // Establish a safe aerial approach/departure independently of the
        // pedestrian shot. A blocked descent must not cancel the walk.
        let mut aerial = original.clone();
        for key in &mut aerial {
            if (50.0..=106.0).contains(&key.seconds) {
                key.ground = false;
                key.height = key.height.max(39.0);
            }
        }

        // Survey wooded ground just behind the shore.
        let sun = sun_direction_at(self.sample(82.0).sun);
        let bearings = [0.0_f64, 45.0, 90.0, 135.0, 180.0, 225.0, 270.0, 315.0];
        let mut sites = Vec::new();
        for cx in [-215.0_f64, -175.0, -255.0, -135.0, -295.0, -95.0, -335.0, -55.0, 0.0, 55.0] {
            for cz in [
                -25.0_f64, -45.0, -65.0, -85.0, -110.0, -140.0, -170.0, -205.0, -245.0, 0.0, 25.0,
            ] {
                let up = self.coast.direction(cx, cz);
                let Some(h) = heights.sample(up) else { continue; };
                if h < WATER_SURFACE_ELEVATION + 0.35
                    || h > WATER_SURFACE_ELEVATION + 32.0
                    || heights.water_at(up, h).is_some()
                { continue; }
                let eye = up * (RADIUS + h + WALK_EYE);
                if trees.iter().any(|tree| tree.intersects(eye, 1.5)) { continue; }
                // Use the nearest sampled sea both for habitat and for framing.
                let sea = [15.0_f64, 30.0, 50.0, 75.0, 100.0, 125.0]
                    .into_iter()
                    .find_map(|distance| {
                        bearings.iter().copied().find_map(|bearing| {
                            let (s, c) = bearing.to_radians().sin_cos();
                            let p = self.coast.direction(cx + c * distance, cz + s * distance);
                            heights.sample(p).and_then(|bed| {
                                (bed < WATER_SURFACE_ELEVATION && heights.ocean_near_direction(p))
                                    .then_some((distance, bearing))
                            })
                        })
                    });
                let Some((wet_distance, sea_yaw)) = sea else {
                    continue;
                };
                let (s, c) = sea_yaw.to_radians().sin_cos();
                let wooded = |toward_sea: f64, across_shore: f64| {
                    let p = self.coast.direction(
                        cx + c * toward_sea - s * across_shore,
                        cz + s * toward_sea + c * across_shore,
                    );
                    heights.sample(p).is_some_and(|ground| {
                        let point = p * (RADIUS + ground + 4.0);
                        trees.iter().any(|tree| tree.intersects(point, 8.0))
                    })
                };
                // Require trees on the inland side and around the opening.
                // Trees toward the sea put the clearing behind the tree line.
                let trees_seaward = wooded(12.0, 0.0)
                    || wooded(10.0, -12.0)
                    || wooded(10.0, 12.0);
                let trees_on_both_sides = wooded(0.0, -15.0) && wooded(0.0, 15.0);
                let inside_tree_line = trees_seaward || (wet_distance >= 30.0 && trees_on_both_sides);
                if !inside_tree_line || !wooded(-14.0, 0.0) {
                    continue;
                }
                let shadow = [3.0_f64, 8.0, 15.0, 25.0]
                    .into_iter().filter(|d| {
                        trees.iter().any(|tree| tree.intersects(eye + sun * *d, 0.5))
                    }).count() as f64;
                let canopy = [5.0, 10.0, 17.0]
                    .into_iter()
                    .filter(|height| {
                        trees.iter().any(|tree| tree.intersects(eye + up * *height, 2.5))
                    })
                    .count() as f64;
                let score = (wet_distance - 65.0).abs() + 16.0 * shadow + 12.0 * canopy
                    + (h - WATER_SURFACE_ELEVATION - 8.0).abs() * 0.5
                    - if trees_seaward { 20.0 } else { 0.0 };
                sites.push((score, cx, cz, wet_distance, sea_yaw));
            }
        }
        sites.sort_by(|a, b| a.0.total_cmp(&b.0));
        info!("Cinematic shore-side forest survey: {} candidates", sites.len());

        // The aerial path is independent of the pedestrian insert. Validate
        // it once, not for every coastal clearing. A safe cut is preferable
        // to an unsafe descent through a tree.
        self.keys.clone_from(&aerial);
        let aerial_safe = self.check_clearance_range(heights, trees, 0.0, WALK_START - 0.025, 40.0).is_ok()
            && self.check_clearance_range(heights, trees, WALK_END + 0.025, END, 40.0).is_ok();
        let mut attempts = 0;
        let mut full_checks = 0;
        'sites: for (_, cx, cz, wet_distance, sea_yaw) in sites {
            for length in [20.0, 12.0, 6.0, 3.0] {
                for turn in [0.0_f64, 180.0, 25.0, 155.0, -25.0, -155.0] {
                    attempts += 1;
                    if attempts > 160 { break 'sites; }
                    let heading = sea_yaw - 90.0 + turn;
                    let Some(keys) = self.walk_keys(
                        &original, heights, trees, (cx, cz), heading, length, sea_yaw,
                    ) else {
                        continue;
                    };
                    let ground: Vec<Key> = keys.iter().copied().filter(|key| key.ground).collect();
                    self.keys.clone_from(&aerial);
                    self.ground_insert = Some(ground.clone());
                    if self.check_clearance_range(heights, trees, WALK_START, WALK_END, 40.0).is_err() {
                        self.ground_insert = None;
                        continue;
                    }
                    // Try a continuous descent first, but bound the number
                    // of expensive complete-route checks during warm-up.
                    self.ground_insert = None;
                    self.keys = keys;
                    full_checks += 1;
                    if self.check_clearance(heights, trees).is_ok() {
                        info!("Cinematic shore-side forest: walk {:.0} m, sea within {:.0} m; continuous descent", length, wet_distance);
                        return Ok(());
                    }
                    if aerial_safe {
                        self.keys.clone_from(&aerial);
                        self.ground_insert = Some(ground);
                        info!("Cinematic shore-side forest: walk {:.0} m, sea within {:.0} m; first-person insert", length, wet_distance);
                        return Ok(());
                    }
                    if full_checks >= 8 { break 'sites; }
                }
            }
        }
        // Never silently replace the wildlife scene with another flyover.
        Err(format!("No safe walk found in the shore-side forest after {attempts} corridor checks"))
    }

    pub(super) fn is_walking(&self, t: f64) -> bool {
        (WALK_START..=WALK_END).contains(&t)
            && (self.ground_insert.is_some() || self.keys.iter().any(|key| key.ground))
    }

    /// Construct a terrain-following forest walk with smooth approach and
    /// departure. Coordinates outside 61–101 seconds remain unchanged.
    fn walk_keys(
        &self,
        original: &[Key],
        heights: &SurfaceHeights,
        trees: &[TreeClearance],
        (cx, cz): (f64, f64),
        heading: f64,
        length: f64,
        sea_yaw: f64,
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
        let toward_forest = (sea_yaw - heading).rem_euclid(360.0) - 180.0;
        let look_yaw = heading + (toward_forest * 0.3).clamp(-28.0, 28.0);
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
            let seconds = WALK_START + (WALK_END - WALK_START) * fraction;
            let (x, z) = at(first + length * smooth(fraction));
            let (up, h) = sample(x, z)?;
            let eye = up * (RADIUS + h + WALK_EYE);
            if h < WATER_SURFACE_ELEVATION + 0.35
                || heights.water_at(up, h).is_some()
                || trees.iter().any(|tree| tree.intersects(eye, WALK_MARGIN))
                || !trees.iter().any(|tree| tree.intersects(eye + up * 2.0, 16.0))
            { return None; }
            let sweep = (fraction * std::f64::consts::TAU).sin();
            let yaw = look_yaw + 26.0 * sweep;
            let pitch = -7.0 + 5.0 * sweep;
            keys.push(Key { ground: true, ..key(seconds, x, z, h + WALK_EYE, yaw, pitch) });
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
            let walking = self.is_walking(t);
            let margin = if walking { WALK_MARGIN } else { TREE_MARGIN };
            if altitude < ground + 23.0
                && trees.iter().any(|tree| tree.intersects(eye, margin))
            {
                return Err(format!("Tree clearance at {t:.2}s"));
            }
            if walking && !(1.7..=2.7).contains(&(altitude - ground))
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
        let keys = if (WALK_START..=WALK_END).contains(&t) {
            self.ground_insert.as_deref().unwrap_or(&self.keys)
        } else {
            &self.keys
        };
        let local = |value: fn(Key) -> f64| {
            interpolate(at, keys.len(), |n| keys[n].seconds, |n| value(keys[n]))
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
        // Finish the large lateral orbit before entering the low-altitude
        // streaming region, so the reserved terrain stays under the camera.
        let orbit = 1.0 - smooth((t / 15.0).clamp(0.0, 1.0));
        let landing = 1.0 - smooth(((t - 17.0) / (APPROACH_END - 17.0)).clamp(0.0, 1.0));
        let up = (up
            + self.coast.along * (0.21 * orbit)
            + self.coast.offshore * (0.09 * orbit + 0.00005 * landing))
            .normalize();
        let eye = up * (RADIUS + altitude);
        const ROLL_START: f64 = 9.0;
        if t <= ROLL_START {
            return Pose {
                eye,
                rotation: rotation(-up, DVec3::Y),
                sun,
            };
        }
        // Interpolate local heading and pitch explicitly instead of
        // slerping unrelated orbit/north-up and low-altitude orientations.
        // Keep the center ray intersecting the planet for the entire descent.
        let north = (DVec3::Y - up * up.y).normalize_or_zero();
        let local_heading = (heading - up * heading.dot(up)).normalize();
        let north = if north.length_squared() > 0.5 { north } else { local_heading };
        let turn = up.dot(north.cross(local_heading)).atan2(north.dot(local_heading));
        let roll = smooth(((t - ROLL_START) / 12.0).clamp(0.0, 1.0));
        let angle = turn * roll;
        let tangent = (north * angle.cos() + up.cross(north) * angle.sin()).normalize();
        let blend = smooth(((t - 16.0) / 9.0).clamp(0.0, 1.0));
        let target_pitch = local(|k| k.pitch).to_radians();
        let horizon = (RADIUS / (RADIUS + altitude)).clamp(0.0, 1.0).acos();
        let pitch = (-std::f64::consts::FRAC_PI_2
            + (target_pitch + std::f64::consts::FRAC_PI_2) * blend)
            .min(-horizon - 2.0_f64.to_radians());
        let (sin, cos) = pitch.sin_cos();
        let forward = tangent * cos + up * sin;
        let view_up = up * cos - tangent * sin;
        Pose {
            eye,
            rotation: rotation(forward, view_up),
            sun,
        }
    }

    pub(super) fn preload(&self) -> [Option<DVec3>; 3] {
        [25.0, 82.0, 114.0].map(|t| Some(self.sample(t).eye))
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
