import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
import super::cloud_view::{cloud, view_ray, scene_view_depth, NO_OCCLUDER, orbital_cloud_weight};

@group(1) @binding(0) var cloud_radiance: texture_2d<f32>;
@group(1) @binding(1) var cloud_distances: texture_2d<f32>;

fn shell_entry_depth(uv: vec2<f32>, eye: vec3<f32>) -> f32 {
    let ray = view_ray(uv);
    let radius = cloud.layers.w;
    let axis = dot(eye, ray);
    let impact = length(cross(eye, ray));
    if axis >= 0.0 || impact >= radius {
        return 0.0;
    }

    let root = sqrt((radius - impact) * (radius + impact));
    let entry = (cloud.eye.w - radius) * (cloud.eye.w + radius) / (-axis + root);
    return entry * -ray.z;
}

@fragment
fn upscale_clouds(input: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(cloud_radiance));
    let subpixel = input.uv * vec2<f32>(size) - 0.5;
    let corner = vec2<i32>(floor(subpixel));
    let f = fract(subpixel);
    let orbital = orbital_cloud_weight();
    @if(CLOUD_DIAGNOSTICS)
    if cloud.frame.z == 6u {
        let pixel = min(vec2<i32>(input.uv * vec2<f32>(size)), size - 1);
        return textureLoad(cloud_radiance, pixel, 0);
    }
    // At orbit the half-resolution cloud image already has analytic shell
    // occlusion. Reapplying discontinuous scene-depth gates here creates
    // scanline/rectangular dropouts and hard alpha edges.
    var continuous_only = orbital >= 1.0;
    @if(CLOUD_DIAGNOSTICS && !CLOUD_REFERENCE)
    continuous_only = continuous_only || (cloud.frame.w & 32u) != 0u;
    @if(CLOUD_DIAGNOSTICS)
    continuous_only = continuous_only || (cloud.frame.z != 0u && cloud.frame.z != 5u);
    if continuous_only {
        let p00 = clamp(corner, vec2<i32>(0), size - 1);
        let p10 = clamp(corner + vec2<i32>(1, 0), vec2<i32>(0), size - 1);
        let p01 = clamp(corner + vec2<i32>(0, 1), vec2<i32>(0), size - 1);
        let p11 = clamp(corner + vec2<i32>(1, 1), vec2<i32>(0), size - 1);
        let a = mix(textureLoad(cloud_radiance, p00, 0), textureLoad(cloud_radiance, p10, 0), f.x);
        let b = mix(textureLoad(cloud_radiance, p01, 0), textureLoad(cloud_radiance, p11, 0), f.x);
        return mix(a, b, f.y);
    }
    let scene = scene_view_depth(input.uv);
    let shell_gap = max(cloud.eye.w - cloud.layers.w, 0.0);
    let cloud_texel = 2.0 * max(cloud.view_from_clip[0].x / f32(size.x),
        cloud.view_from_clip[1].y / f32(size.y));
    let curvature = smoothstep(300.0, 1000.0, shell_gap * cloud_texel);
    var eye_in_view = vec3<f32>(0.0);
    var shell = 0.0;
    if curvature > 0.0 {
        eye_in_view = (transpose(cloud.planet_from_view) * vec4<f32>(cloud.eye.xyz, 0.0)).xyz;
        shell = shell_entry_depth(input.uv, eye_in_view);
    }
    var color = vec4<f32>(0.0);
    var total = 0.0;
    var continuous = vec4<f32>(0.0);
    for (var y = 0; y <= 1; y += 1) {
        for (var x = 0; x <= 1; x += 1) {
            let p = clamp(corner + vec2<i32>(x, y), vec2<i32>(0), size - 1);
            var distances = textureLoad(cloud_distances, p, 0).xy;
            let bilinear = select(1.0 - f.x, f.x, x == 1) * select(1.0 - f.y, f.y, y == 1);

            // Across a coarse orbital texel the shell can recede by several
            // kilometers. Align the tap's depth to the destination ray before
            // comparing it to the full-resolution foreground.
            if shell > 0.0 && (distances.x > 0.0 || distances.y < NO_OCCLUDER) {
                let uv = (vec2<f32>(p) + 0.5) / vec2<f32>(size);
                let tap_shell = shell_entry_depth(uv, eye_in_view);
                if tap_shell > 0.0 {
                    let shift = (shell - tap_shell) * curvature;
                    if distances.x > 0.0 { distances.x += shift; }
                    if distances.y < NO_OCCLUDER { distances.y += shift; }
                }
            }
            let separation = abs(scene - distances.y);
            let near_depth = min(scene, distances.y);
            let same_surface = 1.0 - smoothstep(12.0 + near_depth * 0.012, 94.0 + near_depth * 0.06, separation);
            @if(!CLOUD_INTEGRATION_V2)
            let visible = distances.x <= scene;
            @if(!CLOUD_INTEGRATION_V2)
            let consistent = same_surface > 0.0 || min(near_depth, distances.x) == distances.x;
            @if(!CLOUD_INTEGRATION_V2)
            let weight = bilinear * select(0.0, mix(0.30, 1.0, same_surface), visible && consistent);

            // Clouds well in front of both scene samples can be filtered
            // across a terrain edge. A cloud behind the full-resolution
            // foreground can only contribute a clear tap.
            @if(CLOUD_INTEGRATION_V2)
            let foreground = select(0.0, smoothstep(0.0,
                clamp(cloud_texel * distances.x, 6.0, 450.0), near_depth - distances.x), distances.x > 0.0);
            @if(CLOUD_INTEGRATION_V2)
            let weight = bilinear * max(same_surface, foreground);
            let tap = textureLoad(cloud_radiance, p, 0);
            @if(!CLOUD_INTEGRATION_V2)
            color += tap * weight;
            @if(CLOUD_INTEGRATION_V2)
            color += select(tap, vec4<f32>(0.0), distances.x > scene) * weight;
            continuous += tap * bilinear;
            total += weight;
        }
    }
    return mix(color / max(total, 1e-4), continuous, orbital);
}
