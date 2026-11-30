//! Bridges canonical world placements and Bevy's 3D pass to Igor_renderer.
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use bevy::{
    camera::{Exposure, MainPassResolutionOverride, Viewport},
    core_pipeline::{core_3d::{main_opaque_pass_3d, main_transparent_pass_3d}, schedule::Core3d, upscaling::upscaling, Core3dSystems},
    ecs::schedule::ScheduleLabel,
    camera::visibility::RenderLayers,
    math::{DQuat, DVec3},
    prelude::*,
    render::{
        camera::{CameraRenderGraph, ExtractedCamera, TemporalJitter},
        diagnostic::RecordDiagnostics,
        render_resource::{RenderPassDescriptor, StoreOp},
        renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
        sync_world::RenderEntity,
        view::{ExtractedView, ViewDepthStencilTexture, ViewTarget},
        Extract, ExtractSchedule, RenderApp,
    },
    tasks::{block_on, poll_once, AsyncComputeTaskPool, Task},
};
use igor_renderer::{
    Effects, Model, Models, PipelineKey, Region, RegionDraw, Renderer, Stats, Tree, PointRenderer, PointRegion,
};
use world_core::runtime::{GridCell, ReferenceFrames, WorldAssets, WorldCamera};

use super::{
    generate_tree, library,
    placement::{PatchKey, Site},
    streaming::ForestStream,
    textures, MeshBuilder, Species, VegetationSettings, FOLIAGE_CUTOFF,
};

// The native camera schedule deliberately does not execute Core3d's mesh,
// atmosphere, shadow, transmission or post-processing passes. Bevy still
// provides the device, view attachments, window presentation and 2D UI.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
struct IgorNative3d;

fn native_view()->bool {
    std::env::var("IGOR_NATIVE_VIEW").as_deref()!=Ok("0")
        && std::env::var("IGOR_POINT_FOREST").as_deref()!=Ok("0")
}
fn select_native_camera(
    mut commands: Commands,
    mut cameras: Query<(Entity,&mut CameraRenderGraph),With<WorldCamera>>,
){
    if !native_view(){return;}
    for (entity,mut graph) in &mut cameras{
        if graph.0!=IgorNative3d.intern(){
            graph.set(IgorNative3d);
            // No Bevy 3D meshes are needed by this view. The placement
            // stream and the Igor GPU planner use their own bounds.
            commands.entity(entity).insert(RenderLayers::none());
            info!("Igor native camera active (Bevy 3D passes bypassed)");
        }
    }
}
fn clear_native(
    view: ViewQuery<(&ViewTarget,&ViewDepthStencilTexture)>,
    mut ctx: RenderContext,
){
    let (color,depth)=view.into_inner();
    let mut attachment=color.get_color_attachment();
    attachment.ops.load=bevy::render::render_resource::LoadOp::Clear(
        bevy::render::render_resource::Color { r:0.23,g:0.34,b:0.48,a:1.0 }
    );
    let mut depth_attachment=depth.get_attachment(StoreOp::Store);
    if let Some(ops)=depth_attachment.depth_ops.as_mut(){
        ops.load=bevy::render::render_resource::LoadOp::Clear(0.0);
    }
    let _pass=ctx.command_encoder().begin_render_pass(&RenderPassDescriptor{
        label:Some("igor_native_clear"),
        color_attachments:&[Some(attachment)],
        depth_stencil_attachment:Some(depth_attachment),
        ..default()
    });
}
pub(super) fn install(app: &mut App) {
    app.init_resource::<ForestRenderStats>();
    if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
        render_app
            .init_resource::<ForestFrame>()
            .add_systems(ExtractSchedule, extract)
            .add_schedule(Schedule::new(IgorNative3d))
            .add_systems(IgorNative3d,(clear_native,draw_forest,bevy::ui_render::ui_pass,upscaling).chain())
            .add_systems(
                Core3d,
                draw_forest
                    .in_set(Core3dSystems::MainPass)
                    // Bevy composites the atmosphere from the shared depth after opaques.
                    .after(main_opaque_pass_3d)
                    .before(main_transparent_pass_3d),
            );
        app.init_resource::<ModelLoading>()
            .add_systems(Startup, request_models)
            .add_systems(PostUpdate,select_native_camera)
            .add_systems(Update, finish_models.before(super::streaming::stream));
    }
}

