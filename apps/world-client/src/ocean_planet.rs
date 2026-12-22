//! Inspection views for the independent ocean and geography providers.

mod flight;
mod flow_debug;

use bevy::{
    camera::Exposure,
    core_pipeline::tonemapping::Tonemapping,
    light::{atmosphere::ScatteringMedium, Atmosphere},
    math::DVec3,
    pbr::AtmosphereSettings,
    prelude::*,
    render::render_resource::TextureUsages,
};
use igor_renderer::planet_generation::{
    climate::{Climate, ClimateConfig},
    hydrology::{
        global::{GlobalConfig, GlobalHydrology},
        landscape::EvolvedSurface,
    },
    rivers::{RiverConfig, RiverMorphology, RiverNetwork, RiverRouting, RiverTerrain, WatershedErosion, WatershedPilot},
    surface_water::erosion::{ErosionAlgorithm, ErosionConfig},
    GeographyConfig, Planet, PlanetConfig, PlanetPoint, TerrainDeformation,
};
use std::sync::Arc;
use world_terrain::{HydraulicWaterMeshes, OrbitalGeographyPlugin};
use world_water::{InlandWaterPoints, InlandWaterPointsPlugin, OceanPlanetCamera, OceanPlanetPlugin, RiverPointsPlugin};

pub(super) const USAGE: &str = "Usage: world-client --planet ocean [--seed N] [--depth-m M] [--view surface|flight|orbit]\n\
                               world-client --planet geography [--seed N] [--depth-m M] [--view orbit|continental|regional|aerial] \
                               [--latitude-deg DEG] [--longitude-deg DEG] [--land-scale S] \
                               [--coast-roughness S] [--archipelagos N] [--terrain-deformation multiscale|ridges|structural|structural-ground|constructive|constructive-ground|legacy|revised] \
                               [--hydrology on|off|watershed|regional-water|global] [--landscape-window DIR] [--flow-debug on|off] [--inland-water mesh|points] [--erosion-iterations N] [--erosion-time-scale F] [--rainfall-multiplier F] [--erosion-algorithm coupled|reference] [--watershed-erosion analytical|evolved] [--river-morphology baseline|wfc] [--river-routing skeleton|terrain] [--view ground --eye-height-m H] [--heading-deg DEG] [--tilt-deg DEG]";

#[derive(Clone, Copy, Resource)]
pub(super) struct GeographyOrbit {
    pub latitude_deg: f64,
    pub longitude_deg: f64,
}

impl GeographyOrbit {
    fn axes(self) -> (DVec3, DVec3, DVec3) {
        let (sin_lat, cos_lat) = self.latitude_deg.to_radians().sin_cos();
        let (sin_lon, cos_lon) = self.longitude_deg.to_radians().sin_cos();
        let radial = DVec3::new(cos_lat * cos_lon, sin_lat, cos_lat * sin_lon);
        let east = DVec3::new(-sin_lon, 0.0, cos_lon);
        (radial, east, east.cross(radial))
    }
}

/// The geography inspection sun over the camera's nadir, at the same
/// oblique angle as over an orbit target.
fn nadir_sun(eye: DVec3) -> Transform {
    let radial = eye.normalize();
    sun_transform(Some(&GeographyOrbit {
        latitude_deg: radial.y.clamp(-1.0, 1.0).asin().to_degrees(),
        longitude_deg: radial.z.atan2(radial.x).to_degrees(),
    }))
}

fn sun_transform(orbit: Option<&GeographyOrbit>) -> Transform {
    let sun = orbit.map_or(Vec3::new(0.2, 0.64, 0.74), |orbit| {
        let (radial, east, north) = orbit.axes();
        (0.79 * radial - 0.29 * east + 0.52 * north).as_vec3()
    });
    Transform::IDENTITY.looking_to(-sun, Vec3::Y)
}

#[derive(Clone, Copy, Resource)]
pub(super) struct Pose {
    pub altitude_m: f64,
    pub tilt_deg: f32,
    /// Stand over the target and look along this bearing (degrees clockwise
    /// from north) instead of standing back from it looking north.
    pub heading_deg: Option<f64>,
}

impl Pose {
    pub(super) const SURFACE: Self = Self {
        altitude_m: 16.0,
        tilt_deg: -10.0,
        heading_deg: None,
    };
    pub(super) const FLIGHT: Self = Self {
        altitude_m: 3_000.0,
        tilt_deg: -22.0,
        heading_deg: None,
    };
    pub(super) const ORBIT: Self = Self {
        altitude_m: 6_500_000.0,
        tilt_deg: -90.0,
        heading_deg: None,
    };
    const CONTINENTAL: Self = Self {
        altitude_m: 2_250_000.0,
        tilt_deg: -90.0,
        heading_deg: None,
    };
    const REGIONAL: Self = Self {
        altitude_m: 1_150_000.0,
        tilt_deg: -90.0,
        heading_deg: None,
    };
    /// Oblique regional inspection of mountain form, south of the target
    /// and looking north at it.
    const AERIAL: Self = Self {
        altitude_m: 40_000.0,
        tilt_deg: -18.0,
        heading_deg: None,
    };

