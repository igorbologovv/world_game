//! The transparent planet-centered cloud volume.

mod atmosphere;
mod fair_cumulus;
mod fields;
mod parametric;
mod reference_volume;
mod volumetric;

use std::{sync::Arc, time::Instant};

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
    render::renderer::{RenderAdapterInfo, RenderDevice},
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
        .add_systems(Update, select_renderer);
    if CloudSource::selected().uses_atmosphere() {
        atmosphere::install(app);
    }
    fair_cumulus::install(app);
    volumetric::install(app);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CloudSource {
    Atmosphere,
    Cumulus,
    Les,
    Disney,
    Parametric,
    Procedural,
    DnaBank,
    DnaHumilis,
    DnaField,
}

impl CloudSource {
    fn selected() -> Self {
        let cloud_type = std::env::var("IGOR_CLOUD_TYPE");
        if cloud_type.as_deref() == Ok("les") {
            Self::Les
        } else if cloud_type.as_deref() == Ok("disney") {
            Self::Disney
        } else if cloud_type.as_deref() == Ok("parametric") {
            Self::Parametric
        } else if std::env::var("IGOR_CLOUD_DNA").as_deref() == Ok("1") {
            match std::env::var("IGOR_CLOUD_PROFILE").as_deref() {
                Ok("bank") => Self::DnaBank,
                Ok("humilis") => Self::DnaHumilis,
                _ => Self::DnaField,
            }
        } else if std::env::var("IGOR_CLOUD_SOURCE").as_deref() == Ok("procedural") {
            Self::Procedural
        } else if cloud_type.as_deref() == Ok("cumulus") {
            Self::Cumulus
        } else {
            Self::Atmosphere
        }
    }

    fn uses_isolated_volume(self) -> bool {
        matches!(self, Self::Les | Self::Disney | Self::Parametric)
    }

    fn uses_atmosphere(self) -> bool {
        matches!(self, Self::Atmosphere | Self::Cumulus)
    }
}

#[derive(Default, Resource, Clone, Copy, PartialEq, Eq)]
enum CloudMode {
    #[default]
    Volumetric,
    Legacy,
    Clear,
}

#[derive(Component)]
struct CloudVisibility;

#[derive(Component)]
struct LegacyProxy;

#[derive(Resource)]
struct CloudFields {
    shape: Handle<Image>,
    weather: Option<Handle<Image>>,
    curl: Option<Handle<Image>>,
    volume: Option<reference_volume::Placement>,
    parametric: Option<Arc<parametric::Layout>>,
}

fn select_renderer(
    keyboard: Option<Res<ButtonInput<KeyCode>>>,
    mut mode: ResMut<CloudMode>,
    mut proxy: Query<&mut Visibility, With<LegacyProxy>>,
) {
    if keyboard.is_some_and(|keys| keys.just_pressed(KeyCode::F6)) {
        *mode = match *mode {
            CloudMode::Volumetric if CloudSource::selected().uses_isolated_volume() => {
                CloudMode::Clear
            }
            CloudMode::Volumetric => CloudMode::Legacy,
            CloudMode::Legacy => CloudMode::Clear,
            CloudMode::Clear => CloudMode::Volumetric,
        };
        info!(
            "Planetary clouds (F6): {}",
            match *mode {
                CloudMode::Volumetric => "volumetric",
                CloudMode::Legacy => "legacy",
                CloudMode::Clear => "clear",
            }
        );
    }
    if mode.is_changed() {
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
    device: Option<Res<RenderDevice>>,
    adapter: Option<Res<RenderAdapterInfo>>,
) {
    let source = CloudSource::selected();
    if source.uses_isolated_volume() {
        let (image, placement, parametric) = if source == CloudSource::Parametric {
            let (layout, placement) = parametric::generate();
            let start = Instant::now();
            let turbulence = fields::shape();
            let bytes = turbulence.data.as_ref().map_or(0, Vec::len);
            info!(
                "Colibri shared turbulence: {bytes} texture bytes, {:.3} ms",
                start.elapsed().as_secs_f64() * 1e3
            );
            (turbulence, placement, Some(layout))
        } else {
            let (image, placement) =
                reference_volume::load(source, device.as_deref(), adapter.as_deref());
            (image, placement, None)
        };
        commands.insert_resource(CloudFields {
            shape: images.add(image),
            weather: None,
            curl: None,
            volume: Some(placement),
            parametric,
        });
        root.spawn(
            &mut commands,
            (Name::new("Palm Coast isolated cloud"), CloudVisibility),
        );
        return;
    }
    let radius = RADIUS as f32;
    // The margin encloses the analytic shell between the proxy's vertices.
    let proxy = Sphere::new(radius + TOP + 500.0).mesh().ico(24).unwrap();
    let weather = images.add(fields::weather());
    let (shape, curl) = if source == CloudSource::Cumulus {
        let start = Instant::now();
        let (shape, curl) = fields::cumulus();
        let bytes =
            shape.data.as_ref().map_or(0, Vec::len) + curl.data.as_ref().map_or(0, Vec::len);
        info!(
            "Cumulus noise and curl precomputation: {:.1} ms, {bytes} texture bytes",
            start.elapsed().as_secs_f64() * 1_000.0
        );
        (images.add(shape), Some(images.add(curl)))
    } else {
        (images.add(fields::shape()), None)
    };
    commands.insert_resource(CloudFields {
        shape,
        weather: Some(weather.clone()),
        curl,
        volume: None,
        parametric: None,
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
            })),
            NotShadowCaster,
        ));
    });
}
