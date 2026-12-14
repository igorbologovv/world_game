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
    terrain_gpu::{write_bedrock_debug, write_geology_debug, GeologyDebugMode},
};
use world_core::runtime::PlanetFixedCamera;

// Fixed orbital sampling prevents mismatched edge tessellation. The shared
// Colibri pass still culls projected regions and chooses visibility work per pixel.
const ORBITAL_LEVEL: usize = 4;
const REGIONAL_LEVEL: usize = 5;

/// Installs the existing Colibri terrain point pass with independent orbital tiles.
pub struct OrbitalGeographyPlugin {
    planet: Planet,
    level: usize,
}

impl OrbitalGeographyPlugin {
    /// Use the prepared provider and select a seam-matched tile grid for this altitude.
    pub fn new(planet: Planet, altitude_m: f64) -> Self {
        let level = if altitude_m < 3_000_000.0 {
            REGIONAL_LEVEL
        } else {
            ORBITAL_LEVEL
        };
        Self { planet, level }
    }
}

#[derive(Resource)]
pub(super) struct OrbitalTerrain {
    planet: Planet,
    level: usize,
    job: Option<Task<Vec<Patch>>>,
    patches: Vec<Patch>,
    bedrock_job: Option<Task<Vec<Patch>>>,
    bedrock_patches: Option<Vec<Patch>>,
    material: Option<TerrainMaterial>,
    radius: f64,
    horizon_margin: f64,
    geology_debug: GeologyDebugMode,
}

impl Plugin for OrbitalGeographyPlugin {
    fn build(&self, app: &mut App) {
        if self.planet.geography().is_none() || !point_surface::install_orbit(app) {
            return;
        }
        let planet = self.planet.clone();
        let level = self.level;
        let radius = planet.sea_level_radius_m();
        let job =
            AsyncComputeTaskPool::get().spawn(async move { build_tiles(&planet, level, false) });
        app.insert_resource(OrbitalTerrain {
            planet: self.planet.clone(),
            level,
            job: Some(job),
            patches: Vec::new(),
            bedrock_job: None,
            bedrock_patches: None,
            material: None,
            radius,
            // A level-4 cube tile spans less than 0.13 radians. Level 5
            // halves the angular footprint, including along face boundaries.
            horizon_margin: if level == ORBITAL_LEVEL { 0.15 } else { 0.08 },
            geology_debug: GeologyDebugMode::Normal,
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
    if let Some(patches) = terrain
        .job
        .as_mut()
        .and_then(|job| block_on(poll_once(job)))
    {
        terrain.patches = patches;
        terrain.job = None;
    }
    if let Some(patches) = terrain
        .bedrock_job
        .as_mut()
        .and_then(|job| block_on(poll_once(job)))
    {
        terrain.bedrock_patches = Some(patches);
        terrain.bedrock_job = None;
    }
}

fn cycle_geology_debug(keys: Res<ButtonInput<KeyCode>>, mut terrain: ResMut<OrbitalTerrain>) {
    if keys.just_pressed(KeyCode::F4) {
        terrain.geology_debug = terrain.geology_debug.next();
        info!("Geology view: {}", terrain.geology_debug.label());
        if terrain.geology_debug == GeologyDebugMode::Bedrock
            && terrain.bedrock_patches.is_none()
            && terrain.bedrock_job.is_none()
        {
            let planet = terrain.planet.clone();
            let level = terrain.level;
            terrain.bedrock_job = Some(
                AsyncComputeTaskPool::get().spawn(async move { build_tiles(&planet, level, true) }),
            );
        }
    }
}

fn build_tiles(planet: &Planet, level: usize, bedrock: bool) -> Vec<Patch> {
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
            let mut bedrock_points = bedrock.then(|| Vec::with_capacity(vertices.capacity()));
            let mut has_land = false;
            for y in 0..=GRID {
                for x in 0..=GRID {
                    let uv = DVec2::new(x as f64, y as f64) / GRID as f64;
                    let direction = tile.direction(uv);
                    let point = PlanetPoint::from_cartesian(
                        igor_renderer::glam::DVec3::from_array(direction.to_array()),
                    )
                    .unwrap();
                    let (sample, geology) = if bedrock {
                        (planet.sample(point), None)
                    } else {
                        planet.sample_with_geology(point, footprint_m)
                    };
                    let height = sample.bed_elevation_m;
                    has_land |= !sample.marine;
                    let position = (direction * (radius + height) - anchor).as_vec3();
                    let mut vertex = GroundVertex {
                        position_height: position.extend(height as f32).to_array(),
                        normal_water: direction.as_vec3().extend(0.0).to_array(),
                        local: position.extend(0.0).to_array(),
                    };
                    if let Some(points) = &mut bedrock_points {
                        points.push(point.at_radius(radius + height));
                    } else if let Some(geology) = geology {
                        write_geology_debug(&mut vertex, geology);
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
    let horizon = terrain.radius / eye_radius - terrain.horizon_margin;
    let (patches, mode) = if terrain.geology_debug == GeologyDebugMode::Bedrock {
        terrain
            .bedrock_patches
            .as_ref()
            .map_or((&terrain.patches, GeologyDebugMode::Normal), |patches| {
                (patches, GeologyDebugMode::Bedrock)
            })
    } else {
        (&terrain.patches, terrain.geology_debug)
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
    frame.material.clone_from(&terrain.material);
    frame.sun = lights
        .iter()
        .max_by(|(a, _), (b, _)| a.illuminance.total_cmp(&b.illuminance))
        .map_or(Vec3::Y, |(_, transform)| transform.back().as_vec3());
}
