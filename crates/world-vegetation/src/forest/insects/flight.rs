//! Flight paths are planned in planet coordinates and sampled analytically at render time.

use std::f64::consts::TAU;

use bevy::{
    math::{DQuat, DVec3},
    prelude::*,
};
use world_core::{
    planet::{RADIUS, WATER_SURFACE_ELEVATION},
    LocalPool, SurfaceHeights,
};

use super::{
    super::ground_cover::Bloom,
    model::{hash, unit, Kind},
};

const STOPS: usize = 3;
pub(super) const NEAR: f64 = 20.0;
const PATH_CLEARANCE: f64 = 1.15;

pub(super) const fn range(kind: Kind) -> f64 {
    match kind {
        Kind::Bee => 68.0,
        Kind::Dragonfly => 92.0,
    }
}

#[derive(Clone, Copy)]
struct Stop {
    direction: DVec3,
    floor: f64,
    bloom: Option<Bloom>,
}

#[derive(Clone, Copy)]
struct Leg {
    stop: Stop,
    heading: DVec3,
    pause: f64,
    travel: f64,
    land: bool,
}

enum Track {
    Loop {
        legs: [Leg; STOPS],
        cruise: f64,
        duration: f64,
    },
    Inspect {
        center: DVec3,
        heading: DVec3,
    },
}

pub(super) struct Flight {
    pub(super) center: DVec3,
    pub(super) variant: usize,
    pub(super) scale: f32,
    pub(super) born: f64,
    pub(super) lifetime: f64,
    track: Track,
    phase: f64,
}

pub(super) struct Pose {
    pub(super) position: DVec3,
    pub(super) rotation: Quat,
    pub(super) resting: f32,
    pub(super) energy: f32,
}

impl Flight {
    pub(super) fn pose(&self, kind: Kind, time: f64) -> Pose {
        let t = time - self.born + self.phase;
        let bee = kind == Kind::Bee;
        let (position, heading, resting, effort, bank, pitch) = match &self.track {
            Track::Inspect { center, heading } => {
                let up = center.normalize();
                let pos = *center + up * (0.036 * (t * 1.7).sin());
                (
                    pos,
                    DQuat::from_axis_angle(up, 0.27 * (t * 0.84).sin()) * *heading,
                    0.0,
                    0.20,
                    0.02,
                    0.0,
                )
            }
            Track::Loop {
                legs,
                cruise,
                duration,
            } => {
                let mut elapsed = t.rem_euclid(*duration);
                let mut index = 0;
                while elapsed >= legs[index].pause + legs[index].travel && index + 1 < STOPS {
                    elapsed -= legs[index].pause + legs[index].travel;
                    index += 1;
                }
                let leg = &legs[index];
                let next = &legs[(index + 1) % STOPS];
                if elapsed < leg.pause {
                    let before = &legs[(index + STOPS - 1) % STOPS];
                    let turn = smooth((elapsed / leg.pause - 0.16) / 0.48);
                    let heading =
                        turn_between(before.heading, leg.heading, leg.stop.direction, turn);
                    let landing = if leg.land {
                        smooth((elapsed - 0.10) / 0.37)
                            * smooth((leg.pause - elapsed - 0.12) / 0.31)
                    } else {
                        0.0
                    };
                    let pos = leg.stop.hover(t, time, self.scale, landing, bee);
                    let settle = smooth(elapsed / 0.12) * smooth((leg.pause - elapsed) / 0.12);
                    (
                        pos,
                        heading,
                        landing,
                        0.16,
                        0.055 * (t * if bee { 2.7 } else { 6.1 }).sin() * settle,
                        0.015 * settle,
                    )
                } else {
                    let progress = ((elapsed - leg.pause) / leg.travel).clamp(0.0, 1.0);
                    // Short launch and braking ramps leave room for a directed burst.
                    let move_t = if bee {
                        smooth(progress)
                    } else {
                        dash(progress)
                    };
                    let departure =
                        leg.stop
                            .hover(t - elapsed + leg.pause, time, self.scale, 0.0, bee);
                    let arrival = next.stop.hover(
                        t + leg.travel * (1.0 - progress),
                        time,
                        self.scale,
                        0.0,
                        bee,
                    );
                    let direction = departure.lerp(arrival, move_t).normalize();
                    let from = departure.length() - RADIUS;
                    let to = arrival.length() - RADIUS;
                    let climb = smooth(progress / 0.22);
                    let descend = smooth((1.0 - progress) / 0.23);
                    let height = from + (to - from) * move_t;
                    let altitude = height + (cruise - height).max(0.0) * climb * descend;
                    let effort = smooth(progress / 0.19) * smooth((1.0 - progress) / 0.23);
                    (
                        direction * (RADIUS + altitude),
                        leg.heading,
                        0.0,
                        effort,
                        (if bee { 0.16 } else { 0.32 }) * (t * 5.2).sin() * effort,
                        0.21 * (climb - descend) * effort,
                    )
                }
            }
        };
        let up = position.normalize().as_vec3();
        let ahead = heading.as_vec3();
        let right = up.cross(ahead).normalize();
        let forward = right.cross(up);
        let aligned = Quat::from_mat3(&Mat3::from_cols(right, up, forward));
        let rotation = aligned
            * Quat::from_rotation_z((bank * (1.0 - resting)) as f32)
            * Quat::from_rotation_x((-pitch * (1.0 - resting)) as f32);
        Pose {
            position,
            rotation,
            resting: resting as f32,
            energy: effort as f32,
        }
    }
}

