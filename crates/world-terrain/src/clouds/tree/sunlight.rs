//! Bevy adapter of Colibri's planetary cloud sunlight
//! (`igor_renderer::cloud_tree::CloudSunlight`), publishing it as
//! [`world_core::cloud_light`] for Bevy consumers.
//!
//! Colibri does the work: it places two nested sun-space cascades around
//! the camera (`SunlightFrame::around`: snapped to their texels in planet
//! coordinates, so the field does not swim while the camera moves or the
//! floating origin recentres, and sized in powers of two by altitude), bakes
//! them from every cloud in range (not only the visible ones,
//! [`Population::casters`](super::population::Population::casters)) into
//! textures it owns before any surface pass, and evaluates them in WGSL.
//! This adapter only feeds it Bevy's camera, sun and clouds, copies its
//! placement and render-space layout into [`CloudSunlight`], registers its
//! textures as the render world's images behind the resource's handles,
//! and registers its WGSL as the WESL module
//! `shaders/colibri_cloud_light`.
//!
//! | Variable | Default | Meaning |
//! | --- | --- | --- |
//! | `IGOR_CLOUD_LIGHTING` | `1` | `0` lights every surface as before, without cloud sunlight |
//! | `IGOR_CLOUD_LIGHT_RES` | `1024` | texels per cascade side |
//! | `IGOR_CLOUD_LIGHT_NEAR_KM` | `24` | half side of the finest cascade on the ground, km |
//! | `IGOR_CLOUD_LIGHT_DEBUG` | `0` | `1` paints the terrain with the field: direct transmittance (red), sky transmission (green), 4x scattered fraction (blue); `2` lights the terrain without any direct sun |

use std::sync::Arc;

use bevy::{
    math::{DVec3, Vec4},
    prelude::*,
    render::{
        render_asset::RenderAssets,
        render_resource::{Sampler, Texture, TextureView},
        renderer::{RenderDevice, RenderQueue},
        texture::GpuImage,
        Extract, ExtractSchedule, Render, RenderApp, RenderSystems,
    },
    shader::Shader,
};
use igor_renderer::cloud_light::{CloudLightPlacement, CloudLightUniform, CLOUD_LIGHT_CORE_WGSL};
use igor_renderer::cloud_tree::{CloudField, CloudInstance, CloudSunlight as SunlightBaker, SunlightFrame, SunlightInput, SunlightStats};
use igor_renderer::glam::{DQuat as GDQuat, DVec3 as GDVec3};
use world_core::{
    cloud_light::{CloudSunlight, CloudSunlightCascade, CloudSunlightLayout, CloudSunlightPlacement},
    planet::RADIUS,
    runtime::{GridCell, ReferenceFrames, WorldCamera},
};

use super::{env, settings, CloudTreeDiagnostics, TreePopulation};
use crate::celestial::PrimarySun;
use crate::clouds::{CloudMode, CloudVisibility};

/// Whether cloud sunlight is enabled (`IGOR_CLOUD_LIGHTING`, default on).
pub(crate) fn enabled() -> bool {
    env::<u8>("IGOR_CLOUD_LIGHTING", 1) != 0
}

/// Asset path of Colibri's cloud light WGSL as a WESL module.
const CORE_MODULE: &str = "shaders/colibri_cloud_light.wesl";

/// Keeps Colibri's cloud light module registered.
#[derive(Resource)]
struct CoreModule(#[allow(dead_code)] Handle<Shader>);

/// Register Colibri's cloud light WGSL for the materials that import it
/// (always: their shaders import it whether or not the field is baked), and
/// insert the shared field, inactive until the clouds place it, when cloud
/// lighting and the Cloud Tree are enabled.
pub(crate) fn insert_resource(app: &mut App) {
    if let Some(mut shaders) = app.world_mut().get_resource_mut::<Assets<Shader>>() {
        let handle = shaders.add(Shader::from_wesl(CLOUD_LIGHT_CORE_WGSL, CORE_MODULE));
        app.insert_resource(CoreModule(handle));
    }
    // Without the Cloud Tree nothing bakes the field (or registers its
    // textures), so consumers light as without clouds.
    if !enabled() || !super::enabled() {
        return;
    }
    let resolution = env::<u32>("IGOR_CLOUD_LIGHT_RES", 1024).clamp(64, 4096);
    let Some(images) = app.world().get_resource::<Assets<Image>>() else { return };
    let field = CloudSunlight::new(images, resolution);
    app.insert_resource(field);
}

pub(super) fn install(app: &mut App) {
    if !enabled() {
        return;
    }
    app.add_systems(PostUpdate, place.after(super::populate).in_set(world_core::cloud_light::CloudSunlightSystems));
    if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
        render_app
            .init_resource::<SunlightFrameData>()
            .add_systems(ExtractSchedule, extract)
            .add_systems(Render, bake.in_set(RenderSystems::PrepareResources));
    }
}

