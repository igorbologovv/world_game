import super::cloud_view::cloud;
import super::volumetric_clouds::{air_transmission, hg};
@if(!CLOUD_REFERENCE_VOLUME)
import super::volumetric_clouds::{
    atmospheric_drift, cumulus_height, cumulus_sample, liquid_profile,
    shell_spans, sphere_line, sphere_span, weather,
};
@if(CLOUD_REFERENCE_VOLUME)
import super::cloud_volume::{volume_direction, volume_optical_depth};

@if(CLOUD_LIGHT_CACHE)
import super::cloud_light_cache_sample::cached_light_depth;

struct LightDepth {
    sun: f32,
    sky: f32,
    diffuse: f32,
    taps: f32,
}

struct CloudLight {
    radiance: vec3<f32>,
    direct: vec3<f32>,
}

@if(!CLOUD_REFERENCE_VOLUME)
struct ShadowColumn {
    weather: vec4<f32>,
    profile: vec2<f32>,
    flow: vec4<f32>,
}

// Three-point Gauss–Legendre quadrature mapped toward the lit sample.
// Each pair gives a distance fraction and a normalized integration weight.
@if(!CLOUD_REFERENCE_VOLUME)
const NEAR_SUN: array<vec2<f32>, 3> = array<vec2<f32>, 3>(
    vec2<f32>(0.0705124, 0.1834701),
    vec2<f32>(0.3810243, 0.4274733),
    vec2<f32>(0.8331945, 0.3890566),
);

@if(!CLOUD_REFERENCE_VOLUME)
fn extinction_at(p: vec3<f32>, width: f32, detail: bool, column: ShadowColumn, distance: f32) -> f32 {
    @if(CLOUD_REFERENCE)
    let local = false;
    @if(!CLOUD_REFERENCE)
    let local = distance <= 1800.0;
    var w = column.weather;
    var profile = column.profile;
    if !local {
        w = weather(p, width);
        profile = liquid_profile(w);
    }
    let radius = length(p);
    let h = cumulus_height(radius, profile);
    if w.x <= 0.008 || h <= 0.0 || h >= 1.0 {
        return 0.0;
    }
    var flow = column.flow;
    if !local {
        flow = atmospheric_drift(p, width) / w.x;
    }
    return cumulus_sample(p, radius, w, h, flow, width, detail).extinction;
}

