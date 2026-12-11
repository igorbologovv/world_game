//! Colibri's shared cloud sunlight ([`world_core::cloud_light`]) for the
//! vegetation: Colibri's point forest and plants get Colibri's field
//! directly ([`light`]); Bevy vegetation materials bind its textures once
//! ([`bind`]) and evaluate it in `cloud_sunlight.wesl`.

use bevy::{
    pbr::{ExtendedMaterial, MaterialExtension},
    prelude::*,
    render::{render_asset::RenderAssets, texture::GpuImage, Extract, ExtractSchedule, RenderApp},
};
use igor_renderer::cloud_light::{CloudLight, CloudLightPlacement};
use world_core::cloud_light::CloudSunlight;

/// A Bevy vegetation material extension with Colibri's cloud sunlight
/// bindings (110 to 113, see `vegetation_fade.wesl`).
pub(super) trait CloudLit {
    /// The map, irradiance and layout handles.
    fn cloud_handles(&mut self) -> [&mut Option<Handle<Image>>; 3];
    /// The bound layout handle.
    fn cloud_layout(&self) -> Option<&Handle<Image>>;
}

/// Bind the field to every material of `E` that does not have it yet
/// (once per material: Colibri rewrites the textures every frame).
pub(super) fn bind<E: MaterialExtension + CloudLit>(
    field: Option<Res<CloudSunlight>>,
    mut materials: ResMut<Assets<ExtendedMaterial<StandardMaterial, E>>>,
) {
    let Some(field) = field else { return };
    let stale: Vec<_> = materials.iter().filter(|(_, m)| m.extension.cloud_layout() != Some(&field.layout_texture)).map(|(id, _)| id).collect();
    for id in stale {
        if let Some(mut material) = materials.get_mut(id) {
            let [map, irradiance, layout] = material.extension.cloud_handles();
            *map = Some(field.map.clone());
            *irradiance = Some(field.irradiance.clone());
            *layout = Some(field.layout_texture.clone());
        }
    }
}

/// Render-world copy of this frame's field.
#[derive(Resource, Default)]
pub(super) struct RenderCloudSunlight(Option<CloudSunlight>);

/// Extract the field into the render world (once per app).
pub(super) fn install(app: &mut App) {
    if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
        if !render_app.world().contains_resource::<RenderCloudSunlight>() {
            render_app.init_resource::<RenderCloudSunlight>().add_systems(ExtractSchedule, extract);
        }
    }
}

fn extract(mut field: ResMut<RenderCloudSunlight>, source: Extract<Option<Res<CloudSunlight>>>) {
    field.0 = source.as_deref().cloned();
}

/// The field for Igor's renderers, when it is active and its textures are
/// on the GPU.
pub(super) fn light(field: &RenderCloudSunlight, images: &RenderAssets<GpuImage>) -> Option<CloudLight> {
    let field = field.0.as_ref()?;
    let p = &field.placement;
    if !p.active {
        return None;
    }
    let (map, irradiance) = (images.get(&field.map)?, images.get(&field.irradiance)?);
    Some(CloudLight {
        map: (*map.texture_view).clone(),
        irradiance: (*irradiance.texture_view).clone(),
        placement: CloudLightPlacement {
            active: true,
            origin: p.origin.to_array(),
            axes: p.axes.map(|a| a.to_array()),
            sun: p.sun.to_array(),
            cascades: p.cascades.map(|c| [c.center[0], c.center[1], c.half_extent]),
            gather: p.gather_height,
        },
    })
}
