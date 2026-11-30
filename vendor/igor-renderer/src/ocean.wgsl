struct Wave {
    direction: vec4<f32>,
    phase: vec4<f32>,
}
struct Params {
    viewport: vec4<u32>,
    forward: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    projection: vec4<f32>,
    radial: vec4<f32>,
    sea: vec4<f32>,
    optics: vec4<f32>,
    sun: vec4<f32>,
    wind: vec4<f32>,
    wave_side: vec4<f32>,
    shelf_origin: vec4<f32>,
    shelf_east: vec4<f32>,
    shelf_north: vec4<f32>,
    waves: array<Wave, 8>,
}
@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(2) var shelf: texture_2d<f32>;
@group(0) @binding(3) var scene_color: texture_2d<f32>;
@group(0) @binding(4) var scene_depth: texture_depth_2d;
@group(0) @binding(5) var point_color: texture_storage_2d<rgba16float, write>;
@group(0) @binding(6) var point_depth: texture_storage_2d<r32float, write>;
@group(0) @binding(7) var<storage, read_write> visible_tiles: array<u32>;
@group(0) @binding(8) var<storage, read_write> indirect: array<atomic<u32>>;
@group(0) @binding(9) var<storage, read_write> spray: array<atomic<u32>>;

const TAU: f32 = 6.28318530718;
const BREAKER_INDEX: f32 = 0.78;
const SHELL: f32 = 10.0;

fn unit(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let length2 = dot(v, v);
    if length2 < 0.00000001 { return fallback; }
    return v * inverseSqrt(length2);
}

fn eye_radius() -> f32 { return p.sea.x + p.radial.w; }
fn radial(relative: vec3<f32>) -> vec3<f32> {
    return normalize(p.radial.xyz + relative / eye_radius());
}
fn elevation(relative: vec3<f32>) -> f32 {
    let r = eye_radius();
    let change = 2.0 * r * dot(relative, p.radial.xyz) + dot(relative, relative);
    let radius = sqrt(max(r * r + change, 0.0));
    return p.radial.w + change / max(radius + r, 1.0);
}
fn ray_sphere(ray: vec3<f32>, height: f32) -> vec2<f32> {
    let b = eye_radius() * dot(p.radial.xyz, ray);
    let c = (p.radial.w - height) * (2.0 * p.sea.x + p.radial.w + height);
    let d = b * b - c;
    if d < 0.0 { return vec2<f32>(-1.0); }
    let root = sqrt(d);
    let q = -b + select(-root, root, b < 0.0);
    if abs(q) < 0.00001 { return vec2<f32>(0.0); }
    let other = c / q;
    return vec2<f32>(min(q, other), max(q, other));
}

fn camera_ray(pixel: vec2<f32>) -> vec3<f32> {
    let ndc = pixel / vec2<f32>(p.viewport.xy) * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let plane = (ndc + p.projection.zw) / p.projection.xy;
    return p.forward.xyz + p.right.xyz * plane.x + p.up.xyz * plane.y;
}
fn project(relative: vec3<f32>, z: f32) -> vec2<f32> {
    let view = vec2<f32>(dot(relative, p.right.xyz), dot(relative, p.up.xyz));
    let ndc = view * p.projection.xy / z - p.projection.zw;
    return (ndc * vec2<f32>(0.5, -0.5) + 0.5) * vec2<f32>(p.viewport.xy);
}
fn in_view(pixel: vec2<f32>) -> bool {
    return all(pixel >= vec2<f32>(0.0)) && all(pixel < vec2<f32>(p.viewport.xy));
}
fn opaque_depth(pixel: vec2<i32>) -> f32 {
    return textureLoad(scene_depth, pixel, 0);
}
fn scene_z(pixel: vec2<i32>) -> f32 {
    let d = (opaque_depth(pixel) - p.right.w) * p.up.w;
    if !(d > 0.0) { return 1e15; }
    return p.forward.w / d;
}

