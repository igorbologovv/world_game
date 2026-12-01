import super::cloud_view::{cloud, view_ray, scene_view_depth};

@group(1) @binding(0) var shape_field: texture_3d<f32>;
@group(1) @binding(1) var shape_sampler: sampler;
@group(1) @binding(2) var weather_field: texture_cube<f32>;
@group(1) @binding(3) var weather_sampler: sampler;
@group(1) @binding(4) var air_field: texture_2d<f32>;
@group(1) @binding(5) var air_sampler: sampler;

const LIQUID_EXTINCTION: f32 = 0.0053;
const ICE_EXTINCTION: f32 = 0.00028;
const WEIGHT_CUTOFF: f32 = 0.008;
const MAX_MARCH_STEPS: u32 = 88u;

struct Ray {
    direction: vec3<f32>,
    footprint: f32,
    phase: vec2<f32>,
    jitter: f32,
}

struct Integral {
    radiance: vec3<f32>,
    transmission: f32,
    hit: f32,
}

struct Sample {
    extinction: f32,
    height: f32,
    mass: f32,
}

struct Fragment {
    @location(0) radiance: vec4<f32>,
    @location(1) distances: vec2<f32>,
}

struct SphereLine {
    radius: f32,
    axis: f32,
    impact: f32,
}

fn sphere_line(eye: vec3<f32>, radius: f32, direction: vec3<f32>) -> SphereLine {
    // The cross product avoids subtracting orbital-scale squared lengths.
    return SphereLine(radius, dot(eye, direction), length(cross(eye, direction)));
}

fn sphere_span(line: SphereLine, radius: f32) -> vec2<f32> {
    if line.impact >= radius {
        return vec2<f32>(0.0);
    }
    let root = sqrt((radius - line.impact) * (radius + line.impact));
    let far_root = -line.axis - select(-root, root, line.axis >= 0.0);
    if abs(far_root) < 0.001 {
        return vec2<f32>(0.0);
    }
    // Use the factored product for the other root to retain near-hit precision.
    let near_root = (line.radius - radius) * (line.radius + radius) / far_root;
    return vec2<f32>(min(near_root, far_root), max(near_root, far_root));
}

fn shell_spans(outer: vec2<f32>, inner: vec2<f32>, limit: f32) -> vec4<f32> {
    if outer.y <= 0.0 {
        return vec4<f32>(0.0);
    }
    if inner.y <= 0.0 {
        return vec4<f32>(max(outer.x, 0.0), min(outer.y, limit), 0.0, 0.0);
    }
    return vec4<f32>(max(outer.x, 0.0), min(inner.x, limit), inner.y, min(outer.y, limit));
}

// A spherical wind field keeps the clouds on their planetary shell.
fn rotate_wind(p: vec3<f32>, ice: bool, inverse: bool) -> vec3<f32> {
    let axis = normalize(select(vec3<f32>(0.31, 0.91, -0.27), vec3<f32>(-0.18, 0.96, 0.22), ice));
    let speed = select(8.0, 22.0, ice);
    let angle = cloud.wind_offset.w * speed / cloud.radii.x * select(1.0, -1.0, inverse);
    return p * cos(angle) + cross(axis, p) * sin(angle) + axis * dot(axis, p) * (1.0 - cos(angle));
}

fn wind_position(p: vec3<f32>) -> vec3<f32> {
    let ice = length(p) >= cloud.layers.z - 100.0;
    return rotate_wind(p, ice, true);
}

fn weather(p: vec3<f32>, footprint: f32) -> vec4<f32> {
    let lod = log2(max(1.0, footprint / 17000.0));
    return textureSampleLevel(weather_field, weather_sampler, wind_position(p), lod);
}

fn skew(p: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        dot(p, vec3<f32>(0.36, 0.48, -0.80)),
        dot(p, vec3<f32>(-0.80, 0.60, 0.0)),
        dot(p, vec3<f32>(0.48, 0.64, 0.60)),
    );
}

fn noise(p: vec3<f32>, scale: f32, footprint: f32) -> vec4<f32> {
    let lod = log2(max(1.0, footprint * 64.0 / scale));
    return textureSampleLevel(shape_field, shape_sampler, p / scale, lod);
}

fn active_weather(w: vec4<f32>, ice: bool) -> bool {
    return select(w.x > 0.23, w.z > 0.26, ice);
}