    fn camera(self, radius: f64, orbit: Option<&GeographyOrbit>) -> (OceanPlanetCamera, Transform) {
        if let Some(orbit) = orbit {
            let (radial, east, north) = orbit.axes();
            if let Some(heading) = self.heading_deg {
                let (sin_h, cos_h) = heading.to_radians().sin_cos();
                let bearing = north * cos_h + east * sin_h;
                let (sin_t, cos_t) = f64::from(self.tilt_deg).to_radians().sin_cos();
                let forward = bearing * cos_t + radial * sin_t;
                let up = radial * cos_t - bearing * sin_t;
                return (
                    OceanPlanetCamera(radial * (radius + self.altitude_m)),
                    Transform::IDENTITY.looking_to(forward.as_vec3(), up.as_vec3()),
                );
            }
            if self.tilt_deg <= -89.0 {
                return (
                    OceanPlanetCamera(radial * (radius + self.altitude_m)),
                    Transform::IDENTITY.looking_to(-radial.as_vec3(), north.as_vec3()),
                );
            }
            // Stand back from the target so it lies on the view axis at the
            // requested depression angle.
            let ground = self.altitude_m / f64::from(-self.tilt_deg).to_radians().tan();
            let (sin, cos) = (ground / radius).sin_cos();
            let up = radial * cos - north * sin;
            let eye = up * (radius + self.altitude_m);
            let forward = (radial * radius - eye).normalize();
            let up = (up - forward * forward.dot(up)).normalize();
            return (
                OceanPlanetCamera(eye),
                Transform::IDENTITY.looking_to(forward.as_vec3(), up.as_vec3()),
            );
        }
        // Same planet-fixed location and bearing at every scale.
        let radial = DVec3::new(0.8, 0.48, 0.36).normalize();
        let bearing = DVec3::new(0.3, 0.50, 0.85);
        let tangent = (bearing - radial * radial.dot(bearing)).normalize();
        let (sin, cos) = self.tilt_deg.to_radians().sin_cos();
        let forward = tangent.as_vec3() * cos + radial.as_vec3() * sin;
        let up = radial.as_vec3() * cos - tangent.as_vec3() * sin;
        (
            OceanPlanetCamera(radial * (radius + self.altitude_m)),
            Transform::IDENTITY.looking_to(forward, up),
        )
    }
}

#[derive(Clone, Copy)]
enum HydrologyMode {
    Off,
    On,
    Watershed,
    RegionalWater,
    /// Global terrain-driven drainage and lakes on native legacy terrain.
    Global,
}

pub(super) struct Launch {
    pub planet: Planet,
    pub pose: Pose,
    pub orbit: Option<GeographyOrbit>,
    flow_debug: Option<flow_debug::FlowDebug>,
    /// Draw an analytical landscape's inland water as points (experimental)
    /// rather than meshes.
    inland_points: bool,
}

