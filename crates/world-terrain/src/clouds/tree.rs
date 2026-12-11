//! Planetary integration of the Colibri Cloud Tree renderer.
//!
//! Enabled with `IGOR_CLOUD_TREE=1`. The renderer in `igor_renderer` owns
//! cloud generation, lighting, LOD, caching and the volumetric interior; this
//! module only supplies planetary placement ([`population`]), weather, wind,
//! the sun and the camera, and draws the result after the main pass. The
//! previous volumetric and legacy cloud renderers remain available through
//! F6.
//!
//! Runtime configuration (environment variables):
//!
//! | Variable | Default | Meaning |
//! | --- | --- | --- |
//! | `IGOR_CLOUD_TREE` | off | `1` enables the Cloud Tree population |
//! | `IGOR_CLOUD_SEED` | `1` | weather and population seed |
//! | `IGOR_CLOUD_COVERAGE` | `0` | coverage bias, about -0.5 (clear) to 0.5 (overcast) |
//! | `IGOR_CLOUD_WIND` | `9` | wind speed of the lowest layer, m/s |
//! | `IGOR_CLOUD_WIND_HEADING` | `65` | heading clouds move toward at the first camera position, degrees from north |
//! | `IGOR_CLOUD_WIND_SHEAR` | `0.18` | relative speed increase per km of altitude |
//! | `IGOR_CLOUD_WIND_VEER` | `9` | clockwise heading change per km, degrees |
//! | `IGOR_CLOUD_TIME` | `0` | weather time offset in seconds |
//! | `IGOR_CLOUD_TIME_SCALE` | `1` | weather time multiplier (wind and life cycles) |
//! | `IGOR_CLOUD_BUDGET` | `4000` | most instances handed to the renderer |
//! | `IGOR_CLOUD_STATS` | off | `1` logs population and renderer statistics every 2 s |
//! | `IGOR_CLOUD_TARGET_PIXELS` | `3` | target projected surface cell size in pixels |
//! | `IGOR_CLOUD_POINT_BUDGET` | `2400000` | drawn points above which every cloud coarsens (0 disables) |
//! | `IGOR_CLOUD_GPU_MIB` | `320` | GPU point pool budget |
//! | `IGOR_CLOUD_CPU_MIB` | `768` | CPU brick cache budget |
//! | `IGOR_CLOUD_SET` | none | overrides the selected half-resolution hierarchical surface with multiple scattering (see `CloudSettings::apply_overrides`) |
//!
//! Cloud Tree defaults to the single-pixel surface with hierarchical
//! self-shadowing, multiple scattering, half-resolution rendering, and
//! a translucent surface band. Overrides include `material=cone`,
//! `resolution=full`, `multiscatter=0`, and `transition=0`.

mod population;
mod sunlight;

pub(super) use sunlight::insert_resource as insert_sunlight;

use std::sync::{Arc, Mutex};

use bevy::{
    camera::Exposure,
    core_pipeline::{schedule::Core3d, Core3dSystems},
    math::DVec3,
    prelude::*,
    render::{
        renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
        sync_world::RenderEntity,
        view::{ExtractedView, ViewDepthStencilTexture, ViewTarget},
        Extract, ExtractSchedule, RenderApp,
    },
};
use igor_renderer::cloud_tree::{CloudFarField, CloudField, CloudInstance, CloudRenderer, CloudSettings, CloudStats, CloudView, HostDepth, PlanetContext};
use world_core::{
    planet::RADIUS,
    runtime::{CameraMotion, GridCell, ReferenceFrames, WorldCamera},
};

use super::{CloudMode, CloudVisibility};
use population::{far::FarMap, Eye, GroundFn, Population, PopulationStats, WindConfig};

/// Bevy and the renderer use different `glam` versions.
fn g3(v: Vec3) -> igor_renderer::glam::Vec3 {
    igor_renderer::glam::Vec3::from_array(v.to_array())
}

/// Whether `IGOR_CLOUD_TREE=1` selects the Cloud Tree population.
pub(super) fn enabled() -> bool {
    std::env::var("IGOR_CLOUD_TREE").as_deref() == Ok("1")
}

fn env<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// Runtime configuration read from the environment at startup.
#[derive(Resource, Clone, Copy, Debug)]
struct TreeConfig {
    seed: u64,
    coverage: f64,
    wind: WindConfig,
    time_offset: f64,
    time_scale: f64,
    budget: usize,
    stats: bool,
    /// Distant clouds as a continuous far field (`IGOR_CLOUD_FAR=0`
    /// returns to instances only, with the orbital stand-in tier).
    far: bool,
}

