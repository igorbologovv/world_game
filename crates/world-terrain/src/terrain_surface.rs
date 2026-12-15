//! Indexed heightfield meshes with bounded quadtree refinement on the CPU.
use std::{collections::{HashMap, HashSet},sync::Arc};
use igor_renderer::terrain::{GroundVertex,Patch};

use bevy::{
    asset::RenderAssetUsages,
    camera::primitives::{Aabb, MeshAabb},
    light::NotShadowCaster,
    math::{DVec2, DVec3},
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
    tasks::{block_on, poll_once, AsyncComputeTaskPool, Task},
};
use world_core::{
    coordinates::{cube_direction, surface_uv, CUBE_CORRECTION},
    planet::RADIUS,
    runtime::{GridTransform, PlanetRoot, PresentationView, ReferenceFrames, WorldCamera},
    SurfaceHeights,
};

use crate::{surface_water, TerrainMaterial};

pub(super) const GRID: usize = 20;
const BASE_LEVEL: u8 = 1;
// At the finest level, even the most stretched cube-face edges stay near
// one meter per vertex. The global chunk and job budgets still apply.
const MAX_LEVEL: u8 = 19;
const MAX_CHUNKS: usize = 960;
const MAX_JOBS: usize = 6;
const UPLOADS_PER_FRAME: usize = 8;
// Split when local geometric error becomes visible, even on a Mars-sized
// planet. Parent tiles remain visible until replacements are submitted.
const SPLIT_ERROR: f64 = 0.78;
const MERGE_ERROR: f64 = 0.49;
const DETAIL_ALTITUDE: f64 = 150.0;

#[derive(Clone, Copy)]
struct LodView {
    eye: DVec3,
    surface: DVec3,
    altitude: f64,
}

impl LodView {
    fn new(eye: DVec3, heights: &SurfaceHeights) -> Self {
        let up = eye.normalize_or_zero();
        let ground = heights.sample(up).unwrap_or(0.0);
        Self {
            eye,
            surface: up * RADIUS,
            altitude: (eye.length() - RADIUS - ground).max(0.0),
        }
    }
}

/// Terrain mesh streaming progress after the last update.
#[derive(Resource, Default)]
pub struct TerrainResidency {
    /// Number of tiles with complete meshes and materials.
    pub tiles: usize,
    /// Number of asynchronous mesh jobs still scheduled.
    pub pending: usize,
}

#[derive(Clone, Copy)]
struct LodViews {
    main: LodView,
    reserve: [Option<LodView>; 3],
}

