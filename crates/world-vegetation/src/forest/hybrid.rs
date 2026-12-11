//! Bridges canonical world placements and Bevy's 3D pass to Igor_renderer.
use std::{
    collections::BTreeMap,
    io,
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
    Effects, Model, ModelDimensions, Models, PipelineKey, Region, Stats, Tree, PointRenderer, PointRegion, PointView,
};
use world_core::runtime::{GridCell, OpaquePointRendering, ReferenceFrames, WorldAssets, WorldCamera};

use super::{
    generate_tree, library, packed_models,
    placement::{PatchKey, Site},
    streaming::ForestStream,
    textures, tropical_hd, MeshBuilder, Species, VegetationSettings, FOLIAGE_CUTOFF,
};

// The native camera schedule deliberately does not execute Core3d's mesh,
// atmosphere, shadow, transmission or post-processing passes. Bevy still
// provides the device, view attachments, window presentation and 2D UI.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
struct IgorNative3d;

fn native_view()->bool {
    std::env::var("IGOR_NATIVE_VIEW").as_deref()==Ok("1")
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
        bevy::color::LinearRgba::new(0.23, 0.34, 0.48, 1.0).into()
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
    super::cloud_light::install(app);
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
                    .in_set(OpaquePointRendering)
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
    task: Option<Task<Result<ForestModels, String>>>,
    pub models: Option<Arc<ForestModels>>,
}

pub(super) struct ForestModels {
    pub(super) gpu: Models,
    families: [Vec<Model>; Species::ALL.len()],
    packed: Option<Vec<Model>>,
    pub dimensions: Arc<TreeDimensions>,
    effects: Effects,
}

impl ForestModels {
    pub(super) fn branch_perches(&self, site: Site) -> impl Iterator<Item = DVec3> + '_ {
        self.model(site.species, site.variant).into_iter().flat_map(move |model| {
            self.gpu.branch_perches(model).map(move |contact| {
                site.position + (site.rotation() * Vec3::from_array(contact.to_array()) * site.scale).as_dvec3()
            })
        })
    }

    pub(super) fn model(&self, species: Species, variant: usize) -> Option<Model> {
        if let Some(models) = &self.packed {
            return packed_models::model_index(species, variant).map(|id| models[id]);
        }
        Some(self.families[species as usize][variant])
    }
}

pub(super) struct TreeDimensions([Vec<ModelDimensions>; Species::ALL.len()]);

impl TreeDimensions {
    const UNPLACED: ModelDimensions = ModelDimensions { source_scale: 1.0, height: 0.0 };

    pub fn at(&self, site: Site) -> ModelDimensions {
        self.0[site.species as usize][site.variant]
    }

    pub fn iter(&self) -> impl Iterator<Item = &ModelDimensions> {
        self.0.iter().flatten()
    }

    pub fn measure(root: &Path) -> io::Result<Self> {
        tropical_hd::validate_render_mode().map_err(io::Error::other)?;
        let mut families = std::array::from_fn(|_| Vec::new());
        let packed = packed_models::enabled();
        for species in Species::ALL {
            let family = &mut families[species as usize];
            for variant in 0..species.variants() {
                if packed && packed_models::model_index(species, variant).is_none() {
                    family.push(Self::UNPLACED);
                    continue;
                }
                if let Some(path) = tropical_hd::model_path(species, variant) {
                    let dimensions = ModelDimensions::measure_glb(&path)
                        .map_err(|error| io::Error::other(format!("{}: {error}", path.display())))?;
                    family.push(dimensions);
                    continue;
                }
                if let Some(scan) = packed_models::scan_for_site(species, variant) {
                    family.push(scan.dimensions());
                    continue;
                }
                if let Some(path) = tree_asset(root, species, variant) {
                    match ModelDimensions::measure_glb(&path) {
                        Ok(dimensions) => {
                            family.push(dimensions);
                            continue;
                        }
                        Err(error) if library::asset(species, variant).is_some() => {
                            return Err(io::Error::other(format!("{}: {error}", path.display())));
                        }
                        Err(_) => {}
                    }
                }
                let (wood, leaves) = generate_tree(species, variant as u64);
                let dimensions = ModelDimensions::measure_positions(wood.positions.into_iter().chain(leaves.positions))
                    .map_err(|error| io::Error::other(error.to_string()))?;
                family.push(dimensions);
            }
        }
        Ok(Self(families))
    }
}

fn request_models(mut loading: ResMut<ModelLoading>, assets: Res<WorldAssets>) {
    let root = assets.directory().join("models");
    loading.task = Some(AsyncComputeTaskPool::get().spawn(async move {
        tropical_hd::validate_render_mode()?;
        if packed_models::enabled() {
            load_prebuilt_models(&root)
        } else {
            load_models(&root)
        }
    }));
}

