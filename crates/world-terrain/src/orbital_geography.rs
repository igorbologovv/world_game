//! Feeds the independent surface into Colibri's existing orbital point tiles.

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
};
use igor_renderer::{
    planet_generation::{Planet, PlanetPoint},
    terrain::{GroundVertex, Patch},
    terrain_gpu::{
        write_background_debug, write_bedrock_debug, write_geology_debug, write_macrorelief_debug,
        write_mountain_debug, GeologyDebugMode, RidgeOverlay,
    },
};
use world_core::runtime::PlanetFixedCamera;

// Fixed orbital sampling prevents mismatched edge tessellation. The shared
// Colibri pass still culls projected regions and chooses visibility work per pixel.
const REGIONAL_VIEW_CEILING_M: f64 = 3_000_000.0;
// Below this altitude only a cap around the camera is sampled, at the finer
// aerial inspection level. Its tiles all share one level, so edges match.
const AERIAL_VIEW_CEILING_M: f64 = 50_000.0;

#[derive(Clone, Copy)]
struct GeographySampling {
    level: usize,
    horizon_margin: f64,
    /// Sample only a cap around the camera nadir, rebuilt as the camera moves.
    follows_camera: bool,
}

const ORBITAL: GeographySampling = GeographySampling {
    level: 4,
    horizon_margin: 0.15,
    follows_camera: false,
};

const REGIONAL: GeographySampling = GeographySampling {
    level: 5,
    horizon_margin: 0.08,
    follows_camera: false,
};

/// About 1.3 km between samples on the production planet. Only for
/// regional visual inspection; global terrain resolution is unchanged.
const AERIAL: GeographySampling = GeographySampling {
    level: 8,
    horizon_margin: 0.03,
    follows_camera: true,
};

/// Cap radius as a multiple of the angular horizon distance.
const AERIAL_CAP_HORIZONS: f64 = 1.08;
/// Half-angle of the sampled wedge around an oblique camera's heading. It
/// contains the horizontal field of view of aspect ratios up to 2.4 at the
/// default 45° vertical field of view.
const AERIAL_WEDGE_HALF_ANGLE: f64 = 55.0_f64.to_radians();
/// Ground around the nadir, in camera altitudes, sampled in every direction.
const AERIAL_NEAR_ALTITUDES: f64 = 4.0;
/// Rebuild once the nadir moves this fraction of the cap radius, or the cap
/// radius changes by more than this fraction.
const AERIAL_REBUILD_FRACTION: f64 = 0.3;
/// Rebuild once the heading turns by this angle.
const AERIAL_REBUILD_TURN: f64 = 12.0_f64.to_radians();

/// Planet-fixed ground region that aerial sampling covers: the cap within
/// the horizon, limited for an oblique camera to a wedge around its heading
/// and the ground near its nadir.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Region {
    center: DVec3,
    angle: f64,
    /// Unit tangent at the center along the camera's horizontal heading.
    heading: Option<DVec3>,
    near: f64,
}

impl Region {
    /// The region seen from a planet-fixed eye looking along `forward`.
    fn around(eye: DVec3, forward: DVec3, radius: f64) -> Self {
        let distance = eye.length().max(radius * (1.0 + 1e-6));
        let center = eye / eye.length();
        let horizontal = forward - center * forward.dot(center);
        // A camera looking almost straight down sees in every direction.
        // A camera looking almost straight down sees only the ground near
        // its nadir, in every direction.
        let heading = (horizontal.length() > 0.2 * forward.length()).then(|| horizontal.normalize());
        let near = AERIAL_NEAR_ALTITUDES * (distance - radius) / radius;
        let horizon = AERIAL_CAP_HORIZONS * (radius / distance).acos();
        Self {
            center,
            angle: if heading.is_some() { horizon } else { horizon.min(near) },
            heading,
            near,
        }
    }

    fn covers(self, wanted: Self) -> bool {
        let turned = match (self.heading, wanted.heading) {
            (Some(a), Some(b)) => a.angle_between(b) > AERIAL_REBUILD_TURN,
            (None, None) => false,
            _ => true,
        };
        !turned
            && self.center.angle_between(wanted.center) <= AERIAL_REBUILD_FRACTION * self.angle
            && (wanted.angle / self.angle - 1.0).abs() <= AERIAL_REBUILD_FRACTION
    }

