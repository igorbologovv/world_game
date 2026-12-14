//! Streams terrain and view data to Igor's procedural ocean renderer.

use std::{path::Path, sync::Arc};

use bevy::{
    camera::{Exposure, MainPassResolutionOverride, Viewport},
    core_pipeline::{
        core_3d::{main_opaque_pass_3d, main_transparent_pass_3d},
        schedule::Core3d,
        Core3dSystems,
    },
    math::{DVec2, DVec3},
    pbr::{resources::AtmosphereTextures, ExtractedAtmosphere, GpuAtmosphereSettings},
    prelude::*,
    render::{
        camera::{ExtractedCamera, TemporalJitter},
        diagnostic::RecordDiagnostics,
        renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
        sync_world::RenderEntity,
        view::{ExtractedView, ViewDepthStencilTexture, ViewTarget},
        Extract, ExtractSchedule, RenderApp,
    },
    tasks::{block_on, poll_once, AsyncComputeTaskPool, Task},
};
use igor_renderer::ocean::{
    distance_rendering_enabled, Bathymetry, OceanAtmosphere, OceanRenderer, OceanView, ShelfFrame,
    DISTANT_ONLY_ALTITUDE,
};
use igor_renderer::planet_generation::{Planet, PlanetPoint};
use world_core::{
    coordinates::{terrain_baked_uv, CUBE_CORRECTION},
    planet::{decode_height, HEIGHT_MAP_SIZE, OCEAN_ATLAS_PATH, RADIUS, WATER_SURFACE_ELEVATION},
    runtime::{
        CameraMotion, GridCell, OpaquePointRendering, ReferenceFrames, WorldAssets, WorldCamera,
        WorldReady,
    },
    SurfaceHeights,
};

const SEA_RADIUS: f64 = RADIUS + WATER_SURFACE_ELEVATION;
const SHELF_SIZE: u32 = 129;
const SHELF_STEPS: [f32; 2] = [2.0, 16.0];

struct Atlas {
    size: [u32; 2],
    texels: Vec<[f32; 2]>,
    // Native topology remains separate from the resampled depth atlas.
    marine_domain: Option<([u32; 2], Vec<f32>)>,
    baked_ocean: Option<igor_renderer::ocean::BakedOcean>,
}

struct Shelf {
    frame: ShelfFrame,
    revision: u64,
    texels: Vec<[f32; 2]>,
}

#[derive(Resource, Default)]
struct OceanSources {
    atlas_task: Option<Task<Option<Atlas>>>,
    atlas: Option<Arc<Atlas>>,
    shelf_task: Option<Task<Shelf>>,
    shelf: Option<Arc<Shelf>>,
    dry_anchor: Option<DVec3>,
    wind: Option<(DVec3, DVec3)>,
    wind_anchor: Option<DVec3>,
    calm: bool,
    strength: Option<f32>,
}

#[derive(Resource, Default)]
struct Frame {
    camera: Option<Entity>,
    eye: DVec3,
    radius: f64,
    legacy: bool,
    time: f64,
    wind: DVec3,
    wave_up: DVec3,
    sun: Vec3,
    strength: f32,
    atlas: Option<Arc<Atlas>>,
    shelf: Option<Arc<Shelf>>,
}

pub(super) fn install(app: &mut App) {
    let Some(render_app) = install_render(app) else {
        return;
    };
    render_app.add_systems(ExtractSchedule, extract);
    app.init_resource::<OceanSources>()
        .add_systems(Startup, request.after(WorldReady))
        .add_systems(PostUpdate, stream.after(CameraMotion));
}

fn install_render(app: &mut App) -> Option<&mut SubApp> {
    // Diagnostic A/B: skip both ocean GPU work and its bathymetry streaming.
    // Other water/gameplay systems are installed independently.
    if std::env::var("IGOR_OCEAN_DISABLE").as_deref() == Ok("1") {
        info!("Colibri diagnostic: ocean renderer disabled");
        return None;
    }
    crate::cloud_light::install(app);
    let render_app = app.get_sub_app_mut(RenderApp)?;
    render_app
        .init_resource::<Frame>()
        .init_resource::<RenderOcean>()
        .add_systems(
            Core3d,
            (
                draw::<true>
                    .in_set(Core3dSystems::MainPass)
                    .before(main_opaque_pass_3d),
                draw::<false>
                    .in_set(Core3dSystems::MainPass)
                    .after(main_opaque_pass_3d)
                    .after(OpaquePointRendering)
                    .before(main_transparent_pass_3d),
            ),
        );
    Some(render_app)
}