struct Bed {
    height: f32,
    ocean: f32,
    slope: vec3<f32>,
}
fn global_bed(up: vec3<f32>) -> Bed {
    let a = abs(up);
    var face = 0u;
    var plane: vec2<f32>;
    if a.x > a.y && a.x > a.z {
        if up.x < 0.0 { plane = vec2<f32>(up.z, -up.y) / a.x; }
        else { face = 3u; plane = vec2<f32>(-up.y, up.z) / a.x; }
    } else if a.z > a.y {
        if up.z > 0.0 { face = 1u; plane = vec2<f32>(up.x, -up.y) / a.z; }
        else { face = 4u; plane = vec2<f32>(-up.y, up.x) / a.z; }
    } else if up.y > 0.0 { face = 2u; plane = vec2<f32>(up.x, up.z) / a.y; }
    else { face = 5u; plane = vec2<f32>(up.z, up.x) / a.y; }
    let warp = p.sea.y;
    let uv = 0.5 + 0.5 * plane * sqrt((1.0 + warp) / (1.0 + warp * plane * plane));
    let side = textureDimensions(atlas).x / 3u;
    let coord = clamp((uv - p.sea.z) * f32(side) - 0.5, vec2<f32>(0.0), vec2<f32>(f32(side - 1u)));
    let first = vec2<i32>(floor(coord));
    let second = min(first + 1, vec2<i32>(i32(side) - 1));
    let origin = vec2<i32>(i32(face % 3u), i32(face / 3u)) * i32(side);
    let w = fract(coord);
    let ll = textureLoad(atlas, origin + first, 0).rg;
    let lr = textureLoad(atlas, origin + vec2<i32>(second.x, first.y), 0).rg;
    let ul = textureLoad(atlas, origin + vec2<i32>(first.x, second.y), 0).rg;
    let ur = textureLoad(atlas, origin + second, 0).rg;
    let b = mix(mix(ll, lr, w.x), mix(ul, ur, w.x), w.y);
    return Bed(b.x, b.y, vec3<f32>(0.0));
}
fn shelf_bed(coords: vec2<f32>, side: u32, tier: u32, step: f32) -> Bed {
    let coord = clamp(coords / step + f32(side / 2u), vec2<f32>(0.0), vec2<f32>(f32(side - 1u)));
    let first = vec2<i32>(floor(coord));
    let second = min(first + 1, vec2<i32>(i32(side) - 1));
    let origin = vec2<i32>(0, i32(side * tier));
    let w = fract(coord);
    let ll = textureLoad(shelf, origin + first, 0).rg;
    let lr = textureLoad(shelf, origin + vec2<i32>(second.x, first.y), 0).rg;
    let ul = textureLoad(shelf, origin + vec2<i32>(first.x, second.y), 0).rg;
    let ur = textureLoad(shelf, origin + second, 0).rg;
    let b = mix(mix(ll, lr, w.x), mix(ul, ur, w.x), w.y);
    let grade = vec2<f32>(mix(lr.x - ll.x, ur.x - ul.x, w.y), mix(ul.x - ll.x, ur.x - lr.x, w.x)) / step;
    return Bed(b.x, b.y, p.shelf_east.xyz * grade.x + p.shelf_north.xyz * grade.y);
}
fn bed_mix(a: Bed, b: Bed, weight: f32) -> Bed {
    return Bed(mix(a.height, b.height, weight), mix(a.ocean, b.ocean, weight), mix(a.slope, b.slope, weight));
}
fn seabed(relative: vec3<f32>, up: vec3<f32>) -> Bed {
    if p.shelf_origin.w == 0.0 { return global_bed(up); }
    let rel = relative - p.shelf_origin.xyz;
    let coords = vec2<f32>(dot(rel, p.shelf_east.xyz), dot(rel, p.shelf_north.xyz));
    let extent = max(abs(coords.x), abs(coords.y));
    let side = textureDimensions(shelf).x;
    let fine = p.shelf_east.w * f32(side / 2u);
    let coarse = p.shelf_north.w * f32(side / 2u);
    if extent >= coarse { return global_bed(up); }
    if extent < fine * 0.78 { return shelf_bed(coords, side, 0u, p.shelf_east.w); }
    let broad = shelf_bed(coords, side, 1u, p.shelf_north.w);
    if extent < fine {
        return bed_mix(shelf_bed(coords, side, 0u, p.shelf_east.w), broad, smoothstep(fine * 0.78, fine, extent));
    }
    if extent > coarse * 0.82 { return bed_mix(broad, global_bed(up), smoothstep(coarse * 0.82, coarse, extent)); }
    return broad;
}

