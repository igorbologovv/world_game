import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
import super::cloud_view::{cloud, view_ray, scene_view_depth, orbital_cloud_weight, NO_OCCLUDER};
import super::volumetric_clouds::{Fragment, SphereLine, aerial_perspective, sphere_line, sphere_span};
@if(!CLOUD_REFERENCE_VOLUME)
import super::volumetric_clouds::{density, liquid_profile, shell_spans, weather};
@if(CLOUD_REFERENCE_VOLUME)
import super::cloud_volume::{volume_direction, volume_eye, volume_sample, volume_span, volume_voxel_step};
@if(CLOUD_ISOLATED_SCATTER)
import super::volumetric_clouds::march_jitter;
import super::cloud_lighting::{light_depth, scatter_cloud_light};
import super::cloud_diagnostics::{CloudDebug, diagnostic_color, diagnostic_overlay};

const CUT_OFF: f32 = 0.002;

struct CameraRay {
    direction: vec3<f32>,
    angular_width: f32,
    cosine: f32,
    local: vec3<f32>,
    phase: f32,
}

struct FieldPoint {
    extinction: f32,
    height: f32,
    clearance: f32,
}

struct RayIntegral {
    radiance: vec3<f32>,
    transmission: f32,
    distance: f32,
    front_distance: f32,
    debug: CloudDebug,
}

struct LightInterval {
    near_t: f32,
    far_t: f32,
    near_depth: vec3<f32>,
    far_depth: vec3<f32>,
}

fn pixel_width(ray: CameraRay, t: f32) -> f32 {
    // At near distances a small fixed reconstruction kernel suppresses
    // sub-voxel noise. Longitudinal integration has its own support.
    return max(12.0, 1.13 * ray.angular_width * t);
}

@if(CLOUD_REFERENCE_VOLUME)
fn cloud_point(ray: CameraRay, t: f32, result: ptr<function, RayIntegral>) -> FieldPoint {
    let local = volume_eye() + t * ray.local;
    let extinction = volume_sample(local);
    @if(CLOUD_DIAGNOSTICS) {
        (*result).debug.view_samples += 1.0;
        (*result).debug.density = max((*result).debug.density, extinction);
    }
    return FieldPoint(extinction, saturate(local.z / cloud.volume_size.z), 0.0);
}

@if(!CLOUD_REFERENCE_VOLUME)
fn cloud_point(ray: CameraRay, t: f32, result: ptr<function, RayIntegral>) -> FieldPoint {
    let p = cloud.eye.xyz + ray.direction * t;
    let radius = length(p);
    let width = pixel_width(ray, t);
    let w = weather(p, width);
    let profile = liquid_profile(w);
    let clearance = max(cloud.layers.x + profile.x - radius, radius - cloud.layers.x - profile.y);
    if w.x <= 0.008 {
        return FieldPoint(0.0, 0.0, max(clearance, 1100.0));
    }
    if clearance >= 0.0 {
        return FieldPoint(0.0, 0.0, clearance);
    }
    let field = density(p, radius, w, profile, width, false, true, -1.0);
    @if(CLOUD_DIAGNOSTICS) {
        (*result).debug.view_samples += 1.0;
        (*result).debug.density = max((*result).debug.density, field.extinction);
    }
    return FieldPoint(field.extinction, field.height, 0.0);
}

fn sample_light(ray: CameraRay, t: f32, result: ptr<function, RayIntegral>) -> vec3<f32> {
    @if(CLOUD_REFERENCE_VOLUME)
    let optical = light_depth(cloud.eye.xyz + ray.direction * t, volume_eye() + t * ray.local);
    @if(!CLOUD_REFERENCE_VOLUME)
    let optical = light_depth(cloud.eye.xyz + ray.direction * t);
    @if(CLOUD_DIAGNOSTICS) {
        (*result).debug.sun_samples += optical.taps;
    }
    return vec3<f32>(optical.sun, optical.sky, optical.diffuse);
}