impl Stop {
    fn hover(self, t: f64, time: f64, scale: f32, landing: f64, bee: bool) -> DVec3 {
        let up = self.direction;
        let side = up.any_orthonormal_vector();
        let cross = up.cross(side);
        let sway = side * (0.036 * (t * 9.0).sin()) + cross * (0.027 * (t * 10.7).cos());
        let bob = 0.045 * (t * if bee { 10.0 } else { 7.3 }).sin();
        match self.bloom {
            Some(bloom) => {
                let contact = bloom.position + bloom.wind_offset(time as f32);
                contact
                    + up * (0.041 * f64::from(scale))
                    + (up * (0.32 + bob) + sway) * (1.0 - landing)
            }
            None => up * (RADIUS + self.floor + if bee { 1.05 } else { 1.8 } + bob) + sway,
        }
    }
}

fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Integral of a trapezoidal speed profile with a quicker launch than braking.
fn dash(progress: f64) -> f64 {
    const LAUNCH: f64 = 0.17;
    const BRAKE: f64 = 0.27;
    let distance = if progress < LAUNCH {
        progress * progress / (2.0 * LAUNCH)
    } else if progress > 1.0 - BRAKE {
        1.0 - (LAUNCH + BRAKE) * 0.5 - (1.0 - progress).powi(2) / (2.0 * BRAKE)
    } else {
        progress - LAUNCH * 0.5
    };
    distance / (1.0 - (LAUNCH + BRAKE) * 0.5)
}

fn turn_between(from: DVec3, to: DVec3, up: DVec3, t: f64) -> DVec3 {
    let a = (from - up * up.dot(from)).normalize();
    let b = (to - up * up.dot(to)).normalize();
    let angle = up.dot(a.cross(b)).atan2(a.dot(b));
    DQuat::from_axis_angle(up, angle * t) * a
}

#[derive(Clone, Copy)]
struct Surface {
    ground: f64,
    floor: f64,
    wet: bool,
}

struct Terrain<'a> {
    heights: &'a SurfaceHeights,
    pools: Vec<LocalPool>,
}

