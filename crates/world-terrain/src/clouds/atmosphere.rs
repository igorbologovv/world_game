//! Atmospheric scheduling and render snapshots. Simulation has no view inputs.

mod cache;
mod grid;
mod model;

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Instant;

use bevy::{
    diagnostic::{Diagnostic, DiagnosticPath, Diagnostics, RegisterDiagnostic},
    light::{
        Atmosphere as OpticalAtmosphere,
        atmosphere::{PhaseFunction, ScatteringMedium},
    },
    prelude::*,
    render::{Extract, ExtractSchedule, RenderApp},
    tasks::ComputeTaskPool,
};
use world_core::{
    SurfaceHeights,
    runtime::{CameraMotion, GridCell, PlanetRoot, ReferenceFrame, WorldCamera, WorldReady},
};

use super::CloudSource;
use crate::celestial::{Clock, DAY, PresentationSun, sun_direction_at};
use model::Model;

pub(super) use cache::{FieldCache, FieldPipelines};
pub(super) use model::{FAIR_LIQUID, FAIR_MAX_COVER, FairColumn};

const GLOBAL_CPU: DiagnosticPath = DiagnosticPath::const_new("atmosphere/global_cpu_ms");
const REGIONAL_CPU: DiagnosticPath = DiagnosticPath::const_new("atmosphere/regional_cpu_ms");
const COEFFICIENT_BYTES: DiagnosticPath = DiagnosticPath::const_new("atmosphere/coefficient_bytes");
const CACHE_BYTES: DiagnosticPath = DiagnosticPath::const_new("atmosphere/cache_bytes");
const ACTIVE: DiagnosticPath = DiagnosticPath::const_new("atmosphere/active_regions");
const UPDATED: DiagnosticPath = DiagnosticPath::const_new("atmosphere/updated_regions");
const CACHE_REUSE: DiagnosticPath = DiagnosticPath::const_new("atmosphere/cache_reuse_ratio");

const fn hz_period(hz: f32) -> f64 {
    1.0 / hz as f64
}

#[derive(Clone, Copy)]
struct Settings {
    global_hz: f32,
    regional_hz: f32,
    cache_hz: f32,
    side: usize,
    modes: usize,
    cache_side: u32,
    scale: f32,
    seed: u32,
    cumulus: bool,
}

impl Settings {
    fn from_env() -> Self {
        Self {
            global_hz: parameter("GLOBAL_HZ", 0.5_f32).clamp(0.1, 10.0),
            regional_hz: parameter("REGIONAL_HZ", 2.0_f32).clamp(0.25, 30.0),
            cache_hz: parameter("CACHE_HZ", 4.0_f32).clamp(0.25, 30.0),
            side: parameter("REGION_SIDE", 48_usize).clamp(8, 128),
            modes: if parameter("BASIS_DEGREE", 2_u32) <= 1 {
                4
            } else {
                9
            },
            cache_side: parameter("CACHE_SIDE", 128_u32)
                .clamp(32, 512)
                .next_power_of_two(),
            scale: parameter("TIME_SCALE", 8.0_f32).clamp(0.0, 120.0),
            seed: parameter("SEED", 19_u32),
            cumulus: CloudSource::selected() == CloudSource::Cumulus,
        }
    }
}