@if(!CLOUD_REFERENCE_VOLUME)
fn light_depth(p: vec3<f32>) -> LightDepth {
    let radius = length(p);
    let up = p / radius;
    let zenith = dot(up, cloud.sun.xyz);
    let w = weather(p, 0.0);
    let profile = liquid_profile(w);
    @if(CLOUD_REFERENCE)
    let flow = vec4<f32>(0.0);
    @if(!CLOUD_REFERENCE)
    let flow = atmospheric_drift(p, 0.0) / max(w.x, 0.008);
    let column = ShadowColumn(w, profile, flow);
    let top = min(cloud.layers.y, cloud.layers.x + profile.y + 140.0);
    // At higher sun elevations the ray travels only a few kilometers
    // horizontally before leaving the local liquid top.
    @if(CLOUD_REFERENCE)
    let solar_top = cloud.layers.y;
    @if(!CLOUD_REFERENCE)
    let solar_top = mix(cloud.layers.y, top, smoothstep(0.25, 0.58, zenith));
    let line = sphere_line(p, radius, cloud.sun.xyz);
    let ground = sphere_span(line, cloud.radii.x);
    var liquid = vec4<f32>(0.0);
    if ground.x <= 0.0 {
        liquid = shell_spans(sphere_span(line, solar_top), sphere_span(line, cloud.layers.x), 45000.0);
    }

    var solar = 0.0;
    var sky = 0.0;
    var taps = 0.0;
    // All paths use one density lookup site. The first two ranges integrate
    // the solar shell and the third integrates the upward skylight cone.
    for (var path = 0u; path < 3u; path += 1u) {
        let sky_path = path == 2u;
        let span = select(select(liquid.xy, liquid.zw, path == 1u),
            vec2<f32>(0.0, max(top - radius, 0.0)), sky_path);
        let path_length = span.y - span.x;
        if path_length <= 0.5 || (!sky_path && solar >= 13.0) {
            continue;
        }
        // Sample the nearby billows before integrating the more widely
        // filtered atmospheric coverage farther along a low-angle ray.
        let local_length = min(path_length, max(2400.0 - span.x, 0.0));
        let remote_length = path_length - local_length;
        @if(CLOUD_REFERENCE)
        let remote_count = select(0u,
            select(cloud.frame.w >> 16u, (cloud.frame.w >> 16u) / 3u, local_length > 0.5),
            remote_length > 0.5);
        @if(CLOUD_REFERENCE)
        let near_count = select(0u, (cloud.frame.w >> 16u) - remote_count, local_length > 0.5);
        @if(CLOUD_REFERENCE)
        let sky_count = 2u;
        @if(!CLOUD_REFERENCE)
        let remote_count = select(0u, select(1u, 2u, remote_length > 3700.0), remote_length > 0.5);
        @if(!CLOUD_REFERENCE)
        let near_count = select(0u, 3u, local_length > 0.5);
        @if(!CLOUD_REFERENCE)
        let sky_count = 1u;
        let count = select(near_count + remote_count, sky_count, sky_path);
        var start = span.x;
        for (var i = 0u; i < count; i += 1u) {
            var end: f32;
            var filter_scale: f32;
            var filter_floor: f32;
            if sky_path {
                end = select(select(0.34, 1.0, i == 1u), 1.0, sky_count == 1u) * path_length;
                filter_scale = 0.52;
                filter_floor = 90.0;
            } else if i < near_count {
                let f = f32(i + 1u) / f32(near_count);
                end = span.x + local_length * ((exp2(2.4 * f) - 1.0) / (exp2(2.4) - 1.0));
                filter_scale = 0.32;
                filter_floor = 22.0;
            } else {
                end = span.x + local_length + remote_length * f32(i + 1u - near_count) / f32(remote_count);
                filter_scale = 0.27;
                filter_floor = 200.0;
            }
            var step = end - start;
            var distance = 0.5 * (start + end);
            @if(!CLOUD_REFERENCE)
            if !sky_path && i < near_count {
                let quadrature = NEAR_SUN[i];
                step = local_length * quadrature.y;
                distance = span.x + local_length * quadrature.x;
            }
            let q = p + select(cloud.sun.xyz, up, sky_path) * distance;
            @if(CLOUD_REFERENCE)
            let detail = i < near_count && !sky_path;
            @if(!CLOUD_REFERENCE)
            let detail = i < near_count && !sky_path && step < 300.0;
            let tau = step * extinction_at(q, max(filter_floor, filter_scale * step), detail, column, distance);
            if sky_path { sky += tau; } else { solar += tau; }
            taps += 1.0;
            start = end;
            if !sky_path && solar >= 13.0 {
                break;
            }
        }
    }
    return LightDepth(solar, sky, solar, taps);
}

@if(CLOUD_REFERENCE_VOLUME)
fn light_depth(p: vec3<f32>, local: vec3<f32>) -> LightDepth {
    @if(CLOUD_LIGHT_CACHE) {
        return LightDepth(cached_light_depth(local, 0u), cached_light_depth(local, 1u),
            cached_light_depth(local, 2u), 3.0);
    }
    @if(!CLOUD_LIGHT_CACHE) {
        @if(CLOUD_REFERENCE)
        let spacing = 3.75 / f32(cloud.frame.w >> 16u);
        @if(!CLOUD_REFERENCE)
        let spacing = 1.10;
        let up = normalize(p);
        let solar = volume_optical_depth(local, volume_direction(cloud.sun.xyz), spacing, false);
        let sky = volume_optical_depth(local, volume_direction(up), spacing, false);
        @if(CLOUD_ISOLATED_SCATTER) {
            let upper_sun = normalize(cloud.sun.xyz + 0.75 * up);
            let diffuse = volume_optical_depth(local, volume_direction(upper_sun), spacing, true);
            return LightDepth(solar.x, sky.x, diffuse.x, solar.y + sky.y + diffuse.y);
        }
        @if(!CLOUD_ISOLATED_SCATTER)
        return LightDepth(solar.x, sky.x, solar.x, solar.y + sky.y);
    }
}