impl Terrain<'_> {
    fn surface(&self, direction: DVec3) -> Option<Surface> {
        let ground = self.heights.sample(direction)?;
        let mut floor = self
            .heights
            .open_water_at(direction, ground)
            .map_or(ground, |water| water.elevation);
        for pool in &self.pools {
            if direction.distance_squared(pool.center) * RADIUS.powi(2) <= pool.radius.powi(2) {
                floor = floor.max(pool.elevation);
            }
        }
        Some(Surface {
            ground,
            floor,
            wet: floor > ground + 0.012,
        })
    }

    fn dry_stop(&self, direction: DVec3) -> Option<Stop> {
        let surface = self.surface(direction)?;
        if surface.wet || surface.ground > 3100.0 || self.heights.construction_clears(direction) {
            return None;
        }
        Some(Stop {
            direction,
            floor: surface.floor,
            bloom: None,
        })
    }

    fn bloom_stop(&self, bloom: Bloom) -> Option<Stop> {
        let direction = bloom.position.normalize();
        let mut stop = self.dry_stop(direction)?;
        if bloom.position.length() - RADIUS < stop.floor + 0.065 {
            return None;
        }
        stop.bloom = Some(bloom);
        Some(stop)
    }

    fn habitat(&self, stop: Stop) -> f64 {
        let direction = stop.direction;
        let freshwater = self.heights.freshwater_influence(direction, stop.floor);
        if freshwater > 0.14 {
            return 3.0 + freshwater;
        }
        if self
            .pools
            .iter()
            .any(|pool| direction.distance(pool.center) * RADIUS < pool.radius + 22.0)
        {
            return 3.0;
        }
        if stop.floor < WATER_SURFACE_ELEVATION + 11.0
            && self.heights.ocean_near_direction(direction)
        {
            return 2.5;
        }
        let axis = direction.any_orthonormal_vector();
        let other = direction.cross(axis);
        for offset in [axis, -axis, other, -other] {
            let neighbor = (direction + offset * (13.0 / RADIUS)).normalize();
            if self.surface(neighbor).is_some_and(|sample| sample.wet) {
                return 2.0;
            }
        }
        0.0
    }

    fn cruise(&self, stops: &[Stop; STOPS], bee: bool) -> Option<f64> {
        let mut floor = f64::NEG_INFINITY;
        for i in 0..STOPS {
            let a = stops[i].direction;
            let b = stops[(i + 1) % STOPS].direction;
            let steps = ((a.distance(b) * RADIUS / 0.55).ceil() as usize).max(2);
            for step in 0..=steps {
                let direction = a.lerp(b, step as f64 / steps as f64).normalize();
                let sample = self.surface(direction)?;
                if self.heights.construction_clears(direction) {
                    return None;
                }
                // Bees move along flower beds. Dragonflies also cross open water.
                if bee && sample.wet {
                    return None;
                }
                if step as f64 / (steps as f64) < 0.18 && sample.floor > stops[i].floor + 0.42
                    || step as f64 / (steps as f64) > 0.82
                        && sample.floor > stops[(i + 1) % STOPS].floor + 0.42
                {
                    return None;
                }
                floor = floor.max(sample.floor);
            }
        }
        let low = stops
            .iter()
            .map(|stop| stop.floor)
            .fold(f64::INFINITY, f64::min);
        (floor - low < 4.0).then_some(floor + PATH_CLEARANCE + if bee { 0.0 } else { 0.90 })
    }
}

pub(super) struct Plan {
    pub(super) kind: Kind,
    pub(super) eye: DVec3,
    pub(super) forward: DVec3,
    pub(super) inspect: bool,
    pub(super) seed: u32,
    pub(super) blooms: Vec<Bloom>,
    pub(super) existing: Vec<(DVec3, usize)>,
}