/// Installs the shared Colibri ocean passes with the independent planet as their only surface source.
pub struct OceanPlanetPlugin(
    /// Immutable provider for this application instance.
    pub Planet,
);

pub use world_core::runtime::PlanetFixedCamera as OceanPlanetCamera;

#[derive(Resource)]
struct OceanPlanetSource {
    radius: f64,
    atlas: Option<Arc<Atlas>>,
    task: Option<Task<Arc<Atlas>>>,
}

impl Plugin for OceanPlanetPlugin {
    fn build(&self, app: &mut App) {
        let Some(render_app) = install_render(app) else {
            return;
        };
        render_app.add_systems(ExtractSchedule, extract_ocean_planet);

        let provider = self.0.clone();
        let radius = provider.sea_level_radius_m();
        let mut source = OceanPlanetSource {
            radius,
            atlas: None,
            task: None,
        };
        if provider.geography().is_some() {
            source.task = Some(AsyncComputeTaskPool::get().spawn(async move {
                let start = std::time::Instant::now();
                let atlas = globe_atlas(&provider, 384);
                info!(
                    "Colibri geography ocean atlas: {:.1} ms CPU, {} bytes",
                    start.elapsed().as_secs_f64() * 1e3,
                    atlas.texels.len() * 8
                );
                Arc::new(atlas)
            }));
            app.add_systems(Update, finish_ocean_planet_atlas);
        } else {
            source.atlas = Some(Arc::new(globe_atlas(&provider, 1)));
        }
        app.insert_resource(source);
    }
}

fn finish_ocean_planet_atlas(mut source: ResMut<OceanPlanetSource>) {
    if let Some(atlas) = source
        .task
        .as_mut()
        .and_then(|task| block_on(poll_once(task)))
    {
        source.atlas = Some(atlas);
        source.task = None;
    }
}

fn globe_atlas(planet: &Planet, side: u32) -> Atlas {
    // Sample at the production atlas's shader texel centers. The source
    // projection is shared with the orbital terrain tiles.
    let size = [3 * side, 2 * side];
    let atlas_offset = terrain_baked_uv(DVec2::ZERO).x - 0.5 / f64::from(HEIGHT_MAP_SIZE);
    let mut texels = Vec::with_capacity((size[0] * size[1]) as usize);
    for y in 0..size[1] {
        for x in 0..size[0] {
            let face = (3 * (y / side) + x / side) as usize;
            let uv = (DVec2::new(f64::from(x % side), f64::from(y % side)) + 0.5) / f64::from(side)
                + atlas_offset;
            let direction = world_core::coordinates::cube_direction(face, uv);
            let point = PlanetPoint::from_cartesian(igor_renderer::glam::DVec3::from_array(
                direction.to_array(),
            ))
            .unwrap();
            // Keep the original bottom values on both sides of the shore.
            // Inland uplift must not leak into interpolated water depths.
            let sample = planet.sample_baseline(point);
            texels.push([
                (sample.bed_elevation_m - sample.water_elevation_m) as f32,
                f32::from(u8::from(sample.marine)),
            ]);
        }
    }
    let marine_domain = planet.geography().map(|geography| {
        let (size, field) = geography.marine_lattice();
        (size, field.to_vec())
    });
    let baked_ocean = marine_domain.as_ref().map(|(size, field)| {
        igor_renderer::ocean::BakedOcean::from_marine_lattice(*size, field)
    });
    Atlas { size, texels, marine_domain, baked_ocean }
}

fn extract_ocean_planet(
    mut frame: ResMut<Frame>,
    source: Extract<Res<OceanPlanetSource>>,
    cameras: Extract<Query<(&OceanPlanetCamera, RenderEntity)>>,
    time: Extract<Res<Time>>,
    lights: Extract<Query<(&DirectionalLight, &GlobalTransform)>>,
) {
    frame.camera = None;
    let Ok((camera, render_entity)) = cameras.single() else {
        return;
    };
    *frame = Frame {
        camera: Some(render_entity),
        eye: camera.0,
        radius: source.radius,
        legacy: false,
        time: time.elapsed_secs_f64(),
        wind: DVec3::X,
        wave_up: DVec3::Y,
        sun: sun_direction(&lights),
        strength: 1.0,
        atlas: source.atlas.clone(),
        shelf: None,
    };
}

