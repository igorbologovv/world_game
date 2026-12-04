@group(0) @binding(0) var color: texture_2d<f32>;
@group(0) @binding(1) var depth: texture_2d<f32>;
@group(0) @binding(2) var<storage, read> tiles: array<u32>;

struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec3<f32>,
}

@vertex fn vs(@builtin(vertex_index) id: u32) -> Vertex {
    let size = textureDimensions(depth);
    let tile_width = (size.x + 7u) / 8u;
    let tile = tiles[id / 64u];
    let pixel = vec2<u32>(tile % tile_width, tile / tile_width) * 8u
        + vec2<u32>(id % 8u, (id % 64u) / 8u);
    if any(pixel >= size) { return Vertex(vec4<f32>(2.0, 2.0, 0.0, 1.0), vec3<f32>(0.0)); }
    let d = textureLoad(depth, vec2<i32>(pixel), 0).x;
    if d == 0.0 { return Vertex(vec4<f32>(2.0, 2.0, 0.0, 1.0), vec3<f32>(0.0)); }
    let xy = (vec2<f32>(pixel) + 0.5) / vec2<f32>(size) * vec2<f32>(2.0, -2.0)
        + vec2<f32>(-1.0, 1.0);
    return Vertex(vec4<f32>(xy, d, 1.0), textureLoad(color, vec2<i32>(pixel), 0).rgb);
}

@fragment fn fs(v: Vertex) -> @location(0) vec4<f32> {
    return vec4<f32>(v.color, 1.0);
}