impl Plan {
    pub(super) fn build(self, heights: &SurfaceHeights) -> Vec<Flight> {
        let up = self.eye.normalize();
        let Some(ground) = heights.sample(up) else {
            return Vec::new();
        };
        let height_limit = if self.inspect { 25.0 } else { 84.0 };
        if self.eye.length() - RADIUS - ground > height_limit {
            return Vec::new();
        }
        let terrain = Terrain {
            heights,
            pools: heights.local_pools(up, range(self.kind) + 35.0),
        };
        if self.inspect {
            return self.inspect_line(up, &terrain);
        }
        let center = up * (RADIUS + ground);
        let bee = self.kind == Kind::Bee;
        let max = if bee { 14 } else { 12 };
        let near_target = if bee {
            if self.blooms.is_empty() {
                3
            } else {
                5
            }
        } else {
            4
        };
        let mut near_count = self
            .existing
            .iter()
            .filter(|(pos, _)| center.distance(*pos) < NEAR)
            .count();
        let mut total = self.existing.len();
        let mut used = [0; 4];
        for &(_, variant) in &self.existing {
            used[variant] += 1;
        }
        let mut flights: Vec<Flight> = Vec::new();
        let mut candidates = Vec::new();
        for index in 0..48 {
            let seed = hash(self.seed ^ (index as u32).wrapping_mul(0x9e3779b9));
            let near = index < 19;
            let radius = if near {
                2.8 + f64::from(unit(seed ^ 7)) * 14.0
            } else {
                NEAR + f64::from(unit(seed ^ 71)) * (range(self.kind) - NEAR - 7.0)
            };
            let direction = offset(up, radius, seed);
            if let Some(stop) = terrain.dry_stop(direction) {
                let score = if bee { 0.0 } else { terrain.habitat(stop) };
                candidates.push((near, score, seed, stop));
            }
        }
        // Select blooms first, then favor wet edges for dragonflies. Preserve a small
        // close population when the biome is dry or a plant patch is still streaming.
        let mut blooms = self
            .blooms
            .iter()
            .filter_map(|&bloom| terrain.bloom_stop(bloom))
            .collect::<Vec<_>>();
        blooms.sort_unstable_by(|a, b| {
            let rank = |stop: &Stop| center.distance_squared(stop.bloom.unwrap().position);
            rank(a).total_cmp(&rank(b))
        });
        if bee {
            for (i, &stop) in blooms.iter().enumerate() {
                let seed = hash(self.seed.wrapping_add(i as u32));
                let near = center.distance(stop.bloom.unwrap().position) < NEAR;
                candidates.push((near, 4.0 + f64::from(unit(seed)), seed, stop));
            }
        }
        candidates.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.total_cmp(&a.1)));
        let wet_present = candidates.iter().any(|(_, score, _, _)| *score > 0.0);
        let capacity = if !bee && !wet_present {
            2
        } else if bee && blooms.is_empty() {
            6
        } else {
            max
        };
        for (near, score, seed, first) in candidates {
            if flights.len() >= 5 || total >= capacity {
                break;
            }
            if (near && near_count >= near_target)
                || (!bee && wet_present && score <= 0.0 && total >= 2)
            {
                continue;
            }
            let anchor = first.direction * (RADIUS + first.floor);
            if self
                .existing
                .iter()
                .map(|(pos, _)| *pos)
                .chain(flights.iter().map(|flight| flight.center))
                .any(|pos| pos.distance_squared(anchor) < if bee { 8.0 } else { 16.0 })
            {
                continue;
            }
            let variant = (0..self.kind.variants())
                .min_by_key(|&v| (used[v], hash(seed ^ v as u32)))
                .unwrap();
            let Some(flight) = self.route(&terrain, first, &blooms, seed, variant) else {
                continue;
            };
            near_count += usize::from(near);
            total += 1;
            used[variant] += 1;
            flights.push(flight);
        }
        flights
    }

    fn route(
        &self,
        terrain: &Terrain<'_>,
        first: Stop,
        blooms: &[Stop],
        seed: u32,
        variant: usize,
    ) -> Option<Flight> {
        let bee = self.kind == Kind::Bee;
        let mut stops = [first; STOPS];
        for i in 1..STOPS {
            let key = hash(seed.wrapping_add(i as u32));
            let next_bloom = first.bloom.and_then(|_| {
                blooms
                    .iter()
                    .filter(|stop| {
                        let distance = stop.direction.distance(first.direction) * RADIUS;
                        (1.25..11.0).contains(&distance)
                            && stops[..i]
                                .iter()
                                .all(|old| stop.direction.distance(old.direction) * RADIUS > 1.25)
                    })
                    .take(24)
                    .enumerate()
                    .min_by_key(|(index, _)| hash(key ^ *index as u32))
                    .map(|(_, stop)| *stop)
            });
            stops[i] = if let Some(stop) = next_bloom {
                stop
            } else {
                let (min, span) = if bee { (1.8, 2.2) } else { (3.8, 5.8) };
                (0..6).find_map(|attempt| {
                    let key = hash(key ^ attempt);
                    let direction =
                        offset(first.direction, min + span * f64::from(unit(key ^ 8)), key);
                    if stops[..i]
                        .iter()
                        .any(|old| direction.distance(old.direction) * RADIUS < min * 0.65)
                    {
                        return None;
                    }
                    terrain.dry_stop(direction)
                })?
            };
        }
        let cruise = terrain.cruise(&stops, bee)?;
        let land_index = hash(seed ^ 317) as usize % STOPS;
        let legs = std::array::from_fn(|i| {
            let a = stops[i];
            let b = stops[(i + 1) % STOPS];
            let key = hash(seed.wrapping_add(i as u32) ^ 85);
            let heading = b.direction - a.direction;
            let distance = heading.length() * RADIUS;
            let land = bee
                && a.bloom.is_some()
                && (i == land_index || (i == 0 && unit(seed ^ 917) < 0.42));
            let pause = if land {
                1.65 + f64::from(unit(key ^ 73))
            } else if bee {
                0.38 + f64::from(unit(key ^ 73)) * 0.55
            } else {
                0.18 + f64::from(unit(key ^ 73)) * 0.73
            };
            let speed = if bee {
                1.9 + 1.3 * f64::from(unit(key))
            } else {
                5.5 + 6.5 * f64::from(unit(key))
            };
            Leg {
                stop: a,
                heading: heading.normalize(),
                pause,
                travel: (distance / speed).max(if bee { 0.54 } else { 0.30 }),
                land,
            }
        });
        let duration = legs.iter().map(|leg| leg.pause + leg.travel).sum();
        Some(Flight {
            center: first.direction * (RADIUS + first.floor),
            variant,
            scale: 0.87 + unit(seed ^ 249) * 0.31,
            born: 0.0,
            lifetime: 46.0 + f64::from(unit(seed ^ 191)) * 40.0,
            phase: f64::from(unit(seed ^ 162)) * duration,
            track: Track::Loop {
                legs,
                duration,
                cruise,
            },
        })
    }

    fn inspect_line(&self, up: DVec3, terrain: &Terrain<'_>) -> Vec<Flight> {
        let front = (self.forward - up * up.dot(self.forward))
            .try_normalize()
            .unwrap_or_else(|| up.any_orthonormal_vector());
        let right = front.cross(up);
        let count = self.kind.variants();
        let pitch = self.forward.dot(up) / self.forward.dot(front).max(0.5);
        let (depth, rise, clearance, scale) = match self.kind {
            Kind::Bee => (2.65, -0.28, 0.28, 2.65),
            Kind::Dragonfly => (3.85, 0.43, 0.66, 2.20),
        };
        (0..count)
            .filter_map(|variant| {
                let across = (variant as f64 - (count - 1) as f64 * 0.5) * 0.64;
                let point = self.eye + front * depth + right * across;
                let direction = point.normalize();
                let floor = terrain.surface(direction)?.floor;
                let height =
                    (self.eye.length() - RADIUS + pitch * depth + rise).max(floor + clearance);
                let center = direction * (RADIUS + height);
                Some(Flight {
                    center,
                    variant,
                    scale,
                    born: 0.0,
                    lifetime: f64::INFINITY,
                    phase: variant as f64 * 0.48,
                    track: Track::Inspect {
                        center,
                        heading: (-front + right * 0.72).normalize(),
                    },
                })
            })
            .collect()
    }
}

