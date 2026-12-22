//! Streams the independent geography surface into Colibri's existing terrain
//! point pass as a continuous level-of-detail quadtree around the camera.
//!
//! The streaming follows the Colibri terrain surface: cube-face tiles split
//! and merge by projected error, asynchronous jobs build replacements, and a
//! tile stays in place until its replacement is complete. Leaves always cover
//! the whole planet, so the camera can travel anywhere without holes.

mod lod;
mod water;
pub use water::HydraulicWaterMeshes;

use std::collections::{HashMap, HashSet};

use crate::{
    point_surface::{self, Frame},
    terrain_surface::{Tile, GRID},
    TerrainMaterial,
};
use bevy::{
    math::{DVec2, DVec3},
    prelude::*,
    render::{
        render_resource::{
            Extent3d, TextureDimension, TextureFormat, TextureViewDescriptor, TextureViewDimension,
        },
        sync_world::RenderEntity,
        Extract,
    },
    tasks::{block_on, poll_once, AsyncComputeTaskPool, Task},
    transform::TransformSystems,
};
use igor_renderer::{
    ocean::{distance_rendering_enabled, uses_local_surface},
    planet_generation::{Planet, PlanetPoint},
    terrain::{GroundVertex, Patch},
    terrain_gpu::{
        write_background_debug, write_bedrock_debug, write_coast_debug, write_geology_debug,
        write_macrorelief_debug, write_mountain_debug, GeologyDebugMode, InspectionLight,
        RidgeOverlay,
    },
};
use lod::{Node, Quadtree, Vertices, BEDROCK, COAST, GEOLOGY, MACRORELIEF};
use world_core::runtime::PlanetFixedCamera;

/// Finest subdivision, about 2.6 m between samples on the production planet.
const MAX_LEVEL: u8 = 17;
/// Opt-in local ground geometry: nominal 0.65 m spacing.
const GROUND_MAX_LEVEL: u8 = 19;
/// Leaves of the quadtree, visible or not. A drawn tile is 2·GRID² GPU
/// regions, and one indirect dispatch takes at most 65535·256/16 of them.
const MAX_LEAVES: usize = 1_200;
/// Split a tile once its sample spacing projects to more pixels than this.
const SPLIT_PIXELS: f64 = 6.0;
/// Split a tile, up to [`GROUND_MAX_LEVEL`], once the departure of its
/// drawn terrain from an analytical landscape's terrain under shallow
/// water ([`Node::water_error`]) projects to more pixels than this.
const WATER_PIXELS: f64 = 1.0;
/// Merge four tiles once their parent's spacing, twice theirs, projects to
/// fewer pixels than this.
const MERGE_PIXELS: f64 = 0.7 * SPLIT_PIXELS;
/// Most merges made per frame to free budget for larger errors.
const MAX_EVICTIONS: usize = 16;
/// A parent is merged for budget only when its error is below this fraction
/// of the error of the split it makes room for.
const EVICTION_RATIO: f64 = 0.5;
/// Error weight of tiles outside the frustum. They keep coarser detail
/// ready for a turn of the camera.
const OUTSIDE_WEIGHT: f64 = 0.125;
/// Error weight of tiles behind the horizon, which only travel reveals.
const OCCLUDED_WEIGHT: f64 = 1.0 / 32.0;
/// Least error weight of ground seen at a grazing angle.
const GRAZING_FLOOR: f64 = 0.25;
/// Depth below the sea-level radius that bounds every bed elevation, for
/// conservative horizon culling.
const HORIZON_DEPTH_M: f64 = 20_000.0;
/// Viewport height assumed before the camera reports its target size.
const DEFAULT_VIEWPORT_HEIGHT: f64 = 1_080.0;

/// Nominal sample spacing of a level. Shared vertices use the same spacing
/// on both sides of tile and face edges.
fn footprint(radius: f64, level: u8) -> f64 {
    2.0 * radius / (f64::from(1_u32 << level) * GRID as f64)
}

/// The camera as the level-of-detail selection sees it, in planet-fixed space.
#[derive(Clone, Copy, Debug)]
struct View {
    eye: DVec3,
    /// Unit inward normals of the four side planes of the frustum and of
    /// the plane through the eye facing forward.
    planes: [DVec3; 5],
    /// Pixels per unit of tangent across the vertical field of view.
    focal: f64,
    /// Radius of the sphere that every surface point lies outside.
    occluder: f64,
}

impl View {
    /// A perspective camera with orthonormal planet-fixed `forward` and `up`.
    fn new(
        eye: DVec3,
        forward: DVec3,
        up: DVec3,
        fov_y: f64,
        aspect: f64,
        height_px: f64,
        radius: f64,
    ) -> Self {
        let tan_y = (0.5 * fov_y).tan();
        let tan_x = tan_y * aspect;
        let right = forward.cross(up);
        Self {
            eye,
            planes: [
                (forward * tan_x - right).normalize(),
                (forward * tan_x + right).normalize(),
                (forward * tan_y - up).normalize(),
                (forward * tan_y + up).normalize(),
                forward,
            ],
            focal: 0.5 * height_px / tan_y,
            occluder: radius - HORIZON_DEPTH_M,
        }
    }

    /// Whether any part of a tile's bounding sphere can be in view: inside
    /// the frustum and not entirely behind the planet's horizon.
    fn visible(&self, node: &Node) -> bool {
        self.in_frustum(node) && !self.occluded(node)
    }

    fn in_frustum(&self, node: &Node) -> bool {
        let offset = node.center - self.eye;
        self.planes.iter().all(|plane| plane.dot(offset) >= -node.bound)
    }

