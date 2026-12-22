//! Bevy adapter of Colibri's analytic river particles: waterfall sheets,
//! impact spray and mist, and splashes over whitewater.
//!
//! The emitters come from the baked water field of the planet's analytical
//! landscape; the particles themselves are generated, depth-tested and
//! composited on the GPU by [`igor_renderer::river_points`]. They are drawn
//! after the transparent pass, over the inland water surface they leave.

use bevy::{
    camera::{MainPassResolutionOverride, Viewport},
    core_pipeline::{core_3d::main_transparent_pass_3d, schedule::Core3d, Core3dSystems},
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
    planet_generation::Planet,
    river_points::{RiverEmitter, RiverPoints, RiverPointsView},
};

use crate::OceanPlanetCamera;

/// Draws the analytic particles of the planet's analytical landscape
/// water, if it has one. F7 hides them.
pub struct RiverPointsPlugin(
    /// The planet whose evolved surface holds the water field.
    pub Planet,
);

/// Hides the river particles; F7 toggles it.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RiverPointsHidden(pub bool);

#[derive(Resource, Default)]
struct Frame {
    camera: Option<Entity>,
    eye: DVec3,
    time: f64,
    sun: Vec3,
}

#[derive(Resource)]
struct RenderRiverPoints(RiverPoints, u32);

impl Plugin for RiverPointsPlugin {
    fn build(&self, app: &mut App) {
        let radius = self.0.sea_level_radius_m();
        let emitters = self
            .0
            .evolved_surface()
            .map_or_else(Vec::new, |evolved| RiverEmitter::from_water_field(evolved, radius));
        if emitters.is_empty() {
            return;
        }
        info!("River particles: {} emitters", emitters.len());
        app.init_resource::<RiverPointsHidden>().add_systems(Update, toggle);
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else { return };
        render_app
            .init_resource::<Frame>()
            .insert_resource(RenderRiverPoints(RiverPoints::new(emitters), 0))
            .add_systems(ExtractSchedule, extract)
            .add_systems(Core3d, draw.in_set(Core3dSystems::MainPass).after(main_transparent_pass_3d));
    }
}

fn toggle(keys: Option<Res<ButtonInput<KeyCode>>>, mut hidden: ResMut<RiverPointsHidden>) {
    if keys.is_some_and(|keys| keys.just_pressed(KeyCode::F7)) {
        hidden.0 = !hidden.0;
        info!("River particles {}", if hidden.0 { "hidden" } else { "shown" });
    }
}

fn extract(
    mut frame: ResMut<Frame>,
    cameras: Extract<Query<(&OceanPlanetCamera, RenderEntity)>>,
    time: Extract<Res<Time>>,
    lights: Extract<Query<(&DirectionalLight, &GlobalTransform)>>,
    hidden: Extract<Option<Res<RiverPointsHidden>>>,
) {
    frame.camera = None;
    if hidden.as_ref().is_some_and(|hidden| hidden.0) {
        return;
    }
    let Ok((camera, render_entity)) = cameras.single() else { return };
    frame.camera = Some(render_entity);
    frame.eye = camera.0;
    frame.time = time.elapsed_secs_f64();
    frame.sun = lights
        .iter()
        .max_by(|(a, _), (b, _)| a.illuminance.total_cmp(&b.illuminance))
        .map_or(Vec3::new(-0.5, 0.8, 0.3).normalize(), |(_, transform)| transform.back().as_vec3());
}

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
    mut points: ResMut<RenderRiverPoints>,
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
    let river_view = RiverPointsView {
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
        time: frame.time,
    };
    let key = igor_renderer::PipelineKey {
        color: color.main_texture_format(),
        depth: depth.texture().format(),
        samples: msaa.samples(),
    };
    let recorder = ctx.diagnostic_recorder();
    let diagnostics = recorder.as_deref();
    let encoder = ctx.command_encoder();
    let timer = diagnostics.time_span(encoder, "igor_river_points_splat");
    let ready = points.0.prepare(device.wgpu_device(), &queue, encoder, key, river_view, &depth.attachment.texture.default_view);
    timer.end(encoder);
    let particles = points.0.particles();
    if particles.abs_diff(points.1) > particles.max(points.1) / 2 {
        debug!("River particles: {particles} splatted");
        points.1 = particles;
    }
    if !ready {
        return;
    }
    let mut pass = ctx.command_encoder().begin_render_pass(&bevy::render::render_resource::RenderPassDescriptor {
        label: Some("Igor river points"),
        color_attachments: &[Some(color.get_color_attachment())],
        depth_stencil_attachment: None,
        ..default()
    });
    pass.set_viewport(origin.x as f32, origin.y as f32, size.x as f32, size.y as f32, depth_range[0], depth_range[1]);
    let timer = diagnostics.pass_span(&mut pass, "igor_river_points_draw");
    points.0.draw(&mut pass, key);
    timer.end(&mut pass);
}
