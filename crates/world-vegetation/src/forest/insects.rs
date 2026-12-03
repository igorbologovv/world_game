//! Local insect populations rendered by the Colibri plant point pass.

mod flight;
mod model;

use std::{f32::consts::TAU, sync::Arc};

use bevy::{
    math::DVec3,
    prelude::*,
    tasks::{block_on, poll_once, AsyncComputeTaskPool, Task},
};
use igor_renderer::plant_gpu::{PlantGeometry, PlantPatch};
use world_core::SurfaceHeights;

use super::ground_cover::{self, GroundCover};
use flight::{range, Flight, Plan, Pose};
use model::{hash, Kind, Models};

pub(super) fn bees_enabled() -> bool {
    std::env::var("IGOR_BEES").as_deref() == Ok("1")
}

pub(super) fn dragonflies_enabled() -> bool {
    std::env::var("IGOR_DRAGONFLIES").as_deref() == Ok("1")
}

#[derive(Default)]
pub(super) struct Fauna {
    bees: Option<Population>,
    dragonflies: Option<Population>,
}

pub(super) struct View {
    pub(super) eye: DVec3,
    pub(super) explorer: DVec3,
    pub(super) forward: DVec3,
    pub(super) time: f64,
}

impl Fauna {
    pub(super) fn append(
        &mut self,
        view: View,
        heights: &SurfaceHeights,
        cover: &GroundCover,
        out: &mut Vec<PlantPatch>,
    ) {
        for (enabled, kind, slot) in [
            (bees_enabled(), Kind::Bee, &mut self.bees),
            (
                dragonflies_enabled(),
                Kind::Dragonfly,
                &mut self.dragonflies,
            ),
        ] {
            if enabled {
                slot.get_or_insert_with(|| Population::new(kind))
                    .append(&view, heights, cover, out);
            }
        }
    }
}

struct Population {
    kind: Kind,
    inspect: bool,
    models: Option<Models>,
    building_models: Option<Task<Models>>,
    flights: Vec<Flight>,
    planning: Option<Task<Vec<Flight>>>,
    last_center: Option<DVec3>,
    next_plan: f64,
    revision: u64,
    sequence: u32,
}

