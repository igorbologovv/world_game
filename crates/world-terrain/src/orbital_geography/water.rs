//! Preliminary river water for the streamed geography tiles.
//!
//! Each tile job builds a ribbon mesh along the wet river reaches of the
//! planet's river terrain ([`igor_renderer::planet_generation::rivers`])
//! inside the tile, at the reconciled water-surface elevation and the mean
//! wetted width. Each tile clips the reach segments exactly at its border,
//! so neighbouring tiles of any level meet without overlaps or gaps, and
//! mitred cross-sections close the bends. A main
//! thread system keeps one opaque mesh entity per drawn tile with water at
//! its camera-relative position; the terrain pass depth-tests against it.
//!
//! For the legacy planetary rivers, a tile that resolves a channel draws
//! water at the reconciled level and omits sections whose centre is dry.
//! Coarse tiles filter channels
//! narrower than their sample spacing out of the terrain, so the ribbon is
//! widened to stay visible (about two pixels) and lifted above the tile's
//! own surface where the filtered banks would bury it. Reaches taper to a
//! point where the river dries or begins. Final river optics, flow and foam
//! are later work.
//! The watershed pilot draws water at the fitted stage and clips its full
//! surface at each tile boundary. Regional surface water meshes the cached
//! depth grid, with no river centerlines or terrain deformation.
//!
//! Lakes of the terrain routing are flat sheets at their level over the
//! tile's vertex grid wherever a lake's region covers a quad holding terrain
//! below the level; the depth test against the terrain draws the shore.
//! Lakes of the global hydrology are drawn the same way at their steady
//! stage. Inside a simulated landscape window
//! ([`igor_renderer::planet_generation::hydrology::landscape::EvolvedSurface`])
//! only the saved water is drawn. Base-only landscapes use the legacy
//! ribbons; analytical landscapes with a baked water field intersect its
//! hydraulic water surface (rivers, confluences and lakes as one level)
//! with the terrain triangles and render it with the inland-water optics,
//! driven by the field's current, turbulence and whitewater. Lakes of
//! the node lattice use their saved level.

mod regional;
mod watershed;
mod analytical;

use std::{collections::HashMap, sync::Arc};

use bevy::{
    asset::RenderAssetUsages,
    image::{ImageAddressMode, ImageFilterMode, ImageLoaderSettings, ImageSampler, ImageSamplerDescriptor},
    light::NotShadowCaster,
    math::{DVec2, DVec3},
    mesh::{Indices, PrimitiveTopology},
    pbr::MaterialPlugin,
    prelude::*,
    reflect::TypePath,
    render::render_resource::AsBindGroup,
    shader::{Shader, ShaderRef},
};
use igor_renderer::planet_generation::Planet;
use world_core::runtime::PlanetFixedCamera;

use super::{planet_point, OrbitalTerrain};
use crate::terrain_surface::{Tile, GRID};

/// Least bankfull width drawn, as a fraction of the tile's sample spacing.
const MIN_BANKFULL_FRACTION: f64 = 0.02;
/// Least drawn half-width, as a fraction of the sample spacing (one to two
/// pixels between the split and merge thresholds).
const MIN_HALF_WIDTH_FRACTION: f64 = 0.2;
/// Most pieces per reach segment.
const MAX_PIECES: usize = 4_096;

/// Inland water surface of one tile, in tile-local coordinates.
#[derive(Default)]
pub(super) struct WaterMesh {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    colors: Vec<[f32; 4]>,
    indices: Vec<u32>,
    physical_stage: bool,
    optical_uv: Vec<[f32; 2]>,
    origin_offset: DVec3,
}

impl WaterMesh {
    fn mesh(&self) -> Mesh {
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD)
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.positions.clone())
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals.clone())
            .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, self.colors.clone())
            .with_inserted_indices(Indices::U32(self.indices.clone()));
        if self.physical_stage {
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.optical_uv.clone());
        }
        mesh
    }
}

/// Bind the existing inland-water optics shader, with its river velocity,
/// measured depth, animated ripples, Fresnel reflection and absorption.
#[derive(Asset, AsBindGroup, TypePath, Clone)]
pub(super) struct StageWaterMaterial {
    #[texture(0)]
    #[sampler(1)]
    ripples: Handle<Image>,
    #[texture(2, dimension = "2d_array")]
    #[sampler(3)]
    cloud_map: Option<Handle<Image>>,
    #[texture(4, dimension = "2d_array")]
    cloud_irradiance: Option<Handle<Image>>,
    #[texture(5, sample_type = "float", filterable = false)]
    cloud_layout: Option<Handle<Image>>,
}

