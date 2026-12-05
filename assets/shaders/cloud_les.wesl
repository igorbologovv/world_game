// Tangent-box coordinates in meters, with x and y horizontal and z up.
import super::cloud_view::cloud;

@group(1) @binding(0) var les_extinction: texture_3d<f32>;
@group(1) @binding(1) var les_sampler: sampler;

fn les_direction(direction: vec3<f32>) -> vec3<f32> {
    return (cloud.les_from_camera * vec4<f32>(direction, 0.0)).xyz;
}

fn les_eye() -> vec3<f32> {
    return cloud.les_from_camera[3].xyz;
}

fn les_span(origin: vec3<f32>, direction: vec3<f32>, limit: f32) -> vec2<f32> {
    var near = 0.0;
    var far = limit;
    for (var axis = 0u; axis < 3u; axis += 1u) {
        let d = direction[axis];
        let p = origin[axis];
        let size = cloud.les_size[axis];
        if abs(d) < 1e-8 {
            if p < 0.0 || p > size {
                return vec2<f32>(0.0);
            }
        } else {
            let a = -p / d;
            let b = (size - p) / d;
            near = max(near, min(a, b));
            far = min(far, max(a, b));
        }
    }
    return select(vec2<f32>(0.0), vec2<f32>(near, far), far > near);
}

fn les_sample(p: vec3<f32>) -> f32 {
    // The box contains three empty source cells on each side.
    return textureSampleLevel(les_extinction, les_sampler, p / cloud.les_size.xyz, 0.0).r;
}

fn les_voxel_step(direction: vec3<f32>) -> f32 {
    let grid = vec3<f32>(textureDimensions(les_extinction, 0)) / cloud.les_size.xyz;
    return inverseSqrt(dot(direction * grid, direction * grid));
}

fn les_optical_depth(p: vec3<f32>, direction: vec3<f32>, spacing: f32) -> vec2<f32> {
    let span = les_span(p, direction, 1e9);
    let extent = span.y - span.x;
    if extent <= 0.0 {
        return vec2<f32>(0.0);
    }
    let count = u32(ceil(extent / (spacing * les_voxel_step(direction))));
    let step = extent / f32(count);
    var optical = 0.0;
    for (var i = 0u; i < count; i += 1u) {
        let distance = span.x + (f32(i) + 0.5) * step;
        optical += les_sample(p + direction * distance) * step;
    }
    return vec2<f32>(optical, f32(count));
}