fn request(
    assets: Res<WorldAssets>,
    heights: Res<SurfaceHeights>,
    mut sources: ResMut<OceanSources>,
) {
    let path = assets.directory().join(OCEAN_ATLAS_PATH);
    let heights = heights.clone();
    sources.atlas_task = Some(AsyncComputeTaskPool::get().spawn(async move {
        let atlas = load_atlas(&path, &heights);
        if atlas.is_none() {
            warn!(
                "Igor ocean: missing or mismatched ocean coverage and terrain atlas at {}",
                path.display()
            );
        }
        atlas
    }));
}

fn load_atlas(path: &Path, heights: &SurfaceHeights) -> Option<Atlas> {
    let mask = image::open(path).ok()?.into_luma8();
    let side = mask.width() / 3;
    if side == 0 || mask.dimensions() != (3 * side, 2 * side) {
        return None;
    }
    let mut texels = vec![[0.0; 2]; mask.as_raw().len()];
    for face in 0..6 {
        let elevations = heights.face_texels(face, side)?;
        let offset = (face % 3, face / 3);
        let side = side as usize;
        for (i, &height) in elevations.iter().enumerate() {
            let index = (offset.1 * side + i / side) * (3 * side) + offset.0 * side + i % side;
            texels[index] = [
                (decode_height(f64::from(height)) - WATER_SURFACE_ELEVATION) as f32,
                f32::from(u8::from(mask.as_raw()[index] >= 238)),
            ];
        }
    }
    Some(Atlas {
        size: [mask.width(), mask.height()],
        texels,
        marine_domain: None,
        baked_ocean: None,
    })
}

fn stream(
    mut sources: ResMut<OceanSources>,
    frames: ReferenceFrames,
    cameras: Query<(Entity, &GridCell, &Transform), With<WorldCamera>>,
    heights: Res<SurfaceHeights>,
    time: Res<Time>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
) {
    if let Some(atlas) = sources
        .atlas_task
        .as_mut()
        .and_then(|task| block_on(poll_once(task)))
    {
        sources.atlas_task = None;
        sources.atlas = atlas.map(Arc::new);
    }
    if let Some(shelf) = sources
        .shelf_task
        .as_mut()
        .and_then(|task| block_on(poll_once(task)))
    {
        sources.shelf_task = None;
        let anchor = DVec3::from_array(shelf.frame.anchor);
        // Keep a fixed world-space spectrum while moving along the same coast.
        // Re-select only on the first resolved coast or a substantial relocation.
        if sources.wind_anchor.is_none_or(|old| old.distance_squared(anchor) > 1600.0f64.powi(2)) {
            if let Some(onshore) = shore_direction(&shelf) {
                sources.wind = Some((onshore, anchor.normalize()));
                sources.wind_anchor = Some(anchor);
            }
        }
        sources.shelf = Some(Arc::new(shelf));
    }
    if keys.is_some_and(|keys| keys.just_pressed(KeyCode::F7)) {
        sources.calm = !sources.calm;
    }
    let target: f32 = if sources.calm { 0.1 } else { 1.0 };
    let previous = sources.strength.unwrap_or(1.0);
    sources.strength =
        Some(previous + (target - previous) * (1.0 - (-time.delta_secs() * 1.6).exp()));

    let Ok((entity, cell, transform)) = cameras.single() else {
        return;
    };
    let Some(grid) = frames.parent_frame(entity) else {
        return;
    };
    let eye = grid.grid_position_double(cell, transform);
    let Some(up) = eye.try_normalize() else {
        return;
    };
    let anchor = up * SEA_RADIUS;
    let east = up.any_orthonormal_vector();
    let north = up.cross(east);
    if sources.wind.is_none() {
        let height = |axis| heights.sample(anchor + axis).unwrap_or_default();
        let inland = east * (height(east * 500.0) - height(-east * 500.0))
            + north * (height(north * 500.0) - height(-north * 500.0));
        sources.wind = Some((inland.try_normalize().unwrap_or(east), up));
    }
    if sources.atlas.is_none()
        || sources.shelf_task.is_some()
        || (eye.length() - SEA_RADIUS).abs() > 900.0
    {
        return;
    }
    let revision = heights.construction_revision();
    if sources.shelf.as_ref().is_some_and(|shelf| {
        shelf.revision == revision
            && DVec3::from_array(shelf.frame.anchor).distance_squared(anchor) < 80.0f64.powi(2)
    }) || sources
        .dry_anchor
        .is_some_and(|dry| dry.distance_squared(anchor) < 400.0f64.powi(2))
    {
        return;
    }

    let nearby = [-960.0, 0.0, 960.0].into_iter().any(|x| {
        [-960.0, 0.0, 960.0].into_iter().any(|y| {
            let direction = (anchor + east * x + north * y).normalize();
            heights.ocean_near_direction(direction)
                && heights
                    .sample(direction)
                    .is_some_and(|height| (height - WATER_SURFACE_ELEVATION).abs() < 65.0)
        })
    });
    if !nearby {
        sources.dry_anchor = Some(anchor);
        return;
    }
    sources.dry_anchor = None;
    let heights = heights.clone();
    sources.shelf_task = Some(
        AsyncComputeTaskPool::get()
            .spawn(async move { build_shelf(&heights, anchor, east, north, revision) }),
    );
}