    fn occluded(&self, node: &Node) -> bool {
        let center = node.center.length();
        let separation =
            self.eye.angle_between(node.center) - (node.bound / center).min(1.0).asin();
        let reach = |r: f64| {
            if r > self.occluder {
                (self.occluder / r).acos()
            } else {
                0.0
            }
        };
        separation > reach(self.eye.length()) + reach(center + node.bound)
    }

    /// Projected sample spacing in pixels at the nearest point of the tile.
    /// Spacing along the line of sight foreshortens on flat ground seen at a
    /// grazing angle, but not across relief, which keeps its detail.
    fn error(&self, tile: Tile, node: &Node, radius: f64) -> f64 {
        let offset = node.center - self.eye;
        let range = offset.length();
        let distance = (range - node.bound).max(1e-3);
        let spacing = footprint(radius, tile.level());
        let weight = if range <= node.bound {
            1.0
        } else {
            let grazing = offset.dot(node.center).abs() / (range * node.center.length());
            let steepness = node.relief / (spacing * GRID as f64);
            (grazing + 2.0 * steepness).clamp(GRAZING_FLOOR, 1.0)
        } * self.visibility(node);
        spacing * self.focal / distance * weight
    }

    fn visibility(&self, node: &Node) -> f64 {
        if self.occluded(node) {
            OCCLUDED_WEIGHT
        } else if !self.in_frustum(node) {
            OUTSIDE_WEIGHT
        } else {
            1.0
        }
    }

    /// Projected departure of the drawn terrain from the analytic terrain
    /// under water at the nearest point of the tile, in pixels. A vertical
    /// error is relief, not foreshortened with the view's grazing angle.
    fn water_error(&self, node: &Node) -> f64 {
        if node.water_error <= 0.0 {
            return 0.0;
        }
        let distance = ((node.center - self.eye).length() - node.bound).max(1e-3);
        node.water_error * self.focal / distance * self.visibility(node)
    }

    /// The error that decides splits and merges, in the units of
    /// [`SPLIT_PIXELS`]: the projected spacing below `max_level`, and up
    /// to [`GROUND_MAX_LEVEL`] the projected water error relative to
    /// [`WATER_PIXELS`].
    fn split_error(&self, tile: Tile, node: &Node, radius: f64, max_level: u8) -> f64 {
        let water = self.water_error(node) * SPLIT_PIXELS / WATER_PIXELS;
        if tile.level() < max_level {
            self.error(tile, node, radius).max(water)
        } else {
            water
        }
    }
}

/// Structural changes wanted for the current view.
#[derive(Default, Debug)]
struct Plan {
    /// Parents to merge, finest error first.
    merges: Vec<Tile>,
    /// Leaves to split now, largest error first. A wanted split that is
    /// blocked is replaced by the coarser neighbors that block it.
    splits: Vec<Tile>,
}

/// Choose splits and merges from the leaves' projected errors, keeping edge
/// neighbors within one level and the leaf count within budget.
fn plan(
    tree: &Quadtree,
    view: &View,
    radius: f64,
    pending: &dyn Fn(Tile) -> bool,
    splitting: usize,
    budget: usize,
    max_level: u8,
) -> Plan {
    let errors: HashMap<Tile, f64> = tree
        .leaves()
        .map(|(tile, node, _)| (tile, view.split_error(tile, node, radius, max_level)))
        .collect();
    // Beyond `max_level` only the water error asks for a split.
    let wants = |tile: Tile| {
        tile.level() < max_level.max(GROUND_MAX_LEVEL) && errors.get(&tile).is_some_and(|&error| error > SPLIT_PIXELS)
    };
    let mut wanted: Vec<(f64, Tile)> = errors
        .iter()
        .filter(|&(&tile, _)| wants(tile))
        .map(|(&tile, &error)| (error, tile))
        .collect();
    wanted.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    // Every wanted split, with the coarser neighbors it needs split first,
    // and the largest error that needs each of them.
    let mut required: HashMap<Tile, f64> = HashMap::new();
    let mut splits = Vec::new();
    // Errors of wanted splits that the budget refused, largest first.
    let mut starved = Vec::new();
    let mut leaves = tree.leaf_count() + 3 * splitting;
    for (error, tile) in wanted {
        let mut stack = vec![tile];
        while let Some(next) = stack.pop() {
            if required.contains_key(&next) {
                continue;
            }
            required.insert(next, error);
            let blockers = tree.split_blockers(next);
            if !blockers.is_empty() {
                stack.extend(blockers);
            } else if pending(next) {
            } else if leaves + 3 <= budget {
                leaves += 3;
                splits.push(next);
            } else if starved.len() < MAX_EVICTIONS {
                starved.push(error);
            }
        }
    }
    let mut merges: Vec<(f64, Tile)> = tree
        .mergeable()
        .filter(|&(parent, _)| {
            !parent
                .children()
                .into_iter()
                .any(|child| pending(child) || required.contains_key(&child))
        })
        .map(|(parent, node)| (view.split_error(parent, node, radius, max_level), parent))
        .filter(|&(error, parent)| {
            error < MERGE_PIXELS
                && tree.can_merge(parent, |tile| pending(tile) || required.contains_key(&tile))
        })
        .collect();
    merges.sort_by(|a, b| a.0.total_cmp(&b.0));
    if !starved.is_empty() {
        // At the budget, coarsen the least needed detail for much more needed
        // detail. The factor between the two keeps the exchange from cycling.
        let scheduled: HashSet<Tile> = splits.iter().copied().collect();
        // A tile is needed at the priority of the largest error that wants
        // it split: its own, or a finer neighbor's that it blocks.
        let needed = |tile: Tile, limit: f64| {
            pending(tile)
                || scheduled.contains(&tile)
                || required.get(&tile).is_some_and(|&error| error >= limit)
        };
        let mut evictions: Vec<(f64, Tile)> = tree
            .mergeable()
            .filter(|&(parent, _)| merges.iter().all(|&(_, merge)| merge != parent))
            .map(|(parent, node)| (view.split_error(parent, node, radius, max_level), parent))
            .filter(|&(error, _)| error < EVICTION_RATIO * starved[0])
            .collect();
        evictions.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut starved = starved.into_iter().peekable();
        for (error, parent) in evictions {
            let Some(&wanted) = starved.peek() else {
                break;
            };
            let limit = EVICTION_RATIO * wanted;
            if error < limit
                && !parent.children().into_iter().any(|child| needed(child, limit))
                && tree.can_merge(parent, |tile| needed(tile, limit))
            {
                merges.push((error, parent));
                starved.next();
            }
        }
    }
    Plan {
        merges: merges.into_iter().map(|(_, tile)| tile).collect(),
        splits,
    }
}

