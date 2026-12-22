//! Bevy adapter of Colibri's point-based inland water surface: the
//! rivers, lakes, rapids and cascades of the planet's analytical landscape
//! drawn from its baked water field as points, in place of the terrain's
//! inland water meshes (an experimental mode; the meshes stay available).
//!
//! The points are generated, reconstructed, lit and composited on the GPU
//! by [`igor_renderer::inland_water`], after the opaque pass (they refract
//! the opaque scene and are hidden by it) and before the transparent pass.
//! They write depth, so the river particles drawn later are hidden behind
//! the water.

use bevy::{
    camera::{Exposure, MainPassResolutionOverride, Viewport},
    core_pipeline::{
        core_3d::{main_opaque_pass_3d, main_transparent_pass_3d},
        schedule::Core3d,
        Core3dSystems,
    },
    math::DVec3,
    prelude::*,
    render::{
        camera::{ExtractedCamera, TemporalJitter},
        diagnostic::RecordDiagnostics,
        renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
        sync_world::RenderEntity,
        view::{ExtractedView, ViewDepthStencilTexture, ViewTarget},
        Extract, ExtractSchedule, RenderApp,
    },
};
use igor_renderer::{
    inland_water::{InlandWater, InlandWaterDebug, InlandWaterField, InlandWaterView},
    planet_generation::Planet,
};
use world_core::runtime::OpaquePointRendering;

use crate::OceanPlanetCamera;

/// Draws the analytical landscape's inland water as points when
/// [`InlandWaterPoints`] enables it.
pub struct InlandWaterPointsPlugin(
    /// The planet whose evolved surface holds the water field.
    pub Planet,
);

/// Experimental point-based inland water. While `enabled`, the caller
/// hides the inland water meshes it replaces.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InlandWaterPoints {
    /// Draw the inland water as points.
    pub enabled: bool,
    /// Colour the water by flow regime (films magenta) instead of shading.
    pub regimes: bool,
    /// Draw rapidly varied water from the field's analytical ribbons
    /// instead of its raster. Off by default: the ribbons follow the
    /// analytic bed, which the drawn terrain does not resolve everywhere.
    pub ribbons: bool,
}

#[derive(Resource, Default)]
struct Frame {
    camera: Option<Entity>,
    eye: DVec3,
    time: f64,
    sun: Vec3,
    regimes: bool,
    ribbons: bool,
}

#[derive(Resource)]
struct RenderInlandWater(InlandWater);

impl Plugin for InlandWaterPointsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<InlandWaterPoints>();
        let Some(evolved) = self.0.evolved_surface() else { return };
        let started = std::time::Instant::now();
        let Some(field) = InlandWaterField::new(evolved, self.0.sea_level_radius_m()) else { return };
        info!(
            "Inland water points: {} blocks, {:.1} MB, prepared in {:.2} s",
            field.blocks(),
            field.bytes() as f64 / 1e6,
            started.elapsed().as_secs_f64()
        );
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else { return };
        render_app
            .init_resource::<Frame>()
            .insert_resource(RenderInlandWater(InlandWater::new(field)))
            .add_systems(ExtractSchedule, extract)
            .add_systems(
                Core3d,
                draw.in_set(Core3dSystems::MainPass)
                    .after(main_opaque_pass_3d)
                    .after(OpaquePointRendering)
                    .after(crate::ocean::LocalOceanDraw)
                    .before(main_transparent_pass_3d),
            );
    }
}

fn extract(
    mut frame: ResMut<Frame>,
    cameras: Extract<Query<(&OceanPlanetCamera, RenderEntity)>>,
    time: Extract<Res<Time>>,
    lights: Extract<Query<(&DirectionalLight, &GlobalTransform)>>,
    mode: Extract<Option<Res<InlandWaterPoints>>>,
) {
    frame.camera = None;
    let Some(mode) = mode.as_ref().filter(|mode| mode.enabled) else { return };
    let Ok((camera, render_entity)) = cameras.single() else { return };
    frame.camera = Some(render_entity);
    frame.eye = camera.0;
    frame.time = time.elapsed_secs_f64();
    frame.regimes = mode.regimes;
    frame.ribbons = mode.ribbons;
    frame.sun = lights
        .iter()
        .max_by(|(a, _), (b, _)| a.illuminance.total_cmp(&b.illuminance))
        .map_or(Vec3::new(-0.5, 0.8, 0.3).normalize(), |(_, transform)| transform.back().as_vec3());
}

