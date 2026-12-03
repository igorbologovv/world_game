//! Tropical bird colonies, branch perches and articulated Colibri point instances.

mod model;

use std::{collections::HashSet, f64::consts::TAU, sync::Arc, time::Instant};

use bevy::{
    math::{DQuat, DVec3},
    prelude::*,
    tasks::{block_on, poll_once, AsyncComputeTaskPool, Task},
};
use igor_renderer::plant_gpu::{PlantGeometry, PlantPatch};
use world_core::{planet::RADIUS, SurfaceHeights};

use super::{
    hybrid::ModelLoading,
    insects::View,
    placement::PatchKey,
    point_model::{hash, smoothstep, unit},
    streaming::ForestStream,
    tangent_basis,
};
use model::{Model, Species};

const RANGE: f64 = 790.0;
const DISTURBANCE: f64 = 13.0;
const MAX_GROUPS: usize = 10;

pub(super) fn enabled() -> bool {
    std::env::var("IGOR_BIRDS").as_deref() == Ok("1")
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Cell {
    xyz: IVec3,
    local: bool,
}

impl Cell {
    fn new(up: DVec3, local: bool) -> Self {
        let step = if local { 66.0 } else { 246.0 };
        Self {
            xyz: (up * (RADIUS / step)).floor().as_ivec3(),
            local,
        }
    }

    fn direction(self) -> DVec3 {
        let seed = self.seed();
        let delta = DVec3::new(
            f64::from(unit(seed ^ 7)),
            f64::from(unit(seed ^ 19)),
            f64::from(unit(seed ^ 71)),
        );
        (self.xyz.as_dvec3() + 0.22 + delta * 0.56).normalize()
    }

    fn seed(self) -> u32 {
        let c = self.xyz.as_uvec3();
        hash(c.x ^ c.y.rotate_left(11) ^ c.z.rotate_left(20) ^ u32::from(self.local))
    }
}

#[derive(Clone, Copy)]
struct Route {
    center: DVec3,
    up: DVec3,
    east: DVec3,
    north: DVec3,
    radius: f64,
    speed: f64,
    phase: f64,
}

impl Route {
    fn pose(self, time: f64, member: usize) -> Pose {
        let phase = self.phase + self.speed * time / self.radius;
        let (s, c) = phase.sin_cos();
        let (s2, c2) = (phase * 2.0 + 1.4).sin_cos();
        let right = self.east * c + self.north * s;
        let tangent = (self.east * -s + self.north * (0.79 * c + 0.21 * c2)).normalize();
        let row = member.div_ceil(2) as f64;
        let side = if member % 2 == 0 { -1.0 } else { 1.0 };
        let drift = (phase * 3.0 + member as f64 * 1.7).sin();
        let position = self.center
            + self.east * (c * self.radius)
            + self.north * (self.radius * (0.79 * s + 0.105 * s2))
            + self.up * (self.radius * 0.075 * c2)
            + (right * (side * 3.4 * row + 0.47 * drift) - tangent * (row * 4.8)
                + self.up * (row * 0.32 + drift * 0.44));
        let turn = 0.20 + 0.17 * s2;
        let effort = smoothstep(
            -0.15,
            0.42,
            (time * 0.61 + self.phase * 2.2 + member as f64 * 0.7).sin() as f32,
        );
        Pose {
            position,
            heading: tangent,
            bank: turn as f32,
            climb: (-s2 * 0.11) as f32,
            effort,
            resting: 0.0,
        }
    }
}

struct Group {
    key: Cell,
    species: Species,
    route: Route,
    count: usize,
    contact: Option<DVec3>,
    state: Behavior,
    arrival: f64,
}

#[derive(Clone, Copy)]
enum Behavior {
    Flight {
        try_after: f64,
    },
    Landing {
        from: Pose,
        to: DVec3,
        heading: DVec3,
        start: f64,
    },
    Perched {
        at: DVec3,
        heading: DVec3,
        until: f64,
    },
    Takeoff {
        from: DVec3,
        heading: DVec3,
        to: Pose,
        start: f64,
    },
}

#[derive(Clone, Copy)]
struct Pose {
    position: DVec3,
    heading: DVec3,
    bank: f32,
    climb: f32,
    effort: f32,
    resting: f32,
}

impl Pose {
    fn rest(position: DVec3, heading: DVec3) -> Self {
        Self {
            position,
            heading,
            bank: 0.0,
            climb: 0.0,
            effort: 0.0,
            resting: 1.0,
        }
    }

    fn rotation(self) -> Quat {
        let up = self.position.normalize().as_vec3();
        let right = up.cross(self.heading.as_vec3()).normalize_or_zero();
        let forward = right.cross(up);
        Quat::from_mat3(&Mat3::from_cols(right, up, forward))
            * Quat::from_rotation_x(-self.climb)
            * Quat::from_rotation_z(self.bank)
    }
}

impl Group {
    fn poses(&mut self, time: f64, player: DVec3, feet: f32) -> Pose {
        const LAND_TIME: f64 = 2.4;
        const LAUNCH_TIME: f64 = 2.6;
        let from_route = self.route.pose(time, 0);
        match self.state {
            Behavior::Flight { try_after } if time >= try_after && self.count == 1 => {
                if let Some(perch) = self.contact.filter(|p| {
                    p.distance(player) > DISTURBANCE + 4.0 && p.distance(from_route.position) < 27.0
                }) {
                    let up = perch.normalize();
                    let tree_side = (from_route.position - perch).normalize_or_zero();
                    let heading = (up * tree_side.dot(up) - tree_side).normalize_or_zero();
                    if heading.length_squared() > 0.5 {
                        self.state = Behavior::Landing {
                            from: from_route,
                            to: perch + up * f64::from(feet),
                            heading,
                            start: time,
                        };
                    }
                }
                from_route
            }
            Behavior::Flight { .. } => from_route,
            Behavior::Landing {
                from,
                to,
                heading,
                start,
            } => {
                let t = ((time - start) / LAND_TIME).clamp(0.0, 1.0);
                let pose = approach(from, to, heading, t);
                if to.distance(player) < DISTURBANCE {
                    self.state = Behavior::Takeoff {
                        from: pose.position,
                        heading: pose.heading,
                        to: self.route.pose(time + LAUNCH_TIME, 0),
                        start: time,
                    };
                } else if t >= 1.0 {
                    self.state = Behavior::Perched {
                        at: pose.position,
                        heading: pose.heading,
                        until: time + 12.0,
                    };
                }
                pose
            }
            Behavior::Perched { at, heading, until } => {
                if time >= until || at.distance(player) < DISTURBANCE {
                    self.state = Behavior::Takeoff {
                        from: at,
                        heading,
                        to: self.route.pose(time + LAUNCH_TIME, 0),
                        start: time,
                    };
                }
                Pose::rest(at, heading)
            }
            Behavior::Takeoff {
                from,
                heading,
                to,
                start,
            } => {
                let t = ((time - start) / LAUNCH_TIME).clamp(0.0, 1.0);
                if t >= 1.0 {
                    self.state = Behavior::Flight {
                        try_after: time + 16.0,
                    };
                    return from_route;
                }
                transition(from, to.position, heading, to.heading, t, false)
            }
        }
    }
}

fn approach(from: Pose, to: DVec3, heading: DVec3, t: f64) -> Pose {
    let pose = transition(from.position, to, from.heading, heading, t, true);
    let initial = 1.0 - smoothstep(0.0, 0.18, t as f32);
    Pose {
        effort: pose.effort * (1.0 - initial) + from.effort * initial,
        bank: from.bank * initial,
        climb: pose.climb * (1.0 - initial) + from.climb * initial,
        ..pose
    }
}

fn transition(
    from: DVec3,
    to: DVec3,
    heading: DVec3,
    final_heading: DVec3,
    t: f64,
    landing: bool,
) -> Pose {
    let s = t * t * (3.0 - 2.0 * t);
    let up = from.normalize();
    let turn = up
        .dot(heading.cross(final_heading))
        .atan2(heading.dot(final_heading));
    let forward = DQuat::from_axis_angle(up, s * turn) * heading;
    let rise = (std::f64::consts::PI * s).sin();
    let position = from.lerp(to, s) + up * (rise * if landing { 3.8 } else { 5.2 });
    let ground = if landing { s } else { 1.0 - s };
    let resting = smoothstep(0.65, 1.0, ground as f32);
    Pose {
        position,
        heading: forward,
        bank: 0.0,
        climb: rise as f32 * if landing { -0.10 } else { 0.18 },
        effort: 1.0 - resting,
        resting,
    }
}

fn floor(heights: &SurfaceHeights, up: DVec3) -> Option<(f64, bool)> {
    let ground = heights.sample(up)?;
    let water = heights.open_water_at(up, ground);
    Some((
        water.map_or(ground, |water| water.elevation),
        water.is_some(),
    ))
}

fn plan(heights: &SurfaceHeights, eye: DVec3, contacts: &[DVec3]) -> Vec<Group> {
    let up = eye.normalize();
    let Some((ground, _)) = floor(heights, up) else {
        return Vec::new();
    };
    if eye.length() - RADIUS - ground > 290.0 {
        return Vec::new();
    }
    let (east, north) = tangent_basis(up);
    let mut keys = HashSet::new();
    for (local, reach, step) in [(true, 2, 66.0), (false, 3, 246.0)] {
        for y in -reach..=reach {
            for x in -reach..=reach {
                let p = (up + (east * f64::from(x) + north * f64::from(y)) * (step / RADIUS))
                    .normalize();
                keys.insert(Cell::new(p, local));
            }
        }
    }
    let mut keys = keys
        .into_iter()
        .map(|key| (key.direction().distance_squared(up), key))
        .collect::<Vec<_>>();
    keys.sort_unstable_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then_with(|| a.1.xyz.to_array().cmp(&b.1.xyz.to_array()))
    });
    let mut groups = Vec::new();
    let mut near_count = 0;
    for (distance, key) in keys {
        if groups.len() >= MAX_GROUPS {
            break;
        }
        let distance = distance.sqrt() * RADIUS;
        let seed = key.seed();
        if key.local && (near_count >= 4 || distance > 158.0)
            || !key.local && (!(125.0..RANGE - 40.0).contains(&distance) || unit(seed) > 0.60)
        {
            continue;
        }
        let direction = key.direction();
        let Some((ground, water)) = floor(heights, direction) else {
            continue;
        };
        let temp = 1.07 - 0.78 * direction.y.abs() - ground.max(0.0) / 16000.0;
        if temp < 0.44 || ground > 3100.0 {
            continue;
        }
        let coastal = ground < 46.0 && heights.ocean_near_direction(direction);
        let wet = water || heights.freshwater_influence(direction, ground) > 0.13;
        let species = match (coastal, wet) {
            (true, _) if water || unit(seed ^ 54) > 0.42 => {
                if seed & 1 == 0 {
                    Species::Tropicbird
                } else {
                    Species::Booby
                }
            }
            (_, true) if unit(seed ^ 37) > 0.35 => Species::Kingfisher,
            _ => Species::ALL[(seed % 3) as usize],
        };
        let (east, north) = tangent_basis(direction);
        let (radius, speed) = if key.local {
            (
                18.0 + 14.0 * f64::from(unit(seed ^ 19)),
                6.0 + 3.0 * f64::from(unit(seed ^ 81)),
            )
        } else {
            (
                47.0 + 35.0 * f64::from(unit(seed ^ 19)),
                9.0 + 7.0 * f64::from(unit(seed ^ 81)),
            )
        };
        let mut high = ground;
        for i in 0..16 {
            let angle = TAU * f64::from(i) / 16.0;
            let (s, c) = angle.sin_cos();
            let probe =
                (direction + (east * c + north * s) * ((radius + 12.0) / RADIUS)).normalize();
            if let Some((floor, _)) = floor(heights, probe) {
                high = high.max(floor);
            }
        }
        let lift = if key.local { 8.0 } else { 21.0 };
        let center = direction * (RADIUS + high + lift + radius * 0.075);
        let route = Route {
            center,
            up: direction,
            east,
            north,
            radius,
            speed,
            phase: f64::from(unit(seed ^ 15)) * TAU,
        };
        let contact = if key.local && !species.seabird() {
            contacts
                .iter()
                .copied()
                .filter(|p| p.distance(center) < 78.0 && route.center.length() - p.length() < 15.0)
                .min_by(|a, b| {
                    let rank = |p: DVec3| (p.distance(center) - radius).abs();
                    rank(*a).total_cmp(&rank(*b))
                })
        } else {
            None
        };
        let count = if key.local {
            1
        } else if species.seabird() {
            4 + seed as usize % 4
        } else {
            3 + seed as usize % 3
        };
        near_count += usize::from(key.local);
        groups.push(Group {
            key,
            species,
            route,
            count,
            contact,
            state: Behavior::Flight { try_after: 0.0 },
            arrival: 0.0,
        });
    }
    groups
}