fn liquid_profile(w: vec4<f32>) -> vec2<f32> {
    let convection = smoothstep(0.31, 0.65, w.a + 0.23 * (w.y - 0.5));
    let development = smoothstep(0.16, 0.80, w.y);
    let depth = mix(1170.0 + 710.0 * development, 1850.0 + 1350.0 * development, convection);
    return vec2<f32>(convection, depth);
}

fn density(
    p: vec3<f32>, radius: f32, w: vec4<f32>, profile: vec2<f32>, footprint: f32,
    ice: bool, details: bool, local_mass: f32,
) -> Sample {
    if !active_weather(w, ice) {
        return Sample(0.0, 0.0, -1.0);
    }
    let advected = wind_position(p);
    if ice {
        let height = max(radius - cloud.layers.z, 0.0);
        let h = height / (cloud.layers.w - cloud.layers.z);
        let q = skew(advected) + height * vec3<f32>(1.8, -0.35, 0.6);
        // Thin crystal sheets stretch in the direction of the wind. Shear
        // above the base bends the wisps into trailing filaments.
        let streak = noise(q * vec3<f32>(0.14, 1.0, 0.53), 46000.0, footprint);
        let sheet = smoothstep(0.0, 0.14, h) * (1.0 - smoothstep(0.22 + 0.25 * streak.r, 1.0, h));
        let cover = smoothstep(0.39, 0.83, 0.66 * w.z + 0.46 * streak.g - 0.10 * streak.b);
        return Sample(ICE_EXTINCTION * sheet * cover, h, -1.0);
    }

    // Lift selects between shallow stratocumulus sheets and vertically
    // developed cumulus. Both retain the same spherical condensation base.
    let convection = profile.x;
    let elevation = radius - cloud.layers.x;
    let h = elevation / profile.y;
    if h <= 0.0 || h >= 1.0 {
        return Sample(0.0, saturate(h), -1.0);
    }
    var mass = local_mass;
    if mass < 0.0 {
        mass = noise(advected, 89000.0, footprint).r;
    }
    let threshold = mix(0.69, 0.278, smoothstep(0.19, 0.84, w.x));
    let crown = mix(0.085, 0.16, convection) * h * h;
    let body = 0.55 * mass - threshold - crown;
    // Even full billow density cannot reach the lowest visible edge here.
    if body < -0.52 {
        return Sample(0.0, h, mass);
    }
    // The height profile flattens shallow sheets. A radial offset changes
    // the billow cross-section as the ray climbs through either formation.
    let stretch = mix(0.46, -0.23, convection) * elevation;
    let q = skew(advected - (p / radius) * stretch);
    let billow = noise(q + vec3<f32>(8573.0, 325.0, 2981.0), 8600.0, footprint);
    let cells = (billow.g - 0.48) * mix(0.025, 0.12, convection);
    let pocket = 0.032 * (1.0 - smoothstep(0.27, 0.59, billow.a));
    var body_shape = body + 0.45 * billow.r + cells - pocket;
    var entrainment = billow.a;
    if details && body_shape > -0.026 && footprint < 1690.0 {
        let fine_weight = 1.0 - smoothstep(210.0, 1690.0, footprint);
        let eddy = vec3<f32>(billow.g - 0.5, billow.a - 0.5, billow.b - 0.5) * 740.0;
        let detail = noise(q + vec3<f32>(532.0, 740.0, 891.0) + eddy, 1650.0, footprint);
        let edge = 1.0 - smoothstep(0.035, 0.23, body_shape);
        body_shape -= (0.018 + 0.148 * detail.b) * fine_weight * edge;
        entrainment += (detail.a - 0.48) * (0.72 * fine_weight);
    }

    let condensation = smoothstep(0.004, 0.118, body_shape);
    let interior = mix(0.10, 1.0, smoothstep(0.32, 0.68, entrainment));
    let base = smoothstep(0.0, mix(0.16, 0.22, convection), h);
    let shoulder = mix(0.43, 0.45 + 0.27 * billow.g, convection);
    let top = 1.0 - smoothstep(shoulder, 1.0, h);
    return Sample(LIQUID_EXTINCTION * base * top * condensation * interior, h, mass);
}