impl Material for StageWaterMaterial {
    fn alpha_mode(&self) -> AlphaMode { AlphaMode::Blend }
    fn vertex_shader() -> ShaderRef { "shaders/river_water.wesl".into() }
    fn fragment_shader() -> ShaderRef { "shaders/river_water.wesl".into() }
}

#[derive(Resource)]
struct WaterCloudModule(#[allow(dead_code)] Handle<Shader>);

pub(super) fn install(app: &mut App) {
    app.add_plugins(MaterialPlugin::<StageWaterMaterial>::default());
    // The orbital terrain mode does not otherwise install the inland-water
    // shader's shared cloud-light module.
    let shader = app.world_mut().resource_mut::<Assets<Shader>>().add(Shader::from_wesl(
        igor_renderer::cloud_light::CLOUD_LIGHT_CORE_WGSL, "shaders/colibri_cloud_light.wesl",
    ));
    app.insert_resource(WaterCloudModule(shader));
}

fn glam(v: DVec3) -> igor_renderer::glam::DVec3 {
    igor_renderer::glam::DVec3::from_array(v.to_array())
}
fn bevy_vec(v: igor_renderer::glam::DVec3) -> DVec3 {
    DVec3::from_array(v.to_array())
}

/// Water colour (linear) by mean discharge: shallow streams lighter and
/// greener, large rivers darker.
fn color(discharge_m3_s: f64) -> [f32; 4] {
    let t = ((discharge_m3_s.max(0.0) + 1.0).log10() / 4.3).clamp(0.0, 1.0) as f32;
    let shallow = [0.16, 0.30, 0.30];
    let deep = [0.025, 0.075, 0.11];
    [
        shallow[0] + (deep[0] - shallow[0]) * t,
        shallow[1] + (deep[1] - shallow[1]) * t,
        shallow[2] + (deep[2] - shallow[2]) * t,
        1.0,
    ]
}

/// The most the drawn terrain of a tile (grid `heights`, row-major, at
/// spacing `footprint_m`) departs from an analytical landscape's terrain
/// under its baked water, where that departure is a significant share of
/// the water's depth (m); 0 elsewhere. See [`analytical::terrain_error`].
pub(super) fn terrain_error(planet: &Planet, tile: Tile, footprint_m: f64, heights: &[f64]) -> f64 {
    planet
        .evolved_surface()
        .filter(|evolved| evolved.has_deformations())
        .map_or(0.0, |evolved| analytical::terrain_error(tile, footprint_m, heights, evolved))
}

/// Build the inland water mesh of a tile, or `None` without visible water.
/// `heights` are the tile's sampled grid elevations, row-major.
pub(super) fn build(planet: &Planet, tile: Tile, footprint_m: f64, anchor: DVec3, heights: &[f64]) -> Option<Arc<WaterMesh>> {
    if let Some(water) = planet.regional_water() {
        let hydraulic_surface = planet.regional_erosion().is_some_and(|erosion| {
            erosion.config().algorithm == igor_renderer::planet_generation::surface_water::erosion::ErosionAlgorithm::Coupled
        });
        return regional::build(water, tile, footprint_m, anchor, heights, hydraulic_surface).map(Arc::new);
    }
    let radius = planet.sea_level_radius_m();
    let center = tile.direction(DVec2::splat(0.5));
    let cap_m = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
        .map(|(x, y)| center.angle_between(tile.direction(DVec2::new(x, y))) * radius)
        .into_iter()
        .fold(0.0, f64::max)
        + 2.0 * footprint_m;
    let evolved = planet.evolved_surface().map(Arc::as_ref);
    if planet.global_hydrology().is_some() || evolved.is_some() {
        let mut mesh = WaterMesh::default();
        if let Some(evolved) = evolved {
            if evolved.has_deformations() && evolved.water_field().is_some() {
                analytical::build(tile, anchor, radius, footprint_m, heights, evolved, &mut mesh);
                mesh.physical_stage = !mesh.indices.is_empty();
            } else {
                let reaches = evolved.water_reaches(glam(center), cap_m, MIN_BANKFULL_FRACTION * footprint_m);
                ribbons(planet, tile, footprint_m, anchor, heights, &reaches, &mut mesh);
            }
        }
        let water_anchor = anchor + mesh.origin_offset;
        sheets(planet, evolved, radius, tile, water_anchor, heights, &mut mesh);
        return (!mesh.indices.is_empty()).then(|| Arc::new(mesh));
    }
    let rivers = planet.rivers();
    let pilot = planet.watershed_pilot();
    if rivers.is_none() && pilot.is_none() {
        return None;
    }
    if let Some(pilot) = pilot {
        let min_width = watershed::MIN_BANKFULL_FRACTION * footprint_m;
        let reaches = pilot.water_reaches(glam(center), cap_m, min_width);
        return watershed::build(tile, anchor, radius, footprint_m, &reaches).map(Arc::new);
    }
    let rivers = rivers?;
    let min_width = MIN_BANKFULL_FRACTION * footprint_m;
    let reaches = rivers.water_reaches(glam(center), cap_m, min_width);
    let has_lakes = rivers.network().lakes_near(planet_point(center), cap_m).next().is_some();
    if reaches.is_empty() && !has_lakes {
        return None;
    }
    let mut mesh = WaterMesh::default();
    ribbons(planet, tile, footprint_m, anchor, heights, &reaches, &mut mesh);
    if has_lakes {
        lakes(planet, tile, anchor, heights, &mut mesh);
    }
    (!mesh.indices.is_empty()).then(|| Arc::new(mesh))
}

/// River ribbons of `reaches` inside the tile, clipped at its border.
fn ribbons(
    planet: &Planet,
    tile: Tile,
    footprint_m: f64,
    anchor: DVec3,
    heights: &[f64],
    reaches: &[igor_renderer::planet_generation::rivers::WaterReach],
    mesh: &mut WaterMesh,
) {
    let radius = planet.sea_level_radius_m();
    let lift = 0.3 + 0.03 * footprint_m;
    let bilinear = |local: DVec2| {
        let g = (local.clamp(DVec2::ZERO, DVec2::ONE) * GRID as f64).min(DVec2::splat(GRID as f64 - 1e-9));
        let (x, y) = (g.x as usize, g.y as usize);
        let (fx, fy) = (g.x - x as f64, g.y - y as f64);
        let h = |x: usize, y: usize| heights[y * (GRID + 1) + x];
        (h(x, y) * (1.0 - fx) + h(x + 1, y) * fx) * (1.0 - fy) + (h(x, y + 1) * (1.0 - fx) + h(x + 1, y + 1) * fx) * fy
    };
    // One cross-section: left, centre and right vertices at one level.
    // Unresolved water is lifted over the filtered terrain.
    let level_at = |p: DVec3, water: f64, resolved: bool| {
        let terrain = planet.sample_terrain(planet_point(p), footprint_m).surface.bed_elevation_m;
        if resolved {
            (terrain <= water + 0.25).then_some(water)
        } else {
            Some(water.max(terrain.max(bilinear(tile.local_of(p))) + lift))
        }
    };
    let section = |mesh: &mut WaterMesh, p: DVec3, across: DVec3, level: f64, half: f64, rgba: [f32; 4]| {
        for side in [-1.0, 0.0, 1.0] {
            let q = (p + across * (side * half / radius)).normalize();
            mesh.positions.push((q * (radius + level) - anchor).as_vec3().to_array());
            mesh.normals.push(q.as_vec3().to_array());
            mesh.colors.push(rgba);
        }
    };
    for reach in reaches {
        // Coarse tiles thin vertices on a common distance grid.
        let step = (0.5 * footprint_m) as f32;
        let bucket = |v: &igor_renderer::planet_generation::rivers::WaterVertex| (v.distance_m / step).floor();
        let vertices = &reach.vertices;
        let kept: Vec<_> = vertices
            .iter()
            .enumerate()
            .filter(|&(i, v)| i == 0 || i + 1 == vertices.len() || bucket(v) != bucket(&vertices[i - 1]))
            .map(|(_, v)| *v)
            .collect();
        if kept.len() < 2 {
            continue;
        }
        // Mitred cross directions at the vertices, so consecutive segments
        // share their end sections and bends close without wedges.
        let points: Vec<DVec3> = kept.iter().map(|v| bevy_vec(v.point)).collect();
        let tangent = |i: usize| (points[i + 1] - points[i]).normalize_or_zero();
        let across: Vec<DVec3> = (0..points.len())
            .map(|i| {
                let t = match i {
                    0 => tangent(0),
                    i if i + 1 == points.len() => tangent(i - 1),
                    i => (tangent(i - 1) + tangent(i)).normalize_or_zero(),
                };
                let normal = t.cross(points[i]).normalize_or_zero();
                // Keep the ribbon's width through sharp bends, within limits.
                let cos = if i == 0 || i + 1 == points.len() { 1.0 } else { tangent(i - 1).dot(t).abs().max(0.5) };
                normal / cos
            })
            .collect();
        let inside = |p: DVec3| {
            let local = tile.local_of(p);
            (0.0..1.0).contains(&local.x) && (0.0..1.0).contains(&local.y)
        };
        for k in 0..points.len() - 1 {
            let (a, b) = (points[k], points[k + 1]);
            let (ua, ub) = (across[k], across[k + 1]);
            if ua == DVec3::ZERO || ub == DVec3::ZERO {
                continue;
            }
            let length = a.angle_between(b) * radius;
            let pieces = ((length / footprint_m.max(1.0)).ceil() as usize).clamp(1, MAX_PIECES);
            let (va, vb) = (&kept[k], &kept[k + 1]);
            // Zero-width end vertices taper the ribbon to a point.
            let tip = |v: &igor_renderer::planet_generation::rivers::WaterVertex| if v.half_bankfull_m > 0.0 { 1.0 } else { 0.0 };
            let (tip_a, tip_b) = (tip(va), tip(vb));
            let resolved_bankfull = va.half_bankfull_m.max(vb.half_bankfull_m);
            let at = |t: f64| {
                let lerp = |x: f32, y: f32| f64::from(x) + (f64::from(y) - f64::from(x)) * t;
                let taper = tip_a + (tip_b - tip_a) * t;
                // Widths of the open end of a tapered segment.
                let (wa, wb) = (if tip_a > 0.0 { va } else { vb }, if tip_b > 0.0 { vb } else { va });
                let half_wet = lerp(wa.half_wet_m, wb.half_wet_m);
                let half_bankfull = lerp(wa.half_bankfull_m, wb.half_bankfull_m);
                (
                    a.lerp(b, t).normalize(),
                    ua.lerp(ub, t),
                    lerp(va.water_surface_m, vb.water_surface_m),
                    // A channel the tile resolves shows its own wetted width:
                    // the banks rise above the water just beyond it and form
                    // the shore. A narrower channel is drawn between the
                    // wetted and bankfull widths and at least a fraction of
                    // the sample spacing, so it stays visible.
                    taper
                        * if half_bankfull >= footprint_m {
                            1.1 * half_wet
                        } else {
                            (0.5 * (half_wet + half_bankfull)).max(MIN_HALF_WIDTH_FRACTION * footprint_m)
                        },
                    color(lerp(va.discharge_m3_s, vb.discharge_m3_s)),
                )
            };
            // Where the segment crosses the tile's border between `t_in`
            // (inside) and `t_out` (outside).
            let crossing = |mut t_in: f64, mut t_out: f64| {
                for _ in 0..24 {
                    let t = 0.5 * (t_in + t_out);
                    if inside(a.lerp(b, t).normalize()) {
                        t_in = t;
                    } else {
                        t_out = t;
                    }
                }
                t_in
            };
            for i in 0..pieces {
                let (mut t0, mut t1) = (i as f64 / pieces as f64, (i + 1) as f64 / pieces as f64);
                // Each tile draws exactly its own part of the segment, so
                // neighbouring tiles of any level meet at the border.
                match (inside(a.lerp(b, t0).normalize()), inside(a.lerp(b, t1).normalize())) {
                    (true, true) => {}
                    (true, false) => t1 = crossing(t0, t1),
                    (false, true) => t0 = crossing(t1, t0),
                    (false, false) => continue,
                }
                if t1 <= t0 {
                    continue;
                }
                let resolved = f64::from(resolved_bankfull) >= footprint_m;
                let (s0, s1) = (at(t0), at(t1));
                let (Some(level0), Some(level1)) = (level_at(s0.0, s0.2, resolved), level_at(s1.0, s1.2, resolved)) else {
                    continue;
                };
                let base = mesh.positions.len() as u32;
                for ((p, side, _, half, rgba), level) in [(s0, level0), (s1, level1)] {
                    section(mesh, p, side, level, half, rgba);
                }
                let [l0, c0, r0, l1, c1, r1] = [0, 1, 2, 3, 4, 5].map(|k| base + k);
                mesh.indices.extend_from_slice(&[l0, c0, l1, c0, c1, l1, c0, r0, c1, r0, r1, c1]);
            }
        }
    }
}

/// Lake sheets over the tile's vertex grid: a quad at a lake's level where
/// one of its corners lies in the lake's region and the terrain at one of
/// them lies below the level.
fn lakes(planet: &Planet, tile: Tile, anchor: DVec3, heights: &[f64], mesh: &mut WaterMesh) {
    let Some(rivers) = planet.rivers() else { return };
    let network = rivers.network();
    let radius = planet.sea_level_radius_m();
    let n = GRID + 1;
    let directions: Vec<DVec3> = (0..n * n)
        .map(|i| tile.direction(DVec2::new((i % n) as f64 / GRID as f64, (i / n) as f64 / GRID as f64)))
        .collect();
    let lake: Vec<Option<(u32, f64, f64)>> = directions
        .iter()
        .map(|&p| network.lake_at(planet_point(p)).map(|l| (l.id, l.level_m, l.inflow_m3_s)))
        .collect();
    for y in 0..GRID {
        for x in 0..GRID {
            let corners = [y * n + x, y * n + x + 1, (y + 1) * n + x, (y + 1) * n + x + 1];
            let Some((_, level, inflow)) = corners.iter().find_map(|&i| lake[i]) else { continue };
            if !corners.iter().any(|&i| heights[i] < level) {
                continue;
            }
            let base = mesh.positions.len() as u32;
            for &i in &corners {
                let q = directions[i];
                mesh.positions.push((q * (radius + level) - anchor).as_vec3().to_array());
                mesh.normals.push(q.as_vec3().to_array());
                mesh.colors.push(color(inflow.max(1_000.0)));
            }
            mesh.indices.extend_from_slice(&[base, base + 2, base + 1, base + 1, base + 2, base + 3]);
        }
    }
}

/// Lake sheets on the tile's vertex grid: a quad where a corner lies in a
/// lake and the terrain at one corner lies below its level. Inside a
/// simulated window the lakes are the simulation's; elsewhere they are the
/// global hydrology's at their steady stage.
fn sheets(
    planet: &Planet,
    evolved: Option<&igor_renderer::planet_generation::hydrology::landscape::EvolvedSurface>,
    radius: f64,
    tile: Tile,
    anchor: DVec3,
    heights: &[f64],
    mesh: &mut WaterMesh,
) {
    let global = planet.global_hydrology();
    let n = GRID + 1;
    let directions: Vec<DVec3> = (0..n * n)
        .map(|i| tile.direction(DVec2::new((i % n) as f64 / GRID as f64, (i / n) as f64 / GRID as f64)))
        .collect();
    let lake: Vec<Option<(f64, f64)>> = directions
        .iter()
        .map(|&p| {
            let p = planet_point(p);
            match evolved {
                Some(e) if e.weight(p) > 0.0 => e.lake_near(p),
                _ => global.and_then(|g| g.lake_at(p)).map(|(_, l)| (l.stage_m, l.inflow_m3_s)),
            }
        })
        .collect();
    if lake.iter().all(Option::is_none) {
        return;
    }
    for y in 0..GRID {
        for x in 0..GRID {
            let corners = [y * n + x, y * n + x + 1, (y + 1) * n + x, (y + 1) * n + x + 1];
            let Some((level, inflow)) = corners.iter().find_map(|&i| lake[i]) else { continue };
            if !corners.iter().any(|&i| heights[i] < level) {
                continue;
            }
            let base = mesh.positions.len() as u32;
            for &i in &corners {
                let q = directions[i];
                mesh.positions.push((q * (radius + level) - anchor).as_vec3().to_array());
                mesh.normals.push(q.as_vec3().to_array());
                if mesh.physical_stage {
                    mesh.colors.push([0.0, 0.0, 0.0, (level - heights[i]) as f32]);
                    mesh.optical_uv.push([0.0, 1.0]);
                } else {
                    mesh.colors.push(color(inflow.max(1_000.0)));
                }
            }
            mesh.indices.extend_from_slice(&[base, base + 2, base + 1, base + 1, base + 2, base + 3]);
        }
    }
}

/// Marks river water mesh entities.
#[derive(Component)]
pub(super) struct RiverWater;

/// Marks the meshes of an analytical landscape's hydraulic water (drawn
/// from its baked water field).
#[derive(Component)]
pub(super) struct HydraulicWater;

/// Whether the meshes of an analytical landscape's hydraulic water are
/// drawn. The Colibri water renderer, which draws that water otherwise, hides
/// them; other inland water meshes are unaffected.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct HydraulicWaterMeshes {
    /// Draw the meshes.
    pub visible: bool,
}

