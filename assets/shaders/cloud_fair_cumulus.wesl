// Fair-weather cumulus field (sky plan, Stage 2): individual LES cloud shapes
// placed by the CPU around the camera, culled through a camera-tangent bin
// grid, plus a statistical band that continues the population to the
// horizon. The Atmospheric Field's ice deck or the Stage 1 high layer is
// composed with it exactly as in volumetric_clouds.wesl.
import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
import super::cloud_view::{cloud, view_ray, scene_view_depth, orbital_cloud_weight, NO_OCCLUDER};
import super::volumetric_clouds::{
    Fragment, Integral, Ray, SphereLine, aerial_perspective, air_sampler, air_transmission, hg,
    march_jitter, noise, shell_spans, sphere_line, sphere_span, weather,
};
@if(!CLOUD_HIGH_LAYER)
import super::volumetric_clouds::march;
@if(CLOUD_HIGH_LAYER)
import super::volumetric_clouds::high_cloud;
import super::cloud_diagnostics::CloudDebug;

struct FairShape {
    origin: vec4<f32>,
    size: vec4<f32>,
}

struct FairInstance {
    center: vec4<f32>,
    motion: vec4<f32>,
    info: vec4<f32>,
}

struct FairView {
    origin: vec4<f32>,
    east: vec4<f32>,
    north: vec4<f32>,
    up: vec4<f32>,
    slab: vec4<f32>,
    band: vec4<f32>,
    reach: vec4<f32>,
    shares: vec4<f32>,
    misc: vec4<f32>,
}

@group(1) @binding(9) var fair_atlas: texture_3d<f32>;
@group(1) @binding(10) var fair_light: texture_3d<f32>;
@group(1) @binding(11) var<storage, read> fair_shapes: array<FairShape>;
@group(1) @binding(12) var<storage, read> fair_instances: array<FairInstance>;
@group(1) @binding(13) var<storage, read> fair_bins: array<u32>;
@group(1) @binding(14) var<uniform> fair: FairView;
// Bounding sphere of each instance at generation, with a drift margin.
@group(1) @binding(15) var<storage, read> fair_spheres: array<vec4<f32>>;

const CUTOFF: f32 = 0.01;
const MAX_SAMPLES: u32 = 320u;
const MAX_TESTS: u32 = 640u;
const MAX_BINS: u32 = 200u;
const SORTED: u32 = 8u;

struct Placed {
    center: vec3<f32>,
    scale: f32,
    opacity: f32,
    shape: u32,
    x: vec3<f32>,
    y: vec3<f32>,
    up: vec3<f32>,
    radius: f32,
}

struct Field {
    radiance: vec3<f32>,
    transmission: f32,
    hit: f32,
    samples: u32,
    tests: u32,
}

struct Hit {
    near: f32,
    far: f32,
    index: u32,
}

// Must match placement::envelope and placement::growth.
fn envelope(phase: f32) -> f32 {
    return smoothstep(0.0, 0.2, phase) * (1.0 - smoothstep(0.65, 1.0, phase));
}

fn place(index: u32) -> Placed {
    let instance = fair_instances[index];
    let elapsed = fair.origin.w;
    let g = envelope((instance.motion.w + elapsed) / instance.info.y);
    let center = instance.center.xyz + instance.motion.xyz * elapsed;
    let up = normalize(fair.origin.xyz + center);
    let x = normalize(fair.east.xyz - up * dot(up, fair.east.xyz));
    return Placed(center, instance.center.w * (0.55 + 0.45 * g), g * instance.info.z,
        u32(instance.info.x), x, cross(up, x), up, length(fair.origin.xyz + center));
}

// Converts a camera-relative point to texel coordinates of the shape box.
fn texel(placed: Placed, shape: FairShape, d: vec3<f32>) -> vec3<f32> {
    let unit = fair.misc.x * placed.scale;
    return vec3<f32>(dot(d, placed.x), dot(d, placed.y), dot(d, placed.up)) / unit
        + vec3<f32>(0.5 * shape.size.x, 0.5 * shape.size.y, 1.0);
}