fn random(seed: u32) -> f32 {
    var x = seed;
    x = (x ^ (x >> 16u)) * 0x7feb352du;
    x = (x ^ (x >> 15u)) * 0x846ca68bu;
    return f32((x ^ (x >> 16u)) >> 8u) / 16777216.0;
}
fn noise2(coords: vec2<f32>) -> f32 {
    let i = vec2<i32>(floor(coords));
    let f = fract(coords);
    let w = f * f * (3.0 - 2.0 * f);
    let seed = bitcast<u32>(i.x) * 0x9e3779b9u + bitcast<u32>(i.y) * 0x85ebca6bu;
    return mix(mix(random(seed), random(seed + 0x9e3779b9u), w.x),
        mix(random(seed + 0x85ebca6bu), random(seed + 0x24eb2f24u), w.x), w.y);
}

struct Surface {
    height: f32,
    gradient: vec3<f32>,
    drift: vec3<f32>,
    breaker: f32,
    crest: f32,
    phase: f32,
    k: f32,
    heading: vec3<f32>,
    backwash: f32,
}

fn waves(relative: vec3<f32>, up: vec3<f32>, bed: Bed, footprint: f32, age: f32) -> Surface {
    let height = max(-bed.height, 0.24);
    let grade = length(bed.slope);
    let shore = unit(bed.slope, p.wind.xyz);
    let shallow = 1.0 - smoothstep(5.0, 33.0, height);
    let runup_zone = 1.0 - smoothstep(0.6, 8.0, height);
    let detail = 1.0 - smoothstep(4.0, 8.0, footprint);
    let shore_depth_gradient = select(vec3<f32>(0.0), -bed.slope, bed.height < -0.24);
    var surface = Surface(0.0, vec3<f32>(0.0), vec3<f32>(0.0), 0.0, 0.0, 0.0, 1.0, shore, 0.0);
    for (var i = 0u; i < 8u; i++) {
        let component = p.waves[i];
        let k = component.direction.w;
        let band = detail * (1.0 - smoothstep(1.0, 2.7, k * footprint));
        if band <= 0.0 { continue; }
        let travel = unit(component.direction.xyz - up * dot(component.direction.xyz, up), shore);
        var shoaling = 1.0;
        let kh0 = k * height;
        if kh0 < 5.0 {
            // Solve (k_local h) tanh(k_local h) = k_deep h at fixed frequency.
            var kh = max(kh0, sqrt(kh0));
            for (var iteration = 0u; iteration < 2u; iteration++) {
                let th = tanh(kh);
                kh -= (kh * th - kh0) / (th + kh * (1.0 - th * th));
            }
            let th = tanh(kh);
            let dispersion_gradient = th + kh * (1.0 - th * th);
            shoaling = clamp(inverseSqrt(dispersion_gradient), 0.85, 1.85);
        }
        let significant_height = 5.2 * p.optics.y * shoaling;
        let breaking = smoothstep(0.46, 0.94, significant_height / height) * shallow;
        let onshore = dot(travel, shore);
        // Integrate the shallow-to-deep wavenumber change across the local bed slope.
        let slope_inverse = 1.0 / max(grade, 0.025);
        let shallow_coordinate = min(sqrt(kh0), 1.0);
        let slowdown = 1.0 - shallow_coordinate;
        let shallow_k = k / shallow_coordinate;
        let delay = slowdown * slowdown * slope_inverse;
        let delay_gradient = shore_depth_gradient * ((k - shallow_k) * slope_inverse);
        let bend = onshore * smoothstep(0.001, 0.025, grade);
        let phase = dot(relative, component.direction.xyz) * k + component.phase.y
            + component.phase.z * age + delay * bend;
        let tangent = component.direction.xyz - up * dot(component.direction.xyz, up);
        let phase_gradient = tangent * k + delay_gradient * bend;
        let carrier = cos(phase);
        let wave_sin = sin(phase);
        let second_cos = carrier * carrier - wave_sin * wave_sin;
        let second_sin = 2.0 * carrier * wave_sin;
        let capped = min(1.0, BREAKER_INDEX * height / max(significant_height, 0.01));
        let amp = component.phase.x * shoaling * capped * band;
        // Higher harmonics steepen the advancing face and sharpen the crest.
        let skew = 0.11 + 0.25 * breaking;
        let lean = 0.16 * breaking;
        surface.height += amp * (carrier + skew * second_cos + lean * second_sin);
        surface.gradient += phase_gradient * (amp * (-wave_sin - 2.0 * skew * second_sin + 2.0 * lean * second_cos));
        surface.drift += travel * (amp * (0.48 * wave_sin + 0.26 * breaking * second_sin));
        if i == 0u {
            surface.phase = phase;
            surface.k = max(length(phase_gradient), k);
            surface.heading = unit(phase_gradient, travel);
            surface.breaker = breaking;
            surface.crest = carrier;
        } else {
            surface.crest += carrier * 0.14 * band;
        }
        if i < 3u {
            // Long bores feed run-up. The reflected component propagates down the beach.
            let released = component.phase.x * runup_zone * band;
            let swash = 0.44 * cos(phase - 0.85) + 0.13 * cos(2.0 * phase + 1.4);
            let reflected_scale = 2.0 * max(bend, 0.0) * slope_inverse;
            let travel_from_shore = 2.0 * shallow_coordinate + max(kh0 - 1.0, 0.0);
            let back_phase = phase + reflected_scale * travel_from_shore + 1.9;
            let back_gradient = phase_gradient + reflected_scale * shallow_k * shore_depth_gradient;
            let backwash = 0.21 * cos(back_phase);
            let reflected_sin = sin(back_phase);
            surface.height += released * (swash + backwash);
            surface.gradient += phase_gradient * (released * (-0.44 * sin(phase - 0.85) - 0.26 * sin(2.0 * phase + 1.4)))
                - back_gradient * (released * 0.21 * reflected_sin);
            surface.backwash += released * reflected_sin;
        }
    }
    surface.height += detail * p.optics.y * (0.32 * runup_zone + 0.17 * shallow);
    return surface;
}