fn finish_models(mut loading: ResMut<ModelLoading>) {
    if let Some(models) = loading
        .task
        .as_mut()
        .and_then(|task| block_on(poll_once(task)))
    {
        match models {
            Ok(models) => loading.models = Some(Arc::new(models)),
            Err(error) => error!("Could not load the Igor forest: {error}"),
        }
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

fn load_models(root: &Path) -> Result<ForestModels, String> {
    let mut gpu = Models::new(Species::ALL.into_iter().map(Species::variants).sum());
    if super::birds::enabled() {
        gpu.enable_branch_perches();
    }
    let bark = rgba(textures::bark_texture());
    let mut families = std::array::from_fn(|_| Vec::new());
    for species in Species::ALL {
        let foliage = rgba(textures::canopy_texture(species));
        let (wood_color, leaf_color) = species.colors();
        let mut family = Vec::with_capacity(species.variants());
        for variant in 0..species.variants() {
            if let Some(path) = tropical_hd::model_path(species, variant) {
                let model = gpu.load(&path)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                if !gpu.point_enabled() {
                    return Err(format!("Could not prepare 60M PROC4 points for {}", path.display()));
                }
                info!("Colibri tropical model {} uses {}", model.id(), path.display());
                family.push(model);
                continue;
            }
            if let Some(scan) = packed_models::scan_for_site(species, variant) {
                family.push(scan.load(&mut gpu)?);
                continue;
            }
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
        families[species as usize] = family;
    }
    info!("Igor forest model templates are ready: {} stock, {} library", Species::ALL.into_iter().map(Species::stock_variants).sum::<usize>(), library::ASSETS.len());
    let dimensions = TreeDimensions(std::array::from_fn(|i| {
        families[i].iter().map(|model| model.dimensions()).collect()
    }));
    Ok(ForestModels {
        gpu,
        families,
        packed: None,
        dimensions: Arc::new(dimensions),
        effects: Effects::default(),
    })
}

fn load_prebuilt_models(root: &Path) -> Result<ForestModels, String> {
    let directory = packed_models::directory()?;
    info!("Loading Igor's 60M packed forest from {}", directory.display());
    let mut gpu = Models::with_prebuilt_points(
        packed_models::MODELS.len(),
        packed_models::POINTS,
        packed_models::PAGE_POINTS,
        packed_models::PAGE_BLOCKS,
    );
    if super::birds::enabled() {
        gpu.enable_branch_perches();
    }
    let mut packed = Vec::with_capacity(packed_models::MODELS.len());
    for (id, (mesh, digest)) in packed_models::MODELS.iter().enumerate() {
        if let Some(scan) = packed_models::scan_for_mesh(mesh) {
            packed.push(scan.load(&mut gpu)?);
            continue;
        }
        let cache = packed_models::verified_cache(&directory, id, digest)?;
        let path = root.join(mesh);
        let model = gpu.load_packed(&path, cache)
            .map_err(|error| format!("model {id} ({}): {error}", path.display()))?;
        packed.push(model);
    }
    let dimensions = TreeDimensions(Species::ALL.map(|species| {
        (0..species.variants()).map(|variant| {
            packed_models::model_index(species, variant)
                .map_or(TreeDimensions::UNPLACED, |id| packed[id].dimensions())
        }).collect()
    }));
    info!("Verified {} Igor cache model identities", packed.len());
    Ok(ForestModels {
        gpu,
        families: std::array::from_fn(|_| Vec::new()),
        packed: Some(packed),
        dimensions: Arc::new(dimensions),
        effects: Effects::default(),
    })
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
            .filter_map(|site| Some(Tree {
                model: models.model(site.species, site.variant)?,
                root: (inverse * (site.position - origin))
                    .as_vec3()
                    .to_array()
                    .into(),
                yaw: site.yaw,
                scale: site.scale,
            }))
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
        let rotation = (inverse * view.world_from_view.rotation().as_dquat()).normalize();
        let view_from_local = Mat4::from_rotation_translation(rotation.as_quat(), origin).inverse();
        igor_renderer::Camera {
            origin: origin.to_array().into(),
            forward: (rotation * DVec3::NEG_Z).as_vec3().to_array().into(),
            right: (rotation * DVec3::X).as_vec3().to_array().into(),
            up: (rotation * DVec3::Y).as_vec3().to_array().into(),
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
    frame.time = time.elapsed_secs();
    frame.band = settings.forest_band();
    frame.sun = sun_direction(&lights);
    frame.chunks.extend(forest.chunks());
    frame.stats = stats.clone();
}

#[derive(Default)]
struct DrawState {
    point: Option<PointRenderer>,
    point_failed: bool,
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
    cloud_field: Res<super::cloud_light::RenderCloudSunlight>,
    images: Res<bevy::render::render_asset::RenderAssets<bevy::render::texture::GpuImage>>,
) {
    if Some(view.entity()) != frame.camera {
        return;
    }
    let (camera, view, color, depth, msaa, jitter, resolution) = view.into_inner();
    let viewport = Viewport::from_viewport_and_override(camera.viewport.as_ref(), resolution);
    let size = viewport
        .as_ref()
        .map_or(view.viewport.zw(), |v| v.physical_size);
    let viewport_origin = viewport
        .as_ref()
        .map_or(view.viewport.xy(), |v| v.physical_position);
    let depth_range = viewport.as_ref().map_or([0.0, 1.0], |v| [v.depth.start, v.depth.end]);
    if size.min_element() == 0 {
        return;
    }

    let state = &mut *state;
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
    if frame.chunks.is_empty() {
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
    if !point_requested {
        *frame.stats.1.lock().unwrap() = PointSummary { mode: "Points disabled", ..Default::default() };
        *frame.stats.0.lock().unwrap() = Stats::default();
        return;
    }
    *frame.stats.1.lock().unwrap() = PointSummary { mode: "Point unavailable", ..Default::default() };
    if !models.gpu.point_enabled() {
        if !state.point_failed { error!("Igor point forest models unavailable; no mesh fallback"); }
        state.point_failed = true;
        *frame.stats.0.lock().unwrap() = Stats::default();
        return;
    }
    if !state.point_failed {
        if state.point.is_none() {
            match PointRenderer::new(gpu, &queue, &models.gpu) {
                Ok(point) => state.point=Some(point),
                Err(err) => {warn!("Igor packed forest unavailable: {err}; mesh fallback disabled");state.point_failed=true;}
            }
        }
        if let Some(point)=state.point.as_mut() {
            point.set_cloud_light(super::cloud_light::light(&cloud_field,&images));
            // Choose the reference axes independently of frustum culling.
            // The point planner applies the viewport and includes sun-space casters.
            let (&first_key,first)=frame.chunks.iter().min_by(|(_,a),(_,b)|{
                frame.eye.distance_squared(a.origin).total_cmp(&frame.eye.distance_squared(b.origin))
            }).unwrap();
            let point_view=PointView{
                camera:first.camera(&frame,view,clip,size,exposure_scale),
                eye:frame.eye.to_array(),
                clip_from_view:igor_renderer::glam::Mat4::from_cols_array_2d(&clip.to_cols_array_2d()),
                viewport_origin:viewport_origin.to_array(),
            };
            let mut regions=vec![PointRegion{region:&first.region,anchor:first.origin.to_array(),rotation:first.rotation.to_array()}];
            for (chunk_key,chunk) in &frame.chunks{
                if *chunk_key==first_key{continue;}
                regions.push(PointRegion{region:&chunk.region,anchor:chunk.origin.to_array(),rotation:chunk.rotation.to_array()});
            }
            let recorder=ctx.diagnostic_recorder();
            let diagnostics=recorder.as_deref();
            match point.prepare(gpu,&queue,ctx.command_encoder(),key,&regions,point_view,frame.time,|encoder,name,commands|{
                let timer=diagnostics.time_span(encoder,name);
                commands(encoder);
                timer.end(encoder);
            }) {
                Ok(stats)=>{
                    *frame.stats.0.lock().unwrap()=stats;
                    let mut summary=PointSummary { mode: if native_view(){if point.procedural_mode()==4{"Igor native PROC4"}else{"Igor native PROC0"}}else if point.procedural_mode()==4 { "PROC4" } else { "Packed PROC0" }, work:point.work(), ..Default::default() };
                    for species in Species::ALL {
                        for variant in 0..species.variants() {
                            let Some(model)=models.model(species,variant) else{continue;};
                            let n=point.submitted_models()[model.id()];
                            if library::asset(species,variant).is_some() { summary.library+=n; summary.library_models+=usize::from(n>0); }
                            else { summary.stock+=n; summary.stock_models+=usize::from(n>0); }
                        }
                    }
                    *frame.stats.1.lock().unwrap()=summary;
                    let recorder=ctx.diagnostic_recorder();
                    let diagnostics=recorder.as_deref();
                    let offset=viewport_origin.as_vec2().to_array();
                    if !native_view()&&point.prepare_shadow_receiver(gpu,&queue,key,depth.texture(),offset,depth_range){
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
    *frame.stats.0.lock().unwrap() = Stats::default();
}