impl TreeConfig {
    fn from_env() -> Self {
        Self {
            seed: env("IGOR_CLOUD_SEED", 1),
            coverage: env("IGOR_CLOUD_COVERAGE", 0.0),
            wind: WindConfig {
                speed: env("IGOR_CLOUD_WIND", 9.0),
                heading: env("IGOR_CLOUD_WIND_HEADING", 65.0),
                shear_per_km: env("IGOR_CLOUD_WIND_SHEAR", 0.18),
                veer_per_km: env("IGOR_CLOUD_WIND_VEER", 9.0),
            },
            time_offset: env("IGOR_CLOUD_TIME", 0.0),
            time_scale: env("IGOR_CLOUD_TIME_SCALE", 1.0),
            budget: env("IGOR_CLOUD_BUDGET", 4000),
            stats: std::env::var("IGOR_CLOUD_STATS").as_deref() == Ok("1"),
            far: env::<u8>("IGOR_CLOUD_FAR", 1) != 0,
        }
    }
}

/// Latest measurements, shared by the main and render worlds.
#[derive(Clone, Copy, Debug, Default)]
pub struct CloudTreeReport {
    /// Instances handed to the renderer this frame.
    pub instances: usize,
    /// Population statistics of the last update.
    pub population: PopulationReport,
    /// Renderer statistics of the last drawn frame.
    pub renderer: CloudStats,
    /// Shared cloud sunlight field of the last baked frame.
    pub sunlight: Option<igor_renderer::cloud_tree::SunlightStats>,
    /// Instances in range of the camera that shade the ground, inside or
    /// outside the view (the sunlight field's casters).
    pub casters: usize,
    /// CPU time of placing those casters in milliseconds.
    pub caster_ms: f32,
}

/// Public copy of the population counters.
#[derive(Clone, Copy, Debug, Default)]
pub struct PopulationReport {
    /// Cells tested after frustum and horizon culling.
    pub cells_visited: usize,
    /// Visited cells that hold a cluster.
    pub cells_occupied: usize,
    /// Cells in the cache.
    pub cells_cached: usize,
    /// Instances per tier (scraps, cumulus, masses, clusters, belts, bands,
    /// veils, cirrus, orbital).
    pub per_tier: [usize; population::TIERS.len()],
    /// Translucent veils joining neighbouring members (included above).
    pub bridges: usize,
    /// Instances dropped by the budget.
    pub budget_dropped: usize,
    /// CPU time of the population update in milliseconds.
    pub cpu_ms: f32,
    /// Smallest vertical clearance above the terrain ceiling in any submitted footprint.
    pub min_ground_clearance: Option<f64>,
    /// Lowest and highest cumulus bases over terrain with less than 100 m of relief.
    pub flat_cumulus_agl: Option<[f64; 2]>,
    /// CPU time of the latest far-field bake (on a worker thread), if a far
    /// field is in use.
    pub far_build_ms: Option<f32>,
    /// Weather seconds since that bake.
    pub far_age_s: f64,
}

impl From<PopulationStats> for PopulationReport {
    fn from(s: PopulationStats) -> Self {
        Self {
            cells_visited: s.cells_visited,
            cells_occupied: s.cells_occupied,
            cells_cached: s.cells_cached,
            per_tier: s.per_tier,
            bridges: s.bridges,
            budget_dropped: s.budget_dropped,
            cpu_ms: s.cpu_ms,
            min_ground_clearance: s.min_ground_clearance,
            flat_cumulus_agl: s.flat_cumulus_agl,
            far_build_ms: None,
            far_age_s: 0.0,
        }
    }
}

/// Shared handle to the latest [`CloudTreeReport`] (diagnostics and tests).
#[derive(Resource, Clone, Default)]
pub struct CloudTreeDiagnostics(pub Arc<Mutex<CloudTreeReport>>);

/// Main-world population state and this frame's instances.
#[derive(Resource)]
struct TreePopulation {
    population: Population,
    prototypes: Arc<Vec<Arc<CloudField>>>,
    instances: Vec<CloudInstance>,
    /// Every instance in range, for the sunlight field.
    casters: Vec<CloudInstance>,
    last_log: f64,
    terrain_revision: Option<u64>,
    /// Latest far field and its orientation this frame.
    far: Option<Arc<FarMap>>,
    far_orientation: igor_renderer::glam::Quat,
}