#[derive(Resource, Default)]
pub(super) struct ModelLoading {
    task: Option<Task<ForestModels>>,
    pub models: Option<Arc<ForestModels>>,
}

pub(super) struct ForestModels {
    gpu: Models,
    families: [Vec<Model>; Species::ALL.len()],
    effects: Effects,
}

fn request_models(mut loading: ResMut<ModelLoading>, assets: Res<WorldAssets>) {
    let root = assets.directory().join("models");
    loading.task = Some(AsyncComputeTaskPool::get().spawn(async move { load_models(&root) }));
}

fn finish_models(mut loading: ResMut<ModelLoading>) {
    if let Some(models) = loading
        .task
        .as_mut()
        .and_then(|task| block_on(poll_once(task)))
    {
        loading.models = Some(Arc::new(models));
        loading.task = None;
    }
}

fn tree_asset(root: &Path, species: Species, variant: usize) -> Option<PathBuf> {
    let path = match (species, variant) {
        (Species::Oak, 0) => return Some(root.join("hero_oak/igor/oak_lod0.glb")),
        (Species::Oak, 1) => "woodland/woodland_tree_00",
        (Species::Oak, 2) => "woodland/woodland_tree_01",
        (Species::Jungle, 1) => "tree_part9/tree",
        (Species::Palm, 0) => "coconut_palm/tree",
        _ => library::asset(species, variant)?.path,
    };
    Some(root.join(format!("vegetation/{path}_lod0.glb")))
}

fn load_models(root: &Path) -> ForestModels {
    let mut gpu = Models::new(Species::ALL.into_iter().map(Species::variants).sum());
    let bark = rgba(textures::bark_texture());
    let families = Species::ALL.map(|species| {
        let foliage = rgba(textures::canopy_texture(species));
        let (wood_color, leaf_color) = species.colors();
        let mut family = Vec::with_capacity(species.variants());
        for variant in 0..species.variants() {
            if let Some(path) = tree_asset(root, species, variant) {
                let is_library = library::asset(species, variant).is_some();
                let result = if is_library { gpu.load_transient_points(&path) } else { gpu.load(&path) };
                match result {
                    Ok(model) => {
                        family.push(model);
                        continue;
                    }
                    Err(err) if is_library => panic!("Missing or invalid authored tree {}: {err}", path.display()),
                    Err(err) => warn!("Igor forest asset {}: {err}", path.display()),
                }
            }
            let stock = species.stock_variants();
            if variant >= stock {
                family.push(family[variant % stock]);
                continue;
            }
            let (wood, leaves) = generate_tree(species, variant as u64);
            let model = gpu
                .add(vec![
                    part(wood, bark.clone(), wood_color, None),
                    part(leaves, foliage.clone(), leaf_color, Some(FOLIAGE_CUTOFF)),
                ])
                .expect("procedural tree geometry fits the Igor atlas");
            family.push(model);
        }
        family
    });
    info!("Igor forest model templates are ready: {} stock, {} library", Species::ALL.into_iter().map(Species::stock_variants).sum::<usize>(), library::ASSETS.len());
    ForestModels {
        gpu,
        families,
        effects: Effects::default(),
    }
}

fn rgba(image: Image) -> image::RgbaImage {
    let (width, height) = (image.width(), image.height());
    let mut pixels = image.data.unwrap();
    pixels.truncate((width * height * 4) as usize);
    image::RgbaImage::from_raw(width, height, pixels).unwrap()
}

fn part(
    mesh: MeshBuilder,
    color: image::RgbaImage,
    tint: [f32; 3],
    alpha_cutoff: Option<f32>,
) -> igor_renderer::MeshPart {
    igor_renderer::MeshPart {
        positions: mesh.positions,
        normals: mesh.normals,
        uvs: mesh.uvs,
        indices: mesh.indices,
        color,
        factor: [tint[0], tint[1], tint[2], 1.0],
        alpha_cutoff,
    }
}