// Lighting of liquid cloud from optical depths toward the sun and zenith.
// Everything except the optical depths is constant along one view ray
// within the thin cumulus layer, so it is evaluated once per ray.
//
// Optically thick water cloud scatters nearly all light it receives
// (single-scattering albedo ~1, asymmetry g ~0.85). Two-stream diffusion
// gives the diffuse transmission through optical depth tau as about
// 1 / (1 + 0.75 (1 - g) tau), so light deep inside a cumulus falls off
// slowly: shaded sides and bases stay gray, not black. A sunlit face of a
// thick cloud is close to a white diffuser, radiance ~ E / pi, about three
// times the isotropic single-scattering phase 1 / (4 pi). The weights
// below are set so that tops reach the display's white just below clipping
// and bases sit at about half of the tops, as in photographs.
struct Illumination {
    // Direct sun at the cloud level.
    irradiance: vec3<f32>,
    // Sky light onto the cloud's upper side, per unit irradiance factor.
    skylight: vec3<f32>,
    // Sunlight reflected by the ground or sea onto the cloud base.
    bounce: vec3<f32>,
    // Single-scattering phase; multiple-scattering phase.
    phase: vec2<f32>,
}

// Falloff of diffused light with optical depth. Two-stream theory gives
// 1 / (1 + 0.75 (1 - g) tau) = 1 / (1 + 0.11 tau) for g = 0.85 in a plane
// layer. A cumulus also loses diffused light through its sides, so the
// squared form is used: the slow, non-exponential tail remains, and bases
// (tau 5–30 from the sunlit top) get 10–40 % of the top's diffuse light.
const DIFFUSION: f32 = 0.11;

fn diffused(tau: f32) -> f32 {
    let x = 1.0 / (1.0 + DIFFUSION * tau);
    return x * x;
}

// Mean visible albedo below fair cumulus: sand, vegetation and shallow sea
// (0.06 for deep sea, 0.3–0.4 for dry sand), slightly warm.
const SURFACE_ALBEDO: vec3<f32> = vec3<f32>(0.17, 0.16, 0.14);

fn illumination(radius: f32, up: vec3<f32>, cosine: f32) -> Illumination {
    let zenith = dot(up, cloud.sun.xyz);
    let ground = cloud.radii.x;
    let horizon = -sqrt(max((radius - ground) * (radius + ground), 0.0)) / radius;
    let daylight = smoothstep(horizon - 0.0047, horizon + 0.0047, zenith);
    let sky_daylight = smoothstep(horizon - 0.15, 0.30, zenith);
    let irradiance = cloud.sunlight.rgb * air_transmission(radius, max(zenith, horizon)) * daylight;
    // Diffuse sky irradiance on the cloud's upper hemisphere, as radiance of
    // a white diffuser (/ pi); clear sky gives roughly 10–20 % of the direct
    // beam by day, bluish but less so than the zenith sky colour. Clouds see
    // only part of that hemisphere unobstructed, so it is scaled down.
    let skylight = mix(vec3<f32>(0.0012, 0.0017, 0.0027), vec3<f32>(0.033, 0.037, 0.043), sky_daylight);
    // Ground irradiance, reflected diffusely upward (/ pi) onto the base,
    // which sends about half of it back down toward a ground observer.
    let ground_sun = cloud.sunlight.rgb * air_transmission(ground + 1.0, max(zenith, 0.0))
        * max(zenith, 0.0) * daylight;
    let bounce = 0.5 * SURFACE_ALBEDO * (ground_sun + 3.14159 * cloud.sunlight.rgb * skylight) / 3.14159;
    return Illumination(
        irradiance,
        cloud.sunlight.rgb * skylight,
        bounce,
        vec2<f32>(
            // Silver lining: strongly forward single scattering.
            0.6 * hg(cosine, 0.8) + 0.4 * hg(cosine, -0.2),
            // Multiply scattered light: a white diffuser (1 / pi) with a mild
            // forward bias for light diffusing through toward the viewer.
            0.24 + 0.4 * hg(cosine, 0.5),
        ),
    );
}

// Radiance scattered toward the viewer at a point with optical depth
// `sun_depth` toward the sun and `sky_depth` toward the zenith, at relative
// height `h` within the cloud (0 at the base).
fn shade_cumulus(light: Illumination, sun_depth: f32, sky_depth: f32, h: f32) -> vec3<f32> {
    let beam = exp(-sun_depth);
    let diffuse = diffused(sun_depth);
    let sun = light.phase.x * beam + light.phase.y * diffuse;
    let sky = diffused(sky_depth);
    // Light from below enters through the base and diffuses upward; the
    // optical depth from the base is not stored, so the relative height
    // stands in for it.
    let below = 1.0 / (1.0 + 2.5 * h);
    return light.irradiance * sun + light.skylight * sky + light.bounce * below;
}

