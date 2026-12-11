// Bevy PBR adapter of Colibri's planetary cloud sunlight
// (world_core::cloud_light). The evaluation is Colibri's own WGSL
// (igor_renderer::cloud_light::CLOUD_LIGHT_CORE_WGSL), registered by the
// terrain as the module `colibri_cloud_light`; this file only applies it
// to Bevy's lighting.
//
// The field is baked once per frame before any surface pass. A material
// binds its textures and calls `cloud_light` with a render-space position,
// then `cloud_pbr_lighting` in place of `apply_pbr_lighting`:
//
// * the sun's direct light (diffuse and specular, with the atmosphere's
//   transmittance) is scaled by the clouds' transmittance. Bevy applies
//   `PbrInput.directional_shadow_factor` only to shadow-receiving meshes of
//   a light with shadow maps; for every other mesh the clouds' share of
//   Bevy's own sun term is removed explicitly;
// * diffuse skylight and its specular reflection are scaled by the sky
//   transmission through the occlusion terms;
// * the sunlight the clouds scatter down is added as separate diffuse
//   light.
//
// The sun is the directional light along the field's sun direction (Bevy
// orders shadowed lights last, after the moons). With an inactive field
// (sun.w == 0) the lighting is exactly as without clouds.

import bevy_pbr::render::mesh_view_bindings::{lights, view};
import bevy_pbr::render::mesh_view_types::DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT;
import bevy_pbr::render::mesh_types::MESH_FLAGS_SHADOW_RECEIVER_BIT;
import bevy_pbr::render::pbr_types::PbrInput;
import bevy_pbr::render::pbr_functions::{apply_pbr_lighting, calculate_diffuse_color, calculate_F0_dielectric};
import bevy_pbr::render::pbr_lighting::{LightingInput, LAYER_BASE, directional_light, perceptualRoughnessToRoughness, F_AB};
import super::colibri_cloud_light::{CloudLight, CloudLightLayout, cloud_light_sample, cloud_scattered_fraction};
@if(ATMOSPHERE) import bevy_pbr::render::mesh_view_bindings as view_bindings;
@if(ATMOSPHERE) import bevy_pbr::render::pbr_lighting::sample_transmittance_lut;
@if(ATMOSPHERE) import bevy_pbr::atmosphere::functions::clamp_to_surface;

// Colibri's cloud sunlight at render-space position `pos`.
fn cloud_light(
    map: texture_2d_array<f32>,
    irradiance: texture_2d_array<f32>,
    linear: sampler,
    field: CloudLightLayout,
    pos: vec3<f32>,
) -> CloudLight {
    return cloud_light_sample(map, irradiance, linear, field, pos);
}

// Index of the sun among Bevy's directional lights (the light closest to
// the field's sun direction), or n_directional_lights without lights.
fn cloud_sun_index(field: CloudLightLayout) -> u32 {
    var best = lights.n_directional_lights;
    var alignment = -2.0;
    for (var i = 0u; i < lights.n_directional_lights; i++) {
        let a = dot(lights.directional_lights[i].direction_to_light, field.sun.xyz);
        if a > alignment {
            alignment = a;
            best = i;
        }
    }
    return best;
}

// Sun irradiance above the clouds, as Bevy's directional light term sees it
// at `pos` (colour, illuminance and atmospheric transmittance), on a surface
// facing the sun.
fn sun_irradiance(sun: u32, pos: vec3<f32>) -> vec3<f32> {
    if sun >= lights.n_directional_lights {
        return vec3<f32>(0.0);
    }
    let light = lights.directional_lights[sun];
    var color = light.color.rgb;
    @if(ATMOSPHERE) {
        let atmosphere = view_bindings::atmosphere;
        let p_as = (atmosphere.world_to_atmosphere * vec4<f32>(pos, 1.0)).xyz;
        let clamped = clamp_to_surface(atmosphere, p_as);
        color *= sample_transmittance_lut(length(clamped), dot(light.direction_to_light, normalize(clamped)));
    }
    return color;
}

// Bevy's exposed direct light of the sun on `pbr` (base layer, without
// shadows), as `apply_pbr_lighting` computes it.
fn cloud_sun_direct(pbr: PbrInput, sun: u32) -> vec3<f32> {
    if sun >= lights.n_directional_lights {
        return vec3<f32>(0.0);
    }
    let m = pbr.material;
    let NdotV = max(dot(pbr.N, pbr.V), 0.0001);
    var input: LightingInput;
    input.layers[LAYER_BASE].NdotV = NdotV;
    input.layers[LAYER_BASE].N = pbr.N;
    input.layers[LAYER_BASE].R = reflect(-pbr.V, pbr.N);
    input.layers[LAYER_BASE].perceptual_roughness = m.perceptual_roughness;
    input.layers[LAYER_BASE].roughness = perceptualRoughnessToRoughness(m.perceptual_roughness);
    input.P = pbr.world_position.xyz;
    input.V = pbr.V;
    input.diffuse_color = calculate_diffuse_color(m.base_color.rgb, m.metallic, m.specular_transmission, m.diffuse_transmission);
    input.metallic = m.metallic;
    input.F0_dielectric = calculate_F0_dielectric(m.reflectance);
    input.F0_metallic = m.base_color.rgb;
    input.F_ab = F_AB(m.perceptual_roughness, NdotV);
    return directional_light(sun, &input, true) * view.exposure;
}

// Exposed radiance added by the diffuse light the clouds scatter down onto
// a Lambertian surface of albedo `diffuse` with normal `n` and ambient
// occlusion `occlusion`.
fn cloud_scattered_light(light: CloudLight, field: CloudLightLayout, sun: u32, pos: vec3<f32>, n: vec3<f32>, diffuse: vec3<f32>, occlusion: vec3<f32>) -> vec3<f32> {
    if field.sun.w < 0.5 || light.scattered <= 0.0 {
        return vec3<f32>(0.0);
    }
    let up = normalize(pos - field.planet.xyz);
    let irradiance = sun_irradiance(sun, pos) * cloud_scattered_fraction(light, dot(n, up));
    return diffuse * occlusion * irradiance * (1.0 / 3.14159265) * view.exposure;
}

// `apply_pbr_lighting` of `input` under the clouds (see the top).
fn cloud_pbr_lighting(input: PbrInput, light: CloudLight, field: CloudLightLayout) -> vec4<f32> {
    if field.sun.w < 0.5 {
        return apply_pbr_lighting(input);
    }
    var pbr = input;
    let occlusion = pbr.diffuse_occlusion;
    let sun = cloud_sun_index(field);
    // Whether Bevy applies the shadow factor to the sun on this mesh.
    let by_factor = sun < lights.n_directional_lights
        && (pbr.flags & MESH_FLAGS_SHADOW_RECEIVER_BIT) != 0u
        && (lights.directional_lights[sun].flags & DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) != 0u;
    if by_factor {
        pbr.directional_shadow_factor *= light.direct;
    }
    pbr.diffuse_occlusion *= light.sky;
    pbr.specular_occlusion *= light.sky;
    let lit = apply_pbr_lighting(pbr);
    let diffuse = pbr.material.base_color.rgb * (1.0 - pbr.material.metallic);
    var extra = cloud_scattered_light(light, field, sun, pbr.world_position.xyz, pbr.N, diffuse, occlusion);
    if !by_factor && light.direct < 1.0 {
        extra -= (1.0 - light.direct) * cloud_sun_direct(pbr, sun);
    }
    return vec4<f32>(max(lit.rgb + extra, vec3<f32>(0.0)), lit.a);
}
