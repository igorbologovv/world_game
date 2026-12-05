import super::cloud_parametric_field::parametric_sample_in_box;
import super::cloud_light_cache_params::LightCacheParams;

@group(0) @binding(7) var output: texture_storage_3d<rgba16float, write>;
@group(0) @binding(8) var<uniform> cache_params: LightCacheParams;

fn bounded_density(p: vec3<f32>) -> f32 {
    let size = cache_params.box_size.xyz;
    if any(p < vec3<f32>(0.0)) || any(p > size) {
        return 0.0;
    }
    return parametric_sample_in_box(p, size);
}

// One invocation owns one whole column. A reverse prefix sum stores
// optical thickness from every lattice node toward the light-facing face.
// Each slab has its own orthogonal axes; no atomics or per-pixel rays.
@compute @workgroup_size(8, 8, 1)
fn build_light_cache(@builtin(global_invocation_id) id: vec3<u32>) {
    let n = cache_params.config.x;
    if id.x >= n || id.y >= n || id.z >= 3u {
        return;
    }
    let frame = cache_params.frames[id.z];
    let inv = 1.0 / f32(n - 1u);
    let start = frame.origin.xyz
        + frame.axis_x.xyz * (f32(id.x) * inv)
        + frame.axis_y.xyz * (f32(id.y) * inv);
    let step = frame.axis_z.xyz * inv;
    let ds = length(step);
    var tau = 0.0;
    var previous = 0.0;
    for (var k = n; k > 0u; k -= 1u) {
        let z = k - 1u;
        let density = bounded_density(start + step * f32(z));
        if k != n {
            tau += 0.5 * (density + previous) * ds;
        }
        // Only R is used. RGBA16Float is a portable filterable storage format.
        textureStore(output, vec3<i32>(i32(id.x), i32(id.y), i32(id.z * n + z)),
            vec4<f32>(min(tau, 60000.0), 0.0, 0.0, 0.0));
        previous = density;
    }
}
