//! Reduced-resolution cloud march, temporal resolve, and HDR composition.

use bevy::{
    camera::Exposure,
    core_pipeline::{schedule::Core3d, Core3dSystems, FullscreenShader},
    diagnostic::FrameCount,
    math::DVec3,
    pbr::resources::AtmosphereTextures,
    prelude::*,
    render::{
        diagnostic::RecordDiagnostics,
        render_asset::RenderAssets,
        render_resource::{binding_types::*, *},
        renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
        sync_world::RenderEntity,
        texture::GpuImage,
        view::{ExtractedView, ViewDepthStencilTexture, ViewTarget},
        Extract, ExtractSchedule, RenderApp, RenderStartup,
    },
};
use world_core::{
    planet::{RADIUS, WATER_SURFACE_ELEVATION},
    runtime::{GridCell, PlanetRoot, ReferenceFrame, WorldCamera},
};

use super::{CloudFields, CloudMode, CloudVisibility, BASE, TOP};

const LOWER_TOP: f32 = 4_650.0;
const UPPER_BASE: f32 = 4_950.0;
const WIND: Vec3 = Vec3::new(4.8, -1.1, -3.2);
const RADIANCE: TextureFormat = TextureFormat::Rgba16Float;
const DISTANCES: TextureFormat = TextureFormat::Rg32Float;

pub(super) fn install(app: &mut App) {
    app.add_systems(PostUpdate, enable_depth_sampling);
    if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
        render_app
            .add_systems(ExtractSchedule, extract_camera)
            .add_systems(RenderStartup, init_pipelines)
            .add_systems(
                Core3d,
                render_clouds
                    .after(Core3dSystems::MainPass)
                    .before(Core3dSystems::PostProcess),
            );
    }
}

fn enable_depth_sampling(mut views: Query<&mut Camera3d, (With<WorldCamera>, Added<Camera3d>)>) {
    for mut camera in &mut views {
        let usage = TextureUsages::from(camera.depth_texture_usages);
        camera.depth_texture_usages = (usage | TextureUsages::TEXTURE_BINDING).into();
    }
}

#[derive(Component)]
struct CloudCamera {
    points: bool,
    eye: DVec3,
    rotation: Quat,
    projection: Mat4,
    sun: Vec3,
    sunlight: Vec3,
    elapsed: f64,
    weather: Handle<Image>,
    shape: Handle<Image>,
}

fn extract_camera(
    mut commands: Commands,
    root: Extract<Option<Res<PlanetRoot>>>,
    frames: Extract<Query<&ReferenceFrame>>,
    cameras: Extract<
        Query<(RenderEntity, &GridCell, &Transform, &Exposure, &Projection), With<WorldCamera>>,
    >,
    sun: Extract<Query<(&DirectionalLight, &Transform), With<crate::celestial::PrimarySun>>>,
    visibility: Extract<Query<&Visibility, With<CloudVisibility>>>,
    mode: Extract<Res<CloudMode>>,
    fields: Extract<Option<Res<CloudFields>>>,
    time: Extract<Res<Time>>,
) {
    for (entity, cell, transform, exposure, projection) in &*cameras {
        let active = matches!(**mode, CloudMode::Volumetric | CloudMode::Colibri)
            && visibility.single().is_ok_and(|v| *v != Visibility::Hidden);
        let frame = root
            .as_ref()
            .and_then(|root| frames.get(root.entity()).ok());
        let (true, Some(frame), Some(fields), Ok((light, sun)), Projection::Perspective(_)) =
            (active, frame, fields.as_ref(), sun.single(), projection)
        else {
            commands.entity(entity).remove::<CloudCamera>();
            continue;
        };

        commands.entity(entity).insert(CloudCamera {
            points: **mode == CloudMode::Colibri,
            eye: frame.grid_position_double(cell, transform),
            rotation: transform.rotation,
            projection: projection.get_clip_from_view(),
            sun: sun.back().as_vec3(),
            sunlight: light.color.to_linear().to_vec3() * light.illuminance * exposure.exposure(),
            elapsed: time.elapsed_secs_f64(),
            weather: fields.weather.clone(),
            shape: fields.shape.clone(),
        });
    }
}

// The current camera origin stays at zero for projection and reprojection.
// The CPU subtracts the two planet positions in f64 before uploading the delta.
#[derive(Clone, Copy, Default, ShaderType)]
struct CloudUniform {
    planet_from_view: Mat4,
    view_from_clip: Mat4,
    previous_clip_from_current: Mat4,
    eye: Vec4,
    sun: Vec4,
    sunlight: Vec4,
    wind_offset: Vec4,
    radii: Vec4,
    layers: Vec4,
    viewport: UVec4,
    frame: UVec4,
}

