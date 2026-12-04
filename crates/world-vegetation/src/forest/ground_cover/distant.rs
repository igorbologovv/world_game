//! Cached point clusters for ground plants beyond the detailed patch stream.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use bevy::{
    math::{DVec2, DVec3},
    prelude::*,
    tasks::{block_on, poll_once, AsyncComputeTaskPool, Task},
};
use igor_renderer::plant_gpu::{PlantGeometry, PlantPatch, PlantPoint};
use world_core::{
    planet::RADIUS,
    runtime::{GridTransform, ReferenceFrames, WorldCamera, WorldMovement},
    SurfaceHeights,
};

use super::{
    ecology,
    plant_assets::{Library, PlantAssets},
    visit_background, BackgroundKind, Patch, Plant, CELLS,
};
use crate::forest::{plant_points, point_model::hash, tangent_basis, MeshBuilder, Random};

// The same patches used by the detailed renderer are grouped for transport
// and culling. None of the small source templates needs a GPU instance.
const SIDE: u32 = 6;
const MAX_TILES: usize = 240;
const MAX_POINTS_PER_TILE: usize = 16_384;
const MAX_JOBS: usize = 6;
const MAX_REACH: f32 = 2_100.0;
const VIEW_PADDING: f32 = 122.0;
const SAMPLE_SPACING: f64 = 58.0;
pub(in crate::forest) const DETAIL_BLEND: [f32; 2] = [66.0, 110.0];

pub(super) fn enabled() -> bool {
    plant_points::enabled() && super::horizon::enabled()
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<GroundClusters>();
    if enabled() {
        app.add_systems(Update, stream.after(WorldMovement));
    }
}

pub(in crate::forest) fn reach(focal: f32) -> f32 {
    (focal * 2.03).min(MAX_REACH)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd, Debug)]
struct TileKey(Patch);

impl TileKey {
    fn at(direction: DVec3) -> Self {
        Self::of_patch(Patch::at(direction))
    }

    fn of_patch(patch: Patch) -> Self {
        Self(Patch {
            x: patch.x / SIDE * SIDE,
            y: patch.y / SIDE * SIDE,
            ..patch
        })
    }

    fn center(self) -> DVec3 {
        let n = CELLS as u32;
        self.0.direction(DVec2::new(
            f64::from(SIDE.min(n - self.0.x)) * 0.5,
            f64::from(SIDE.min(n - self.0.y)) * 0.5,
        ))
    }

    fn patches(self) -> impl Iterator<Item = Patch> {
        let p = self.0;
        let n = CELLS as u32;
        (p.y..(p.y + SIDE).min(n))
            .flat_map(move |y| (p.x..(p.x + SIDE).min(n)).map(move |x| Patch { x, y, ..p }))
    }

    fn seed(self) -> u32 {
        (self.0.seed() ^ self.0.seed().rotate_right(19)) as u32
    }
}

struct CameraView {
    eye: DVec3,
    direction: Vec3,
    right: Vec3,
    up: Vec3,
    clip: Vec2,
    reach: f32,
}

impl CameraView {
    fn new(eye: DVec3, rotation: Quat, camera: &Camera, projection: &Projection) -> Self {
        let viewport = camera
            .physical_viewport_size()
            .unwrap_or(UVec2::new(1280, 720))
            .as_vec2();
        let projection = projection.get_clip_from_view();
        let clip = Vec2::new(projection.x_axis.x, projection.y_axis.y).abs();
        Self {
            eye,
            direction: rotation * Vec3::NEG_Z,
            right: rotation * Vec3::X,
            up: rotation * Vec3::Y,
            clip,
            reach: reach((clip * viewport).max_element() * 0.5),
        }
    }