/// Sample one tile with the geology and macrorelief payloads, and bedrock
/// when requested.
fn sample_tile(planet: &Planet, tile: Tile, bedrock: bool) -> Node {
    let radius = planet.sea_level_radius_m();
    let footprint_m = footprint(radius, tile.level());
    let anchor = tile.direction(DVec2::splat(0.5)) * radius;
    let count = (GRID + 1).pow(2);
    let mut geology = Vec::with_capacity(count);
    let mut macrorelief = Vec::with_capacity(count);
    let mut land = false;
    let mut offsets = Vec::with_capacity(count);
    let mut grid_heights = Vec::with_capacity(count);
    let mut heights = [f64::INFINITY, f64::NEG_INFINITY];
    for y in 0..=GRID {
        for x in 0..=GRID {
            let direction = tile.direction(DVec2::new(x as f64, y as f64) / GRID as f64);
            let point = planet_point(direction);
            let sample = planet.sample_terrain(point, footprint_m);
            let height = sample.surface.bed_elevation_m;
            land |= !sample.surface.marine;
            heights = [heights[0].min(height), heights[1].max(height)];
            grid_heights.push(height);
            let offset = direction * (radius + height) - anchor;
            offsets.push(offset);
            let position = offset.as_vec3();
            let normal = planet.terrain_normal(point, &sample, footprint_m).as_vec3();
            let base = GroundVertex {
                position_height: position.extend(height as f32).to_array(),
                normal_water: [normal.x, normal.y, normal.z, 0.0],
                local: position.extend(0.0).to_array(),
            };
            let mut vertex = base;
            write_macrorelief_debug(&mut vertex, sample.macrorelief);
            write_background_debug(&mut vertex, sample.background_m);
            write_mountain_debug(&mut vertex, sample.mountain_m);
            macrorelief.push(vertex);
            let mut vertex = base;
            if let Some(sample) = planet.sample_geology(point, footprint_m) {
                write_geology_debug(&mut vertex, sample);
            }
            geology.push(vertex);
        }
    }
    let geology: Vertices = geology.into();
    let bedrock = bedrock.then(|| sample_bedrock(planet, tile, &geology));
    let (center, bound) = bounding_sphere(&offsets);
    Node {
        anchor,
        center: anchor + center,
        // Round-off in f32 tile-local positions.
        bound: bound * (1.0 + 1e-6) + 1.0,
        relief: heights[1] - heights[0],
        land,
        water_error: water::terrain_error(planet, tile, footprint_m, &grid_heights),
        native: [Some(geology), Some(macrorelief.into()), bedrock, None],
        water: water::build(planet, tile, footprint_m, anchor, &grid_heights),
    }
}

/// Center and radius of a sphere around points: the center of their box.
fn bounding_sphere(points: &[DVec3]) -> (DVec3, f64) {
    let (low, high) = points.iter().fold(
        (DVec3::INFINITY, DVec3::NEG_INFINITY),
        |(low, high), &point| (low.min(point), high.max(point)),
    );
    let center = 0.5 * (low + high);
    let bound = points.iter().map(|point| point.distance(center)).fold(0.0, f64::max);
    (center, bound)
}

/// The bedrock payload of a sampled tile, on its geology vertices.
fn sample_bedrock(planet: &Planet, tile: Tile, geology: &[GroundVertex]) -> Vertices {
    let radius = planet.sea_level_radius_m();
    let footprint_m = footprint(radius, tile.level());
    geology
        .iter()
        .enumerate()
        .map(|(index, vertex)| {
            let local = DVec2::new((index % (GRID + 1)) as f64, (index / (GRID + 1)) as f64);
            let point = planet_point(tile.direction(local / GRID as f64));
            let height = f64::from(vertex.position_height[3]);
            let mut vertex = *vertex;
            if let Some(sample) = planet.sample_bedrock(point.at_radius(radius + height), footprint_m, true) {
                write_bedrock_debug(&mut vertex, sample);
            }
            vertex
        })
        .collect::<Vec<_>>()
        .into()
}