fn air_transmission(radius: f32, zenith: f32) -> vec3<f32> {
    let ground = cloud.radii.x;
    let top = cloud.radii.z;
    let r = clamp(radius, ground, top);
    let h = sqrt((top - ground) * (top + ground));
    let rho = sqrt((r - ground) * (r + ground));
    let axis = r * zenith;
    let discriminant = sqrt(max(axis * axis + (top - r) * (top + r), 0.0));
    let distance = select(discriminant - axis, (top - r) * (top + r) / max(discriminant + axis, 1.0), axis > 0.0);
    let uv = vec2<f32>((distance - (top - r)) / (rho + h - (top - r)), rho / h);
    return textureSampleLevel(air_field, air_sampler, uv, 0.0).rgb;
}

fn hg(cosine: f32, g: f32) -> f32 {
    let denominator = 1.0 + g * g - 2.0 * g * cosine;
    return (1.0 - g * g) / (12.566371 * denominator * sqrt(denominator));
}

fn shadow_span(
    p: vec3<f32>, range: vec2<f32>, footprint: f32, local_weather: vec4<f32>,
    local_profile: vec2<f32>, local_mass: f32, ice: bool,
) -> f32 {
    let span = range.y - range.x;
    if span <= 0.0 {
        return 0.0;
    }
    let count = select(select(3u, 2u, footprint > 450.0), 1u, ice);
    var optical_depth = 0.0;
    var start = range.x;
    for (var i = 1u; i <= count; i += 1u) {
        let fraction = f32(i) / f32(count);
        let finish = range.x + span * fraction * fraction;
        let step_size = finish - start;
        let distance = start + step_size * 0.5;
        let q = p + cloud.sun.xyz * distance;
        let width = max(footprint, step_size * 0.55);
        // The weather texels span kilometers. Nearby light taps can reuse
        // the view sample's weather while still evaluating 3D density.
        var w = local_weather;
        var mass = local_mass;
        var profile = local_profile;
        if distance > 2200.0 {
            w = weather(q, width);
            profile = liquid_profile(w);
            mass = -1.0;
        }
        optical_depth += density(q, length(q), w, profile, width, ice, false, mass).extinction * step_size;
        start = finish;
    }
    return optical_depth;
}

fn cached_shadow(p: vec3<f32>, radius: f32, sample: Sample, footprint: f32, w: vec4<f32>, profile: vec2<f32>) -> f32 {
    let sun = cloud.sun.xyz;
    let zenith = dot(p / radius, sun);
    let ground = cloud.radii.x;
    let horizon = -sqrt(max((radius - ground) * (radius + ground), 0.0)) / radius;
    if zenith < horizon - 0.0047 { return 0.0; }
    let sun_line = sphere_line(p, radius, sun);
    let local_top = cloud.layers.x + profile.y + 180.0;
    let liquid_top = select(cloud.layers.y, min(cloud.layers.y, local_top), zenith > 0.60);
    let liquid_exit = sphere_span(sun_line, liquid_top);
    let ice_exit = sphere_span(sun_line, cloud.layers.w);
    let ice_base = sphere_span(sun_line, cloud.layers.z);
    // In daylight the sun ray climbs monotonically through both decks.
    // Near the terminator it can enter the same deck on both sides of the tangent.
    var liquid = vec4<f32>(0.0, min(liquid_exit.y, 45000.0), 0.0, 0.0);
    var ice = vec4<f32>(max(ice_base.y, 0.0), min(ice_exit.y, 45000.0), 0.0, 0.0);
    if zenith < 0.0 {
        liquid = shell_spans(liquid_exit, sphere_span(sun_line, cloud.layers.x), 45000.0);
        ice = shell_spans(ice_exit, ice_base, 45000.0);
    }
    var optical = shadow_span(p, liquid.xy, footprint, w, profile, sample.mass, false)
        + shadow_span(p, ice.xy, footprint, w, profile, -1.0, true);
    if zenith < 0.0 {
        optical += shadow_span(p, liquid.zw, footprint, w, profile, sample.mass, false)
            + shadow_span(p, ice.zw, footprint, w, profile, -1.0, true);
    }
    return optical;
}

