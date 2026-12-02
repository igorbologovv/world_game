struct Tier {
    range: vec4<u32>,
    density: vec4<u32>,
}

struct Frame {
    view_proj: mat4x4<f32>,
    inverse_view_proj: mat4x4<f32>,
    light_proj: mat4x4<f32>,
    eye: vec4<f32>,
    sun: vec4<f32>,
    viewport: vec4<f32>,
    flags: vec4<u32>, // culling, textures, depth shadow, debug
    detail: vec4<u32>, // normal-map shading
    planes: array<vec4<f32>, 5>,
    tiers: array<Tier, 5>,
}

struct Cylinder {
    start: vec4<f32>,
    end: vec4<f32>,
    frames: vec4<u32>,
    uv: vec4<f32>,
    options: vec4<u32>, // signed repeat, end caps, sphere flag, material
}

struct Placement {
    offset: vec4<f32>,
    rotation: vec4<f32>,
}

struct Job {
    tree: u32,
    cylinder: u32,
}

@group(0) @binding(0) var<uniform> frame: Frame;

fn rotate(v: vec3<f32>, p: Placement) -> vec3<f32> {
    let c = p.rotation.x;
    let s = p.rotation.y;
    return vec3(c * v.x + s * v.z, v.y, c * v.z - s * v.x);
}

fn world(v: vec3<f32>, p: Placement) -> vec3<f32> {
    return p.offset.xyz + rotate(v, p) * p.offset.w;
}

fn triangle_corner(index: u32) -> vec2<f32> {
    return array<vec2<f32>, 6>(
        vec2(-1., -1.), vec2(1., -1.), vec2(-1., 1.),
        vec2(-1., 1.), vec2(1., -1.), vec2(1., 1.)
    )[index];
}