    fn priority(&self, center: DVec3) -> Option<f32> {
        let delta = (center - self.eye).as_vec3();
        let length = delta.length();
        let z = delta.dot(self.direction);
        let x = delta.dot(self.right).abs() * self.clip.x;
        let y = delta.dot(self.up).abs() * self.clip.y;
        let edge = (x - z).max(y - z);
        let margin = VIEW_PADDING * (1.0 + self.clip.max_element().powi(2)).sqrt();
        (length <= self.reach + VIEW_PADDING && edge <= margin)
            .then_some(length + (edge - VIEW_PADDING).max(0.0) * 2.0)
    }
}

#[derive(Resource, Default)]
pub(in crate::forest) struct GroundClusters {
    tiles: HashMap<TileKey, TileState>,
    order: Vec<TileKey>,
    last_view: Option<CameraView>,
    catalogue: Option<Arc<Templates>>,
    revision: u64,
    next_plan: f64,
}

enum TileState {
    Pending(Task<Option<PlantPatch>>),
    Ready(PlantPatch),
    Empty,
}

impl GroundClusters {
    pub(in crate::forest) fn append(&self, out: &mut Vec<PlantPatch>) {
        out.extend(self.order.iter().filter_map(|key| {
            if let Some(TileState::Ready(patch)) = self.tiles.get(key) {
                Some(patch.clone())
            } else {
                None
            }
        }));
    }

    pub(super) fn arrival(&self, key: Patch) -> f32 {
        match self.tiles.get(&TileKey::of_patch(key)) {
            Some(TileState::Ready(patch)) => patch.coverage,
            _ => 0.0,
        }
    }
}

fn stream(
    time: Res<Time>,
    mut clusters: ResMut<GroundClusters>,
    library: Res<PlantAssets>,
    heights: Res<SurfaceHeights>,
    cameras: Query<(Entity, GridTransform, &Camera, &Projection), With<WorldCamera>>,
    frames: ReferenceFrames,
) {
    let (PlantAssets::Ready(library), Ok((entity, grid, camera, projection))) =
        (&*library, cameras.single())
    else {
        return;
    };
    let Some(frame) = frames.parent_frame(entity) else {
        return;
    };
    let eye = frame.grid_position_double(&grid.cell, &grid.transform);
    let Some(up) = eye.try_normalize() else {
        return;
    };
    let state = &mut *clusters;
    let now = time.elapsed_secs_f64();
    let view = CameraView::new(eye, grid.transform.rotation, camera, projection);
    if state.revision != heights.construction_revision() {
        state.revision = heights.construction_revision();
        state.tiles.clear();
        state.last_view = None;
    }
    let changed = state.last_view.as_ref().is_none_or(|old| {
        old.eye.distance_squared(eye) > 18.0_f64.powi(2)
            || old.direction.dot(view.direction) < 0.985
            || (old.reach - view.reach).abs() > 25.0
            || (old.clip - view.clip).abs().max_element() > 0.08
    });
    if changed && now >= state.next_plan {
        state.next_plan = now + 0.11;
        state.order = plan(&view, up, &heights);
        let wanted = state.order.iter().copied().collect::<HashSet<_>>();
        state.tiles.retain(|key, _| wanted.contains(key));
        state.last_view = Some(view);
    }

    let fade = time.delta_secs().min(0.075) * 2.8;
    let mut pending = 0;
    for tile in state.tiles.values_mut() {
        match tile {
            TileState::Ready(patch) => patch.coverage = (patch.coverage + fade).min(1.0),
            TileState::Pending(job) => match block_on(poll_once(job)) {
                Some(Some(mut patch)) => {
                    patch.coverage = fade.min(1.0);
                    *tile = TileState::Ready(patch);
                }
                Some(None) => *tile = TileState::Empty,
                None => pending += 1,
            },
            TileState::Empty => {}
        }
    }
    if pending == MAX_JOBS {
        return;
    }
    let catalogue = if library.background().is_some(){None}else{
        Some(Arc::clone(state.catalogue.get_or_insert_with(|| Arc::new(Templates::new()))))
    };
    for &key in &state.order {
        if pending == MAX_JOBS {
            break;
        }
        state.tiles.entry(key).or_insert_with(|| {
            pending += 1;
            let heights = heights.clone();
            let library = Arc::clone(library);
            let catalogue = catalogue.clone();
            TileState::Pending(
                AsyncComputeTaskPool::get()
                    .spawn(async move { build_tile(key, &heights, &library, catalogue.as_deref()) }),
            )
        });
    }
}