impl Default for HydraulicWaterMeshes {
    fn default() -> Self {
        Self { visible: true }
    }
}

/// Water entities by tile, with the mesh they were made from.
#[derive(Default)]
pub(super) struct WaterEntities {
    material: Option<Handle<StandardMaterial>>,
    physical_material: Option<Handle<StageWaterMaterial>>,
    /// Entity and the address of its mesh data (identity only).
    live: HashMap<Tile, (Entity, usize)>,
}

/// Keep one water mesh entity per drawn tile with water, placed relative
/// to the camera like the rest of the render space.
pub(super) fn sync(
    mut commands: Commands,
    terrain: Res<OrbitalTerrain>,
    cameras: Query<&PlanetFixedCamera>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut stage_materials: ResMut<Assets<StageWaterMaterial>>,
    asset_server: Res<AssetServer>,
    mut state: Local<WaterEntities>,
    mut transforms: Query<&mut Transform, With<RiverWater>>,
    shown: Option<Res<HydraulicWaterMeshes>>,
    mut hydraulic: Query<&mut Visibility, With<HydraulicWater>>,
) {
    let visibility = if shown.is_none_or(|shown| shown.visible) { Visibility::Inherited } else { Visibility::Hidden };
    for mut v in &mut hydraulic {
        v.set_if_neq(visibility);
    }
    let Ok(eye) = cameras.single().map(|camera| camera.0) else {
        return;
    };
    let material = state
        .material
        .get_or_insert_with(|| {
            materials.add(StandardMaterial {
                base_color: Color::WHITE,
                perceptual_roughness: 0.12,
                reflectance: 0.35,
                double_sided: true,
                cull_mode: None,
                ..default()
            })
        })
        .clone();
    let physical_material = state.physical_material.get_or_insert_with(|| {
        let ripples = asset_server.load_builder().with_settings(|settings: &mut ImageLoaderSettings| {
            settings.is_srgb = false;
            settings.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
                address_mode_u: ImageAddressMode::Repeat,
                address_mode_v: ImageAddressMode::Repeat,
                mipmap_filter: ImageFilterMode::Linear,
                ..ImageSamplerDescriptor::linear()
            });
        }).load("textures/water/freshwater.ktx2");
        stage_materials.add(StageWaterMaterial { ripples, cloud_map: None, cloud_irradiance: None, cloud_layout: None })
    }).clone();
    let mut keep: HashMap<Tile, (Entity, usize)> = HashMap::with_capacity(terrain.water.len());
    for (tile, anchor, water) in &terrain.water {
        let translation = (*anchor + water.origin_offset - eye).as_vec3();
        let ptr = Arc::as_ptr(water) as usize;
        match state.live.remove(tile) {
            Some((entity, old)) if old == ptr => {
                if let Ok(mut transform) = transforms.get_mut(entity) {
                    transform.translation = translation;
                }
                keep.insert(*tile, (entity, ptr));
            }
            previous => {
                if let Some((entity, _)) = previous {
                    commands.entity(entity).despawn();
                }
                let mut entity = commands.spawn((
                        Mesh3d(meshes.add(water.mesh())),
                        Transform::from_translation(translation),
                        NotShadowCaster,
                        RiverWater,
                    ));
                if water.physical_stage {
                    entity.insert((MeshMaterial3d(physical_material.clone()), HydraulicWater, visibility));
                } else {
                    entity.insert(MeshMaterial3d(material.clone()));
                }
                keep.insert(*tile, (entity.id(), ptr));
            }
        }
    }
    for (_, (entity, _)) in state.live.drain() {
        commands.entity(entity).despawn();
    }
    state.live = keep;
}
