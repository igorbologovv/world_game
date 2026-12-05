import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
import super::cloud_view::{cloud, view_ray, scene_view_depth, orbital_cloud_weight, NO_OCCLUDER};
@if(COLIBRI_CUMULUS)
import super::cloud_cumulus::cumulus_extinction;
@if(CLOUD_REFERENCE_VOLUME)
import super::cloud_volume::{volume_direction, volume_eye, volume_optical_depth, volume_sample, volume_span, volume_voxel_step};
import super::cloud_diagnostics::{CloudDebug, diagnostic_color, diagnostic_overlay};
@if(CLOUD_HIGH_LAYER)
import super::cloud_high_layer::cirrus_optical_depth;

@group(1) @binding(0) var shape_field: texture_3d<f32>;
@group(1) @binding(1) var shape_sampler: sampler;
@group(1) @binding(2) var weather_field: texture_cube<f32>;
@group(1) @binding(3) var weather_sampler: sampler;
@group(1) @binding(4) var air_field: texture_2d<f32>;
@group(1) @binding(5) var air_sampler: sampler;

@if(COLIBRI_ATMOSPHERE)
@group(1) @binding(6) var next_weather: texture_cube<f32>;
@if(COLIBRI_ATMOSPHERE)
@group(1) @binding(7) var previous_drift: texture_cube<f32>;
@if(COLIBRI_ATMOSPHERE)
@group(1) @binding(8) var next_drift: texture_cube<f32>;

const LIQUID_EXTINCTION: f32 = 0.0053;
const ICE_EXTINCTION: f32 = 0.00028;
const WEIGHT_CUTOFF: f32 = 0.008;
@if(!COLIBRI_CUMULUS)
const MAX_MARCH_STEPS: u32 = 88u;
@if(COLIBRI_CUMULUS)
const MAX_MARCH_STEPS: u32 = 112u;

struct Ray {
    direction: vec3<f32>,
    footprint: f32,
    phase: vec2<f32>,
    jitter: f32,
    local: vec3<f32>,
}

struct Integral {
    radiance: vec3<f32>,
    transmission: f32,
    hit: f32,
    debug: CloudDebug,
}