struct Hit {
    distance: f32,
    valid: bool,
}
fn ray_hit(ray: vec3<f32>, ray_start: f32, ray_limit: f32, pixel_angle: f32) -> Hit {
    let outer = ray_sphere(ray, SHELL);
    if outer.y <= 0.0 || outer.x >= ray_limit { return Hit(0.0, false); }
    let mean = ray_sphere(ray, 0.0);
    let rest = select(mean.y, mean.x, mean.x > 0.0);
    let first = max(outer.x, ray_start);
    if rest * pixel_angle > 8.0 || rest > 25000.0 {
        return Hit(rest, rest >= first && rest < ray_limit);
    }
    var stop = min(outer.y, ray_limit);
    let inner = ray_sphere(ray, -SHELL);
    if inner.x > first { stop = min(stop, inner.x); }
    if rest > 0.0 { stop = min(stop, rest + 75.0); }
    else { stop = min(stop, first + 150.0); }
    if stop <= first { return Hit(0.0, false); }
    let initial = ray * clamp(rest, first, stop);
    let base_bed = seabed(initial, radial(initial));
    if base_bed.ocean < 0.01 && base_bed.height > 4.0 { return Hit(0.0, false); }

    var t = first;
    var last = t;
    var last_sign = 0.0;
    for (var i = 0u; i < 16u; i++) {
        let at = ray * t;
        let up = radial(at);
        var local = base_bed;
        if base_bed.height > -35.0 && t * pixel_angle < 4.0 { local = seabed(at, up); }
        let s = waves(at, up, local, max(t * pixel_angle, 0.03), 0.0);
        let error = elevation(at) - s.height;
        if abs(error) < 0.022 { return Hit(t, true); }
        if i > 0u && last_sign * error < 0.0 {
            var lo = last;
            var hi = t;
            for (var j = 0u; j < 5u; j++) {
                let m = (lo + hi) * 0.5;
                let pos = ray * m;
                let outward = radial(pos);
                var bottom = base_bed;
                if base_bed.height > -35.0 && m * pixel_angle < 4.0 { bottom = seabed(pos, outward); }
                let middle = waves(pos, outward, bottom, max(m * pixel_angle, 0.03), 0.0);
                if (elevation(pos) - middle.height) * last_sign > 0.0 { lo = m; }
                else { hi = m; }
            }
            return Hit((lo + hi) * 0.5, true);
        }
        if t >= stop { break; }
        last = t;
        last_sign = error;
        let slope = abs(dot(ray, up)) + min(length(s.gradient), 1.4) + 0.26;
        t = min(stop, t + clamp(abs(error) / slope, 0.18, 12.0));
    }
    if rest > first && rest < stop {
        let up = radial(ray * rest);
        let s = waves(ray * rest, up, base_bed, max(rest * pixel_angle, 0.03), 0.0);
        let denom = dot(ray, up);
        if abs(denom) > 0.035 {
            let corrected = rest + s.height / denom;
            if corrected > first && corrected < stop { return Hit(corrected, true); }
        }
    }
    return Hit(0.0, false);
}