fn g(v: DVec3) -> GDVec3 {
    GDVec3::from_array(v.to_array())
}

fn b(v: [f64; 3]) -> DVec3 {
    DVec3::from_array(v)
}

/// Colibri's placement as Bevy-facing data.
fn to_core(p: &CloudLightPlacement) -> CloudSunlightPlacement {
    CloudSunlightPlacement {
        active: p.active,
        origin: b(p.origin),
        axes: p.axes.map(b),
        sun: b(p.sun),
        cascades: p.cascades.map(|[x, y, half_extent]| CloudSunlightCascade { center: [x, y], half_extent }),
        gather_height: p.gather,
    }
}

/// The Bevy-facing data as Colibri's placement.
fn from_core(p: &CloudSunlightPlacement) -> CloudLightPlacement {
    CloudLightPlacement {
        active: p.active,
        origin: p.origin.to_array(),
        axes: p.axes.map(|a| a.to_array()),
        sun: p.sun.to_array(),
        cascades: p.cascades.map(|c| [c.center[0], c.center[1], c.half_extent]),
        gather: p.gather_height,
    }
}

/// Colibri's layout for a render space whose origin is the planet-centred
/// `render_origin` (Bevy's render axes are the planet's).
fn layout(p: &CloudLightPlacement, render_origin: DVec3) -> CloudSunlightLayout {
    let [c0, c1, x, y, sun, planet] = p.uniform(GDQuat::IDENTITY, g(render_origin)).vectors().map(Vec4::from_array);
    CloudSunlightLayout { cascades: [c0, c1], axis_x: x, axis_y: y, sun, planet }
}

fn place(
    mode: Res<CloudMode>,
    visibility: Query<&Visibility, With<CloudVisibility>>,
    frames: ReferenceFrames,
    cameras: Query<(Entity, &GridCell, &Transform), With<WorldCamera>>,
    sun: Query<&Transform, With<PrimarySun>>,
    field: Option<ResMut<CloudSunlight>>,
) {
    let Some(mut field) = field else { return };
    let shown = visibility.single().is_ok_and(|v| *v != Visibility::Hidden);
    let (Ok((entity, cell, transform)), Ok(sun)) = (cameras.single(), sun.single()) else { return };
    let Some(grid) = frames.parent_frame(entity) else { return };
    let eye = grid.grid_position_double(cell, transform);
    // The camera is the floating origin: render space is centred on its cell.
    let render_origin = eye - transform.translation.as_dvec3();
    let near = env::<f64>("IGOR_CLOUD_LIGHT_NEAR_KM", 24.0).max(1.0) * 1000.0;
    let frame = SunlightFrame::around(g(eye), g(sun.back().as_dvec3()), RADIUS, field.resolution, near);
    let colibri = frame.placement(*mode == CloudMode::Tree && shown);
    let placement = to_core(&colibri);
    let layout = layout(&colibri, render_origin);
    if field.placement != placement || field.layout != layout {
        field.placement = placement;
        field.layout = layout;
    }
}

/// Render-world copy of this frame's inputs.
#[derive(Resource, Default)]
struct SunlightFrameData {
    field: Option<CloudSunlight>,
    prototypes: Option<Arc<Vec<Arc<CloudField>>>>,
    casters: Vec<CloudInstance>,
    extinction: f32,
}

fn extract(
    mut data: ResMut<SunlightFrameData>,
    field: Extract<Option<Res<CloudSunlight>>>,
    state: Extract<Res<TreePopulation>>,
) {
    data.field = field.as_deref().cloned();
    data.casters.clear();
    if data.field.as_ref().is_some_and(|f| f.placement.active) {
        data.casters.extend_from_slice(&state.casters);
        if data.prototypes.as_ref().is_none_or(|p| !Arc::ptr_eq(p, &state.prototypes)) {
            data.prototypes = Some(Arc::clone(&state.prototypes));
        }
    }
    if data.extinction == 0.0 {
        data.extinction = settings().extinction;
    }
}

#[derive(Default)]
struct BakeState {
    baker: Option<SunlightBaker>,
    /// The textures hold a cloudless field (nothing to bake until clouds
    /// return).
    clear: bool,
    /// `IGOR_CLOUD_LIGHT_DEBUG`.
    debug: u8,
}