fn scatter_cloud_light(p: vec3<f32>, h: f32, cosine: f32, optical: vec3<f32>) -> CloudLight {
    let radius = length(p);
    let zenith = dot(p / radius, cloud.sun.xyz);
    let ground = cloud.radii.x;
    let horizon = -sqrt(max((radius - ground) * (radius + ground), 0.0)) / radius;
    let daylight = smoothstep(horizon - 0.0047, horizon + 0.0047, zenith);
    let sky_daylight = smoothstep(horizon - 0.15, 0.30, zenith);
    let atmosphere = air_transmission(radius, max(zenith, horizon));
    let irradiance = cloud.sunlight.rgb * atmosphere * daylight;

    @if(CLOUD_ISOLATED_SCATTER) {
        let beam = exp(-optical.x);
        let direct = irradiance * hg(cosine, 0.877) * beam;

        // Forward scattering in the unit-albedo reference carries light
        // much farther into the medium than a direct beam. Approximate
        // successive orders with broader phase functions and a transport
        // attenuation close to (1-g) times the raw optical depth.
        let near = exp(-0.38 * optical.x);
        // Use an upward-biased direction for part of the diffuse term so
        // overlapping billows retain fill where their direct beam is blocked.
        let diffuse = mix(exp(-0.11 * optical.x), exp(-0.11 * optical.z), 0.38);
        let sky_visibility = exp(-0.16 * optical.y);
        let broad_phase = 1.65 * (near - beam) * hg(cosine, 0.53)
            + 2.7 * max(diffuse - near, 0.0) * hg(cosine, 0.17);
        let diffuse_surface = 0.082 * diffuse * mix(0.30, 1.0, sky_visibility);
        let multiple = irradiance * (broad_phase + diffuse_surface);
        let sky = mix(vec3<f32>(0.002, 0.0032, 0.0060), vec3<f32>(0.055, 0.064, 0.079), sky_daylight);
        let fill = sky * mix(0.40, 1.0, sky_visibility);
        let bounce = 0.014 * smoothstep(0.0, 0.55, zenith) * (1.0 - h)
            * exp(-0.12 * optical.y);
        return CloudLight(direct + multiple + cloud.sunlight.rgb * (fill + bounce), direct);
    }
    @if(!CLOUD_ISOLATED_SCATTER) {
        let beam = exp(-optical.x);
        let second = exp(-0.56 * optical.x);
        let higher = exp(-0.28 * optical.x);
        let phase = 0.58 * hg(cosine, 0.75) + 0.27 * hg(cosine, 0.88)
            + 0.15 * hg(cosine, -0.32);
        let direct = irradiance * phase * beam;
        // Approximate successive scattering orders with broader phase functions
        // and longer transport lengths. Subtract the preceding order so the
        // diffuse terms vanish in free air. The local escape estimate keeps the
        // diffuse contribution bounded under a deep overburden.
        let sky_visibility = exp(-0.43 * optical.y);
        let escape = mix(0.63, 1.0, sky_visibility);
        let multiple = irradiance * escape
            * (0.84 * (second - beam) * hg(cosine, 0.47)
            + 0.69 * (higher - second) * hg(cosine, 0.19));
        let skylight = mix(vec3<f32>(0.0020, 0.0032, 0.0060), vec3<f32>(0.043, 0.051, 0.061), sky_daylight);
        let sky_fill = skylight * mix(0.22, 1.0, sky_visibility);
        let bounce = 0.007 * smoothstep(0.0, 0.55, zenith) * (1.0 - h)
            * exp(-0.28 * optical.y);
        return CloudLight(direct + multiple + cloud.sunlight.rgb * (sky_fill + bounce), direct);
    }
}