fn offset(up: DVec3, radius: f64, seed: u32) -> DVec3 {
    let east = up.any_orthonormal_vector();
    let north = up.cross(east);
    let angle = TAU * f64::from(unit(seed ^ 19));
    (up + (east * angle.cos() + north * angle.sin()) * (radius / RADIUS)).normalize()
}

#[cfg(test)]
mod tests {
    use super::*;
    use world_core::coordinates::terrain_aligned_direction;

    #[test]
    fn dragonfly_dash_has_continuous_takeoff_and_braking() {
        assert_eq!(dash(0.0), 0.0);
        assert_eq!(dash(1.0), 1.0);
        assert!(dash(0.01) < 0.001 && dash(0.99) > 0.999);
        for i in 0..100 {
            assert!(dash(i as f64 / 100.0) < dash((i + 1) as f64 / 100.0));
        }
    }

    #[test]
    fn a_landed_bee_follows_the_bloom_through_its_wind_cycle() {
        let bloom = Bloom::new(DVec3::Y * (RADIUS + 5.6), Quat::IDENTITY, 0.07, 0.4);
        let stop = Stop {
            direction: DVec3::Y,
            floor: 5.0,
            bloom: Some(bloom),
        };
        let leg = Leg {
            stop,
            heading: DVec3::Z,
            pause: 2.0,
            travel: 1.0,
            land: true,
        };
        let flight = Flight {
            center: bloom.position,
            scale: 1.0,
            variant: 0,
            born: 0.0,
            lifetime: 30.0,
            phase: 0.0,
            track: Track::Loop {
                legs: [leg; STOPS],
                cruise: 6.15,
                duration: 9.0,
            },
        };
        for time in [0.65, 1.0, 1.45] {
            let pose = flight.pose(Kind::Bee, time);
            assert_eq!(pose.resting, 1.0);
            let expected = bloom.position + bloom.wind_offset(time as f32) + DVec3::Y * 0.041;
            assert!(pose.position.distance(expected) < 1e-8);
        }
    }