fn plan(view: &CameraView, center: DVec3, heights: &SurfaceHeights) -> Vec<TileKey> {
    let (east, north) = tangent_basis(center);
    let ground = heights.sample_base(center).unwrap_or(0.0);
    if view.eye.length() - RADIUS - ground > f64::from(view.reach + VIEW_PADDING) {
        return Vec::new();
    }
    let radius = f64::from(view.reach + VIEW_PADDING);
    let n = (radius / SAMPLE_SPACING).ceil() as i32;
    let mut seen = HashSet::new();
    let mut visible = Vec::new();
    let spacing = SAMPLE_SPACING / RADIUS;
    for y in -n..=n {
        for x in -n..=n {
            if f64::from(x * x + y * y) * SAMPLE_SPACING.powi(2) > radius.powi(2) {
                continue;
            }
            let key = TileKey::at(center + (east * f64::from(x) + north * f64::from(y)) * spacing);
            if seen.insert(key) {
                let up = key.center();
                let height = heights.sample_base(up).unwrap_or(ground);
                if let Some(priority) = view.priority(up * (RADIUS + height)) {
                    visible.push((priority, key));
                }
            }
        }
    }
    visible.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    visible
        .into_iter()
        .take(MAX_TILES)
        .map(|(_, key)| key)
        .collect()
}

struct Templates {
    grass: [Arc<PlantGeometry>; 3],
    reeds: [Arc<PlantGeometry>; 3],
    ferns: [Arc<PlantGeometry>; 3],
    flowers: [Arc<PlantGeometry>; 4],
}

impl Templates {
    fn new() -> Self {
        fn make(kind: BackgroundKind, seed: u64, count: usize) -> Arc<PlantGeometry> {
            let plant = Plant {
                root: Vec3::ZERO,
                phase: 0.0,
            };
            let mut mesh = MeshBuilder::default();
            kind.emit(&plant, &mut mesh, &mut Random::new(seed), 0.55);
            plant_points::geometry(&mesh, 0.012, count)
        }
        Self {
            grass: std::array::from_fn(|i| make(BackgroundKind::Grass, i as u64 + 82, 16)),
            reeds: std::array::from_fn(|i| make(BackgroundKind::Reed, i as u64 + 982, 25)),
            ferns: std::array::from_fn(|i| make(BackgroundKind::Fern, i as u64 + 1282, 24)),
            flowers: std::array::from_fn(|i| {
                let seed = (0..4096)
                    .find(|&seed| Random::new(seed).next_u32() % 4 == i as u32)
                    .expect("all four flower colors occur in the template seeds");
                make(BackgroundKind::Flower, seed, 24)
            }),
        }
    }

    fn get(&self, kind: BackgroundKind, rng: &Random) -> Option<&PlantGeometry> {
        let variant = ((rng.0 >> 31) % 3) as usize;
        let template = match kind {
            BackgroundKind::Gravel => return None,
            BackgroundKind::Grass => &self.grass[variant],
            BackgroundKind::Reed => &self.reeds[variant],
            BackgroundKind::Fern => &self.ferns[variant],
            BackgroundKind::Flower => &self.flowers[(Random(rng.0).next_u32() % 4) as usize],
        };
        Some(template)
    }
}