impl Launch {
    pub(super) fn parse(mut args: impl Iterator<Item = String>) -> Result<Self, String> {
        let geography_enabled = match args.next().as_deref() {
            Some("ocean") => false,
            Some("geography") => true,
            _ => return Err("Expected --planet ocean or --planet geography".into()),
        };
        let mut config = PlanetConfig::default();
        let mut geography = GeographyConfig::default();
        let mut deformation = TerrainDeformation::default();
        let mut ground_detail = false;
        let mut orbit = GeographyOrbit {
            latitude_deg: 15.0,
            longitude_deg: 0.0,
        };
        let mut pose = if geography_enabled {
            Pose::ORBIT
        } else {
            Pose::SURFACE
        };
        // Hydrology: the climate-driven rivers and lakes and their terrain
        // deformation. Off, the planet keeps its native terrain, as before
        // any river work (`--rivers on|off` is an older alias).
        let mut hydrology = if geography_enabled { HydrologyMode::On } else { HydrologyMode::Off };
        let mut watershed_erosion = WatershedErosion::default();
        let mut erosion = ErosionConfig { iterations: 0, ..Default::default() };
        let mut erosion_scale_set = false;
        let mut rainfall_multiplier_set = false;
        let mut morphology = RiverMorphology::Baseline;
        let mut routing = RiverRouting::Skeleton;
        // Landscape simulated on a window by the renderer's landscape_lab
        // (a run directory): its surface and water replace the planet's
        // inside the window.
        let mut landscape_window: Option<std::path::PathBuf> = None;
        let mut flow_debug_enabled = false;
        let mut inland_points = false;
        let mut flow_debug = None;
        let mut ground_height: Option<f64> = None;
        let mut heading: Option<f64> = None;
        let mut tilt: Option<f32> = None;
        while let Some(flag) = args.next() {
            let value = args
                .next()
                .ok_or_else(|| format!("Missing value for {flag}"))?;
            match flag.as_str() {
                "--seed" => config.seed = value.parse().map_err(|_| "Invalid seed")?,
                "--depth-m" => config.depth_m = value.parse().map_err(|_| "Invalid depth")?,
                "--view" => {
                    pose = match value.as_str() {
                        "surface" if !geography_enabled => Pose::SURFACE,
                        "flight" if !geography_enabled => Pose::FLIGHT,
                        "orbit" => Pose::ORBIT,
                        "continental" if geography_enabled => Pose::CONTINENTAL,
                        "regional" if geography_enabled => Pose::REGIONAL,
                        "aerial" if geography_enabled => Pose::AERIAL,
                        "ground" if geography_enabled => {
                            ground_height.get_or_insert(30.0);
                            Pose::SURFACE
                        }
                        _ => {
                            return Err(format!("Unsupported view {value} for the selected planet"))
                        }
                    };
                }
                "--latitude-deg" if geography_enabled => {
                    orbit.latitude_deg = value.parse().map_err(|_| "Invalid latitude")?
                }
                "--longitude-deg" if geography_enabled => {
                    orbit.longitude_deg = value.parse().map_err(|_| "Invalid longitude")?
                }
                "--land-scale" if geography_enabled => {
                    geography.land_scale = value.parse().map_err(|_| "Invalid land scale")?
                }
                "--coast-roughness" if geography_enabled => {
                    geography.coast_roughness =
                        value.parse().map_err(|_| "Invalid coast roughness")?
                }
                "--archipelagos" if geography_enabled => {
                    geography.archipelagos =
                        value.parse().map_err(|_| "Invalid archipelago count")?
                }
                "--hydrology" | "--rivers" if geography_enabled => {
                    hydrology = match value.as_str() {
                        "on" => HydrologyMode::On,
                        "off" => HydrologyMode::Off,
                        "watershed" if flag == "--hydrology" => HydrologyMode::Watershed,
                        "regional-water" if flag == "--hydrology" => HydrologyMode::RegionalWater,
                        "global" if flag == "--hydrology" => HydrologyMode::Global,
                        _ => return Err(format!("Unsupported hydrology mode {value} for {flag}")),
                    };
                }
                "--erosion-iterations" if geography_enabled => {
                    erosion.iterations = value.parse().map_err(|_| "Invalid erosion iteration count")?;
                }
                "--erosion-algorithm" if geography_enabled => {
                    erosion.algorithm = match value.as_str() {
                        "coupled" => ErosionAlgorithm::Coupled,
                        "reference" => ErosionAlgorithm::Reference,
                        _ => return Err("Expected --erosion-algorithm coupled|reference".into()),
                    };
                }
                "--erosion-time-scale" if geography_enabled => {
                    erosion.time_scale = value.parse().map_err(|_| "Invalid erosion time scale")?;
                    erosion_scale_set = true;
                }
                "--rainfall-multiplier" if geography_enabled => {
                    erosion.rainfall_multiplier = value.parse().map_err(|_| "Invalid rainfall multiplier")?;
                    rainfall_multiplier_set = true;
                }
                "--watershed-erosion" if geography_enabled => {
                    watershed_erosion = match value.as_str() {
                        "analytical" => WatershedErosion::Analytical,
                        "evolved" => WatershedErosion::Evolved,
                        _ => return Err("Expected --watershed-erosion analytical|evolved".into()),
                    };
                }
                "--river-morphology" if geography_enabled => {
                    morphology = match value.as_str() {
                        "baseline" => RiverMorphology::Baseline,
                        "wfc" => RiverMorphology::Wfc,
                        _ => return Err(format!("Expected --river-morphology baseline|wfc, not {value}")),
                    };
                }
                "--river-routing" if geography_enabled => {
                    routing = match value.as_str() {
                        "skeleton" => RiverRouting::Skeleton,
                        "terrain" => RiverRouting::Terrain,
                        _ => return Err(format!("Expected --river-routing skeleton|terrain, not {value}")),
                    };
                }
                "--eye-height-m" if geography_enabled => {
                    let height: f64 = value.parse().map_err(|_| "Invalid eye height")?;
                    if !(height.is_finite() && height > 0.0) {
                        return Err("Eye height must be positive".into());
                    }
                    ground_height = Some(height);
                }
                "--heading-deg" if geography_enabled => {
                    let degrees: f64 = value.parse().map_err(|_| "Invalid heading")?;
                    if !degrees.is_finite() {
                        return Err("Invalid heading".into());
                    }
                    heading = Some(degrees);
                }
                "--tilt-deg" if geography_enabled => {
                    let degrees: f32 = value.parse().map_err(|_| "Invalid tilt")?;
                    if !(-90.0..=90.0).contains(&degrees) {
                        return Err("Tilt must be in [-90, 90] degrees".into());
                    }
                    tilt = Some(degrees);
                }
                "--landscape-window" if geography_enabled => {
                    landscape_window = Some(value.into());
                }
                "--inland-water" if geography_enabled => {
                    inland_points = match value.as_str() {
                        "points" => true,
                        "mesh" => false,
                        _ => return Err("Expected --inland-water mesh|points".into()),
                    };
                }
                "--flow-debug" if geography_enabled => {
                    flow_debug_enabled = match value.as_str() {
                        "on" => true,
                        "off" => false,
                        _ => return Err("Expected --flow-debug on|off".into()),
                    };
                }
                "--terrain-deformation" if geography_enabled => {
                    ground_detail = matches!(value.as_str(), "structural-ground" | "constructive-ground");
                    deformation = match value.as_str() {
                        "multiscale" => TerrainDeformation::Multiscale,
                        "ridges" => TerrainDeformation::RidgeProfiles,
                        "structural" | "structural-ground" => TerrainDeformation::Structural,
                        "constructive" | "constructive-ground" => TerrainDeformation::Constructive,
                        "legacy" => TerrainDeformation::Legacy,
                        "revised" => TerrainDeformation::Revised,
                        _ => return Err(format!("Unknown terrain deformation {value}")),
                    };
                }
                _ => return Err(format!("Unknown planet option {flag}")),
            }
        }
        let mut planet = Planet::new(config).map_err(|error| error.to_string())?;
        if geography_enabled {
            if !(-90.0..=90.0).contains(&orbit.latitude_deg)
                || !(-180.0..=180.0).contains(&orbit.longitude_deg)
            {
                return Err(
                    "Orbit latitude must be in [-90, 90] and longitude in [-180, 180]".into(),
                );
            }
            if deformation == TerrainDeformation::Legacy
                && !matches!(hydrology, HydrologyMode::Off | HydrologyMode::RegionalWater | HydrologyMode::Global)
            {
                return Err("legacy terrain supports --hydrology off, regional-water or global".into());
            }
            if deformation == TerrainDeformation::Revised && !matches!(hydrology, HydrologyMode::Off | HydrologyMode::Global) {
                return Err("revised terrain supports --hydrology off or global".into());
            }
            if matches!(hydrology, HydrologyMode::Global)
                && !matches!(deformation, TerrainDeformation::Legacy | TerrainDeformation::Revised)
            {
                return Err("global hydrology requires --terrain-deformation legacy or revised".into());
            }
            if landscape_window.is_some()
                && (deformation != TerrainDeformation::Revised || !matches!(hydrology, HydrologyMode::Off | HydrologyMode::Global))
            {
                return Err("--landscape-window needs --terrain-deformation revised and --hydrology off or global".into());
            }
            if matches!(hydrology, HydrologyMode::RegionalWater) && deformation != TerrainDeformation::Legacy {
                return Err("regional-water requires --terrain-deformation legacy".into());
            }
            if erosion.iterations > 0 {
                erosion.validate()?;
                if deformation != TerrainDeformation::Legacy
                    || !matches!(hydrology, HydrologyMode::Off | HydrologyMode::RegionalWater | HydrologyMode::Global)
                {
                    return Err("regional erosion requires legacy terrain and hydrology off, regional-water or global".into());
                }
            } else if erosion_scale_set || rainfall_multiplier_set {
                return Err("set a positive --erosion-iterations to use an erosion time scale or rainfall multiplier".into());
            }
            planet = planet
                .with_terrain_deformation(deformation)
                .with_ground_detail(ground_detail)
                .with_geography(geography)
                .map_err(|error| error.to_string())?;
            if ground_detail && !matches!(hydrology, HydrologyMode::Off) {
                return Err("structural-ground is a terrain-only experiment; pass --hydrology off".into());
            }
            if deformation == TerrainDeformation::Constructive && !matches!(hydrology, HydrologyMode::Off) {
                return Err("constructive mountains are a terrain-only experiment; pass --hydrology off".into());
            }
            // Global drainage samples the native terrain; it is built
            // before the simulated window replaces the terrain inside it.
            let global = if matches!(hydrology, HydrologyMode::Global) { Some(global_hydrology(&planet)?) } else { None };
            if let Some(dir) = &landscape_window {
                let evolved = EvolvedSurface::load(dir)?;
                match flow_debug::FlowDebug::load(dir, &evolved, planet.sea_level_radius_m(), flow_debug_enabled) {
                    Ok(data) => flow_debug = data,
                    Err(error) if flow_debug_enabled => return Err(error),
                    Err(error) => eprintln!("Flow debug unavailable: {error}"),
                }
                let (rivers, lakes) = evolved.counts();
                eprintln!(
                    "Simulated landscape {} ({} × {} nodes at {:.0} m): {rivers} rivers, {lakes} lakes",
                    dir.display(),
                    evolved.lattice().columns(),
                    evolved.lattice().rows(),
                    evolved.lattice().spacing_m()
                );
                planet = planet.with_evolved_surface(Arc::new(evolved));
            }
            if erosion.iterations > 0 {
                let cache = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../.igor-cache/regional-erosion");
                planet = planet.with_regional_erosion(
                    erosion, &cache, matches!(hydrology, HydrologyMode::RegionalWater),
                )?;
            }
            match hydrology {
                HydrologyMode::On => planet = with_rivers(planet, morphology, routing)?,
                HydrologyMode::Watershed => planet = with_watershed(planet, watershed_erosion)?,
                HydrologyMode::RegionalWater => {
                    let cache = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../../.igor-cache/regional-water");
                    planet = planet.with_regional_water(&cache)?;
                }
                HydrologyMode::Global => {
                    planet = planet.with_global_hydrology(global.expect("built above"));
                }
                HydrologyMode::Off => {
                    eprintln!("Inland water display off.");
                }
            }
            if let Some(degrees) = tilt {
                pose.tilt_deg = degrees;
            }
            if let Some(height) = ground_height {
                // Stand the eye over the target, above the composed ground.
                let (radial, _, _) = orbit.axes();
                let point = PlanetPoint::from_cartesian(igor_renderer::glam::DVec3::from_array(radial.to_array()))
                    .ok_or("Invalid target")?;
                let footprint = if planet.ground_detail_enabled() { 0.65 } else { 2.6 };
                let surface = planet.sample_terrain(point, footprint).surface;
                let ground = if surface.marine { surface.bed_elevation_m.max(0.0) } else { surface.bed_elevation_m };
                pose.altitude_m = ground + height;
                pose.tilt_deg = tilt.unwrap_or(-6.0);
                pose.heading_deg = Some(heading.unwrap_or(0.0));
            } else if heading.is_some() {
                pose.heading_deg = heading;
            }
        }
        if flow_debug_enabled && flow_debug.is_none() {
            return Err("Flow debug needs a landscape with flow-debug.csv; regenerate the analytical deformation demo".into());
        }
        Ok(Self {
            planet,
            pose,
            orbit: geography_enabled.then_some(orbit),
            flow_debug,
            inland_points,
        })
    }
}