struct HistoryFrame {
    radiance: TextureView,
    distances: TextureView,
}

struct History {
    entity: Entity,
    viewport: UVec4,
    target: TextureId,
    raw: TextureView,
    frames: [HistoryFrame; 2],
    write: usize,
    previous: Option<Pose>,
    uniform: UniformBuffer<CloudUniform>,
    point_mode: bool,
    point_buffers: Option<PointBuffers>,
    point_cache_epoch: u32,
    point_cache_sun: Vec3,
    point_cache_time: f64,
}

struct Pose {
    eye: DVec3,
    rotation: Quat,
    projection: Mat4,
    elapsed: f64,
    sun: Vec3,
    sunlight: Vec3,
    frame: u32,
}

impl History {
    fn new(device: &RenderDevice, entity: Entity, viewport: UVec4, target: TextureId) -> Self {
        let make_texture = |label, format| {
            device
                .create_texture(&TextureDescriptor {
                    label: Some(label),
                    size: Extent3d {
                        width: viewport.z.div_ceil(2),
                        height: viewport.w.div_ceil(2),
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format,
                    usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&TextureViewDescriptor::default())
        };
        Self {
            entity,
            viewport,
            target,
            raw: make_texture("cloud march radiance", RADIANCE),
            frames: std::array::from_fn(|_| HistoryFrame {
                radiance: make_texture("cloud history radiance", RADIANCE),
                distances: make_texture("cloud history distances", DISTANCES),
            }),
            write: 0,
            previous: None,
            uniform: UniformBuffer::default(),
            point_mode: false,
            point_buffers: None,
            point_cache_epoch: 1,
            point_cache_sun: Vec3::ZERO,
            point_cache_time: -1.0,
        }
    }

    fn update(
        &mut self,
        camera: &CloudCamera,
        frame: u32,
        device: &RenderDevice,
        queue: &RenderQueue,
    ) {
        if self.point_mode != camera.points {
            self.previous = None;
            self.point_mode = camera.points;
        }
        // Refresh shadow samples when the sun moves appreciably or the
        // weather advects. Density/optical depth are independent of view.
        if camera.points && (
            self.point_cache_sun.dot(camera.sun) < 0.99999
            || camera.elapsed - self.point_cache_time > 0.75
            || camera.elapsed < self.point_cache_time
        ) {
            self.point_cache_epoch = self.point_cache_epoch.wrapping_add(1).max(1);
            self.point_cache_sun = camera.sun;
            self.point_cache_time = camera.elapsed;
        }
        let previous = self.previous.as_ref().filter(|last| {
            let dt = camera.elapsed - last.elapsed;
            let height = (camera.eye.length() - RADIUS).max(0.0);
            let cut_distance = (height * 0.04).clamp(1_600.0, 60_000.0);
            last.frame.wrapping_add(1) == frame
                && (0.0..=0.25).contains(&dt)
                && last.rotation.dot(camera.rotation).abs() > 0.88
                && last.eye.distance(camera.eye) < cut_distance
                && last.sun.dot(camera.sun) > 0.999
                && last.sunlight.distance(camera.sunlight)
                    < 0.05 * camera.sunlight.length().max(0.1)
                && (last.projection.x_axis.x - camera.projection.x_axis.x).abs() < 0.1
                && (last.projection.y_axis.y - camera.projection.y_axis.y).abs() < 0.1
        });
        let previous_projection = previous.map_or(Mat4::IDENTITY, |last| {
            let wind_motion = if camera.points { DVec3::ZERO } else { WIND.as_dvec3() * (camera.elapsed - last.elapsed) };
            let delta = (camera.eye - last.eye - wind_motion).as_vec3();
            let rotation = last.rotation.conjugate();
            last.projection * Mat4::from_rotation_translation(rotation, rotation * delta)
        });
        self.uniform.set(CloudUniform {
            planet_from_view: Mat4::from_quat(camera.rotation),
            view_from_clip: camera.projection.inverse(),
            previous_clip_from_current: previous_projection,
            eye: camera.eye.as_vec3().extend(camera.eye.length() as f32),
            sun: camera.sun.extend(0.0),
            sunlight: camera.sunlight.extend(0.0),
            wind_offset: (WIND.as_dvec3() * camera.elapsed).as_vec3().extend(camera.elapsed as f32),
            radii: Vec4::new(
                RADIUS as f32,
                (RADIUS + WATER_SURFACE_ELEVATION) as f32,
                RADIUS as f32 + 60_000.0,
                0.0,
            ),
            layers: Vec4::new(BASE, LOWER_TOP, UPPER_BASE, TOP) + Vec4::splat(RADIUS as f32),
            viewport: self.viewport,
            frame: UVec4::new(frame, u32::from(previous.is_some()), self.point_cache_epoch, u32::from(point_debug_enabled())),
        });
        self.uniform.write_buffer(device, queue);
        self.previous = Some(Pose {
            eye: camera.eye,
            rotation: camera.rotation,
            projection: camera.projection,
            elapsed: camera.elapsed,
            sun: camera.sun,
            sunlight: camera.sunlight,
            frame,
        });
    }
}

#[derive(Resource)]
struct CloudPipelines {
    common: [BindGroupLayoutDescriptor; 2],
    resolve_uniform: BindGroupLayoutDescriptor,
    march: BindGroupLayoutDescriptor,
    temporal: BindGroupLayoutDescriptor,
    upscale: BindGroupLayoutDescriptor,
    march_ids: [CachedRenderPipelineId; 2],
    temporal_id: CachedRenderPipelineId,
    upscale_ids: [CachedRenderPipelineId; 2],
    atmosphere_sampler: Sampler,
    point_write: BindGroupLayoutDescriptor,
    point_read: BindGroupLayoutDescriptor,
    point_prepare: [CachedComputePipelineId; 2],
    point_resolve: [CachedRenderPipelineId; 2],
}

fn init_pipelines(
    mut commands: Commands,
    assets: Res<AssetServer>,
    cache: Res<PipelineCache>,
    device: Res<RenderDevice>,
    fullscreen: Res<FullscreenShader>,
) {
    let layout =
        |label, entries: &[BindGroupLayoutEntry]| BindGroupLayoutDescriptor::new(label, entries);
    let stages = ShaderStages::FRAGMENT | ShaderStages::COMPUTE;
    let common = [
        layout(
            "cloud uniform and depth",
            &BindGroupLayoutEntries::sequential(
                stages,
                (uniform_buffer::<CloudUniform>(false), texture_depth_2d()),
            ),
        ),
        layout(
            "cloud uniform and multisample depth",
            &BindGroupLayoutEntries::sequential(
                stages,
                (
                    uniform_buffer::<CloudUniform>(false),
                    texture_depth_2d_multisampled(),
                ),
            ),
        ),
    ];
    let sample = TextureSampleType::Float { filterable: true };
    let filtering = sampler(SamplerBindingType::Filtering);
    let image = || texture_2d(TextureSampleType::Float { filterable: false });
    let march = layout(
        "cloud density and atmosphere",
        &BindGroupLayoutEntries::sequential(
            stages,
            (
                texture_3d(sample),
                filtering,
                texture_cube(sample),
                filtering,
                texture_2d(sample),
                filtering,
            ),
        ),
    );
    let temporal = layout(
        "cloud temporal inputs",
        &BindGroupLayoutEntries::sequential(stages, (image(), image(), image(), image())),
    );
    let upscale = layout(
        "cloud upscale inputs",
        &BindGroupLayoutEntries::sequential(stages, (image(), image())),
    );
    let resolve_uniform = layout(
        "cloud resolve uniform",
        &BindGroupLayoutEntries::sequential(stages, (uniform_buffer::<CloudUniform>(false),)),
    );
    let pipeline = |entry: &'static str,
                    path,
                    variant,
                    primary: &BindGroupLayoutDescriptor,
                    bindings: &BindGroupLayoutDescriptor,
                    formats: &[TextureFormat],
                    blend| {
        cache.queue_render_pipeline(RenderPipelineDescriptor {
            label: Some(entry.into()),
            layout: vec![primary.clone(), bindings.clone()],
            vertex: fullscreen.to_vertex_state(),
            fragment: Some(FragmentState {
                shader: assets.load(path),
                entry_point: Some(entry.into()),
                constants: vec![],
                shader_defs: if variant == 1 {
                    vec!["CLOUD_MSAA".into()]
                } else {
                    vec![]
                },
                targets: formats
                    .iter()
                    .map(|&format| {
                        Some(ColorTargetState {
                            format,
                            blend,
                            write_mask: ColorWrites::ALL,
                        })
                    })
                    .collect(),
            }),
            ..default()
        })
    };
    let march_ids = [0, 1].map(|msaa| {
        pipeline(
            "march_clouds",
            "shaders/volumetric_clouds.wesl",
            msaa,
            &common[msaa],
            &march,
            &[RADIANCE, DISTANCES],
            None,
        )
    });
    let temporal_id = pipeline(
        "resolve_clouds",
        "shaders/cloud_temporal.wesl",
        0,
        &resolve_uniform,
        &temporal,
        &[RADIANCE],
        None,
    );
    let upscale_ids = [0, 1].map(|msaa| {
        pipeline(
            "upscale_clouds",
            "shaders/cloud_composite.wesl",
            msaa,
            &common[msaa],
            &upscale,
            &[RADIANCE],
            Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        )
    });
    let point_write = layout(
        "colibri cloud point buffers (write)",
        &BindGroupLayoutEntries::sequential(ShaderStages::COMPUTE, (
            storage_buffer_sized(false, None), storage_buffer_sized(false, None),
            storage_buffer_sized(false, None), storage_buffer_sized(false, None),
        )),
    );
    let point_read = layout(
        "colibri cloud point buffers (read)",
        &BindGroupLayoutEntries::sequential(ShaderStages::FRAGMENT, (
            storage_buffer_read_only_sized(false, None),
            storage_buffer_read_only_sized(false, None),
        )),
    );
    let point_prepare = [0, 1].map(|msaa| cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("colibri_cloud_prepare".into()),
        layout: vec![common[msaa].clone(), march.clone(), point_write.clone()],
        shader: assets.load("shaders/colibri_cloud_prepare.wesl"),
        shader_defs: if msaa == 1 { vec!["CLOUD_MSAA".into()] } else { vec![] },
        entry_point: Some("prepare_points".into()),
        ..default()
    }));
    let point_resolve = [0, 1].map(|msaa| cache.queue_render_pipeline(RenderPipelineDescriptor {
        label: Some("colibri_cloud_resolve".into()),
        layout: vec![common[msaa].clone(), march.clone(), point_read.clone()],
        vertex: fullscreen.to_vertex_state(),
        fragment: Some(FragmentState {
            shader: assets.load("shaders/colibri_cloud_resolve.wesl"),
            entry_point: Some("resolve_points".into()),
            constants: vec![],
            shader_defs: if msaa == 1 { vec!["CLOUD_MSAA".into()] } else { vec![] },
            targets: [RADIANCE, DISTANCES].into_iter().map(|format| Some(ColorTargetState {
                format, blend: None, write_mask: ColorWrites::ALL,
            })).collect(),
        }),
        ..default()
    }));
    commands.insert_resource(CloudPipelines {
        point_write,
        point_read,
        point_prepare,
        point_resolve,
        common,
        resolve_uniform,
        march,
        temporal,
        upscale,
        march_ids,
        temporal_id,
        upscale_ids,
        atmosphere_sampler: device.create_sampler(&SamplerDescriptor {
            min_filter: FilterMode::Linear,
            mag_filter: FilterMode::Linear,
            ..default()
        }),
    });
}