/// The coastal diagnostics payload of a sampled tile, on its geology vertices.
fn sample_coast(planet: &Planet, tile: Tile, geology: &[GroundVertex]) -> Vertices {
    let footprint_m = footprint(planet.sea_level_radius_m(), tile.level());
    geology
        .iter()
        .enumerate()
        .map(|(index, vertex)| {
            let local = DVec2::new((index % (GRID + 1)) as f64, (index / (GRID + 1)) as f64);
            let point = planet_point(tile.direction(local / GRID as f64));
            let (sample, coast) = planet.sample_terrain_with_coast(point, footprint_m);
            let mut vertex = *vertex;
            write_coast_debug(&mut vertex, sample.surface, coast);
            vertex
        })
        .collect::<Vec<_>>()
        .into()
}

fn planet_point(direction: DVec3) -> PlanetPoint {
    PlanetPoint::from_cartesian(igor_renderer::glam::DVec3::from_array(direction.to_array()))
        .expect("unit tile direction")
}

/// Installs the existing Colibri terrain point pass with streamed geography tiles.
pub struct OrbitalGeographyPlugin {
    planet: Planet,
}

impl OrbitalGeographyPlugin {
    /// Stream tiles of the prepared provider around the planet-fixed camera.
    pub fn new(planet: Planet) -> Self {
        Self { planet }
    }
}

/// Geography tile streaming progress after the last update.
#[derive(Resource, Default)]
pub struct OrbitalGeographyResidency {
    /// The tiles match the current view: no work is pending or wanted, and
    /// the selected diagnostic is drawn.
    pub ready: bool,
    /// Number of asynchronous tile build tasks still scheduled.
    pub pending: usize,
    /// Leaves of the level-of-detail quadtree, covering the planet.
    pub leaves: usize,
    /// Tiles passed to the renderer.
    pub drawn: usize,
    /// Finest subdivision level among the drawn tiles.
    pub finest_level: u8,
    /// Diagnostic mode of the drawn tiles. It is production materials while
    /// a newly selected mode still waits for its tile payloads.
    pub drawn_mode: GeologyDebugMode,
    /// Drawn tiles that carry inland water.
    pub water_tiles: usize,
}

enum Output {
    Roots(Vec<(Tile, Node)>),
    Children(Vec<(Tile, Node)>),
    /// A lazily sampled diagnostics payload: bedrock or coast.
    Payload(usize, Vertices),
}

struct Job {
    task: Task<Output>,
    split: bool,
}

#[derive(Resource)]
pub(super) struct OrbitalTerrain {
    planet: Planet,
    tree: Quadtree,
    /// Jobs by the tile they replace or extend; the roots under face 0's root.
    jobs: HashMap<Tile, Job>,
    material: Option<TerrainMaterial>,
    radius: f64,
    geology_debug: GeologyDebugMode,
    ridge_overlay: Option<RidgeOverlay>,
    /// Light of the hillshade and clay inspection modes.
    inspection_light: InspectionLight,
    /// Tiles for the renderer and the mode they can show.
    drawn: Vec<Patch>,
    /// Inland water of the drawn tiles: tile, anchor and mesh.
    water: Vec<(Tile, DVec3, std::sync::Arc<water::WaterMesh>)>,
    drawn_mode: GeologyDebugMode,
    /// Children removed by recent merges, by parent, with a use stamp: a
    /// split of the same parent reuses them instead of sampling again.
    retired: HashMap<Tile, (u64, Vec<(Tile, Node)>)>,
    retired_clock: u64,
}

/// Most retired child groups kept (four tiles each).
const RETIRED_GROUPS: usize = 96;

/// Payload index carrying a diagnostic mode's values.
fn payload_of(mode: GeologyDebugMode) -> usize {
    match mode {
        GeologyDebugMode::Bedrock => BEDROCK,
        GeologyDebugMode::Uplift
        | GeologyDebugMode::Relief
        | GeologyDebugMode::Background
        | GeologyDebugMode::MountainRelief => MACRORELIEF,
        // Inspection shades the composed normals that every payload carries.
        GeologyDebugMode::Hillshade | GeologyDebugMode::Clay => GEOLOGY,
        mode if mode.is_coastal() => COAST,
        _ => GEOLOGY,
    }
}

impl Plugin for OrbitalGeographyPlugin {
    fn build(&self, app: &mut App) {
        if self.planet.geography().is_none() || !point_surface::install_orbit(app) {
            return;
        }
        water::install(app);
        app.insert_resource(OrbitalTerrain {
            planet: self.planet.clone(),
            tree: Quadtree::default(),
            jobs: HashMap::new(),
            material: None,
            radius: self.planet.sea_level_radius_m(),
            geology_debug: GeologyDebugMode::Normal,
            ridge_overlay: None,
            inspection_light: InspectionLight::default(),
            drawn: Vec::new(),
            water: Vec::new(),
            drawn_mode: GeologyDebugMode::Normal,
            retired: HashMap::new(),
            retired_clock: 0,
        })
        .init_resource::<OrbitalGeographyResidency>()
        .add_systems(Startup, load_material)
        .add_systems(Update, cycle_geology_debug)
        .add_systems(PostUpdate, stream_tiles.after(TransformSystems::Propagate))
        .add_systems(PostUpdate, water::sync.before(TransformSystems::Propagate));
    }
}

fn load_material(mut images: ResMut<Assets<Image>>, mut terrain: ResMut<OrbitalTerrain>) {
    // Bind one bare-ground material to every existing palette layer, including
    // the legacy snow and grass slots. Geography carries no climate or cover.
    let layer_array = |pixel: [u8; 4], format| {
        let mut image = Image::new_fill(
            Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 5,
            },
            TextureDimension::D2,
            &pixel,
            format,
            default(),
        );
        image.texture_view_descriptor = Some(TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2Array),
            ..default()
        });
        image
    };
    let albedo = images.add(layer_array(
        [162, 134, 101, 255],
        TextureFormat::Rgba8UnormSrgb,
    ));
    let normal = images.add(layer_array([128, 128, 255, 195], TextureFormat::Rgba8Unorm));
    terrain.material = Some(TerrainMaterial::from_base_layers(albedo, normal));
}


