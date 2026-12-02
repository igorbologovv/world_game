@group(1) @binding(0) var bark: texture_2d<f32>;
@group(1) @binding(1) var bark_normal: texture_2d<f32>;
@group(1) @binding(2) var bark_sampler: sampler;
@group(1) @binding(3) var sun_depth: texture_depth_2d;
@group(1) @binding(4) var sun_sampler: sampler_comparison;

fn sun_visibility(p: vec3<f32>) -> f32 {
    if frame.flags.z == 0u {
        return 1.;
    }
    let light = frame.light_proj * vec4(p, 1.);
    let uv = light.xy * vec2(0.5, -0.5) + 0.5;
    let in_map = all(uv > vec2(0.001)) && all(uv < vec2(0.999)) && light.z > 0. && light.z < 1.;
    let visible = textureSampleCompareLevel(sun_depth, sun_sampler, uv, light.z - 0.00052);
    return select(1., 0.34 + 0.66 * visible, in_map);
}

fn sky(ray: vec3<f32>) -> vec3<f32> {
    return mix(vec3(0.57, 0.68, 0.72), vec3(0.22, 0.43, 0.56), clamp(ray.y * 1.5, 0., 1.));
}