/// Load or build the cached global drainage of the native planet and report
/// the boundary conditions it gives the regional erosion square.
fn global_hydrology(planet: &Planet) -> Result<Arc<GlobalHydrology>, String> {
    use igor_renderer::planet_generation::surface_water::{LATITUDE_DEG, LONGITUDE_DEG, SIDE, SPACING_M};
    let cache = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.igor-cache/global-hydrology");
    let global = GlobalHydrology::load_or_build(planet, GlobalConfig::default(), &cache)?;
    let b = global.balance();
    eprintln!(
        "Global water (m³/s): precipitation {:.0}, snowfall {:.0}, snowmelt {:.0}, sublimation {:.0}, evapotranspiration {:.0}, runoff {:.0}, \
         glacier discharge {:.0} ({:.0} melting downslope, {:.0} calving), lake evaporation {:.0}, to ocean {:.0}; closure {:.2e}",
        b.precipitation_m3_s,
        b.snowfall_m3_s,
        b.snowmelt_m3_s,
        b.sublimation_m3_s,
        b.evapotranspiration_m3_s,
        b.runoff_m3_s,
        b.glacier_m3_s,
        b.glacier_transferred_m3_s,
        b.glacier_calving_m3_s,
        b.lake_evaporation_m3_s,
        b.ocean_m3_s,
        b.closure_m3_s()
    );
    let (lat, lon) = (LATITUDE_DEG.to_radians(), LONGITUDE_DEG.to_radians());
    let center = PlanetPoint::from_cartesian(igor_renderer::glam::DVec3::new(lat.cos() * lon.cos(), lat.sin(), lat.cos() * lon.sin()))
        .ok_or("invalid regional centre")?;
    let region = global.region_boundary(center, 0.5 * SIDE as f64 * SPACING_M);
    let inflow: f64 = region.inflows.iter().map(|i| i.discharge_m3_s).sum();
    let outflow: f64 = region.outflows.iter().map(|o| o.discharge_m3_s).sum();
    eprintln!(
        "Regional erosion square: {} drainage cells, local runoff {:.2} m³/s, {} inflows ({:.2} m³/s), {} outflows ({:.2} m³/s), {} lakes cut at stages {:?} m",
        region.cells.len(),
        region.local_runoff_m3_s,
        region.inflows.len(),
        inflow + 0.0,
        region.outflows.len(),
        outflow + 0.0,
        region.lakes.len(),
        region.lakes.iter().map(|l| l.stage_m.round()).collect::<Vec<_>>()
    );
    Ok(Arc::new(global))
}