/// Apply finished jobs, choose this frame's level of detail and the tiles to draw.
fn stream_tiles(
    cameras: Query<(&PlanetFixedCamera, &GlobalTransform, &Projection, &Camera)>,
    mut terrain: ResMut<OrbitalTerrain>,
    mut residency: ResMut<OrbitalGeographyResidency>,
) {
    let terrain = &mut *terrain;
    let mut changed = Vec::new();
    let finished: Vec<Tile> = terrain
        .jobs
        .iter()
        .filter(|(_, job)| job.task.is_finished())
        .map(|(&tile, _)| tile)
        .collect();
    for tile in finished {
        let job = terrain.jobs.remove(&tile).expect("listed job");
        match block_on(poll_once(job.task)).expect("finished tile job") {
            Output::Roots(roots) => changed.extend(terrain.tree.set_roots(roots)),
            Output::Children(children) => {
                if terrain.tree.split(tile, children) {
                    changed.extend(tile.children());
                }
            }
            Output::Payload(index, vertices) => {
                if terrain.tree.add_payload(tile, index, vertices) {
                    changed.push(tile);
                }
            }
        }
    }
    let pool = AsyncComputeTaskPool::get();
    // Leave half the pool free so other asynchronous work keeps running.
    let max_jobs = (pool.thread_num() / 2).max(1);
    let bedrock = payload_of(terrain.geology_debug) == BEDROCK;
    if terrain.tree.is_empty() {
        if terrain.jobs.is_empty() {
            let planet = terrain.planet.clone();
            let task = pool.spawn(async move {
                Output::Roots(
                    (0..6)
                        .map(|face| (Tile::root(face), sample_tile(&planet, Tile::root(face), bedrock)))
                        .collect(),
                )
            });
            terrain.jobs.insert(Tile::root(0), Job { task, split: false });
        }
        *residency = OrbitalGeographyResidency {
            pending: terrain.jobs.len(),
            ..default()
        };
        return;
    }

    let view = cameras.single().ok().map(|(eye, transform, projection, camera)| {
        let (fov, aspect) = match projection {
            Projection::Perspective(perspective) => (perspective.fov, perspective.aspect_ratio),
            _ => (std::f32::consts::FRAC_PI_4, 16.0 / 9.0),
        };
        let height = camera
            .physical_viewport_size()
            .map_or(DEFAULT_VIEWPORT_HEIGHT, |size| f64::from(size.y));
        View::new(
            eye.0,
            transform.forward().as_vec3().as_dvec3(),
            transform.up().as_vec3().as_dvec3(),
            f64::from(fov),
            f64::from(aspect),
            height,
            terrain.radius,
        )
    });
    let Some(view) = view else {
        terrain.tree.restitch(&changed);
        return;
    };

    let splitting = terrain.jobs.values().filter(|job| job.split).count();
    let jobs = &terrain.jobs;
    let plan = plan(
        &terrain.tree,
        &view,
        terrain.radius,
        &|tile| jobs.contains_key(&tile),
        splitting,
        MAX_LEAVES,
        if terrain.planet.ground_detail_enabled() { GROUND_MAX_LEVEL } else { MAX_LEVEL },
    );
    for &parent in &plan.merges {
        if let Some(children) = terrain.tree.merge_retaining(parent) {
            changed.push(parent);
            terrain.retired_clock += 1;
            terrain.retired.insert(parent, (terrain.retired_clock, children));
            if terrain.retired.len() > RETIRED_GROUPS {
                let oldest = terrain.retired.iter().min_by_key(|(_, (stamp, _))| *stamp).map(|(&tile, _)| tile);
                if let Some(tile) = oldest {
                    terrain.retired.remove(&tile);
                }
            }
        }
    }
    for &tile in &plan.splits {
        if terrain.jobs.len() >= max_jobs {
            break;
        }
        if !terrain.tree.is_leaf(tile) || !terrain.tree.split_blockers(tile).is_empty() {
            continue;
        }
        if let Some((_, children)) = terrain.retired.remove(&tile) {
            if terrain.tree.split(tile, children) {
                changed.extend(tile.children());
            }
            continue;
        }
        let planet = terrain.planet.clone();
        let task = pool.spawn(async move {
            Output::Children(
                tile.children()
                    .map(|child| (child, sample_tile(&planet, child, bedrock)))
                    .into(),
            )
        });
        terrain.jobs.insert(tile, Job { task, split: true });
    }
    let lazy = payload_of(terrain.geology_debug);
    let mut missing: Vec<(f64, Tile, Vertices)> = if lazy == BEDROCK || lazy == COAST {
        terrain
            .tree
            .leaves()
            .filter(|(tile, node, _)| node.native[lazy].is_none() && !terrain.jobs.contains_key(tile))
            .filter_map(|(tile, node, _)| {
                let geology = node.native[GEOLOGY].clone()?;
                Some((view.error(tile, node, terrain.radius), tile, geology))
            })
            .collect()
    } else {
        Vec::new()
    };
    let wanted_payloads = missing.len();
    missing.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (_, tile, geology) in missing {
        if terrain.jobs.len() >= max_jobs {
            break;
        }
        let planet = terrain.planet.clone();
        let task = pool.spawn(async move {
            let vertices = if lazy == COAST {
                sample_coast(&planet, tile, &geology)
            } else {
                sample_bedrock(&planet, tile, &geology)
            };
            Output::Payload(lazy, vertices)
        });
        terrain.jobs.insert(tile, Job { task, split: false });
    }
    terrain.tree.restitch(&changed);

    // The local ocean refracts and depth-tests against the opaque terrain.
    // Mixed shore tiles and their submerged neighbors must form one bed.
    // Coastal inspection shows the seabed at every height.
    let draw_bed = uses_local_surface(view.eye.length() - terrain.radius, distance_rendering_enabled())
        || terrain.geology_debug.is_coastal();
    let index = payload_of(terrain.geology_debug);
    let visible: Vec<_> = terrain
        .tree
        .leaves()
        .filter(|(_, node, _)| (node.land || draw_bed) && view.visible(node))
        .collect();
    let complete = visible.iter().all(|(_, _, stitched)| stitched[index].is_some());
    let (index, mode) = if complete {
        (index, terrain.geology_debug)
    } else {
        (GEOLOGY, GeologyDebugMode::Normal)
    };
    let drawn: Vec<Patch> = visible
        .iter()
        .filter_map(|(_, node, stitched)| {
            Some(Patch {
                anchor: node.anchor.to_array(),
                grid: GRID,
                vertices: stitched[index].clone()?,
            })
        })
        .collect();
    let finest_level = visible.iter().map(|(tile, _, _)| tile.level()).max().unwrap_or(0);
    *residency = OrbitalGeographyResidency {
        ready: terrain.jobs.is_empty()
            && plan.merges.is_empty()
            && plan.splits.is_empty()
            && wanted_payloads == 0
            && mode == terrain.geology_debug,
        pending: terrain.jobs.len(),
        leaves: terrain.tree.leaf_count(),
        drawn: drawn.len(),
        finest_level,
        drawn_mode: mode,
        water_tiles: 0,
    };
    terrain.water = visible
        .iter()
        .filter_map(|(tile, node, _)| node.water.clone().map(|water| (*tile, node.anchor, water)))
        .collect();
    residency.water_tiles = terrain.water.len();
    terrain.drawn = drawn;
    terrain.drawn_mode = mode;
}