fn perches(player: DVec3, forest: &ForestStream, loading: &ModelLoading) -> Vec<DVec3> {
    let Some(models) = &loading.models else {
        return Vec::new();
    };
    let mut contacts: Vec<_> = PatchKey::shade_neighborhood(player.normalize())
        .filter_map(|key| forest.sites(key))
        .flatten()
        .filter(|site| site.position.distance_squared(player) < 200.0_f64.powi(2))
        .flat_map(|&site| models.branch_perches(site))
        .collect();
    contacts.sort_unstable_by(|a, b| {
        a.distance_squared(player)
            .total_cmp(&b.distance_squared(player))
    });
    contacts.truncate(80);
    contacts
}

#[derive(Default)]
pub(super) struct Birds {
    models: Option<[Model; 6]>,
    loading: Option<Task<[Model; 6]>>,
    flight_job: Option<Task<Vec<Group>>>,
    groups: Vec<Group>,
    center: Option<DVec3>,
    inspect: Option<(DVec3, [Pose; 6])>,
    revision: u64,
    last_poll: f64,
    last_report: f64,
}

impl Birds {
    pub(super) fn append(
        &mut self,
        view: &View,
        heights: &SurfaceHeights,
        forest: &ForestStream,
        loading: &ModelLoading,
        out: &mut Vec<PlantPatch>,
    ) {
        let profile = std::env::var("IGOR_BIRD_STATS").as_deref() == Ok("1");
        let start = profile.then(Instant::now);
        let inspect = std::env::var("IGOR_BIRD_INSPECT").as_deref() == Ok("1");
        let now = view.time;
        if self.models.is_none() && self.loading.is_none() {
            self.loading =
                Some(AsyncComputeTaskPool::get().spawn(async { Species::ALL.map(Model::new) }));
        }
        if let Some(models) = self
            .loading
            .as_mut()
            .and_then(|task| block_on(poll_once(task)))
        {
            self.loading = None;
            self.models = Some(models);
        }
        let Some(models) = &self.models else { return };
        let before = out.len();
        if inspect && now > 0.30 {
            if self
                .inspect
                .as_ref()
                .is_none_or(|(eye, _)| eye.distance(view.eye) > 28.0)
            {
                self.inspect = inspection(view, heights).map(|poses| (view.eye, poses));
            }
            if let Some((_, poses)) = self.inspect {
                for (i, pose) in poses.into_iter().enumerate() {
                    let mut pose = pose;
                    pose.position +=
                        pose.position.normalize() * 0.09 * (now * 1.6 + i as f64).sin();
                    pose.bank = 0.075 * (now as f32 * 0.9 + i as f32).sin();
                    append(
                        &models[i],
                        Species::ALL[i],
                        pose,
                        now + i as f64 * 0.21,
                        1.46,
                        1.0,
                        view.eye,
                        out,
                    );
                }
            }
        } else if !inspect
            && view.explorer.length_squared() > 1.0
            && view.eye.distance(view.explorer) < RANGE * 1.4
        {
            let revision = heights.construction_revision();
            let player = view.explorer;
            if self.revision != revision {
                self.revision = revision;
                self.groups.clear();
                self.flight_job = None;
                self.center = None;
            }
            if let Some(next) = self
                .flight_job
                .as_mut()
                .and_then(|task| block_on(poll_once(task)))
            {
                self.flight_job = None;
                if self
                    .center
                    .is_some_and(|center| center.distance(player) < 200.0)
                {
                    let mut old = std::mem::take(&mut self.groups);
                    self.groups = next
                        .into_iter()
                        .map(|mut group| {
                            if let Some(index) = old.iter().position(|old| old.key == group.key) {
                                let old = old.swap_remove(index);
                                group.arrival = old.arrival;
                                group.state = old.state;
                                group.contact = old.contact.or(group.contact);
                            } else {
                                group.arrival = now;
                            }
                            group
                        })
                        .collect();
                }
            }
            let moved = self
                .center
                .is_none_or(|center| center.distance(player) > 96.0);
            if self.flight_job.is_none() && (moved || now > self.last_poll) {
                let waiting_for_perches = self.groups.iter().all(|group| group.contact.is_none());
                let contacts = if moved || waiting_for_perches {
                    perches(player, forest, loading)
                } else {
                    Vec::new()
                };
                if moved || waiting_for_perches && !contacts.is_empty() {
                    let heights = heights.clone();
                    self.flight_job = Some(
                        AsyncComputeTaskPool::get()
                            .spawn(async move { plan(&heights, player, &contacts) }),
                    );
                    self.center = Some(player);
                }
                self.last_poll = now + if moved { 0.55 } else { 3.0 };
            }
            for group in &mut self.groups {
                if view.eye.distance(group.route.center) > RANGE + 145.0 {
                    continue;
                }
                let index = group.species as usize;
                let model = &models[index];
                let lead = group.poses(now, player, model.foot_drop);
                for member in 0..group.count {
                    let pose = if member == 0 {
                        lead
                    } else {
                        group.route.pose(now, member)
                    };
                    let coverage = (1.0
                        - smoothstep(580.0, RANGE as f32, view.eye.distance(pose.position) as f32))
                        * smoothstep(0.0, 0.8, (now - group.arrival) as f32);
                    if coverage > 0.0 {
                        let scale = 0.92 + unit(group.key.seed() ^ member as u32) * 0.17;
                        append(
                            model,
                            group.species,
                            pose,
                            now + member as f64 * 0.19,
                            scale,
                            coverage,
                            view.eye,
                            out,
                        );
                    }
                }
            }
        }
        if let Some(start) = start.filter(|_| now > self.last_report + 1.0) {
            self.last_report = now;
            info!(
                "Colibri birds: {} components, {:.3} ms extract CPU",
                out.len() - before,
                start.elapsed().as_secs_f64() * 1000.0
            );
        }
    }
}