fn box_hit(eye: vec3<f32>, direction: vec3<f32>, index: u32) -> vec2<f32> {
    let placed = place(index);
    if placed.opacity < 0.004 {
        return vec2<f32>(1.0, 0.0);
    }
    let shape = fair_shapes[placed.shape];
    let o = texel(placed, shape, eye - placed.center);
    let unit = fair.misc.x * placed.scale;
    let d = vec3<f32>(dot(direction, placed.x), dot(direction, placed.y), dot(direction, placed.up)) / unit;
    let safe = select(d, vec3<f32>(1e-9), abs(d) < vec3<f32>(1e-9));
    let a = (vec3<f32>(0.0) - o) / safe;
    let b = (shape.size.xyz - o) / safe;
    let near = max(max(min(a.x, b.x), min(a.y, b.y)), min(a.z, b.z));
    let far = min(min(max(a.x, b.x), max(a.y, b.y)), max(a.z, b.z));
    return vec2<f32>(near, far);
}

// One instance box along a ray: texel coordinates at t = 0 and per meter.
struct Member {
    o: vec3<f32>,
    unit: f32,
    d: vec3<f32>,
    height: f32,
    atlas: vec3<f32>,
    peak: f32,
    light_scale: f32,
    near: f32,
    far: f32,
    // Offset (m) of this instance in the erosion noise.
    seed: vec3<f32>,
}

fn member(ray: Ray, eye: vec3<f32>, hit: Hit) -> Member {
    let placed = place(hit.index);
    let shape = fair_shapes[placed.shape];
    let unit = fair.misc.x * placed.scale;
    let o = texel(placed, shape, eye - placed.center);
    let d = vec3<f32>(dot(ray.direction, placed.x), dot(ray.direction, placed.y),
        dot(ray.direction, placed.up)) / unit;
    return Member(o, unit, d, shape.size.z, shape.origin.xyz, shape.origin.w * placed.opacity,
        placed.scale * placed.opacity, hit.near, hit.far,
        fract(vec3<f32>(0.1031, 0.1030, 0.0973) * f32(hit.index + 1u) * 7.31) * 4000.0);
}

// Edge detail of the 25 m LES shapes. Real cumulus have a sharp interface:
// liquid jumps from zero to a substantial value within meters, which the
// 25 m LES grid smooths into a soft ramp tens of meters wide. The march
// restores it with an iso-surface (ISO) and a density floor behind it
// (SURFACE), so optical depth reaches 1 within 5–10 m of the outline.
// Worley crevices fixed to the cloud (features of about 80 and 40 m) move
// that surface in and out, around zero on average so the cover is kept.
// Their strength fades where a pixel covers more than the finest feature.
const ISO: f32 = 0.08;
const SURFACE: f32 = 0.3;
const EROSION: f32 = 0.16;

fn erode(value: f32, local: vec3<f32>, width: f32) -> f32 {
    let fade = 1.0 - smoothstep(4.0, 20.0, width);
    if value >= 0.5 || fade <= 0.0 {
        return value;
    }
    let crevice = noise(local, 320.0, width).b;
    return value - EROSION * fade * (crevice - 0.45) * (1.0 - smoothstep(0.2, 0.5, value));
}

