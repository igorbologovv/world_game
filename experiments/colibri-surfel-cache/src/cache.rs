use std::collections::{HashMap, HashSet};

use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3};

pub const ANCHORS: u32 = 1024;
// Prefixes: coarse, medium, litter refinement, close botanical moss.
// Layers 16..20 refine litter; layers 20..64 refine moss without touching it.
pub const LAYERS: [u32; 4] = [1, 4, 20, 64];
pub const PAGE_SAMPLES: u32 = ANCHORS * LAYERS[3];
pub const RECORD_BYTES: u64 = 16;
pub const PAGE_BYTES: u64 = PAGE_SAMPLES as u64 * RECORD_BYTES;
pub const MAX_VISIBLE: usize = 180;
pub const MAX_JOBS: usize = 384;
const SETTLE_FRAMES: u64 = 12;
const EVICT_AGE: u64 = 14;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Patch {
    pub x: i32,
    pub z: i32,
}

impl Patch {
    fn center(self) -> Vec2 {
        Vec2::new(self.x as f32 + 0.5, self.z as f32 + 0.5)
    }
}

#[derive(Clone, Copy)]
pub struct Camera {
    pub eye: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub velocity: Vec3,
    pub angular: Vec2,
}

impl Camera {
    pub fn forward(self) -> Vec3 {
        Vec3::new(
            self.yaw.sin() * self.pitch.cos(),
            self.pitch.sin(),
            -self.yaw.cos() * self.pitch.cos(),
        )
    }

    fn predicted(self, seconds: f32) -> Self {
        Self {
            eye: self.eye + self.velocity * seconds,
            yaw: self.yaw + (self.angular.x * seconds).clamp(-1.35, 1.35),
            pitch: (self.pitch + self.angular.y * seconds).clamp(-1.43, 1.43),
            ..self
        }
    }
}

pub const VFOV: f32 = 53.0_f32.to_radians();

#[derive(Clone, Copy, Debug)]
pub struct Demand {
    pub patch: Patch,
    pub lod: usize,
    pub layers: f32,
    pub opacity: f32,
    pub priority: f32,
    pub visible: bool,
    pub safety: bool,
}

fn inside(camera: Camera, point: Vec3, aspect: f32, radius: f32) -> bool {
    let relative = point - camera.eye;
    let axis = camera.forward();
    let right = axis.cross(Vec3::Y).normalize_or_zero();
    let up = right.cross(axis);
    let z = relative.dot(axis);
    let tang = (VFOV * 0.5).tan();
    z > -radius
        && relative.dot(right).abs() <= z * tang * aspect + radius * (1.0 + tang * aspect)
        && relative.dot(up).abs() <= z * tang + radius * (1.0 + tang)
}

