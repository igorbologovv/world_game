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
};
use std::time::Instant;
use world_core::runtime::PlanetFixedCamera;

// Fixed orbital sampling prevents mismatched edge tessellation. The shared
// Colibri pass still culls projected regions and chooses visibility work per pixel.
const ORBITAL_LEVEL: usize = 4;
const MIN_ORBITAL_ALTITUDE: f64 = 2_000_000.0;

/// Installs the existing Colibri terrain point pass with independent orbital tiles.
pub struct OrbitalGeographyPlugin(
    /// Prepared geography provider. It shares descriptors with the ocean adapter.
    pub Planet,
);

#[derive(Resource)]
pub(super) struct OrbitalTerrain {
    job: Option<Task<Vec<Patch>>>,
    patches: Vec<Patch>,
    material: Option<TerrainMaterial>,
    radius: f64,
}

impl Plugin for OrbitalGeographyPlugin {
    fn build(&self, app: &mut App) {
        if self.0.geography().is_none() || !point_surface::install_orbit(app) {
            return;
        }
        let planet = self.0.clone();
        let radius = planet.sea_level_radius_m();
        let job = AsyncComputeTaskPool::get().spawn(async move {
            let start = Instant::now();
            let patches = build_tiles(&planet);
            let vertices = patches
                .iter()
                .map(|patch| patch.vertices.len())
                .sum::<usize>();
            info!(
                "Colibri geography terrain tiles: {:.1} ms CPU, {} tiles, {} bytes of vertices",
                start.elapsed().as_secs_f64() * 1e3,
                patches.len(),
                vertices * size_of::<GroundVertex>(),
            );
            patches
        });
        app.insert_resource(OrbitalTerrain {
            job: Some(job),
            patches: Vec::new(),
            material: None,
            radius,
        })
        .add_systems(Startup, load_material)
        .add_systems(Update, collect_tiles);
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
}

fn build_tiles(planet: &Planet) -> Vec<Patch> {
    let mut tiles: Vec<_> = (0..6).map(Tile::root).collect();
    for _ in 0..ORBITAL_LEVEL {
        tiles = tiles.into_iter().flat_map(Tile::children).collect();
    }
    let radius = planet.sea_level_radius_m();
    tiles
        .into_iter()
        .filter_map(|tile| {
            let anchor = tile.direction(DVec2::splat(0.5)) * radius;
            let mut vertices = Vec::with_capacity((GRID + 1).pow(2));
            let mut has_land = false;
            for y in 0..=GRID {
                for x in 0..=GRID {
                    let uv = DVec2::new(x as f64, y as f64) / GRID as f64;
                    let direction = tile.direction(uv);
                    let point = PlanetPoint::from_cartesian(
                        igor_renderer::glam::DVec3::from_array(direction.to_array()),
                    )
                    .unwrap();
                    let sample = planet.sample(point);
                    let height = sample.bed_elevation_m;
                    has_land |= !sample.marine;
                    let position = (direction * (radius + height) - anchor).as_vec3();
                    vertices.push(GroundVertex {
                        position_height: position.extend(height as f32).to_array(),
                        normal_water: direction.as_vec3().extend(0.0).to_array(),
                        local: position.extend(0.0).to_array(),
                    });
                }
            }
            has_land.then(|| Patch {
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
    if eye_radius - terrain.radius < MIN_ORBITAL_ALTITUDE {
        return;
    }
    let axis = eye / eye_radius;
    // Conservative horizon test. A level-4 cube tile spans less than 0.13
    // radians and the low platform relief fits inside the remaining margin.
    let horizon = terrain.radius / eye_radius - 0.15;
    frame.patches.extend(
        terrain
            .patches
            .iter()
            .filter(|patch| DVec3::from_array(patch.anchor).dot(axis) >= terrain.radius * horizon)
            .cloned(),
    );
    frame.camera = Some(render_entity);
    frame.eye = eye;
    frame.radius = terrain.radius as f32;
    frame.material.clone_from(&terrain.material);
    frame.sun = lights
        .iter()
        .max_by(|(a, _), (b, _)| a.illuminance.total_cmp(&b.illuminance))
        .map_or(Vec3::Y, |(_, transform)| transform.back().as_vec3());
}