fn scattered_light(
    p: vec3<f32>, radius: f32, sample: Sample, optical: f32,
    phase: vec2<f32>,
) -> vec3<f32> {
    let sun = cloud.sun.xyz;
    let zenith = dot(p / radius, sun);
    let ground = cloud.radii.x;
    let horizon = -sqrt(max((radius - ground) * (radius + ground), 0.0)) / radius;
    let daylight = smoothstep(horizon - 0.0047, horizon + 0.0047, zenith);
    let sky = smoothstep(horizon - 0.13, 0.27, zenith);
    let ambient = mix(vec3<f32>(0.0018, 0.003, 0.006), vec3<f32>(0.034, 0.041, 0.051), sky)
        * mix(0.74, 1.39, sample.height);
    let ground_bounce = 0.011 * smoothstep(0.0, 0.55, zenith) * (1.0 - sample.height);
    let sun_rgb = cloud.sunlight.rgb;
    if daylight < 0.001 {
        return sun_rgb * ambient;
    }

    let direct = sun_rgb * air_transmission(radius, max(zenith, horizon)) * daylight;
    let beam = exp(-optical);
    // The narrow single-scattering lobe is visible at backlit edges.
    // Broader, less attenuated orders carry light into the interior.
    let diffuse = exp(-0.30 * optical);
    let multiple = (0.113 + phase.y) * diffuse * (1.0 - beam);
    let sky_fill = ambient * (0.64 + 0.36 * diffuse);
    return sun_rgb * (sky_fill + ground_bounce) + direct * (beam * phase.x + multiple);
}

// Shared analytic volume kernels and weather-driven optical fields.
struct CloudPoint {
    center_radius: vec4<f32>,
    light_density: vec4<f32>,
    axis_height: vec4<f32>,
}
const TILE_EDGE: u32 = 8u;
const TILE_CAPACITY: u32 = 256u;
const POINT_LIMIT: u32 = 262144u;
fn half_size() -> vec2<u32> { return (cloud.viewport.zw + 1u) / 2u; }
fn tile_size() -> vec2<u32> { return (half_size() + TILE_EDGE - 1u) / TILE_EDGE; }
fn tile_base(tile: vec2<u32>) -> u32 {
    return 2u + (tile.y * tile_size().x + tile.x) * (TILE_CAPACITY + 1u);
}

@group(2) @binding(0) var<storage, read_write> points: array<CloudPoint>;
@group(2) @binding(1) var<storage, read_write> tiles: array<atomic<u32>>;

// A record is 20 bytes. Only one invocation may claim a current slot;
// the previous table is never modified during this dispatch.
struct OpticalRecord {
    key: atomic<u32>,
    epoch: u32,
    extinction: f32,
    height: f32,
    shadow: f32,
}
@group(2) @binding(2) var<storage, read_write> optical_previous: array<OpticalRecord>;
@group(2) @binding(3) var<storage, read_write> optical_current: array<OpticalRecord>;
const OPTICAL_CACHE_MASK: u32 = 262143u;

fn cache_slot(key: u32) -> u32 {
    var h = (key ^ (key >> 16u)) * 0x7feb352du;
    h = (h ^ (h >> 15u)) * 0x846ca68bu;
    return (h ^ (h >> 16u)) & OPTICAL_CACHE_MASK;
}

fn optical_sample(key: u32, p: vec3<f32>, radius: f32, spacing: f32, extent: f32, ice: bool) -> vec3<f32> {
    let slot = cache_slot(key);
    let epoch = cloud.frame.z;
    var value = vec3<f32>(0.0);
    if atomicLoad(&optical_previous[slot].key) == key && optical_previous[slot].epoch == epoch {
        value = vec3<f32>(optical_previous[slot].extinction, optical_previous[slot].height, optical_previous[slot].shadow);
    } else {
        let w = weather(p, spacing);
        if active_weather(w, ice) {
            let profile = liquid_profile(w);
            let sample = density(p, radius, w, profile, extent * 0.45, ice, true, -1.0);
            value = vec3<f32>(sample.extinction, sample.height, 0.0);
            if sample.extinction >= 0.000002 {
                value.z = cached_shadow(p, radius, sample, extent * 0.5, w, profile);
            }
        }
    }
    // A collision only loses caching, never changes the computed result.
    let claim = atomicCompareExchangeWeak(&optical_current[slot].key, 0u, key);
    if claim.exchanged {
        optical_current[slot].epoch = epoch;
        optical_current[slot].extinction = value.x;
        optical_current[slot].height = value.y;
        optical_current[slot].shadow = value.z;
    }
    return value;
}

fn cube_dir(face: u32, uv: vec2<f32>) -> vec3<f32> {
    switch face {
        case 0u: { return normalize(vec3<f32>(1.0, -uv.y, -uv.x)); }
        case 1u: { return normalize(vec3<f32>(-1.0, -uv.y, uv.x)); }
        case 2u: { return normalize(vec3<f32>(uv.x, 1.0, uv.y)); }
        case 3u: { return normalize(vec3<f32>(uv.x, -1.0, -uv.y)); }
        case 4u: { return normalize(vec3<f32>(uv.x, -uv.y, 1.0)); }
        default: { return normalize(vec3<f32>(-uv.x, -uv.y, -1.0)); }
    }
}

