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
    let ground = ground_site(input.ndc);
    var visibility = 1.;
    if ground.depth > 0. {
        visibility = sun_visibility(ground.world);
    }
    return GroundPixel(ground.depth, vec4(ground_color(ground, visibility), 1.));
}
