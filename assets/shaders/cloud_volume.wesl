// Tangent-box coordinates in meters, with x and y horizontal and z up.
import super::cloud_view::cloud;

@group(1) @binding(0) var volume_extinction: texture_3d<f32>;
@group(1) @binding(1) var volume_sampler: sampler;

fn volume_direction(direction: vec3<f32>) -> vec3<f32> {
    return (cloud.volume_from_camera * vec4<f32>(direction, 0.0)).xyz;
}

fn volume_eye() -> vec3<f32> {
    return cloud.volume_from_camera[3].xyz;
}

fn volume_span(origin: vec3<f32>, direction: vec3<f32>, limit: f32) -> vec2<f32> {
    var near = 0.0;
    var far = limit;
    for (var axis = 0u; axis < 3u; axis += 1u) {
        let d = direction[axis];
        let p = origin[axis];
        let size = cloud.volume_size[axis];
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

fn volume_sample(p: vec3<f32>) -> f32 {
    // The box includes an empty border on each face.
    return textureSampleLevel(volume_extinction, volume_sampler, p / cloud.volume_size.xyz, 0.0).r;
}

fn volume_voxel_step(direction: vec3<f32>) -> f32 {
    let grid = vec3<f32>(textureDimensions(volume_extinction, 0)) / cloud.volume_size.xyz;
    return inverseSqrt(dot(direction * grid, direction * grid));
}

fn volume_optical_depth(p: vec3<f32>, direction: vec3<f32>, spacing: f32, diffuse: bool) -> vec2<f32> {
    let span = volume_span(p, direction, 1e9);
    let extent = span.y - span.x;
    if extent <= 0.0 {
        return vec2<f32>(0.0);
    }
    let native_count = u32(ceil(extent / (spacing * volume_voxel_step(direction))));
    @if(CLOUD_DISNEY && CLOUD_REFERENCE)
    let count = min(native_count, select(12u, 5u, diffuse) * (cloud.frame.w >> 16u));
    @if(CLOUD_DISNEY && CLOUD_INTEGRATION_V2 && !CLOUD_REFERENCE)
    let count = min(native_count, select(48u, 24u, diffuse));
    @if(CLOUD_DISNEY && !CLOUD_INTEGRATION_V2)
    let count = min(native_count, 28u);
    @if(!CLOUD_DISNEY)
    let count = native_count;
    let step = extent / f32(count);
    var optical = 0.0;
    var start = span.x;
    for (var i = 0u; i < count; i += 1u) {
        @if(CLOUD_DISNEY) {
            // Concentrate the bounded lighting quadrature near the shaded
            // point. At tau 80 the slowest Disney transport term contributes
            // less than 0.0002 of its unattenuated weight.
            let fraction = f32(i + 1u) / f32(count);
            let end = span.x + extent * mix(fraction, fraction * fraction, 0.75);
            optical += volume_sample(p + direction * (0.5 * (start + end))) * (end - start);
            start = end;
            if optical >= 80.0 {
                return vec2<f32>(optical, f32(i + 1u));
            }
        }
        @if(!CLOUD_DISNEY) {
            let distance = span.x + (f32(i) + 0.5) * step;
            optical += volume_sample(p + direction * distance) * step;
        }
    }
    return vec2<f32>(optical, f32(count));
}
