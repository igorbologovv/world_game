//! Reduced-resolution cloud march, temporal resolve, and HDR composition.

mod dna;
mod light_cache;
mod morphology;
mod quality;

use std::sync::Arc;

use quality::{Integration, Quality};

use bevy::{
    camera::Exposure,
    core_pipeline::{Core3dSystems, FullscreenShader, schedule::Core3d},
    diagnostic::FrameCount,
    math::DVec3,
    pbr::resources::AtmosphereTextures,
    prelude::*,
    render::{
        Extract, ExtractSchedule, RenderApp, RenderStartup,
        diagnostic::RecordDiagnostics,
        render_asset::RenderAssets,
        render_resource::{binding_types::*, *},
        renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
        sync_world::RenderEntity,
        texture::GpuImage,
        view::{ExtractedView, ViewDepthStencilTexture, ViewTarget},
    },
};
use world_core::{
    planet::{RADIUS, WATER_SURFACE_ELEVATION},
    runtime::{GridCell, PlanetRoot, ReferenceFrame, WorldCamera},
};

use super::{
    BASE, CloudFields, CloudMode, CloudSource, CloudVisibility, TOP,
    atmosphere::{self, Atmosphere, FieldCache, FieldPipelines, Snapshot},
    fair_cumulus::{self, FairField},
    parametric, reference_volume,
};

