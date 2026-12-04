@group(0) @binding(0) var<uniform> viewport: vec4<f32>;
@group(0) @binding(1) var panel: texture_2d<f32>;

struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs(@builtin(vertex_index) i: u32) -> Vertex {
    let uv = array<vec2<f32>, 6>(
        vec2(0., 0.), vec2(1., 0.), vec2(0., 1.),
        vec2(0., 1.), vec2(1., 0.), vec2(1., 1.)
    )[i];
    let pixel = vec2(12., 12.) + uv * viewport.zw;
    let clip = pixel / viewport.xy * vec2(2., -2.) + vec2(-1., 1.);
    return Vertex(vec4(clip, 0., 1.), uv);
}

@fragment
fn fs(input: Vertex) -> @location(0) vec4<f32> {
    return textureLoad(panel, vec2<i32>(input.uv * viewport.zw), 0);
}
