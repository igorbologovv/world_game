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
const TILE_CAPACITY: u32 = 512u;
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
// Tangent planes of the ellipsoid give exact extrema of x/depth and
// y/depth. In particular a horizontal cloud sheet does not acquire a huge
// vertical screen rectangle just because its horizontal radius is large.
fn ratio_bounds(x: f32, d: f32, xx: f32, zz: f32, xz: f32) -> vec2<f32> {
    let a = d * d - zz;
    let mid = x * d - xz;
    let rad = sqrt(max(d * d * xx + x * x * zz - 2.0 * x * d * xz + xz * xz - zz * xx, 0.0));
    return vec2<f32>(mid - rad, mid + rad) / a;
}

fn bounds(center: vec3<f32>, horizontal: f32, vertical: f32) -> Bounds {
    let rotation = transpose(cloud.planet_from_view);
    let v = (rotation * vec4<f32>(center - cloud.eye.xyz, 0.0)).xyz;
    let axis = (rotation * vec4<f32>(normalize(center), 0.0)).xyz;
    let d = -v.z;
    let h2 = horizontal * horizontal;
    let delta = vertical * vertical - h2;
    let xx = h2 + delta * axis.x * axis.x;
    let yy = h2 + delta * axis.y * axis.y;
    let zz = max(h2 + delta * axis.z * axis.z, 1.0);
    let dz = sqrt(zz);
    let size = tile_size();
    let empty = Bounds(vec2<u32>(0u), vec2<u32>(0u), false);
    if d + dz <= 0.01 { return empty; }
    // A volume crossing the near plane can cover the whole screen.
    if d <= dz + 1.0 { return Bounds(vec2<u32>(0u), size - 1u, true); }
    let f = abs(1.0 / vec2<f32>(cloud.view_from_clip[0].x, cloud.view_from_clip[1].y));
    let bx = ratio_bounds(v.x, d, xx, zz, -delta * axis.x * axis.z) * f.x;
    let by = ratio_bounds(v.y, d, yy, zz, -delta * axis.y * axis.z) * f.y;
    let lo = vec2<f32>(bx.x, by.x) * 0.5 + 0.5;
    let hi = vec2<f32>(bx.y, by.y) * 0.5 + 0.5;
    if any(hi < vec2<f32>(0.0)) || any(lo > vec2<f32>(1.0)) { return empty; }
    let low_uv = clamp(vec2<f32>(lo.x, 1.0 - hi.y), vec2<f32>(0.0), vec2<f32>(1.0));
    let high_uv = clamp(vec2<f32>(hi.x, 1.0 - lo.y), vec2<f32>(0.0), vec2<f32>(1.0));
    return Bounds(min(vec2<u32>(low_uv * vec2<f32>(half_size())) / TILE_EDGE, size - 1u),
                  min(vec2<u32>(high_uv * vec2<f32>(half_size())) / TILE_EDGE, size - 1u), true);
}

fn emit_point(face: u32, uv: vec2<f32>, grid: f32, layer: u32, stack: u32, ice: bool, seed: u32, weight: f32, optical_key: u32) {
    let base = select(cloud.layers.x, cloud.layers.z, ice);
    let top = select(cloud.layers.y, cloud.layers.w, ice);
    let dh = (top - base) / f32(stack);
    let direction = cube_dir(face, uv);
    let radius = base + (f32(layer) + 0.5 + 0.22 * (random01(seed) - 0.5)) * dh;
    let p = rotate_wind(direction * radius, ice, false);
    let spacing = 2.0 * radius / grid / sqrt(1.0 + dot(uv, uv));
    let horizontal = spacing * 0.80;
    let vertical = dh * 0.95;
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
    let rect = bounds(p, horizontal, vertical);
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
            if slot < TILE_CAPACITY {
                atomicStore(&tiles[offset + 1u + slot], index);
            } else {
                // A reference frame is preferable to a quilt of incompatible
                // renderers. The resolve sees this flag after compute ends.
                atomicStore(&tiles[1], 1u);
            }
        }
    }
}

// World-aligned cubemap clipmaps. Each level samples a fixed local
// window of integer cells around the advected sub-camera direction.
// Camera translation changes the window, not the position of existing points.
const WINDOW: u32 = 48u;
const LOCAL_CELLS: u32 = WINDOW * WINDOW;
const GLOBAL_CELLS: u32 = 64u * 64u;

fn face_uv(face: u32, p: vec3<f32>) -> vec3<f32> {
    var q = vec3<f32>(0.0);
    switch face {
        case 0u: { q = vec3<f32>(-p.z, -p.y, p.x); }
        case 1u: { q = vec3<f32>(p.z, -p.y, -p.x); }
        case 2u: { q = vec3<f32>(p.x, p.z, p.y); }
        case 3u: { q = vec3<f32>(p.x, -p.z, -p.y); }
        case 4u: { q = vec3<f32>(p.x, -p.y, p.z); }
        default: { q = vec3<f32>(-p.x, -p.y, -p.z); }
    }
    return vec3<f32>(q.xy / max(q.z, 1e-6), q.z);
}