// Estimate a stable sea-to-land direction from actual connected-ocean
// shoreline crossings, not from an arbitrary gradient at the spawn position.
fn shore_direction(shelf: &Shelf) -> Option<DVec3> {
    let n = SHELF_SIZE as usize;
    let offset = n * n;
    let step = f64::from(shelf.frame.steps[1]);
    let east = DVec3::from_array(shelf.frame.east.map(f64::from));
    let north = DVec3::from_array(shelf.frame.north.map(f64::from));
    let mut edges = Vec::new();
    for y in 0..n {
        for x in 0..n {
            let a = shelf.texels[offset + y * n + x];
            for (dx, dy, direction) in [(1usize, 0usize, east), (0, 1, north)] {
                if x + dx >= n || y + dy >= n {
                    continue;
                }
                let b = shelf.texels[offset + (y + dy) * n + x + dx];
                let a_wet = a[1] > 0.5 && a[0] < -0.02;
                let b_wet = b[1] > 0.5 && b[0] < -0.02;
                let onshore = if a_wet && b[0] >= 0.0 {
                    direction
                } else if b_wet && a[0] >= 0.0 {
                    -direction
                } else {
                    continue;
                };
                let fraction = (f64::from(-a[0]) / f64::from(b[0] - a[0])).clamp(0.0, 1.0);
                let px = (x as f64 + dx as f64 * fraction - (n / 2) as f64) * step;
                let py = (y as f64 + dy as f64 * fraction - (n / 2) as f64) * step;
                edges.push((DVec2::new(px, py), onshore));
            }
        }
    }
    let &(nearest, fallback) = edges.iter().min_by(|a, b| {
        a.0.length_squared().total_cmp(&b.0.length_squared())
    })?;
    let mut sum = DVec3::ZERO;
    for (position, direction) in edges {
        let d2 = position.distance_squared(nearest);
        if d2 <= 160.0f64.powi(2) {
            sum += direction / (1.0 + d2 / 70.0f64.powi(2));
        }
    }
    Some(sum.try_normalize().unwrap_or(fallback))
}

fn build_shelf(
    heights: &SurfaceHeights,
    anchor: DVec3,
    east: DVec3,
    north: DVec3,
    revision: u64,
) -> Shelf {
    let side = SHELF_SIZE as usize;
    let mut texels = Vec::with_capacity(side * side * SHELF_STEPS.len());
    for step in SHELF_STEPS {
        let step = f64::from(step);
        let half = (side / 2) as f64;
        for y in 0..side {
            for x in 0..side {
                let radial = (anchor
                    + east * ((x as f64 - half) * step)
                    + north * ((y as f64 - half) * step))
                    .normalize();
                texels.push([
                    (heights.sample(radial).unwrap_or(100.0) - WATER_SURFACE_ELEVATION) as f32,
                    f32::from(u8::from(heights.ocean_near_direction(radial))),
                ]);
            }
        }
    }
    Shelf {
        frame: ShelfFrame {
            anchor: anchor.to_array(),
            east: east.as_vec3().to_array(),
            north: north.as_vec3().to_array(),
            steps: SHELF_STEPS,
        },
        revision,
        texels,
    }
}