/// Degrees the inspection light turns per `[` or `]` press.
const LIGHT_BEARING_STEP_DEG: f32 = 15.0;
/// Degrees the inspection light rises or sinks per Shift+`]` or Shift+`[` press.
const LIGHT_ELEVATION_STEP_DEG: f32 = 5.0;

/// F4 cycles the diagnostic views. In the hillshade and clay views, `]` and
/// `[` turn the light clockwise and counterclockwise; with Shift held they
/// raise and lower it.
fn cycle_geology_debug(keys: Res<ButtonInput<KeyCode>>, mut terrain: ResMut<OrbitalTerrain>) {
    if keys.just_pressed(KeyCode::F4) {
        terrain.geology_debug = terrain.geology_debug.next();
        info!("Geology view: {}", terrain.geology_debug.label());
        if terrain.geology_debug == GeologyDebugMode::RidgeTree && terrain.ridge_overlay.is_none() {
            terrain.ridge_overlay = terrain.planet.ridge_tree().map(RidgeOverlay::from_tree);
        }
    }
    if !matches!(terrain.geology_debug, GeologyDebugMode::Hillshade | GeologyDebugMode::Clay) {
        return;
    }
    let step = f32::from(i8::from(keys.just_pressed(KeyCode::BracketRight)))
        - f32::from(i8::from(keys.just_pressed(KeyCode::BracketLeft)));
    if step == 0.0 {
        return;
    }
    let light = terrain.inspection_light;
    terrain.inspection_light = if keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]) {
        light.raised(step * LIGHT_ELEVATION_STEP_DEG)
    } else {
        light.rotated(step * LIGHT_BEARING_STEP_DEG)
    };
    info!(
        "Inspection light: bearing {:.0}°, elevation {:.0}°",
        terrain.inspection_light.azimuth_deg, terrain.inspection_light.elevation_deg
    );
}