fn light_on_segment(
    ray: CameraRay, t: f32, far_limit: f32, knots: ptr<function, LightInterval>,
    result: ptr<function, RayIntegral>,
) -> vec3<f32> {
    @if(CLOUD_REFERENCE)
    return sample_light(ray, t, result);
    @if(!CLOUD_REFERENCE) {
        @if(CLOUD_REFERENCE_VOLUME && !CLOUD_ISOLATED_SCATTER)
        let spacing = 1.5 * volume_voxel_step(ray.local);
        @if(CLOUD_ISOLATED_SCATTER)
        let spacing = max(24.0, 1.5 * volume_voxel_step(ray.local));
        @if(!CLOUD_REFERENCE_VOLUME)
        let spacing = clamp(177.0 + 1.12 * pixel_width(ray, t), 180.0, 800.0);
        if t > (*knots).far_t {
            let reuse = t - (*knots).far_t <= spacing;
            (*knots).near_t = select(t, (*knots).far_t, reuse);
            (*knots).near_depth = (*knots).far_depth;
            (*knots).far_t = min(far_limit, t + spacing);
            for (var i = select(0u, 1u, reuse); i < 2u; i += 1u) {
                let at = select((*knots).near_t, (*knots).far_t, i != 0u);
                let optical = sample_light(ray, at, result);
                if i == 0u {
                    (*knots).near_depth = optical;
                } else {
                    (*knots).far_depth = optical;
                }
            }
        }
        let fraction = saturate((t - (*knots).near_t) / max((*knots).far_t - (*knots).near_t, 1.0));
        return mix((*knots).near_depth, (*knots).far_depth, fraction);
    }
}

fn integrate_segment(
    ray: CameraRay, range: vec2<f32>, a: FieldPoint, b: FieldPoint, stop: f32,
    knots: ptr<function, LightInterval>, result: ptr<function, RayIntegral>,
) {
    let sum = a.extinction + b.extinction;
    let optical = 0.5 * sum * (range.y - range.x);
    if optical < 1e-5 || (*result).transmission < CUT_OFF {
        return;
    }
    // The integral of linear extinction is exact. The source and depth
    // are evaluated at its centroid rather than at an arbitrary ray tap.
    let centroid = (a.extinction + 2.0 * b.extinction) / (3.0 * sum);
    let t = mix(range.x, range.y, centroid);
    let h = (a.height * a.extinction + b.height * b.extinction) / sum;
    let depth = light_on_segment(ray, t, stop, knots, result);
    let p = cloud.eye.xyz + ray.direction * t;
    let source = scatter_cloud_light(p, h, ray.cosine, depth);
    let transmission = exp(-optical);
    let alpha = select(1.0 - transmission, optical * (1.0 - 0.5 * optical), optical < 0.01);
    let weight = (*result).transmission * alpha;
    (*result).radiance += weight * source.radiance;
    (*result).distance += weight * t;
    let front_weight = min(weight, max((*result).transmission - 0.48, 0.0));
    (*result).front_distance += front_weight * t;
    (*result).transmission *= transmission;
    @if(CLOUD_DIAGNOSTICS) {
        (*result).debug.optical += weight * depth.x;
        (*result).debug.direct += weight * dot(source.direct, vec3<f32>(0.2126, 0.7152, 0.0722));
    }
}