// Marches a group of instances whose boxes overlap along the ray as one
// medium: every sample sums the extinction of all boxes that contain it, and
// shading is weighted by each instance's share. Marching overlapping boxes
// one after the other hid the front cloud behind the back one wherever the
// back box began first, cutting box-shaped notches into clouds.
fn march_group(
    ray: Ray, line: SphereLine, eye: vec3<f32>, members: ptr<function, array<Member, SORTED>>,
    count: u32, span: vec2<f32>, light: Illumination, field: ptr<function, Field>,
) {
    let dims = vec3<f32>(textureDimensions(fair_atlas));
    var unit = (*members)[0].unit;
    for (var i = 1u; i < count; i += 1u) {
        unit = min(unit, (*members)[i].unit);
    }
    var radiance = vec3<f32>(0.0);
    var weight = 0.0;
    var weighted_t = 0.0;
    var t = span.x;
    var stride = 1.0;
    loop {
        if t >= span.y || (*field).transmission < CUTOFF || (*field).samples >= MAX_SAMPLES {
            break;
        }
        let width = t * ray.footprint;
        let step = min(stride * max(unit, 0.7 * width), span.y - t);
        let at = t + step * ray.jitter;
        // The 25 m LES grid needs a little sub-voxel detail near the camera:
        // a small warp of the lookup breaks the trilinear blobs into
        // irregular lobes.
        var warp = vec3<f32>(0.0);
        if width < 60.0 {
            let detail = noise(eye + ray.direction * at + fair.origin.xyz, 1400.0, width);
            warp = (detail.rgb - 0.5) * 1.6;
        }
        var extinction = 0.0;
        var color = vec3<f32>(0.0);
        var strongest = 0.0;
        var edge = false;
        for (var i = 0u; i < count; i += 1u) {
            let m = (*members)[i];
            if at < m.near || at > m.far {
                continue;
            }
            let q = m.o + m.d * at + warp;
            let uvw = (m.atlas + q) / dims;
            let raw = textureSampleLevel(fair_atlas, air_sampler, uvw, 0.0).r;
            (*field).samples += 1u;
            strongest = max(strongest, raw);
            let value = select(raw, erode(raw, q * m.unit + m.seed, width), raw > 0.02);
            edge = edge || (value > 0.02 && value < 0.3);
            let density = smoothstep(ISO - 0.015, ISO + 0.015, value) * max(value, SURFACE);
            if density > 1e-4 {
                let e = density * m.peak;
                let depths = textureSampleLevel(fair_light, air_sampler, uvw, 0.0).xy * m.light_scale;
                color += e * shade_cumulus(light, depths.x, depths.y, saturate(q.z / m.height));
                extinction += e;
            }
        }
        // Empty and faint fringe texels fill much of each box. They are crossed
        // with longer steps; the step returns to the voxel scale where the
        // cloud becomes optically relevant, resampling a step that overshot it.
        let thin = strongest < 0.02;
        if !thin && stride > 1.0 {
            stride = 1.0;
            continue;
        }
        if extinction > 0.0 {
            let alpha = 1.0 - exp(-extinction * step);
            let w = (*field).transmission * alpha;
            radiance += w * color / extinction;
            weight += w;
            weighted_t += w * at;
            (*field).transmission *= 1.0 - alpha;
        }
        // Half-voxel steps through the eroded rim resolve its sharper edge.
        stride = select(select(1.0, 0.5, edge), min(stride * 1.6, 3.0), thin);
        t += step;
    }
    if weight > 1e-5 {
        let distance = weighted_t / weight;
        (*field).radiance += weight * aerial_perspective(line, ray.direction, distance, radiance / weight);
        (*field).hit += weighted_t;
    }
}

fn march_instance(
    ray: Ray, line: SphereLine, eye: vec3<f32>, hit: Hit, light: Illumination,
    field: ptr<function, Field>,
) {
    var members: array<Member, SORTED>;
    members[0] = member(ray, eye, hit);
    march_group(ray, line, eye, &members, 1u, vec2<f32>(hit.near, hit.far), light, field);
}

// Instances of one bin whose boxes the ray crosses within [t0, t1],
// marched front to back.
fn visit_bin(
    ray: Ray, line: SphereLine, eye: vec3<f32>, bin: u32, t0: f32, t1: f32,
    light: Illumination, field: ptr<function, Field>,
) {
    let first = fair_bins[bin];
    let last = fair_bins[bin + 1u];
    var hits: array<Hit, SORTED>;
    var count = 0u;
    for (var k = first; k < last; k += 1u) {
        if (*field).tests >= MAX_TESTS {
            break;
        }
        (*field).tests += 1u;
        let index = fair_bins[k];
        // Cheap bounding-sphere test before the exact box.
        let sphere = fair_spheres[index];
        let middle = sphere.xyz;
        let oc = eye - middle;
        let b = dot(oc, ray.direction);
        let c = dot(oc, oc) - sphere.w * sphere.w;
        let discriminant = b * b - c;
        if discriminant <= 0.0 {
            continue;
        }
        let root = sqrt(discriminant);
        if -b + root <= t0 || -b - root >= t1 {
            continue;
        }
        let span = box_hit(eye, ray.direction, index);
        let near = max(span.x, t0);
        let far = min(span.y, t1);
        if far <= near {
            continue;
        }
        if count == SORTED {
            // Rare overflow: march the extra box immediately.
            march_instance(ray, line, eye, Hit(near, far, index), light, field);
            continue;
        }
        var slot = count;
        while slot > 0u && hits[slot - 1u].near > near {
            hits[slot] = hits[slot - 1u];
            slot -= 1u;
        }
        hits[slot] = Hit(near, far, index);
        count += 1u;
    }
    // Boxes that overlap along the ray are marched together.
    var members: array<Member, SORTED>;
    var i = 0u;
    loop {
        if i >= count || (*field).transmission < CUTOFF {
            break;
        }
        var end = hits[i].far;
        var n = 0u;
        loop {
            members[n] = member(ray, eye, hits[i + n]);
            n += 1u;
            if i + n >= count || hits[i + n].near >= end {
                break;
            }
            end = max(end, hits[i + n].far);
        }
        march_group(ray, line, eye, &members, n, vec2<f32>(hits[i].near, end), light, field);
        i += n;
    }
}