/// Metre-grid candidates use the actual frustum plus three predictive views.
/// Visible work always ranks ahead of speculative work.
pub fn demand(camera: Camera, size: i32, width: u32, height: u32, predict: bool) -> Vec<Demand> {
    let aspect = width as f32 / height as f32;
    let focal = height as f32 * 0.5 / (VFOV * 0.5).tan();
    let range = (focal * 0.016 / 1.0).clamp(7.0, 20.0);
    let center = camera.eye.xz();
    let scan = (range + 5.0).ceil() as i32;
    let lo = -(size / 2);
    let hi = lo + size;
    let (cx, cz) = (center.x.floor() as i32, center.y.floor() as i32);
    let views = [
        camera.predicted(0.17),
        camera.predicted(0.39),
        camera.predicted(0.66),
    ];
    let mut items = Vec::new();
    for x in (cx - scan).max(lo)..(cx + scan + 1).min(hi) {
        for z in (cz - scan).max(lo)..(cz + scan + 1).min(hi) {
            let patch = Patch { x, z };
            let pos = patch.center();
            let point = Vec3::new(pos.x, 0.08, pos.y);
            let d = (point - camera.eye).length();
            let visible = d < range && inside(camera, point, aspect, 0.83);
            let safety = predict && d < 2.9;
            let mut prediction = None::<(usize, f32)>;
            if predict && !visible {
                for (i, view) in views.iter().enumerate() {
                    let distance = (point - view.eye).length();
                    if distance < range && inside(*view, point, aspect, 0.94) {
                        prediction = Some((i, distance));
                        break;
                    }
                }
            }
            if !visible && !safety && prediction.is_none() {
                continue;
            }
            let score_distance = prediction.map_or(d, |(_, predicted)| d.min(predicted + 0.45));
            let pixels = focal * 0.024 / score_distance.max(0.46);
            let layers = if !visible && safety && prediction.is_none() {
                1.0
            } else if pixels <= 4.0 {
                (1.0 + (pixels - 1.25) * 3.0 / 2.75).clamp(1.0, 4.0)
            } else if pixels <= 10.5 {
                (4.0 + (pixels - 4.0) * 16.0 / 6.5).clamp(4.0, 20.0)
            } else {
                (20.0 + (pixels - 10.5) * 44.0 / 17.5).clamp(20.0, LAYERS[3] as f32)
            };
            let lod = if layers > 20.0 {
                3
            } else if layers > 4.0 {
                2
            } else {
                usize::from(layers > 1.0)
            };
            let opacity = ((range - d) / (range * 0.29)).clamp(0.0, 1.0);
            let importance = if visible {
                300.0
            } else if safety {
                175.0
            } else {
                105.0 - 8.0 * prediction.unwrap().0 as f32
            };
            items.push(Demand {
                patch,
                lod,
                layers,
                opacity,
                visible,
                safety,
                priority: importance - 4.8 * score_distance,
            });
        }
    }
    items.sort_unstable_by(|a, b| {
        b.priority
            .total_cmp(&a.priority)
            .then(a.patch.cmp(&b.patch))
    });
    let visible_count = items.iter().take_while(|d| d.visible).count();
    if visible_count > MAX_VISIBLE {
        let last = items[MAX_VISIBLE - 1].patch.center();
        let limit = (Vec3::new(last.x, 0.08, last.y) - camera.eye).length();
        // Blend into the bed before the distance cap, including when a broad
        // frustum reaches the patch draw budget earlier than the normal range.
        for item in &mut items[..MAX_VISIBLE] {
            let p = item.patch.center();
            let d = (Vec3::new(p.x, 0.08, p.y) - camera.eye).length();
            item.opacity = item
                .opacity
                .min(((limit - d) / (limit * 0.21)).clamp(0.0, 1.0));
        }
        items.drain(MAX_VISIBLE..visible_count);
    }
    items.truncate(MAX_JOBS);
    items
}

trait Xz {
    fn xz(self) -> Vec2;
}

