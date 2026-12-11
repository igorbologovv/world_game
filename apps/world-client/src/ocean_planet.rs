//! Phase 1 composition for inspecting the independent planet in World Client.

use bevy::{
    camera::Exposure,
    core_pipeline::tonemapping::Tonemapping,
    light::{atmosphere::ScatteringMedium, Atmosphere},
    math::DVec3,
    pbr::AtmosphereSettings,
    prelude::*,
    render::render_resource::TextureUsages,
};
use igor_renderer::planet_generation::{Planet, PlanetConfig};
use world_water::{OceanPlanetCamera, OceanPlanetPlugin};

pub(super) const USAGE: &str =
    "Usage: world-client --planet ocean [--seed N] [--depth-m M] [--view surface|flight|orbit]";

#[derive(Clone, Copy, Resource)]
pub(super) struct Pose {
    pub altitude_m: f64,
    pub tilt_deg: f32,
}

impl Pose {
    pub(super) const SURFACE: Self = Self {
        altitude_m: 16.0,
        tilt_deg: -10.0,
    };
    pub(super) const FLIGHT: Self = Self {
        altitude_m: 3_000.0,
        tilt_deg: -22.0,
    };
    pub(super) const ORBIT: Self = Self {
        altitude_m: 6_500_000.0,
        tilt_deg: -90.0,
    };

    fn camera(self, radius: f64) -> (OceanPlanetCamera, Transform) {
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

pub(super) struct Launch {
    pub planet: Planet,
    pub pose: Pose,
}

impl Launch {
    pub(super) fn parse(mut args: impl Iterator<Item = String>) -> Result<Self, String> {
        if args.next().as_deref() != Some("ocean") {
            return Err("Expected --planet ocean".into());
        }
        let mut config = PlanetConfig::default();
        let mut pose = Pose::SURFACE;
        while let Some(flag) = args.next() {
            let value = args
                .next()
                .ok_or_else(|| format!("Missing value for {flag}"))?;
            match flag.as_str() {
                "--seed" => config.seed = value.parse().map_err(|_| "Invalid seed")?,
                "--depth-m" => config.depth_m = value.parse().map_err(|_| "Invalid depth")?,
                "--view" => {
                    pose = match value.as_str() {
                        "surface" => Pose::SURFACE,
                        "flight" => Pose::FLIGHT,
                        "orbit" => Pose::ORBIT,
                        _ => return Err(format!("Unknown ocean view {value}")),
                    };
                }
                _ => return Err(format!("Unknown ocean option {flag}")),
            }
        }
        let planet = Planet::new(config).map_err(|error| error.to_string())?;
        Ok(Self { planet, pose })
    }
}

pub(super) fn run(launch: Launch) {
    let mut app = App::new();
    app.add_plugins(DefaultPlugins.set(WindowPlugin {
        primary_window: Some(Window {
            title: "Colibri | Ocean Planet (F1 Surface · F2 Flight · F3 Orbit)".into(),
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

#[derive(Resource)]
struct SeaLevel(f64);

pub(super) fn install(app: &mut App, launch: Launch) {
    let radius = launch.planet.sea_level_radius_m();
    info!(
        "Colibri ocean planet: {}, mean sea level {radius} m",
        launch.planet.output_namespace()
    );
    app.insert_resource(SeaLevel(radius))
        .insert_resource(launch.pose)
        .add_plugins(OceanPlanetPlugin(launch.planet))
        .add_systems(Startup, setup)
        .add_systems(Update, (presets, update_camera).chain());
}

fn setup(
    mut commands: Commands,
    mut mediums: ResMut<Assets<ScatteringMedium>>,
    radius: Res<SeaLevel>,
    pose: Res<Pose>,
) {
    let (eye, transform) = pose.camera(radius.0);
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
        Transform::IDENTITY.looking_to(Vec3::new(-0.2, -0.64, -0.74), Vec3::Y),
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
) {
    if pose.is_changed() {
        let (eye, transform) = pose.camera(radius.0);
        // Keep render-space at the camera origin. The ocean uses the full f64
        // planet-fixed eye and the atmospheric center follows the render frame.
        atmosphere.translation = -eye.0.as_vec3();
        *camera.0 = eye;
        *camera.1 = transform;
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
}