impl LodViews {
    fn error(self, tile: Tile, anchor: DVec3) -> f64 {
        self.reserve.iter().flatten().fold(tile.error(self.main, anchor), |error, &view| {
            error.max(tile.error(view, anchor))
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) struct Tile {
    face: usize,
    level: u8,
    x: u32,
    y: u32,
}

impl Tile {
    pub(super) fn root(face: usize) -> Self {
        Self {
            face,
            level: 0,
            x: 0,
            y: 0,
        }
    }

    #[cfg(test)]
    fn parent(self) -> Option<Self> {
        (self.level > 0).then(|| Self {
            level: self.level - 1,
            x: self.x / 2,
            y: self.y / 2,
            ..self
        })
    }

    pub(super) fn children(self) -> [Self; 4] {
        [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(x, y)| Self {
            level: self.level + 1,
            x: self.x * 2 + x,
            y: self.y * 2 + y,
            ..self
        })
    }

    pub(super) fn unit(self) -> f64 {
        1.0 / f64::from(1_u32 << self.level)
    }

    /// Subdivision depth below the cube face.
    pub(super) fn level(self) -> u8 {
        self.level
    }

    /// The tile of a level that contains a cube-face coordinate.
    pub(super) fn containing(face: usize, uv: DVec2, level: u8) -> Self {
        let cells = 1_u32 << level;
        let cell = |t: f64| ((t * f64::from(cells)).floor().max(0.0) as u32).min(cells - 1);
        Self {
            face,
            level,
            x: cell(uv.x),
            y: cell(uv.y),
        }
    }

    /// Cube face and face coordinate of a tile-local position, which may lie
    /// slightly outside the tile and on a neighboring face.
    pub(super) fn locate(self, local: DVec2) -> (usize, DVec2) {
        let start = DVec2::new(f64::from(self.x), f64::from(self.y));
        surface_uv(cube_direction(self.face, (start + local) * self.unit()))
    }

    /// Tile-local coordinates of a direction projected onto this tile's
    /// cube face, without clamping to the tile or the face.
    pub(super) fn local_of(self, direction: DVec3) -> DVec2 {
        let DVec3 { x, y, z } = direction;
        let plane = match self.face {
            0 => DVec2::new(z, -y) / -x,
            1 => DVec2::new(x, -y) / z,
            2 => DVec2::new(x, z) / y,
            3 => DVec2::new(-y, z) / x,
            4 => DVec2::new(-y, x) / -z,
            _ => DVec2::new(z, x) / -y,
        };
        let correction = (1.0 + CUBE_CORRECTION) / (1.0 + CUBE_CORRECTION * plane * plane);
        let uv = plane * DVec2::new(correction.x.sqrt(), correction.y.sqrt()) * 0.5 + 0.5;
        uv / self.unit() - DVec2::new(f64::from(self.x), f64::from(self.y))
    }

    pub(super) fn direction(self, local: DVec2) -> DVec3 {
        let start = DVec2::new(f64::from(self.x), f64::from(self.y));
        cube_direction(self.face, (start + local) * self.unit())
    }

    fn anchor(self, heights: &SurfaceHeights) -> DVec3 {
        let up = self.direction(DVec2::splat(0.5));
        up * (RADIUS + heights.sample(up).unwrap_or(0.0))
    }

    fn error(self, view: LodView, anchor: DVec3) -> f64 {
        let width = RADIUS * 1.65 * self.unit();
        let footprint = width * 0.42;
        let visual = width / (view.eye.distance(anchor) - footprint).max(1.0);
        if self.level < 12 || view.altitude >= DETAIL_ALTITUDE {
            return visual;
        }
        // Reserve fine geometry around the surface position even when a
        // chunk center sits on the opposite slope of a hill or gully.
        let proximity = 1.0 - view.altitude / DETAIL_ALTITUDE;
        let distance = view.surface.distance(anchor.normalize() * RADIUS);
        let ground = width / (distance * 0.30 + view.altitude * 0.45 - footprint).max(1.0);
        visual.max(ground * proximity)
    }
}

struct Chunk {
    entity: Entity,
    anchor: DVec3,
    // A strong mesh handle must be explicitly released from Assets<Mesh>
    // when a tile is retired; despawning its entity alone is not enough.
    mesh: Handle<Mesh>,
    points: Option<Arc<[GroundVertex]>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Edit {
    Roots,
    Split(Tile),
    Merge(Tile),
    Refresh(Tile),
}

impl Edit {
    fn mesh_count(self) -> usize {
        match self {
            Self::Roots => 6,
            Self::Split(_) => 4,
            Self::Merge(_) => 1,
            Self::Refresh(_) => 1,
        }
    }

    fn reserve(self, reserved: &mut HashSet<Tile>) {
        match self {
            Self::Roots => {}
            Self::Split(tile) => {
                reserved.insert(tile);
            }
            Self::Merge(tile) => {
                reserved.extend(tile.children());
            }
            Self::Refresh(tile) => {
                reserved.insert(tile);
            }
        }
    }
}

struct PreparedTile {
    tile: Tile,
    anchor: DVec3,
    bounds: Aabb,
    mesh: Mesh,
    points: Option<Arc<[GroundVertex]>>,
}

impl PreparedTile {
    fn build(tile: Tile, heights: &SurfaceHeights, water_materials: bool) -> Self {
        let anchor = tile.anchor(heights);
        let mesh = build_mesh(tile, anchor, heights, water_materials);
        let bounds = mesh.get_aabb().expect("terrain chunks contain a full grid");
        let points=if crate::point_surface::enabled(){point_grid(&mesh,anchor)}else{None};
        Self {
            tile,
            anchor,
            bounds,
            mesh,
            points,
        }
    }
}

struct TerrainJob {
    edit: Edit,
    task: Task<Vec<PreparedTile>>,
}

#[derive(Resource)]
pub(super) struct TerrainSurface {
    pub(super) material: Handle<TerrainMaterial>,
    water_materials: bool,
    leaves: HashMap<Tile, Chunk>,
    // Active internal nodes retain the exact sampled center without keeping
    // their mesh or resampling procedural elevation on every merge scan.
    parents: HashMap<Tile, DVec3>,
    pending: Vec<TerrainJob>,
    construction_revision: u64,
    refresh: Vec<Tile>,
}

impl TerrainSurface {
    pub(super) fn new(material: Handle<TerrainMaterial>, water_materials: bool) -> Self {
        Self {
            material,
            water_materials,
            leaves: HashMap::new(),
            parents: HashMap::new(),
            pending: Vec::new(),
            construction_revision: 0,
            refresh: Vec::new(),
        }
    }

    // The identical selection controls both mesh visibility and point submission.
    // No mesh is drawn under any selected point tile.
    fn point_tile(tile:Tile,anchor:DVec3,eye:DVec3,range:f64)->bool{
        // Coarse tiles are valid point sources as well. The bounding radius
        // includes tiles straddling the cutoff; no gaps caused by a LOD index.
        eye.distance(anchor)<=range+RADIUS*tile.unit()*1.65*0.75
    }
    pub(super) fn point_patches(&self,eye:DVec3,range:f64)->Vec<Patch>{
        let mut out:Vec<_>=self.leaves.iter().filter_map(|(tile,chunk)|{
            let vertices=chunk.points.as_ref()?;
            Self::point_tile(*tile,chunk.anchor,eye,range).then(||(*tile,Patch{anchor:chunk.anchor.to_array(),grid:GRID,vertices:Arc::clone(vertices)}))
        }).collect();
        out.sort_unstable_by_key(|(tile,_)|*tile);
        out.into_iter().map(|(_,patch)|patch).collect()
    }

    fn request(&mut self, edit: Edit, heights: &SurfaceHeights) {
        let heights = heights.clone();
        let water_materials = self.water_materials;
        let task = AsyncComputeTaskPool::get().spawn(async move {
            let tiles = match edit {
                Edit::Roots => (0..6).map(Tile::root).collect(),
                Edit::Split(tile) => tile.children().into(),
                Edit::Merge(tile) => vec![tile],
                Edit::Refresh(tile) => vec![tile],
            };
            tiles
                .into_iter()
                .map(|tile| PreparedTile::build(tile, &heights, water_materials))
                .collect()
        });
        self.pending.push(TerrainJob { edit, task });
    }

    fn retire(&mut self, tile: Tile, commands: &mut Commands, meshes: &mut Assets<Mesh>) -> Chunk {
        let chunk = self
            .leaves
            .remove(&tile)
            .expect("terrain edit owns its resident leaves");
        commands.entity(chunk.entity).despawn();
        meshes.remove(&chunk.mesh);
        chunk
    }

    fn eligible(&self, edit: Edit, view: LodViews) -> bool {
        match edit {
            Edit::Roots => self.leaves.is_empty(),
            Edit::Split(tile) => self.leaves.get(&tile).is_some_and(|chunk| {
                tile.level < BASE_LEVEL || view.error(tile, chunk.anchor) > SPLIT_ERROR
            }),
            Edit::Merge(tile) => self.parents.get(&tile).is_some_and(|&anchor| {
                view.error(tile, anchor) < MERGE_ERROR
                    && tile
                        .children()
                        .iter()
                        .all(|child| self.leaves.contains_key(child))
            }),
            Edit::Refresh(tile) => self.leaves.contains_key(&tile),
        }
    }

    fn plan(&mut self, view: LodViews, heights: &SurfaceHeights) {
        if self.construction_revision != heights.construction_revision() {
            self.construction_revision = heights.construction_revision();
            self.pending.clear();
            let edits = heights.construction_edits();
            self.refresh = self
                .leaves
                .iter()
                .filter_map(|(&tile, chunk)| {
                    let width = RADIUS * 1.65 * tile.unit();
                    edits
                        .iter()
                        .any(|edit| {
                            let center = edit.center.normalize() * RADIUS;
                            let leaf = chunk.anchor.normalize() * RADIUS;
                            center.distance(leaf)
                                < width + edit.half_width.max(edit.half_height) + edit.blend
                        })
                        .then_some(tile)
                })
                .collect();
        }
        while self.pending.len() < MAX_JOBS {
            let Some(tile) = self.refresh.pop() else {
                break;
            };
            if self.leaves.contains_key(&tile) {
                self.request(Edit::Refresh(tile), heights);
            }
        }
        if self.leaves.is_empty() {
            if self.pending.is_empty() {
                self.request(Edit::Roots, heights);
            }
            return;
        }
        if self.pending.len() >= MAX_JOBS {
            return;
        }
        let mut reserved = HashSet::with_capacity(MAX_JOBS * 4);
        for job in &self.pending {
            job.edit.reserve(&mut reserved);
        }
        let mut merges: Vec<_> =
            self.parents
                .iter()
                .filter_map(|(&tile, &anchor)| {
                    let error = view.error(tile, anchor);
                    (tile.level >= BASE_LEVEL
                        && error < MERGE_ERROR
                        && tile.children().iter().all(|child| {
                            self.leaves.contains_key(child) && !reserved.contains(child)
                        }))
                    .then_some((error, tile))
                })
                .collect();
        merges.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        // Keep capacity for refinement near the camera while distant tiles coarsen.
        for (_, tile) in merges
            .into_iter()
            .take((MAX_JOBS - self.pending.len()).div_ceil(2))
        {
            let edit = Edit::Merge(tile);
            edit.reserve(&mut reserved);
            self.request(edit, heights);
        }

        let pending_splits = self
            .pending
            .iter()
            .filter(|job| matches!(job.edit, Edit::Split(_)))
            .count();
        let available = MAX_CHUNKS.saturating_sub(self.leaves.len() + 3 * pending_splits) / 3;
        let available = available.min(MAX_JOBS - self.pending.len());
        if available == 0 {
            return;
        }
        let mut splits: Vec<_> = self
            .leaves
            .iter()
            .filter_map(|(&tile, chunk)| {
                if reserved.contains(&tile) || tile.level >= MAX_LEVEL {
                    return None;
                }
                let error = view.error(tile, chunk.anchor);
                (tile.level < BASE_LEVEL || error > SPLIT_ERROR).then_some((error, tile))
            })
            .collect();
        splits.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        for (_, tile) in splits.into_iter().take(available) {
            self.request(Edit::Split(tile), heights);
        }
    }
}

pub(super) fn stream(
    mut commands: Commands,
    mut terrain: ResMut<TerrainSurface>,
    mut meshes: ResMut<Assets<Mesh>>,
    heights: Res<SurfaceHeights>,
    cameras: Query<(Entity, GridTransform), With<WorldCamera>>,
    frames: ReferenceFrames,
    root: Res<PlanetRoot>,
    presentation: Option<Res<PresentationView>>,
    mut residency: ResMut<TerrainResidency>,
) {
    let Ok((camera_entity, camera)) = cameras.single() else {
        return;
    };
    let Some(frame) = frames.parent_frame(camera_entity) else {
        return;
    };
    let eye = frame.grid_position_double(&camera.cell, &camera.transform);
    let view = LodViews {
        main: LodView::new(eye, &heights),
        reserve: presentation.filter(|view| view.active).map_or([None; 3], |view| {
            view.terrain_eyes.map(|eye| eye.map(|eye| LodView::new(eye, &heights)))
        }),
    };

    let mut uploads = UPLOADS_PER_FRAME;
    let mut index = 0;
    while index < terrain.pending.len() {
        let edit = terrain.pending[index].edit;
        let count = edit.mesh_count();
        if !terrain.eligible(edit, view) {
            terrain.pending.swap_remove(index);
            continue;
        }
        let Some(tiles) = (count <= uploads)
            .then(|| block_on(poll_once(&mut terrain.pending[index].task)))
            .flatten()
        else {
            index += 1;
            continue;
        };
        terrain.pending.swap_remove(index);
        uploads -= count;
        // Submit all replacements in one update. Retire old coverage only
        // after the complete replacement is available.
        for prepared in tiles {
            let PreparedTile {
                tile,
                anchor,
                bounds,
                mesh,
                points,
            } = prepared;
            if matches!(edit, Edit::Refresh(_)) {
                terrain.retire(tile, &mut commands, &mut meshes);
            }
            let (cell, translation) = frame.translation_to_grid(anchor);
            let mesh = meshes.add(mesh);
            let entity = root
                .spawn(
                    &mut commands,
                    (
                        cell,
                        Mesh3d(mesh.clone()),
                        MeshMaterial3d(terrain.material.clone()),
                        Transform::from_translation(translation),
                        bounds,
                        NotShadowCaster,
                        if crate::point_surface::enabled() && points.is_some() && TerrainSurface::point_tile(tile,anchor,eye,crate::point_surface::range() as f64) {Visibility::Hidden}else{Visibility::Inherited},
                    ),
                )
                .id();
            terrain.leaves.insert(
                tile,
                Chunk {
                    entity,
                    anchor,
                    mesh,
                    points,
                },
            );
        }
        match edit {
            Edit::Roots => {}
            Edit::Split(parent) => {
                let parent_chunk = terrain.retire(parent, &mut commands, &mut meshes);
                terrain.parents.insert(parent, parent_chunk.anchor);
            }
            Edit::Merge(parent) => {
                for child in parent.children() {
                    terrain.retire(child, &mut commands, &mut meshes);
                }
                terrain.parents.remove(&parent);
            }
            Edit::Refresh(_) => {}
        }
    }
    if crate::point_surface::enabled(){
        let range=crate::point_surface::range() as f64;
        for (tile,chunk) in &terrain.leaves{
            let hide=chunk.points.is_some()&&TerrainSurface::point_tile(*tile,chunk.anchor,eye,range);
            commands.entity(chunk.entity).insert(if hide{Visibility::Hidden}else{Visibility::Inherited});
        }
    }
    terrain.plan(view, &heights);
    residency.tiles = terrain.leaves.len();
    residency.pending = terrain.pending.len();
}

// All near/mid texture periods divide this grid interval. Wrapping the
// double-precision chunk anchor before interpolation preserves sub-meter
// phases without requiring neighboring chunks to use the same anchor.
const MATERIAL_GRID: f64 = 128.0;

fn material_origin(anchor: DVec3) -> DVec3 {
    (anchor / MATERIAL_GRID).floor() * MATERIAL_GRID
}

fn build_mesh(tile: Tile, anchor: DVec3, heights: &SurfaceHeights, water_materials: bool) -> Mesh {
    let stride = GRID + 1;
    let mut positions = Vec::with_capacity(stride * stride + 4 * GRID);
    let mut normals = Vec::with_capacity(positions.capacity());
    let mut locations = Vec::with_capacity(positions.capacity());
    let mut material_xy = Vec::new();
    let mut material_z_water = Vec::new();
    let material_origin = material_origin(anchor);
    // Cover the complete tile and a pool's influence beyond its border.
    // The pool API caps the query at 512 m. Baked water is available at all LODs.
    let pool_range = RADIUS * tile.unit() * 1.65 + 72.0;
    let pools = if water_materials && pool_range <= 512.0 && anchor.length() - RADIUS < 950.0 {
        heights.local_pools(anchor.normalize(), pool_range)
    } else {
        Vec::new()
    };
    if water_materials {
        material_xy.reserve(positions.capacity());
        material_z_water.reserve(positions.capacity());
    }
    let mut indices = Vec::with_capacity((GRID * GRID + 4 * GRID) * 6);
    let spacing = RADIUS * tile.unit() / GRID as f64;
    let normal_step = spacing.max(0.8);
    for y in 0..=GRID {
        for x in 0..=GRID {
            let up = tile.direction(DVec2::new(x as f64, y as f64) / GRID as f64);
            let height = heights.sample(up).unwrap_or(0.0);
            let position = up * (RADIUS + height);
            positions.push((position - anchor).as_vec3().to_array());
            let planet = position.as_vec3();
            locations.push([planet.x, planet.y, planet.z, height as f32]);
            if water_materials {
                let local = (position - material_origin).as_vec3();
                material_xy.push([local.x, local.y]);
                material_z_water.push([
                    local.z,
                    surface_water::influence(heights, &pools, up, height),
                ]);
            }
        }
    }

    for y in 0..=GRID {
        for x in 0..=GRID {
            let index = y * stride + x;
            let normal = if x > 0 && x < GRID && y > 0 && y < GRID {
                // Reuse the mesh samples, including geometry at meter scales.
                let position = |i| Vec3::from_array(positions[i]);
                let dx = position(index + 1) - position(index - 1);
                let dy = position(index + stride) - position(index - stride);
                dy.cross(dx).normalize()
            } else {
                // Edge normals remain identical between same-level tiles.
                let up = tile.direction(DVec2::new(x as f64, y as f64) / GRID as f64);
                ground_normal(up, f64::from(locations[index][3]), normal_step, heights).as_vec3()
            };
            normals.push(normal.to_array());
        }
    }

    for y in 0..GRID {
        for x in 0..GRID {
            let a = (y * stride + x) as u16;
            let b = a + 1;
            let c = a + stride as u16;
            indices.extend_from_slice(&[a, c, b, b, c, c + 1]);
        }
    }
    // Each perimeter has an inward skirt to cover mismatched edge samples
    // while adjacent chunks are loading at different levels of detail.
    let edge: Vec<_> = (0..GRID)
        .chain((0..GRID).map(|y| y * stride + GRID))
        .chain((0..GRID).map(|x| GRID * stride + GRID - x))
        .chain((0..GRID).map(|y| (GRID - y) * stride))
        .collect();
    let skirt_start = positions.len() as u16;
    let depth = spacing.max(1.25);
    for (i, &a) in edge.iter().enumerate() {
        let next = (i + 1) % edge.len();
        let b = edge[next] as u16;
        let low_a = skirt_start + i as u16;
        let low_b = skirt_start + next as u16;
        let position = Vec3::from_array(positions[a]).as_dvec3() + anchor;
        let lowered = position - position.normalize() * depth;
        positions.push((lowered - anchor).as_vec3().to_array());
        normals.push(normals[a]);
        // The spherical depth variant needs the same planet position in
        // the vertex payload as the mesh. Keep the skirt below its edge.
        let planet = lowered.as_vec3();
        locations.push([planet.x, planet.y, planet.z, locations[a][3] - depth as f32]);
        if water_materials {
            material_xy.push(material_xy[a]);
            material_z_water.push(material_z_water[a]);
        }
        let a = a as u16;
        indices.extend_from_slice(&[a, b, low_b, a, low_b, low_a, a, low_b, b, a, low_a, low_b]);
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    // Preserve a planet-local position across floating-origin shifts.
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, locations);
    if water_materials {
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, material_xy);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, material_z_water);
    }
    mesh.insert_indices(Indices::U16(indices));
    mesh
}

// Preserve the original heightfield, normals, texture phase and water field.
// Do not generate any points from the triangle skirts.
fn point_grid(mesh:&Mesh,anchor:DVec3)->Option<Arc<[GroundVertex]>>{
    use bevy::mesh::VertexAttributeValues as V;
    let V::Float32x3(positions)=mesh.attribute(Mesh::ATTRIBUTE_POSITION)? else{return None;};
    let V::Float32x3(normals)=mesh.attribute(Mesh::ATTRIBUTE_NORMAL)? else{return None;};
    let V::Float32x4(locations)=mesh.attribute(Mesh::ATTRIBUTE_COLOR)? else{return None;};
    let material=match (mesh.attribute(Mesh::ATTRIBUTE_UV_0),mesh.attribute(Mesh::ATTRIBUTE_UV_1)){
        (Some(V::Float32x2(xy)),Some(V::Float32x2(zw)))=>Some((xy,zw)),_=>None,
    };
    let origin=material_origin(anchor);
    let vertices:Vec<_>=(0..(GRID+1)*(GRID+1)).map(|i|{
        let p=positions[i];let normal=normals[i];
        let (local,water)=if let Some((xy,zw))=material{([xy[i][0],xy[i][1],zw[i][0],0.0],zw[i][1])}
        else{let v=(anchor-origin+Vec3::from_array(p).as_dvec3()).as_vec3();([v.x,v.y,v.z,0.0],0.0)};
        GroundVertex{position_height:[p[0],p[1],p[2],locations[i][3]],normal_water:[normal[0],normal[1],normal[2],water],local}
    }).collect();
    Some(vertices.into())
}
fn ground_normal(up: DVec3, height: f64, distance: f64, heights: &SurfaceHeights) -> DVec3 {
    let reference = if up.y.abs() < 0.93 {
        DVec3::Y
    } else {
        DVec3::X
    };
    let east = up.cross(reference).normalize();
    let north = east.cross(up);
    let step = distance / RADIUS;
    let sample = |tangent: DVec3| {
        let displaced = (up + tangent * step).normalize();
        heights.sample(displaced).unwrap_or(height)
    };
    let slope_x = (sample(east) - sample(-east)) / (2.0 * distance);
    let slope_y = (sample(north) - sample(-north)) / (2.0 * distance);
    (up - east * slope_x - north * slope_y).normalize()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_tiles_share_exact_radial_border_directions() {
        for level in [4_u8, 11, MAX_LEVEL] {
            let left = Tile {
                face: 2,
                level,
                x: 0,
                y: 0,
            };
            let right = Tile { x: 1, ..left };
            for i in 0..=GRID {
                let t = i as f64 / GRID as f64;
                let a = left.direction(DVec2::new(1.0, t));
                let b = right.direction(DVec2::new(0.0, t));
                assert!(
                    a.distance(b) < 1e-12,
                    "mismatched tile border at level {level}"
                );
            }
        }
    }

    #[test]
    fn child_quadrants_cover_the_parent_and_share_their_edges() {
        for face in 0..6 {
            let root = Tile::root(face);
            let [top_left, top_right, bottom_left, bottom_right] = root.children();
            assert!(root.parent().is_none());
            assert!(root
                .children()
                .iter()
                .all(|tile| tile.parent() == Some(root)));
            let center = root.direction(DVec2::splat(0.5));
            assert_eq!(center, top_left.direction(DVec2::ONE));
            assert_eq!(center, top_right.direction(DVec2::Y));
            assert_eq!(center, bottom_left.direction(DVec2::X));
            assert_eq!(center, bottom_right.direction(DVec2::ZERO));
            let view = |altitude| LodView {
                eye: center * (RADIUS + altitude),
                surface: center * RADIUS,
                altitude,
            };
            assert!(root.error(view(3.0 * RADIUS), center * RADIUS) < SPLIT_ERROR);
            assert!(root.error(view(2.2), center * RADIUS) > SPLIT_ERROR);
        }
    }

    #[test]
    fn near_ground_tiles_refine_even_with_a_large_center_height_offset() {
        let tile = Tile {
            level: MAX_LEVEL - 1,
            ..Tile::root(2)
        };
        let up = tile.direction(DVec2::splat(0.5));
        let anchor = up * (RADIUS + 500.0);
        let view = LodView {
            eye: up * (RADIUS + 432.2),
            surface: up * RADIUS,
            altitude: 2.2,
        };
        assert!(tile.error(view, anchor) > SPLIT_ERROR);
        let orbit = LodView {
            eye: up * (RADIUS + 10_000.0),
            altitude: 9_600.0,
            ..view
        };
        assert!(tile.error(orbit, anchor) < MERGE_ERROR);
        let finest = tile.children()[0];
        let a = finest.direction(DVec2::ZERO);
        let b = finest.direction(DVec2::X / GRID as f64);
        assert!(RADIUS * a.distance(b) < 1.25);
    }

    #[test]
    fn parent_and_child_share_texture_phase_at_common_vertices() {
        use bevy::mesh::VertexAttributeValues;
        use world_core::coordinates::{surface_uv, terrain_aligned_direction};

        let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let heights = SurfaceHeights::load(&assets);
        let up = terrain_aligned_direction(DVec3::new(-0.97685, 0.21339, 0.01513));
        let (face, uv) = surface_uv(up);
        let level = 14;
        let cells = (uv * f64::from(1_u32 << level)).as_uvec2();
        let parent = Tile {
            face,
            level,
            x: cells.x,
            y: cells.y,
        };
        let mesh = |tile| PreparedTile::build(tile, &heights, true);
        let a = mesh(parent);
        let b = mesh(parent.children()[3]);

        let attributes = |tile: &PreparedTile, index: usize| {
            let Some(VertexAttributeValues::Float32x2(xy)) =
                tile.mesh.attribute(Mesh::ATTRIBUTE_UV_0)
            else {
                panic!("missing material XY");
            };
            let Some(VertexAttributeValues::Float32x2(zw)) =
                tile.mesh.attribute(Mesh::ATTRIBUTE_UV_1)
            else {
                panic!("missing material Z and water influence");
            };
            (
                DVec3::new(
                    f64::from(xy[index][0]),
                    f64::from(xy[index][1]),
                    f64::from(zw[index][0]),
                ),
                zw[index][1],
            )
        };

        for row in 0..=GRID / 2 {
            for column in 0..=GRID / 2 {
                let a_index = (GRID / 2 + row) * (GRID + 1) + GRID / 2 + column;
                let b_index = row * 2 * (GRID + 1) + column * 2;
                let (a_local, a_water) = attributes(&a, a_index);
                let (b_local, b_water) = attributes(&b, b_index);
                let absolute_a = material_origin(a.anchor) + a_local;
                let absolute_b = material_origin(b.anchor) + b_local;
                assert!(absolute_a.distance(absolute_b) < 0.0001);
                for period in [2.0, 4.0, 8.0, 16.0] {
                    let delta = (a_local - b_local) / period;
                    assert!((delta - delta.round()).abs().max_element() < 0.00005);
                }
                assert!((a_water - b_water).abs() < 0.001);
            }
        }
    }

    #[test]
    fn finest_coastal_mesh_contains_shared_sub_texel_relief() {
        use bevy::mesh::VertexAttributeValues;
        use world_core::coordinates::{surface_uv, terrain_aligned_direction};

        let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let heights = SurfaceHeights::load(&assets);
        let up = terrain_aligned_direction(DVec3::new(-0.97685, 0.21339, 0.01513));
        let (face, uv) = surface_uv(up);
        let cells = (uv * f64::from(1_u32 << MAX_LEVEL)).as_uvec2();
        let tile = Tile {
            face,
            level: MAX_LEVEL,
            x: cells.x,
            y: cells.y,
        };
        let mesh = PreparedTile::build(tile, &heights, true);
        let VertexAttributeValues::Float32x3(positions) =
            mesh.mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap()
        else {
            panic!("expected three-dimensional terrain vertices");
        };
        let mut relief: f64 = 0.0;
        let first = (mesh.anchor + Vec3::from_array(positions[0]).as_dvec3()).length();
        for y in 0..=GRID {
            for x in 0..=GRID {
                let local = DVec2::new(x as f64, y as f64) / GRID as f64;
                let up = tile.direction(local);
                let actual =
                    mesh.anchor + Vec3::from_array(positions[y * (GRID + 1) + x]).as_dvec3();
                let ground = heights.sample(up).unwrap();
                assert!(actual.distance(up * (RADIUS + ground)) < 1e-5);
                relief = relief.max((actual.length() - first).abs());
            }
        }
        assert!(relief > 0.10, "finest mesh relief is only {relief} m");
    }
}