fn integrate_cloud(ray: CameraRay, span: vec2<f32>, orbital: f32, result: ptr<function, RayIntegral>) {
    let span_length = span.y - span.x;
    if span_length <= 0.5 || (*result).transmission < CUT_OFF {
        return;
    }
    @if(CLOUD_REFERENCE)
    let budget = cloud.frame.w & 65535u;
    @if(!CLOUD_REFERENCE && !CLOUD_ISOLATED_SCATTER)
    let budget = 144u;
    @if(!CLOUD_REFERENCE && CLOUD_ISOLATED_SCATTER)
    let budget = 256u;
    @if(!CLOUD_REFERENCE_VOLUME)
    let ratio = exp(3.9 / f32(budget)) - 1.0;
    @if(!CLOUD_REFERENCE_VOLUME)
    let offset = span_length / (exp(3.9) - 1.0);
    var knots = LightInterval(-1e9, -1e9, vec3<f32>(0.0), vec3<f32>(0.0));
    var start = span.x;
    var a = cloud_point(ray, start, result);
    @if(CLOUD_REFERENCE_VOLUME) {
        @if(CLOUD_REFERENCE)
        let spacing = 0.375;
        @if(!CLOUD_REFERENCE)
        let spacing = 0.75;
        let step = max(span_length / f32(budget), spacing * volume_voxel_step(ray.local));
        // Shift the partition, retaining both physical endpoints. This
        // decorrelates voxel crossings across pixels and temporal frames.
        let segments = budget + select(0u, 1u, ray.phase < 1.0);
        for (var i = 0u; i < segments; i += 1u) {
            let end = min(span.x + (f32(i) + ray.phase) * step, span.y);
            let b = cloud_point(ray, end, result);
            @if(CLOUD_DIAGNOSTICS)
            let density_only = cloud.frame.z == 1u;
            @if(!CLOUD_DIAGNOSTICS)
            let density_only = false;
            if !density_only {
                integrate_segment(ray, vec2<f32>(start, end), a, b, span.y, &knots, result);
            }
            if (*result).transmission < CUT_OFF || end >= span.y {
                break;
            }
            a = b;
            start = end;
        }
    }
    @if(!CLOUD_REFERENCE_VOLUME) {
        var previous_difference = 0.0;
        for (var i = 0u; i < budget; i += 1u) {
            let width = pixel_width(ray, start);
            let floor = (start - span.x + offset) * ratio;
            @if(CLOUD_REFERENCE)
            let step = max(floor, mix(max(18.0, width * 0.37), span_length / (0.25 * f32(budget)), orbital));
            @if(!CLOUD_REFERENCE)
            let transition = smoothstep(0.00013, 0.00085, previous_difference);
            @if(!CLOUD_REFERENCE)
            let smooth_step = max(48.0 + min(start * 0.0036, 105.0), 0.79 * width);
            @if(!CLOUD_REFERENCE)
            let adaptive = max(smooth_step * mix(select(1.32, 1.50, a.extinction < 0.00001), 0.57, transition),
                min(a.clearance * 0.72, 1400.0));
            @if(!CLOUD_REFERENCE)
            let step = max(floor, mix(adaptive, span_length / 28.0, orbital));
            let end = min(start + step, span.y);
            @if(CLOUD_REFERENCE)
            let b = cloud_point(ray, end, result);
            @if(CLOUD_REFERENCE)
            let middle_point = b;
            @if(CLOUD_REFERENCE)
            let split = false;
            @if(!CLOUD_REFERENCE)
            var b = a;
            @if(!CLOUD_REFERENCE)
            var middle_point = a;
            @if(!CLOUD_REFERENCE)
            var split = false;
            @if(!CLOUD_REFERENCE)
            for (var probe = 0u; probe < 2u; probe += 1u) {
                let t = select(end, 0.5 * (start + end), probe == 1u);
                let point = cloud_point(ray, t, result);
                if probe == 1u {
                    middle_point = point;
                } else {
                    b = point;
                    split = orbital < 0.99 && end - start > max(38.0, width * 0.67)
                        && (abs(a.extinction - b.extinction) * (end - start) > 0.085
                            || (a.extinction + b.extinction < 0.00002
                                && min(a.clearance, b.clearance) < 70.0 && end - start > 100.0));
                    if !split {
                        break;
                    }
                }
            }
            previous_difference = abs(a.extinction - b.extinction);
            var left = a;
            var left_t = start;
            for (var part = select(1u, 0u, split); part < 2u; part += 1u) {
                var right_t = end;
                var right = b;
                if part == 0u {
                    right_t = (start + end) * 0.5;
                    right = middle_point;
                }
                integrate_segment(ray, vec2<f32>(left_t, right_t), left, right, span.y, &knots, result);
                previous_difference = max(previous_difference, abs(right.extinction - left.extinction));
                left = right;
                left_t = right_t;
            }
            if (*result).transmission < CUT_OFF || end >= span.y - 0.125 {
                break;
            }
            a = b;
            start = end;
        }
    }
}

fn cloud_air_perspective(line: SphereLine, direction: vec3<f32>, hit: f32, radiance: vec3<f32>) -> vec3<f32> {
    let standard = aerial_perspective(line, direction, hit, radiance);
    // At the ground tangent the atmosphere LUT ratio changes direction.
    // Integrate the same approximate spectral extinction used by the near
    // aerial path when this difference of LUT lookups is ill-conditioned.
    let grazing = 1.0 - smoothstep(450.0, 1800.0, abs(line.impact - cloud.radii.x));
    if line.axis >= 0.0 || grazing <= 0.0 {
        return standard;
    }
    let entry = max(sphere_span(line, cloud.radii.z).x, 0.0);
    let length = max(hit - entry, 0.0);
    let nodes = vec4<f32>(0.0694318, 0.3300095, 0.6699905, 0.9305682);
    let weights = vec4<f32>(0.1739274, 0.3260726, 0.3260726, 0.1739274);
    let offset = vec4<f32>(line.axis + entry) + nodes * length;
    let altitude = max(vec4<f32>(0.0), sqrt(line.impact * line.impact + offset * offset) - cloud.radii.x);
    let column = length * dot(weights, exp(-altitude / 8500.0));
    let transmission = exp(-column * vec3<f32>(0.000010, 0.000016, 0.000027));
    let up = normalize(cloud.eye.xyz + direction * hit);
    let daylight = smoothstep(-0.13, 0.29, dot(up, cloud.sun.xyz));
    let haze = cloud.sunlight.rgb * mix(vec3<f32>(0.005, 0.009, 0.020), vec3<f32>(0.071, 0.093, 0.138), daylight);
    return mix(standard, radiance * transmission + (1.0 - transmission) * haze, grazing);
}