fn render_clouds(
    view: ViewQuery<(
        &CloudCamera,
        &ExtractedView,
        &ViewTarget,
        &ViewDepthStencilTexture,
        &AtmosphereTextures,
        &Msaa,
    )>,
    mut history: Local<Option<History>>,
    mut point_status: Local<Option<String>>,
    mut ctx: RenderContext,
    gpu: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    frame: Res<FrameCount>,
    cache: Res<PipelineCache>,
    pipelines: Res<CloudPipelines>,
    images: Res<RenderAssets<GpuImage>>,
) {
    let entity = view.entity();
    let (camera, view, target, depths, atmosphere, msaa) = view.into_inner();
    let variant = usize::from(msaa.samples() > 1);
    let march = cache.get_render_pipeline(pipelines.march_ids[variant]);
    let (Some(resolve), Some(upscale), Some(shape), Some(weather)) = (
        cache.get_render_pipeline(pipelines.temporal_id),
        cache.get_render_pipeline(pipelines.upscale_ids[variant]),
        images.get(&camera.shape),
        images.get(&camera.weather),
    ) else {
        return;
    };
    if !camera.points && march.is_none() { return; }
    let viewport = view.viewport;
    if viewport.z == 0 || viewport.w == 0 {
        return;
    }
    let target_id = target
        .main_texture()
        .id()
        .min(target.main_texture_other().id());
    if history.as_ref().is_none_or(|history| {
        (history.entity, history.viewport, history.target) != (entity, viewport, target_id)
    }) {
        *history = Some(History::new(&gpu, entity, viewport, target_id));
    }
    let history = history.as_mut().unwrap();
    history.update(camera, frame.0, &gpu, &queue);

    let make_group = |layout: &BindGroupLayoutDescriptor, entries: &[BindGroupEntry]| {
        gpu.create_bind_group(
            layout.label.as_ref(),
            &cache.get_bind_group_layout(layout),
            entries,
        )
    };
    let depth = &depths.attachment.texture.default_view;
    let uniform = history.uniform.binding().unwrap();
    let common = make_group(
        &pipelines.common[variant],
        &BindGroupEntries::sequential((uniform.clone(), depth)),
    );
    let resolve_layout = make_group(
        &pipelines.resolve_uniform,
        &BindGroupEntries::sequential((uniform,)),
    );
    let density = make_group(
        &pipelines.march,
        &BindGroupEntries::sequential((
            &shape.texture_view,
            &shape.sampler,
            &weather.texture_view,
            &weather.sampler,
            &atmosphere.transmittance_lut.default_view,
            &pipelines.atmosphere_sampler,
        )),
    );
    let current = &history.frames[history.write];
    let previous = &history.frames[1 - history.write];
    let temporal = make_group(
        &pipelines.temporal,
        &BindGroupEntries::sequential((
            &history.raw,
            &current.distances,
            &previous.radiance,
            &previous.distances,
        )),
    );
    let upsample = make_group(
        &pipelines.upscale,
        &BindGroupEntries::sequential((&current.radiance, &current.distances)),
    );

    if camera.points {
        let prepare = cache.get_compute_pipeline(pipelines.point_prepare[variant]);
        let point_resolve = cache.get_render_pipeline(pipelines.point_resolve[variant]);
        if prepare.is_none() || point_resolve.is_none() {
            let status = format!("prepare={:?}; resolve={:?}",
                cache.get_compute_pipeline_state(pipelines.point_prepare[variant]),
                cache.get_render_pipeline_state(pipelines.point_resolve[variant]));
            if point_status.as_ref() != Some(&status) {
                warn!("Colibri clouds GPU pipeline unavailable: {status}");
                *point_status = Some(status);
            }
            history.previous = None;
            return;
        }
        let (Some(prepare), Some(point_resolve)) = (prepare, point_resolve) else { return; };
        if history.point_buffers.is_none() {
            history.point_buffers = PointBuffers::new(&gpu, viewport);
        }
        let Some(buffers) = history.point_buffers.as_ref() else {
            history.previous = None;
            return;
        };
        if point_status.as_deref() != Some("ready") {
            info!("Colibri clouds GPU pipeline ready: prepare + resolve, viewport {}x{}", viewport.z, viewport.w);
            *point_status = Some("ready".to_owned());
        }
        let cache_write = history.write;
        let write = make_group(&pipelines.point_write, &BindGroupEntries::sequential((
            buffers.points.as_entire_buffer_binding(), buffers.tiles.as_entire_buffer_binding(),
            buffers.optical[1 - cache_write].as_entire_buffer_binding(),
            buffers.optical[cache_write].as_entire_buffer_binding(),
        )));
        let read = make_group(&pipelines.point_read, &BindGroupEntries::sequential((
            buffers.points.as_entire_buffer_binding(), buffers.tiles.as_entire_buffer_binding(),
        )));
        ctx.command_encoder().clear_buffer(&buffers.tiles, 0, None);
        ctx.command_encoder().clear_buffer(&buffers.optical[cache_write], 0, None);
        {
            let diagnostics = ctx.diagnostic_recorder();
            let mut pass = ctx.command_encoder().begin_compute_pass(&ComputePassDescriptor {
                label: Some("colibri_cloud_prepare"), ..default()
            });
            let diagnostics = diagnostics.as_deref();
            let span = diagnostics.pass_span(&mut pass, "colibri_cloud_prepare");
            pass.set_pipeline(prepare);
            pass.set_bind_group(0, &common, &[]);
            pass.set_bind_group(1, &density, &[]);
            pass.set_bind_group(2, &write, &[]);
            // Four local clipmap levels plus the global orbital level, two decks.
            pass.dispatch_workgroups(384, 10, 1);
            span.end(&mut pass);
        }
        {
            let diagnostics = ctx.diagnostic_recorder();
            let mut pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
                label: Some("colibri_cloud_resolve"),
                color_attachments: &[
                    attachment(&history.raw, true),
                    attachment(&current.distances, true),
                ],
                ..default()
            });
            let diagnostics = diagnostics.as_deref();
            let span = diagnostics.pass_span(&mut pass, "colibri_cloud_resolve");
            pass.set_pipeline(point_resolve);
            pass.set_bind_group(0, &common, &[]);
            pass.set_bind_group(1, &density, &[]);
            pass.set_bind_group(2, &read, &[]);
            pass.draw(0..3, 0..1);
            span.end(&mut pass);
        }
    } else {
    draw(
        &mut ctx,
        "cloud_ray_march",
        march.expect("reference pipeline checked above"),
        &common,
        &density,
        &[
            attachment(&history.raw, true),
            attachment(&current.distances, true),
        ],
        None,
    );
    }
    draw(
        &mut ctx,
        "cloud_temporal_resolve",
        resolve,
        &resolve_layout,
        &temporal,
        &[attachment(&current.radiance, true)],
        None,
    );
    draw(
        &mut ctx,
        "cloud_depth_aware_composite",
        upscale,
        &common,
        &upsample,
        &[attachment(target.main_texture_view(), false)],
        Some(viewport),
    );
    history.write = 1 - history.write;
}