fn extract(
    mut frame: ResMut<Frame>,
    sources: Extract<Res<OceanSources>>,
    cameras: Extract<Query<(Entity, RenderEntity, &GridCell, &Transform), With<WorldCamera>>>,
    frames: Extract<ReferenceFrames>,
    time: Extract<Res<Time>>,
    lights: Extract<Query<(&DirectionalLight, &GlobalTransform)>>,
) {
    frame.camera = None;
    let Ok((entity, render_entity, cell, transform)) = cameras.single() else {
        return;
    };
    let Some(grid) = frames.parent_frame(entity) else {
        return;
    };
    frame.camera = Some(render_entity);
    frame.eye = grid.grid_position_double(cell, transform);
    frame.radius = SEA_RADIUS;
    frame.legacy = true;
    (frame.wind, frame.wave_up) = sources.wind.unwrap_or((DVec3::X, DVec3::Y));
    frame.time = time.elapsed_secs_f64();
    frame.strength = sources.strength.unwrap_or(1.0);
    frame.sun = sun_direction(&lights);
    frame.atlas.clone_from(&sources.atlas);
    frame.shelf.clone_from(&sources.shelf);
}

fn sun_direction(lights: &Query<(&DirectionalLight, &GlobalTransform)>) -> Vec3 {
    lights
        .iter()
        .max_by(|(a, _), (b, _)| a.illuminance.total_cmp(&b.illuminance))
        .map_or(Vec3::new(-0.5, 0.8, 0.3).normalize(), |(_, transform)| {
            transform.back().as_vec3()
        })
}

// The existing local solver covers a 32 m square and may retain its
// anchor until the camera moves 8 m. Include a conservative interpolation
// margin and require the complete footprint to be in the fine shelf grid.
fn local_surf_possible(shelf: &Shelf, eye: DVec3) -> bool {
    let anchor=DVec3::from_array(shelf.frame.anchor);
    let center=eye.normalize_or_zero()*SEA_RADIUS-anchor;
    let east=DVec3::from_array(shelf.frame.east.map(f64::from));
    let north=DVec3::from_array(shelf.frame.north.map(f64::from));
    let step=f64::from(shelf.frame.steps[0]);
    let n=SHELF_SIZE as usize;
    let half=(n/2) as f64;
    let x=center.dot(east)/step+half;
    let y=center.dot(north)/step+half;
    let margin=36.0/step+2.0;
    let x0=(x-margin).floor() as isize;
    let y0=(y-margin).floor() as isize;
    let x1=(x+margin).ceil() as isize;
    let y1=(y+margin).ceil() as isize;
    if x0<0 || y0<0 || x1>=n as isize || y1>=n as isize { return true; }
    // A positive ocean mask AND sufficiently low bed must be possible.
    // Test separately so interpolation cannot hide a wet cell at a boundary.
    let mut ocean=false;
    let mut low=false;
    for j in y0..=y1 {
        for i in x0..=x1 {
            let sample=shelf.texels[j as usize*n+i as usize];
            ocean |= sample[1]>0.0;
            low |= sample[0]<=12.0;
            if ocean && low { return true; }
        }
    }
    false
}