pub(super) struct RenderChunk {
    origin: DVec3,
    rotation: DQuat,
    region: Region,
}

impl RenderChunk {
    pub fn build(
        models: &ForestModels,
        anchor: DVec3,
        sites: &[Site],
        sun: Option<Vec3>,
    ) -> Option<Self> {
        let up = anchor.normalize();
        let rotation = DQuat::from_rotation_arc(DVec3::Y, up);
        let inverse = rotation.inverse();
        let base = sites
            .iter()
            .map(|site| (site.position - anchor).dot(up))
            .reduce(f64::min)?;
        let origin = anchor + up * base;
        let trees: Vec<_> = sites
            .iter()
            .map(|site| Tree {
                model: models.families[site.species as usize][site.variant],
                root: (inverse * (site.position - origin))
                    .as_vec3()
                    .to_array()
                    .into(),
                yaw: site.yaw,
                scale: site.scale,
            })
            .collect();
        let region = Region::new(&trees, &models.gpu, models.effects, local_sun(inverse, sun))?;
        Some(Self {
            origin,
            rotation,
            region,
        })
    }

    fn camera(
        &self,
        frame: &ForestFrame,
        view: &ExtractedView,
        clip: Mat4,
        size: UVec2,
        exposure_scale: f32,
    ) -> igor_renderer::Camera {
        let inverse = self.rotation.inverse();
        let origin = (inverse * (frame.eye - self.origin)).as_vec3();
        let rotation = inverse.as_quat() * view.world_from_view.rotation();
        let view_from_local = Mat4::from_rotation_translation(rotation, origin).inverse();
        igor_renderer::Camera {
            origin: origin.to_array().into(),
            forward: (rotation * Vec3::NEG_Z).to_array().into(),
            right: (rotation * Vec3::X).to_array().into(),
            up: (rotation * Vec3::Y).to_array().into(),
            width: size.x,
            height: size.y,
            clip_from_local: igor_renderer::glam::Mat4::from_cols_array_2d(
                &(clip * view_from_local).to_cols_array_2d(),
            ),
            tan_half_fov: [
                view.clip_from_view.x_axis.x.recip(),
                view.clip_from_view.y_axis.y.recip(),
            ],
            sun_direction: local_sun(inverse, frame.sun),
            forest_band: frame.band.to_array(),
            exposure_scale,
        }
    }
}

pub(super) fn sun_direction(lights: &Query<(&DirectionalLight, &GlobalTransform)>) -> Option<Vec3> {
    lights
        .iter()
        .filter(|(light, _)| light.illuminance > 0.0)
        .max_by(|(a, _), (b, _)| a.illuminance.total_cmp(&b.illuminance))
        .map(|(_, transform)| transform.back().as_vec3())
}

fn local_sun(inverse: DQuat, sun: Option<Vec3>) -> igor_renderer::glam::Vec3 {
    let direction = sun.map_or(Vec3::new(-0.5, 0.8, -0.4).normalize(), |direction| {
        inverse.as_quat() * direction
    });
    direction.to_array().into()
}

/// Tree counters for the most recently submitted forest pass.
#[derive(Resource, Clone, Default)]
pub struct ForestRenderStats(Arc<Mutex<Stats>>, Arc<Mutex<PointSummary>>);

#[derive(Clone, Copy, Default)]
pub(super) struct PointSummary {
    pub mode: &'static str,
    pub stock: usize,
    pub library: usize,
    pub stock_models: usize,
    pub library_models: usize,
    pub work: igor_renderer::PointWork,
}
impl ForestRenderStats {
    pub(super) fn point_summary(&self) -> PointSummary { *self.1.lock().unwrap() }
}

impl ForestRenderStats {
    /// Number of trees selected at each Igor LOD. Fading trees can count in multiple levels.
    pub fn levels(&self) -> [usize; 3] {
        self.snapshot().levels
    }