    #[test]
    fn sampled_routes_stay_above_terrain_and_water() {
        let assets = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets"));
        let heights = SurfaceHeights::load(assets);
        let up = terrain_aligned_direction(world_regions::STARTER_REGION.spawn.direction);
        let eye = up * (RADIUS + heights.sample(up).unwrap() + 2.0);
        for kind in [Kind::Bee, Kind::Dragonfly] {
            let flights = Plan {
                kind,
                eye,
                forward: up.any_orthonormal_vector(),
                inspect: false,
                seed: 414,
                blooms: Vec::new(),
                existing: Vec::new(),
            }
            .build(&heights);
            assert!(!flights.is_empty());
            for flight in flights {
                if let Track::Loop { duration, .. } = &flight.track {
                    for i in 0..180 {
                        let time = duration * f64::from(i) / 180.0;
                        let pose = flight.pose(kind, time);
                        let up = pose.position.normalize();
                        let ground = heights.sample(up).unwrap();
                        let floor = heights
                            .water_at(up, ground)
                            .map_or(ground, |water| water.elevation);
                        assert!(pose.position.length() - RADIUS > floor + 0.15);
                        assert!(pose.rotation.is_finite());
                    }
                }
            }
            let inspection = Plan {
                kind,
                eye,
                forward: up.any_orthonormal_vector(),
                inspect: true,
                seed: 414,
                blooms: Vec::new(),
                existing: Vec::new(),
            }
            .build(&heights);
            assert_eq!(inspection.len(), kind.variants());
        }
    }
}