// A lower bound in the shelf's tangent plane. Unknown coverage outside
// the unblended fine grid is always considered potentially wet.
fn min_water_distance(shelf: &Shelf, eye: DVec3) -> f32 {
    let relative=eye-DVec3::from_array(shelf.frame.anchor);
    let east=DVec3::from_array(shelf.frame.east.map(f64::from));
    let north=DVec3::from_array(shelf.frame.north.map(f64::from));
    let step=f64::from(shelf.frame.steps[0]);
    let n=SHELF_SIZE as usize;
    let half=(n/2) as f64;
    let x=relative.dot(east);
    let y=relative.dot(north);
    let fine=half*step*0.78;
    let mut best=fine-x.abs().max(y.abs());
    if best<=14.0 { return 0.0; }
    for j in 0..n-1 {
        let cy=(j as f64-half+0.5)*step;
        let dy=((cy-y).abs()-step*0.5).max(0.0);
        if dy>=best { continue; }
        for i in 0..n-1 {
            let cx=(i as f64-half+0.5)*step;
            let dx=((cx-x).abs()-step*0.5).max(0.0);
            let d2=dx*dx+dy*dy;
            if d2>=best*best { continue; }
            let k=j*n+i;
            let corners=[shelf.texels[k],shelf.texels[k+1],shelf.texels[k+n],shelf.texels[k+n+1]];
            let wet=corners.iter().any(|v| v[1]>0.0);
            let low=corners.iter().any(|v| v[0]<=14.0);
            if wet && low {
                best=d2.sqrt();
                if best<=14.0 { return 0.0; }
            }
        }
    }
    (best-14.0).max(0.0) as f32
}

#[derive(Resource, Default)]
struct RenderOcean {
    renderer: Option<OceanRenderer>,
    shelf: Option<Arc<Shelf>>,
    unsupported_size: Option<[u32; 2]>,
    // Reference eye and conservative distance for the currently uploaded shelf.
    water_distance: Option<(DVec3, f32)>,
}