    /// Number of trees blending between full and middle LODs and cells blending to far LOD.
    pub fn transitions(&self) -> [usize; 2] {
        self.snapshot().transitions
    }

    /// Number of triangles submitted by the Igor forest pass.
    pub fn triangles(&self) -> u64 {
        self.snapshot().triangles
    }

    pub(super) fn snapshot(&self) -> Stats {
        *self.0.lock().unwrap()
    }
}

#[derive(Resource, Default)]
struct ForestFrame {
    camera: Option<Entity>,
    eye: DVec3,
    elapsed: f32,
    time: f32,
    band: Vec2,
    sun: Option<Vec3>,
    models: Option<Arc<ForestModels>>,
    chunks: BTreeMap<PatchKey, Arc<RenderChunk>>,
    stats: ForestRenderStats,
}

fn extract(
    mut frame: ResMut<ForestFrame>,
    cameras: Extract<Query<(Entity, RenderEntity, &GridCell, &Transform), With<WorldCamera>>>,
    frames: Extract<ReferenceFrames>,
    loaded: Extract<Res<ModelLoading>>,
    forest: Extract<Res<ForestStream>>,
    settings: Extract<Res<VegetationSettings>>,
    time: Extract<Res<Time>>,
    stats: Extract<Res<ForestRenderStats>>,
    lights: Extract<Query<(&DirectionalLight, &GlobalTransform)>>,
) {
    frame.camera = None;
    frame.models.clone_from(&loaded.models);
    frame.chunks.clear();
    let Ok((entity, render_entity, cell, transform)) = cameras.single() else {
        return;
    };
    let Some(grid) = frames.parent_frame(entity) else {
        return;
    };
    frame.camera = Some(render_entity);
    frame.eye = grid.grid_position_double(cell, transform);
    frame.elapsed = time.delta_secs();
    frame.time = time.elapsed_secs();
    frame.band = settings.forest_band();
    frame.sun = sun_direction(&lights);
    frame.chunks.extend(forest.chunks());
    frame.stats = stats.clone();
}

#[derive(Default)]
struct DrawState {
    renderer: Option<Renderer>,
    point: Option<PointRenderer>,
    point_failed: bool,
    draws: HashMap<PatchKey, (Arc<RenderChunk>, RegionDraw)>,
}