#[allow(clippy::too_many_arguments)]
fn draw(
    view: ViewQuery<(
        &ExtractedCamera,
        &ExtractedView,
        &ViewTarget,
        &ViewDepthStencilTexture,
        &Msaa,
        Option<&TemporalJitter>,
        Option<&MainPassResolutionOverride>,
    )>,
    frame: Res<Frame>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    mut ctx: RenderContext,
    mut water: ResMut<RenderInlandWater>,
) {
    if frame.camera != Some(view.entity()) {
        return;
    }
    let (camera, view, color, depth, msaa, jitter, resolution) = view.into_inner();
    let viewport = Viewport::from_viewport_and_override(camera.viewport.as_ref(), resolution);
    let size = viewport.as_ref().map_or(view.viewport.zw(), |vp| vp.physical_size);
    if size.min_element() == 0 {
        return;
    }
    let origin = viewport.as_ref().map_or(view.viewport.xy(), |vp| vp.physical_position);
    let depth_range = viewport.as_ref().map_or([0.0, 1.0], |vp| [vp.depth.start, vp.depth.end]);
    let mut clip = view.clip_from_view;
    if let Some(jitter) = jitter {
        jitter.jitter_projection(&mut clip, size.as_vec2());
    }
    let rotation = view.world_from_view.rotation();
    let inland_view = InlandWaterView {
        eye: frame.eye.to_array(),
        forward: (rotation * Vec3::NEG_Z).to_array(),
        right: (rotation * Vec3::X).to_array(),
        up: (rotation * Vec3::Y).to_array(),
        size: size.to_array(),
        origin: origin.to_array(),
        depth_range,
        projection: [clip.x_axis.x, clip.y_axis.y, clip.z_axis.x, clip.z_axis.y],
        near: clip.w_axis.z,
        sun: frame.sun.to_array(),
        exposure: camera.exposure / (Exposure { ev100: 13.0 }).exposure(),
        time: frame.time,
    };
    let key = igor_renderer::PipelineKey {
        color: color.main_texture_format(),
        depth: depth.texture().format(),
        samples: msaa.samples(),
    };
    water.0.set_debug(if frame.regimes { InlandWaterDebug::Regimes } else { InlandWaterDebug::Off });
    water.0.set_ribbons(frame.ribbons);
    let recorder = ctx.diagnostic_recorder();
    let diagnostics = recorder.as_deref();
    let encoder = ctx.command_encoder();
    let timer = diagnostics.time_span(encoder, "igor_inland_water_points");
    let ready = water.0.prepare(
        device.wgpu_device(),
        &queue,
        encoder,
        key,
        inland_view,
        color.main_texture_view(),
        &depth.attachment.texture.default_view,
    );
    timer.end(encoder);
    if !ready {
        return;
    }
    let mut pass = ctx.command_encoder().begin_render_pass(&bevy::render::render_resource::RenderPassDescriptor {
        label: Some("Igor inland water points"),
        color_attachments: &[Some(color.get_color_attachment())],
        depth_stencil_attachment: Some(depth.get_attachment(bevy::render::render_resource::StoreOp::Store)),
        ..default()
    });
    pass.set_viewport(origin.x as f32, origin.y as f32, size.x as f32, size.y as f32, depth_range[0], depth_range[1]);
    let timer = diagnostics.pass_span(&mut pass, "igor_inland_water_draw");
    water.0.draw(&mut pass, key);
    timer.end(&mut pass);
}