fn level_grid(level: u32) -> u32 {
    switch level {
        case 0u: { return 8192u; }
        case 1u: { return 2048u; }
        case 2u: { return 512u; }
        case 3u: { return 128u; }
        default: { return 64u; }
    }
}

fn level_offset(level: u32) -> u32 {
    // Eight slots per horizontal cell (six liquid, two ice). All levels,
    // faces and layers fit in a collision-free 32-bit logical ID space.
    switch level {
        case 0u: { return 0u; }
        case 1u: { return 3221225472u; }
        case 2u: { return 3422552064u; }
        case 3u: { return 3435134976u; }
        default: { return 3435921408u; }
    }
}

fn level_weight(level: u32, distance: f32, altitude: f32) -> f32 {
    let a = smoothstep(3500.0, 6000.0, distance);
    let b = smoothstep(14000.0, 24000.0, distance);
    let c = smoothstep(56000.0, 96000.0, distance);
    // At ground level the outer local clipmap covers the geometric horizon.
    // The orbital coarse layer is needed once we fly to higher altitudes.
    let d = smoothstep(224000.0, 360000.0, distance) * smoothstep(1500.0, 2500.0, altitude);
    switch level {
        case 0u: { return 1.0 - a; }
        case 1u: { return a - b; }
        case 2u: { return b - c; }
        case 3u: { return c - d; }
        default: { return d; }
    }
}

@compute @workgroup_size(64, 1, 1)
fn prepare_points(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.y >= 10u { return; }
    let level = id.y / 2u;
    let ice = (id.y & 1u) != 0u;
    let grid = level_grid(level);
    let orbital = level == 4u;
    let cells = select(LOCAL_CELLS, GLOBAL_CELLS, orbital);
    let width = select(WINDOW, 64u, orbital);
    if id.x >= 6u * cells { return; }
    let altitude = max(cloud.eye.w - cloud.radii.x, 0.0);
    if orbital && altitude <= 1500.0 { return; }
    let face = id.x / cells;
    let i = id.x % cells;
    let local_eye = normalize(rotate_wind(cloud.eye.xyz, ice, true));
    var xy = vec2<i32>(i32(i % width), i32(i / width));
    if !orbital {
        let q = face_uv(face, local_eye);
        if q.z <= 0.0 { return; }
        let margin = f32(WINDOW) / f32(grid) + 0.02;
        if any(abs(q.xy) > vec2<f32>(1.0 + margin)) { return; }
        let center = vec2<i32>(floor(clamp(q.xy * 0.5 + 0.5, vec2<f32>(0.0), vec2<f32>(1.0)) * f32(grid)));
        xy += center - vec2<i32>(i32(WINDOW / 2u));
        if any(xy < vec2<i32>(0)) || any(xy >= vec2<i32>(i32(grid))) { return; }
    }
    let cell = u32(xy.y) * grid + u32(xy.x);
    let key = level_offset(level) + (face * grid * grid + cell) * 8u;
    let jitter = (vec2<f32>(random01(key ^ 0x9e3779b9u), random01(key ^ 0x94d049bbu)) - 0.5) * 0.25;
    let uv = (vec2<f32>(xy) + 0.5 + jitter) * (2.0 / f32(grid)) - 1.0;
    let dir = cube_dir(face, uv);
    let r = select((cloud.layers.x + cloud.layers.y) * 0.5,
                   (cloud.layers.z + cloud.layers.w) * 0.5, ice);
    let ground_distance = length(dir - local_eye) * cloud.radii.x;
    let height_gap = max(max(cloud.layers.x - cloud.eye.w, cloud.eye.w - cloud.layers.w), 0.0);
    let distance = max(ground_distance, height_gap * 0.5);
    let weight = level_weight(level, distance, altitude);
    if weight <= 0.001 { return; }

    let center = rotate_wind(dir * r, ice, false);
    let spacing = 2.0 * r / f32(grid) / sqrt(1.0 + dot(uv, uv));
    let extent = max(spacing, 3400.0);
    let delta = center - cloud.eye.xyz;
    let dist = length(delta);
    if dist > extent && cloud.eye.w > cloud.radii.x {
        let ray = delta / dist;
        let axis = dot(cloud.eye.xyz, ray);
        let impact = length(cross(cloud.eye.xyz, ray));
        let ground = cloud.radii.x - extent;
        if ground > 0.0 && axis < 0.0 && impact < ground {
            let near_ground = -axis - sqrt(max(0.0, ground * ground - impact * impact));
            if near_ground < dist - extent { return; }
        }
    }
    // Conservative enclosing volume for all vertical samples in this cell.
    if !bounds(center, spacing * 1.02, 3400.0).valid { return; }
    let liquid_count = max(3u, 6u - level);
    let count = select(liquid_count, 2u, ice);
    for (var z = 0u; z < count; z += 1u) {
        let optical_key = 1u + key + z + select(0u, 6u, ice);
        emit_point(face, uv, f32(grid), z, count, ice, optical_key, weight, optical_key);
    }
}