fn draw_forest(
    view: ViewQuery<(
        &ExtractedCamera,
        &ExtractedView,
        &ViewTarget,
        &ViewDepthStencilTexture,
        &Msaa,
        Option<&TemporalJitter>,
        Option<&MainPassResolutionOverride>,
    )>,
    mut state: Local<DrawState>,
    mut ctx: RenderContext,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    frame: Res<ForestFrame>,
) {
    if Some(view.entity()) != frame.camera {
        return;
    }
    let (camera, view, color, depth, msaa, jitter, resolution) = view.into_inner();
    let viewport = Viewport::from_viewport_and_override(camera.viewport.as_ref(), resolution);
    let size = viewport
        .as_ref()
        .map_or(view.viewport.zw(), |v| v.physical_size);
    if size.min_element() == 0 {
        return;
    }

    let state = &mut *state;
    state.draws.retain(|key, (loaded, _)| {
        frame
            .chunks
            .get(key)
            .is_some_and(|chunk| Arc::ptr_eq(chunk, loaded))
    });
    let Some(models) = &frame.models else {
        *frame.stats.1.lock().unwrap() = PointSummary { mode: "Loading models", ..Default::default() };
        return;
    };
    let gpu = device.wgpu_device();
    let mut clip = view.clip_from_view;
    if !native_view(){
        if let Some(jitter) = jitter {
            jitter.jitter_projection(&mut clip, size.as_vec2());
        }
    }
    // Igor's authored lighting is calibrated at the world camera's original EV100.
    let exposure_scale = if native_view(){1.0}else{camera.exposure / (Exposure { ev100: 13.0 }).exposure()};
    let visible: Vec<_> = frame
        .chunks
        .iter()
        .filter_map(|(&key, chunk)| {
            let camera = chunk.camera(&frame, view, clip, size, exposure_scale);
            if chunk.region.visible(camera, frame.band.y) {
                Some((key, chunk, camera))
            } else {
                if let Some((_, draw)) = state.draws.get_mut(&key) {
                    draw.hide();
                }
                None
            }
        })
        .collect();
    if visible.is_empty() {
        *frame.stats.1.lock().unwrap() = PointSummary { mode: "No visible regions", ..Default::default() };
        *frame.stats.0.lock().unwrap() = Stats::default();
        return;
    }
    let key = PipelineKey {
        color: color.main_texture_format(),
        depth: depth.texture().format(),
        samples: msaa.samples(),
    };
    // In point mode a failure must never silently replace the forest with mesh geometry.
    let point_requested = std::env::var("IGOR_POINT_FOREST").ok()
        .and_then(|value| value.parse::<u32>().ok()).unwrap_or(1) != 0;
    *frame.stats.1.lock().unwrap() = PointSummary { mode: if point_requested { "Point unavailable" } else { "Mesh baseline" }, ..Default::default() };
    if point_requested && !models.gpu.point_enabled() {
        if !state.point_failed { error!("Igor point forest models unavailable; no mesh fallback"); }
        state.point_failed = true;
        *frame.stats.0.lock().unwrap() = Stats::default();
        return;
    }
    if point_requested && !state.point_failed {
        if state.point.is_none() {
            match PointRenderer::new(gpu, &queue, &models.gpu) {
                Ok(point) => state.point=Some(point),
                Err(err) => {warn!("Igor packed forest unavailable: {err}; mesh fallback disabled");state.point_failed=true;}
            }
        }
        if let Some(point)=state.point.as_mut() {
            // Anchor the shared point view in the nearest visible chunk, but
            // include off-camera resident chunks for sun-space casters.
            let first=visible.iter().min_by(|a,b|a.2.origin.length_squared().total_cmp(&b.2.origin.length_squared())).unwrap();
            let mut regions=vec![PointRegion{region:&first.1.region,camera:first.2,anchor:first.1.origin.to_array(),rotation:first.1.rotation.to_array()}];
            for (chunk_key,chunk) in &frame.chunks{
                if *chunk_key==first.0{continue;}
                let camera=chunk.camera(&frame,view,clip,size,exposure_scale);
                regions.push(PointRegion{region:&chunk.region,camera,anchor:chunk.origin.to_array(),rotation:chunk.rotation.to_array()});
            }
            let recorder=ctx.diagnostic_recorder();
            let diagnostics=recorder.as_deref();
            match point.prepare(gpu,&queue,ctx.command_encoder(),key,&regions,frame.time,|encoder,name,commands|{
                let timer=diagnostics.time_span(encoder,name);
                commands(encoder);
                timer.end(encoder);
            }) {
                Ok(stats)=>{
                    *frame.stats.0.lock().unwrap()=stats;
                    let mut summary=PointSummary { mode: if native_view(){if point.procedural_mode()==4{"Igor native PROC4"}else{"Igor native PROC0"}}else if point.procedural_mode()==4 { "PROC4" } else { "Packed PROC0" }, work:point.work(), ..Default::default() };
                    for species in Species::ALL {
                        for (variant, model) in models.families[species as usize].iter().enumerate() {
                            let n=point.submitted_models()[model.id()];
                            if library::asset(species,variant).is_some() { summary.library+=n; summary.library_models+=usize::from(n>0); }
                            else { summary.stock+=n; summary.stock_models+=usize::from(n>0); }
                        }
                    }
                    *frame.stats.1.lock().unwrap()=summary;
                    let recorder=ctx.diagnostic_recorder();
                    let diagnostics=recorder.as_deref();
                    let offset=viewport.as_ref().map_or([0.0,0.0],|v|v.physical_position.as_vec2().to_array());
                    if !native_view()&&point.prepare_shadow_receiver(gpu,&queue,key,depth.texture(),offset){
                        let mut pass=ctx.command_encoder().begin_render_pass(&RenderPassDescriptor{
                            label:Some("igor_ground_shadows"),
                            color_attachments:&[Some(color.get_color_attachment())],
                            depth_stencil_attachment:None,
                            ..default()
                        });
                        if let Some(viewport)=&viewport{
                            let pos=viewport.physical_position.as_vec2();
                            let size=viewport.physical_size.as_vec2();
                            pass.set_viewport(pos.x,pos.y,size.x,size.y,viewport.depth.start,viewport.depth.end);
                        }
                        let timer=diagnostics.pass_span(&mut pass,"igor_ground_shadows");
                        point.draw_shadow_receiver(&mut pass,key);
                        timer.end(&mut pass);
                    }
                    let mut pass=ctx.command_encoder().begin_render_pass(&RenderPassDescriptor{
                        label:Some("igor_packed_point_forest"),
                        color_attachments:&[Some(color.get_color_attachment())],
                        depth_stencil_attachment:Some(depth.get_attachment(StoreOp::Store)),
                        ..default()
                    });
                    if let Some(viewport)=&viewport{
                        let pos=viewport.physical_position.as_vec2();
                        let size=viewport.physical_size.as_vec2();
                        pass.set_viewport(pos.x,pos.y,size.x,size.y,viewport.depth.start,viewport.depth.end);
                    }
                    let diagnostics=recorder.as_deref();
                    let timer=diagnostics.pass_span(&mut pass,"igor_packed_point_forest");
                    point.draw(&mut pass,key);
                    timer.end(&mut pass);
                    return;
                }
                Err(err)=>{warn!("Igor packed point frame failed: {err}; mesh fallback disabled");state.point_failed=true;}
            }
        }
        if state.point_failed {state.point=None;}
    }
    if point_requested {
        *frame.stats.0.lock().unwrap() = Stats::default();
        return;
    }
    let renderer = state
        .renderer
        .get_or_insert_with(|| Renderer::new(gpu, &queue, &models.gpu));
    let key = PipelineKey {
        color: color.main_texture_format(),
        depth: depth.texture().format(),
        samples: msaa.samples(),
    };
    renderer.prepare_pipeline(gpu, key);

    let mut stats = Stats::default();
    for (key, chunk, camera) in &visible {
        let (_, draw) = state.draws.entry(*key).or_insert_with(|| {
            (
                Arc::clone(chunk),
                renderer.add_region(gpu, &queue, &chunk.region),
            )
        });
        let region = draw.prepare(
            &queue,
            &models.gpu,
            &chunk.region,
            *camera,
            msaa.samples(),
            frame.elapsed,
            frame.time,
        );
        for (total, count) in stats.levels.iter_mut().zip(region.levels) {
            *total += count;
        }
        for (total, count) in stats.transitions.iter_mut().zip(region.transitions) {
            *total += count;
        }
        stats.triangles += region.triangles;
    }
    *frame.stats.0.lock().unwrap() = stats;
    if stats.triangles == 0 {
        return;
    }

    let draws: Vec<_> = visible
        .iter()
        .map(|(key, _, _)| &state.draws[key].1)
        .collect();
    let recorder = ctx.diagnostic_recorder();
    let diagnostics = recorder.as_deref();
    let mut pass = ctx
        .command_encoder()
        .begin_render_pass(&RenderPassDescriptor {
            label: Some("igor_hybrid_forest"),
            color_attachments: &[Some(color.get_color_attachment())],
            depth_stencil_attachment: Some(depth.get_attachment(StoreOp::Store)),
            ..default()
        });
    if let Some(viewport) = viewport {
        let pos = viewport.physical_position.as_vec2();
        let size = viewport.physical_size.as_vec2();
        pass.set_viewport(
            pos.x,
            pos.y,
            size.x,
            size.y,
            viewport.depth.start,
            viewport.depth.end,
        );
    }
    let timer = diagnostics.pass_span(&mut pass, "igor_hybrid_forest");
    renderer.draw(&mut pass, key, &draws);
    timer.end(&mut pass);
}