pub(super) fn install(app: &mut App) {
    let config = TreeConfig::from_env();
    let mut population = Population::new(config.seed, config.coverage, config.wind, config.budget);
    population.far_field = config.far;
    population.far_extinction = f64::from(settings().extinction);
    let prototypes = Arc::clone(population.prototypes());
    info!(
        "Cloud Tree: {} prototypes, seed {}, coverage bias {:+.2}, wind {:.1} m/s toward {:.0} deg (F6 cycles renderers)",
        prototypes.len(),
        config.seed,
        config.coverage,
        config.wind.speed,
        config.wind.heading
    );
    let diagnostics = CloudTreeDiagnostics::default();
    app.insert_resource(config)
        .insert_resource(diagnostics.clone())
        .insert_resource(TreePopulation { population, prototypes, instances: Vec::new(), casters: Vec::new(), last_log: 0.0, terrain_revision: None, far: None, far_orientation: igor_renderer::glam::Quat::IDENTITY })
        .add_systems(PostUpdate, populate.after(CameraMotion));
    sunlight::install(app);
    if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
        render_app
            .insert_resource(diagnostics)
            .init_resource::<TreeFrame>()
            .add_systems(ExtractSchedule, extract)
            .add_systems(Core3d, draw.after(Core3dSystems::MainPass).before(Core3dSystems::PostProcess));
    }
}

fn weather_time(config: &TreeConfig, time: &Time) -> f64 {
    config.time_offset + time.elapsed_secs_f64() * config.time_scale
}

fn populate(
    config: Res<TreeConfig>,
    mode: Res<CloudMode>,
    time: Res<Time>,
    heights: Option<Res<world_core::SurfaceHeights>>,
    frames: ReferenceFrames,
    cameras: Query<(Entity, &GridCell, &Transform, &Projection, Option<&Camera>), With<WorldCamera>>,
    diagnostics: Res<CloudTreeDiagnostics>,
    mut state: ResMut<TreePopulation>,
) {
    state.instances.clear();
    state.casters.clear();
    state.far = None;
    if *mode != CloudMode::Tree {
        diagnostics.0.lock().expect("cloud diagnostics").instances = 0;
        return;
    }
    let Ok((entity, cell, transform, Projection::Perspective(projection), camera)) = cameras.single() else {
        return;
    };
    let Some(grid) = frames.parent_frame(entity) else {
        return;
    };
    let size = camera.and_then(Camera::physical_viewport_size).unwrap_or(UVec2::new(1920, 1080)).as_dvec2();
    let tan_y = (f64::from(projection.fov) * 0.5).tan();
    let aspect = size.x / size.y.max(1.0);
    let rotation = transform.rotation.as_dquat();
    let eye = Eye {
        position: grid.grid_position_double(cell, transform),
        right: rotation * DVec3::X,
        up: rotation * DVec3::Y,
        forward: rotation * DVec3::NEG_Z,
        tan: [tan_y * aspect, tan_y],
        focal: size.y * 0.5 / tan_y,
    };
    let t = weather_time(&config, &time);
    let sample = |dir: DVec3, angle: f64| {
        let water = world_core::planet::WATER_SURFACE_ELEVATION;
        heights.as_ref().map_or((water, water), |h| {
            (h.sample(dir).unwrap_or(water), h.elevation_ceiling(dir, angle).unwrap_or(water))
        })
    };
    let state = &mut *state;
    let revision = heights.as_ref().map(|h| h.construction_revision());
    if revision != state.terrain_revision || heights.as_ref().is_some_and(|h| h.is_changed()) {
        state.population.invalidate_terrain();
        state.terrain_revision = revision;
    }
    state.instances = state.population.update(&eye, t, &sample);
    let mut caster_ms = 0.0;
    if sunlight::enabled() {
        (state.casters, caster_ms) = state.population.casters(&eye, t, &sample);
    }
    let water = world_core::planet::WATER_SURFACE_ELEVATION;
    let terrain = heights.as_deref().cloned();
    let ground: GroundFn = Arc::new(move |dir| terrain.as_ref().and_then(|h| h.sample(dir)).unwrap_or(water).max(water));
    state.far = state.population.far_map(eye.position, t, &ground);
    let mut report = PopulationReport::from(state.population.stats);
    if let Some(map) = &state.far {
        let q = state.population.far_orientation(map, t);
        state.far_orientation = igor_renderer::glam::DQuat::from_array(q.to_array()).as_quat();
        report.far_build_ms = Some(map.build_ms);
        report.far_age_s = t - map.time;
    }
    let renderer = {
        let mut shared = diagnostics.0.lock().expect("cloud diagnostics");
        shared.instances = state.instances.len();
        shared.population = report;
        shared.casters = state.casters.len();
        shared.caster_ms = caster_ms;
        *shared
    };
    let now = time.elapsed_secs_f64();
    if config.stats && now - state.last_log >= 2.0 {
        state.last_log = now;
        log_report(eye.position.length() - RADIUS, state.instances.len(), &report, &renderer.renderer);
        info!("Cloud sunlight: {}", sunlight::describe(renderer.sunlight, renderer.casters, renderer.caster_ms));
    }
}