// 2D DDA through the camera-tangent bin grid over the ray interval [t0, t1].
fn traverse(
    ray: Ray, line: SphereLine, eye: vec3<f32>, span: vec2<f32>, light: Illumination,
    field: ptr<function, Field>,
) {
    let extent = fair.up.w;
    let size = fair.east.w;
    let side = u32(fair.north.w);
    let h0 = vec2<f32>(dot(eye, fair.east.xyz), dot(eye, fair.north.xyz));
    let hd = vec2<f32>(dot(ray.direction, fair.east.xyz), dot(ray.direction, fair.north.xyz));
    var enter = span.x;
    var exit = span.y;
    for (var axis = 0u; axis < 2u; axis += 1u) {
        if abs(hd[axis]) > 1e-7 {
            let a = (-extent - h0[axis]) / hd[axis];
            let b = (extent - h0[axis]) / hd[axis];
            enter = max(enter, min(a, b));
            exit = min(exit, max(a, b));
        } else if abs(h0[axis]) >= extent {
            return;
        }
    }
    if exit <= enter {
        return;
    }
    let start = (h0 + hd * enter + extent) / size;
    var cell = clamp(vec2<i32>(floor(start)), vec2<i32>(0), vec2<i32>(i32(side) - 1));
    let direction = vec2<i32>(sign(hd));
    let delta = size / max(abs(hd), vec2<f32>(1e-7));
    let boundary = (vec2<f32>(cell) + select(vec2<f32>(0.0), vec2<f32>(1.0), hd > vec2<f32>(0.0))) * size - extent;
    var next = select(vec2<f32>(1e30), (boundary - h0) / hd, abs(hd) > vec2<f32>(1e-7));
    var t = enter;
    for (var i = 0u; i < MAX_BINS; i += 1u) {
        let end = min(min(next.x, next.y), exit);
        let bin = u32(cell.y) * side + u32(cell.x);
        visit_bin(ray, line, eye, bin, t, end, light, field);
        if end >= exit || (*field).transmission < CUTOFF {
            break;
        }
        t = end;
        if next.x < next.y {
            cell.x += direction.x;
            next.x += delta.x;
        } else {
            cell.y += direction.y;
            next.y += delta.y;
        }
        if any(cell < vec2<i32>(0)) || any(cell >= vec2<i32>(i32(side))) {
            break;
        }
    }
}

// Ray parameter where the horizontal distance from the population origin
// reaches `distance`, or a negative value if it never does.
fn reach_parameter(eye: vec3<f32>, direction: vec3<f32>, distance: f32) -> f32 {
    let h0 = vec2<f32>(dot(eye, fair.east.xyz), dot(eye, fair.north.xyz));
    let hd = vec2<f32>(dot(direction, fair.east.xyz), dot(direction, fair.north.xyz));
    let a = dot(hd, hd);
    if a < 1e-8 {
        return -1.0;
    }
    let b = dot(h0, hd);
    let c = dot(h0, h0) - distance * distance;
    let discriminant = b * b - a * c;
    if discriminant < 0.0 {
        return -1.0;
    }
    return (-b + sqrt(discriminant)) / a;
}