fn with_watershed(planet: Planet, erosion: WatershedErosion) -> Result<Planet, String> {
    WatershedPilot::validate_planet(&planet)?;
    let start = std::time::Instant::now();
    eprintln!("Building seed-42 watershed pilot ({erosion:?})…");
    let climate = Climate::build(&planet, ClimateConfig::default()).map_err(|error| error.to_string())?;
    let watershed = WatershedPilot::build(&planet, &climate, erosion)?;
    eprintln!("Watershed ready in {:.1} s: {:?}", start.elapsed().as_secs_f64(), watershed.stats());
    Ok(planet.with_watershed_pilot(Arc::new(watershed)))
}

/// Build the climate, the climate-driven river network and its terrain
/// deformation, and carve it into the planet. Deterministic for the seed.
fn with_rivers(planet: Planet, morphology: RiverMorphology, routing: RiverRouting) -> Result<Planet, String> {
    let clock = std::time::Instant::now();
    eprintln!("Building the climate, the river network and the river terrain (about a minute)…");
    let climate = Climate::build(&planet, ClimateConfig::default()).map_err(|error| error.to_string())?;
    let climate_s = clock.elapsed().as_secs_f64();
    let config = RiverConfig { morphology, routing, ..RiverConfig::default() };
    let network = RiverNetwork::build_with_climate(&planet, config, &climate)
        .map_err(|error| error.to_string())?;
    drop(climate);
    let network_s = clock.elapsed().as_secs_f64() - climate_s;
    let terrain = RiverTerrain::build(&planet, Arc::new(network))?;
    eprintln!(
        "Rivers ({morphology:?}, {routing:?} routing) ready in {:.1} s (climate {climate_s:.1} s, network {network_s:.1} s, terrain {:.1} s): {} stations, {:.0} MiB retained",
        clock.elapsed().as_secs_f64(),
        clock.elapsed().as_secs_f64() - climate_s - network_s,
        terrain.stats().stations,
        (terrain.retained_bytes() + terrain.network().retained_bytes()) as f64 / 1_048_576.0
    );
    Ok(planet.with_rivers(Arc::new(terrain)))
}