fn log_report(altitude: f64, instances: usize, p: &PopulationReport, r: &CloudStats) {
    let clearance = p.min_ground_clearance.map_or("n/a".to_owned(), |meters| format!("{meters:.0} m"));
    let gpu = r.gpu.map_or("n/a".to_owned(), |g| {
        format!(
            "{:.2} ms span (shade {:.2}, core raster {:.2}, core light {:.2}, core {:.2}, translucent {:.2}, volume {:.2}, composite {:.2}, far {:.2} at 1/{})",
            g.span_ms, g.shade_ms, g.raster_ms, g.light_ms, g.opaque_ms, g.translucent_ms, g.volume_ms, g.composite_ms, g.far_ms, r.far_scale.unwrap_or(0)
        )
    });
    info!(
        "Cloud Tree @ {:.1} km: {} submitted ({}; {} over budget), {} visible, {} drawn, {} below horizon; points {} opaque + {} translucent, {} resident; GPU {}; CPU population {:.2} ms, prepare {:.2} ms; cells {} visited / {} occupied / {} cached; GPU memory {:.0} MiB; prototypes {}/{}; terrain clearance {}; {} bridges; far field {}",
        altitude / 1000.0,
        instances,
        population::TIERS.iter().zip(p.per_tier).map(|(t, n)| format!("{} {n}", t.name)).collect::<Vec<_>>().join(", "),
        p.budget_dropped,
        r.instances_visible,
        r.instances_drawn,
        r.instances_horizon_culled,
        r.points_opaque,
        r.points_translucent,
        r.points_resident,
        gpu,
        p.cpu_ms,
        r.cpu_prepare_ms,
        p.cells_visited,
        p.cells_occupied,
        p.cells_cached,
        r.gpu_memory_bytes as f64 / (1024.0 * 1024.0),
        r.prototypes_ready,
        r.prototypes,
        clearance,
        p.bridges,
        p.far_build_ms.map_or("off".to_owned(), |ms| format!("baked in {ms:.0} ms, {:.0} s old", p.far_age_s)),
    );
}

/// Render-world copy of this frame's inputs.
#[derive(Resource, Default)]
struct TreeFrame {
    camera: Option<Entity>,
    eye: DVec3,
    sun: Vec3,
    sunlight: Vec3,
    dt: f32,
    prototypes: Option<Arc<Vec<Arc<CloudField>>>>,
    instances: Vec<CloudInstance>,
    far: Option<Arc<CloudFarField>>,
    far_orientation: igor_renderer::glam::Quat,
}

fn extract(
    mut frame: ResMut<TreeFrame>,
    mode: Extract<Res<CloudMode>>,
    state: Extract<Res<TreePopulation>>,
    visibility: Extract<Query<&Visibility, With<CloudVisibility>>>,
    cameras: Extract<Query<(Entity, RenderEntity, &GridCell, &Transform, &Exposure), With<WorldCamera>>>,
    frames: Extract<ReferenceFrames>,
    sun: Extract<Query<(&DirectionalLight, &Transform), With<crate::celestial::PrimarySun>>>,
    time: Extract<Res<Time>>,
) {
    frame.camera = None;
    frame.instances.clear();
    frame.far = None;
    let shown = visibility.single().is_ok_and(|v| *v != Visibility::Hidden);
    if **mode != CloudMode::Tree || !shown {
        return;
    }
    let (Ok((entity, render_entity, cell, transform, exposure)), Ok((light, sun))) = (cameras.single(), sun.single()) else {
        return;
    };
    let Some(grid) = frames.parent_frame(entity) else {
        return;
    };
    frame.camera = Some(render_entity);
    frame.eye = grid.grid_position_double(cell, transform);
    frame.sun = sun.back().as_vec3();
    frame.sunlight = light.color.to_linear().to_vec3() * light.illuminance * exposure.exposure();
    frame.dt = time.delta_secs();
    if frame.prototypes.as_ref().is_none_or(|p| !Arc::ptr_eq(p, &state.prototypes)) {
        frame.prototypes = Some(Arc::clone(&state.prototypes));
    }
    frame.instances.extend_from_slice(&state.instances);
    frame.far = state.far.as_ref().map(|m| Arc::clone(&m.field));
    frame.far_orientation = state.far_orientation;
}