fn random01(i: u32) -> f32 {
    var h = i ^ (i >> 16u);
    h = h * 0x7feb352du;
    h = (h ^ (h >> 15u)) * 0x846ca68bu;
    return f32((h ^ (h >> 16u)) >> 8u) / 16777216.0;
}

struct Bounds { low: vec2<u32>, high: vec2<u32>, valid: bool }
fn bounds(center: vec3<f32>, radius: f32) -> Bounds {
    let v = (transpose(cloud.planet_from_view) * vec4<f32>(center - cloud.eye.xyz, 0.0)).xyz;
    let d = -v.z;
    let size = tile_size();
    let empty = Bounds(vec2<u32>(0u), vec2<u32>(0u), false);
    if d + radius <= 0.01 { return empty; }
    // A conservative enclosing sphere bounds the projected ellipsoid.
    if d <= radius + 1.0 {
        return Bounds(vec2<u32>(0u), size - 1u, true);
    }
    let f = 1.0 / vec2<f32>(cloud.view_from_clip[0].x, cloud.view_from_clip[1].y);
    let center_ndc = v.xy / d * f;
    let extent = radius * (vec2<f32>(1.0) + abs(v.xy) / d) / (d - radius) * abs(f);
    let lo = (center_ndc - extent) * 0.5 + 0.5;
    let hi = (center_ndc + extent) * 0.5 + 0.5;
    if any(hi < vec2<f32>(0.0)) || any(lo > vec2<f32>(1.0)) { return empty; }
    let a = clamp(vec2<f32>(lo.x, 1.0 - hi.y), vec2<f32>(0.0), vec2<f32>(1.0));
    let b = clamp(vec2<f32>(hi.x, 1.0 - lo.y), vec2<f32>(0.0), vec2<f32>(1.0));
    return Bounds(min(vec2<u32>(a * vec2<f32>(half_size())) / TILE_EDGE, size - 1u),
                  min(vec2<u32>(b * vec2<f32>(half_size())) / TILE_EDGE, size - 1u), true);
}

fn emit_point(face: u32, uv: vec2<f32>, grid: f32, layer: u32, stack: u32, ice: bool, seed: u32, weight: f32, optical_key: u32) {
    let base = select(cloud.layers.x, cloud.layers.z, ice);
    let top = select(cloud.layers.y, cloud.layers.w, ice);
    let dh = (top - base) / f32(stack);
    let direction = cube_dir(face, uv);
    let radius = base + (f32(layer) + 0.5 + 0.22 * (random01(seed) - 0.5)) * dh;
    let p = rotate_wind(direction * radius, ice, false);
    let spacing = 2.0 * radius / grid / sqrt(1.0 + dot(uv, uv));
    let horizontal = spacing * 0.95;
    let vertical = dh * 1.05;
    let extent = max(horizontal, vertical);
    let eye_delta = p - cloud.eye.xyz;
    let distance = length(eye_delta);
    // Planet occlusion: ignore a point only when its whole support is hidden.
    let axis = dot(cloud.eye.xyz, eye_delta / max(distance, 1.0));
    let impact = length(cross(cloud.eye.xyz, eye_delta / max(distance, 1.0)));
    let ground = cloud.radii.x - extent;
    if axis < 0.0 && impact < ground {
        let near_ground = -axis - sqrt(max(0.0, ground * ground - impact * impact));
        if near_ground < distance - extent { return; }
    }
    let rect = bounds(p, extent);
    if !rect.valid { return; }
    let optical = optical_sample(optical_key, p, radius, spacing, extent, ice);
    let sample = Sample(optical.x, optical.y, -1.0);
    if sample.extinction < 0.000002 { return; }
    // A compact quartic ellipsoid integrates to 32*pi/105 times a*b*c.
    // Normalize by the cubemap cell volume, preserving integrated optical mass.
    let area = 4.0 * radius * radius / (grid * grid * pow(1.0 + dot(uv, uv), 1.5));
    let extinction = weight * sample.extinction * area * dh / (0.95744 * horizontal * horizontal * vertical);
    let cosine = dot(eye_delta / max(distance, 1.0), cloud.sun.xyz);
    let phase = vec2<f32>(
        0.47 * hg(cosine, 0.72) + 0.29 * hg(cosine, 0.88) + 0.18 * hg(cosine, -0.42) + 0.00478,
        0.34 * hg(cosine, 0.43));
    let light = scattered_light(p, radius, sample, optical.z, phase);
    let index = atomicAdd(&tiles[0], 1u);
    if index >= POINT_LIMIT { atomicStore(&tiles[1], 1u); return; }
    points[index] = CloudPoint(vec4<f32>(eye_delta, horizontal),
        vec4<f32>(light, extinction), vec4<f32>(normalize(p), vertical));
    for (var y = rect.low.y; y <= rect.high.y; y += 1u) {
        for (var x = rect.low.x; x <= rect.high.x; x += 1u) {
            let offset = tile_base(vec2<u32>(x, y));
            let slot = atomicAdd(&tiles[offset], 1u);
            if slot < TILE_CAPACITY { atomicStore(&tiles[offset + 1u + slot], index); }
        }
    }
}