fn draw<const DISTANT: bool>(
    view: ViewQuery<(
        &ExtractedCamera,
        &ExtractedView,
        &ViewTarget,
        &ViewDepthStencilTexture,
        &Msaa,
        Option<&TemporalJitter>,
        Option<&MainPassResolutionOverride>,
        Option<(&AtmosphereTextures, &ExtractedAtmosphere, &GpuAtmosphereSettings)>,
    )>,
    frame: Res<Frame>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    mut ctx: RenderContext,
    mut state: ResMut<RenderOcean>,
    cloud_field: Res<crate::cloud_light::RenderCloudSunlight>,
    images: Res<bevy::render::render_asset::RenderAssets<bevy::render::texture::GpuImage>>,
) {
    if frame.camera != Some(view.entity()) {
        return;
    }
    let altitude = frame.eye.length() - frame.radius;
    let distance = distance_rendering_enabled();
    if DISTANT != (distance && altitude >= DISTANT_ONLY_ALTITUDE) {
        return;
    }
    // The early analytic surface participates in the same depth and aerial
    // perspective as opaque terrain. The local path still reads opaque depth
    // and color for shoreline coverage and refraction.
    if frame.legacy
        && !distance
        && altitude >= 12_000.0
        && std::env::var("IGOR_TERRAIN_POINTS").as_deref() != Ok("1")
    {
        return;
    }
    let Some(atlas) = &frame.atlas else { return };
    let (camera, view, color, depth, msaa, jitter, resolution, atmosphere) = view.into_inner();
    let atmosphere = atmosphere.map(|(textures, model, settings)| OceanAtmosphere {
        transmittance: &textures.transmittance_lut.default_view,
        aerial: &textures.aerial_view_lut.default_view,
        distances: [model.inner_radius, model.outer_radius, settings.aerial_view_lut_max_distance],
        exposure: camera.exposure,
    });
    let viewport = Viewport::from_viewport_and_override(camera.viewport.as_ref(), resolution);
    let size = viewport
        .as_ref()
        .map_or(view.viewport.zw(), |vp| vp.physical_size);
    if size.min_element() == 0 {
        return;
    }
    let origin = viewport
        .as_ref()
        .map_or(view.viewport.xy(), |vp| vp.physical_position);
    let depth_range = viewport
        .as_ref()
        .map_or([0.0, 1.0], |vp| [vp.depth.start, vp.depth.end]);
    let mut clip = view.clip_from_view;
    if let Some(jitter) = jitter {
        jitter.jitter_projection(&mut clip, size.as_vec2());
    }
    let gpu = device.wgpu_device();
    let mut state_shelf = state.shelf.take();
    let mut water_distance = state.water_distance.take();
    let renderer = state.renderer.get_or_insert_with(|| {
        let mut renderer = OceanRenderer::new(
            gpu,
            &queue,
            Bathymetry {
                size: atlas.size,
                texels: &atlas.texels,
            },
        );
        if let Some((size, field)) = &atlas.marine_domain {
            renderer.set_marine_domain(gpu, &queue, *size, field);
        }
        if let Some(baked) = &atlas.baked_ocean {
            renderer.set_baked_ocean(gpu, baked);
        }
        renderer
    });
    if let Some(shelf) = frame.shelf.as_ref().filter(|_| !DISTANT) {
        if state_shelf
            .as_ref()
            .is_none_or(|current| !Arc::ptr_eq(current, shelf))
        {
            renderer.set_shelf(
                gpu,
                &queue,
                Bathymetry {
                    size: [SHELF_SIZE, SHELF_SIZE * 2],
                    texels: &shelf.texels,
                },
            );
            state_shelf = Some(Arc::clone(shelf));
            water_distance = None;
        }
    }
    if !DISTANT {
        renderer.set_local_surf_possible(
            std::env::var("IGOR_WATER_OCCLUSION").as_deref()==Ok("0")
                || state_shelf.as_ref().is_none_or(|shelf| local_surf_possible(shelf,frame.eye)),
        );
        renderer.set_min_water_distance(
            if std::env::var("IGOR_WATER_OCCLUSION").as_deref()==Ok("0") {
                0.0
            } else {
                state_shelf.as_ref().map_or(0.0, |shelf| {
                    // A distance lower bound remains safe after subtracting the
                    // camera displacement (triangle inequality). Refresh only
                    // after 2 m of motion or a new shelf, not on camera rotation.
                    let (eye, distance) = match water_distance {
                        Some(cached) if cached.0.distance_squared(frame.eye) < 4.0 => cached,
                        _ => {
                            let cached = (frame.eye, min_water_distance(shelf, frame.eye));
                            water_distance = Some(cached);
                            cached
                        }
                    };
                    (distance - eye.distance(frame.eye) as f32 - 0.001).max(0.0)
                })
            },
        );
    }
    let rotation = view.world_from_view.rotation();
    let view = OceanView {
        eye: frame.eye.to_array(),
        radius: frame.radius,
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
        wind: frame.wind.to_array(),
        wave_up: frame.wave_up.to_array(),
        time: frame.time,
        storm: frame.strength,
        cube_warp: CUBE_CORRECTION as f32,
        atlas_uv_offset: (terrain_baked_uv(DVec2::ZERO).x - 0.5 / f64::from(HEIGHT_MAP_SIZE))
            as f32,
        shelf: state_shelf.as_ref().map(|shelf| shelf.frame),
    };
    let key = igor_renderer::PipelineKey {
        color: color.main_texture_format(),
        depth: depth.texture().format(),
        samples: msaa.samples(),
    };
    let recorder = ctx.diagnostic_recorder();
    let diagnostics = recorder.as_deref();
    let encoder = ctx.command_encoder();
    let timer = diagnostics.time_span(encoder, "igor_ocean_prepare");
    renderer.set_cloud_light(crate::cloud_light::light(&cloud_field, &images));
    let prepared = renderer.prepare_with_atmosphere(
        gpu,
        &queue,
        encoder,
        key,
        view,
        color.main_texture_view(),
        &depth.attachment.texture.default_view,
        atmosphere,
    );
    timer.end(encoder);
    if let Err(error) = prepared {
        if state.unsupported_size != Some(size.to_array()) {
            warn!("Igor ocean: {error}");
            state.unsupported_size = Some(size.to_array());
        }
        state.shelf = state_shelf;
        state.water_distance = water_distance;
        return;
    }
    let mut pass = ctx.command_encoder().begin_render_pass(
        &bevy::render::render_resource::RenderPassDescriptor {
            label: Some(if DISTANT { "Analytic ocean" } else { "Igor ocean points" }),
            color_attachments: &[Some(color.get_color_attachment())],
            depth_stencil_attachment: Some(
                depth.get_attachment(bevy::render::render_resource::StoreOp::Store),
            ),
            ..default()
        },
    );
    pass.set_viewport(
        origin.x as f32,
        origin.y as f32,
        size.x as f32,
        size.y as f32,
        depth_range[0],
        depth_range[1],
    );
    let timer = diagnostics.pass_span(&mut pass, "igor_ocean_draw");
    renderer.draw(&mut pass, key);
    timer.end(&mut pass);
    drop(pass);
    state.shelf = state_shelf;
    state.water_distance = water_distance;
}
