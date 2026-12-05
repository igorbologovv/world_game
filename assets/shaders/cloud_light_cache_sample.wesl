import super::cloud_light_cache_params::LightCacheParams;
import super::cloud_parametric_field::turbulence_sampler;

@group(1) @binding(7) var light_prefix: texture_3d<f32>;
@group(1) @binding(8) var<uniform> cache_params: LightCacheParams;

fn cached_light_depth(p: vec3<f32>, slab: u32) -> f32 {
    let frame = cache_params.frames[slab];
    let d = p - frame.origin.xyz;
    let x = frame.axis_x.xyz;
    let y = frame.axis_y.xyz;
    let z = frame.axis_z.xyz;
    let uvw = clamp(vec3<f32>(dot(d, x) / dot(x, x),
        dot(d, y) / dot(y, y), dot(d, z) / dot(z, z)),
        vec3<f32>(0.0), vec3<f32>(1.0));
    let n = f32(cache_params.config.x);
    // Keep interpolation inside the selected slab, including both endpoints.
    let at = (uvw * (n - 1.0) + vec3<f32>(0.5, 0.5, f32(slab) * n + 0.5))
        / vec3<f32>(n, n, 3.0 * n);
    return textureSampleLevel(light_prefix, turbulence_sampler, at, 0.0).r;
}