impl Xz for Vec3 {
    fn xz(self) -> Vec2 {
        Vec2::new(self.x, self.z)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Job {
    pub x: i32,
    pub z: i32,
    pub base: u32,
    pub first_layer: u32,
    pub end_layer: u32,
    pub _pad: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Draw {
    pub x: i32,
    pub z: i32,
    pub base: u32,
    pub layers: f32,
    pub opacity: f32,
    pub _pad: [f32; 3],
}

pub struct DrawPage {
    pub slot: usize,
    pub layers: u32,
    pub data: Draw,
}

pub struct BuildPage {
    pub slot: usize,
    pub job: Job,
}

#[derive(Default)]
pub struct Plan {
    pub builds: Vec<BuildPage>,
    pub draws: Vec<DrawPage>,
    pub hits: u32,
    pub queries: u32,
    pub waiting: u32,
    pub evicted: u32,
    pub resident_bytes: u64,
    pub resident_pages: usize,
    pub selected_bytes: u64,
    pub selected_patches: u32,
    pub rebuilt_slots: u32,
    pub prefetched: u32,
}

#[derive(Clone, Copy)]
struct Resident {
    patch: Patch,
    lod: usize,
    requested: u64,
    referenced: u64,
    drawn: u64,
    birth: u64,
    upgrade: u64,
    old_layers: u32,
}

/// One entry per stable world patch. A higher resident tier satisfies all
/// lower keys through an exact prefix, with no view-dependent cache identity.
pub struct Cache {
    slots: Vec<Option<Resident>>,
    lookup: HashMap<Patch, usize>,
    instanced: bool,
}

impl Cache {
    pub fn new(pages: usize, instanced: bool) -> Self {
        Self {
            slots: vec![None; pages],
            lookup: HashMap::new(),
            instanced,
        }
    }

    fn acquire(
        &self,
        desired: &HashSet<Patch>,
        frame: u64,
        completed: u64,
        urgent: bool,
    ) -> Option<usize> {
        if let Some(slot) = self.slots.iter().position(Option::is_none) {
            return Some(slot);
        }
        let age = if urgent { EVICT_AGE / 2 } else { EVICT_AGE };
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, value)| {
                let old = value.as_ref()?;
                if old.referenced > completed {
                    return None;
                }
                let retired = self.lookup.get(&old.patch) != Some(&i);
                let reuse_prediction = urgent && frame.saturating_sub(old.drawn) >= age;
                if !retired
                    && (desired.contains(&old.patch)
                        || (!reuse_prediction && frame.saturating_sub(old.requested) < age))
                {
                    return None;
                }
                Some((!retired, old.drawn, old.requested, i))
            })
            .min()
            .map(|(_, _, _, i)| i)
    }

    pub fn plan(
        &mut self,
        demands: &[Demand],
        frame: u64,
        completed: u64,
        max_jobs: usize,
        max_samples: u32,
    ) -> Plan {
        let mut out = Plan::default();
        let wanted = &demands[..demands.len().min(self.slots.len().saturating_sub(2).max(1))];
        let protected: HashSet<_> = wanted.iter().map(|entry| entry.patch).collect();
        let visible_or_safe: HashSet<_> = wanted
            .iter()
            .filter(|d| d.visible || d.safety)
            .map(|entry| entry.patch)
            .collect();
        for demand in wanted {
            let old_slot = self.lookup.get(&demand.patch).copied();
            let old = old_slot.and_then(|slot| self.slots[slot]);
            let lod = if self.instanced { 0 } else { demand.lod };
            let hit = old.is_some_and(|o| o.lod >= lod);
            if demand.visible {
                out.queries += 1;
                out.hits += u32::from(hit);
            }
            if let Some(slot) = old_slot {
                self.slots[slot].as_mut().unwrap().requested = frame;
            }
            let urgent = demand.visible || demand.safety;
            if hit
                || out.builds.len() >= max_jobs
                || (!urgent && out.prefetched as usize >= max_jobs.div_ceil(3))
            {
                continue;
            }
            let write_in_place = old.is_some_and(|o| o.referenced <= completed);
            let start = if write_in_place {
                LAYERS[old.unwrap().lod]
            } else {
                0
            };
            let end = LAYERS[lod];
            let work = (end - start) * ANCHORS;
            if out.rebuilt_slots + work > max_samples {
                continue;
            }
            let slot = if write_in_place {
                old_slot
            } else {
                self.acquire(
                    if urgent { &visible_or_safe } else { &protected },
                    frame,
                    completed,
                    urgent,
                )
            };
            let Some(slot) = slot else { continue };
            if !write_in_place && let Some(previous) = self.slots[slot] {
                if self.lookup.get(&previous.patch) == Some(&slot) {
                    self.lookup.remove(&previous.patch);
                }
                out.evicted += 1;
            }
            self.slots[slot] = Some(Resident {
                patch: demand.patch,
                lod,
                requested: frame,
                referenced: frame,
                drawn: old.map_or(frame, |o| o.drawn),
                birth: old.map_or(frame, |o| o.birth),
                upgrade: frame,
                old_layers: old.map_or(1, |o| LAYERS[o.lod]),
            });
            self.lookup.insert(demand.patch, slot);
            out.builds.push(BuildPage {
                slot,
                job: Job {
                    x: demand.patch.x,
                    z: demand.patch.z,
                    base: 0,
                    first_layer: start,
                    end_layer: end,
                    _pad: [0; 3],
                },
            });
            out.rebuilt_slots += work;
            out.prefetched += u32::from(!demand.visible);
        }
        for demand in demands.iter().filter(|d| d.visible) {
            out.selected_patches += 1;
            let Some(&slot) = self.lookup.get(&demand.patch) else {
                out.waiting += 1;
                continue;
            };
            let resident = self.slots[slot].as_mut().unwrap();
            let max_layers = LAYERS[resident.lod];
            out.waiting += u32::from(!self.instanced && resident.lod < demand.lod);
            resident.referenced = frame;
            resident.drawn = frame;
            let arrival = eased_age(frame, resident.birth);
            let layers = if self.instanced {
                demand.layers
            } else {
                let t = eased_age(frame, resident.upgrade);
                let rising =
                    resident.old_layers as f32 + t * (max_layers - resident.old_layers) as f32;
                demand.layers.min(rising)
            };
            let rounded = if self.instanced {
                1
            } else {
                layers.ceil() as u32
            };
            out.selected_bytes += u64::from(rounded * ANCHORS) * RECORD_BYTES;
            out.draws.push(DrawPage {
                slot,
                layers: rounded,
                data: Draw {
                    x: demand.patch.x,
                    z: demand.patch.z,
                    base: 0,
                    layers,
                    opacity: demand.opacity * arrival,
                    _pad: [0.0; 3],
                },
            });
        }
        for resident in self.slots.iter().flatten() {
            out.resident_pages += 1;
            out.resident_bytes += u64::from(LAYERS[resident.lod] * ANCHORS) * RECORD_BYTES;
        }
        out
    }
}

fn eased_age(frame: u64, birth: u64) -> f32 {
    let t = (frame.saturating_sub(birth) as f32 / SETTLE_FRAMES as f32).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Identical visible requests and tiers, rebuilt into fixed scratch pages on
/// every frame. Scratch is overwritten only on the same ordered GPU queue.
pub fn uncached(demands: &[Demand]) -> Plan {
    let mut out = Plan::default();
    for (slot, d) in demands.iter().filter(|d| d.visible).enumerate() {
        let end = LAYERS[d.lod];
        out.builds.push(BuildPage {
            slot,
            job: Job {
                x: d.patch.x,
                z: d.patch.z,
                base: 0,
                first_layer: 0,
                end_layer: end,
                _pad: [0; 3],
            },
        });
        out.draws.push(DrawPage {
            slot,
            layers: d.layers.ceil() as u32,
            data: Draw {
                x: d.patch.x,
                z: d.patch.z,
                base: 0,
                layers: d.layers,
                opacity: d.opacity,
                _pad: [0.0; 3],
            },
        });
        out.rebuilt_slots += end * ANCHORS;
        out.selected_bytes += (d.layers.ceil() as u64 * u64::from(ANCHORS)) * RECORD_BYTES;
    }
    out.selected_patches = out.draws.len() as u32;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(x: i32, lod: usize) -> Demand {
        Demand {
            patch: Patch { x, z: -7 },
            lod,
            layers: LAYERS[lod] as f32,
            opacity: 1.0,
            visible: true,
            safety: false,
            priority: 1.0,
        }
    }

    #[test]
    fn revisiting_and_downgrading_use_resident_prefixes() {
        let mut cache = Cache::new(8, false);
        assert_eq!(
            cache.plan(&[d(1, 2)], 1, 0, 8, PAGE_SAMPLES).builds.len(),
            1
        );
        for f in 2..40 {
            let plan = cache.plan(&[d(1, f as usize % 3)], f, f - 1, 8, PAGE_SAMPLES);
            assert_eq!(plan.builds.len(), 0);
            assert_eq!(plan.hits, 1);
        }
    }

    #[test]
    fn cannot_evict_or_upgrade_a_page_referenced_in_flight() {
        let mut cache = Cache::new(1, false);
        let one = cache.plan(&[d(1, 0)], 1, 0, 8, PAGE_SAMPLES);
        assert_eq!(one.builds.len(), 1);
        assert!(
            cache
                .plan(&[d(2, 0)], 30, 0, 8, PAGE_SAMPLES)
                .builds
                .is_empty()
        );
        let next = cache.plan(&[d(2, 0)], 31, 1, 8, PAGE_SAMPLES);
        assert_eq!(next.evicted, 1);
        assert!(
            cache
                .plan(&[d(2, 2)], 32, 1, 8, PAGE_SAMPLES)
                .builds
                .is_empty()
        );
        let upgrade = cache.plan(&[d(2, 2)], 33, 32, 8, PAGE_SAMPLES);
        assert_eq!(upgrade.builds[0].job.first_layer, 1);
        assert_eq!(upgrade.builds[0].job.end_layer, LAYERS[2]);
    }

    #[test]
    fn budget_and_hysteresis_are_enforced() {
        let mut cache = Cache::new(1, false);
        assert!(cache.plan(&[d(0, 2)], 1, 0, 4, 4096).builds.is_empty());
        cache.plan(&[d(0, 0)], 2, 1, 4, PAGE_SAMPLES);
        assert!(
            cache
                .plan(&[d(1, 0)], 3, 2, 4, PAGE_SAMPLES)
                .builds
                .is_empty()
        );
        assert_eq!(cache.plan(&[d(1, 0)], 20, 2, 4, PAGE_SAMPLES).evicted, 1);
        assert_eq!(cache.lookup.len(), 1);
    }

    #[test]
    fn angular_prediction_favors_the_turn_direction() {
        let camera = Camera {
            eye: Vec3::new(0.0, 1.1, 0.0),
            yaw: 0.0,
            pitch: -0.25,
            velocity: Vec3::ZERO,
            angular: Vec2::new(2.5, 0.0),
        };
        let items = demand(camera, 50, 1920, 1080, true);
        let speculative: Vec<_> = items.iter().filter(|d| !d.safety && !d.visible).collect();
        assert!(!speculative.is_empty());
        assert!(speculative.iter().filter(|d| d.patch.x > 0).count() > speculative.len() * 3 / 4);
    }
}
