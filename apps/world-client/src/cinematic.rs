mod route;
#[cfg(test)]
mod validation;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use bevy::{
    camera::RenderTarget,
    prelude::*,
    render::{
        Render, RenderApp, RenderSystems,
        render_resource::{PipelineCache, TextureFormat},
        view::screenshot::{Screenshot, save_to_disk},
    },
    tasks::{AsyncComputeTaskPool, Task, block_on, poll_once},
    window::{
        CursorGrabMode, CursorOptions, MonitorSelection, PresentMode, PrimaryWindow, WindowMode,
    },
};
use world_core::{
    SurfaceHeights,
    canopy::ForestCanopy,
    planet::{ExplorerSpawn, RADIUS},
    runtime::{
        Explorer, GameplayOverlay, GridCell, PlanetRoot, PresentationView, ReferenceFrame,
        WorldCamera, WorldMovement,
    },
};
use world_terrain::{PresentationSun, TerrainResidency};
use world_vegetation::{ForestRenderStats, PresentationForest};

use route::{CHAPTERS, Coast, END, Pose, Route};

pub(crate) fn enabled() -> bool {
    std::env::var("IGOR_CINEMATIC").as_deref() == Ok("1")
}

pub(crate) fn install(app: &mut App, saved_spawn: Option<ExplorerSpawn>) {
    let fps = std::env::var("IGOR_CINEMATIC_FPS")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| (10..=240).contains(value))
        .unwrap_or(40);
    let output = std::env::var_os("IGOR_CINEMATIC_CAPTURE_DIR").map(PathBuf::from);
    if let Some(path) = &output {
        if let Err(error) = std::fs::create_dir_all(path) {
            warn!("Cinematic capture directory {}: {error}", path.display());
        }
    }
    install_director(app, fps, output);
    app.world_mut().resource_mut::<Director>().saved_spawn = saved_spawn;
}

fn install_director(app: &mut App, fps: u32, output: Option<PathBuf>) {
    let pipelines = Pipelines::default();
    if let Some(render) = app.get_sub_app_mut(RenderApp) {
        render
            .insert_resource(pipelines.clone())
            .add_systems(Render, check_pipelines.in_set(RenderSystems::Cleanup));
    }
    app.insert_resource(pipelines)
        .insert_resource(Director::new(output))
        .insert_resource(FrameLimit::new(fps))
        .init_resource::<PresentationView>()
        .init_resource::<PresentationSun>()
        .add_systems(First, pace.before(bevy::time::TimeSystems))
        .add_systems(Update, (update, plan).chain().before(WorldMovement))
        .add_systems(
            PostUpdate,
            hide_overlays.before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate),
        );
}

#[derive(Resource, Clone, Default)]
struct Pipelines(Arc<AtomicBool>);

fn check_pipelines(cache: Res<PipelineCache>, readiness: Res<Pipelines>) {
    readiness.0.store(
        cache.waiting_pipelines().next().is_none(),
        Ordering::Relaxed,
    );
}

#[derive(Resource)]
struct FrameLimit {
    period: Duration,
    deadline: Option<Instant>,
}

impl FrameLimit {
    fn new(fps: u32) -> Self {
        Self {
            period: Duration::from_secs_f64(1.0 / f64::from(fps)),
            deadline: None,
        }
    }
}