fn parameter<T: std::str::FromStr + Copy>(name: &str, default: T) -> T {
    std::env::var(format!("IGOR_ATMOS_{name}"))
        .ok()
        .filter(|value| !matches!(value.to_ascii_lowercase().as_str(), "nan" | "-nan" | "+nan"))
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

pub(super) fn render_hz() -> f64 {
    parameter("RENDER_HZ", 0.0_f32).clamp(0.0, 240.0) as f64
}

#[derive(Default)]
struct CacheStats {
    bytes: AtomicU64,
    possible: AtomicU64,
    written: AtomicU64,
}

#[derive(Clone, Resource)]
pub(super) struct Snapshot {
    layout: Arc<cache::Layout>,
    coefficients: Arc<[[Vec4; 2]]>,
    stats: Arc<CacheStats>,
    revision: u64,
    pub interval: f64,
}

#[derive(Resource)]
pub(super) struct Atmosphere {
    model: Model,
    settings: Settings,
    global_phase: f64,
    regional_phase: f64,
    cache_phase: f64,
    revision: u64,
    weather_seconds: f64,
}

impl Atmosphere {
    /// Fair-weather cumulus parameters of the column above a unit direction.
    pub fn fair_column(&self, up: Vec3) -> FairColumn {
        let alpha = (self.regional_phase * self.settings.regional_hz as f64) as f32;
        let (column, ground) = self.model.sampled_column(up, alpha);
        column.fair(ground)
    }

    /// Weather time since startup: elapsed seconds times the weather clock scale.
    pub fn weather_seconds(&self) -> f64 {
        self.weather_seconds
    }

    pub fn detail_wind(&self, up: Vec3) -> Vec3 {
        if up == Vec3::ZERO {
            return Vec3::ZERO;
        }
        let alpha = (self.regional_phase * self.settings.regional_hz as f64) as f32;
        let (column, ground) = self.model.sampled_column(up, alpha);
        column
            .field(up, 2_500.0, ground)
            .1
            .reject_from_normalized(up)
            * self.settings.scale
    }
}

pub(super) fn install(app: &mut App) {
    for (path, suffix) in [
        (GLOBAL_CPU, "ms"),
        (REGIONAL_CPU, "ms"),
        (COEFFICIENT_BYTES, "B"),
        (CACHE_BYTES, "B"),
        (ACTIVE, ""),
        (UPDATED, ""),
        (CACHE_REUSE, ""),
    ] {
        app.register_diagnostic(Diagnostic::new(path).with_suffix(suffix));
    }
    app.add_systems(Startup, initialize.after(WorldReady))
        .add_systems(PostUpdate, tick);
    if CloudSource::selected() == CloudSource::Atmosphere
        && std::env::var("IGOR_SKY_HAZE").as_deref() == Ok("1")
    {
        app.add_systems(
            PostUpdate,
            update_haze
                .after(tick)
                .after(CameraMotion)
                .run_if(resource_exists::<PlanetRoot>)
                .run_if(resource_exists::<Assets<ScatteringMedium>>),
        );
    }
    if let Some(render) = app.get_sub_app_mut(RenderApp) {
        render.add_systems(ExtractSchedule, extract);
    }
}

struct Haze {
    humidity: f32,
    step: u8,
    term: usize,
    dry_scattering: Vec3,
    dry_absorption: Vec3,
}

fn update_haze(
    time: Res<Time>,
    atmosphere: Res<Atmosphere>,
    root: Res<PlanetRoot>,
    planet: Query<(&ReferenceFrame, &OpticalAtmosphere)>,
    views: Query<(&GridCell, &Transform), With<WorldCamera>>,
    mut mediums: ResMut<Assets<ScatteringMedium>>,
    mut haze: Local<Option<Haze>>,
) {
    let (Ok((frame, optics)), Ok((cell, transform))) = (planet.get(root.entity()), views.single())
    else {
        return;
    };
    let up = frame
        .grid_position_double(cell, transform)
        .normalize_or_zero()
        .as_vec3();
    if up == Vec3::ZERO {
        return;
    }
    let alpha = (atmosphere.regional_phase * f64::from(atmosphere.settings.regional_hz)) as f32;
    let (column, ground) = atmosphere.model.sampled_column(up, alpha);
    let humidity = column.relative_humidity(ground.max(0.0) + 250.0);

    if haze.is_none() {
        let Some(medium) = mediums.get(&optics.medium) else {
            return;
        };
        let Some((term, mie)) = medium
            .terms
            .iter()
            .enumerate()
            .find(|(_, term)| matches!(term.phase, PhaseFunction::Mie { .. }))
        else {
            return;
        };
        *haze = Some(Haze {
            humidity,
            step: 0,
            term,
            dry_scattering: mie.scattering,
            dry_absorption: mie.absorption,
        });
    }
    let haze = haze.as_mut().unwrap();
    let response = 1.0 - (-time.delta_secs() / 3.0).exp();
    haze.humidity = haze.humidity.lerp(humidity, response);
    // Hygroscopic particles grow at higher humidity. Quantizing the response
    // avoids regenerating Bevy's medium textures for imperceptible changes.
    let growth = ((haze.humidity - 0.48) / (0.94 - 0.48)).clamp(0.0, 1.0);
    let step = (64.0 * growth * growth * (3.0 - 2.0 * growth)).round() as u8;
    if step == haze.step {
        return;
    }
    if let Some(mut medium) = mediums.get_mut(&optics.medium) {
        let mie = &mut medium.terms[haze.term];
        let wetness = f32::from(step) / 64.0;
        mie.scattering = haze.dry_scattering + Vec3::splat(22.0e-6 * wetness);
        mie.absorption = haze.dry_absorption + Vec3::splat(2.4e-6 * wetness);
        haze.step = step;
    }
}

fn initialize(
    mut commands: Commands,
    heights: Option<Res<SurfaceHeights>>,
    clock: Res<Clock>,
    sun: Option<Res<PresentationSun>>,
) {
    let settings = Settings::from_env();
    let solar = sun_direction_at(sun.and_then(|s| s.seconds).unwrap_or(clock.seconds)).as_vec3();
    let pool = ComputeTaskPool::get();
    let model = Model::new(
        settings.side,
        settings.modes,
        settings.seed,
        solar,
        heights.as_deref(),
        DAY as f32,
        pool,
    );
    let mut coefficients = vec![[Vec4::ZERO; 2]; model.current.len()];
    model.render_coefficients(0.0, &mut coefficients, settings.cumulus, pool);
    commands.insert_resource(Snapshot {
        layout: Arc::new(cache::Layout::new(&model.grid, settings.cache_side)),
        coefficients: coefficients.into(),
        stats: Arc::default(),
        revision: 0,
        interval: hz_period(settings.cache_hz),
    });
    commands.insert_resource(Atmosphere {
        model,
        settings,
        global_phase: 0.0,
        regional_phase: 0.0,
        cache_phase: 0.0,
        revision: 0,
        weather_seconds: 0.0,
    });
}

fn tick(
    time: Res<Time>,
    clock: Res<Clock>,
    sun: Option<Res<PresentationSun>>,
    mut atmosphere: ResMut<Atmosphere>,
    mut snapshot: ResMut<Snapshot>,
    mut diagnostics: Diagnostics,
) {
    let elapsed = time.delta_secs_f64();
    let sun = sun_direction_at(sun.and_then(|s| s.seconds).unwrap_or(clock.seconds)).as_vec3();
    let Atmosphere {
        model,
        settings,
        global_phase,
        regional_phase,
        cache_phase,
        revision,
        weather_seconds,
    } = &mut *atmosphere;
    *weather_seconds += elapsed * f64::from(settings.scale);
    let global_period = hz_period(settings.global_hz);
    let regional_period = hz_period(settings.regional_hz);
    let cache_period = hz_period(settings.cache_hz);
    let pool = ComputeTaskPool::get();
    let mut updated = 0;
    let mut global_ms = 0.0;
    let mut regional_ms = 0.0;

    // Process deadlines in time order, even when a frame spans both clocks.
    // Time<Virtual> already caps catch-up after a stall.
    let mut remaining = elapsed;
    while remaining > 1e-9 {
        let advance = remaining
            .min(global_period - *global_phase)
            .min(regional_period - *regional_phase);
        remaining -= advance;
        *global_phase += advance;
        *regional_phase += advance;
        if *global_phase >= global_period - 1e-9 {
            *global_phase = 0.0;
            if settings.scale > 0.0 {
                let start = Instant::now();
                model.step_global(sun, global_period as f32 * settings.scale);
                global_ms += start.elapsed().as_secs_f64() * 1_000.0;
            }
        }
        if *regional_phase >= regional_period - 1e-9 {
            *regional_phase = 0.0;
            if settings.scale > 0.0 {
                let start = Instant::now();
                let alpha = (*global_phase / global_period) as f32;
                model.step_regions(
                    sun,
                    regional_period as f32 * settings.scale,
                    alpha,
                    DAY as f32,
                    pool,
                );
                regional_ms += start.elapsed().as_secs_f64() * 1_000.0;
                updated = model.grid.side.pow(2) * 6;
                *revision += 1;
            }
        }
    }
    *cache_phase += elapsed;
    if *cache_phase >= cache_period {
        *cache_phase %= cache_period;
        if *revision > 0 {
            let alpha = (*regional_phase / regional_period) as f32;
            let mut values = vec![[Vec4::ZERO; 2]; model.current.len()];
            model.render_coefficients(alpha, &mut values, settings.cumulus, pool);
            if values.as_slice() != &*snapshot.coefficients {
                snapshot.coefficients = values.into();
                snapshot.revision += 1;
            }
        }
    }

    if global_ms > 0.0 {
        diagnostics.add_measurement(&GLOBAL_CPU, || global_ms);
    }
    if regional_ms > 0.0 {
        diagnostics.add_measurement(&REGIONAL_CPU, || regional_ms);
    }
    diagnostics.add_measurement(&ACTIVE, || (model.grid.side.pow(2) * 6) as f64);
    diagnostics.add_measurement(&UPDATED, || updated as f64);
    diagnostics.add_measurement(&COEFFICIENT_BYTES, || model.coefficient_bytes() as f64);
    diagnostics.add_measurement(&CACHE_BYTES, || {
        snapshot.stats.bytes.load(Ordering::Relaxed) as f64
    });
    let possible = snapshot.stats.possible.load(Ordering::Relaxed);
    let written = snapshot.stats.written.load(Ordering::Relaxed);
    if possible != 0 {
        diagnostics.add_measurement(&CACHE_REUSE, || {
            1.0 - written.min(possible) as f64 / possible as f64
        });
    }
}

fn extract(mut commands: Commands, snapshot: Extract<Option<Res<Snapshot>>>) {
    if let Some(snapshot) = snapshot.as_ref() {
        commands.insert_resource((**snapshot).clone());
    }
}

#[cfg(test)]
mod tests;