// Statistical continuation of the population beyond the instance reach. Each
// level's clouds fade out of the instances between 80 and 100 % of its reach,
// and the same share of the cover fades into this band. The band holds the
// mean extinction of the library's clouds times the local cover from the
// Atmospheric Field, thinning with height, with kilometer-scale lumps so that
// its top reads as distant cloud tops rather than a flat sheet.
fn horizon_band(
    ray: Ray, line: SphereLine, eye: vec3<f32>, limit: f32, light: Illumination,
    field: ptr<function, Field>,
) {
    let spans = shell_spans(sphere_span(line, fair.slab.w), sphere_span(line, fair.slab.z), limit);
    let start = reach_parameter(eye, ray.direction, 0.8 * fair.reach.x);
    if start < 0.0 {
        return;
    }
    let depth = fair.slab.w - fair.slab.z;
    for (var s = 0u; s < 2u; s += 1u) {
        let span = select(spans.xy, spans.zw, s == 1u);
        let t0 = max(span.x, start);
        let t1 = span.y;
        if t1 <= t0 || (*field).transmission < CUTOFF {
            continue;
        }
        let taps = 10u;
        let ratio = max(t1 / t0, 1.0001);
        var a = t0;
        var radiance = vec3<f32>(0.0);
        var weight = 0.0;
        var weighted_t = 0.0;
        for (var i = 0u; i < taps; i += 1u) {
            // Geometric spacing: dense near the reach, sparse toward the horizon.
            let b = t0 * pow(ratio, f32(i + 1u) / f32(taps));
            let t = mix(a, b, ray.jitter);
            let p = eye + ray.direction * t;
            let horizontal = length(vec2<f32>(dot(p, fair.east.xyz), dot(p, fair.north.xyz)));
            let fade = smoothstep(0.8 * fair.reach, fair.reach, vec4<f32>(horizontal));
            let share = dot(fair.shares, fade);
            let planet = p + fair.origin.xyz;
            let radius = length(planet);
            let width = max(t * ray.footprint, b - a);
            let w = weather(planet, width);
            let cover = fair.band.y * smoothstep(fair.band.z, fair.band.w, w.x);
            if share * cover > 0.0005 {
                let lumps = noise(planet, 22000.0, width * 0.25);
                let top = mix(0.35, 1.0, lumps.r);
                let height = saturate((radius - fair.slab.z) / (depth * top));
                let profile = pow(1.0 - height, 1.4);
                let extinction = fair.band.x * share * cover * profile * mix(0.45, 1.55, lumps.g);
                let optical = extinction * (b - a);
                let alpha = 1.0 - exp(-optical);
                let sun_depth = 1.2 + 6.0 * (1.0 - height);
                let color = shade_cumulus(light, sun_depth, 3.0 * (1.0 - height), height);
                let contribution = (*field).transmission * alpha;
                radiance += contribution * color;
                weight += contribution;
                weighted_t += contribution * t;
                (*field).transmission *= 1.0 - alpha;
            }
            a = b;
            if (*field).transmission < CUTOFF {
                break;
            }
        }
        if weight > 1e-5 {
            let distance = weighted_t / weight;
            (*field).radiance += weight * aerial_perspective(line, ray.direction, distance, radiance / weight);
            (*field).hit += weighted_t;
        }
    }
}

// Returns hazed, premultiplied radiance and alpha of the low cumulus layer,
// and the opacity-weighted mean distance.
fn cumulus_field(ray: Ray, line: SphereLine, limit: f32) -> array<vec4<f32>, 2> {
    var field = Field(vec3<f32>(0.0), 1.0, 0.0, 0u, 0u);
    let eye = cloud.eye.xyz - fair.origin.xyz;
    let light = illumination(0.5 * (fair.slab.z + fair.slab.w), fair.up.xyz,
        dot(ray.direction, cloud.sun.xyz));
    if fair.misc.y > 0.0 {
        let spans = shell_spans(sphere_span(line, fair.slab.y), sphere_span(line, fair.slab.x), limit);
        traverse(ray, line, eye, spans.xy, light, &field);
        traverse(ray, line, eye, spans.zw, light, &field);
    }
    horizon_band(ray, line, eye, limit, light, &field);
    let alpha = 1.0 - field.transmission;
    return array<vec4<f32>, 2>(vec4<f32>(field.radiance, alpha), vec4<f32>(field.hit / max(alpha, 1e-4)));
}

