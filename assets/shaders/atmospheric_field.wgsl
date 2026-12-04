// The first six layers are thermodynamic columns, the next six detail flow.
// This cache is reconstructed from shared cube-sphere finite elements.
@group(0) @binding(0) var output: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(1) var<storage, read> tiles: array<vec4<u32>>;
@group(0) @binding(2) var<storage, read> faces: array<u32>;
@group(0) @binding(3) var<storage, read> coefficients: array<vec4<f32>>;
@group(0) @binding(4) var<uniform> settings: vec4<u32>;
@group(0) @binding(5) var finer: texture_2d_array<f32>;

fn node(face: u32, xy: vec2<u32>) -> u32 {
    let stride = settings.x + 1u;
    return 2u * faces[(face * stride + xy.y) * stride + xy.x];
}

@compute @workgroup_size(8, 8)
fn reconstruct_atmosphere(@builtin(workgroup_id) job: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let tile = tiles[job.x];
    let pixel = tile.xy + local.xy;
    let size = textureDimensions(output);
    if any(pixel >= size) {
        return;
    }
    let uv = 2.0 * (vec2<f32>(pixel) + 0.5) / vec2<f32>(size) - 1.0;
    let warp = bitcast<f32>(settings.y);
    let xy = (uv * sqrt((1.0 + warp) / (1.0 + warp * uv * uv)) + 1.0) * (0.5 * f32(settings.x));
    let ij = min(vec2<u32>(xy), vec2<u32>(settings.x - 1u));
    let f = xy - vec2<f32>(ij);
    let a = node(tile.z, ij);
    let b = node(tile.z, ij + vec2<u32>(1u, 0u));
    let c = node(tile.z, ij + vec2<u32>(0u, 1u));
    let d = node(tile.z, ij + 1u);
    for (var k = 0u; k < 2u; k += 1u) {
        let value = mix(mix(coefficients[a + k], coefficients[b + k], f.x),
            mix(coefficients[c + k], coefficients[d + k], f.x), f.y);
        textureStore(output, pixel, tile.z + k * 6u, value);
    }
}

@compute @workgroup_size(8, 8)
fn downsample_atmosphere(@builtin(workgroup_id) job: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let tile = tiles[job.x];
    let pixel = tile.xy + local.xy;
    if any(pixel >= textureDimensions(output)) {
        return;
    }
    let p = vec2<i32>(pixel) * 2;
    for (var layer = i32(tile.z); layer < 12; layer += 6) {
        let value = textureLoad(finer, p, layer, 0)
            + textureLoad(finer, p + vec2<i32>(1, 0), layer, 0)
            + textureLoad(finer, p + vec2<i32>(0, 1), layer, 0)
            + textureLoad(finer, p + vec2<i32>(1, 1), layer, 0);
        textureStore(output, pixel, layer, 0.25 * value);
    }
}