pub(super) fn extract(
    mut frame: ResMut<Frame>,
    terrain: Extract<Res<OrbitalTerrain>>,
    cameras: Extract<Query<(&PlanetFixedCamera, RenderEntity)>>,
    lights: Extract<Query<(&DirectionalLight, &GlobalTransform)>>,
) {
    frame.camera = None;
    frame.patches.clear();
    let Ok((camera, render_entity)) = cameras.single() else {
        return;
    };
    if terrain.drawn.is_empty() || camera.0.length() <= terrain.radius - HORIZON_DEPTH_M {
        return;
    }
    frame.patches.extend(terrain.drawn.iter().cloned());
    frame.camera = Some(render_entity);
    frame.eye = camera.0;
    frame.radius = terrain.radius as f32;
    frame.geology_debug = terrain.drawn_mode;
    frame.inspection_light = terrain.inspection_light;
    frame.ridge_overlay = if terrain.drawn_mode == GeologyDebugMode::RidgeTree {
        terrain.ridge_overlay.clone()
    } else {
        None
    };
    frame.material.clone_from(&terrain.material);
    frame.sun = lights
        .iter()
        .max_by(|(a, _), (b, _)| a.illuminance.total_cmp(&b.illuminance))
        .map_or(Vec3::Y, |(_, transform)| transform.back().as_vec3());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const RADIUS: f64 = 3_389_500.0;

    /// A tile of a smooth sphere: the planner only needs anchors and bounds.
    fn node(tile: Tile) -> Node {
        let anchor = tile.direction(DVec2::splat(0.5)) * RADIUS;
        let mut offsets = Vec::new();
        let vertices: Vec<_> = (0..=GRID)
            .flat_map(|y| (0..=GRID).map(move |x| (x, y)))
            .map(|(x, y)| {
                let offset = tile.direction(DVec2::new(x as f64, y as f64) / GRID as f64) * RADIUS - anchor;
                offsets.push(offset);
                let p = offset.as_vec3();
                GroundVertex {
                    position_height: [p.x, p.y, p.z, 0.0],
                    normal_water: [0.0; 4],
                    local: [p.x, p.y, p.z, 0.0],
                }
            })
            .collect();
        let vertices: Vertices = Arc::from(vertices);
        let (center, bound) = bounding_sphere(&offsets);
        Node {
            anchor,
            center: anchor + center,
            bound: bound + 1.0,
            relief: 0.0,
            land: true,
            water_error: 0.0,
            native: [Some(vertices.clone()), Some(vertices), None, None],
            water: None,
        }
    }

    /// Converge the quadtree for a view with synchronous jobs.
    fn converge(tree: &mut Quadtree, view: &View, budget: usize) -> usize {
        converge_with(tree, view, budget, &node)
    }

    /// Converge with the nodes `make` samples.
    fn converge_with(tree: &mut Quadtree, view: &View, budget: usize, make: &dyn Fn(Tile) -> Node) -> usize {
        for round in 0.. {
            let plan = plan(tree, view, RADIUS, &|_| false, 0, budget, MAX_LEVEL);
            if plan.merges.is_empty() && plan.splits.is_empty() {
                return round;
            }
            assert!(round < 200, "no convergence");
            let mut changed = Vec::new();
            for parent in plan.merges {
                if tree.merge(parent) {
                    changed.push(parent);
                }
            }
            for tile in plan.splits {
                if tree.is_leaf(tile) && tree.split(tile, tile.children().map(|c| (c, make(c))).into()) {
                    changed.extend(tile.children());
                }
            }
            tree.restitch(&changed);
        }
        unreachable!()
    }

    /// A camera looking along `forward`, level with the horizon where possible.
    fn view(direction: DVec3, altitude: f64, forward: DVec3) -> (View, DVec3, DVec3) {
        let forward = forward.normalize();
        let radial = direction.normalize();
        let right = forward.cross(radial).try_normalize().unwrap_or(forward.any_orthonormal_vector());
        let up = right.cross(forward);
        let view = View::new(
            radial * (RADIUS + altitude),
            forward,
            up,
            std::f64::consts::FRAC_PI_4,
            16.0 / 9.0,
            1_080.0,
            RADIUS,
        );
        (view, forward, up)
    }

    /// Unit vectors of rays through the viewport of a view.
    fn rays(forward: DVec3, up: DVec3) -> Vec<DVec3> {
        let right = forward.cross(up);
        let tan_y = (std::f64::consts::FRAC_PI_8).tan();
        let mut rays = Vec::new();
        for i in 0..=32 {
            for j in 0..=18 {
                let x = (f64::from(i) / 16.0 - 1.0) * tan_y * 16.0 / 9.0;
                let y = (f64::from(j) / 9.0 - 1.0) * tan_y;
                rays.push((forward + right * x + up * y).normalize());
            }
        }
        rays
    }

    #[test]
    fn views_from_orbit_to_the_ground_converge_within_budget_without_holes() {
        let budget = MAX_LEAVES;
        let mut tree = Quadtree::default();
        let roots = tree.set_roots((0..6).map(|face| (Tile::root(face), node(Tile::root(face)))).collect());
        tree.restitch(&roots);
        let site = DVec3::new(0.3, 0.8, -0.52).normalize();
        let east = DVec3::Y.cross(site).normalize();
        let north = site.cross(east);
        let flight = [
            (6_500_000.0, -site),
            (400_000.0, -site),
            (40_000.0, (north - 0.33 * site).normalize()),
            (2_000.0, (north - 0.2 * site).normalize()),
            (60.0, (east - 0.1 * site).normalize()),
            (2.0, north),
            (2.0, (north - 2.0 * site).normalize()),
            (2.0, -site),
            // Across a cube corner and back up.
            (500.0, DVec3::new(1.0, 1.0, 1.0).normalize().cross(DVec3::X).normalize()),
            (3_000_000.0, -site),
        ];
        for (index, (altitude, forward)) in flight.into_iter().enumerate() {
            let direction = if index == 8 { DVec3::ONE } else { site };
            let (view, forward, up) = view(direction, altitude, forward);
            let rounds = converge(&mut tree, &view, budget);
            let leaves: Vec<_> = tree.leaves().map(|(tile, _, _)| tile).collect();
            assert!(leaves.len() <= budget, "{altitude}: {} leaves", leaves.len());
            // Edge neighbors stay within one level.
            for &tile in &leaves {
                for blocker in tree.split_blockers(tile) {
                    assert_eq!(blocker.level() + 1, tile.level());
                }
            }
            // Every ray that meets the ground meets a drawn leaf.
            let drawn: Vec<_> = tree
                .leaves()
                .filter(|(_, node, _)| view.visible(node))
                .map(|(tile, _, _)| tile)
                .collect();
            let mut hits = 0;
            for ray in rays(forward, up) {
                let b = view.eye.dot(ray);
                let c = view.eye.length_squared() - RADIUS * RADIUS;
                if b * b - c < 0.0 || b > 0.0 {
                    continue;
                }
                let ground = view.eye + ray * (-b - (b * b - c).sqrt());
                let (face, uv) = world_core::coordinates::surface_uv(ground);
                let leaf = leaves
                    .iter()
                    .copied()
                    .find(|&tile| {
                        Tile::containing(face, uv, tile.level()) == tile
                    })
                    .expect("leaves cover the sphere");
                assert!(drawn.contains(&leaf), "{altitude}: ray {ray} misses {leaf:?}");
                hits += 1;
            }
            assert!(hits > 0);
            let finest = drawn.iter().map(|tile| tile.level()).max().unwrap();
            if altitude <= 2.0 {
                assert_eq!(finest, MAX_LEVEL, "{altitude}");
            }
            // The nearest drawn spacing projects to about the split threshold.
            let worst = tree
                .leaves()
                .filter(|(tile, _, _)| tile.level() < MAX_LEVEL)
                .map(|(tile, node, _)| view.error(tile, node, RADIUS))
                .fold(0.0, f64::max);
            assert!(worst <= SPLIT_PIXELS, "{altitude}: {worst} px");
            println!(
                "{altitude} m: {} leaves, {} drawn, finest {finest}, {rounds} rounds",
                leaves.len(),
                drawn.len()
            );
        }
    }

    #[test]
    fn a_full_budget_trades_distant_detail_for_near_detail_without_cycling() {
        // Below the 1,146 leaves this flight wants at 2 m, above the graded
        // rings that edge balance needs around the camera.
        let budget = 360;
        let mut tree = Quadtree::default();
        let roots = tree.set_roots((0..6).map(|face| (Tile::root(face), node(Tile::root(face)))).collect());
        tree.restitch(&roots);
        let site = DVec3::new(0.3, 0.8, -0.52).normalize();
        let north = site.cross(DVec3::Y.cross(site).normalize());
        // Fill the budget at altitude, then descend and travel: the nearest
        // ground must still reach the finest level.
        for (altitude, along) in [(40_000.0, 0.0), (2.0, 0.0), (2.0, 1e-4), (2.0, 0.003)] {
            let direction = (site + north * along).normalize();
            let (view, _, _) = view(direction, altitude, (north - 0.3 * direction).normalize());
            converge(&mut tree, &view, budget);
            assert!(tree.leaf_count() <= budget);
            let nearest = tree
                .leaves()
                .min_by(|a, b| {
                    a.1.center.distance(view.eye).total_cmp(&b.1.center.distance(view.eye))
                })
                .unwrap()
                .0;
            if altitude <= 2.0 {
                assert_eq!(nearest.level(), MAX_LEVEL, "{along}: {nearest:?}");
            }
        }
    }

    #[test]
    fn shallow_water_refines_its_terrain_beyond_the_level_cap() {
        let site = DVec3::new(0.3, 0.8, -0.52).normalize();
        let north = site.cross(DVec3::Y.cross(site).normalize());
        // A channel 10 m ahead of the camera, under whose water the drawn
        // terrain of every tile down to the ground cap departs 0.3 m from
        // the bed.
        let channel = (site + north * 3e-6).normalize();
        let over = |tile: Tile| {
            let local = tile.local_of(channel);
            (0.0..=1.0).contains(&local.x) && (0.0..=1.0).contains(&local.y)
        };
        let wet = |tile: Tile| {
            let mut n = node(tile);
            if over(tile) && tile.level() < GROUND_MAX_LEVEL {
                n.water_error = 0.3;
            }
            n
        };
        let dry: &dyn Fn(Tile) -> Node = &node;
        for (make, finest) in [(dry, MAX_LEVEL), (&wet as &dyn Fn(Tile) -> Node, GROUND_MAX_LEVEL)] {
            let mut tree = Quadtree::default();
            let roots = tree.set_roots((0..6).map(|face| (Tile::root(face), make(Tile::root(face)))).collect());
            tree.restitch(&roots);
            let (view, _, _) = view(site, 5.0, (north - 0.1 * site).normalize());
            converge_with(&mut tree, &view, MAX_LEAVES, make);
            let level = tree.leaves().filter(|(tile, _, _)| over(*tile)).map(|(tile, _, _)| tile.level()).max();
            assert_eq!(level, Some(finest));
            assert!(tree.leaves().all(|(tile, _, _)| tile.level() <= finest));
        }
    }

    #[test]
    fn horizon_and_frustum_culling_is_conservative() {
        let (eye_view, _, _) = view(DVec3::Y, 1_000.0, DVec3::X);
        // Ground straight ahead at the horizon is visible; behind is not.
        let ahead = world_core::coordinates::surface_uv(DVec3::new(0.02, 1.0, 0.0).normalize());
        let tile = Tile::containing(ahead.0, ahead.1, 10);
        assert!(eye_view.visible(&node(tile)));
        let behind = world_core::coordinates::surface_uv(DVec3::new(-0.02, 1.0, 0.0).normalize());
        assert!(!eye_view.visible(&node(Tile::containing(behind.0, behind.1, 10))));
        // Beyond the horizon at the same bearing.
        let far = world_core::coordinates::surface_uv(DVec3::new(1.0, 0.3, 0.0).normalize());
        assert!(!eye_view.visible(&node(Tile::containing(far.0, far.1, 8))));
        // Looking down, the tile containing the nadir is visible.
        let (down, _, _) = view(DVec3::Y, 2.0, DVec3::new(0.0, -1.0, 0.01));
        let below = world_core::coordinates::surface_uv(DVec3::Y);
        assert!(down.visible(&node(Tile::containing(below.0, below.1, MAX_LEVEL))));
    }
}