@fragment
fn march_clouds(input: FullscreenVertexOutput) -> Fragment {
    let p_view = view_ray(input.uv);
    let direction = normalize((cloud.planet_from_view * vec4<f32>(p_view, 0.0)).xyz);
    let angular_width = max(length(dpdx(direction)), length(dpdy(direction)));
    let orbital = orbital_cloud_weight();
    var depth = NO_OCCLUDER;
    if orbital < 1.0 {
        depth = scene_view_depth(input.uv);
    }
    let no_values = CloudDebug(0.0, 0.0, 0.0, 0.0, 0.0);
    var clear = Fragment(vec4<f32>(0.0), vec2<f32>(0.0, depth));
    @if(CLOUD_DIAGNOSTICS)
    if diagnostic_overlay(cloud.frame.z) {
        clear.radiance = diagnostic_color(cloud.frame.z, no_values, 1.0);
    }
    let line = sphere_line(cloud.eye.xyz, cloud.eye.w, direction);
    let scene_limit = depth / -p_view.z;
    var result = RayIntegral(vec3<f32>(0.0), 1.0, 0.0, 0.0, no_values);
    @if(CLOUD_REFERENCE_VOLUME) {
        let local = volume_direction(direction);
        let ground = sphere_span(line, cloud.radii.y).x;
        let limit = select(scene_limit, min(scene_limit, ground), ground > 0.0);
        let span = volume_span(volume_eye(), local, limit);
        if span.y <= span.x { return clear; }
        @if(CLOUD_ISOLATED_SCATTER && !CLOUD_DIAGNOSTICS)
        let phase = march_jitter(vec2<u32>(input.position.xy), 0.0);
        @if(!CLOUD_ISOLATED_SCATTER || CLOUD_DIAGNOSTICS)
        let phase = 1.0;
        let ray = CameraRay(direction, angular_width, dot(direction, cloud.sun.xyz), local, phase);
        integrate_cloud(ray, span, orbital, &result);
    }
    @if(!CLOUD_REFERENCE_VOLUME) {
        let outer = sphere_span(line, cloud.layers.y);
        if outer.y <= 0.0 || (orbital == 0.0 && outer.x > scene_limit) {
            return clear;
        }
        let ground = sphere_span(line, cloud.radii.y);
        var limit = mix(min(scene_limit, outer.y), outer.y, orbital);
        if ground.x > 0.0 {
            limit = min(limit, ground.x);
        }
        let spans = shell_spans(outer, sphere_span(line, cloud.layers.x), limit);
        let ray = CameraRay(direction, angular_width, dot(direction, cloud.sun.xyz), vec3<f32>(0.0), 1.0);
        for (var i = 0u; i < 2u; i += 1u) {
            integrate_cloud(ray, select(spans.xy, spans.zw, i != 0u), orbital, &result);
        }
    }
    let alpha = 1.0 - result.transmission;
    @if(CLOUD_DIAGNOSTICS)
    if diagnostic_overlay(cloud.frame.z) {
        return Fragment(diagnostic_color(cloud.frame.z, result.debug, result.transmission),
            vec2<f32>(result.distance / max(alpha, 0.001) * -p_view.z, depth));
    }
    if alpha < 0.0005 {
        return clear;
    }
    let average = result.distance / alpha;
    let front = result.front_distance / min(0.52, alpha);
    var radiance = cloud_air_perspective(line, direction, average, result.radiance / alpha);
    @if(CLOUD_DIAGNOSTICS && !CLOUD_REFERENCE)
    if (cloud.frame.w & 256u) != 0u { radiance = result.radiance / alpha; }
    return Fragment(vec4<f32>(radiance * alpha, alpha), vec2<f32>(front * -p_view.z, depth));
}