struct LightProbe {
    radiance: vec3<f32>,
    direct: vec3<f32>,
    optical: f32,
    taps: f32,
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

fn wind_position(p: vec3<f32>) -> vec3<f32> {
    return p - cloud.wind_offset.xyz;
}

@if(!COLIBRI_ATMOSPHERE)
fn weather(p: vec3<f32>, footprint: f32) -> vec4<f32> {
    let lod = log2(max(1.0, footprint / 17000.0));
    return textureSampleLevel(weather_field, weather_sampler, wind_position(p), lod);
}

@if(COLIBRI_ATMOSPHERE)
fn atmospheric_lod(footprint: f32) -> f32 {
    let texel = 1.6 * cloud.radii.x / f32(textureDimensions(weather_field, 0).x);
    return log2(max(1.0, footprint / texel));
}

@if(COLIBRI_ATMOSPHERE)
fn weather(p: vec3<f32>, footprint: f32) -> vec4<f32> {
    let lod = atmospheric_lod(footprint);
    let alpha = cloud.radii.w;
    if alpha >= 1.0 {
        return textureSampleLevel(next_weather, weather_sampler, p, lod);
    }
    let old = textureSampleLevel(weather_field, weather_sampler, p, lod);
    let updated = textureSampleLevel(next_weather, weather_sampler, p, lod);
    return mix(old, updated, alpha);
}

@if(COLIBRI_ATMOSPHERE)
fn atmospheric_drift(p: vec3<f32>, footprint: f32) -> vec4<f32> {
    let lod = atmospheric_lod(footprint);
    let alpha = cloud.radii.w;
    var drift = textureSampleLevel(next_drift, weather_sampler, p, lod);
    if alpha < 1.0 {
        drift = mix(textureSampleLevel(previous_drift, weather_sampler, p, lod), drift, alpha);
    }
    return drift;
}

@if(COLIBRI_ATMOSPHERE && !COLIBRI_CUMULUS)
fn advected_detail(p: vec3<f32>, footprint: f32, mass: f32) -> vec3<f32> {
    let drift = atmospheric_drift(p, footprint).xyz;
    let shear = 1.0 + 0.25 * saturate((length(p) - cloud.radii.x) / 8000.0);
    return p - (1000.0 * shear / max(mass, 0.001)) * drift;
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

@if(!COLIBRI_ATMOSPHERE)
fn active_weather(w: vec4<f32>, ice: bool) -> bool {
    return select(w.x > 0.23, w.z > 0.26, ice);
}

@if(!COLIBRI_ATMOSPHERE)
fn liquid_profile(w: vec4<f32>) -> vec2<f32> {
    let convection = smoothstep(0.31, 0.65, w.a + 0.23 * (w.y - 0.5));
    let development = smoothstep(0.16, 0.80, w.y);
    let depth = mix(1170.0 + 710.0 * development, 1850.0 + 1350.0 * development, convection);
    return vec2<f32>(convection, depth);
}

@if(!COLIBRI_ATMOSPHERE)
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

@if(COLIBRI_ATMOSPHERE && !COLIBRI_CUMULUS)
fn active_weather(w: vec4<f32>, ice: bool) -> bool {
    return select(w.x > 0.008, w.y > 0.006, ice);
}

@if(COLIBRI_ATMOSPHERE)
fn liquid_profile(w: vec4<f32>) -> vec2<f32> {
    let meters_per_mass = 1000.0 / max(w.x, 0.001);
    let base = max(0.0, meters_per_mass * w.z - (cloud.layers.x - cloud.radii.x));
    return vec2<f32>(base, base + meters_per_mass * w.w);
}

@if(COLIBRI_ATMOSPHERE && !COLIBRI_CUMULUS)
fn density(
    p: vec3<f32>, radius: f32, w: vec4<f32>, profile: vec2<f32>, footprint: f32,
    ice: bool, details: bool, local_mass: f32,
) -> Sample {
    let condensate = select(w.x, w.y, ice);
    if !active_weather(w, ice) {
        return Sample(0.0, 0.0, -1.0);
    }
    let base = select(cloud.layers.x + profile.x, cloud.layers.z, ice);
    let depth = select(profile.y - profile.x, cloud.layers.w - cloud.layers.z, ice);
    let h = (radius - base) / max(depth, 1.0);
    if h <= 0.0 || h >= 1.0 {
        return Sample(0.0, saturate(h), -1.0);
    }

    let advected = advected_detail(p, footprint, w.x + w.y);
    if ice {
        let q = skew(advected) * vec3<f32>(0.18, 1.0, 0.56);
        let streak = noise(q, 56000.0, footprint);
        let sheet = smoothstep(0.0, 0.22, h) * (1.0 - smoothstep(0.36 + 0.25 * streak.r, 1.0, h));
        let occupied = smoothstep(0.42, 0.73, streak.g + 0.42 * condensate);
        return Sample(ICE_EXTINCTION * sheet * occupied * saturate(1.45 * condensate), h, -1.0);
    }

    // Condensate sets the available optical mass. These texture octaves
    // redistribute it into billows, gaps and entrained edges within the deck.
    var mass = local_mass;
    if mass < 0.0 {
        mass = noise(advected, 87000.0, footprint).r;
    }
    let q = skew(advected - (p / radius) * (h * 580.0));
    let billow = noise(q + vec3<f32>(8573.0, 325.0, 2981.0), 9100.0, footprint);
    let threshold = mix(0.70, 0.43, smoothstep(0.04, 1.9, condensate));
    var body = mix(mass, billow.r, 0.46) - threshold - 0.08 * h * h;
    if details && body > -0.07 && footprint < 1700.0 {
        let edge = 1.0 - smoothstep(0.035, 0.21, body);
        let fine = noise(q + 650.0 * billow.gba, 1800.0, footprint);
        body -= edge * fine.b * 0.13 * (1.0 - smoothstep(210.0, 1700.0, footprint));
    }
    let vertical = smoothstep(0.0, 0.19, h) * (1.0 - smoothstep(0.44 + 0.25 * billow.g, 1.0, h));
    let extinction = LIQUID_EXTINCTION * vertical * smoothstep(-0.02, 0.16, body)
        * saturate(condensate * 0.8);
    return Sample(extinction, h, mass);
}

@if(COLIBRI_CUMULUS)
fn active_weather(w: vec4<f32>, ice: bool) -> bool {
    return !ice && w.x > 0.008;
}

@if(COLIBRI_CUMULUS)
fn cumulus_height(radius: f32, profile: vec2<f32>) -> f32 {
    return (radius - (cloud.layers.x + profile.x)) / max(profile.y - profile.x, 1.0);
}

@if(COLIBRI_CUMULUS)
fn cumulus_sample(
    p: vec3<f32>, radius: f32, w: vec4<f32>, h: f32, state: vec4<f32>, footprint: f32, details: bool,
) -> Sample {
    let altitude = radius - cloud.radii.x;
    let shear = 1.0 + 0.25 * saturate(altitude / 8000.0);
    let extinction = cumulus_extinction(p, p / radius, altitude,
        (1000.0 * shear) * state.xyz, h, w.x - 0.008, saturate(w.y / w.x),
        saturate(state.w), footprint, details);
    return Sample(extinction, h, -1.0);
}

@if(COLIBRI_CUMULUS)
fn density(
    p: vec3<f32>, radius: f32, w: vec4<f32>, profile: vec2<f32>, footprint: f32,
    ice: bool, details: bool, local_mass: f32,
) -> Sample {
    if !active_weather(w, ice) {
        return Sample(0.0, 0.0, -1.0);
    }
    let h = cumulus_height(radius, profile);
    if h <= 0.0 || h >= 1.0 {
        return Sample(0.0, saturate(h), -1.0);
    }
    return cumulus_sample(p, radius, w, h, atmospheric_drift(p, footprint) / w.x, footprint, details);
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
) -> vec2<f32> {
    let span = range.y - range.x;
    if span <= 0.0 {
        return vec2<f32>(0.0);
    }
    var count = select(select(3u, 2u, footprint > 450.0), 1u, ice);
    @if(CLOUD_DIAGNOSTICS && !CLOUD_INTEGRATION_V2)
    if (cloud.frame.w & 2u) != 0u && !ice { count = 10u; }
    var optical_depth = 0.0;
    var start = range.x;
    for (var i = 1u; i <= count; i += 1u) {
        let fraction = f32(i) / f32(count);
        @if(!COLIBRI_CUMULUS)
        let finish = range.x + span * fraction * fraction;
        // Shallow cloud cores need the closest shadow tap to remain local
        // when a low sun stays in the planetary shell for many kilometers.
        @if(COLIBRI_CUMULUS)
        let finish = range.x + span * fraction * fraction * fraction;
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
    return vec2<f32>(optical_depth, f32(count));
}

fn scattered_light(
    p: vec3<f32>, radius: f32, sample: Sample, footprint: f32, w: vec4<f32>, profile: vec2<f32>,
    phase: vec2<f32>, local: vec3<f32>,
) -> LightProbe {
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
        return LightProbe(sun_rgb * ambient, vec3<f32>(0.0), 0.0, 0.0);
    }

    var optical = vec2<f32>(0.0);
    @if(CLOUD_REFERENCE_VOLUME) {
        var spacing = 1.65;
        @if(CLOUD_DIAGNOSTICS && !CLOUD_INTEGRATION_V2)
        if (cloud.frame.w & 2u) != 0u { spacing = 0.70; }
        optical = volume_optical_depth(local, volume_direction(sun), spacing, false);
    }
    @if(!CLOUD_REFERENCE_VOLUME) {
        let sun_line = sphere_line(p, radius, sun);
        let local_top = cloud.layers.x + profile.y + 180.0;
        let liquid_top = select(cloud.layers.y, min(cloud.layers.y, local_top), zenith > 0.60);
        let liquid_exit = sphere_span(sun_line, liquid_top);
        @if(!CLOUD_HIGH_LAYER)
        let ice_exit = sphere_span(sun_line, cloud.layers.w);
        @if(!CLOUD_HIGH_LAYER)
        let ice_base = sphere_span(sun_line, cloud.layers.z);
        // In daylight the sun ray climbs monotonically through both decks.
        // Near the terminator it can enter the same deck on both sides of the tangent.
        var liquid = vec4<f32>(0.0, min(liquid_exit.y, 45000.0), 0.0, 0.0);
        @if(!CLOUD_HIGH_LAYER)
        var ice = vec4<f32>(max(ice_base.y, 0.0), min(ice_exit.y, 45000.0), 0.0, 0.0);
        if zenith < 0.0 {
            liquid = shell_spans(liquid_exit, sphere_span(sun_line, cloud.layers.x), 45000.0);
            @if(!CLOUD_HIGH_LAYER)
            ice = shell_spans(ice_exit, ice_base, 45000.0);
        }
        @if(!COLIBRI_CUMULUS && !CLOUD_HIGH_LAYER)
        optical = shadow_span(p, liquid.xy, footprint, w, profile, sample.mass, false)
            + shadow_span(p, ice.xy, footprint, w, profile, -1.0, true);
        @if(COLIBRI_CUMULUS || CLOUD_HIGH_LAYER)
        optical = shadow_span(p, liquid.xy, footprint, w, profile, sample.mass, false);
        if zenith < 0.0 {
            @if(!COLIBRI_CUMULUS && !CLOUD_HIGH_LAYER)
            optical += shadow_span(p, liquid.zw, footprint, w, profile, sample.mass, false)
                + shadow_span(p, ice.zw, footprint, w, profile, -1.0, true);
            @if(COLIBRI_CUMULUS || CLOUD_HIGH_LAYER)
            optical += shadow_span(p, liquid.zw, footprint, w, profile, sample.mass, false);
        }
    }
    let direct = sun_rgb * air_transmission(radius, max(zenith, horizon)) * daylight;
    let beam = exp(-optical.x);
    // The narrow single-scattering lobe is visible at backlit edges.
    // Broader, less attenuated orders carry light into the interior.
    let diffuse = exp(-0.30 * optical.x);
    var multiple = (0.113 + phase.y) * diffuse * (1.0 - beam);
    @if(CLOUD_DIAGNOSTICS && !CLOUD_INTEGRATION_V2)
    if (cloud.frame.w & 128u) != 0u { multiple = 0.0; }
    let sky_fill = ambient * (0.64 + 0.36 * diffuse);
    let direct_light = direct * beam * phase.x;
    return LightProbe(sun_rgb * (sky_fill + ground_bounce) + direct * (beam * phase.x + multiple),
        direct_light, optical.x, optical.y);
}

fn march(ray: Ray, interval: vec2<f32>, ice: bool, result: ptr<function, Integral>) {
    let span = interval.y - interval.x;
    var cutoff = WEIGHT_CUTOFF;
    @if(!CLOUD_ISOLATED_SCATTER)
    var budget = MAX_MARCH_STEPS;
    @if(CLOUD_ISOLATED_SCATTER)
    var budget = 144u;
    @if(CLOUD_DIAGNOSTICS && !CLOUD_INTEGRATION_V2) {
        if (cloud.frame.w & 64u) != 0u { cutoff = 0.0001; }
        if (cloud.frame.w & 1u) != 0u { budget *= 4u; }
    }
    if span <= 0.5 || (*result).transmission < cutoff {
        return;
    }

    // Keep a minimum number of vertical samples at orbit, while making grazing
    // and distant rays cover more meters per step. The budget also bounds the
    // longest possible near-horizontal path inside a deck.
    let orbital = orbital_cloud_weight();
    let orbital_step = span / select(16.0, 8.0, ice);
    @if(!COLIBRI_CUMULUS)
    let min_step = span / f32(MAX_MARCH_STEPS);
    let max_step = span / select(10.0, 5.0, ice);
    var start = interval.x;
    var light_t = -1e9;
    var light_extinction = 0.0;
    var lighting = LightProbe(vec3<f32>(0.0), vec3<f32>(0.0), 0.0, 0.0);
    for (var i = 0u; i < budget; i += 1u) {
        var step_size: f32;
        var sample_width = 0.0;
        var jitter = 0.5;
        @if(CLOUD_REFERENCE_VOLUME) {
            var spacing = 1.20;
            @if(CLOUD_DIAGNOSTICS && !CLOUD_INTEGRATION_V2)
            if (cloud.frame.w & 1u) != 0u { spacing *= 0.25; }
            step_size = min(max(spacing * volume_voxel_step(ray.local), span / f32(budget)), interval.y - start);
        }
        @if(!CLOUD_REFERENCE_VOLUME) {
            let footprint = start * ray.footprint;
            // A geometric floor on step size fits the remaining shell in the
            // march budget without taking kilometer-wide taps at the camera.
            @if(COLIBRI_CUMULUS)
            let min_step = (start - interval.x + span / (exp(4.5) - 1.0))
                * (exp(4.5 / f32(MAX_MARCH_STEPS)) - 1.0);
            @if(!COLIBRI_CUMULUS)
            let base_spacing = select(88.0 + 34.0 * smoothstep(850.0, 2800.0, start), 420.0, ice)
                + start * 0.013;
            @if(COLIBRI_CUMULUS)
            let base_spacing = mix(52.0 + 0.007 * start, 122.0 + 0.013 * start,
                smoothstep(12000.0, 45000.0, start));
            let spacing = max(base_spacing, footprint * 0.46);
            // Uniform quadrature over the analytic deck at orbit: no changing
            // sample count or weather-dependent skipping across adjacent pixels.
            let standard_step = mix(clamp(spacing, min_step, max_step), orbital_step, orbital);
            step_size = min(standard_step, interval.y - start);
            sample_width = max(footprint, step_size * 0.53);
            @if(CLOUD_DIAGNOSTICS && !CLOUD_INTEGRATION_V2) {
                step_size = min(standard_step * f32(MAX_MARCH_STEPS) / f32(budget), interval.y - start);
                if (cloud.frame.w & 8u) != 0u { sample_width = max(footprint, 10.0); }
            }
            @if(!COLIBRI_CUMULUS)
            jitter = ray.jitter;
            // Decorrelation between strata breaks up coherent bands when rays
            // cross sharp billow edges. The orbital quadrature remains centered.
            @if(COLIBRI_CUMULUS)
            jitter = 0.12 + 0.76 * fract((ray.jitter - 0.12) / 0.76 + f32(i) * 0.75487766);
        }
        let t = start + step_size * mix(jitter, 0.5, orbital);
        let p = cloud.eye.xyz + t * ray.direction;
        var radius: f32;
        var w = vec4<f32>(0.0);
        var profile = vec2<f32>(0.0);
        var local = vec3<f32>(0.0);
        var sample: Sample;
        @if(CLOUD_REFERENCE_VOLUME) {
            radius = length(p);
            local = volume_eye() + t * ray.local;
            sample = Sample(volume_sample(local), saturate(local.z / cloud.volume_size.z), 0.0);
        }
        @if(!CLOUD_REFERENCE_VOLUME) {
            w = weather(p, sample_width);
            if !active_weather(w, ice) {
                // In clear weather, probe ahead before stepping across two more
                // cells. Near a weather boundary use the normal step size.
                let skip = min(step_size * 3.0, interval.y - start);
                let skip_limit = select(0.18, 0.22, ice);
                let start_cover = select(w.x, w.z, ice);
                var clear = false;
                @if(!COLIBRI_ATMOSPHERE)
                if orbital == 0.0 && start_cover < skip_limit {
                    let end = weather(cloud.eye.xyz + (start + skip) * ray.direction, sample_width);
                    clear = select(end.x, end.z, ice) < skip_limit;
                    if clear && skip > 2500.0 {
                        let middle = weather(cloud.eye.xyz + (start + 0.5 * skip) * ray.direction, sample_width);
                        clear = select(middle.x, middle.z, ice) < skip_limit;
                    }
                }
                start += select(step_size, skip, clear);
                if start >= interval.y - 0.25 { break; }
                continue;
            } else {
                radius = length(p);
                profile = liquid_profile(w);
                let above_deck = radius - (cloud.layers.x + profile.y);
                let cap_skip = min(min(step_size * 2.5, 1600.0), interval.y - start);
                if orbital == 0.0 && !ice && cap_skip > step_size && above_deck > cap_skip + 200.0 {
                    // Leave a margin for changes in the weather-driven cloud top.
                    start += cap_skip;
                    continue;
                }
                sample = density(p, radius, w, profile, sample_width, ice, true, -1.0);
            }
        }
        @if(CLOUD_DIAGNOSTICS && !CLOUD_INTEGRATION_V2) {
            (*result).debug.view_samples += 1.0;
            (*result).debug.density = max((*result).debug.density, sample.extinction);
        }
        @if(CLOUD_REFERENCE_VOLUME && CLOUD_DIAGNOSTICS) {
            if cloud.frame.z == 1u {
                start += step_size;
                if start >= interval.y { break; }
                continue;
            }
        }
        if sample.extinction > 1e-6 {
            let opacity = 1.0 - exp(-sample.extinction * step_size);
            let weight = (*result).transmission * opacity;
            // Lighting varies more slowly inside a billow than its density.
            // Reuse it across adjacent steps and refresh it at density breaks.
            let extent = min(step_size * 2.1, 1100.0);
            let change = abs(light_extinction - sample.extinction);
            var refresh = t - light_t > extent || change > 0.00029 + 0.47 * sample.extinction;
            @if(CLOUD_DIAGNOSTICS && !CLOUD_INTEGRATION_V2)
            refresh = refresh || (cloud.frame.w & 4u) != 0u;
            if refresh {
                lighting = scattered_light(p, radius, sample, sample_width, w, profile, ray.phase, local);
                @if(CLOUD_DIAGNOSTICS && !CLOUD_INTEGRATION_V2) {
                    (*result).debug.sun_samples += lighting.taps;
                }
                light_t = t;
                light_extinction = sample.extinction;
            }
            (*result).radiance += weight * lighting.radiance;
            @if(CLOUD_DIAGNOSTICS && !CLOUD_INTEGRATION_V2) {
                (*result).debug.optical += weight * lighting.optical;
                (*result).debug.direct += weight * dot(lighting.direct, vec3<f32>(0.2126, 0.7152, 0.0722));
            }
            (*result).hit += weight * t;
            (*result).transmission *= 1.0 - opacity;
        }
        start += step_size;
        if start >= interval.y - 0.25 || (*result).transmission < cutoff {
            break;
        }
    }
}

fn aerial_perspective(line: SphereLine, ray: vec3<f32>, hit: f32, radiance: vec3<f32>) -> vec3<f32> {
    let p = cloud.eye.xyz + ray * hit;
    let radius = length(p);
    let outer = sphere_span(line, cloud.radii.z);
    let entry = max(outer.x, 0.0);
    let origin = cloud.eye.xyz + ray * entry;
    let origin_radius = max(length(origin), cloud.radii.x);
    let distance = max(hit - entry, 0.0);
    let local_air = exp(-max(origin_radius - cloud.radii.x, 0.0) / 8500.0);
    var transmission = exp(-distance * local_air * vec3<f32>(0.000010, 0.000016, 0.000027));
    if distance > 950.0 {
        // For short paths, local extinction avoids cancellation between
        // nearly equal LUT values on either side of the ground tangent.
        let ground = sphere_span(line, cloud.radii.x);
        let backwards = ground.y > 0.0;
        let direction = select(ray, -ray, backwards);
        let a = air_transmission(origin_radius, dot(normalize(origin), direction));
        let b = air_transmission(radius, dot(p / radius, direction));
        let lut = saturate(select(a / max(b, vec3<f32>(1e-4)), b / max(a, vec3<f32>(1e-4)), backwards));
        transmission = mix(transmission, lut, smoothstep(950.0, 2300.0, distance));
    }
    let daylight = smoothstep(-0.13, 0.29, dot(p / radius, cloud.sun.xyz));
    let haze = cloud.sunlight.rgb * mix(vec3<f32>(0.005, 0.009, 0.020), vec3<f32>(0.071, 0.093, 0.138), daylight);
    return radiance * transmission + (1.0 - transmission) * haze;
}

@if(CLOUD_HIGH_LAYER)
fn high_cloud(line: SphereLine, ray: Ray, hit: f32, limit: f32) -> vec4<f32> {
    if hit <= 0.0 || hit > limit {
        return vec4<f32>(0.0);
    }
    let p = cloud.eye.xyz + ray.direction * hit;
    let up = normalize(p);
    let crossing = abs(dot(up, ray.direction));
    // The projected footprint widens at a grazing angle. Fade the sheet at
    // the tangent, where a zero-thickness shell would otherwise show a rim.
    let airmass = 1.0 / max(crossing, 0.19);
    let width = max(60.0, ray.footprint * hit * airmass);
    let w = weather(p, width);
    if w.y <= 0.003 {
        return vec4<f32>(0.0);
    }
    // The cache already transports detail with the weather clock.
    // advected_detail applies the Atmospheric Field's height-dependent shear.
    let q = skew(advected_detail(p, width, w.x + w.y));
    let bands = noise(q * vec3<f32>(0.23, 1.0, 0.48), 42000.0, width).r;
    let filaments = noise(q * vec3<f32>(0.13, 1.0, 0.58)
        + vec3<f32>(4710.0, 930.0, 7240.0), 11000.0, width).a;
    let thickness = cirrus_optical_depth(w.y, bands, filaments);
    let alpha = (1.0 - exp(-thickness * airmass)) * smoothstep(0.006, 0.065, crossing)
        * smoothstep(0.0, 150.0, hit);
    if alpha < 0.001 {
        return vec4<f32>(0.0);
    }

    let sun = cloud.sun.xyz;
    let sun_up = dot(up, sun);
    let radius = cloud.layers.w;
    let ground = cloud.radii.x;
    let horizon = -sqrt((radius - ground) * (radius + ground)) / radius;
    let daylight = smoothstep(horizon - 0.009, horizon + 0.014, sun_up);
    let sky = smoothstep(-0.15, 0.40, sun_up);
    let fill = mix(vec3<f32>(0.0018, 0.0030, 0.0070), vec3<f32>(0.035, 0.044, 0.060), sky);
    let cosine = dot(ray.direction, sun);
    let phase = 0.64 * hg(cosine, 0.40) + 0.14 * hg(cosine, 0.80);
    let direct = air_transmission(radius, max(sun_up, horizon)) * (daylight * phase);
    let light = aerial_perspective(line, ray.direction, hit, cloud.sunlight.rgb * (fill + direct));
    return vec4<f32>(light * alpha, alpha);
}

fn march_jitter(pixel: vec2<u32>, footprint: f32) -> f32 {
    let orbital = smoothstep(800.0, 3600.0, footprint);
    if orbital >= 1.0 {
        return 0.5;
    }

    // Hash both pixel axes so the temporal samples cannot form scanlines.
    var seed = pixel.x * 0x9e3779b9u + pixel.y * 0x85ebca6bu;
    seed = (seed ^ (seed >> 16u)) * 0x7feb352du;
    seed = (seed ^ (seed >> 15u)) * 0x846ca68bu;
    let noise = f32((seed ^ (seed >> 16u)) >> 8u) / 16777216.0;
    let jitter = 0.12 + 0.76 * fract(noise + f32(cloud.frame.x % 64u) * 0.61803399);

    // A wide orbital pixel already sees filtered density. Center the taps
    // through the thin decks for stable opacity at cloud edges.
    return mix(jitter, 0.5, orbital);
}

@fragment
fn march_clouds(input: FullscreenVertexOutput) -> Fragment {
    let p_view = view_ray(input.uv);
    let direction = normalize((cloud.planet_from_view * vec4<f32>(p_view, 0.0)).xyz);
    @if(CLOUD_DIAGNOSTICS && !CLOUD_INTEGRATION_V2)
    let pixel_width = max(length(dpdx(direction)), length(dpdy(direction)));
    let orbital = orbital_cloud_weight();
    var depth = NO_OCCLUDER;
    if orbital < 1.0 {
        depth = scene_view_depth(input.uv);
    }
    var clear = Fragment(vec4<f32>(0.0), vec2<f32>(0.0, depth));
    @if(CLOUD_DIAGNOSTICS && !CLOUD_INTEGRATION_V2)
    if diagnostic_overlay(cloud.frame.z) {
        clear.radiance = diagnostic_color(cloud.frame.z, CloudDebug(0.0, 0.0, 0.0, 0.0, 0.0), 1.0);
    }
    let scene_limit = depth / -p_view.z;
    let line = sphere_line(cloud.eye.xyz, cloud.eye.w, direction);
    var outer: vec2<f32>;
    var liquid: vec4<f32>;
    var ice: vec4<f32>;
    @if(CLOUD_HIGH_LAYER)
    var high_limit = 0.0;
    var local = vec3<f32>(0.0);
    @if(CLOUD_REFERENCE_VOLUME) {
        local = volume_direction(direction);
        let ground = sphere_span(line, cloud.radii.y).x;
        let limit = select(scene_limit, min(scene_limit, ground), ground > 0.0);
        outer = volume_span(volume_eye(), local, limit);
        if outer.y <= outer.x { return clear; }
        liquid = vec4<f32>(outer, vec2<f32>(0.0));
    }
    @if(!CLOUD_REFERENCE_VOLUME) {
        let gap = max(cloud.layers.x - cloud.eye.w, cloud.eye.w - cloud.layers.w);
        if orbital == 0.0 && scene_limit < gap {
            return clear;
        }
        outer = sphere_span(line, cloud.layers.w);
        if outer.y <= 0.0 || (orbital == 0.0 && outer.x > scene_limit) {
            return clear;
        }
        let ground = sphere_span(line, cloud.radii.y);
        // Do not clip orbital clouds against coarse rasterized terrain/ocean
        // depths: their LOD boundaries can cut horizontal holes in the decks.
        // The sea-level sphere still prevents seeing through the planet.
        var limit = mix(min(scene_limit, outer.y), outer.y, orbital);
        if ground.x > 0.0 {
            limit = min(limit, ground.x);
        }

        if limit <= gap {
            return clear;
        }
        @if(!CLOUD_HIGH_LAYER)
        ice = shell_spans(outer, sphere_span(line, cloud.layers.z), limit);
        @if(CLOUD_HIGH_LAYER)
        high_limit = limit;
        liquid = shell_spans(
            sphere_span(line, cloud.layers.y),
            sphere_span(line, cloud.layers.x), limit,
        );
    }
    @if(CLOUD_FULL_RESOLUTION)
    let pixel_scale = 2.0;
    @if(!CLOUD_FULL_RESOLUTION)
    let pixel_scale = 4.0;
    var footprint = pixel_scale * max(
        cloud.view_from_clip[0].x / f32(cloud.viewport.z),
        cloud.view_from_clip[1].y / f32(cloud.viewport.w),
    ) * -p_view.z;
    @if(CLOUD_DIAGNOSTICS && !CLOUD_INTEGRATION_V2)
    if (cloud.frame.w & 8u) != 0u { footprint = pixel_width; }
    let cosine = dot(direction, cloud.sun.xyz);
    let phase = vec2<f32>(
        0.47 * hg(cosine, 0.72) + 0.29 * hg(cosine, 0.88) + 0.18 * hg(cosine, -0.42) + 0.00478,
        0.34 * hg(cosine, 0.43),
    );
    let jitter = march_jitter(vec2<u32>(input.position.xy), max(outer.x, 0.0) * footprint);
    let ray = Ray(direction, footprint, phase, jitter, local);
    var result = Integral(vec3<f32>(0.0), 1.0, 0.0, CloudDebug(0.0, 0.0, 0.0, 0.0, 0.0));
    @if(!COLIBRI_CUMULUS && !CLOUD_REFERENCE_VOLUME && !CLOUD_HIGH_LAYER)
    march(ray, ice.xy, true, &result);
    march(ray, liquid.xy, false, &result);
    march(ray, liquid.zw, false, &result);
    @if(!COLIBRI_CUMULUS && !CLOUD_REFERENCE_VOLUME && !CLOUD_HIGH_LAYER)
    march(ray, ice.zw, true, &result);
    let alpha = 1.0 - result.transmission;
    @if(CLOUD_DIAGNOSTICS && !CLOUD_INTEGRATION_V2)
    if diagnostic_overlay(cloud.frame.z) {
        return Fragment(diagnostic_color(cloud.frame.z, result.debug, result.transmission),
            vec2<f32>(result.hit / max(alpha, 0.001) * -p_view.z, depth));
    }
    @if(CLOUD_HIGH_LAYER) {
        // Looking outward from below the sheet reaches only the far root.
        // Looking down from space can place ice on both sides of the liquid deck.
        let front = high_cloud(line, ray, outer.x, high_limit);
        var back = vec4<f32>(0.0);
        if result.transmission * (1.0 - front.a) > WEIGHT_CUTOFF {
            back = high_cloud(line, ray, outer.y, high_limit);
        }
        let low_hit = result.hit / max(alpha, 0.001);
        var low = vec4<f32>(0.0);
        if alpha >= 0.001 {
            let light = aerial_perspective(line, direction, low_hit, result.radiance / alpha);
            low = vec4<f32>(light * alpha, alpha);
        }
        let low_weight = 1.0 - front.a;
        let back_weight = low_weight * (1.0 - low.a);
        let color = front + low_weight * low + back_weight * back;
        let hit = (front.a * outer.x + low_weight * low.a * low_hit + back_weight * back.a * outer.y)
            / max(color.a, 0.001);
        return Fragment(color, vec2<f32>(hit * -p_view.z, depth));
    }
    @if(!CLOUD_HIGH_LAYER)
    if alpha < 0.001 {
        return clear;
    }
    @if(!CLOUD_HIGH_LAYER)
    let hit = result.hit / alpha;
    @if(!CLOUD_HIGH_LAYER)
    let radiance = aerial_perspective(line, direction, hit, result.radiance / alpha);
    @if(!CLOUD_HIGH_LAYER)
    return Fragment(vec4<f32>(radiance * alpha, alpha), vec2<f32>(hit * -p_view.z, depth));
}