/// A Colibri texture as a Bevy render-world image.
fn gpu_image(texture: Texture, sampler: &Sampler) -> GpuImage {
    use bevy::render::render_resource::TextureViewDimension;
    let array = texture.depth_or_array_layers() > 1;
    let view = texture.create_view(&bevy::render::render_resource::TextureViewDescriptor {
        dimension: Some(if array { TextureViewDimension::D2Array } else { TextureViewDimension::D2 }),
        ..default()
    });
    GpuImage {
        texture_view: TextureView::from(view),
        sampler: sampler.clone(),
        texture_descriptor: bevy::render::render_resource::TextureDescriptor {
            label: None,
            size: texture.size(),
            mip_level_count: texture.mip_level_count(),
            sample_count: texture.sample_count(),
            dimension: texture.dimension(),
            format: texture.format(),
            usage: texture.usage(),
            view_formats: &[],
        },
        texture_view_descriptor: None,
        had_data: true,
        texture,
    }
}

fn bake(
    data: Res<SunlightFrameData>,
    mut images: ResMut<RenderAssets<GpuImage>>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    diagnostics: Res<CloudTreeDiagnostics>,
    mut state: Local<BakeState>,
) {
    let Some(field) = &data.field else { return };
    let gpu = device.wgpu_device();
    let state = &mut *state;
    if state.baker.is_none() {
        state.debug = env::<u8>("IGOR_CLOUD_LIGHT_DEBUG", 0).min(2);
    }
    let baker = state.baker.get_or_insert_with(|| SunlightBaker::new(gpu, &queue, field.resolution));
    // Bevy consumers bind Colibri's textures through the field's handles.
    if [&field.map, &field.irradiance, &field.layout_texture].into_iter().any(|h| images.get(h).is_none()) {
        let sampler = Sampler::from(gpu.create_sampler(&bevy::render::render_resource::SamplerDescriptor {
            label: Some("cloud sunlight"),
            mag_filter: bevy::render::render_resource::FilterMode::Linear,
            min_filter: bevy::render::render_resource::FilterMode::Linear,
            ..default()
        }));
        images.insert(&field.map, gpu_image(Texture::from(baker.map_texture().clone()), &sampler));
        images.insert(&field.irradiance, gpu_image(Texture::from(baker.irradiance_texture().clone()), &sampler));
        images.insert(&field.layout_texture, gpu_image(Texture::from(baker.layout_texture().clone()), &sampler));
    }
    // This frame's render-space layout (inactive as well) for Bevy materials.
    let l = &field.layout;
    let mut vectors = [l.cascades[0], l.cascades[1], l.axis_x, l.axis_y, l.sun, l.planet].map(|v| v.to_array());
    // Diagnostic view in the axis' spare lane (see the module table).
    vectors[2][3] = f32::from(state.debug);
    baker.set_host_layout(&queue, &CloudLightUniform::from_vectors(vectors));
    if !field.placement.active {
        return;
    }
    let Some(prototypes) = &data.prototypes else { return };
    if data.casters.is_empty() && state.clear {
        return;
    }
    let stats = baker.update(
        gpu,
        &queue,
        &SunlightInput {
            fields: prototypes,
            instances: &data.casters,
            extinction: data.extinction,
            frame: SunlightFrame::from_placement(&from_core(&field.placement)),
        },
    );
    state.clear = data.casters.is_empty();
    diagnostics.0.lock().expect("cloud diagnostics").sunlight = Some(stats);
}

/// Statistics shown by the cloud report.
pub(crate) fn describe(stats: Option<SunlightStats>, casters: usize, caster_ms: f32) -> String {
    stats.map_or("off".to_owned(), |s| {
        format!(
            "{casters} caster instances ({caster_ms:.2} ms CPU), {} ellipsoids, {} tile entries, bake CPU {:.2} ms, GPU {}",
            s.casters,
            s.entries,
            s.cpu_ms,
            s.gpu_ms.map_or("n/a".to_owned(), |ms| format!("{ms:.3} ms"))
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::render::render_resource::{encase::UniformBuffer, ShaderType};

    #[test]
    fn bevy_layout_is_colibri_uniform() {
        let frame = SunlightFrame::around(GDVec3::new(0.0, RADIUS + 120.0, 0.0), GDVec3::new(0.2, 0.9, 0.3), RADIUS, 1024, 24_000.0);
        let colibri = frame.placement(true);
        let origin = DVec3::new(10.0, RADIUS + 100.0, -5.0);
        let bevy_layout = layout(&colibri, origin);
        assert_eq!(CloudSunlightLayout::min_size().get(), 96);
        let mut bytes = UniformBuffer::new(Vec::<u8>::new());
        bytes.write(&bevy_layout).unwrap();
        let expected = colibri.uniform(GDQuat::IDENTITY, g(origin));
        assert_eq!(bytes.into_inner(), bytemuck_bytes(&expected.vectors()));
        assert_eq!(from_core(&to_core(&colibri)), colibri);
    }

    fn bytemuck_bytes(v: &[[f32; 4]; 6]) -> Vec<u8> {
        v.iter().flatten().flat_map(|f| f.to_le_bytes()).collect()
    }
}