pub(super) fn run(launch: Launch) {
    let mut app = App::new();
    let title = if launch.orbit.is_some() {
        format!("Colibri | Global Geography ({})", flight::CONTROLS)
    } else {
        "Colibri | Ocean Planet (F1 Surface · F2 Flight · F3 Orbit)".into()
    };
    app.add_plugins(DefaultPlugins.set(planet_asset_plugin()).set(WindowPlugin {
        primary_window: Some(Window {
            title,
            ..default()
        }),
        ..default()
    }));
    if std::env::var("IGOR_GPU_PROFILE").as_deref() == Ok("1") {
        app.add_plugins((
            bevy::render::diagnostic::RenderDiagnosticsPlugin,
            bevy::diagnostic::LogDiagnosticsPlugin::default(),
        ));
    }
    install(&mut app, launch);
    app.run();
}

/// Resolve the same shader and texture assets as the regular client, even
/// when Cargo starts the planet view from the application crate directory.
pub(super) fn planet_asset_plugin() -> bevy::asset::AssetPlugin {
    let executable = std::env::current_exe().ok();
    let override_root = std::env::var_os("BEVY_ASSET_ROOT");
    let assets = crate::client_assets(
        std::path::Path::new(crate::WORKSPACE_ROOT),
        executable.as_deref(),
        override_root.as_deref().map(std::path::Path::new),
    );
    crate::asset_plugin(&assets)
}

#[derive(Resource)]
struct SeaLevel(f64);

/// F11 switches an analytical landscape's inland water between its meshes
/// and the experimental point surface; Shift+F11 colours the points by
/// flow regime; Ctrl+F11 draws rapidly varied water from the field's
/// analytical ribbons instead of its raster (off by default).
fn toggle_inland_water(keys: Option<Res<ButtonInput<KeyCode>>>, mut points: ResMut<InlandWaterPoints>, mut meshes: ResMut<HydraulicWaterMeshes>) {
    let Some(keys) = keys else { return };
    if !keys.just_pressed(KeyCode::F11) {
        return;
    }
    if keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight) {
        points.ribbons = !points.ribbons;
        info!("Inland water points: rapid water from the {}", if points.ribbons { "analytical ribbons" } else { "raster" });
    } else if keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight) {
        points.regimes = !points.regimes;
        info!("Inland water points: regime colours {}", if points.regimes { "on" } else { "off" });
    } else {
        points.enabled = !points.enabled;
        meshes.visible = !points.enabled;
        info!("Inland water drawn as {}", if points.enabled { "points" } else { "meshes" });
    }
}

pub(super) fn install(app: &mut App, launch: Launch) {
    let radius = launch.planet.sea_level_radius_m();
    info!(
        "Colibri ocean planet: {}, mean sea level {radius} m",
        launch.planet.output_namespace()
    );
    let geography = launch.orbit.is_some();
    if let Some(orbit) = launch.orbit {
        app.insert_resource(orbit)
            .insert_resource(flight::FreeFlight::new(launch.planet.clone()))
            .add_plugins(OrbitalGeographyPlugin::new(launch.planet.clone()));
    }
    if let Some(debug) = launch.flow_debug {
        flow_debug::install(app, debug);
    }
    app.insert_resource(InlandWaterPoints { enabled: launch.inland_points, ..Default::default() })
        .insert_resource(HydraulicWaterMeshes { visible: !launch.inland_points })
        .add_systems(Update, toggle_inland_water)
        .insert_resource(SeaLevel(radius))
        .insert_resource(launch.pose)
        .add_plugins(InlandWaterPointsPlugin(launch.planet.clone()))
        .add_plugins(RiverPointsPlugin(launch.planet.clone()))
        .add_plugins(OceanPlanetPlugin(launch.planet))
        .add_systems(Startup, setup);
    if geography {
        app.add_systems(Update, (flight::reset, update_camera, flight::fly).chain());
    } else {
        app.add_systems(Update, (presets, update_camera).chain());
    }
}

fn setup(
    mut commands: Commands,
    mut mediums: ResMut<Assets<ScatteringMedium>>,
    radius: Res<SeaLevel>,
    pose: Res<Pose>,
    orbit: Option<Res<GeographyOrbit>>,
) {
    let (eye, transform) = pose.camera(radius.0, orbit.as_deref());
    let sun = orbit.as_ref().map_or_else(|| sun_transform(None), |_| nadir_sun(eye.0));
    let medium = mediums.add(ScatteringMedium::earth(256, 256));
    commands.spawn((
        Atmosphere {
            inner_radius: radius.0 as f32,
            outer_radius: radius.0 as f32 + 60_000.0,
            ground_albedo: Vec3::splat(0.08),
            medium,
        },
        Transform::from_translation(-eye.0.as_vec3()),
    ));
    commands.spawn((
        DirectionalLight {
            illuminance: 100_000.0,
            ..default()
        },
        sun,
    ));
    commands.spawn((
        Camera3d {
            depth_texture_usages: (TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::TEXTURE_BINDING)
                .into(),
            ..default()
        },
        AtmosphereSettings::default(),
        Exposure { ev100: 13.0 },
        Tonemapping::AcesFitted,
        Projection::Perspective(PerspectiveProjection {
            near: 0.05,
            far: radius.0 as f32 * 20.0,
            ..default()
        }),
        transform,
        eye,
    ));
}

