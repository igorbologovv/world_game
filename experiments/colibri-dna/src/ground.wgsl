struct GroundVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) ndc: vec2<f32>,
}

@vertex
fn vs_ground(@builtin(vertex_index) i: u32) -> GroundVertex {
    let xy = array<vec2<f32>, 3>(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.))[i];
    return GroundVertex(vec4(xy, 0., 1.), xy);
}

struct GroundPixel {
    @builtin(frag_depth) depth: f32,
    @location(0) color: vec4<f32>,
}

@fragment
fn fs_ground(input: GroundVertex) -> GroundPixel {
    let h = frame.inverse_view_proj * vec4(input.ndc, 1., 1.);
    let ray = normalize(h.xyz / h.w - frame.eye.xyz);
    var color = sky(ray);
    var depth = 0.;
    let t = -frame.eye.y / select(ray.y, 0.000001, abs(ray.y) < 0.000001);
    if t >= 0.1 && t < 14000. {
        let p = frame.eye.xyz + ray * t;
        let clip = frame.view_proj * vec4(p, 1.);
        depth = clamp(clip.z / clip.w, 0., 1.);
        let grid = abs(fract(p.xz / 24. + 0.5) - 0.5) * 24.;
        let on_grid = 1. - smoothstep(0.02, 0.13 + t * 0.00065, min(grid.x, grid.y));
        let surface = mix(vec3(0.16, 0.19, 0.142), vec3(0.205, 0.238, 0.177), on_grid * 0.46);
        color = mix(surface * sun_visibility(p), sky(vec3(0.)), 1. - exp(-t * 0.00025));
    }
    return GroundPixel(depth, vec4(color, 1.));
}
