//! Stage 2 fair-weather cumulus field, selected with `IGOR_SKY_CUMULUS=1`.
//!
//! The Atmospheric Field stays the cloud source. Its liquid layer is replaced
//! by a population of individual LES cloud shapes: cover, the shared
//! condensation-level base and the largest cloud come from the field, sizes
//! follow a power law, and a statistical band continues the population to
//! the horizon. The high ice layer and haze keep their own switches.

pub(super) mod gpu;
mod library;
pub(super) mod placement;

use std::{sync::Arc, time::Instant};

use bevy::{
    math::DVec3,
    prelude::*,
    render::{Extract, ExtractSchedule, RenderApp},
};
use world_core::runtime::{
    CameraMotion, GridCell, PlanetRoot, ReferenceFrame, WorldAssets, WorldCamera, WorldReady,
};

use super::{CloudSource, atmosphere::Atmosphere};
use library::Library;
use placement::{LEVELS, Population};

/// Real seconds between regenerations while only the weather clock advances.
const REFRESH: f64 = 0.25;
/// Camera displacement (m) that triggers a regeneration.
const MOVE: f64 = 250.0;

/// True when the fair-weather cumulus field replaces the default liquid layer.
pub(super) fn enabled() -> bool {
    CloudSource::selected() == CloudSource::Atmosphere
        && std::env::var("IGOR_SKY_CUMULUS").as_deref() == Ok("1")
}

pub(super) fn install(app: &mut App) {
    if !enabled() {
        return;
    }
    app.add_systems(Startup, load.after(WorldReady))
        .add_systems(
            PostUpdate,
            update
                .after(CameraMotion)
                .run_if(resource_exists::<FairLibrary>),
        );
    if let Some(render) = app.get_sub_app_mut(RenderApp) {
        render.add_systems(ExtractSchedule, extract);
    }
}

#[derive(Resource)]
struct FairLibrary {
    library: Arc<Library>,
    octaves: Arc<[Vec<u32>; LEVELS]>,
}

/// The current population and its library, shared with the render world.
#[derive(Resource, Clone)]
pub(super) struct FairField {
    pub library: Arc<Library>,
    pub population: Arc<Population>,
    pub revision: u64,
    /// Weather time of the current frame.
    pub weather_seconds: f64,
}

fn load(mut commands: Commands, assets: Res<WorldAssets>) {
    let path = assets.directory().join(library::PATH);
    let library = std::fs::read(&path)
        .map_err(|error| error.to_string())
        .and_then(|bytes| Library::parse(&bytes))
        .unwrap_or_else(|error| panic!("Could not load {}: {error}", path.display()));
    info!(
        "Colibri fair-weather cumulus: {} LES shapes, {}x{}x{} atlas, mean in-cloud extinction {:.4}/m \
         (UCLA-LES, Jakub and Gregor 2022, CC BY 4.0)",
        library.shapes.len(),
        library.atlas.x,
        library.atlas.y,
        library.atlas.z,
        library.mean_extinction()
    );
    let octaves = Arc::new(placement::octaves(&library));
    commands.insert_resource(FairLibrary {
        library: Arc::new(library),
        octaves,
    });
}

#[derive(Default)]
struct State {
    eye: Option<DVec3>,
    /// Fastest cloud-level wind of the population (m per weather second).
    wind: f32,
    weather: f64,
    real: f64,
    last_log: f64,
}

fn update(
    mut commands: Commands,
    time: Res<Time>,
    library: Res<FairLibrary>,
    atmosphere: Option<Res<Atmosphere>>,
    root: Option<Res<PlanetRoot>>,
    frames: Query<&ReferenceFrame>,
    cameras: Query<(&GridCell, &Transform), With<WorldCamera>>,
    field: Option<ResMut<FairField>>,
    mut state: Local<State>,
) {
    let (Some(atmosphere), Some(root), Ok((cell, transform))) =
        (atmosphere, root, cameras.single())
    else {
        return;
    };
    let Ok(frame) = frames.get(root.entity()) else {
        return;
    };
    let eye = frame.grid_position_double(cell, transform);
    let weather = atmosphere.weather_seconds();
    let now = time.elapsed_secs_f64();
    // Instances extrapolate their drift between regenerations. Regenerate
    // before that drift can leave the bounding spheres and bins.
    let drift = (weather - state.weather).abs() * f64::from(state.wind);
    let stale = state.eye.is_none_or(|last| {
        last.distance(eye) > MOVE
            || (weather != state.weather && now - state.real >= REFRESH)
            || drift > f64::from(placement::DRIFT_MARGIN) * 0.6
    });
    if !stale && field.is_some() {
        if let Some(mut field) = field {
            field.weather_seconds = weather;
        }
        return;
    }
    let start = Instant::now();
    let population = placement::populate(eye, weather, &library.library, &library.octaves, &|up| {
        atmosphere.fair_column(up)
    });
    let cpu = start.elapsed().as_secs_f64() * 1e3;
    if state.eye.is_none() || now - state.last_log >= 10.0 {
        let c = population.column;
        info!(
            "Fair cumulus: {} clouds {:?} per level, cover {:.2}, base {:.0} m, largest {:.0} m, \
             liquid {:.3} g/kg{}, slab {:.0}-{:.0} m, {cpu:.2} ms",
            population.instances.len(),
            population.per_level,
            c.cover,
            c.base,
            c.largest,
            c.liquid,
            if c.overcast {
                " (overcast state: no deck renderer yet)"
            } else {
                ""
            },
            population.slab.0,
            population.slab.1,
        );
        state.last_log = now;
    }
    *state = State {
        wind: population
            .instances
            .iter()
            .map(|i| i.motion.truncate().length())
            .fold(0.0, f32::max),
        eye: Some(eye),
        weather,
        real: now,
        last_log: state.last_log,
    };
    let revision = field.as_ref().map_or(0, |f| f.revision + 1);
    commands.insert_resource(FairField {
        library: Arc::clone(&library.library),
        population: Arc::new(population),
        revision,
        weather_seconds: weather,
    });
}

fn extract(mut commands: Commands, field: Extract<Option<Res<FairField>>>) {
    if let Some(field) = field.as_ref() {
        commands.insert_resource((**field).clone());
    }
}