fn build_tile(
    key: TileKey,
    heights: &SurfaceHeights,
    library: &Library,
    templates: Option<&Templates>,
) -> Option<PlantPatch> {
    let up = key.center();
    let origin = up * (RADIUS + heights.sample_base(up)?);
    let rotation = Quat::from_rotation_arc(Vec3::Y, up.as_vec3());
    let inverse = rotation.inverse();
    let mut cloud = Cluster::default();
    for patch in key.patches() {
        let up = patch.direction(DVec2::splat(0.5));
        let Some(height) = heights.sample(up) else {
            continue;
        };
        let patch_origin = up * (RADIUS + height);
        let patch_rotation = Quat::from_rotation_arc(Vec3::Y, up.as_vec3());
        let patch_offset = inverse * (patch_origin - origin).as_vec3();
        let patch_to_tile = inverse * patch_rotation;
        let sites = ecology::layout(patch, heights, patch_origin)
            .into_iter()
            .filter_map(|site| library.get(site).map(|model| (site, model)))
            .collect::<Vec<_>>();
        for (site, model) in &sites {
            if let Some(source) = model.cluster_cloud.as_ref().or(model.cloud.as_ref()) {
                let anchor = site.position - site.position.normalize() * 0.045;
                cloud.add(
                    source,
                    inverse * (anchor - origin).as_vec3(),
                    inverse * site.rotation,
                    site.scale,
                    Vec3::ONE,
                    32,
                );
            }
        }
        if height < -0.5 || height > 3_260.0 {
            continue;
        }
        visit_background(
            patch,
            heights,
            patch_origin,
            patch_rotation.inverse(),
            &sites,
            |plant, kind, wet, rng| {
                let analytic=library.background();
                let source=if let Some(catalogue)=analytic{
                    (kind!=BackgroundKind::Gravel).then(||&catalogue.get(kind,wet,rng).preview)
                }else{templates.and_then(|t|t.get(kind,rng))};
                if let Some(source) = source {
                    let root = patch_offset + patch_to_tile * plant.root;
                    let local = patch_to_tile * Quat::from_rotation_y(-plant.phase);
                    let tint = if analytic.is_none() && matches!(kind, BackgroundKind::Grass | BackgroundKind::Reed) {
                        let dry = Vec3::new(0.18, 0.22, 0.043);
                        let green = Vec3::new(0.068, 0.23, 0.046);
                        dry.lerp(green, wet.clamp(0.0, 1.0)) / dry.lerp(green, 0.55)
                    } else {
                        Vec3::ONE
                    };
                    cloud.add(source, root, local, Vec3::ONE, tint, source.points.len());
                }
                kind.advance(rng);
            },
        );
    }
    let geometry = cloud.finish(key.seed())?;
    Some(PlantPatch {
        anchor: origin.to_array(),
        rotation: rotation.to_array(),
        scale: [1.0; 3],
        phase: 0.0,
        instance_wind: false,
        geometry: Arc::new(geometry),
        coverage: 0.0,
    })
}

struct Sample {
    position: Vec3,
    normal: u32,
    color_and_span: u32,
}

#[derive(Default)]
struct Cluster {
    tiers: [Vec<Sample>; 3],
    area: f32,
}

fn quantize(value: f32, limit: u32) -> u32 {
    (value.clamp(0.0, 1.0) * limit as f32).round() as u32
}