struct Lip {
    t: f32,
    normal: vec3<f32>,
    valid: bool,
}
fn breaking_lip(ray: vec3<f32>, t: f32, up: vec3<f32>, bed: Bed, s: Surface) -> Lip {
    let empty = Lip(t, up, false);
    if s.breaker < 0.45 || s.crest < 0.26 || bed.height > -0.55 || t > 380.0 { return empty; }
    let phase = fract(s.phase / TAU + 0.5) * TAU - 0.5 * TAU;
    if abs(phase) > 0.95 { return empty; }
    // Intersect the forward arc of the crest sheet in the vertical travel plane.
    let radius = clamp(-0.15 * bed.height, 0.16, 0.74) * s.breaker;
    let origin = vec2<f32>(phase / s.k - radius * 0.7, elevation(ray * t) - s.height - radius * 0.22);
    let direction = vec2<f32>(dot(ray, s.heading), dot(ray, up));
    let aa = dot(direction, direction);
    let bb = dot(direction, origin);
    let disc = bb * bb - aa * (dot(origin, origin) - radius * radius);
    if aa < 0.001 || disc < 0.0 { return empty; }
    let hit = (-bb - sqrt(disc)) / aa;
    let n = (origin + direction * hit) / radius;
    if t + hit <= 0.002 || hit >= 0.0 || hit < -8.0 || n.x < -0.4 || n.y < -0.72 { return empty; }
    return Lip(t + hit, unit(s.heading * n.x + up * n.y, up), true);
}

fn wind_coordinates(relative: vec3<f32>) -> vec2<f32> {
    return p.optics.zw + vec2<f32>(dot(relative, p.wind.xyz), dot(relative, p.wave_side.xyz));
}
fn foam_amount(relative: vec3<f32>, bed: Bed, s: Surface, lip: bool, footprint: f32) -> f32 {
    let uv = wind_coordinates(relative);
    let time = p.sea.w;
    let swirl = noise2(uv * 0.21 + vec2<f32>(time * 0.42, -time * 0.59));
    let fibers = noise2(vec2<f32>(uv.x * 0.31, uv.y * 1.9) + swirl * 1.4 + vec2<f32>(-time * 0.8, time * 0.27));
    let crest = smoothstep(0.37, 0.92, s.crest + 0.13 * swirl) * s.breaker;
    let wake = smoothstep(0.04, 0.76, cos(s.phase - 1.72 + swirl)) * s.breaker;
    let wind_whitecaps = smoothstep(0.97, 1.22, s.crest + 0.25 * swirl) * p.optics.y * 0.56;
    let swash = (1.0 - smoothstep(0.05, 0.76, s.height - bed.height))
        * (1.0 - smoothstep(0.45, 2.4, abs(bed.height))) * (1.0 - smoothstep(0.07, 0.6, s.backwash + 0.25));
    let trail = wake * smoothstep(0.39, 0.72, mix(fibers, swirl, 0.45));
    let aeration = max(crest, max(trail, max(wind_whitecaps, swash)));
    let density = mix(0.52 + 0.48 * fibers, 0.78, smoothstep(0.14, 2.5, footprint));
    return clamp(max(aeration, select(0.0, 1.0, lip)) * density, 0.0, 1.0);
}