    /// Whether a tile with this center direction and angular extent can
    /// reach the region.
    fn reaches(self, direction: DVec3, extent: f64) -> bool {
        let distance = self.center.angle_between(direction);
        if distance > self.angle + extent {
            return false;
        }
        let Some(heading) = self.heading else {
            return true;
        };
        if distance <= self.near + extent {
            return true;
        }
        let side = self.center.cross(heading);
        let bearing = direction.dot(side).atan2(direction.dot(heading));
        // A tile's extent widens its bearing range most when it is nearest.
        let spread = (extent.sin() / (distance - extent).max(1e-9).sin()).min(1.0).asin();
        bearing.abs() <= AERIAL_WEDGE_HALF_ANGLE + spread
    }
}

/// Installs the existing Colibri terrain point pass with independent orbital tiles.
pub struct OrbitalGeographyPlugin {
    planet: Planet,
    sampling: GeographySampling,
}

impl OrbitalGeographyPlugin {
    /// Use the prepared provider and select a seam-matched tile grid for this altitude.
    pub fn new(planet: Planet, altitude_m: f64) -> Self {
        let sampling = if altitude_m < AERIAL_VIEW_CEILING_M {
            AERIAL
        } else if altitude_m < REGIONAL_VIEW_CEILING_M {
            REGIONAL
        } else {
            ORBITAL
        };
        Self { planet, sampling }
    }
}

/// Orbital geography tile progress after the last update.
#[derive(Resource, Default)]
pub struct OrbitalGeographyResidency {
    /// The tiles of the selected view are complete for the sampled region.
    pub ready: bool,
    /// Number of asynchronous tile build tasks still scheduled.
    pub pending: usize,
}

#[derive(Resource)]
pub(super) struct OrbitalTerrain {
    planet: Planet,
    sampling: GeographySampling,
    geology: TileSet,
    bedrock: TileSet,
    macrorelief: TileSet,
    material: Option<TerrainMaterial>,
    radius: f64,
    geology_debug: GeologyDebugMode,
    ridge_overlay: Option<RidgeOverlay>,
    /// Sampled cap for camera-following sampling; `None` before the camera
    /// is known and for global sampling.
    region: Option<Region>,
}

impl OrbitalTerrain {
    /// Start building the tiles for the active diagnostic and the
    /// production view, for the current region.
    fn prepare(&mut self) {
        if self.sampling.follows_camera && self.region.is_none() {
            return;
        }
        let (planet, sampling, region) = (&self.planet, self.sampling, self.region);
        self.geology.prepare(planet, sampling.level, TilePayload::Geology, region);
        match TilePayload::of(self.geology_debug) {
            TilePayload::Bedrock => {
                self.bedrock.prepare(planet, sampling.level, TilePayload::Bedrock, region)
            }
            TilePayload::Macrorelief => self.macrorelief.prepare(
                planet,
                sampling.level,
                TilePayload::Macrorelief,
                region,
            ),
            TilePayload::Geology => {}
        }
    }

    /// Whether the active set is complete for the current region.
    fn ready(&self) -> bool {
        let active = self.active();
        (!self.sampling.follows_camera || self.region.is_some())
            && active.jobs.is_empty()
            && active.patches.is_some()
            && active.built == self.region
    }