// Keep a bounded, GPU-resident allocation across frames. Point records
// occupy 48 bytes; tile slots use u32 indices. Only the tile counters/list
// are cleared; point records are overwritten before publishing their indices.
fn point_debug_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("COLIBRI_CLOUDS_DEBUG").as_deref() == Ok("1"))
}

const POINT_LIMIT: u64 = 262_144;
const TILE_EDGE: u32 = 8;
const TILE_CAPACITY: u64 = 512;
const OPTICAL_CACHE_SLOTS: u64 = 262_144;
const OPTICAL_CACHE_STRIDE: u64 = 20;

struct PointBuffers {
    points: Buffer,
    tiles: Buffer,
    optical: [Buffer; 2],
}

impl PointBuffers {
    fn new(device: &RenderDevice, viewport: UVec4) -> Option<Self> {
        let tile_x = u64::from(viewport.z.div_ceil(2).div_ceil(TILE_EDGE));
        let tile_y = u64::from(viewport.w.div_ceil(2).div_ceil(TILE_EDGE));
        let point_bytes = POINT_LIMIT * 48;
        let tile_bytes = (2 + tile_x * tile_y * (1 + TILE_CAPACITY)) * 4;
        let limits = device.limits();
        let limit = u64::from(limits.max_storage_buffer_binding_size).min(limits.max_buffer_size);
        let optical_bytes = OPTICAL_CACHE_SLOTS * OPTICAL_CACHE_STRIDE;
        if point_bytes > limit || tile_bytes > limit || optical_bytes > limit {
            warn!("Colibri clouds: storage buffer limit exceeded");
            return None;
        }
        let allocate = |label, size| device.create_buffer(&BufferDescriptor {
            label: Some(label), size,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Some(Self {
            points: allocate("colibri cloud points", point_bytes),
            tiles: allocate("colibri cloud tile lists", tile_bytes),
            optical: std::array::from_fn(|_| allocate("colibri cloud optical cache", optical_bytes)),
        })
    }
}

fn attachment(view: &TextureView, clear: bool) -> Option<RenderPassColorAttachment<'_>> {
    Some(RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: Operations {
            load: if clear {
                LoadOp::Clear(default())
            } else {
                LoadOp::Load
            },
            store: StoreOp::Store,
        },
    })
}

fn draw(
    ctx: &mut RenderContext,
    label: &'static str,
    pipeline: &RenderPipeline,
    common: &BindGroup,
    textures: &BindGroup,
    attachments: &[Option<RenderPassColorAttachment>],
    viewport: Option<UVec4>,
) {
    let diagnostics = ctx.diagnostic_recorder();
    let mut pass = ctx
        .command_encoder()
        .begin_render_pass(&RenderPassDescriptor {
            label: Some(label),
            color_attachments: attachments,
            ..default()
        });
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.pass_span(&mut pass, label);
    if let Some(rect) = viewport {
        pass.set_viewport(
            rect.x as f32,
            rect.y as f32,
            rect.z as f32,
            rect.w as f32,
            0.0,
            1.0,
        );
    }
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, common, &[]);
    pass.set_bind_group(1, textures, &[]);
    pass.draw(0..3, 0..1);
    span.end(&mut pass);
}