@compute @workgroup_size(64, 1, 1)
fn prepare_points(@builtin(global_invocation_id) id: vec3<u32>) {
    let cell = id.x;
    if cell >= 24576u || id.y >= 2u { return; }
    let face = cell / 4096u;
    let xy = vec2<u32>(cell % 64u, (cell / 64u) % 64u);
    let ice = id.y == 1u;
    let uv = (vec2<f32>(xy) + 0.5) * (2.0 / 64.0) - 1.0;
    let r = select((cloud.layers.x + cloud.layers.y) * 0.5, (cloud.layers.z + cloud.layers.w) * 0.5, ice);
    let parent = rotate_wind(cube_dir(face, uv) * r, ice, false);
    let parent_extent = 2.0 * r / 64.0 * 1.8 + (cloud.layers.w - cloud.layers.x);
    let delta = parent - cloud.eye.xyz;
    let distance = length(delta);
    if distance > parent_extent && cloud.eye.w > cloud.radii.x {
        let dir = delta / distance;
        let axis = dot(cloud.eye.xyz, dir);
        let impact = length(cross(cloud.eye.xyz, dir));
        let ground = cloud.radii.x - parent_extent;
        if ground > 0.0 && axis < 0.0 && impact < ground {
            let near_ground = -axis - sqrt(max(0.0, ground * ground - impact * impact));
            if near_ground < distance - parent_extent { return; }
        }
    }
    if !bounds(parent, parent_extent).valid { return; }
    // Smoothly fade spatial levels by overlapping optical mass instead of
    // changing the population at a single distance (see level_weight below).
    let fine = 1.0 - smoothstep(4500.0, 8500.0, distance);
    let medium = 1.0 - smoothstep(17000.0, 28000.0, distance);
    for (var lod = 0u; lod < 3u; lod += 1u) {
        let weight = select(select(1.0 - medium, medium * (1.0 - fine), lod == 1u), fine, lod == 2u);
        if weight <= 0.001 { continue; }
        let sub = 1u << (lod * 2u);
        // Keep upper-deck wisps less expensive.
        let actual = select(sub, min(sub, 4u), ice);
        let grid = f32(64u * actual);
        let stack = select(select(4u, 6u, lod == 1u), 12u, lod == 2u);
        let count = select(stack, 3u, ice);
        for (var y = 0u; y < actual; y += 1u) {
            for (var x = 0u; x < actual; x += 1u) {
                let key = cell * 65537u + y * 257u + x * 17u + lod * 7919u + id.y * 101u;
                let jitter = vec2<f32>(random01(key), random01(key ^ 0x94d049bbu)) - 0.5;
                let coord = (vec2<f32>(xy * actual + vec2<u32>(x, y)) + 0.5 + jitter * 0.35) * (2.0 / grid) - 1.0;
                for (var z = 0u; z < count; z += 1u) {
                    // Stable, collision-free logical id, independent of camera or time.
                    // Per parent: 4 coarse, 96 medium, 3072 fine slots.
                    let local = select(select(0u, 4u, lod == 1u), 100u, lod == 2u)
                        + (y * actual + x) * count + z;
                    let optical_key = 1u + (cell + id.y * 24576u) * 4096u + local;
                    emit_point(face, coord, grid, z, count, ice, key + z * 37u, weight, optical_key);
                }
            }
        }
    }
}
