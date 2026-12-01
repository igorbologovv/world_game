//! The transparent planet-centered cloud volume.

mod fields;
mod volumetric;

use bevy::{
    light::NotShadowCaster,
    material::AlphaMode,
    mesh::MeshVertexBufferLayoutRef,
    pbr::{MaterialPipeline, MaterialPipelineKey, MaterialPlugin},
    prelude::*,
    reflect::TypePath,
    render::render_resource::{
        AsBindGroup, Face, RenderPipelineDescriptor, SpecializedMeshPipelineError,
    },
    shader::ShaderRef,
};
use world_core::{
    planet::RADIUS,
    runtime::{PlanetRoot, WorldReady},
};

const BASE: f32 = 1_450.0;
const TOP: f32 = 7_900.0;
const SHADER: &str = "shaders/planet_clouds.wesl";

pub(super) fn install(app: &mut App) {
    app.add_plugins(MaterialPlugin::<CloudMaterial>::default())
        .init_resource::<CloudMode>()
        .add_systems(Startup, spawn.after(WorldReady))
        .add_systems(Update, select_renderer)
        .add_systems(PostUpdate, sync_legacy_sun);
    if std::env::var("COLIBRI_CLOUDS").as_deref() == Ok("1") {
        app.insert_resource(CloudMode::Colibri);
    }
    volumetric::install(app);
}

#[derive(Default, Resource, Clone, Copy, PartialEq, Eq)]
/// Selected cloud renderer; Colibri may still use its whole-frame overflow fallback.
pub enum CloudMode {
    #[default]
    /// Original full volumetric renderer with atmospheric scattering.
    Volumetric,
    /// Experimental Colibri point renderer.
    Colibri,
    /// Older proxy-sphere cloud renderer, not the volumetric reference.
    Legacy,
    /// No clouds.
    Clear,
}

impl CloudMode {
    /// Human-readable label for the gameplay diagnostics.
    pub fn label(self) -> &'static str {
        match self {
            Self::Volumetric => "VOLUMETRIC / ray march",
            Self::Colibri => "COLIBRI / points (auto fallback)",
            Self::Legacy => "LEGACY / proxy shell",
            Self::Clear => "OFF",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Volumetric => Self::Colibri,
            Self::Colibri => Self::Legacy,
            Self::Legacy => Self::Clear,
            Self::Clear => Self::Volumetric,
        }
    }
}

#[derive(Component)]
struct CloudVisibility;

#[derive(Component)]
struct LegacyProxy;

#[derive(Resource)]
struct CloudFields {
    shape: Handle<Image>,
    weather: Handle<Image>,
}

fn select_renderer(
    keyboard: Option<Res<ButtonInput<KeyCode>>>,
    mut mode: ResMut<CloudMode>,
    mut proxy: Query<&mut Visibility, With<LegacyProxy>>,
) {
    if keyboard.is_some_and(|keys| keys.just_pressed(KeyCode::F6)) {
        *mode = mode.next();
    }
    if mode.is_changed() {
        info!(
            "Planetary clouds (F6): {}",
            match *mode {
                CloudMode::Volumetric => "volumetric",
                CloudMode::Colibri => "colibri points",
                CloudMode::Legacy => "legacy",
                CloudMode::Clear => "clear",
            }
        );
        if let Ok(mut visibility) = proxy.single_mut() {
            *visibility = if *mode == CloudMode::Legacy {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
        }
    }
}

#[derive(Asset, AsBindGroup, TypePath, Clone)]
struct CloudMaterial {
    #[uniform(0)]
    radii: Vec4,
    #[texture(1, dimension = "3d")]
    #[sampler(2)]
    billows: Handle<Image>,
    #[texture(3, dimension = "cube")]
    #[sampler(4)]
    weather: Handle<Image>,
    // Explicit primary star: the first extracted directional light is not
    // necessarily the Sun when the planet also has two moon lights.
    #[uniform(5)]
    sun_direction: Vec4,
    #[uniform(6)]
    solar_illuminance: Vec4,
}

fn sync_legacy_sun(
    mode: Res<CloudMode>,
    sun: Query<(&DirectionalLight, &Transform), With<super::celestial::PrimarySun>>,
    proxy: Query<&MeshMaterial3d<CloudMaterial>, With<LegacyProxy>>,
    mut materials: ResMut<Assets<CloudMaterial>>,
) {
    if *mode != CloudMode::Legacy { return; }
    let (Ok((light, transform)), Ok(handle)) = (sun.single(), proxy.single()) else {
        return;
    };
    let direction = transform.back().as_vec3().extend(0.0);
    let illuminance = (light.color.to_linear().to_vec3() * light.illuminance).extend(0.0);
    if materials.get(&handle.0).is_some_and(|m| m.sun_direction == direction && m.solar_illuminance == illuminance) {
        return;
    }
    if let Some(mut material) = materials.get_mut(&handle.0) {
        material.sun_direction = direction;
        material.solar_illuminance = illuminance;
    }
}

impl Material for CloudMaterial {
    fn vertex_shader() -> ShaderRef {
        SHADER.into()
    }

    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Premultiplied
    }

    fn depth_bias(&self) -> f32 {
        // Composite over the transparent ocean as well as opaque terrain.
        (2.0 * RADIUS) as f32
    }

    fn specialize(
        _: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _: &MeshVertexBufferLayoutRef,
        _: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        // The enclosing sphere covers every ray once, including from inside.
        descriptor.primitive.cull_mode = Some(Face::Front);
        Ok(())
    }
}

fn spawn(
    mut commands: Commands,
    root: Res<PlanetRoot>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<CloudMaterial>>,
) {
    let radius = RADIUS as f32;
    // The margin encloses the analytic shell between the proxy's vertices.
    let proxy = Sphere::new(radius + TOP + 500.0).mesh().ico(24).unwrap();
    let weather = images.add(fields::weather());
    commands.insert_resource(CloudFields {
        shape: images.add(fields::shape()),
        weather: weather.clone(),
    });
    root.spawn(
        &mut commands,
        (Name::new("Planetary clouds"), CloudVisibility),
    )
    .with_children(|clouds| {
        clouds.spawn((
            LegacyProxy,
            Visibility::Hidden,
            Mesh3d(meshes.add(proxy)),
            MeshMaterial3d(materials.add(CloudMaterial {
                radii: Vec4::new(radius, radius + BASE, radius + TOP, 0.0),
                billows: images.add(fields::billows()),
                weather,
                sun_direction: Vec3::Y.extend(0.0),
                solar_illuminance: Vec4::ZERO,
            })),
            NotShadowCaster,
        ));
    });
}

#[cfg(test)]
mod mode_tests {
    use super::*;

    #[test]
    fn mode_cycle_and_labels_are_unambiguous() {
        let modes = [CloudMode::Volumetric, CloudMode::Colibri, CloudMode::Legacy, CloudMode::Clear];
        let labels = ["VOLUMETRIC / ray march", "COLIBRI / points (auto fallback)", "LEGACY / proxy shell", "OFF"];
        let mut mode = CloudMode::default();
        for (expected, label) in modes.into_iter().zip(labels) {
            assert!(mode == expected);
            assert_eq!(mode.label(), label);
            mode = mode.next();
        }
        assert!(mode == CloudMode::Volumetric);
    }
}