fn pace(view: Res<PresentationView>, mut limit: ResMut<FrameLimit>) {
    if !view.active {
        limit.deadline = None;
        return;
    }
    let now = Instant::now();
    if let Some(deadline) = limit.deadline {
        if let Some(wait) = deadline.checked_duration_since(now) {
            std::thread::sleep(wait);
        }
        let next = deadline + limit.period;
        limit.deadline = Some(if now >= next {
            now + limit.period
        } else {
            next
        });
    } else {
        limit.deadline = Some(now + limit.period);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    WarmForest,
    WarmCoast,
    WarmOrbit,
    Ready,
    Playing,
    Hold,
    Failed,
}

struct ExplorerView {
    entity: Entity,
    transform: Transform,
    cell: Option<GridCell>,
    visibility: Visibility,
}

#[derive(Resource)]
struct Director {
    coast: Coast,
    route: Route,
    saved_spawn: Option<ExplorerSpawn>,
    prepared: bool,
    ground_ready: bool,
    survey: Option<Task<Result<Route, String>>>,
    route_error: Option<String>,
    stage: Stage,
    queued: bool,
    enter_on_launch: bool,
    stable_frames: u32,
    stage_started: Instant,
    last_warm_report: Instant,
    route_prepared_at: Option<Instant>,
    warm_visible: bool,
    elapsed: f64,
    chapter: usize,
    frame_times: Vec<f64>,
    last_frame: Option<Instant>,
    capture: Option<PathBuf>,
    cue: usize,
    gameplay: Option<GameplayView>,
    walker: world_player::PresentationWalker,
    ui: HashMap<Entity, Display>,
    world_overlays: HashMap<Entity, Visibility>,
}

struct GameplayView {
    camera: Entity,
    pose: (WorldCamera, GridCell, Transform, Projection, RenderTarget),
    explorer: Option<ExplorerView>,
    window: Option<(Entity, WindowMode, PresentMode, CursorOptions)>,
    warm_target: Option<RenderTarget>,
}

impl Director {
    fn new(capture: Option<PathBuf>) -> Self {
        let coast = Coast::palm_coast();
        Self {
            route: Route::preview(coast),
            coast,
            saved_spawn: None,
            prepared: false,
            ground_ready: false,
            survey: None,
            route_error: None,
            stage: Stage::WarmForest,
            queued: false,
            enter_on_launch: true,
            stable_frames: 0,
            stage_started: Instant::now(),
            last_warm_report: Instant::now(),
            route_prepared_at: None,
            warm_visible: false,
            elapsed: 0.0,
            chapter: 0,
            frame_times: Vec::with_capacity(1500),
            last_frame: None,
            capture,
            cue: 0,
            gameplay: None,
            walker: world_player::PresentationWalker::default(),
            ui: HashMap::new(),
            world_overlays: HashMap::new(),
        }
    }

    fn set_stage(&mut self, stage: Stage) {
        self.stage = stage;
        self.stable_frames = 0;
        self.stage_started = Instant::now();
        self.last_warm_report = self.stage_started;
    }

    fn stable(&mut self, ready: bool, frames: u32) -> bool {
        self.stable_frames = if ready { self.stable_frames + 1 } else { 0 };
        self.stable_frames >= frames
    }

    fn restart(&mut self) {
        self.elapsed = 0.0;
        self.chapter = 0;
        self.frame_times.clear();
        self.last_frame = None;
        self.cue = 0;
        self.queued = false;
        self.set_stage(Stage::Playing);
        info!("Cinematic started. F10 restarts, Escape restores gameplay.");
    }

    fn report_frame(&mut self) {
        let now = Instant::now();
        if let Some(last) = self.last_frame.replace(now) {
            self.frame_times
                .push(now.duration_since(last).as_secs_f64() * 1000.0);
        }
        if self.elapsed >= CHAPTERS[self.chapter + 1].0 && !self.frame_times.is_empty() {
            self.frame_times.sort_unstable_by(f64::total_cmp);
            let n = self.frame_times.len();
            info!(
                "Cinematic {} pacing, {} frames, CPU frame interval p50 {:.2} ms p95 {:.2} ms max {:.2} ms",
                CHAPTERS[self.chapter].1,
                n,
                self.frame_times[n / 2],
                self.frame_times[(n - 1) * 95 / 100],
                self.frame_times[n - 1],
            );
            self.frame_times.clear();
            self.chapter += 1;
        }
    }
}

fn plan(mut director: ResMut<Director>, forest: PresentationForest, heights: Res<SurfaceHeights>) {
    if director.gameplay.is_none()
        || director.stage != Stage::WarmForest
        || director.route_error.is_some()
    {
        return;
    }
    if director.prepared {
        director.ground_ready = forest.ground_ready(director.route.sample(76.0).eye);
        return;
    }
    if let Some(task) = &mut director.survey {
        if let Some(result) = block_on(poll_once(task)) {
            director.survey = None;
            match result {
                Ok(route) => {
                    director.route = route;
                    director.prepared = true;
                    director.route_prepared_at = Some(Instant::now());
                    director.stage_started = Instant::now();
                    info!("Cinematic route survey complete; warming selected coastal walking location");
                }
                Err(error) => {
                    error!("Cinematic route could not be cleared: {error}");
                    director.route_error = Some(error);
                }
            }
        }
        return;
    }
    let Some(trees) = forest.clearance(director.coast.forest_center(), 620.0) else {
        return;
    };
    info!("Cinematic surveying route with {} tree clearance bounds", trees.len());
    let mut route = director.route.clone();
    let heights = heights.clone();
    director.survey = Some(AsyncComputeTaskPool::get().spawn(async move {
        route.make_safe(&heights, &trees)?;
        Ok(route)
    }));
}

fn update(world: &mut World) {
    let (start, exit) = {
        let keys = world.resource::<ButtonInput<KeyCode>>();
        (
            keys.just_pressed(KeyCode::F10),
            keys.just_pressed(KeyCode::Escape),
        )
    };
    world.resource_scope(|world, mut director: Mut<Director>| {
        if exit && director.gameplay.is_some() {
            world
                .resource_mut::<ButtonInput<KeyCode>>()
                .clear_just_pressed(KeyCode::Escape);
            leave(world, &mut director);
            return;
        }
        if director.gameplay.is_none() {
            if !(director.enter_on_launch || start) || !enter(world, &mut director) {
                return;
            }
        }
        if start {
            if matches!(director.stage, Stage::Ready | Stage::Playing | Stage::Hold) {
                director.restart();
            } else {
                director.queued = true;
            }
        }

        let terrain = world.resource::<TerrainResidency>();
        let gpu = world.resource::<Pipelines>().0.load(Ordering::Relaxed);
        let mesh_ready = terrain.tiles >= 24 && terrain.pending == 0;
        let forest_ready = world
            .resource::<ForestRenderStats>()
            .levels()
            .into_iter()
            .any(|count| count > 0);
        let canopy_ready = world
            .get_resource::<ForestCanopy>()
            .is_some_and(|canopy| canopy.layout.fade.w >= 1.0);

        // Warm-up used to leave a black window indefinitely if a coastal
        // site had no resident plant patch or route/pipeline readiness stalled.
        if matches!(director.stage, Stage::WarmForest | Stage::WarmCoast | Stage::WarmOrbit) {
            let age = director.stage_started.elapsed();
            if !director.warm_visible && age >= Duration::from_secs(8) {
                reveal_window(world, &director);
                director.warm_visible = true;
            }
            if director.last_warm_report.elapsed() >= Duration::from_secs(5) {
                info!("Cinematic warm-up {:?}: route={} survey={} terrain={} gpu={} forest={} ground={} canopy={}",
                    director.stage, director.prepared, director.survey.is_some(), mesh_ready, gpu,
                    forest_ready, director.ground_ready, canopy_ready);
                director.last_warm_report = Instant::now();
            }
            if age >= Duration::from_secs(90) {
                error!("Cinematic warm-up timed out in {:?}; route={} terrain={} gpu={} forest={} ground={} canopy={}. Escape restores gameplay.",
                    director.stage, director.prepared, mesh_ready, gpu, forest_ready, director.ground_ready, canopy_ready);
                director.set_stage(Stage::Failed);
                reveal_window(world, &director);
                return;
            }
        }
        let walking = director.stage == Stage::Playing && director.route.is_walking(director.elapsed);
        let mut pose = match director.stage {
            Stage::WarmForest => {
                if director.route_error.is_some() {
                    director.set_stage(Stage::Failed);
                    reveal_window(world, &director);
                    return;
                }
                // An open beach may legitimately have no nearby plants.
                // Give ground cover time to stream, but never block on a
                // nonempty patch forever. Keep mesh/GPU/route gates strict.
                let cover_wait_done = director.route_prepared_at.is_some_and(|at| at.elapsed() >= Duration::from_secs(15));
                let ready = director.prepared && mesh_ready && gpu && forest_ready
                    && (director.ground_ready || cover_wait_done);
                if director.stable(ready, 16) {
                    if !director.ground_ready {
                        warn!("Cinematic coastal walking site has no ready plant patch after warm-up; continuing with resident terrain and forest");
                    }
                    director.set_stage(Stage::WarmCoast);
                    info!("Cinematic forest and nearby terrain ready");
                }
                director.route.sample(76.0)
            }
            Stage::WarmCoast => {
                if director.stable(mesh_ready && gpu, 24) {
                    director.set_stage(Stage::WarmOrbit);
                    reveal_window(world, &director);
                    director.route.sample(0.0)
                } else {
                    director.route.sample(114.0)
                }
            }
            Stage::WarmOrbit => {
                if director.stable(mesh_ready && gpu && canopy_ready, 24) {
                    director.set_stage(Stage::Ready);
                    info!("Cinematic ready. Press F10 to begin.");
                    if director.queued {
                        director.restart();
                    }
                }
                director.route.sample(0.0)
            }
            Stage::Ready => director.route.sample(0.0),
            Stage::Playing => {
                let pose = director.route.sample(director.elapsed);
                capture(world, &mut director);
                director.report_frame();
                if director.elapsed >= END {
                    director.set_stage(Stage::Hold);
                    info!("Cinematic complete at {END:.0}s. Holding the final composition.");
                } else {
                    director.elapsed = (director.elapsed
                        + world.resource::<Time<Real>>().delta_secs_f64())
                    .min(END);
                }
                pose
            }
            Stage::Hold => return,
            Stage::Failed => return,
        };
        let walking = if walking {
            if let Some((eye, rotation)) = director.walker.follow(world, pose.eye, pose.rotation) {
                pose.eye = eye;
                pose.rotation = rotation;
                true
            } else {
                director.walker.restore(world);
                false
            }
        } else {
            director.walker.restore(world);
            false
        };
        let mut view = world.resource_mut::<PresentationView>();
        view.terrain_eyes = director.route.preload();
        view.vegetation_eye =
            ((pose.eye.length() - RADIUS) > 160.0).then(|| director.route.forest_eye());
        apply_pose(world, director.gameplay.as_ref().unwrap(), pose, walking);
    });
}

fn enter(world: &mut World, director: &mut Director) -> bool {
    let Ok((camera, mode, cell, transform, projection, target)) = world
        .query::<(
            Entity,
            &WorldCamera,
            &GridCell,
            &Transform,
            &Projection,
            &RenderTarget,
        )>()
        .single(world)
    else {
        return false;
    };
    let pose = (*mode, *cell, *transform, projection.clone(), target.clone());
    // Resolve the authored bookmark before the director moves either camera or explorer.
    if let Some(spawn) = director.saved_spawn {
        let heights = world.resource::<SurfaceHeights>();
        match Coast::near_spawn(spawn, heights) {
            Ok(coast) => {
                director.coast = coast;
                director.route = Route::preview(coast);
                director.saved_spawn = None;
                director.prepared = false;
                director.ground_ready = false;
                director.route_error = None;
                director.survey = None;
            }
            Err(error) => {
                error!("Cinematic saved-spawn route: {error}. F10 retries; no Palm Coast fallback.");
                director.enter_on_launch = false;
                return false;
            }
        }
    }
    let explorer = world
        .query_filtered::<(Entity, &Transform, Option<&GridCell>, &Visibility), With<Explorer>>()
        .single(world)
        .ok()
        .map(|(entity, transform, cell, visibility)| ExplorerView {
            entity,
            transform: *transform,
            cell: cell.copied(),
            visibility: *visibility,
        });
    let window = world
        .query_filtered::<(Entity, &Window, &CursorOptions), With<PrimaryWindow>>()
        .single(world)
        .ok()
        .map(|(entity, window, cursor)| (entity, window.mode, window.present_mode, cursor.clone()));
    let mut warm_target = None;
    if let Some((entity, _, _, _)) = window {
        let mut window = world.get_mut::<Window>(entity).unwrap();
        window.mode = WindowMode::BorderlessFullscreen(MonitorSelection::Current);
        window.present_mode = PresentMode::AutoNoVsync;
        let size = window.physical_size().max(UVec2::new(1, 1));
        let mut cursor = world.get_mut::<CursorOptions>(entity).unwrap();
        cursor.visible = false;
        cursor.grab_mode = CursorGrabMode::None;
        if matches!(pose.4, RenderTarget::Window(_)) {
            let image = world
                .resource_mut::<Assets<Image>>()
                .add(Image::new_target_texture(
                    size.x,
                    size.y,
                    TextureFormat::Bgra8UnormSrgb,
                    None,
                ));
            let target = RenderTarget::Image(image.into());
            world.entity_mut(camera).insert(target.clone());
            warm_target = Some(target);
        }
    }
    if let Some(explorer) = &explorer {
        world.entity_mut(explorer.entity).insert(Visibility::Hidden);
    }
    world.resource_mut::<PresentationView>().active = true;
    world.entity_mut(camera).insert(WorldCamera::Free);
    director.gameplay = Some(GameplayView {
        camera,
        pose,
        explorer,
        window,
        warm_target,
    });
    director.enter_on_launch = false;
    director.queued = false;
    director.warm_visible = false;
    director.route_prepared_at = director.prepared.then(Instant::now);
    director.set_stage(Stage::WarmForest);
    info!("Cinematic warming renderer and preloading route at {:?}", director.coast.up);
    true
}

fn reveal_window(world: &mut World, director: &Director) {
    let gameplay = director.gameplay.as_ref().unwrap();
    if gameplay.warm_target.is_some() {
        world
            .entity_mut(gameplay.camera)
            .insert(gameplay.pose.4.clone());
    }
}

fn apply_pose(world: &mut World, gameplay: &GameplayView, pose: Pose, walking: bool) {
    let root = world.resource::<PlanetRoot>().entity();
    let grid = world.get::<ReferenceFrame>(root).unwrap();
    let (cell, point) = grid.translation_to_grid(pose.eye);
    let transform = Transform::from_translation(point).with_rotation(pose.rotation);
    world.entity_mut(gameplay.camera).insert((cell, transform, if walking { WorldCamera::FirstPerson } else { WorldCamera::Free }));
    if let Some(mut projection) = world.get_mut::<Projection>(gameplay.camera) {
        if let Projection::Perspective(lens) = &mut *projection {
            let altitude = pose.eye.length() - RADIUS;
            if walking {
                lens.near = 0.05;
                lens.far = 8000.0;
                lens.fov = 60.0_f32.to_radians();
            } else {
                lens.near = (altitude * 0.001).clamp(0.07, 32_000.0) as f32;
                if let Projection::Perspective(original) = &gameplay.pose.3 {
                    lens.far = original.far;
                }
                lens.fov = 49.0_f32.to_radians();
            }
        }
    }
    if let Some(explorer) = &gameplay.explorer {
        world.entity_mut(explorer.entity).insert((cell, transform));
    }
    let mut sun = world.resource_mut::<PresentationSun>();
    if sun.seconds != Some(pose.sun) {
        sun.seconds = Some(pose.sun);
    }
}

fn leave(world: &mut World, director: &mut Director) {
    director.walker.restore(world);
    let gameplay = director.gameplay.take().unwrap();
    world.entity_mut(gameplay.camera).insert(gameplay.pose);
    if let Some(explorer) = gameplay.explorer {
        let mut entity = world.entity_mut(explorer.entity);
        entity.insert((explorer.transform, explorer.visibility));
        if let Some(cell) = explorer.cell {
            entity.insert(cell);
        } else {
            entity.remove::<GridCell>();
        }
    }
    if let Some((entity, mode, present_mode, cursor)) = gameplay.window {
        if let Some(mut window) = world.get_mut::<Window>(entity) {
            window.mode = mode;
            window.present_mode = present_mode;
        }
        world.entity_mut(entity).insert(cursor);
    }
    for (entity, display) in director.ui.drain() {
        if let Some(mut node) = world.get_mut::<Node>(entity) {
            node.display = display;
        }
    }
    for (entity, visibility) in director.world_overlays.drain() {
        if let Some(mut item) = world.get_mut::<Visibility>(entity) {
            *item = visibility;
        }
    }
    world.insert_resource(PresentationView::default());
    world.resource_mut::<PresentationSun>().seconds = None;
}

fn hide_overlays(
    mut director: ResMut<Director>,
    mut ui: Query<(Entity, &mut Node)>,
    mut world_overlays: Query<(Entity, &mut Visibility), With<GameplayOverlay>>,
) {
    if director.gameplay.is_none() {
        return;
    }
    for (entity, mut node) in &mut ui {
        director.ui.entry(entity).or_insert(node.display);
        if node.display != Display::None {
            node.display = Display::None;
        }
    }
    for (entity, mut visibility) in &mut world_overlays {
        director.world_overlays.entry(entity).or_insert(*visibility);
        visibility.set_if_neq(Visibility::Hidden);
    }
}

const CAPTURES: &[(f64, &str)] = &[
    (0.0, "000-planet"),
    (12.0, "012-descent"),
    (21.5, "021-island"),
    (34.0, "034-coast"),
    (48.0, "048-beach"),
    (59.0, "059-canopy"),
    (68.0, "068-descent"),
    (76.0, "076-forest"),
    (89.0, "089-living-forest"),
    (113.0, "113-ocean"),
    (119.0, "119-waves"),
    (127.0, "127-ascent"),
    (135.0, "135-sunset"),
    (141.0, "141-sunset"),
    (145.0, "145-finale"),
];

fn capture(world: &mut World, director: &mut Director) {
    let Some(path) = &director.capture else {
        return;
    };
    let Some(&(time, name)) = CAPTURES.get(director.cue) else {
        return;
    };
    if director.elapsed < time {
        return;
    }
    director.cue += 1;
    let camera = director.gameplay.as_ref().unwrap().camera;
    let screenshot = world
        .get::<RenderTarget>(camera)
        .and_then(RenderTarget::as_image)
        .map_or_else(Screenshot::primary_window, |target| {
            Screenshot::image(target.clone())
        });
    world
        .spawn(screenshot)
        .observe(save_to_disk(path.join(format!("{name}.png"))));
}