@fragment
fn march_clouds(input: FullscreenVertexOutput) -> Fragment {
    let p_view = view_ray(input.uv);
    let direction = normalize((cloud.planet_from_view * vec4<f32>(p_view, 0.0)).xyz);
    let orbital = orbital_cloud_weight();
    var depth = NO_OCCLUDER;
    if orbital < 1.0 {
        depth = scene_view_depth(input.uv);
    }
    let clear = Fragment(vec4<f32>(0.0), vec2<f32>(0.0, depth));
    let scene_limit = depth / -p_view.z;
    let line = sphere_line(cloud.eye.xyz, cloud.eye.w, direction);
    let lowest = min(fair.slab.x, fair.slab.z);
    let gap = max(lowest - cloud.eye.w, cloud.eye.w - cloud.layers.w);
    if orbital == 0.0 && scene_limit < gap {
        return clear;
    }
    let outer = sphere_span(line, cloud.layers.w);
    if outer.y <= 0.0 || (orbital == 0.0 && outer.x > scene_limit) {
        return clear;
    }
    let ground = sphere_span(line, cloud.radii.y);
    var limit = mix(min(scene_limit, outer.y), outer.y, orbital);
    if ground.x > 0.0 {
        limit = min(limit, ground.x);
    }
    if limit <= gap {
        return clear;
    }
    @if(CLOUD_FULL_RESOLUTION)
    let pixel_scale = 2.0;
    @if(!CLOUD_FULL_RESOLUTION)
    let pixel_scale = 4.0;
    let footprint = pixel_scale * max(
        cloud.view_from_clip[0].x / f32(cloud.viewport.z),
        cloud.view_from_clip[1].y / f32(cloud.viewport.w),
    ) * -p_view.z;
    let cosine = dot(direction, cloud.sun.xyz);
    let phase = vec2<f32>(
        0.47 * hg(cosine, 0.72) + 0.29 * hg(cosine, 0.88) + 0.18 * hg(cosine, -0.42) + 0.00478,
        0.34 * hg(cosine, 0.43),
    );
    let jitter = march_jitter(vec2<u32>(input.position.xy), 0.0);
    let ray = Ray(direction, footprint, phase, jitter, vec3<f32>(0.0));
    let low_field = cumulus_field(ray, line, limit);
    let low = low_field[0];
    let low_hit = low_field[1].x;

    @if(CLOUD_HIGH_LAYER) {
        let front = high_cloud(line, ray, outer.x, limit);
        var back = vec4<f32>(0.0);
        if (1.0 - low.a) * (1.0 - front.a) > 0.008 {
            back = high_cloud(line, ray, outer.y, limit);
        }
        let low_weight = 1.0 - front.a;
        let back_weight = low_weight * (1.0 - low.a);
        let color = front + low_weight * low + back_weight * back;
        let hit = (front.a * outer.x + low_weight * low.a * low_hit + back_weight * back.a * outer.y)
            / max(color.a, 0.001);
        return Fragment(color, vec2<f32>(hit * -p_view.z, depth));
    }
    @if(!CLOUD_HIGH_LAYER) {
        // The Atmospheric Field's ice deck, unchanged, behind or in front of the cumulus.
        let ice_spans = shell_spans(outer, sphere_span(line, cloud.layers.z), limit);
        var ice = Integral(vec3<f32>(0.0), 1.0, 0.0, CloudDebug(0.0, 0.0, 0.0, 0.0, 0.0));
        march(ray, ice_spans.xy, true, &ice);
        march(ray, ice_spans.zw, true, &ice);
        let ice_alpha = 1.0 - ice.transmission;
        var high = vec4<f32>(0.0);
        var high_hit = 0.0;
        if ice_alpha >= 0.001 {
            high_hit = ice.hit / ice_alpha;
            high = vec4<f32>(aerial_perspective(line, direction, high_hit, ice.radiance / ice_alpha) * ice_alpha,
                ice_alpha);
        }
        var near = low;
        var far = high;
        var near_hit = low_hit;
        var far_hit = high_hit;
        if high_hit < low_hit && high.a > 0.0 {
            near = high;
            far = low;
            near_hit = high_hit;
            far_hit = low_hit;
        }
        let color = near + (1.0 - near.a) * far;
        if color.a < 0.0005 {
            return clear;
        }
        let hit = (near.a * near_hit + (1.0 - near.a) * far.a * far_hit) / max(color.a, 0.001);
        return Fragment(color, vec2<f32>(hit * -p_view.z, depth));
    }
}