/// Render-world renderer state.
#[derive(Default)]
struct TreeRender {
    renderer: Option<CloudRenderer>,
    prototypes: Option<Arc<Vec<Arc<CloudField>>>>,
    far: Option<Arc<CloudFarField>>,
    submitted: bool,
}

/// Renderer configuration used unless `IGOR_CLOUD_SET` overrides it.
const SELECTED_RENDERER: &str = "config=S,material=hierarchical,resolution=half,multiscatter=1";

fn settings() -> CloudSettings {
    let mut settings = CloudSettings {
        // Hierarchy node counts are diagnostics only and cost CPU per cloud.
        node_stats: false,
        gpu_budget_mib: env("IGOR_CLOUD_GPU_MIB", 320),
        cpu_budget_mib: env("IGOR_CLOUD_CPU_MIB", 768),
        target_pixels: env("IGOR_CLOUD_TARGET_PIXELS", 3.0),
        point_budget: env("IGOR_CLOUD_POINT_BUDGET", 2_400_000),
        ..CloudSettings::default()
    };
    settings.apply_overrides(SELECTED_RENDERER).expect("valid renderer selection");
    if let Ok(spec) = std::env::var("IGOR_CLOUD_SET") {
        if let Err(e) = settings.apply_overrides(&spec) {
            warn!("IGOR_CLOUD_SET: {e}");
        }
    }
    settings
}

fn draw(
    view: ViewQuery<(&ExtractedView, &ViewTarget, &ViewDepthStencilTexture, &Msaa)>,
    frame: Res<TreeFrame>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    diagnostics: Res<CloudTreeDiagnostics>,
    mut ctx: RenderContext,
    mut state: Local<TreeRender>,
) {
    if frame.camera != Some(view.entity()) {
        return;
    }
    let Some(prototypes) = &frame.prototypes else { return };
    let (view, target, depth, msaa) = view.into_inner();
    let size = view.viewport.zw();
    if size.min_element() == 0 {
        return;
    }
    let gpu = device.wgpu_device();
    let state = &mut *state;
    let renderer = state.renderer.get_or_insert_with(|| CloudRenderer::new(gpu, &queue, settings()));
    if state.submitted {
        // The previous frame's encoder has been submitted by now.
        renderer.after_submit();
    }
    if state.prototypes.as_ref().is_none_or(|p| !Arc::ptr_eq(p, prototypes)) {
        renderer.set_fields(gpu, prototypes, &[]);
        state.prototypes = Some(Arc::clone(prototypes));
    }
    renderer.set_instances(&frame.instances);
    let same_far = match (&state.far, &frame.far) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    };
    if !same_far {
        renderer.set_far_field(frame.far.clone());
        state.far = frame.far.clone();
    }
    renderer.set_far_orientation(frame.far_orientation);
    let rotation = view.world_from_view.rotation();
    let sunlight = frame.sunlight;
    let level = sunlight.max_element();
    let planet = PlanetContext::earthlike([0.0; 3], RADIUS, g3(Vec3::new(0.17, 0.21, 0.27) * level));
    let cloud_view = CloudView {
        eye: frame.eye.to_array(),
        right: g3(rotation * Vec3::X),
        up: g3(rotation * Vec3::Y),
        forward: g3(rotation * Vec3::NEG_Z),
        clip_from_view: igor_renderer::glam::Mat4::from_cols_array(&view.clip_from_view.to_cols_array()),
        size: size.to_array(),
        sun_direction: g3(frame.sun),
        sun_radiance: g3(sunlight),
        sky_radiance: g3(Vec3::new(0.11, 0.155, 0.25) * level),
        ground_radiance: g3(Vec3::new(0.075, 0.072, 0.062) * level),
        exposure: 1.0,
        tonemap: false,
        dt: frame.dt,
        planet: Some(planet),
    };
    let stats = renderer.prepare(gpu, &queue, &cloud_view);
    let key = igor_renderer::PipelineKey { color: target.main_texture_format(), depth: depth.texture().format(), samples: 1 };
    let host = HostDepth::Sample { view: &depth.attachment.texture.default_view, multisampled: msaa.samples() > 1 };
    renderer.render_with(gpu, ctx.command_encoder(), key, size.to_array(), target.main_texture_view(), host);
    state.submitted = true;
    diagnostics.0.lock().expect("cloud diagnostics").renderer = stats;
}