impl Cluster {
    fn add(
        &mut self,
        cloud: &PlantGeometry,
        root: Vec3,
        rotation: Quat,
        scale: Vec3,
        tint: Vec3,
        limit: usize,
    ) {
        let min = Vec3::from_array(cloud.min.to_array());
        let extent = Vec3::from_array(cloud.extent.to_array());
        let dimensions = extent * scale;
        let span = dimensions.y.max(dimensions.x.max(dimensions.z) * 0.82);
        let span_bits = quantize(span / 4.0, 255) << 24;
        self.area += (cloud.area * scale.max_element().powi(2)).max(span * span * 0.26);
        for (i, PlantPoint([xy, z, normal, color])) in
            cloud.points.iter().take(limit).copied().enumerate()
        {
            let [x, y] = [xy & 65535, xy >> 16];
            let local = Vec3::new(x as f32, y as f32, (z & 65535) as f32) / 65535.0;
            let position = root + rotation * ((min + local * extent) * scale);
            let unpack = |word: u32| {
                let [r, g, b, _] = word.to_le_bytes().map(f32::from);
                Vec3::new(r, g, b) / 255.0
            };
            let n =
                (rotation * ((unpack(normal) * 2.0 - 1.0) / scale)).normalize_or_zero() * 0.5 + 0.5;
            let encode =
                |v: Vec3| quantize(v.x, 255) | quantize(v.y, 255) << 8 | quantize(v.z, 255) << 16;
            let color = unpack(color);
            let color = if color.y > color.x && color.y > color.z {
                color * tint
            } else {
                color
            };
            let tier = usize::from(i >= 4) + usize::from(i >= 12);
            self.tiers[tier].push(Sample {
                position,
                normal: encode(n),
                color_and_span: encode(color) | span_bits,
            });
        }
    }

    fn finish(mut self, seed: u32) -> Option<PlantGeometry> {
        for (index, tier) in self.tiers.iter_mut().enumerate() {
            for i in (1..tier.len()).rev() {
                let j = hash(seed ^ (i as u32).wrapping_mul(0x9e3779b9) ^ index as u32);
                tier.swap(i, j as usize % (i + 1));
            }
        }
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        let samples = self.tiers.iter().flatten().take(MAX_POINTS_PER_TILE);
        for sample in samples.clone() {
            min = min.min(sample.position);
            max = max.max(sample.position);
        }
        if !min.is_finite() {
            return None;
        }
        let extent = (max - min).max(Vec3::splat(1e-5));
        let points = samples
            .map(|sample| {
                let p = (sample.position - min) / extent;
                PlantPoint([
                    quantize(p.x, 65535) | quantize(p.y, 65535) << 16,
                    quantize(p.z, 65535),
                    sample.normal,
                    sample.color_and_span,
                ])
            })
            .collect();
        Some(PlantGeometry {
            points,
            dna: None,
            area: self.area,
            min: igor_renderer::glam::Vec3::from_array(min.to_array()),
            extent: igor_renderer::glam::Vec3::from_array(extent.to_array()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn background_templates_advance_the_canonical_layout_exactly() {
        for kind in [
            BackgroundKind::Grass,
            BackgroundKind::Reed,
            BackgroundKind::Fern,
            BackgroundKind::Flower,
            BackgroundKind::Gravel,
        ] {
            let plant = Plant {
                root: Vec3::ONE,
                phase: 0.71,
            };
            let mut mesh = MeshBuilder::default();
            let mut detailed = Random::new(6373);
            let mut compact = Random(detailed.0);
            kind.emit(&plant, &mut mesh, &mut detailed, 0.66);
            kind.advance(&mut compact);
            assert_eq!(detailed.0, compact.0, "RNG consumption for {:?}", kind);
            assert_eq!(
                mesh.indices.len() / 3,
                kind.triangles(),
                "triangles for {:?}",
                kind
            );
        }
    }

    #[test]
    fn tile_partition_keeps_every_patch_at_cube_edges() {
        let n = CELLS as u32;
        let mut seen = BTreeSet::new();
        for corner in [0, n - 1] {
            for p in (corner.saturating_sub(12)..(corner + 12).min(n)).flat_map(|x| {
                (corner.saturating_sub(12)..(corner + 12).min(n)).map(move |y| Patch {
                    face: 3,
                    x,
                    y,
                })
            }) {
                let key = TileKey::of_patch(p);
                assert!(key.patches().any(|candidate| candidate == p));
                if seen.insert(key) {
                    assert!(key.patches().all(|member| TileKey::of_patch(member) == key));
                }
            }
        }
    }
}
