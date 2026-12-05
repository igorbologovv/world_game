// Optical depth toward the sun and the zenith through each LES shape of the
// fair-weather cumulus atlas. Instances only translate and uniformly scale a
// shape, so one table serves every instance: multiply by the instance scale.

struct FairShape {
    // Atlas texel origin; w: extinction (1/m) of an atlas value of 1.
    origin: vec4<f32>,
    // Padded size in texels; w: liquid depth (m).
    size: vec4<f32>,
}

struct LightParams {
    // Sun in shape axes (east, north, up); w: voxel edge (m).
    sun: vec4<f32>,
    // First and end layer of this dispatch, packing band count.
    range: vec4<u32>,
    bands: array<vec4<u32>, 2>,
}

@group(0) @binding(0) var atlas: texture_3d<f32>;
@group(0) @binding(1) var atlas_sampler: sampler;
@group(0) @binding(2) var output: texture_storage_3d<rgba16float, write>;
@group(0) @binding(3) var<storage, read> shapes: array<FairShape>;
@group(0) @binding(4) var<storage, read> owners: array<u32>;
@group(0) @binding(5) var<uniform> params: LightParams;

// Integrates the atlas from a texel center to the exit of the shape box.
fn optical_depth(shape: FairShape, start: vec3<f32>, direction: vec3<f32>) -> f32 {
    let size = shape.size.xyz;
    let safe = select(direction, vec3<f32>(1e-6), abs(direction) < vec3<f32>(1e-6));
    let exits = (select(vec3<f32>(0.0), size, safe > vec3<f32>(0.0)) - start) / safe;
    let span = max(min(exits.x, min(exits.y, exits.z)), 0.0);
    let count = clamp(u32(ceil(span)), 1u, 128u);
    let step = span / f32(count);
    let dims = vec3<f32>(textureDimensions(atlas));
    var sum = 0.0;
    for (var i = 0u; i < count; i += 1u) {
        let q = start + direction * ((f32(i) + 0.5) * step);
        sum += textureSampleLevel(atlas, atlas_sampler, (shape.origin.xyz + q) / dims, 0.0).r;
    }
    return sum * step * params.sun.w * shape.origin.w;
}

@compute @workgroup_size(8, 8, 1)
fn build_fair_light(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = textureDimensions(atlas);
    let z = params.range.x + id.z;
    if id.x >= dims.x || id.y >= dims.y || z >= params.range.y {
        return;
    }
    var band = 0u;
    for (var i = 1u; i < params.range.z; i += 1u) {
        if z >= params.bands[i / 4u][i % 4u] {
            band = i;
        }
    }
    let owner = owners[(band * dims.y + id.y) * dims.x + id.x];
    var result = vec4<f32>(0.0);
    if owner != 0u {
        let shape = shapes[owner - 1u];
        let local = vec3<f32>(vec3<u32>(id.x, id.y, z)) - shape.origin.xyz + 0.5;
        if local.z < shape.size.z {
            let sun = normalize(params.sun.xyz);
            result = vec4<f32>(
                optical_depth(shape, local, sun),
                optical_depth(shape, local, vec3<f32>(0.0, 0.0, 1.0)),
                0.0, 0.0,
            );
        }
    }
    textureStore(output, vec3<i32>(vec3<u32>(id.x, id.y, z)), result);
}