fn reflect_sky(direction: vec3<f32>, up: vec3<f32>) -> vec3<f32> {
    let h = clamp(dot(direction, up), 0.0, 1.0);
    let horizon = vec3<f32>(0.35, 0.43, 0.48);
    let zenith = vec3<f32>(0.12, 0.20, 0.30);
    let sun_glow = pow(max(dot(direction, p.sun.xyz), 0.0), 12.0);
    return mix(horizon, zenith, sqrt(h)) + vec3<f32>(0.78, 0.57, 0.34) * sun_glow * 0.32;
}
fn shade(pixel: vec2<i32>, relative: vec3<f32>, ray: vec3<f32>, up: vec3<f32>, normal: vec3<f32>, bed: Bed, foam: f32, z: f32) -> vec3<f32> {
    let ndv = max(dot(normal, -ray), 0.0);
    let fresnel = 0.0204 + 0.9796 * pow(1.0 - ndv, 5.0);
    let reflected = reflect(ray, normal);
    let reflection = reflect_sky(reflected, up);
    let surface_depth = max(elevation(relative) - bed.height, 0.0);
    let refracted_ray = refract(ray, normal, 1.0 / 1.333);
    let bed_path = surface_depth / max(-dot(refracted_ray, up), 0.18);
    let projected_bed = relative + refracted_ray * min(bed_path, 60.0);
    let center = vec2<f32>(pixel) + 0.5;
    let refracted_z = dot(projected_bed, p.forward.xyz);
    let frame_offset = vec2<i32>(p.viewport.zw);
    var through = pixel + frame_offset;
    if refracted_z > p.forward.w {
        let shift = project(projected_bed, refracted_z) - center;
        let candidate = center + clamp(shift, vec2<f32>(-22.0), vec2<f32>(22.0));
        if in_view(candidate) {
            let refracted = vec2<i32>(candidate) + frame_offset;
            if scene_z(refracted) > z + 0.08 { through = refracted; }
        }
    }
    let bed_z = scene_z(through);
    let bottom_path = min(bed_path, max(bed_z - z, 0.0) / max(dot(refracted_ray, p.forward.xyz), 0.25));
    let absorption = exp(-vec3<f32>(0.49, 0.18, 0.108) * bottom_path);
    let scattering = mix(vec3<f32>(0.012, 0.066, 0.090), vec3<f32>(0.029, 0.116, 0.113), exp(-surface_depth * 0.15));
    let transmitted = textureLoad(scene_color, through, 0).rgb * absorption
        + scattering * (1.0 - absorption) * p.optics.x;
    let half_vector = unit(p.sun.xyz - ray, normal);
    let roughness = mix(0.075, 0.22, foam);
    let a2 = roughness * roughness;
    let ndh = max(dot(normal, half_vector), 0.0);
    let ggx = a2 / (3.14159265 * pow(1.0 + (a2 - 1.0) * ndh * ndh, 2.0));
    let sun_visible = smoothstep(-0.035, 0.09, dot(up, p.sun.xyz));
    let ndl = max(dot(normal, p.sun.xyz), 0.0);
    let glint = min(3.2, ggx * (0.07 + 0.21 * fresnel) * ndl) * sun_visible;
    let clean = mix(transmitted, reflection * p.optics.x, fresnel) + vec3<f32>(1.0, 0.82, 0.60) * glint * p.optics.x;
    let white = vec3<f32>(0.66, 0.74, 0.75) * (0.57 + 0.43 * ndl * sun_visible) * p.optics.x;
    return mix(clean, white, foam * 0.93);
}

@compute @workgroup_size(8, 8)
fn generate_spray(@builtin(global_invocation_id) id: vec3<u32>) {
    if p.shelf_origin.w == 0.0 || p.optics.y < 0.2 || abs(p.radial.w) > 220.0 { return; }
    let spacing = select(1.75, 5.0, id.z == 1u);
    let cell = vec2<i32>(floor(p.optics.zw / spacing)) + vec2<i32>(id.xy) - 48;
    let seed = bitcast<u32>(cell.x) * 9719u + bitcast<u32>(cell.y) * 18041u + id.z * 33937u;
    let offset = (vec2<f32>(cell) + vec2<f32>(random(seed + 91u), random(seed + 123u))) * spacing - p.optics.zw;
    let extent = max(abs(offset.x), abs(offset.y));
    if (id.z == 0u && extent > 78.0) || (id.z == 1u && extent <= 78.0) { return; }
    let center = p.wind.xyz * offset.x + p.wave_side.xyz * offset.y - p.radial.xyz * p.radial.w;
    let center_z = dot(center, p.forward.xyz);
    if center_z < -14.0 || center_z > 360.0 { return; }
    let up = radial(center);
    let source = center - up * elevation(center);
    let bed = seabed(source, up);
    if bed.ocean < 0.025 || bed.height > 0.6 || bed.height < -17.0 { return; }
    for (var kind = 0u; kind < 3u; kind++) {
        let key = seed + kind * 278327u;
        let clock = p.sea.w * 0.8 + random(key + 83u) * 57.0;
        let age = fract(clock) * 1.25;
        let mist = kind > 0u;
        let life = select(0.53, 1.19, mist);
        if age >= life { continue; }
        let born = key + u32(floor(clock)) * 93887u;
        let crest = waves(source, up, bed, 0.2, age);
        if crest.breaker < 0.40 || crest.crest < select(0.66, 0.43, mist) { continue; }
        let side = unit(cross(up, crest.heading), p.shelf_east.xyz);
        let ejection = crest.heading * (1.9 + 3.8 * random(born + 1u))
            + side * (random(born + 2u) - 0.5) * 4.0;
        let vertical = select(2.7, 3.8, mist) + 4.0 * random(born + 3u);
        let airborne = select(vertical * age - 4.905 * age * age,
            vertical * (1.0 - exp(-1.9 * age)) / 1.9 - 0.8 * age, mist);
        if airborne <= 0.0 { continue; }
        let at = source + crest.drift + up * (crest.height + airborne + 0.08)
            + ejection * age + p.wind.xyz * (age * age * select(0.65, 3.5, mist));
        let z = dot(at, p.forward.xyz);
        if z <= p.forward.w { continue; }
        let projected = project(at, z);
        if !in_view(projected) { continue; }
        let pixel = vec2<u32>(projected);
        let fade = (1.0 - age / life) * (1.0 - smoothstep(135.0, 360.0, z));
        let opacity = u32(round(select(0.93, 0.34, mist) * fade * 255.0));
        if opacity == 0u { continue; }
        let reverse = p.forward.w / z;
        // Lower bits carry opacity. Larger positive reverse-Z wins a pixel.
        let packed = (bitcast<u32>(reverse) & 0xffffff00u) | opacity;
        atomicMax(&spray[pixel.x + pixel.y * p.viewport.x], packed);
    }
}

