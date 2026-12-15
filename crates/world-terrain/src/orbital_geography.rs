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
        GeologyDebugMode, RidgeOverlay,
    },
};
use world_core::runtime::PlanetFixedCamera;

// Fixed orbital sampling prevents mismatched edge tessellation. The shared
// Colibri pass still culls projected regions and chooses visibility work per pixel.
const REGIONAL_VIEW_CEILING_M: f64 = 3_000_000.0;

#[derive(Clone, Copy)]
struct GeographySampling {
    level: usize,
    horizon_margin: f64,
}

const ORBITAL: GeographySampling = GeographySampling {
    level: 4,
    horizon_margin: 0.15,
};

const REGIONAL: GeographySampling = GeographySampling {
    level: 5,
    horizon_margin: 0.08,
};

/// Installs the existing Colibri terrain point pass with independent orbital tiles.
pub struct OrbitalGeographyPlugin {
    planet: Planet,
    sampling: GeographySampling,
}

impl OrbitalGeographyPlugin {
    /// Use the prepared provider and select a seam-matched tile grid for this altitude.
    pub fn new(planet: Planet, altitude_m: f64) -> Self {
        let sampling = if altitude_m < REGIONAL_VIEW_CEILING_M {
            REGIONAL
        } else {
            ORBITAL
        };
        Self { planet, sampling }
    }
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
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TilePayload {
    Geology,
    Bedrock,
    Macrorelief,
}

#[derive(Default)]
struct TileSet {
    job: Option<Task<Vec<Patch>>>,
    patches: Option<Vec<Patch>>,
}

impl TileSet {
    fn prepare(&mut self, planet: &Planet, level: usize, payload: TilePayload) {
        if self.patches.is_none() && self.job.is_none() {
            let planet = planet.clone();
            self.job = Some(
                AsyncComputeTaskPool::get()
                    .spawn(async move { build_tiles(&planet, level, payload) }),
            );
        }
    }

    fn collect(&mut self) {
        if let Some(patches) = self.job.as_mut().and_then(|job| block_on(poll_once(job))) {
            self.patches = Some(patches);
            self.job = None;
        }
    }
}

impl Plugin for OrbitalGeographyPlugin {
    fn build(&self, app: &mut App) {
        if self.planet.geography().is_none() || !point_surface::install_orbit(app) {
            return;
        }
        let sampling = self.sampling;
        let radius = self.planet.sea_level_radius_m();
        let mut geology = TileSet::default();
        geology.prepare(&self.planet, sampling.level, TilePayload::Geology);
        app.insert_resource(OrbitalTerrain {
            planet: self.planet.clone(),
            sampling,
            geology,
            bedrock: TileSet::default(),
            macrorelief: TileSet::default(),
            material: None,
            radius,
            geology_debug: GeologyDebugMode::Normal,
            ridge_overlay: None,
        })
        .add_systems(Startup, load_material)
        .add_systems(Update, (collect_tiles, cycle_geology_debug));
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

fn collect_tiles(mut terrain: ResMut<OrbitalTerrain>) {
    terrain.geology.collect();
    terrain.bedrock.collect();
    terrain.macrorelief.collect();
}

fn cycle_geology_debug(keys: Res<ButtonInput<KeyCode>>, mut terrain: ResMut<OrbitalTerrain>) {
    if keys.just_pressed(KeyCode::F4) {
        terrain.geology_debug = terrain.geology_debug.next();
        info!("Geology view: {}", terrain.geology_debug.label());
        let terrain = &mut *terrain;
        match terrain.geology_debug {
            GeologyDebugMode::Bedrock => terrain.bedrock.prepare(
                &terrain.planet,
                terrain.sampling.level,
                TilePayload::Bedrock,
            ),
            GeologyDebugMode::Uplift | GeologyDebugMode::Relief | GeologyDebugMode::Background => {
                terrain.macrorelief.prepare(
                    &terrain.planet,
                    terrain.sampling.level,
                    TilePayload::Macrorelief,
                )
            }
            GeologyDebugMode::RidgeTree if terrain.ridge_overlay.is_none() => {
                terrain.ridge_overlay = terrain.planet.ridge_tree().map(RidgeOverlay::from_tree);
            }
            _ => {}
        }
    }
}

fn build_tiles(planet: &Planet, level: usize, payload: TilePayload) -> Vec<Patch> {
    let mut tiles: Vec<_> = (0..6).map(Tile::root).collect();
    for _ in 0..level {
        tiles = tiles.into_iter().flat_map(Tile::children).collect();
    }
    let radius = planet.sea_level_radius_m();
    // A conservative nominal cell footprint for the existing cube-sphere
    // grids. Shared vertices use the same footprint across tile/face edges.
    let footprint_m = 2.0 * radius / ((1 << level) * GRID) as f64;
    tiles
        .into_iter()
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
    let active = match terrain.geology_debug {
        GeologyDebugMode::Bedrock => &terrain.bedrock,
        GeologyDebugMode::Uplift | GeologyDebugMode::Relief | GeologyDebugMode::Background => {
            &terrain.macrorelief
        }
        _ => &terrain.geology,
    };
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