fn inspection(view: &View, heights: &SurfaceHeights) -> Option<[Pose; 6]> {
    let up = view.eye.try_normalize()?;
    let ground = heights.sample(up)?;
    if view.eye.length() - RADIUS - ground > 40.0 {
        return None;
    }
    let front = (view.forward - up * up.dot(view.forward)).try_normalize()?;
    let right = front.cross(up);
    let slope = view.forward.dot(up) / view.forward.dot(front).max(0.5);
    Some(std::array::from_fn(|i| {
        let depth = if i < 3 { 7.6 } else { 8.4 };
        let point = view.eye + front * depth + right * ((i % 3) as f64 - 1.0) * 2.18;
        let up = point.normalize();
        let (floor, _) = floor(heights, up).unwrap_or((ground, false));
        let rows = if i < 3 { 1.27 } else { -0.28 };
        let altitude = (view.eye.length() - RADIUS + depth * slope + rows)
            .max(floor + if i < 3 { 1.80 } else { 0.75 });
        Pose {
            position: up * (RADIUS + altitude),
            heading: (-front + right * 1.32).normalize(),
            resting: 0.0,
            bank: 0.0,
            climb: 0.0,
            effort: 0.40,
        }
    }))
}

fn append(
    model: &Model,
    species: Species,
    pose: Pose,
    time: f64,
    scale: f32,
    coverage: f32,
    eye: DVec3,
    out: &mut Vec<PlantPatch>,
) {
    let body = pose.rotation();
    let detailed = smoothstep(
        0.025,
        0.042,
        model.span * scale / eye.distance(pose.position).max(0.1) as f32,
    );
    let wing_phase = (time * f64::from(species.flap_rate()) * TAU) as f32;
    let stroke = wing_phase.sin();
    let tuck = pose.resting;
    let flying = 1.0 - tuck;
    let head_yaw =
        (time * (if tuck > 0.5 { 1.4 } else { 3.1 })).sin() as f32 * (0.10 + 0.29 * tuck);
    let tail_pitch = -0.14 - stroke * pose.effort * 0.15 + 0.44 * tuck;
    let tail = Quat::from_euler(EulerRot::XYZ, tail_pitch, -pose.bank * 0.33, stroke * 0.055);
    let mut part =
        |geometry: &Arc<PlantGeometry>, offset: Vec3, local: Quat, size: Vec3, weight: f32| {
            let amount = coverage * weight;
            if amount > 0.0 {
                out.push(PlantPatch {
                    anchor: (pose.position + (body * (offset * scale)).as_dvec3()).to_array(),
                    rotation: (body * local).to_array(),
                    scale: (size * scale).to_array(),
                    phase: 0.0,
                    instance_wind: false,
                    geometry: Arc::clone(geometry),
                    coverage: amount,
                });
            }
        };
    part(&model.body, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE, 1.0);
    part(
        &model.head,
        model.head_root,
        Quat::from_euler(
            EulerRot::XYZ,
            0.10 * tuck - 0.36 * pose.climb,
            head_yaw,
            0.0,
        ),
        Vec3::ONE,
        1.0,
    );
    if detailed > 0.0 {
        part(
            &model.feet,
            model.foot_root,
            Quat::from_rotation_x(1.37 * flying),
            Vec3::ONE,
            detailed.max(tuck),
        );
    }
    part(
        &model.tail_fan,
        model.tail_root,
        tail,
        Vec3::ONE,
        1.0 - detailed,
    );
    if detailed > 0.0 {
        for feather in model.tail_feathers {
            let fan = feather.sweep
                + (feather.sweep - std::f32::consts::FRAC_PI_2) * flying * pose.effort * 0.40;
            part(
                &model.tail,
                model.tail_root + tail * feather.root,
                tail * Quat::from_rotation_y(fan),
                Vec3::new(feather.length, feather.width, feather.width),
                detailed,
            );
        }
    }
    for side in [-1.0, 1.0] {
        let mirror = Vec3::new(side, 1.0, 1.0);
        let hinge = model.wing_root * mirror;
        let flap = (0.08 + stroke * (0.24 + 0.81 * pose.effort)) * flying - tuck * 0.20;
        let sweep = (0.09 + 0.17 * (1.0 - stroke) * pose.effort) * flying + tuck * 1.40;
        let feather_pitch = -0.27 * wing_phase.cos() * pose.effort * flying + tuck * 0.67;
        let wing = Quat::from_rotation_y(side * sweep)
            * Quat::from_rotation_z(side * flap)
            * Quat::from_rotation_x(feather_pitch);
        part(&model.wing, hinge, wing, mirror, 1.0 - detailed);
        part(&model.coverts, hinge, wing, mirror, detailed);
        if detailed > 0.0 {
            for (i, feather) in model.primaries.into_iter().enumerate() {
                let delay = wing_phase - i as f32 * 0.18;
                let fold = (1.0 + delay.cos()) * 0.11 * pose.effort * flying + tuck * 0.30;
                let twist = Quat::from_rotation_y(side * (feather.sweep - fold))
                    * Quat::from_rotation_x(0.16 * delay.sin() * flying + tuck * 0.09);
                part(
                    &model.primary,
                    hinge + wing * (feather.root * mirror),
                    wing * twist,
                    Vec3::new(side * feather.length, feather.width, feather.width),
                    detailed,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approach_and_departure_reach_their_endpoints() {
        let start = DVec3::Y * (RADIUS + 13.0);
        let end = DVec3::Y * (RADIUS + 6.0) + DVec3::X * 14.0;
        for landing in [false, true] {
            let a = transition(start, end, DVec3::Z, DVec3::X, 0.0, landing);
            let b = transition(start, end, DVec3::Z, DVec3::X, 1.0, landing);
            assert!(a.position.distance(start) < 1e-8 && b.position.distance(end) < 1e-8);
            assert_eq!(a.resting < b.resting, landing);
        }
    }

    #[test]
    fn a_perched_bird_takes_off_when_the_explorer_approaches() {
        let at = DVec3::Y * (RADIUS + 9.0);
        let up = DVec3::Y;
        let mut group = Group {
            key: Cell::new(up, true),
            species: Species::Scarlet,
            route: Route {
                center: at + up * 12.0,
                up,
                east: DVec3::X,
                north: DVec3::Z,
                radius: 25.0,
                speed: 8.0,
                phase: 0.3,
            },
            count: 1,
            contact: Some(at),
            arrival: 0.0,
            state: Behavior::Perched {
                at,
                heading: DVec3::Z,
                until: 30.0,
            },
        };
        let distant = at + DVec3::Z * (DISTURBANCE + 3.0);
        assert_eq!(group.poses(1.0, distant, 0.17).position, at);
        let near = at - up * 9.0;
        group.poses(2.0, near, 0.17);
        assert!(matches!(group.state, Behavior::Takeoff { .. }));
        assert!(group.poses(3.1, near, 0.17).position.distance(at) > 4.0);
        group.poses(4.7, near, 0.17);
        assert!(matches!(group.state, Behavior::Flight { .. }));
    }

    #[test]
    fn habitat_plan_is_deterministic_and_bounded() {
        let assets = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets"));
        let heights = SurfaceHeights::load(&assets);
        let up = world_core::coordinates::terrain_aligned_direction(
            world_regions::PALM_COAST_REGION.spawn.direction,
        );
        let player = up * (RADIUS + heights.sample(up).unwrap() + 2.0);
        let a = plan(&heights, player, &[]);
        let b = plan(&heights, player, &[]);
        assert!(!a.is_empty() && a.len() <= MAX_GROUPS);
        assert!(a.iter().any(|group| group.count >= 3));
        for (one, other) in a.iter().zip(b) {
            assert_eq!(one.key, other.key);
            let pose = one.route.pose(20.0, 0);
            let ground = floor(&heights, pose.position.normalize()).unwrap().0;
            assert!(pose.position.length() - RADIUS > ground + 1.0);
        }
    }
}