impl Population {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            inspect: std::env::var("IGOR_INSECT_INSPECT").as_deref() == Ok("1"),
            models: None,
            building_models: Some(
                AsyncComputeTaskPool::get().spawn(async move { Models::new(kind) }),
            ),
            flights: Vec::new(),
            planning: None,
            last_center: None,
            next_plan: 0.0,
            revision: 0,
            sequence: 0,
        }
    }

    fn append(
        &mut self,
        view: &View,
        heights: &SurfaceHeights,
        cover: &GroundCover,
        out: &mut Vec<PlantPatch>,
    ) {
        let now = view.time;
        if self.inspect && now < 0.25 {
            return;
        }
        let center = if self.inspect {
            view.eye
        } else {
            view.explorer
        };
        let reach = range(self.kind);
        if view.eye.distance(center) > reach * 2.0 {
            return;
        }

        let revision = heights.construction_revision();
        if self.revision != revision
            || (self.inspect && self.last_center.is_some_and(|p| p.distance(center) > 18.0))
        {
            self.revision = revision;
            self.flights.clear();
            self.planning = None;
            self.next_plan = now;
            self.last_center = None;
        }
        if let Some(new) = self
            .building_models
            .as_mut()
            .and_then(|task| block_on(poll_once(task)))
        {
            let name = match self.kind {
                Kind::Bee => "bees",
                Kind::Dragonfly => "dragonflies",
            };
            info!(
                "Colibri {name}: {} shared procedural variants",
                new.bodies.len()
            );
            self.models = Some(new);
            self.building_models = None;
        }
        if let Some(new) = self
            .planning
            .as_mut()
            .and_then(|task| block_on(poll_once(task)))
        {
            let any = !new.is_empty();
            self.flights
                .extend(new.into_iter().filter_map(|mut flight| {
                    (flight.center.distance(center) < reach).then(|| {
                        flight.born = now;
                        flight
                    })
                }));
            self.planning = None;
            self.next_plan = now + if any { 0.60 } else { 3.0 };
        }

        self.flights.retain(|flight| {
            now - flight.born < flight.lifetime && flight.center.distance(center) < reach + 9.0
        });
        let cap = match self.kind {
            Kind::Bee => 14,
            Kind::Dragonfly => 12,
        };
        let moving = self
            .last_center
            .is_none_or(|old| old.distance(center) > 12.0);
        let needs_plan = if self.inspect {
            self.flights.is_empty()
        } else {
            self.flights.len() < cap
        };
        if self.planning.is_none() && needs_plan && (now >= self.next_plan || moving) {
            self.sequence = self.sequence.wrapping_add(1);
            let cell = (center / 7.0).floor().as_ivec3().as_uvec3();
            let seed =
                hash(cell.x ^ cell.y.rotate_left(11) ^ cell.z.rotate_left(22) ^ self.sequence);
            let blooms = if self.kind == Kind::Bee && !self.inspect {
                ground_cover::blooms_near(cover, center, reach + 2.0)
            } else {
                Vec::new()
            };
            let plan = Plan {
                kind: self.kind,
                eye: center,
                forward: view.forward,
                inspect: self.inspect,
                seed,
                blooms,
                existing: self.flights.iter().map(|f| (f.center, f.variant)).collect(),
            };
            let heights = heights.clone();
            self.planning =
                Some(AsyncComputeTaskPool::get().spawn(async move { plan.build(&heights) }));
            self.last_center = Some(center);
        }

        let Some(models) = &self.models else {
            return;
        };
        for flight in &self.flights {
            if view.eye.distance(flight.center) > reach + 13.0 {
                continue;
            }
            let pose = flight.pose(self.kind, now);
            let age = now - flight.born;
            let distance = view
                .eye
                .distance(pose.position)
                .max(center.distance(pose.position));
            let fade = (1.0 - ((distance - reach * 0.70) / (reach * 0.30)).clamp(0.0, 1.0))
                * (age / 0.85).clamp(0.0, 1.0)
                * ((flight.lifetime - age) / 1.1).clamp(0.0, 1.0);
            if fade > 0.0 {
                self.draw_flight(flight, pose, models, age, fade as f32, out);
            }
        }
    }

    fn draw_flight(
        &self,
        flight: &Flight,
        pose: Pose,
        models: &Models,
        age: f64,
        coverage: f32,
        out: &mut Vec<PlantPatch>,
    ) {
        let model = &models.bodies[flight.variant];
        let bee = self.kind == Kind::Bee;
        let scale = flight.scale;
        let mut append = |geometry: &Arc<PlantGeometry>, offset: Vec3, local: Quat, side: f32| {
            out.push(PlantPatch {
                anchor: (pose.position + (pose.rotation * (offset * scale)).as_dvec3()).to_array(),
                rotation: (pose.rotation * local).to_array(),
                scale: [side * scale, scale, scale],
                phase: 0.0,
                instance_wind: false,
                geometry: Arc::clone(geometry),
                coverage,
            });
        };
        let [head, abdomen, legs, wing] = model.hinges;
        let motion = age as f32 + flight.variant as f32 * 0.68;
        let doing = 1.0 - pose.resting;
        append(&model.thorax, Vec3::ZERO, Quat::IDENTITY, 1.0);
        append(
            &model.head,
            head,
            Quat::from_rotation_y(0.12 * (motion * 4.1).sin() * doing),
            1.0,
        );
        append(
            &model.abdomen,
            abdomen,
            Quat::from_euler(
                EulerRot::XYZ,
                0.07 * (motion * 6.0).sin() * doing + pose.energy * 0.14,
                0.11 * (motion * 4.3).sin() * doing,
                0.0,
            ),
            1.0,
        );
        let leg_tuck = if bee { -0.75 } else { -1.02 };
        append(
            &model.legs,
            legs,
            Quat::from_rotation_x((leg_tuck - 0.11 * pose.energy) * doing),
            1.0,
        );
        let frequency = if self.inspect {
            if bee {
                3.2
            } else {
                2.6
            }
        } else if bee {
            25.0 + flight.variant as f32 * 1.5
        } else {
            18.0 + flight.variant as f32 * 1.2
        };
        let phase = motion * frequency * TAU + 0.68 * (motion * 7.4).sin();
        for (i, geometry) in models.wings.iter().enumerate() {
            let hind = i == 1;
            let root = wing
                + Vec3::NEG_Z
                    * if hind {
                        if bee {
                            0.0105
                        } else {
                            0.015
                        }
                    } else {
                        0.0
                    };
            let beat = phase - i as f32 * (if bee { 0.42 } else { 1.15 });
            let amplitude = (if bee { 0.92 } else { 0.64 }) + pose.energy * 0.17;
            let flap = (0.12 + amplitude * beat.sin()) * doing + pose.resting * 0.22;
            let feather = 0.35 * beat.cos() * doing;
            let sweep = if hind { 0.12 } else { -0.08 };
            for side in [-1.0, 1.0] {
                let offset = Vec3::new(side * root.x, root.y, root.z);
                let rotation = Quat::from_rotation_y(side * (sweep + pose.resting * 0.91))
                    * Quat::from_rotation_z(side * flap)
                    * Quat::from_rotation_x(feather);
                append(geometry, offset, rotation, side);
            }
        }
    }
}