var<workgroup> tile_visible: atomic<u32>;
@compute @workgroup_size(8, 8)
fn generate_ocean(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    if lane == 0u { atomicStore(&tile_visible, 0u); }
    workgroupBarrier();
    if all(id.xy < p.viewport.xy) {
        let pixel = vec2<i32>(id.xy);
        let frame_pixel = pixel + vec2<i32>(p.viewport.zw);
        let primary = camera_ray(vec2<f32>(pixel) + 0.5);
        let ray_length = length(primary);
        let ray = primary / ray_length;
        let opaque_z = scene_z(frame_pixel);
        let angular_pixel = 2.0 / (f32(p.viewport.y) * p.projection.y);
        let hit = ray_hit(ray, p.forward.w * ray_length + 0.0001, opaque_z * ray_length, angular_pixel);
        var d = 0.0;
        var color = vec3<f32>(0.0);
        if hit.valid {
            var t = hit.distance;
            var at = ray * t;
            let up = radial(at);
            let bed = seabed(at, up);
            let footprint = max(0.025, t * angular_pixel);
            let s = waves(at, up, bed, footprint, 0.0);
            let lip = breaking_lip(ray, t, up, bed, s);
            if lip.valid { t = lip.t; at = ray * t; }
            let z = t / ray_length;
            let wet = bed.ocean >= 0.025 && elevation(at) > bed.height + 0.015;
            if wet && z > p.forward.w && z < opaque_z {
                var normal = select(normalize(up - s.gradient), lip.normal, lip.valid);
                if dot(normal, ray) > 0.0 { normal = -normal; }
                let foam = foam_amount(at, bed, s, lip.valid, footprint);
                color = shade(pixel, at, ray, up, normal, bed, foam, z);
                d = p.forward.w / z;
            }
        }
        let drop_key = atomicLoad(&spray[id.x + id.y * p.viewport.x]);
        let drop_depth = bitcast<f32>(drop_key & 0xffffff00u);
        if drop_depth > max(d, p.forward.w / opaque_z) {
            if d == 0.0 { color = textureLoad(scene_color, frame_pixel, 0).rgb; }
            let white = vec3<f32>(0.77, 0.88, 0.94) * p.optics.x;
            color = mix(color, white, f32(drop_key & 255u) / 255.0);
            d = drop_depth;
        }
        textureStore(point_depth, pixel, vec4<f32>(d));
        if d > 0.0 {
            textureStore(point_color, pixel, vec4<f32>(color, 1.0));
            atomicStore(&tile_visible, 1u);
        }
    }
    workgroupBarrier();
    if lane == 0u && atomicLoad(&tile_visible) != 0u {
        let i = atomicAdd(&indirect[0], 64u) / 64u;
        visible_tiles[i] = group.x + group.y * ((p.viewport.x + 7u) / 8u);
    }
}