const LOWER_TOP: f32 = 4_650.0;
const UPPER_BASE: f32 = 4_950.0;
const CIRRUS_ALTITUDE: f32 = 10_000.0;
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
    eye: DVec3,
    rotation: Quat,
    projection: Mat4,
    sun: Vec3,
    sunlight: Vec3,
    elapsed: f64,
    detail_wind: Vec3,
    weather: Option<Handle<Image>>,
    shape: Handle<Image>,
    curl: Option<Handle<Image>>,
    volume: Option<reference_volume::Placement>,
    parametric: Option<Arc<parametric::Layout>>,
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
    atmosphere: Extract<Option<Res<Atmosphere>>>,
) {
    for (entity, cell, transform, exposure, projection) in &*cameras {
        let active = **mode == CloudMode::Volumetric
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

        let eye = frame.grid_position_double(cell, transform);
        commands.entity(entity).insert(CloudCamera {
            eye,
            detail_wind: if fields.volume.is_some() {
                Vec3::ZERO
            } else {
                atmosphere.as_ref().map_or(WIND, |field| {
                    field.detail_wind(eye.normalize_or_zero().as_vec3())
                })
            },
            rotation: transform.rotation,
            projection: projection.get_clip_from_view(),
            sun: sun.back().as_vec3(),
            sunlight: light.color.to_linear().to_vec3() * light.illuminance * exposure.exposure(),
            elapsed: time.elapsed_secs_f64(),
            weather: fields.weather.clone(),
            shape: fields.shape.clone(),
            curl: fields.curl.clone(),
            volume: fields.volume,
            parametric: fields.parametric.clone(),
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
    volume_from_camera: Mat4,
    volume_size: Vec4,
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
    last_composite: Option<u32>,
    uniform: UniformBuffer<CloudUniform>,
}

struct Pose {
    eye: DVec3,
    rotation: Quat,
    projection: Mat4,
    elapsed: f64,
    sun: Vec3,
    sunlight: Vec3,
    detail_wind: Vec3,
}

impl History {
    fn new(
        device: &RenderDevice,
        entity: Entity,
        viewport: UVec4,
        target: TextureId,
        divisor: u32,
    ) -> Self {
        let make_texture = |label, format| {
            device
                .create_texture(&TextureDescriptor {
                    label: Some(label),
                    size: Extent3d {
                        width: viewport.z.div_ceil(divisor),
                        height: viewport.w.div_ceil(divisor),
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
            last_composite: None,
            uniform: UniformBuffer::default(),
        }
    }

    fn needs_march(&self, camera: &CloudCamera, frame: u32, hz: f64) -> bool {
        hz == 0.0
            || self
                .last_composite
                .is_none_or(|last| last.wrapping_add(1) != frame)
            || self.previous.as_ref().is_none_or(|last| {
                let height = (camera.eye.length() - RADIUS - f64::from(TOP)).max(0.0);
                camera.elapsed - last.elapsed >= 1.0 / hz
                    || last.eye.distance(camera.eye) > 2.0 + height * 0.00015
                    || last.rotation.angle_between(camera.rotation).abs() > 0.0007
                    || last.sun.dot(camera.sun) < 0.99999
                    || last.sunlight.distance(camera.sunlight)
                        > 0.002 * camera.sunlight.length().max(0.1)
                    || last.projection != camera.projection
            })
    }

    fn update(
        &mut self,
        camera: &CloudCamera,
        frame: u32,
        field_blend: Option<f32>,
        marching: bool,
        quality: Quality,
        top: f32,
        device: &RenderDevice,
        queue: &RenderQueue,
    ) {
        let previous = self.previous.as_ref().filter(|last| {
            let dt = camera.elapsed - last.elapsed;
            let height = (camera.eye.length() - RADIUS).max(0.0);
            let cut_distance = (height * 0.04).clamp(1_600.0, 60_000.0);
            self.last_composite
                .is_some_and(|last| last.wrapping_add(1) == frame)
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
            let wind_motion = (0.5 * (camera.detail_wind + last.detail_wind)).as_dvec3()
                * (camera.elapsed - last.elapsed);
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
            wind_offset: (WIND.as_dvec3() * camera.elapsed).as_vec3().extend(0.0),
            radii: Vec4::new(
                RADIUS as f32,
                (RADIUS + WATER_SURFACE_ELEVATION) as f32,
                RADIUS as f32 + 60_000.0,
                field_blend.unwrap_or_default(),
            ),
            layers: Vec4::new(
                BASE,
                if field_blend.is_some() {
                    UPPER_BASE
                } else {
                    LOWER_TOP
                },
                UPPER_BASE,
                top,
            ) + Vec4::splat(RADIUS as f32),
            viewport: self.viewport,
            volume_from_camera: camera
                .volume
                .map_or(Mat4::IDENTITY, |v| v.from_camera(camera.eye)),
            volume_size: camera.volume.map_or(Vec4::ZERO, |v| v.size.extend(0.0)),
            frame: UVec4::new(
                frame,
                u32::from(previous.is_some()),
                quality.debug,
                quality.settings,
            ),
        });
        self.uniform.write_buffer(device, queue);
        self.last_composite = Some(frame);
        if marching {
            self.previous = Some(Pose {
                eye: camera.eye,
                rotation: camera.rotation,
                projection: camera.projection,
                elapsed: camera.elapsed,
                sun: camera.sun,
                sunlight: camera.sunlight,
                detail_wind: camera.detail_wind,
            });
        }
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
    source: CloudSource,
    top: f32,
    atmospheric: Option<FieldPipelines>,
    light_prefix: Option<light_cache::Pipelines>,
    hz: f64,
    temporal_id: CachedRenderPipelineId,
    upscale_ids: [CachedRenderPipelineId; 2],
    atmosphere_sampler: Sampler,
    cumulus: Option<UniformBuffer<morphology::CumulusParameters>>,
    fair: Option<fair_cumulus::gpu::Pipelines>,
    quality: Quality,
}

fn init_pipelines(
    mut commands: Commands,
    assets: Res<AssetServer>,
    cache: Res<PipelineCache>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    fullscreen: Res<FullscreenShader>,
) {
    let layout =
        |label, entries: &[BindGroupLayoutEntry]| BindGroupLayoutDescriptor::new(label, entries);
    let stages = ShaderStages::FRAGMENT;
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
    let source = CloudSource::selected();
    let high_layer = source == CloudSource::Atmosphere
        && std::env::var("IGOR_SKY_HIGH_LAYER").as_deref() == Ok("1");
    let fair = fair_cumulus::enabled();
    let quality = Quality::from_env(source);
    let use_light_prefix = source == CloudSource::Parametric
        && quality.integration == Integration::V2 && light_cache::enabled();
    let (path, label) = match source {
        CloudSource::Atmosphere if fair && high_layer => (
            "shaders/cloud_fair_cumulus.wesl",
            "Colibri fair-weather cumulus field with high ice sheet",
        ),
        CloudSource::Atmosphere if fair => (
            "shaders/cloud_fair_cumulus.wesl",
            "Colibri fair-weather cumulus field",
        ),
        CloudSource::Atmosphere if high_layer => (
            "shaders/volumetric_clouds.wesl",
            "Colibri Atmospheric Field with high ice sheet",
        ),
        CloudSource::Atmosphere => (
            "shaders/volumetric_clouds.wesl",
            "Colibri Atmospheric Field V1",
        ),
        CloudSource::Cumulus => match quality.integration {
            Integration::V1 => (
                "shaders/volumetric_clouds.wesl",
                "Colibri Cumulus humilis V1",
            ),
            Integration::V2 => (
                "shaders/cloud_integration.wesl",
                "Colibri Cloud Rendering V2",
            ),
            Integration::Reference => (
                "shaders/cloud_integration.wesl",
                "Colibri Cloud Rendering V2 reference",
            ),
        },
        CloudSource::Les | CloudSource::Disney | CloudSource::Parametric => {
            match quality.integration {
                Integration::V1 => (
                    "shaders/volumetric_clouds.wesl",
                    "Colibri reference-volume V1",
                ),
                Integration::V2 => (
                    "shaders/cloud_integration.wesl",
                    "Colibri reference-volume V2",
                ),
                Integration::Reference => (
                    "shaders/cloud_integration.wesl",
                    "Colibri reference-volume Reference",
                ),
            }
        }
        CloudSource::Procedural => ("shaders/volumetric_clouds.wesl", "procedural volume march"),
        CloudSource::DnaBank => ("shaders/cloud_dna.wesl", "V6 analytic cloud bank"),
        CloudSource::DnaHumilis => ("shaders/cloud_dna_cumulus.wesl", "eight-cloud humilis DNA"),
        CloudSource::DnaField => (
            "shaders/cloud_dna_field.wesl",
            "160-cloud fractured humilis field",
        ),
    };
    info!("Colibri cloud renderer: {label}");
    let mut density_bindings = BindGroupLayoutEntries::sequential(
        stages,
        (
            texture_3d(sample),
            filtering,
            texture_cube(sample),
            filtering,
            texture_2d(sample),
            filtering,
        ),
    )
    .to_vec();
    match source {
        CloudSource::Atmosphere | CloudSource::Cumulus => {
            density_bindings.extend(
                BindGroupLayoutEntries::with_indices(
                    stages,
                    (
                        (6, texture_cube(sample)),
                        (7, texture_cube(sample)),
                        (8, texture_cube(sample)),
                    ),
                )
                .iter()
                .cloned(),
            );
            if fair {
                fair_cumulus::gpu::Pipelines::append_render_bindings(&mut density_bindings, stages);
            }
            if source == CloudSource::Cumulus {
                density_bindings.extend([
                    texture_3d(sample).build(9, stages),
                    uniform_buffer::<morphology::CumulusParameters>(false).build(10, stages),
                ]);
            }
        }
        CloudSource::DnaField => density_bindings
            .push(storage_buffer_read_only::<dna::field::FieldLayout>(false).build(6, stages)),
        CloudSource::DnaBank | CloudSource::DnaHumilis => {
            density_bindings.push(uniform_buffer::<dna::DnaUniform>(false).build(6, stages))
        }
        CloudSource::Les | CloudSource::Disney | CloudSource::Parametric => {
            density_bindings.retain(|entry| !matches!(entry.binding, 2 | 3));
            if source == CloudSource::Parametric {
                density_bindings
                    .push(storage_buffer_read_only::<parametric::Layout>(false).build(6, stages));
            }
        }
        CloudSource::Procedural => {}
    }
    if use_light_prefix {
        light_cache::Pipelines::append_render_bindings(&mut density_bindings, stages);
    }
    let march = layout("cloud density and atmosphere", &density_bindings);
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
                shader_defs: [
                    (variant == 1).then(|| "CLOUD_MSAA".into()),
                    (entry == "march_clouds" && source.uses_isolated_volume())
                        .then(|| "CLOUD_REFERENCE_VOLUME".into()),
                    (entry == "march_clouds"
                        && matches!(source, CloudSource::Disney | CloudSource::Parametric))
                    .then(|| "CLOUD_ISOLATED_SCATTER".into()),
                    (entry == "march_clouds" && source == CloudSource::Parametric)
                        .then(|| "CLOUD_PARAMETRIC".into()),
                    (entry == "march_clouds" && use_light_prefix)
                        .then(|| "CLOUD_LIGHT_CACHE".into()),
                    (entry == "march_clouds" && source.uses_atmosphere())
                        .then(|| "COLIBRI_ATMOSPHERE".into()),
                    (entry == "march_clouds" && source == CloudSource::Cumulus)
                        .then(|| "COLIBRI_CUMULUS".into()),
                    (entry == "march_clouds" && high_layer)
                        .then(|| "CLOUD_HIGH_LAYER".into()),
                    (quality.integration != Integration::V1).then(|| "CLOUD_INTEGRATION_V2".into()),
                    (quality.integration == Integration::Reference)
                        .then(|| "CLOUD_REFERENCE".into()),
                    quality.diagnostics().then(|| "CLOUD_DIAGNOSTICS".into()),
                    (quality.divisor == 1).then(|| "CLOUD_FULL_RESOLUTION".into()),
                ]
                .into_iter()
                .flatten()
                .collect(),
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
            path,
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
    commands.insert_resource(CloudPipelines {
        common,
        resolve_uniform,
        march,
        temporal,
        upscale,
        march_ids,
        source,
        top: if high_layer { CIRRUS_ALTITUDE } else { TOP },
        atmospheric: source
            .uses_atmosphere()
            .then(|| FieldPipelines::new(&assets, &cache, &device)),
        light_prefix: use_light_prefix.then(|| light_cache::Pipelines::new(&assets, &cache)),
        hz: atmosphere::render_hz(),
        temporal_id,
        upscale_ids,
        atmosphere_sampler: device.create_sampler(&SamplerDescriptor {
            min_filter: FilterMode::Linear,
            mag_filter: FilterMode::Linear,
            ..default()
        }),
        cumulus: (source == CloudSource::Cumulus).then(|| {
            let mut uniform = UniformBuffer::from(morphology::CumulusParameters::from_env());
            uniform.write_buffer(&device, &queue);
            uniform
        }),
        fair: fair.then(|| fair_cumulus::gpu::Pipelines::new(&assets, &cache)),
        quality,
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
    mut dna_cache: Local<Option<dna::DnaCache>>,
    mut field_cache: Local<Option<dna::field::FieldCache>>,
    mut atmospheric_cache: Local<Option<FieldCache>>,
    mut parametric_buffer: Local<Option<StorageBuffer<Arc<parametric::Layout>>>>,
    mut light_prefix: Local<Option<light_cache::Cache>>,
    (mut fair_resources, fair_field): (
        Local<Option<fair_cumulus::gpu::Resources>>,
        Option<Res<FairField>>,
    ),
    snapshot: Option<Res<Snapshot>>,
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
    let (Some(march), Some(resolve), Some(upscale), Some(shape)) = (
        cache.get_render_pipeline(pipelines.march_ids[variant]),
        cache.get_render_pipeline(pipelines.temporal_id),
        cache.get_render_pipeline(pipelines.upscale_ids[variant]),
        images.get(&camera.shape),
    ) else {
        return;
    };
    let weather = camera
        .weather
        .as_ref()
        .and_then(|handle| images.get(handle));
    let curl = camera.curl.as_ref().and_then(|handle| images.get(handle));
    if pipelines.cumulus.is_some() && curl.is_none() {
        return;
    }
    if pipelines.atmospheric.is_none() && weather.is_none() && camera.volume.is_none() {
        return;
    }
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
        *history = Some(History::new(
            &gpu,
            entity,
            viewport,
            target_id,
            pipelines.quality.divisor,
        ));
    }
    let history = history.as_mut().unwrap();
    let atmospheric_views = if let Some(pipelines) = &pipelines.atmospheric {
        let Some(snapshot) = snapshot.as_ref() else {
            return;
        };
        let field =
            atmospheric_cache.get_or_insert_with(|| FieldCache::new(&gpu, &queue, snapshot));
        if !field.update(
            snapshot,
            camera.elapsed,
            &mut ctx,
            &gpu,
            &queue,
            &cache,
            pipelines,
        ) {
            return;
        }
        Some(field.views(snapshot, camera.elapsed))
    } else {
        None
    };
    if let Some(fair_pipelines) = &pipelines.fair {
        let Some(field) = fair_field.as_deref() else {
            return;
        };
        let resources = fair_resources
            .get_or_insert_with(|| fair_cumulus::gpu::Resources::new(&gpu, &queue, &field.library));
        if !resources.update(
            field,
            camera.sun,
            &mut ctx,
            &gpu,
            &queue,
            &cache,
            fair_pipelines,
        ) {
            return;
        }
    }
    let marching = history.needs_march(camera, frame.0, pipelines.hz);
    history.update(
        camera,
        frame.0,
        atmospheric_views.as_ref().map(|(_, alpha)| *alpha),
        marching,
        pipelines.quality,
        pipelines.top,
        &gpu,
        &queue,
    );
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
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let overall = pipelines.source.uses_atmosphere().then(|| {
        let label = if pipelines.cumulus.is_some() {
            "cumulus_cloud_rendering"
        } else {
            "atmospheric_cloud_rendering"
        };
        diagnostics.time_span(ctx.command_encoder(), label)
    });

    if marching {
        let density = if camera.volume.is_some() {
            let mut entries = BindGroupEntries::with_indices((
                (0, &shape.texture_view),
                (1, &shape.sampler),
                (4, &atmosphere.transmittance_lut.default_view),
                (5, &pipelines.atmosphere_sampler),
            ))
            .to_vec();
            if let Some(layout) = &camera.parametric {
                let buffer = parametric_buffer.get_or_insert_with(|| {
                    let mut buffer = StorageBuffer::from(Arc::clone(layout));
                    buffer.set_label(Some("Colibri parametric kernels and grid"));
                    buffer.write_buffer(&gpu, &queue);
                    buffer
                });
                entries.push(BindGroupEntry {
                    binding: 6,
                    resource: buffer.binding().unwrap(),
                });
                if let Some(prefix_pipelines) = &pipelines.light_prefix {
                    let placement = camera.volume.unwrap();
                    let local_sun = placement.from_camera(camera.eye).transform_vector3(camera.sun);
                    let prefix = light_prefix.get_or_insert_with(|| light_cache::Cache::new(&gpu, prefix_pipelines));
                    if !prefix.update(placement.size, local_sun, shape, buffer.binding().unwrap(),
                        &mut ctx, &gpu, &queue, &cache, prefix_pipelines) {
                        return;
                    }
                    prefix.append_render_entries(&mut entries);
                }
            }
            make_group(&pipelines.march, &entries)
        } else if let Some(([previous, current, previous_flow, current_flow], _)) =
            atmospheric_views
        {
            let sampler = &pipelines.atmospheric.as_ref().unwrap().sampler;
            let entries = BindGroupEntries::sequential((
                &shape.texture_view,
                &shape.sampler,
                previous,
                sampler,
                &atmosphere.transmittance_lut.default_view,
                &pipelines.atmosphere_sampler,
                current,
                previous_flow,
                current_flow,
            ));
            if let Some(uniform) = &pipelines.cumulus {
                let mut entries = entries.to_vec();
                entries.extend([
                    BindGroupEntry {
                        binding: 9,
                        resource: BindingResource::TextureView(&curl.unwrap().texture_view),
                    },
                    BindGroupEntry {
                        binding: 10,
                        resource: uniform.binding().unwrap(),
                    },
                ]);
                make_group(&pipelines.march, &entries)
            } else if let Some(resources) = fair_resources.as_ref() {
                let mut entries = entries.to_vec();
                resources.append_render_entries(&mut entries);
                make_group(&pipelines.march, &entries)
            } else {
                make_group(&pipelines.march, &entries)
            }
        } else {
            let weather = weather.unwrap();
            let wind = (WIND.as_dvec3() * camera.elapsed).as_vec3();
            let dna_binding = match pipelines.source {
                CloudSource::DnaField => {
                    let field = field_cache.get_or_insert_with(|| {
                        dna::field::FieldCache::new(camera.eye.as_vec3(), camera.rotation, wind)
                    });
                    field.update(camera.sun, &gpu, &queue);
                    Some(field.binding())
                }
                CloudSource::DnaBank | CloudSource::DnaHumilis => {
                    let dna = dna_cache.get_or_insert_with(|| {
                        dna::DnaCache::new(
                            true,
                            pipelines.source == CloudSource::DnaHumilis,
                            camera.eye.as_vec3(),
                            camera.rotation,
                            wind,
                        )
                    });
                    dna.update(camera.sun, &gpu, &queue);
                    Some(dna.binding())
                }
                _ => None,
            };
            let mut entries = BindGroupEntries::sequential((
                &shape.texture_view,
                &shape.sampler,
                &weather.texture_view,
                &weather.sampler,
                &atmosphere.transmittance_lut.default_view,
                &pipelines.atmosphere_sampler,
            ))
            .to_vec();
            if let Some(resource) = dna_binding {
                entries.push(BindGroupEntry {
                    binding: 6,
                    resource,
                });
            }
            make_group(&pipelines.march, &entries)
        };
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

        draw(
            &mut ctx,
            if matches!(
                pipelines.source,
                CloudSource::Atmosphere
                    | CloudSource::Cumulus
                    | CloudSource::Les
                    | CloudSource::Disney
                    | CloudSource::Parametric
                    | CloudSource::Procedural
            ) {
                "cloud_ray_march"
            } else {
                "cloud_dna_integrate"
            },
            march,
            &common,
            &density,
            &[
                attachment(&history.raw, true),
                attachment(&current.distances, true),
            ],
            None,
        );
        draw(
            &mut ctx,
            "cloud_temporal_resolve",
            resolve,
            &resolve_layout,
            &temporal,
            &[attachment(&current.radiance, true)],
            None,
        );
        history.write = 1 - history.write;
    }
    let finished = &history.frames[1 - history.write];
    let upsample = make_group(
        &pipelines.upscale,
        &BindGroupEntries::sequential((&finished.radiance, &finished.distances)),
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
    if let Some(span) = overall {
        span.end(ctx.command_encoder());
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