    fn active(&self) -> &TileSet {
        match TilePayload::of(self.geology_debug) {
            TilePayload::Bedrock => &self.bedrock,
            TilePayload::Macrorelief => &self.macrorelief,
            TilePayload::Geology => &self.geology,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TilePayload {
    Geology,
    Bedrock,
    Macrorelief,
}

impl TilePayload {
    /// The tile set that carries a diagnostic mode's values.
    fn of(mode: GeologyDebugMode) -> Self {
        match mode {
            GeologyDebugMode::Bedrock => Self::Bedrock,
            GeologyDebugMode::Uplift
            | GeologyDebugMode::Relief
            | GeologyDebugMode::Background
            | GeologyDebugMode::MountainRelief => Self::Macrorelief,
            _ => Self::Geology,
        }
    }
}

#[derive(Default)]
struct TileSet {
    jobs: Vec<Task<Vec<Patch>>>,
    patches: Option<Vec<Patch>>,
    /// Region of the built patches and of the pending jobs.
    built: Option<Region>,
    building: Option<Region>,
}

impl TileSet {
    /// Build this set once, or again when the sampled region changed. The
    /// previous patches stay visible until the new ones are complete.
    fn prepare(&mut self, planet: &Planet, level: usize, payload: TilePayload, region: Option<Region>) {
        let current = if self.jobs.is_empty() {
            self.patches.as_ref().map(|_| self.built)
        } else {
            Some(self.building)
        };
        if current == Some(region) {
            return;
        }
        let tiles = select_tiles(level, region);
        let pool = AsyncComputeTaskPool::get();
        // Leave half the pool free so other asynchronous work keeps running.
        let tasks = (pool.thread_num() / 2).max(1);
        self.jobs = tiles
            .chunks(tiles.len().div_ceil(tasks).max(1))
            .map(|chunk| {
                let (planet, chunk) = (planet.clone(), chunk.to_vec());
                pool.spawn(async move { build_tiles(&planet, &chunk, level, payload) })
            })
            .collect();
        self.building = region;
    }

    fn collect(&mut self) {
        if self.jobs.is_empty() || !self.jobs.iter().all(Task::is_finished) {
            return;
        }
        let patches = self
            .jobs
            .drain(..)
            .flat_map(|job| block_on(poll_once(job)).expect("finished tile job"))
            .collect();
        self.patches = Some(patches);
        self.built = self.building;
    }
}

impl Plugin for OrbitalGeographyPlugin {
    fn build(&self, app: &mut App) {
        if self.planet.geography().is_none() || !point_surface::install_orbit(app) {
            return;
        }
        let mut terrain = OrbitalTerrain {
            planet: self.planet.clone(),
            sampling: self.sampling,
            geology: TileSet::default(),
            bedrock: TileSet::default(),
            macrorelief: TileSet::default(),
            material: None,
            radius: self.planet.sea_level_radius_m(),
            geology_debug: GeologyDebugMode::Normal,
            ridge_overlay: None,
            region: None,
        };
        terrain.prepare();
        app.insert_resource(terrain)
            .init_resource::<OrbitalGeographyResidency>()
            .add_systems(Startup, load_material)
            .add_systems(
                Update,
                (follow_camera, cycle_geology_debug, collect_tiles).chain(),
            );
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

fn collect_tiles(
    mut terrain: ResMut<OrbitalTerrain>,
    mut residency: ResMut<OrbitalGeographyResidency>,
) {
    terrain.geology.collect();
    terrain.bedrock.collect();
    terrain.macrorelief.collect();
    residency.ready = terrain.ready();
    residency.pending = [&terrain.geology, &terrain.bedrock, &terrain.macrorelief]
        .iter()
        .map(|set| set.jobs.len())
        .sum();
}

/// Move the aerial region with the camera, rebuilding only after a large
/// move or turn. Render-space axes are planet-fixed axes.
fn follow_camera(
    cameras: Query<(&PlanetFixedCamera, &GlobalTransform)>,
    mut terrain: ResMut<OrbitalTerrain>,
) {
    if !terrain.sampling.follows_camera {
        return;
    }
    let Ok((camera, transform)) = cameras.single() else {
        return;
    };
    let forward = transform.forward().as_vec3().as_dvec3();
    let wanted = Region::around(camera.0, forward, terrain.radius);
    if terrain.region.is_none_or(|region| !region.covers(wanted)) {
        terrain.region = Some(wanted);
        terrain.prepare();
    }
}

fn cycle_geology_debug(keys: Res<ButtonInput<KeyCode>>, mut terrain: ResMut<OrbitalTerrain>) {
    if keys.just_pressed(KeyCode::F4) {
        terrain.geology_debug = terrain.geology_debug.next();
        info!("Geology view: {}", terrain.geology_debug.label());
        terrain.prepare();
        if terrain.geology_debug == GeologyDebugMode::RidgeTree && terrain.ridge_overlay.is_none() {
            terrain.ridge_overlay = terrain.planet.ridge_tree().map(RidgeOverlay::from_tree);
        }
    }
}

/// Every tile of one level, or those of a cap, found by descending only into
/// tiles that can reach it.
fn select_tiles(level: usize, region: Option<Region>) -> Vec<Tile> {
    let mut tiles = Vec::new();
    let mut stack: Vec<_> = (0..6).rev().map(|face| (Tile::root(face), 0)).collect();
    while let Some((tile, depth)) = stack.pop() {
        if let Some(region) = region {
            let center = tile.direction(DVec2::splat(0.5));
            let extent = [DVec2::ZERO, DVec2::X, DVec2::Y, DVec2::ONE]
                .into_iter()
                .map(|corner| center.angle_between(tile.direction(corner)))
                .fold(0.0, f64::max);
            if !region.reaches(center, extent) {
                continue;
            }
        }
        if depth == level {
            tiles.push(tile);
        } else {
            // Reverse to keep the depth-first order of a full subdivision.
            stack.extend(tile.children().into_iter().rev().map(|child| (child, depth + 1)));
        }
    }
    tiles
}

fn build_tiles(planet: &Planet, tiles: &[Tile], level: usize, payload: TilePayload) -> Vec<Patch> {
    let radius = planet.sea_level_radius_m();
    // A conservative nominal cell footprint for the existing cube-sphere
    // grids. Shared vertices use the same footprint across tile/face edges.
    let footprint_m = 2.0 * radius / ((1 << level) * GRID) as f64;
    tiles
        .iter()
        .filter_map(|tile| {
            let anchor = tile.direction(DVec2::splat(0.5)) * radius;
            let mut vertices = Vec::with_capacity((GRID + 1).pow(2));
            let mut bedrock_points =
                (payload == TilePayload::Bedrock).then(|| Vec::with_capacity(vertices.capacity()));
            let mut has_land = false;
            for y in 0..=GRID {
                for x in 0..=GRID {
                    let uv = DVec2::new(x as f64, y as f64) / GRID as f64;
                    let direction = tile.direction(uv);
                    let point = PlanetPoint::from_cartesian(
                        igor_renderer::glam::DVec3::from_array(direction.to_array()),
                    )
                    .unwrap();
                    let sample = planet.sample_terrain(point, footprint_m);
                    let height = sample.surface.bed_elevation_m;
                    has_land |= !sample.surface.marine;
                    let position = (direction * (radius + height) - anchor).as_vec3();
                    let normal = planet.terrain_normal(point, &sample, footprint_m).as_vec3();
                    let mut vertex = GroundVertex {
                        position_height: position.extend(height as f32).to_array(),
                        normal_water: normal.extend(0.0).to_array(),
                        local: position.extend(0.0).to_array(),
                    };
                    if let Some(points) = &mut bedrock_points {
                        points.push(point.at_radius(radius + height));
                    } else if payload == TilePayload::Macrorelief {
                        write_macrorelief_debug(&mut vertex, sample.macrorelief);
                        write_background_debug(&mut vertex, sample.background_m);
                        write_mountain_debug(&mut vertex, sample.mountain_m);
                    } else if let Some(geology) = planet.sample_geology(point, footprint_m) {
                        write_geology_debug(&mut vertex, geology)
                    }
                    vertices.push(vertex);
                }
            }
            if !has_land {
                return None;
            }
            if let Some(points) = bedrock_points {
                for (vertex, point) in vertices.iter_mut().zip(points) {
                    if let Some(sample) = planet.sample_bedrock(point, footprint_m, true) {
                        write_bedrock_debug(vertex, sample);
                    }
                }
            }
            Some(Patch {
                anchor: anchor.to_array(),
                grid: GRID,
                vertices: vertices.into(),
            })
        })
        .collect()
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
    let eye = camera.0;
    let eye_radius = eye.length();
    if eye_radius <= terrain.radius {
        return;
    }
    let axis = eye / eye_radius;
    let horizon = terrain.radius / eye_radius - terrain.sampling.horizon_margin;
    let active = terrain.active();
    let (patches, mode) = if let Some(patches) = &active.patches {
        (patches, terrain.geology_debug)
    } else if let Some(patches) = &terrain.geology.patches {
        (patches, GeologyDebugMode::Normal)
    } else {
        return;
    };
    frame.patches.extend(
        patches
            .iter()
            .filter(|patch| DVec3::from_array(patch.anchor).dot(axis) >= terrain.radius * horizon)
            .cloned(),
    );
    frame.camera = Some(render_entity);
    frame.eye = eye;
    frame.radius = terrain.radius as f32;
    frame.geology_debug = mode;
    frame.ridge_overlay = if mode == GeologyDebugMode::RidgeTree {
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

    #[test]
    fn global_selection_matches_full_subdivision_order() {
        let mut full: Vec<_> = (0..6).map(Tile::root).collect();
        for _ in 0..3 {
            full = full.into_iter().flat_map(Tile::children).collect();
        }
        assert!(select_tiles(3, None) == full);
    }

    #[test]
    fn aerial_caps_cover_the_horizon_with_few_fine_tiles() {
        let radius = 3_389_500.0;
        let level = AERIAL.level;
        for (direction, altitude, look) in [
            (DVec3::new(0.3, 0.8, -0.52), 40_000.0, DVec3::new(0.2, -0.4, 0.9)),
            (DVec3::new(1.0, 1.0, 0.999), 40_000.0, DVec3::new(-1.0, 0.3, 0.1)),
            (DVec3::Y, 49_000.0, DVec3::new(0.0, -0.3, 1.0)),
            (DVec3::Y, 30_000.0, DVec3::NEG_Y),
        ] {
            let eye = direction.normalize() * (radius + altitude);
            let region = Region::around(eye, look.normalize(), radius);
            let tiles = select_tiles(level, Some(region));
            let horizon = (radius / eye.length()).acos();
            assert!(region.angle > horizon || region.heading.is_none());
            // Every direction within the cap lies in a selected tile.
            let (east, north) = {
                let east = region.center.any_orthonormal_vector();
                (east, region.center.cross(east))
            };
            for i in 0..64 {
                let azimuth = f64::from(i) * std::f64::consts::TAU / 64.0;
                for fraction in [0.0, 0.5, 0.99] {
                    let angle = fraction * region.angle;
                    let probe = region.center * angle.cos()
                        + (east * azimuth.cos() + north * azimuth.sin()) * angle.sin();
                    if !region.reaches(probe, 0.0) {
                        continue;
                    }
                    let nearest = tiles
                        .iter()
                        .map(|tile| tile.direction(DVec2::splat(0.5)).angle_between(probe))
                        .fold(f64::INFINITY, f64::min);
                    // A tile spans 2/2^level cube units, so a covered direction
                    // lies within half its diagonal of a tile center.
                    assert!(nearest < 1.5 / f64::from(1 << level), "{nearest}");
                }
            }
            // Each tile is 800 GPU regions, and one indirect dispatch takes
            // at most 65535·256/16 of them.
            assert!(tiles.len() < 1_250, "{} tiles", tiles.len());
        }
    }

    #[test]
    fn the_aerial_cap_rebuilds_only_after_large_moves() {
        let radius = 3_389_500.0;
        let eye = DVec3::new(0.0, 0.0, radius + 40_000.0);
        let look = DVec3::new(1.0, 0.0, -0.3);
        let region = Region::around(eye, look, radius);
        let rotate = |angle: f64| DVec3::new(angle.sin(), 0.0, angle.cos()) * (radius + 40_000.0);
        assert!(region.covers(Region::around(rotate(0.2 * region.angle), look, radius)));
        assert!(!region.covers(Region::around(rotate(0.4 * region.angle), look, radius)));
        assert!(!region.covers(Region::around(eye * 1.05, look, radius)));
        assert!(!region.covers(Region::around(eye, DVec3::new(0.0, 1.0, -0.3), radius)));
        assert!(region.covers(Region::around(eye, DVec3::new(1.0, 0.1, -0.3), radius)));
    }
}
