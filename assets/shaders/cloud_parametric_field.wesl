// Compact polynomial kernels and a conservative index in unsheared cloud space.

const GRID: u32 = 12u;

struct Morphology {
    dimensions: vec4<f32>,
    weather: vec4<f32>,
    noise: vec4<f32>,
    grid_min: vec4<f32>,
    grid_scale: vec4<f32>,
    cells: array<vec2<u32>, 1728>,
    records: array<vec4<u32>>,
}

@if(CLOUD_LIGHT_CACHE_BUILD)
@group(0) @binding(0) var turbulence: texture_3d<f32>;
@if(CLOUD_LIGHT_CACHE_BUILD)
@group(0) @binding(1) var turbulence_sampler: sampler;
@if(CLOUD_LIGHT_CACHE_BUILD)
@group(0) @binding(6) var<storage, read> morphology: Morphology;
@if(!CLOUD_LIGHT_CACHE_BUILD)
@group(1) @binding(0) var turbulence: texture_3d<f32>;
@if(!CLOUD_LIGHT_CACHE_BUILD)
@group(1) @binding(1) var turbulence_sampler: sampler;
@if(!CLOUD_LIGHT_CACHE_BUILD)
@group(1) @binding(6) var<storage, read> morphology: Morphology;

// grid_min.w is an opt-in transport mode: 0 = original morphology,
// 1 = additive kernels / analytic light paths, 2 = same field / sampled light.
fn parametric_sample_in_box(p: vec3<f32>, box_size: vec3<f32>) -> f32 {
    let dimensions = morphology.dimensions;
    // The highest possible downward shift of the condensation ramp is 8 m.
    if p.z <= dimensions.z - 8.0 {
        return 0.0;
    }
    let h = (p.z - dimensions.z) / dimensions.y;
    let t = clamp(h, 0.0, 1.15);
    let q = vec3<f32>(
        (p.xy - 0.5 * box_size.xy) / dimensions.x - morphology.weather.xy * t * (0.32 + 0.68 * t),
        h,
    );
    let grid = (q - morphology.grid_min.xyz) * morphology.grid_scale.xyz;
    if any(grid < vec3<f32>(0.0)) || any(grid >= vec3<f32>(f32(GRID))) {
        return 0.0;
    }
    let cell = vec3<u32>(grid);
    let range = morphology.cells[cell.x + GRID * (cell.y + GRID * cell.z)];
    var mass = 0.0;
    for (var i = range.x; i < range.y; i += 1u) {
        let at = morphology.records[i / 4u][i % 4u];
        let center = bitcast<vec4<f32>>(morphology.records[at]);
        let inverse_radius = bitcast<vec4<f32>>(morphology.records[at + 1u]);
        let axis = bitcast<vec4<f32>>(morphology.records[at + 2u]).xy;
        let d = q - center.xyz;
        let e = vec3<f32>(dot(d.xy, axis), dot(d.xy, vec2<f32>(-axis.y, axis.x)), d.z) * inverse_radius.xyz;
        let k = max(0.0, 1.0 - dot(e, e));
        mass += center.w * k * k;
    }

    if morphology.grid_min.w > 0.0 {
        // The additive experiment deliberately omits threshold, ramp and
        // turbulence. The hard base clip is also used by the line integral.
        if p.z < dimensions.z {
            return 0.0;
        }
        return dimensions.w * (1.0 - 0.50 * morphology.weather.w) * mass;
    }

    if mass <= 0.085 {
        return 0.0;
    }
    let age = morphology.weather.w;
    let dry = morphology.weather.z;
    var threshold = 0.202 + 0.095 * age;
    var base = 0.0;
    var interior = 1.0;
    var mist = 0.0;
    if morphology.noise.w > 0.0 {
        // Sample the same seeded coordinates from every view. Fine structure
        // only modulates an existing envelope and fades into the dense core.
        let coord = vec3<f32>(q.xy * dimensions.x, h * dimensions.y);
        let broad = textureSampleLevel(turbulence, turbulence_sampler, coord / 860.0 + morphology.noise.xyz, 0.0);
        let fine = textureSampleLevel(turbulence, turbulence_sampler, coord / 280.0 + morphology.noise.zxy, 0.0);
        let edge = 1.0 - smoothstep(0.32, 1.06, mass);
        let detail = 0.49 * broad.y + 0.31 * fine.y + 0.20 * fine.x;
        threshold = max(0.11, threshold + dry * edge * (0.98 * (0.54 - detail) + 0.20 * (fine.z - 0.44)));
        base = 16.0 * (broad.w - 0.49);
        interior = 0.92 + 0.16 * fine.w;
        mist = 0.046 * smoothstep(0.085, 0.23, mass)
            * (1.0 - smoothstep(0.20, 0.46, mass)) * smoothstep(0.46, 0.74, detail);
    }
    let condensate = smoothstep(0.0, 0.16, mass - threshold);
    let base_ramp = smoothstep(base, base + 26.0 + 74.0 * age, p.z - dimensions.z);
    return dimensions.w * (condensate * interior + mist) * base_ramp * (1.0 - 0.50 * age);
}