fn presets(keys: Res<ButtonInput<KeyCode>>, mut pose: ResMut<Pose>) {
    for (key, preset) in [
        (KeyCode::F1, Pose::SURFACE),
        (KeyCode::F2, Pose::FLIGHT),
        (KeyCode::F3, Pose::ORBIT),
    ] {
        if keys.just_pressed(key) {
            *pose = preset;
            break;
        }
    }
}

fn update_camera(
    pose: Res<Pose>,
    radius: Res<SeaLevel>,
    mut camera: Single<(&mut OceanPlanetCamera, &mut Transform)>,
    mut atmosphere: Single<&mut Transform, (With<Atmosphere>, Without<OceanPlanetCamera>)>,
    orbit: Option<Res<GeographyOrbit>>,
    mut sun: Single<
        &mut Transform,
        (
            With<DirectionalLight>,
            Without<Atmosphere>,
            Without<OceanPlanetCamera>,
        ),
    >,
) {
    if pose.is_changed() || orbit.as_ref().is_some_and(|orbit| orbit.is_changed()) {
        let (eye, transform) = pose.camera(radius.0, orbit.as_deref());
        // Keep render-space at the camera origin. The ocean uses the full f64
        // planet-fixed eye and the atmospheric center follows the render frame.
        atmosphere.translation = -eye.0.as_vec3();
        *camera.0 = eye;
        *camera.1 = transform;
        if orbit.is_some() {
            **sun = nadir_sun(camera.0 .0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt_in_uses_the_production_sea_level_and_validates_parameters() {
        let parse = |args: &str| Launch::parse(args.split_whitespace().map(str::to_owned));
        let launch = parse("ocean --seed 42 --depth-m 125 --view orbit").unwrap();
        assert_eq!(
            launch.planet.config(),
            PlanetConfig {
                seed: 42,
                depth_m: 125.0
            }
        );
        assert_eq!(
            launch.planet.sea_level_radius_m(),
            world_core::planet::RADIUS + world_core::planet::WATER_SURFACE_ELEVATION
        );
        assert_eq!(launch.pose.altitude_m, Pose::ORBIT.altitude_m);
        assert!(parse("").is_err());
        assert!(parse("ocean --depth-m 0").is_err());
        assert!(parse("ocean --view seabed").is_err());
        assert!(parse("ocean --spawn palm-coast").is_err());
    }

    /// `--hydrology off` is the native planet: no rivers, lakes or water,
    /// and every terrain sample identical to the planet built without any
    /// hydrology step.
    #[test]
    fn hydrology_off_keeps_the_native_terrain() {
        let parse = |args: &str| Launch::parse(args.split_whitespace().map(str::to_owned));
        let off = parse("geography --seed 42 --hydrology off --river-morphology wfc --river-routing terrain").unwrap();
        assert!(off.planet.rivers().is_none());
        assert!(parse("geography --hydrology maybe").is_err());
        assert!(parse("ocean --hydrology off").is_err());
        let rivers_off = parse("geography --seed 42 --rivers off").unwrap();
        let native = Planet::new(PlanetConfig { seed: 42, ..PlanetConfig::default() })
            .unwrap()
            .with_terrain_deformation(TerrainDeformation::default())
            .with_geography(GeographyConfig::default())
            .unwrap();
        assert_eq!(off.planet.output_namespace(), native.output_namespace());
        assert_eq!(rivers_off.planet.output_namespace(), native.output_namespace());
        assert!(!off.planet.output_namespace().contains("rivers"));
        for i in 0..4_000u32 {
            let u = |k: u32| f64::from((i.wrapping_mul(0x9E37_79B9) ^ k.wrapping_mul(0x85EB_CA6B)) % 1_000_003) / 1_000_003.0 - 0.5;
            let direction = igor_renderer::glam::DVec3::new(u(1), u(2), u(3));
            let Some(point) = PlanetPoint::from_cartesian(direction) else { continue };
            for footprint_m in [2.0, 120.0, 3_000.0] {
                let a = off.planet.sample_terrain(point, footprint_m);
                let b = native.sample_terrain(point, footprint_m);
                assert_eq!(a.surface.bed_elevation_m.to_bits(), b.surface.bed_elevation_m.to_bits());
                assert_eq!(a.surface.marine, b.surface.marine);
                assert_eq!(a.river_m, 0.0);
                assert!(a.river_water.is_none());
            }
        }
    }

    #[test]
    fn legacy_launch_disables_hydrology_and_uses_ground_lod() {
        let parse = |args: &str| Launch::parse(args.split_whitespace().map(str::to_owned));
        let launch = parse("geography --seed 42 --terrain-deformation legacy --hydrology off").unwrap();
        assert_eq!(launch.planet.generation_version(), 24);
        assert!(launch.planet.ground_detail_enabled());
        assert!(launch.planet.rivers().is_none());
        assert!(launch.planet.watershed_pilot().is_none());
        assert_ne!(launch.planet.coast_refinement_key(), 0);
        assert!(parse("geography --terrain-deformation legacy --hydrology on").is_err());
        // Global drainage samples the native legacy terrain only.
        assert!(parse("geography --hydrology global").is_err());
        assert!(parse("geography --terrain-deformation structural --hydrology global").is_err());
        assert!(parse("ocean --hydrology global").is_err());
        // Revised terrain: the corrected legacy bake, with or without global drainage.
        let revised = parse("geography --seed 42 --terrain-deformation revised --hydrology off").unwrap();
        assert_eq!(revised.planet.generation_version(), 25);
        assert!(revised.planet.ground_detail_enabled());
        assert!(parse("geography --terrain-deformation revised --hydrology regional-water").is_err());
        // The simulated window loads a saved run on the revised terrain only.
        assert!(parse("geography --terrain-deformation revised --hydrology off --landscape-window /nonexistent").is_err());
        assert!(parse("geography --terrain-deformation legacy --hydrology off --landscape-window /nonexistent").is_err());
        assert!(parse("geography --terrain-deformation revised --hydrology off --landscape-evolution on").is_err());
        let off = parse("geography --seed 42 --terrain-deformation revised --hydrology off").unwrap();
        assert!(off.planet.evolved_surface().is_none());
    }

    #[test]
    fn geography_launch_keeps_orbit_and_surface_controls_separate() {
        let parse = |args: &str| Launch::parse(args.split_whitespace().map(str::to_owned));
        let launch =
            parse("geography --seed 19 --latitude-deg 90 --longitude-deg -180 --archipelagos 8 --rivers off")
                .unwrap();
        assert_eq!(
            launch.planet.generation_version(),
            igor_renderer::planet_generation::GENERATION_VERSION
        );
        assert_eq!(launch.planet.geography().unwrap().counts().archipelagos, 8);
        let orbit = launch.orbit.unwrap();
        assert_eq!(orbit.latitude_deg, 90.0);
        assert_eq!(launch.pose.altitude_m, Pose::ORBIT.altitude_m);
        assert!(parse("geography --rivers off --river-morphology wfc").is_ok());
        assert!(parse("geography --rivers off --river-morphology sine").is_err());
        assert!(parse("geography --rivers off --river-routing terrain").is_ok());
        assert!(parse("geography --rivers off --river-routing grid").is_err());
        assert_eq!(
            parse("geography --view continental --rivers off")
                .unwrap()
                .pose
                .altitude_m,
            2_250_000.0
        );
        assert_eq!(
            parse("geography --view regional --rivers off").unwrap().pose.altitude_m,
            1_150_000.0
        );
        let aerial = parse("geography --view aerial --latitude-deg 26.36 --rivers off").unwrap();
        assert_eq!(aerial.pose.altitude_m, 40_000.0);
        let radius = aerial.planet.sea_level_radius_m();
        let (eye, transform) = aerial.pose.camera(radius, aerial.orbit.as_ref());
        let target = aerial.orbit.unwrap().axes().0 * radius;
        // The view axis passes through the target at the depression angle.
        let forward = transform.forward().as_vec3().as_dvec3();
        let to_target = (target - eye.0).normalize();
        assert!(forward.angle_between(to_target) < 1e-5);
        let depression = (-forward.dot(eye.0.normalize())).asin().to_degrees();
        // Curvature over the 120 km stand-off adds under a degree.
        assert!((depression - 18.0).abs() < 1.0, "{depression}");
        assert!(parse("ocean --view aerial").is_err());
        assert!(parse("geography --view surface").is_err());
        assert!(parse("ocean --view regional").is_err());
        assert!(parse("geography --latitude-deg NaN").is_err());
        assert!(parse("geography --land-scale 5").is_err());
        assert!(parse("ocean --archipelagos 8").is_err());
        assert!(parse("ocean --terrain-deformation ridges").is_err());
        assert!(parse("geography --terrain-deformation unknown").is_err());
        assert_eq!(
            parse("geography --terrain-deformation ridges --rivers off")
                .unwrap()
                .planet
                .generation_version(),
            12
        );
        let structural =
            parse("geography --seed 42 --terrain-deformation structural --hydrology off").unwrap();
        assert_eq!(structural.planet.generation_version(), 18);
        assert!(structural.planet.rivers().is_none());
        assert_ne!(structural.planet.coast_refinement_key(), 0);
        let ground = parse("geography --seed 42 --terrain-deformation structural-ground --hydrology off").unwrap();
        assert_eq!(ground.planet.generation_version(), 21);
        assert!(ground.planet.ground_detail_enabled());
        assert!(!structural.planet.ground_detail_enabled());
        let constructive =
            parse("geography --seed 42 --terrain-deformation constructive-ground --hydrology off").unwrap();
        assert_eq!(constructive.planet.generation_version(), 23);
        assert!(constructive.planet.ground_detail_enabled());
        assert!(constructive.planet.constructive_stats().is_some_and(|stats| stats.kinds[2] > 0));
        assert_ne!(constructive.planet.output_namespace(), ground.planet.output_namespace());
        assert!(parse("geography --seed 42 --terrain-deformation constructive").is_err());
        assert_eq!(parse("ocean").unwrap().planet.generation_version(), 1);
    }
}
