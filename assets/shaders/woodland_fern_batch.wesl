import super::vegetation_dither::vegetation_threshold;
import bevy_pbr::render::forward_io::{VertexOutput, FragmentOutput};
import bevy_pbr::render::pbr_fragment::pbr_input_from_standard_material;
import bevy_pbr::render::pbr_functions::{alpha_discard, main_pass_post_lighting_processing};
import super::cloud_sunlight::{cloud_light, cloud_pbr_lighting};
import super::colibri_cloud_light::cloud_light_layout;

// Two independent fern coverage intervals are packed per vec4.
@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> masks: array<vec4<f32>, 8>;

// Colibri's cloud sunlight (world_core::cloud_light), bound once.
@group(constants::MATERIAL_BIND_GROUP) @binding(110) var cloud_map: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(111) var cloud_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(112) var cloud_irradiance: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(113) var cloud_layout_texels: texture_2d<f32>;

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) front: bool) -> FragmentOutput {
    let index = u32(in.uv_b.x + 0.5);
    let pair = masks[index / 2u];
    let interval = select(pair.xy, pair.zw, index % 2u == 1u);
    if interval.x > 0.0 || interval.y < 1.0 {
        let threshold = vegetation_threshold(in.position.xy);
        if threshold < interval.x || threshold >= interval.y {
            discard;
        }
    }

    var pbr = pbr_input_from_standard_material(in, front);
    pbr.material.base_color = alpha_discard(pbr.material.flags, pbr.material.alpha_cutoff, pbr.material.base_color);
    let field = cloud_light_layout(cloud_layout_texels);
    let light = cloud_light(cloud_map, cloud_irradiance, cloud_sampler, field, in.world_position.xyz);
    return FragmentOutput(main_pass_post_lighting_processing(pbr, cloud_pbr_lighting(pbr, light, field)));
}
