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
    waves: array<Wave, 16>,
    physics_origin: vec4<f32>,
    physics_east: vec4<f32>,
    physics_north: vec4<f32>,
    physics_up: vec4<f32>,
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
@group(0) @binding(9) var<storage, read_write> surface_samples: array<atomic<u32>>;

// position.w = remaining lifetime; velocity.w = entrained air/foam.
struct SurfParticle {
    position: vec4<f32>,
    velocity: vec4<f32>,
}
@group(0) @binding(10) var<storage, read_write> surf_particles: array<SurfParticle>;
@group(0) @binding(11) var<storage, read_write> surf_buckets: array<atomic<u32>>;

const TAU: f32 = 6.28318530718;
const WAVE_BOUND: f32 = 12.0;
const GEOMETRY_END: f32 = 2.5;
const ORBIT_OCEAN_ALTITUDE: f32 = 12000.0;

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

// Spatially continuous swell groups. CPU supplies wrapped world coordinates
// (period 4096 m); both modulation frequencies are integer multiples of it.
fn pixel_angle() -> f32 {
    return 2.0 / (f32(p.viewport.y) * p.projection.y);
}
fn smooth_derivative(x: f32, a: f32, b: f32) -> f32 {
    let t = clamp((x - a) / (b - a), 0.0, 1.0);
    return 6.0 * t * (1.0 - t) / (b - a);
}
fn group_phases(base: vec3<f32>) -> vec2<f32> {
    let uv = p.optics.zw + vec2<f32>(dot(base, p.wind.xyz), dot(base, p.wave_side.xyz));
    if p.sun.w > 3.5 {
        // Integer harmonics of the wrapped world coordinates/time: no
        // discontinuity when the floating origin or the 4096 m wrap changes.
        return vec2<f32>(
            dot(uv,vec2<f32>(39.0,17.0))-p.sea.w*83.0,
            dot(uv,vec2<f32>(71.0,-29.0))-p.sea.w*137.0
        )*(TAU/4096.0);
    }
    return vec2<f32>(
        dot(uv, vec2<f32>(3.0, 11.0)) * (TAU / 4096.0),
        dot(uv, vec2<f32>(7.0, -19.0)) * (TAU / 4096.0) + 1.9
    );
}
fn group_amplitude(phases: vec2<f32>) -> f32 {
    if p.sun.w > 3.5 { return 1.0+0.29*cos(phases.x)+0.19*cos(phases.y); }
    return 1.0 + 0.26 * cos(phases.x) + 0.17 * cos(phases.y);
}
fn group_gradient(phases: vec2<f32>, up: vec3<f32>) -> vec3<f32> {
    let a = (3.0 * p.wind.xyz + 11.0 * p.wave_side.xyz) * (TAU / 4096.0);
    let b = (7.0 * p.wind.xyz - 19.0 * p.wave_side.xyz) * (TAU / 4096.0);
    var g = -0.26 * sin(phases.x) * a - 0.17 * sin(phases.y) * b;
    if p.sun.w > 3.5 {
        g = (-0.29*sin(phases.x)*(39.0*p.wind.xyz+17.0*p.wave_side.xyz)
            -0.19*sin(phases.y)*(71.0*p.wind.xyz-29.0*p.wave_side.xyz))*(TAU/4096.0);
    }
    return g - up * dot(g, up);
}
fn shallow_scale(depth: f32) -> f32 {
    if p.sun.w > 3.5 {
        // Shoaling envelope with damping in the swash, not a local phase
        // rescale (which would break spatial and temporal continuity).
        return (0.18+0.82*smoothstep(0.0,1.15,depth))
            *(1.0+0.20*(1.0-smoothstep(1.3,7.0,depth)));
    }
    return 0.24 + 0.76 * smoothstep(0.0, 2.4, depth);
}
// Gerstner-type displacement: horizontal convergence sharpens the crest.
// The same world-space phase drives all samples, regardless of sampling LOD.
// Stronger convergence and forward crest lean in the shallow surf.
fn geometry_band(base: vec3<f32>) -> f32 {
    return 1.0 - smoothstep(1.0, GEOMETRY_END, length(base) * pixel_angle());
}
fn coastal_factor(depth: f32) -> f32 {
    return 1.0 - smoothstep(1.0, 12.0, depth);
}
fn orbit_strength(depth: f32) -> f32 {
    if p.sun.w > 3.5 { return mix(0.58,0.88,coastal_factor(depth)); }
    return mix(0.62, 1.05, coastal_factor(depth));
}
fn geometry_wave_count() -> u32 { return select(6u,12u,p.sun.w > 3.5); }
fn wave_band(base: vec3<f32>, k: f32) -> f32 {
    if p.sun.w <= 3.5 { return 1.0; }
    return 1.0-smoothstep(0.55,1.55,k*length(base)*pixel_angle());
}
fn wave_skew(depth: f32, i: u32) -> vec2<f32> {
    let coastal=coastal_factor(depth);
    if p.sun.w > 3.5 {
        let factor=select(1.0,0.45,i>=6u);
        return vec2<f32>(0.07+0.15*coastal,0.14*coastal)*factor;
    }
    return vec2<f32>(0.10+0.12*coastal,0.10*coastal);
}

struct ShoreFlow {
    rise: f32,
    gradient: vec3<f32>,
    current: vec3<f32>,
    foam_shift: vec3<f32>,
    advance: f32,
    backwash: f32,
    collision: f32,
}

fn shore_flow(base: vec3<f32>, up: vec3<f32>, bed: Bed, age: f32) -> ShoreFlow {
    let still = ShoreFlow(0.0, vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0), 0.0, 0.0, 0.0);
    if p.sun.w <= 3.5 || bed.ocean < 0.025 || bed.height <= -3.2
        || bed.height >= 1.65 || p.optics.y <= 0.18 {
        return still;
    }
    let slope = bed.slope - up * dot(bed.slope, up);
    let grade = length(slope);
    if grade < 0.01 || grade >= 0.7 { return still; }
    let uphill = slope / grade;
    let carrier = p.waves[4u];
    let approach = dot(carrier.direction.xyz, uphill);
    if approach <= 0.04 { return still; }

    // Sample the incident crest near the mean shoreline. Neighboring
    // points across a beach share the same run-up and drainage cycle.
    let offset = clamp(bed.height / max(grade, 0.065), -16.0, 16.0);
    let shore = base - uphill * offset;
    let phase = dot(shore, carrier.direction.xyz) * carrier.direction.w
        + carrier.phase.y + carrier.phase.z * age;
    let cycle = fract(-phase / TAU);
    let runup = smoothstep(0.02, 0.27, cycle) * (1.0 - smoothstep(0.32, 0.91, cycle));
    let advance = smoothstep(0.00, 0.12, cycle) * (1.0 - smoothstep(0.22, 0.43, cycle));
    let drain = smoothstep(0.30, 0.56, cycle) * (1.0 - smoothstep(0.89, 1.0, cycle));
    // The following crest meets the return flow on the submerged part of the beach.
    let meeting = drain * smoothstep(0.69, 0.89, cycle);
    let seaward = 1.0 - smoothstep(-0.9, 0.25, bed.height);
    let swell = p.waves[2u];
    let surge = 1.0 + 0.28 * cos(dot(shore, swell.direction.xyz) * swell.direction.w
        + swell.phase.y + swell.phase.z * age);
    let strength = smoothstep(0.04, 0.5, approach)
        * smoothstep(0.01, 0.038, grade) * (1.0 - smoothstep(0.38, 0.7, grade))
        * smoothstep(0.18, 0.85, p.optics.y) * surge;
    let lower = smoothstep(-3.2, -0.75, bed.height);
    let upper = 1.0 - smoothstep(0.8, 1.65, bed.height);
    let weight = strength * lower * upper;
    let rise = 0.74 * runup - 0.25 * drain + 0.24 * meeting * seaward;
    let rise_slope = rise * (smooth_derivative(bed.height, -3.2, -0.75) * upper
        - lower * smooth_derivative(bed.height, 0.8, 1.65))
        - 0.24 * meeting * lower * upper * smooth_derivative(bed.height, -0.9, 0.25);
    let foam_shift = uphill * (weight * (2.8 * runup - 3.2 * drain * smoothstep(0.40, 0.98, cycle)));
    return ShoreFlow(rise * weight, slope * (strength * rise_slope),
        uphill * (weight * (2.1 * advance - 1.6 * drain)),
        foam_shift, weight * advance, weight * drain, weight * meeting * seaward);
}

struct Displacement {
    height: f32,
    horizontal: vec3<f32>,
    gradient: vec3<f32>,
    swash: ShoreFlow,
}
fn wave_sample(base: vec3<f32>, up: vec3<f32>, bed: Bed, age: f32, plane: bool) -> Displacement {
    let depth = max(-bed.height, 0.0);
    let band = geometry_band(base);
    let scale = shallow_scale(depth) * band
        * group_amplitude(group_phases(base));
    var h = 0.0;
    var horizontal = vec3<f32>(0.0);
    var gradient = vec3<f32>(0.0);
    for (var i = 0u; i < geometry_wave_count(); i++) {
        let w = p.waves[i];
        let shape = wave_skew(depth,i);
        let skew = shape.x;
        let lean = shape.y;
        let amplitude = w.phase.x * wave_band(base,w.direction.w);
        if amplitude == 0.0 { continue; }
        let phase = dot(base, w.direction.xyz) * w.direction.w + w.phase.y + w.phase.z * age;
        let c = cos(phase);
        let sn = sin(phase);
        let c2 = 2.0 * c * c - 1.0;
        let s2 = 2.0 * sn * c;
        let travel = w.direction.xyz - up * dot(w.direction.xyz, up);
        h += amplitude * (c + skew * c2 + lean * s2);
        horizontal -= travel * (amplitude * sn);
        if plane {
            gradient += amplitude * w.direction.w * travel
                * (-sn - 2.0 * skew * s2 + 2.0 * lean * c2);
        }
    }
    let swash = shore_flow(base, up, bed, age);
    return Displacement(h * scale + swash.rise * band, horizontal * (scale * orbit_strength(depth)),
        gradient * scale + swash.gradient * band, swash);
}
fn wave_displacement_at(base: vec3<f32>, up: vec3<f32>, bed: Bed, age: f32) -> Displacement {
    return wave_sample(base, up, bed, age, false);
}
fn wave_displacement(base: vec3<f32>, up: vec3<f32>, bed: Bed) -> Displacement {
    return wave_displacement_at(base, up, bed, 0.0);
}
fn hash01(seed: u32) -> f32 {
    var x = seed;
    x = (x ^ (x >> 16u)) * 0x7feb352du;
    x = (x ^ (x >> 15u)) * 0x846ca68bu;
    return f32((x ^ (x >> 16u)) >> 8u) / 16777216.0;
}
fn foam_hash(cell: vec2<i32>, mask: u32) -> f32 {
    let c = bitcast<vec2<u32>>(cell) & vec2<u32>(mask);
    return hash01(c.x * 0x9e3779b9u + c.y * 0x85ebca6bu);
}
fn foam_noise(uv: vec2<f32>, mask: u32) -> f32 {
    let cell = vec2<i32>(floor(uv));
    let f = fract(uv);
    let t = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(foam_hash(cell, mask), foam_hash(cell + vec2<i32>(1, 0), mask), t.x),
        mix(foam_hash(cell + vec2<i32>(0, 1), mask), foam_hash(cell + vec2<i32>(1, 1), mask), t.x),
        t.y);
}
// A single bounded inverse correction for the projected position. This is
// not ray marching: estimate the material coordinate from the displaced point.
// Use the exact same horizontal displacement formula as the generation pass.
fn inverse_material_position(spatial: vec3<f32>, up: vec3<f32>, bed: Bed) -> vec3<f32> {
    let band = geometry_band(spatial);
    if band <= 0.0 { return spatial; }
    let depth = max(-bed.height, 0.0);
    let scale = shallow_scale(depth) * band * orbit_strength(depth)
        * group_amplitude(group_phases(spatial));
    var offset = vec3<f32>(0.0);
    for (var i = 0u; i < geometry_wave_count(); i++) {
        let w = p.waves[i];
        let amplitude=w.phase.x*wave_band(spatial,w.direction.w);
        if amplitude==0.0 { continue; }
        let phase = dot(spatial, w.direction.xyz) * w.direction.w + w.phase.y;
        let travel = w.direction.xyz - up * dot(w.direction.xyz, up);
        offset -= travel * (amplitude * sin(phase));
    }
    return spatial - offset * scale;
}

struct WaveOptics {
    gradient: vec3<f32>,
    foam: f32,
}
// Shade only the winning point. Use a local horizontal Jacobian to account
// for the converging Gerstner orbits in the surface normal. Derivatives of
// the slowly varying horizontal envelope are omitted for this approximation.
fn optical_surface(base: vec3<f32>, up: vec3<f32>, bed: Bed, surface_height: f32) -> WaveOptics {
    let depth = max(-bed.height, 0.0);
    let scale = shallow_scale(depth);
    var scale_gradient = -0.76 * bed.slope * smooth_derivative(depth, 0.0, 2.4);
    if p.sun.w > 3.5 {
        let a=0.18+0.82*smoothstep(0.0,1.15,depth);
        let b=1.0+0.20*(1.0-smoothstep(1.3,7.0,depth));
        scale_gradient = -bed.slope*(0.82*smooth_derivative(depth,0.0,1.15)*b
            -0.20*a*smooth_derivative(depth,1.3,7.0));
    }
    let footprint = max(length(base) * pixel_angle(), 0.025);
    let phases = group_phases(base);
    let envelope = group_amplitude(phases);
    let envelope_gradient = group_gradient(phases, up);
    let orbit = scale * envelope * geometry_band(base) * orbit_strength(depth);
    let tangent_wind = p.wind.xyz - up * dot(p.wind.xyz, up);
    let fallback = unit(cross(p.wave_side.xyz, up), vec3<f32>(1.0, 0.0, 0.0));
    let axis = unit(tangent_wind, fallback);
    let side = unit(cross(up, axis), p.wave_side.xyz);
    var jxx = 1.0;
    var jxy = 0.0;
    var jyy = 1.0;
    var gradient = vec3<f32>(0.0);
    var carrier_sum = 0.0;
    var crest_sum = 0.0;
    var wake_sum = 0.0;
    var front_sum = 0.0;
    let geometry_count=geometry_wave_count();
    for (var i = 0u; i < select(8u,16u,p.sun.w > 3.5); i++) {
        let w = p.waves[i];
        let k = w.direction.w;
        var band = 1.0 - smoothstep(0.65, 2.0, k * footprint);
        if p.sun.w > 3.5 && i < geometry_count { band=wave_band(base,k); }
        if band <= 0.0 && (p.sun.w>3.5 || i >= geometry_count || orbit <= 0.0) { continue; }
        let phase = dot(base, w.direction.xyz) * k + w.phase.y;
        let travel = w.direction.xyz - up * dot(w.direction.xyz, up);
        let c = cos(phase);
        let sn = sin(phase);
        let shape_parameters=wave_skew(depth,i);
        let h2 = select(shape_parameters.x, 0.0, i >= geometry_count);
        let l2 = select(shape_parameters.y, 0.0, i >= geometry_count);
        let strength = select(1.0, 1.35, i >= geometry_count);
        let amplitude = w.phase.x * band * strength;
        let shape = c + h2 * (2.0 * c * c - 1.0) + l2 * 2.0 * sn * c;
        gradient += amplitude * (-sn - 4.0 * h2 * sn * c
            + 2.0 * l2 * (c * c - sn * sn)) * k * travel;
        carrier_sum += amplitude * shape;
        if i < geometry_count {
            let tx = dot(travel, axis);
            let ty = dot(travel, side);
            let compression = orbit * w.phase.x * wave_band(base,k) * k * c;
            jxx -= compression * tx * tx;
            jxy -= compression * tx * ty;
            jyy -= compression * ty * ty;
            crest_sum += amplitude * max(c, 0.0);
            // At a fixed world point the phase decreases with time. Negative
            // phase is the wake of a crest that has already passed.
            wake_sum += amplitude * max(0.0, c * 0.45 - sn * 0.89);
            front_sum += amplitude * max(0.0, c * 0.72 + sn * 0.69);
        }
    }
    let raw = gradient * scale * envelope
        + carrier_sum * (scale_gradient * envelope + envelope_gradient * scale);
    let gx = dot(raw, axis);
    let gy = dot(raw, side);
    let jacobian = jxx * jyy - jxy * jxy;
    let det = max(jacobian, 0.18);
    let corrected = axis * ((jyy * gx - jxy * gy) / det)
        + side * ((jxx * gy - jxy * gx) / det);
    // White breaking crests, a slower moving foam wake, and lace in the
    // shore wash. Only evaluate texture in the active near-shore surf.
    var foam = 0.0;
    var forward_wash=0.0;
    if depth < 10.0 && footprint < 2.5 && p.optics.y > 0.18 {
        let surf = 1.0 - smoothstep(3.0, 10.0, depth);
        let breaking = smoothstep(0.18, 0.62, surface_height / max(depth, 0.55));
        let compression = 1.0 - smoothstep(0.42, 0.86, det);
        let crest = smoothstep(0.40, 1.18, crest_sum * scale * envelope);
        let wake = smoothstep(0.48, 1.35, wake_sum * scale * envelope);
        let wash = (1.0 - smoothstep(0.02, 0.60, surface_height - bed.height))
            * (1.0 - smoothstep(0.12, 1.20, abs(bed.height)));
        let uv = p.optics.zw + vec2<f32>(dot(base, p.wind.xyz), dot(base, p.wave_side.xyz));
        let drift = uv - vec2<f32>(p.sea.w, 0.0);
        let large = foam_noise(drift * 0.5, 2047u);
        var detail = 0.5;
        if footprint < 0.45 { detail = foam_noise(drift * 2.0 + vec2<f32>(large * 2.1, 0.0), 8191u); }
        let lace = smoothstep(0.31, 0.68, large * 0.70 + detail * 0.30);
        let front = smoothstep(0.35, 1.12, front_sum * scale * envelope);
        let whitecap = surf * max(crest, front * 0.9) * max(breaking, compression * 0.85);
        let trail = surf * wake * mix(0.20, 1.0, lace) * 0.86;
        if p.sun.w>3.5 {
            // Analytic approximation outside the persistent local field:
            // a broken tongue on the advancing face, not another crest.
            let ahead=smoothstep(0.035,0.30,(front_sum-0.72*crest_sum)*scale*envelope);
            forward_wash=surf*ahead*front*max(breaking,compression*0.65)
                *mix(0.30,1.0,lace)*0.45*smoothstep(0.18,0.8,p.optics.y)
                *(1.0-smoothstep(0.6,2.5,footprint));
        }
        foam = clamp(max(whitecap * mix(0.88, 1.0, lace),
            max(trail, wash * mix(0.40, 1.0, lace)))
            * smoothstep(0.18, 0.8, p.optics.y)
            * (1.0 - smoothstep(0.8, 2.5, footprint)), 0.0, 1.0);
    }
    if p.sun.w > 0.5 && footprint < 2.5 && p.optics.y > 0.18 {
        let uv = p.optics.zw + vec2<f32>(dot(base, p.wind.xyz), dot(base, p.wave_side.xyz));
        // Keep the breakup in material coordinates; do not generate regular
        // strips of opaque airborne points. Two scales give irregular bubbles
        // and larger coherent foam patches. This is instantaneous, not history.
        let drift = uv - vec2<f32>(p.sea.w * 0.45, 0.0);
        let foam_patch = foam_noise(drift * 0.5, 2047u);
        var bubbles = 0.5;
        if footprint < 0.55 {
            bubbles = foam_noise(drift * 2.0 + vec2<f32>(foam_patch * 2.0), 8191u);
        }
        let lace = smoothstep(0.27, 0.65, foam_patch * 0.68 + bubbles * 0.32);
        let source = 1.0 - smoothstep(0.30, 0.75, jacobian);
        let offshore = smoothstep(7.0, 20.0, depth) * source
            * smoothstep(0.45, 1.0, crest_sum * scale * envelope)
            * smoothstep(0.45, 0.9, p.optics.y);
        let breakup = mix(0.38, 1.0, lace);
        foam = max(foam * breakup, offshore * lace * (1.0 - smoothstep(0.8, 2.5, footprint)));
    }
    if p.sun.w > 3.5 {
        // The analytic mask is a thin residual film; dense foam is supplied
        // by the deposited bubble field and the falling crest itself.
        foam = max(foam*0.16,forward_wash);
    } else if p.sun.w > 2.5 { foam *= 0.48; }
    else if p.sun.w > 1.5 { foam *= 0.65; }
    return WaveOptics(corrected, foam);
}

fn mean_position(at: vec3<f32>) -> vec3<f32> {
    return at - radial(at) * elevation(at);
}

// The mean sphere fills gaps where geometric waves are at pixel scale.
// Use one local height correction in the overlap with the sampled surface.
fn distant_depth(ray: vec3<f32>, ray_length: f32, opaque_z: f32) -> f32 {
    let roots = ray_sphere(ray, 0.0);
    let t = select(roots.y, roots.x, roots.x > p.forward.w * ray_length);
    let footprint = t * pixel_angle();
    let minimum = select(GEOMETRY_END, 1.15, p.sun.w > 3.5);
    if t <= p.forward.w * ray_length || t / ray_length >= opaque_z || footprint < minimum { return 0.0; }
    let at = ray * t;
    let up = radial(at);
    let bed = seabed(at, up);
    if bed.ocean < 0.025 || bed.height > 0.0 { return 0.0; }
    var distance = t;
    if footprint < GEOMETRY_END {
        if bed.height > -1.5 { return 0.0; }
        let down = -dot(ray, up);
        if down > 0.025 {
            let material = inverse_material_position(at, up, bed);
            let height = wave_displacement(material, up, bed).height;
            let correction = clamp(height / down, -5.0, 5.0) * smoothstep(0.025, 0.09, down);
            distance -= correction;
        }
    }
    if distance <= p.forward.w * ray_length || distance / ray_length >= opaque_z { return 0.0; }
    return p.forward.w * ray_length / distance;
}

// One workgroup shares the bounds and basis of a 64-point sampling segment.
struct RingSegment {
    east: vec3<f32>,
    north: vec3<f32>,
    ring_radius: f32,
    radial_step: f32,
    vertical_offset: f32,
    angular_count: u32,
    visible: u32,
}
var<workgroup> ring_segment: RingSegment;

fn ocean_occlusion_dims() -> vec2<u32> { return (p.viewport.xy+31u)/32u; }
fn ocean_occlusion_base() -> u32 {
    let reduced=(p.viewport.xy+3u)/4u;
    return 3u*p.viewport.x*p.viewport.y+4u*reduced.x*reduced.y;
}
var<workgroup> ocean_far_depth: atomic<u32>;
const OCEAN_DRY_TILE: u32 = 1u;
fn ocean_tile_dry(q: vec2<u32>) -> bool {
    let dims=ocean_occlusion_dims();
    return atomicLoad(&surface_samples[ocean_occlusion_base()+q.x+q.y*dims.x])==OCEAN_DRY_TILE;
}
fn tile_cannot_see_water(group: vec2<u32>, far_z: f32) -> bool {
    let min_distance=p.waves[15].phase.w;
    let lo=vec2<f32>(group*32u)-vec2<f32>(5.0);
    let hi=vec2<f32>(min((group+1u)*32u,p.viewport.xy))+vec2<f32>(5.0);
    let a=camera_ray(lo);
    let b=camera_ray(vec2<f32>(hi.x,lo.y));
    let c=camera_ray(vec2<f32>(lo.x,hi.y));
    let d=camera_ray(hi);
    let max_ray=max(max(length(a),length(b)),max(length(c),length(d)));
    if min_distance>0.0 && far_z*max_ray+0.1<min_distance { return true; }
    let outward=min(min(dot(a,p.radial.xyz),dot(b,p.radial.xyz)),
        min(dot(c,p.radial.xyz),dot(d,p.radial.xyz)));
    return outward>=0.0 && p.radial.w+min_distance*outward/max(max_ray,1.0)>WAVE_BOUND+2.0;
}
// Max forward depth across all 1024 pixels of a tile. Zero is reserved
// for disabled/uninitialized data; sky has the existing far depth sentinel.
@compute @workgroup_size(8,8)
fn ocean_occlusion_tiles(@builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) lane: vec3<u32>,
    @builtin(local_invocation_index) index: u32) {
    if index==0u { atomicStore(&ocean_far_depth,0u); }
    workgroupBarrier();
    var far_z=0.0;
    for (var y=0u;y<4u;y++) {
        for (var x=0u;x<4u;x++) {
            let pix=group.xy*32u+lane.xy*4u+vec2<u32>(x,y);
            if all(pix<p.viewport.xy) {
                far_z=max(far_z,scene_z(vec2<i32>(pix+p.viewport.zw)));
            }
        }
    }
    atomicMax(&ocean_far_depth,bitcast<u32>(far_z));
    workgroupBarrier();
    if index==0u {
        let dims=ocean_occlusion_dims();
        let raw=atomicLoad(&ocean_far_depth);
        let value=select(raw,OCEAN_DRY_TILE,tile_cannot_see_water(group.xy,bitcast<f32>(raw)));
        atomicStore(&surface_samples[ocean_occlusion_base()+group.x+group.y*dims.x],value);
    }
}
fn ocean_tile_blocks(q: vec2<i32>, near_z: f32) -> bool {
    let dims=ocean_occlusion_dims();
    let raw=atomicLoad(&surface_samples[ocean_occlusion_base()+u32(q.x)+u32(q.y)*dims.x]);
    return raw==OCEAN_DRY_TILE || (raw!=0u && bitcast<f32>(raw)+0.05<near_z);
}
fn sphere_occluded(center: vec3<f32>, radius: f32) -> bool {
    if p.sun.w<=3.5 { return false; }
    let z=dot(center,p.forward.xyz);
    let near_z=z-radius;
    if near_z<=p.forward.w { return false; }
    let v=vec2<f32>(dot(center,p.right.xyz),dot(center,p.up.xyz));
    let screen=project(center,z);
    let extent=abs(p.projection.xy)*radius*(vec2<f32>(1.0)+abs(v)/z)/near_z
        *0.5*vec2<f32>(p.viewport.xy)+vec2<f32>(4.0);
    let dims=vec2<i32>(ocean_occlusion_dims());
    let lo=clamp(vec2<i32>(floor((screen-extent)/32.0)),vec2<i32>(0),dims-1);
    let hi=clamp(vec2<i32>(floor((screen+extent)/32.0)),vec2<i32>(0),dims-1);
    let span=hi-lo+1;
    // Keep the test bounded and skip immediately for an open center tile.
    if span.x*span.y>16 { return false; }
    let mid=(lo+hi)/2;
    if !ocean_tile_blocks(mid,near_z) { return false; }
    for (var y=lo.y;y<=hi.y;y++) {
        for (var x=lo.x;x<=hi.x;x++) {
            if !ocean_tile_blocks(vec2<i32>(x,y),near_z) { return false; }
        }
    }
    return true;
}
fn sphere_outside_view(center: vec3<f32>, radius: f32) -> bool {
    let z = dot(center, p.forward.xyz);
    if z + radius <= p.forward.w { return true; }
    let x = dot(center, p.right.xyz) * p.projection.x - z * p.projection.z;
    let y = dot(center, p.up.xyz) * p.projection.y - z * p.projection.w;
    // Each plane is unnormalized. Account for its exact normal length.
    let x_positive = length(p.right.xyz * p.projection.x - p.forward.xyz * (p.projection.z + 1.0));
    let x_negative = length(-p.right.xyz * p.projection.x + p.forward.xyz * (p.projection.z - 1.0));
    let y_positive = length(p.up.xyz * p.projection.y - p.forward.xyz * (p.projection.w + 1.0));
    let y_negative = length(-p.up.xyz * p.projection.y + p.forward.xyz * (p.projection.w - 1.0));
    return x - z > radius * x_positive || -x - z > radius * x_negative
        || y - z > radius * y_positive || -y - z > radius * y_negative;
}

// Place the seed on its local tangent plane at the pixel center.
fn centered_surface_z(at: vec3<f32>, normal: vec3<f32>, pixel: vec2<i32>, z: f32) -> f32 {
    let incidence = dot(normal, camera_ray(vec2<f32>(pixel) + 0.5));
    if abs(incidence) < 0.025 { return z; }
    let centered = dot(normal, at) / incidence;
    let limit = min(z * 0.06, 2.0);
    return clamp(centered, z - limit, z + limit);
}

@compute @workgroup_size(64)
fn generate_surface_points(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let up = p.radial.xyz;
    let first = group.x * 64u;
    if lane == 0u {
        ring_segment.visible = 0u;
        let counts = vec2<u32>(u32(p.wave_side.w), groups.y);
        let height = p.radial.w;
        let r = p.sea.x;
        let horizon_height = max(height + WAVE_BOUND, 0.1);
        let horizon = sqrt(horizon_height * (2.0 * r + horizon_height))
            + sqrt(WAVE_BOUND * (2.0 * r + WAVE_BOUND));
        let ring_extent = min(horizon, GEOMETRY_END / pixel_angle() + WAVE_BOUND + 2.0);
        let scale = max(abs(height) * 0.45, 0.65);
        let fraction = f32(group.y) / f32(counts.y - 1u);
        let spread = log(1.0 + ring_extent / scale);
        let distance = scale * (exp(spread * fraction) - 1.0);
        let radial_step = (scale + distance) * spread / f32(counts.y - 1u);
        let ratio = distance / max(sqrt(distance * distance + height * height), 0.1);
        let angular_count = select(max(16u, u32(ceil(f32(counts.x) * clamp(ratio, 0.0, 1.0)))), 1u, group.y == 0u);
        if first < angular_count {
            let axis = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(up.y) > 0.9);
            let east = normalize(cross(axis, up));
            let north = cross(up, east);
            let theta = distance / r;
            let half_sin = sin(theta * 0.5);
            let ring_radius = r * sin(theta);
            let vertical_offset = height + 2.0 * r * half_sin * half_sin;
            let last = min(first + 63u, angular_count - 1u);
            let middle = 0.5 * (f32(first) + f32(last));
            let azimuth = TAU * (middle + 0.5 * f32(group.y % 2u)) / f32(angular_count);
            let center = (east * cos(azimuth) + north * sin(azimuth)) * ring_radius - up * vertical_offset;
            // Maximum chord distance from the central angle to either edge.
            let half_angle = 0.5 * TAU * f32(last - first) / f32(angular_count);
            let jitter_margin = select(0.0, radial_step * 0.5 + ring_radius / f32(angular_count), p.sun.w > 3.5);
            let radius = 2.0 * abs(ring_radius) * sin(0.5 * half_angle) + WAVE_BOUND + 0.05 + jitter_margin;
            if (length(vec2<f32>(ring_radius, vertical_offset)) - jitter_margin) * pixel_angle() < GEOMETRY_END
                && !sphere_outside_view(center, radius) && !sphere_occluded(center,radius) {
                ring_segment.east = east;
                ring_segment.north = north;
                ring_segment.ring_radius = ring_radius;
                ring_segment.radial_step = radial_step;
                ring_segment.vertical_offset = vertical_offset;
                ring_segment.angular_count = angular_count;
                ring_segment.visible = 1u;
            }
        }
    }
    workgroupBarrier();
    if ring_segment.visible == 0u { return; }
    let angular_index = first + lane;
    if angular_index >= ring_segment.angular_count { return; }
    let physical = p.sun.w > 3.5;
    var azimuth_sample = f32(angular_index) + 0.5 * f32(group.y % 2u);
    var radius = ring_segment.ring_radius;
    var height = ring_segment.vertical_offset;
    if physical && group.y > 0u {
        // Stable, bounded offsets break the radial rows and angular spokes.
        let seed = group.y * 0x9e3779b9u + angular_index * 0x85ebca6bu;
        let radial_jitter = (hash01(seed) - 0.5) * 0.92 * ring_segment.radial_step;
        azimuth_sample += (hash01(seed ^ 0x68bc21ebu) - 0.5) * 0.30;
        radius += radial_jitter;
        height += ring_segment.ring_radius * radial_jitter / p.sea.x;
    }
    let azimuth = TAU * azimuth_sample / f32(ring_segment.angular_count);
    let tangent = ring_segment.east * cos(azimuth) + ring_segment.north * sin(azimuth);
    let base = tangent * radius - up * height;
    if length(base) * pixel_angle() >= GEOMETRY_END { return; }
    let z0 = dot(base, p.forward.xyz);
    if z0 + WAVE_BOUND <= p.forward.w { return; }
    let x0 = dot(base, p.right.xyz) * p.projection.x - z0 * p.projection.z;
    let y0 = dot(base, p.up.xyz) * p.projection.y - z0 * p.projection.w;
    let bound = max(z0, 0.0) + WAVE_BOUND * (2.0 + max(abs(p.projection.x), abs(p.projection.y)));
    if abs(x0) > bound || abs(y0) > bound { return; }
    let outward = radial(base);
    let bed = seabed(base, outward);
    if bed.ocean < 0.025 { return; }
    if p.sun.w>3.5 && bed.height>WAVE_BOUND+2.0 { return; }
    let displacement = wave_sample(base, outward, bed, 0.0, physical);
    let at = base + outward * displacement.height + displacement.horizontal;
    // In the surf the displaced point may move onto the beach or back into
    // the sea. Test the actual destination, not the original grid sample.
    var destination = bed;
    if bed.height > -12.0 {
        destination = seabed(at, radial(at));
    }
    if destination.ocean < 0.025 || displacement.height <= destination.height + 0.005 { return; }
    let z = dot(at, p.forward.xyz);
    if z <= p.forward.w { return; }
    let projected = project(at, z);
    if !in_view(projected) { return; }
    let pixel = vec2<u32>(projected);
    let frame_pixel = vec2<i32>(pixel + p.viewport.zw);
    let normal = outward - displacement.gradient;
    var centered_z = z;
    if physical {
        centered_z = centered_surface_z(at, normal, vec2<i32>(pixel), z);
        if displacement.height - destination.height < 0.25 {
            let centered = camera_ray(vec2<f32>(pixel) + 0.5) * centered_z;
            let clearance = displacement.height - destination.height
                + dot(centered - at, outward - destination.slope);
            if clearance <= 0.005 { return; }
        }
    }
    if centered_z <= p.forward.w || centered_z >= scene_z(frame_pixel) { return; }
    let d = p.forward.w / centered_z;
    atomicMax(&surface_samples[pixel.x + pixel.y * p.viewport.x], bitcast<u32>(d));
    // Keep direct winners separate from reconstruction seeds for nearby gaps.
    // The second plane is the old spray buffer, so VRAM usage is unchanged.
    if p.sun.w > 0.5 && length(at) * pixel_angle() < select(0.30, 0.65, physical) {
        let lower = vec2<i32>(floor(projected - vec2<f32>(0.5)));
        let direct = vec2<i32>(pixel);
        for (var y = 0; y < 2; y++) {
            for (var x = 0; x < 2; x++) {
                let q = lower + vec2<i32>(x, y);
                if all(q == direct) || any(q < vec2<i32>(0)) || any(q >= vec2<i32>(p.viewport.xy)) { continue; }
                let delta = vec2<f32>(q) + 0.5 - projected;
                if dot(delta, delta) > 0.85 * 0.85 { continue; }
                let index = p.viewport.x * p.viewport.y + u32(q.x) + u32(q.y) * p.viewport.x;
                var support_z = z;
                if physical { support_z = centered_surface_z(at, normal, q, z); }
                if support_z > p.forward.w {
                    atomicMax(&surface_samples[index], bitcast<u32>(p.forward.w / support_z));
                }
            }
        }
    }
}

fn support_depth(pixel: vec2<i32>) -> f32 {
    let index = p.viewport.x * p.viewport.y + u32(pixel.x) + u32(pixel.y) * p.viewport.x;
    return bitcast<f32>(atomicLoad(&surface_samples[index]));
}

fn sample_depth(pixel: vec2<i32>) -> f32 {
    if any(pixel < vec2<i32>(0)) || any(pixel >= vec2<i32>(p.viewport.xy)) { return 0.0; }
    let i = u32(pixel.x) + u32(pixel.y) * p.viewport.x;
    return bitcast<f32>(atomicLoad(&surface_samples[i]));
}

// Only reconstruct gaps bracketed by coherent water points. Do not spread points,
// copy foreground silhouettes, or blend water with terrain.
fn interpolate_depth(pixel: vec2<i32>) -> f32 {
    var best = 0.0;
    var best_difference = 1.0;
    for (var span = 1; span <= 3; span++) {
        for (var axis = 0u; axis < 4u; axis++) {
            var direction = vec2<i32>(1, 0);
            switch axis {
                case 1u: { direction = vec2<i32>(0, 1); }
                case 2u: { direction = vec2<i32>(1, 1); }
                case 3u: { direction = vec2<i32>(1, -1); }
                default: {}
            }
            let a = sample_depth(pixel - direction * span);
            let b = sample_depth(pixel + direction * span);
            if min(a, b) <= 0.0 { continue; }
            let difference = abs(a - b) / max(a, b);
            if difference <= 0.065 && difference < best_difference {
                best = (a + b) * 0.5;
                best_difference = difference;
            }
        }
        if best > 0.0 { break; }
    }
    return best;
}
struct ReconstructedWater {
    depth: f32,
    material: vec3<f32>,
    bed: Bed,
    up: vec3<f32>,
}

fn reconstruct_water(primary: vec3<f32>, d: f32, opaque_z: f32) -> ReconstructedWater {
    let invalid = ReconstructedWater(0.0, vec3<f32>(0.0), Bed(0.0, 0.0, vec3<f32>(0.0)), vec3<f32>(0.0));
    if d <= 0.0 || p.forward.w / d >= opaque_z { return invalid; }
    let at = primary * (p.forward.w / d);
    let spatial = mean_position(at);
    let up = radial(spatial);
    let bed = seabed(spatial, up);
    if bed.ocean < 0.025 || elevation(at) <= bed.height + 0.005 { return invalid; }
    let material = inverse_material_position(spatial, up, bed);
    var source_bed = bed;
    if bed.height > -12.0 { source_bed = seabed(material, radial(material)); }
    let displacement = wave_displacement(material, up, source_bed);
    let residual = abs(elevation(at) - displacement.height);
    let error = length(material + displacement.horizontal - spatial);
    let tolerance = max(0.08, length(at) * pixel_angle() * 0.8) + min(error * 0.7, 0.45);
    if residual > tolerance { return invalid; }
    return ReconstructedWater(d, material, bed, up);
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

// Exact unpolarized dielectric Fresnel for air -> water. The screen-space
// ray still sees only opaque geometry already present in the view.
fn water_fresnel(cos_i: f32) -> f32 {
    let ci = clamp(cos_i, 0.0, 1.0);
    let ct = sqrt(max(1.0 - (1.0 - ci*ci)/(1.333*1.333), 0.0));
    let rs = (ci - 1.333*ct) / max(ci + 1.333*ct, 0.0001);
    let rp = (1.333*ci - ct) / max(1.333*ci + ct, 0.0001);
    return 0.5 * (rs*rs + rp*rp);
}

struct RefractionHit {
    color: vec3<f32>,
    path: f32,
    valid: bool,
}
fn trace_water_refraction(at: vec3<f32>, direction: vec3<f32>, z: f32, limit: f32) -> RefractionHit {
    let invalid = RefractionHit(vec3<f32>(0.0),limit,false);
    let offset = vec2<i32>(p.viewport.zw);
    var low = 0.0;
    // Quadratically spaced steps concentrate work near the interface.
    for (var i = 1u; i <= 8u; i++) {
        let f = f32(i)/8.0;
        var high = limit*f*f;
        let pos = at + direction*high;
        let depth = dot(pos,p.forward.xyz);
        if depth <= p.forward.w { return invalid; }
        let uv = project(pos,depth);
        if !in_view(uv) { return invalid; }
        var hit_pixel = vec2<i32>(uv)+offset;
        let opaque = scene_z(hit_pixel);
        // Reject foreground geometry on the air side of the water.
        if opaque > z + 0.025 && depth >= opaque {
            for (var j = 0u; j < 3u; j++) {
                let mid = 0.5*(low+high);
                let probe = at + direction*mid;
                let probe_z = dot(probe,p.forward.xyz);
                let probe_uv = project(probe,probe_z);
                if !in_view(probe_uv) { break; }
                let q = vec2<i32>(probe_uv)+offset;
                let scene = scene_z(q);
                if scene > z + 0.025 && probe_z >= scene {
                    high = mid;
                    hit_pixel = q;
                } else { low = mid; }
            }
            return RefractionHit(textureLoad(scene_color,hit_pixel,0).rgb,high,true);
        }
        low = high;
    }
    return invalid;
}
// Cellular films have thin bright rims and open centers, unlike value-noise
// clouds. Evaluate only on visible foam at a resolvable spatial frequency.
fn foam_cells(uv: vec2<f32>) -> f32 {
    let base=vec2<i32>(floor(uv));
    let local=fract(uv);
    var first=10.0;
    var second=10.0;
    for (var y=-1; y<=1; y++) {
        for (var x=-1; x<=1; x++) {
            let cell=vec2<i32>(x,y);
            let seed=base+cell;
            let jitter=vec2<f32>(foam_hash(seed,32767u),foam_hash(seed+vec2<i32>(137,71),32767u));
            let delta=vec2<f32>(cell)+0.12+0.76*jitter-local;
            let dist=dot(delta,delta);
            if dist<first { second=first; first=dist; }
            else if dist<second { second=dist; }
        }
    }
    return 1.0-smoothstep(0.045,0.23,sqrt(second)-sqrt(first));
}
fn swash_foam(at: vec3<f32>, water_depth: f32, flow: ShoreFlow) -> f32 {
    if water_depth <= 0.0 || water_depth > 1.0 || max(max(flow.advance, flow.backwash), flow.collision) <= 0.001 {
        return 0.0;
    }
    let footprint = length(at) * pixel_angle();
    if footprint >= 1.3 { return 0.0; }
    let advected = at - flow.foam_shift;
    let uv = p.optics.zw + vec2<f32>(dot(advected, p.wind.xyz), dot(advected, p.wave_side.xyz));
    let broad = foam_noise(uv * vec2<f32>(0.48, 1.18), 8191u);
    var fine = 0.5;
    if footprint < 0.5 {
        fine = foam_noise(uv * vec2<f32>(1.4, 3.1) + vec2<f32>(broad * 1.7), 32767u);
    }
    // A compact advancing front leaves behind patchy downhill streaks.
    // Only the meeting of incoming water and backwash adds fresh foam.
    let lace = smoothstep(0.22, 0.72, 0.65 * broad + 0.35 * fine);
    let rim = flow.advance * (1.0 - smoothstep(0.055, 0.13 + broad * 0.10, water_depth));
    let trail = 0.50 * flow.backwash * (1.0 - smoothstep(0.05, 0.65, water_depth)) * lace;
    let impact = 0.90 * flow.collision * smoothstep(0.09, 0.26, water_depth) * mix(0.3, 1.0, lace);
    return clamp(max(rim * mix(0.55, 1.0, lace), max(trail, impact))
        * (1.0 - smoothstep(0.45, 1.3, footprint)), 0.0, 1.0);
}
fn shade_physical(pixel: vec2<i32>, at: vec3<f32>, ray: vec3<f32>, up: vec3<f32>, normal: vec3<f32>, bed: Bed, foam: f32, z: f32, sheet: bool) -> vec3<f32> {
    let fresnel = water_fresnel(dot(normal,-ray));
    let reflected = reflect(ray,normal);
    let refracted = refract(ray,normal,1.0/1.333);
    let vertical_depth = max(elevation(at)-bed.height,0.0);
    let geometric_path = min(vertical_depth/max(-dot(refracted,up),0.08),45.0);
    // The projected sheet has no second reconstructed interface yet.
    // Approximate its finite thickness, not the entire seabed depth.
    let path_limit = select(geometric_path,clamp(0.18/max(abs(dot(normal,refracted)),0.2),0.18,0.9),sheet);
    let offset = vec2<i32>(p.viewport.zw);
    let source_pixel = pixel+offset;
    let original_depth = scene_z(source_pixel);
    var path = path_limit;
    var bottom = vec3<f32>(0.0);
    var has_bottom = false;
    if !sheet && geometric_path < 18.0 && length(at)*pixel_angle() < 0.25 {
        let hit = trace_water_refraction(at,refracted,z,min(geometric_path*1.35+0.15,20.0));
        if hit.valid {
            bottom = hit.color;
            path = hit.path;
            has_bottom = true;
        }
    }
    if sheet {
        // Single-interface screen-space displacement for the falling sheet.
        let probe = at + refracted*path;
        let probe_z = dot(probe,p.forward.xyz);
        if probe_z > p.forward.w {
            let uv = project(probe,probe_z);
            if in_view(uv) {
                let q = vec2<i32>(uv)+offset;
                if scene_z(q) > z+0.025 {
                    bottom = textureLoad(scene_color,q,0).rgb;
                    has_bottom = true;
                }
            }
        }
    }
    if !has_bottom && original_depth > z+0.025 && original_depth < 1e5 {
        let direct_path = (original_depth-z)/max(dot(ray,p.forward.xyz),0.15);
        if sheet || direct_path <= geometric_path*1.8+0.5 {
            bottom = textureLoad(scene_color,source_pixel,0).rgb;
            if !sheet { path = min(path,direct_path); }
            has_bottom = true;
        }
    }
    // Extinction grows with the actual light path, with an additional
    // depth-dependent suspended-particle term. Leave a thin swash clear.
    let turbidity = p.wind.w * smoothstep(0.35,5.0,vertical_depth);
    let absorption = exp(-(vec3<f32>(0.38,0.105,0.055)
        + vec3<f32>(0.75,1.0,1.12)*turbidity)*max(path,0.0));
    let scatter = mix(vec3<f32>(0.018,0.108,0.115),
        vec3<f32>(0.012,0.073,0.085),smoothstep(0.0,0.12,turbidity))*p.optics.x;
    let transmitted = select(scatter,bottom*absorption+scatter*(1.0-absorption),has_bottom);
    let reflected_height = clamp(dot(reflected,up),0.0,1.0);
    let sky_tint = mix(vec3<f32>(0.32,0.48,0.62),vec3<f32>(0.09,0.21,0.40),sqrt(reflected_height));
    let reflection = mix(reflect_sky(reflected,up),sky_tint,0.55)*p.optics.x;
    let sun_visible = smoothstep(-0.035,0.09,dot(up,p.sun.xyz));
    let ndl = max(dot(normal,p.sun.xyz),0.0);
    let half_vector = unit(p.sun.xyz-ray,normal);
    let roughness = mix(0.07,0.30,foam);
    let a2 = roughness*roughness;
    let ndh = max(dot(normal,half_vector),0.0);
    let ggx = a2/(3.14159265*pow(1.0+(a2-1.0)*ndh*ndh,2.0));
    let glint = min(3.0,ggx*(0.05+0.20*fresnel)*ndl)*sun_visible*p.optics.x;
    var clear = mix(transmitted,reflection,fresnel)+vec3<f32>(1.0,0.85,0.67)*glint;
    if !sheet && bed.height > -1.2 && vertical_depth < 0.12 && original_depth < 1e5 {
        let contact = smoothstep(-1.2, -0.65, bed.height) * (1.0 - smoothstep(0.005, 0.12, vertical_depth));
        clear = mix(clear, textureLoad(scene_color, source_pixel, 0).rgb, contact);
    }
    // Foam scatters light as a finite optical layer. Dense areas remain
    // opaque; thin edges retain water color. Add world-anchored breakup.
    let uv = p.optics.zw + vec2<f32>(dot(at,p.wind.xyz),dot(at,p.wave_side.xyz));
    if foam <= 0.002 { return clear; }
    let footprint=length(at)*pixel_angle();
    let drift=uv-vec2<f32>(p.sea.w*(31.0/128.0),0.0);
    // Wind-axis coordinates follow the dominant breaking direction.
    // Lower spatial frequency along travel gives long, not round, films.
    // Keep the immediate swash rim and dense foam relatively isotropic.
    let elongation=(1.0-smoothstep(0.65,0.95,foam))*smoothstep(0.08,0.4,vertical_depth);
    let stretched=mix(drift,drift*vec2<f32>(0.5,1.25),elongation);
    let warp=vec2<f32>(foam_noise(stretched*1.6,8191u),foam_noise(stretched*1.6+vec2<f32>(31.0,47.0),8191u))-0.5;
    let patches=smoothstep(0.26,0.70,foam_noise(stretched*2.1+warp,32767u));
    var network=0.45;
    let cellular = (1.0 - smoothstep(-4.0, -0.7, bed.height))
        * (1.0 - smoothstep(0.035, 0.13, footprint));
    if cellular > 0.0 {
        network = mix(network, foam_cells(stretched * 6.0 + warp * 2.0), cellular);
    }
    let swash = smoothstep(-1.4, 0.08, bed.height) * (1.0 - smoothstep(0.15, 0.55, vertical_depth));
    network = mix(network, patches, swash);
    let dense=smoothstep(0.42,0.85,foam);
    let mass=foam*mix(0.65,1.35,patches);
    let coverage=(1.0-exp(-3.2*mass*mass))*mix(network,1.0,dense);
    let white=vec3<f32>(0.92,0.96,0.97)*(0.64+0.36*ndl*sun_visible)*p.optics.x;
    return mix(clear,white,coverage);
}

// Composite a thin falling sheet against the already resolved water.
// Sampling opaque scene color here would reveal the sand through both layers.
fn shade_attached_sheet(at: vec3<f32>, ray: vec3<f32>, up: vec3<f32>, normal: vec3<f32>, foam: f32, behind: vec3<f32>) -> vec3<f32> {
    let fresnel = water_fresnel(dot(normal,-ray));
    let path = clamp(0.12/max(abs(dot(normal,ray)),0.15),0.12,0.8);
    let trans = exp(-vec3<f32>(0.36,0.10,0.045)*path);
    let scatter = vec3<f32>(0.018,0.10,0.12)*p.optics.x;
    let clean = mix(behind*trans+scatter*(1.0-trans), reflect_sky(reflect(ray,normal),up)*p.optics.x,fresnel);
    let uv = p.optics.zw + vec2<f32>(dot(at,p.wind.xyz),dot(at,p.wave_side.xyz));
    let pores = foam_noise(uv*5.0,32767u);
    let mass = foam*mix(0.78,1.25,pores);
    let coverage = 1.0-exp(-5.6*mass*mass);
    let light = 0.65+0.35*max(dot(normal,p.sun.xyz),0.0);
    return mix(clean,vec3<f32>(0.91,0.96,0.97)*light*p.optics.x,coverage);
}

// Dense, coherent breaking lip: samples span a traveling carrier crest
// and its ballistic sheet, rather than unrelated airborne white particles.
// Each age row is born at the historical crest position. The sheet's
// forward velocity exceeds the phase velocity so its leading edge overtakes
// the underlying crest and falls. This is a visual breaker, not a fluid solver.
@compute @workgroup_size(8, 8)
fn generate_surf_spray(@builtin(global_invocation_id) id: vec3<u32>) {
    if p.shelf_origin.w == 0.0 || p.optics.y < 0.24 || abs(p.radial.w) > 110.0 { return; }
    let camera_up = p.radial.xyz;
    let carrier = p.waves[4u];
    let projected_travel = carrier.direction.xyz - camera_up * dot(carrier.direction.xyz, camera_up);
    let travel = unit(projected_travel, p.wind.xyz);
    let across = unit(cross(camera_up, travel), p.wave_side.xyz);
    let k = carrier.direction.w;
    let tangent_k = k * max(length(projected_travel), 0.1);
    let c = carrier.phase.z / tangent_k;

    // 512 points across each crest, 8 crests, 48 age samples along each lip.
    // The full strip follows the same world phase as the water.
    let cross_distance = (f32(id.x) - 255.5) * 0.25;
    let age_fraction = f32(id.z) / 47.0;
    let age = age_fraction * 0.85;
    let local_center = -camera_up * p.radial.w;
    let cross_base = local_center + across * cross_distance;
    let phase_at_center = dot(cross_base, carrier.direction.xyz) * k + carrier.phase.y;
    let crest_number = round(phase_at_center / TAU) + f32(id.y) - 4.0;
    let along = (crest_number * TAU - phase_at_center - carrier.phase.z * age) / tangent_k;
    let base = mean_position(cross_base + travel * along);
    let z0 = dot(base, p.forward.xyz);
    if z0 < -10.0 || z0 > 160.0 || sphere_outside_view(base, 17.0) { return; }
    let up = radial(base);
    let bed = seabed(base, up);
    if bed.ocean < 0.025 || bed.height < -6.5 || bed.height > 0.35 { return; }
    let depth = max(-bed.height, 0.20);
    let born = wave_displacement_at(base, up, bed, age);
    // Attach to substantial positive crests in the breaking-depth band.
    let activity = smoothstep(0.12, 0.50, born.height / max(depth, 0.55))
        * smoothstep(0.22, 0.75, born.height)
        * (1.0 - smoothstep(3.0, 6.5, depth));
    if activity < 0.12 || born.height <= bed.height + 0.10 { return; }

    let direction = unit(travel - up * dot(travel, up), travel);
    let side = unit(cross(up, direction), across);
    let uv = p.optics.zw + vec2<f32>(dot(base, p.wind.xyz), dot(base, p.wave_side.xyz));
    let irregularity = foam_noise(uv * 0.5, 2047u);
    let speed = c + mix(0.65, 3.8, activity) * p.optics.y;
    // The crest lip is ejected forward; its descending front gains speed
    // under gravity. Keep the vertical arc close to the originating water.
    let launch = mix(0.30, 2.0, activity) * p.optics.y;
    let drop = launch * age - 4.905 * age * age;
    let forward = speed * age + 0.65 * age * age * activity;
    let lateral = (irregularity - 0.5) * 0.36 * sin(age_fraction * 3.14159265);
    let at = base + born.horizontal + direction * forward + side * lateral
        + up * (born.height + drop + 0.025);
    let z = dot(at, p.forward.xyz);
    if z <= p.forward.w { return; }
    let projected = project(at, z);
    if !in_view(projected) { return; }
    let pixel = vec2<u32>(projected);
    let frame_pixel = vec2<i32>(pixel + p.viewport.zw);
    if z >= scene_z(frame_pixel) { return; }
    // A dense white sheet with transparent edges, not individual bright dots.
    let fade = smoothstep(0.0, 0.10, age_fraction)
        * (1.0 - smoothstep(0.72, 1.0, age_fraction))
        * smoothstep(0.12, 0.38, activity)
        * (1.0 - smoothstep(80.0, 160.0, z));
    let opacity = u32(round(clamp(fade * mix(0.72, 0.98, irregularity), 0.0, 1.0) * 255.0));
    if opacity == 0u { return; }
    let d = p.forward.w / z;
    let packed = (bitcast<u32>(d) & 0xffffff00u) | opacity;
    let index = p.viewport.x * p.viewport.y + pixel.x + pixel.y * p.viewport.x;
    atomicMax(&surface_samples[index], packed);
}

fn lip_sample(pixel: vec2<i32>) -> u32 {
    if any(pixel < vec2<i32>(0)) || any(pixel >= vec2<i32>(p.viewport.xy)) { return 0u; }
    let index = p.viewport.x * p.viewport.y + u32(pixel.x) + u32(pixel.y) * p.viewport.x;
    return atomicLoad(&surface_samples[index]);
}

// Fill only bracketed gaps on the same depth layer of the lip. No dilation,
// no splat expansion, and no blending across large depth discontinuities.
fn lip_resolve(pixel: vec2<i32>) -> u32 {
    let own = lip_sample(pixel);
    if own != 0u { return own; }
    var result = 0u;
    var best = 0.035;
    for (var axis = 0u; axis < 4u; axis++) {
        var direction = vec2<i32>(1, 0);
        switch axis {
            case 1u: { direction = vec2<i32>(0, 1); }
            case 2u: { direction = vec2<i32>(1, 1); }
            case 3u: { direction = vec2<i32>(1, -1); }
            default: {}
        }
        let a = lip_sample(pixel - direction);
        let b = lip_sample(pixel + direction);
        if a == 0u || b == 0u { continue; }
        let da = bitcast<f32>(a & 0xffffff00u);
        let db = bitcast<f32>(b & 0xffffff00u);
        let difference = abs(da - db) / max(da, db);
        if difference < best {
            best = difference;
            result = (bitcast<u32>((da + db) * 0.5) & 0xffffff00u)
                | ((a & 255u) + (b & 255u)) / 2u;
        }
    }
    return result;
}


struct BreakerAnchor {
    position: vec3<f32>,
    outward: vec3<f32>,
    travel: vec3<f32>,
    across: vec3<f32>,
    radius: f32,
    strength: f32,
    valid: u32,
}
var<workgroup> breaker_anchor: BreakerAnchor;

// Directional derivatives of the same six long-wave height components.
// Find an actual local crest near each carrier seed; no arbitrary white arcs.
fn crest_derivatives(base: vec3<f32>, direction: vec3<f32>, bed: Bed) -> vec2<f32> {
    var result = vec2<f32>(0.0);
    // Ignore short ripples for breaker identification; otherwise every
    // small curvature maximum becomes a separate breaking wave.
    for (var i = 0u; i < 6u; i++) {
        let w = p.waves[i];
        let shape=wave_skew(max(-bed.height,0.0),i);
        let skew=shape.x;
        let lean=shape.y;
        let k = w.direction.w * dot(direction, w.direction.xyz);
        let phase = dot(base, w.direction.xyz) * w.direction.w + w.phase.y;
        let c = cos(phase);
        let sn = sin(phase);
        let first = -sn - 4.0 * skew * sn * c + 2.0 * lean * (c*c-sn*sn);
        let second = -c - 4.0 * skew * (c*c-sn*sn) - 8.0 * lean * sn*c;
        result += w.phase.x * wave_band(base,w.direction.w) * vec2<f32>(k * first, k*k * second);
    }
    return result;
}

fn breaker_plane() -> u32 {
    let pixels = p.viewport.x * p.viewport.y;
    let reduced = (p.viewport.xy + 3u) / 4u;
    return 2u * pixels + select(0u, 4u * reduced.x * reduced.y, p.sun.w > 3.5);
}

fn breaker_span(i: u32) -> f32 {
    // Denser samples close to the camera. The distribution is not the
    // old airborne lattice of historical white spray rows.
    let u = (f32(i) + 0.5) / 512.0 - 1.0;
    return sign(u) * 64.0 * abs(u) * abs(u);
}

@compute @workgroup_size(64)
fn generate_breaker_lip(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    if p.shelf_origin.w == 0.0 || p.optics.y < 0.18 || abs(p.radial.w) > 85.0 { return; }
    if lane == 0u {
        breaker_anchor.valid = 0u;
        let local_up = p.radial.xyz;
        let carrier = p.waves[4u];
        let tangent = carrier.direction.xyz - local_up * dot(carrier.direction.xyz, local_up);
        let direction = unit(tangent, p.wind.xyz);
        let across = unit(cross(local_up, direction), p.wave_side.xyz);
        let k = max(carrier.direction.w * length(tangent), 0.001);
        let cross_base = -local_up * p.radial.w + across * breaker_span(group.x);
        let phase = dot(cross_base, carrier.direction.xyz) * carrier.direction.w + carrier.phase.y;
        let crest_number = round(phase / TAU) + f32(group.y) - 4.0;
        let seed_distance = (crest_number * TAU - phase) / k;
        // Eight distinct carrier crests, centered around the local observer.
        let seed = mean_position(cross_base + direction * seed_distance);
        if length(seed) < 155.0 && !sphere_outside_view(seed, 12.0) && !sphere_occluded(seed,18.0) {
            let seed_bed = seabed(seed, radial(seed));
            if seed_bed.ocean > 0.025 && seed_bed.height > -8.0 && seed_bed.height < 0.35 {
                var shift = 0.0;
                for (var j = 0u; j < 3u; j++) {
                    let deriv = crest_derivatives(seed + direction * shift, direction, seed_bed);
                    if deriv.y >= -0.0001 { break; }
                    shift = clamp(shift - clamp(deriv.x / deriv.y, -1.5, 1.5), -4.0, 4.0);
                }
                let base = mean_position(seed + direction * shift);
                let up = radial(base);
                let bed = seabed(base, up);
                let depth = max(-bed.height, 0.20);
                let crest = wave_displacement(base, up, bed);
                let deriv = crest_derivatives(base, direction, bed);
                let compression = smoothstep(0.012, 0.10, -deriv.y);
                let breaker = smoothstep(0.14, 0.55, crest.height / max(depth, 0.55))
                    * smoothstep(0.18, 0.75, crest.height)
                    * (1.0 - smoothstep(3.0, 7.0, depth))
                    * mix(0.55, 1.0, compression) * (1.0 + 0.30 * crest.swash.collision);
                if bed.ocean > 0.025 && deriv.y < -0.0001 && abs(deriv.x) < 0.16
                    && breaker > 0.10 && crest.height > bed.height + 0.10 {
                    breaker_anchor.position = base + crest.horizontal + up * crest.height;
                    breaker_anchor.outward = up;
                    let travel = unit(direction - up * dot(direction, up), direction);
                    let uphill = unit(bed.slope - up * dot(bed.slope, up), travel);
                    let shore_turn = select(0.0, 0.3 * coastal_factor(depth) * max(dot(travel, uphill), 0.0), p.sun.w > 3.5);
                    breaker_anchor.travel = unit(mix(travel, uphill, shore_turn), travel);
                    breaker_anchor.across = across;
                    breaker_anchor.radius = clamp(crest.height * 0.68, 0.30, 1.8) * smoothstep(0.10, 0.55, breaker);
                    breaker_anchor.strength = breaker;
                    breaker_anchor.valid = 1u;
                }
            }
        }
    }
    workgroupBarrier();
    if breaker_anchor.valid == 0u { return; }

    let t = f32(lane) / 63.0;
    let theta = t * 3.05;
    let radius = breaker_anchor.radius;
    // Parametric overturning sheet. Forward coordinate increases and then
    // decreases as the lip curls down; this is not a single-valued height map.
    var forward = radius * (1.5 * sin(theta * 0.5) + 0.9 * sin(theta));
    var lift = radius * (sin(theta * 0.75) - 0.45 * (1.0 - cos(theta)));
    if p.sun.w > 3.5 {
        // The lip spills farther onto the advancing face as it falls.
        forward = radius * (0.78 * theta + 0.93 * sin(theta));
        lift = radius * (0.51 * sin(theta) + 0.76 * (cos(theta) - 1.0));
    }
    let at = breaker_anchor.position + breaker_anchor.travel * forward
        + breaker_anchor.outward * lift;
    let z = dot(at, p.forward.xyz);
    if z <= p.forward.w { return; }
    let projected = project(at, z);
    if !in_view(projected) { return; }
    // Reject lip points that have already reentered the actual water surface.
    // Approximate inverse is the same as the base-water shading.
    let spatial = mean_position(at);
    let up = radial(spatial);
    let bed = seabed(spatial, up);
    if bed.ocean < 0.025 || elevation(at) <= bed.height + 0.02 { return; }
    let material = inverse_material_position(spatial, up, bed);
    let main_surface = wave_displacement(material, up, bed);
    if t > 0.07 && elevation(at) < main_surface.height - 0.04 { return; }
    let uv = p.optics.zw + vec2<f32>(dot(at, p.wind.xyz), dot(at, p.wave_side.xyz));
    let bubbles = foam_noise(uv * 2.0, 8191u);
    // The attached part is water. Air entrainment increases on the falling
    // portion, rather than whitening the entire wave.
    var foam = smoothstep(0.30, 0.85, t) * mix(0.65, 1.0, bubbles)
        * smoothstep(0.10, 0.45, breaker_anchor.strength);
    if p.sun.w>3.5 {
        let curl=smoothstep(0.16,0.70,t);
        let strength=smoothstep(0.10,0.45,breaker_anchor.strength);
        foam=max(foam,curl*mix(0.78,1.0,bubbles)*strength);
    }
    let foam_byte = max(1u, u32(round(255.0 * foam)));
    let center = vec2<i32>(floor(projected));
    let spacing = max(0.015, abs(breaker_span(min(group.x + 1u, 1023u)) - breaker_span(group.x)));
    let pixel_span = max(spacing, radius * 0.10) / max(z * pixel_angle(), 0.001);
    var support = clamp(pixel_span * 0.62, 0.80, 2.7);
    var strip = vec2<f32>(0.0);
    var strip_depth = 0.0;
    if p.sun.w > 3.5 {
        // Join neighboring lip samples along the crest. Thin strips cover
        // the space between slices without stamping a disc at every point.
        let edge = at + breaker_anchor.across * (spacing * 0.58);
        let edge_z = dot(edge, p.forward.xyz);
        if edge_z <= p.forward.w { return; }
        strip = project(edge, edge_z) - projected;
        if dot(strip, strip) > 36.0 { return; }
        strip_depth = edge_z - z;
        support = clamp(radius * 0.065 / max(z * pixel_angle(), 0.001), 0.85, 1.7);
    }
    let reach = vec2<i32>(ceil(abs(strip) + vec2<f32>(support)));
    let inv_span = 1.0 / max(dot(strip, strip), 0.0001);
    for (var y = -reach.y; y <= reach.y; y++) {
        for (var x = -reach.x; x <= reach.x; x++) {
            let q = center + vec2<i32>(x, y);
            if any(q < vec2<i32>(0)) || any(q >= vec2<i32>(p.viewport.xy)) { continue; }
            let delta = vec2<f32>(q) + 0.5 - projected;
            let along = clamp(dot(delta, strip) * inv_span, -1.0, 1.0);
            let across_strip = delta - strip * along;
            if dot(across_strip, across_strip) > support * support { continue; }
            let sample_z = z + strip_depth * along;
            if sample_z <= p.forward.w { continue; }
            let packed = (bitcast<u32>(p.forward.w / sample_z) & 0xffffff00u) | foam_byte;
            let index = breaker_plane() + u32(q.x) + u32(q.y) * p.viewport.x;
            atomicMax(&surface_samples[index], packed);
        }
    }
}

fn breaker_sample(pixel: vec2<i32>) -> u32 {
    if any(pixel < vec2<i32>(0)) || any(pixel >= vec2<i32>(p.viewport.xy)) { return 0u; }
    return atomicLoad(&surface_samples[breaker_plane() + u32(pixel.x) + u32(pixel.y) * p.viewport.x]);
}

fn breaker_normal(pixel: vec2<i32>, at: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let keys = vec2<u32>(breaker_sample(pixel + vec2<i32>(1,0)), breaker_sample(pixel + vec2<i32>(0,1)));
    let depths = bitcast<vec2<f32>>(keys & vec2<u32>(0xffffff00u));
    if min(depths.x, depths.y) <= 0.0 { return fallback; }
    let a = camera_ray(vec2<f32>(pixel) + vec2<f32>(1.5,0.5)) * (p.forward.w / depths.x) - at;
    let b = camera_ray(vec2<f32>(pixel) + vec2<f32>(0.5,1.5)) * (p.forward.w / depths.y) - at;
    let max_delta = max(0.12, length(at) * pixel_angle() * 5.0);
    if max(length(a), length(b)) > max_delta { return fallback; }
    return unit(cross(a,b), fallback);
}


const SURF_COUNT: u32 = 4096u;
const SURF_BUCKET_CAP: u32 = 16u;
const SURF_MIN: vec3<f32> = vec3<f32>(-16.0, -16.0, -4.0);
const SURF_DIM: vec3<i32> = vec3<i32>(32, 32, 12);
const SURF_EMPTY: SurfParticle = SurfParticle(vec4<f32>(0.0), vec4<f32>(0.0));

fn surf_vector(v: vec3<f32>) -> vec3<f32> {
    return p.physics_east.xyz * v.x + p.physics_north.xyz * v.y + p.physics_up.xyz * v.z;
}
fn surf_local(v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(v, p.physics_east.xyz), dot(v, p.physics_north.xyz), dot(v, p.physics_up.xyz));
}
fn surf_world(v: vec3<f32>) -> vec3<f32> {
    return p.physics_origin.xyz + surf_vector(v);
}
fn surf_cell(v: vec3<f32>) -> vec3<i32> {
    return vec3<i32>(floor(v - SURF_MIN));
}
fn surf_inside(c: vec3<i32>) -> bool {
    return all(c >= vec3<i32>(0)) && all(c < SURF_DIM);
}
fn surf_bucket(c: vec3<i32>) -> u32 {
    return u32(c.x + 32 * (c.y + 32 * c.z)) * (SURF_BUCKET_CAP + 1u);
}
fn surf_source() -> u32 { return u32(p.physics_north.w) * SURF_COUNT; }
fn surf_destination() -> u32 { return (1u - u32(p.physics_north.w)) * SURF_COUNT; }

@compute @workgroup_size(64)
fn bin_surf_particles(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= SURF_COUNT { return; }
    let item = surf_particles[surf_source() + id.x];
    if item.position.w <= 0.0 { return; }
    let cell = surf_cell(item.position.xyz);
    if !surf_inside(cell) { return; }
    let bucket = surf_bucket(cell);
    let slot = atomicAdd(&surf_buckets[bucket], 1u);
    if slot < SURF_BUCKET_CAP {
        atomicStore(&surf_buckets[bucket + 1u + slot], id.x);
    }
}

// Compact weakly-compressible SPH for the emitted liquid parcels. The
// underlying ocean still supplies an analytic, open boundary. h=1 m,
// nominal parcel spacing=0.5 m, mass=125 kg, rho0=1000 kg/m^3.
const SURF_H: f32 = 1.0;
const SURF_MASS: f32 = 125.0;
const SURF_RHO0: f32 = 1000.0;
const SURF_DENSITY_OFFSET: u32 = 32u * 32u * 12u * 17u + 64u * 64u;
fn surf_kernel(r2: f32) -> f32 {
    let q = max(1.0 - r2 / (SURF_H * SURF_H), 0.0);
    return 1.5666815 * q * q * q;
}
fn surf_density_at(i: u32) -> f32 {
    return max(bitcast<f32>(atomicLoad(&surf_buckets[SURF_DENSITY_OFFSET + i])), 0.25 * SURF_RHO0);
}
fn surf_pressure(rho: f32) -> f32 {
    // Linear weakly compressible EOS, no attractive tensile instability.
    return 64.0 * max(rho - SURF_RHO0, 0.0);
}
@compute @workgroup_size(64)
fn density_surf_particles(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= SURF_COUNT { return; }
    let item = surf_particles[surf_source() + id.x];
    if item.position.w <= 0.0 || item.velocity.w >= 0.75 { return; }
    let cell = surf_cell(item.position.xyz);
    if !surf_inside(cell) { return; }
    var rho = 0.0;
    for (var z = -1; z <= 1; z++) {
        for (var y = -1; y <= 1; y++) {
            for (var x = -1; x <= 1; x++) {
                let c = cell + vec3<i32>(x,y,z);
                if !surf_inside(c) { continue; }
                let bucket = surf_bucket(c);
                let count = min(atomicLoad(&surf_buckets[bucket]), SURF_BUCKET_CAP);
                for (var j = 0u; j < count; j++) {
                    let neighbor = atomicLoad(&surf_buckets[bucket + 1u + j]);
                    let other = surf_particles[surf_source() + neighbor];
                    if other.velocity.w >= 0.75 { continue; }
                    let delta = item.position.xyz - other.position.xyz;
                    rho += SURF_MASS * surf_kernel(dot(delta,delta));
                }
            }
        }
    }
    atomicStore(&surf_buckets[SURF_DENSITY_OFFSET + id.x], bitcast<u32>(max(rho, SURF_MASS * surf_kernel(0.0))));
}

// Read the same wave field used by the base ocean. Local particle positions
// are in meters in a fixed tangent frame, not in camera-relative coordinates.
struct SurfSurface {
    height: f32,
    velocity: vec3<f32>,
    bed: Bed,
}
fn surf_surface(pos: vec3<f32>) -> SurfSurface {
    let relative = surf_world(vec3<f32>(pos.xy, 0.0));
    let spatial = mean_position(relative);
    let up = radial(spatial);
    let bed = seabed(spatial, up);
    if p.sun.w>3.5 && (bed.ocean<0.025 || bed.height>WAVE_BOUND) {
        return SurfSurface(-WAVE_BOUND,vec3<f32>(0.0),bed);
    }
    let material = inverse_material_position(spatial, up, bed);
    let now = wave_displacement(material, up, bed);
    let prior = wave_displacement_at(material, up, bed, 0.05);
    let motion = surf_local((now.horizontal - prior.horizontal + up * (now.height - prior.height)) / 0.05
        + now.swash.current);
    let top = spatial + up * now.height;
    return SurfSurface(surf_local(top - p.physics_origin.xyz).z, motion, bed);
}

fn spawn_surf(i: u32, dt: f32) -> SurfParticle {
    // One potential emission site per 0.5 x 0.5 m surface cell.
    // These are reusable slots, not the fine graphics points.
    let cell = vec2<u32>(i % 64u, i / 64u);
    let seed = i * 0x9e3779b9u + u32(p.physics_up.w) * 0x85ebca6bu;
    if hash01(seed) > min(dt * 8.0, 1.0) { return SURF_EMPTY; }
    let jitter = vec2<f32>(hash01(seed ^ 17u), hash01(seed ^ 31u)) - 0.5;
    let pos = vec3<f32>((vec2<f32>(cell) + 0.5 + jitter * 0.7) * 0.5 - 16.0, 0.0);
    let relative = surf_world(pos);
    let spatial = mean_position(relative);
    let up = radial(spatial);
    let bed = seabed(spatial, up);
    if bed.ocean < 0.025 || bed.height < -6.0 || bed.height > 0.1 { return SURF_EMPTY; }
    let material = inverse_material_position(spatial, up, bed);
    let height = wave_displacement(material, up, bed).height;
    let depth = max(-bed.height, 0.35);
    let direction = unit(p.wind.xyz - up * dot(p.wind.xyz, up), p.physics_east.xyz);
    let deriv = crest_derivatives(material, direction, bed);
    let strength = smoothstep(0.15, 0.55, height / depth)
        * smoothstep(0.18, 0.70, height)
        * (1.0 - smoothstep(3.0, 6.0, depth));
    // Narrow band at the actual crest/front, not arbitrary airborne droplets.
    if strength < 0.15 || deriv.y >= -0.003 || abs(deriv.x) > 0.22 { return SURF_EMPTY; }
    let surface = surf_surface(pos);
    let travel = surf_local(direction);
    let launch = surface.velocity + travel * mix(0.8, 3.2, strength)
        + vec3<f32>(0.0, 0.0, mix(0.6, 1.5, strength));
    return SurfParticle(vec4<f32>(pos.xy, surface.height + 0.05, 2.8 + hash01(seed ^ 73u) * 1.6),
        vec4<f32>(launch, 0.08));
}

@compute @workgroup_size(64)
fn step_surf_particles(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= SURF_COUNT { return; }
    let src = surf_source();
    let dst = surf_destination();
    let old = surf_particles[src + id.x];
    let dt = p.physics_east.w;
    if old.position.w <= 0.0 {
        surf_particles[dst + id.x] = spawn_surf(id.x, dt);
        return;
    }
    if dt <= 0.0 {
        surf_particles[dst + id.x] = old;
        return;
    }
    var pos = old.position.xyz;
    var vel = old.velocity.xyz;
    var foam = old.velocity.w;
    var life = old.position.w - dt;
    var acceleration = vec3<f32>(0.0, 0.0, -9.81);
    let density_mode = p.sun.w > 3.5;
    var rho = SURF_RHO0;
    if density_mode && foam < 0.75 { rho = surf_density_at(id.x); }
    let pressure = surf_pressure(rho);
    var flow = vec3<f32>(0.0);
    var flow_weight = 0.0;
    var curl = vec3<f32>(0.0);
    let cell = surf_cell(pos);
    if !surf_inside(cell) {
        surf_particles[dst + id.x] = SURF_EMPTY;
        return;
    }
    // Bounded approximate pressure and viscosity. This is a soft-particle
    // model, not an incompressibility constraint or a full SPH/PBF solver.
    for (var z = -1; z <= 1; z++) {
        for (var y = -1; y <= 1; y++) {
            for (var x = -1; x <= 1; x++) {
                let c = cell + vec3<i32>(x,y,z);
                if !surf_inside(c) { continue; }
                let bucket = surf_bucket(c);
                let count = min(atomicLoad(&surf_buckets[bucket]), SURF_BUCKET_CAP);
                for (var j = 0u; j < count; j++) {
                    let neighbor = atomicLoad(&surf_buckets[bucket + 1u + j]);
                    if neighbor == id.x { continue; }
                    let other = surf_particles[src + neighbor];
                    let delta = pos - other.position.xyz;
                    let dist = length(delta);
                    if density_mode {
                        if dist <= 0.001 || dist >= SURF_H { continue; }
                        let weight = 1.0 - dist / SURF_H;
                        flow += other.velocity.xyz * weight * weight;
                        flow_weight += weight * weight;
                        if foam < 0.75 && other.velocity.w < 0.75 {
                            let other_rho = surf_density_at(neighbor);
                            let other_p = surf_pressure(other_rho);
                            // Symmetric pressure force (spiky gradient) and
                            // dissipative viscosity. Curl estimates resolved shear.
                            let grad = -14.323945 * weight * weight * delta / dist;
                            acceleration -= SURF_MASS * (pressure/(rho*rho) + other_p/(other_rho*other_rho)) * grad;
                            acceleration += 0.12 * SURF_MASS / other_rho * 14.323945 * weight * (other.velocity.xyz - vel);
                            curl += SURF_MASS / other_rho * cross(other.velocity.xyz - vel, grad);
                            // Sparse free-surface parcels have no bulk pressure.
                            // A small short-range contact force keeps the
                            // coarse open-boundary parcels from collapsing.
                            acceleration += delta / dist * (9.0 * weight * weight);
                        }
                    } else if dist > 0.001 && dist < 0.75 {
                        let weight = 1.0 - dist / 0.75;
                        acceleration += delta / dist * (55.0 * weight * weight)
                            + (other.velocity.xyz - vel) * (2.0 * weight);
                    }
                }
            }
        }
    }
    let surface = surf_surface(pos);
    // Foam that has landed is carried by the local orbital flow and decays.
    if foam >= 0.75 && pos.z <= surface.height + 0.12 {
        var drift = surface.velocity;
        if density_mode && flow_weight > 0.01 {
            drift = mix(drift, flow / flow_weight, 0.42);
        }
        // A collapsed lip retains forward momentum before relaxing into
        // the orbital current. Old foam then follows the return flow.
        let relaxation=select(5.0,mix(2.4,0.85,smoothstep(0.76,1.0,foam)),density_mode);
        vel = mix(vel, drift, 1.0-exp(-dt*relaxation));
        vel.z = 0.0;
        pos += vel * dt;
        let next_surface = surf_surface(pos);
        pos.z = next_surface.height + 0.025;
        if next_surface.bed.ocean < 0.025 || pos.z < next_surface.bed.height { life = 0.0; }
        foam = max(0.76, foam - dt * 0.12);
    } else {
        acceleration *= min(1.0, 80.0 / max(length(acceleration), 0.001));
        vel = (vel + acceleration * dt) * (1.0 - dt * 0.20);
        vel *= min(1.0, 12.0 / max(length(vel), 0.001));
        pos += vel * dt;
        let next_surface = surf_surface(pos);
        if next_surface.bed.ocean < 0.025 { life = 0.0; }
        let relative = surf_world(pos);
        let clearance = elevation(relative) - next_surface.bed.height;
        if clearance < 0.07 {
            pos.z += 0.07 - clearance;
            vel.z = max(0.0, -vel.z * 0.12);
            vel.x *= 0.55;
            vel.y *= 0.55;
            foam = 1.0;
        }
        // Reentry creates persistent foam instead of deleting the crest tip.
        if pos.z <= next_surface.height + 0.02 && vel.z <= next_surface.velocity.z {
            pos.z = next_surface.height + 0.025;
            if density_mode {
                // Transfer part of the falling jet's horizontal momentum
                // into a surface parcel instead of stopping it at impact.
                let incoming=vel.xy;
                let travel=surf_local(p.wind.xyz).xy;
                let jet=mix(next_surface.velocity.xy,incoming,0.68)+travel*0.35;
                vel=vec3<f32>(jet*min(1.0,5.5/max(length(jet),0.001)),0.0);
            } else {
                vel = next_surface.velocity;
                vel.z = 0.0;
            }
            foam = 1.0;
        } else {
            let shear = select(0.0, min(length(curl) * 0.18, 0.6), density_mode);
            foam = min(0.70, foam + dt * (0.24 + shear));
        }
    }
    if !surf_inside(surf_cell(pos)) || life <= 0.0 {
        surf_particles[dst + id.x] = SURF_EMPTY;
    } else {
        surf_particles[dst + id.x] = SurfParticle(vec4<f32>(pos, life), vec4<f32>(vel, foam));
    }
}

// Physical particles are control samples, not separately visible balls.
// Project a support field at quarter resolution, then reconstruct a
// weighted front layer. The third screen plane contains four reduced planes.
const FOAM_OFFSET: u32 = 32u * 32u * 12u * 17u;
const FOAM_HISTORY: u32 = FOAM_OFFSET + 4096u + SURF_COUNT;
const SURF_RADIUS: f32 = 0.65;
fn surf_screen_size() -> vec2<u32> { return (p.viewport.xy + 3u) / 4u; }
fn surf_screen_base(q: vec2<i32>) -> u32 {
    let dims = surf_screen_size();
    return 2u * p.viewport.x * p.viewport.y + 4u * (u32(q.x) + u32(q.y) * dims.x);
}
fn surf_screen_pixel(q: vec2<i32>) -> vec2<f32> {
    return min((vec2<f32>(q) + 0.5) * 4.0, vec2<f32>(p.viewport.xy) - 0.5);
}
fn deposit_surf_foam(item: SurfParticle) {
    // Foam is a continuous scalar field on the analytic water, never an
    // opaque disc floating above it. Splat with a compact smooth kernel.
    let center = vec2<i32>(floor((item.position.xy + 16.0) * 2.0));
    let strength = item.velocity.w * smoothstep(0.0, 0.65, item.position.w);
    let speed=length(item.velocity.xy);
    let axis=item.velocity.xy/max(speed,0.001);
    let stretch=1.0+0.65*smoothstep(0.35,3.0,speed);
    for (var y = -2; y <= 2; y++) {
        for (var x = -2; x <= 2; x++) {
            let q = center + vec2<i32>(x, y);
            if any(q < vec2<i32>(0)) || any(q >= vec2<i32>(64)) { continue; }
            let pos = (vec2<f32>(q) + 0.5) * 0.5 - 16.0;
            var w = 1.0 - smoothstep(0.0, 1.0, length(pos - item.position.xy));
            if p.sun.w>3.5 && speed>0.001 {
                let delta=pos-item.position.xy;
                let along=dot(delta,axis);
                let across=dot(delta,vec2<f32>(-axis.y,axis.x));
                // Forward-biased ellipse, normalized to avoid creating
                // more bubble mass just because a patch is stretched.
                let shifted=along-0.18*smoothstep(0.35,3.0,speed);
                w=(1.0-smoothstep(0.0,1.0,length(vec2<f32>(shifted/stretch,across/0.85))))/(stretch*0.85);
            }
            let addr = FOAM_OFFSET + u32(q.x + 64 * q.y);
            let amount = u32(round(strength * w * 65535.0));
            if p.sun.w > 3.5 {
                // Add bubble mass from overlapping parcels, not only the
                // strongest parcel. 4096 * 65535 fits in u32.
                atomicAdd(&surf_buckets[addr], amount);
            } else {
                atomicMax(&surf_buckets[addr], amount);
            }
        }
    }
}
fn foam_cell(q: vec2<i32>) -> f32 {
    if any(q < vec2<i32>(0)) || any(q >= vec2<i32>(64)) { return 0.0; }
    return f32(atomicLoad(&surf_buckets[FOAM_OFFSET + u32(q.x + 64 * q.y)])) / 65535.0;
}
// Two concentrations in the existing 32-bit cell: total bubble mass and
// its fresh (recently aerated) subset. 20000 units per mass, max 2.5.
fn foam_history_cell(q: vec2<i32>, bank: u32) -> vec2<f32> {
    if any(q<vec2<i32>(0)) || any(q>=vec2<i32>(64)) { return vec2<f32>(0.0); }
    let raw=atomicLoad(&surf_buckets[FOAM_HISTORY+bank*4096u+u32(q.x+64*q.y)]);
    return vec2<f32>(f32(raw&65535u),f32(raw>>16u))/20000.0;
}
fn foam_history_sample(uv: vec2<f32>, bank: u32) -> vec2<f32> {
    let q=vec2<i32>(floor(uv));
    let f=fract(uv);
    return mix(mix(foam_history_cell(q,bank),foam_history_cell(q+vec2<i32>(1,0),bank),f.x),
        mix(foam_history_cell(q+vec2<i32>(0,1),bank),foam_history_cell(q+vec2<i32>(1,1),bank),f.x),f.y);
}
@compute @workgroup_size(8,8)
fn advect_foam(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy>=vec2<u32>(64u)) { return; }
    let previous=u32(p.physics_north.w);
    let next=1u-previous;
    let uv=vec2<f32>(id.xy);
    let pos=vec3<f32>((uv+0.5)*0.5-16.0,0.0);
    let surface=surf_surface(pos);
    let depth=max(-surface.bed.height,0.0);
    let addr=FOAM_HISTORY+next*4096u+id.x+64u*id.y;
    if surface.bed.ocean<0.025 || surface.height+0.025<surface.bed.height {
        atomicStore(&surf_buckets[addr],0u);
        return;
    }
    let dt=p.physics_east.w;
    let wind=surf_local(p.wind.xyz).xy;
    let travel=wind/max(length(wind),0.001);
    let deposited=foam_cell(vec2<i32>(id.xy));
    let shallow=1.0-smoothstep(1.2,6.0,depth);
    let local_history=foam_history_cell(vec2<i32>(id.xy),previous);
    let slope=surf_local(surface.bed.slope).xy;
    let downslope = -dot(surface.velocity.xy, slope) / max(length(slope), 0.015);
    let returning = smoothstep(0.10, 0.70, downslope);
    // A fresh roller pushes foam forward. On the return flow it lets the
    // same shallow current carry the residual foam offshore.
    let roller=shallow*clamp(0.85*local_history.y+0.35*deposited,0.0,1.65);
    let drift=(0.18+roller)*(1.0-returning);
    let velocity=surface.velocity.xy+travel*drift;
    let old_mass=foam_history_sample(uv-velocity*dt*2.0,previous);
    // Long-lived wash and shorter offshore streaks. Deposited parcels feed
    // mass per second rather than accumulating the same particle every frame.
    let decay=mix(0.16,0.38,smoothstep(0.6,4.0,depth));
    let crest=smoothstep(0.27,0.65,surface.height/max(depth,0.45))
        *smoothstep(0.23,0.85,surface.height)
        *(1.0-smoothstep(2.0,7.0,depth));
    let clearance=max(surface.height-surface.bed.height,0.0);
    let onshore=dot(velocity,slope)/max(length(slope),0.015);
    let advancing=smoothstep(0.02,0.65,onshore);
    let swash_activity=smoothstep(0.18,0.85,p.optics.y);
    let wash=(1.0-smoothstep(0.04,0.45,clearance))
        *(1.0-smoothstep(0.35,1.5,abs(surface.bed.height)))
        *max(0.22,smoothstep(0.12,1.25,length(velocity)))
        *mix(0.16,1.0,advancing)*swash_activity;
    let variation=0.45+0.55*foam_noise((p.optics.zw+vec2<f32>(dot(surf_world(pos),p.wind.xyz),dot(surf_world(pos),p.wave_side.xyz)))*1.3,8191u);
    // Source is strongest where parcels land. The sheet spreading forward
    // becomes residual lace as the fresh component decays into old foam.
    let injection=0.95*min(deposited,2.0)+variation*(crest*0.45+wash*1.15);
    let added=injection*dt;
    let mass=clamp(old_mass.x*exp(-decay*dt)+added,0.0,2.5);
    let fresh=clamp(old_mass.y*exp(-(decay+0.95)*dt)+added,0.0,mass);
    let packed=u32(round(mass*20000.0))|(u32(round(fresh*20000.0))<<16u);
    atomicStore(&surf_buckets[addr],packed);
}
fn physical_foam(relative: vec3<f32>) -> f32 {
    if p.physics_origin.w == 0.0 { return 0.0; }
    let local_pos = surf_local(relative - p.physics_origin.xyz);
    if any(abs(local_pos.xy) >= vec2<f32>(16.5)) { return 0.0; }
    let uv = (local_pos.xy + 16.0) * 2.0 - 0.5;
    if p.sun.w > 3.5 {
        let mass=foam_history_sample(uv,1u-u32(p.physics_north.w));
        let edge=1.0-smoothstep(13.5,16.0,max(abs(local_pos.x),abs(local_pos.y)));
        // Recent bubbles are optically thick; old bubbles retain a thin
        // porous trace rather than vanishing with the passing crest.
        return (1.0-exp(-0.90*mass.x-0.75*mass.y))*edge;
    }
    let q = vec2<i32>(floor(uv));
    let f = fract(uv);
    let density = mix(mix(foam_cell(q), foam_cell(q + vec2<i32>(1,0)), f.x),
        mix(foam_cell(q + vec2<i32>(0,1)), foam_cell(q + vec2<i32>(1,1)), f.x), f.y);
    let world_uv = p.optics.zw + vec2<f32>(dot(relative,p.wind.xyz),dot(relative,p.wave_side.xyz));
    let lace = smoothstep(0.23,0.70,foam_noise(world_uv*2.8,8191u));
    return clamp(density * mix(0.45,1.15,lace),0.0,1.0);
}
struct SurfBounds { low: vec2<i32>, high: vec2<i32>, valid: bool }
fn surf_bounds(at: vec3<f32>) -> SurfBounds {
    let z = dot(at,p.forward.xyz);
    let radius = SURF_RADIUS;
    let dims = vec2<i32>(surf_screen_size());
    let empty = SurfBounds(vec2<i32>(0),vec2<i32>(-1),false);
    if z + radius <= p.forward.w { return empty; }
    // A sphere crossing the near plane really can cover the entire view.
    // Work is at quarter resolution, not truncated to a fixed square.
    if z <= radius + p.forward.w {
        return SurfBounds(vec2<i32>(0), dims - 1, true);
    }
    let v = vec2<f32>(dot(at,p.right.xyz),dot(at,p.up.xyz));
    let ndc = v * p.projection.xy / z - p.projection.zw;
    let extent = abs(p.projection.xy) * radius * (vec2<f32>(1.0) + abs(v)/z) / (z-radius);
    let center = (ndc * vec2<f32>(0.5,-0.5)+0.5)*vec2<f32>(p.viewport.xy);
    let reach = extent*0.5*vec2<f32>(p.viewport.xy);
    let low = max(vec2<i32>(floor((center-reach)/4.0))-1,vec2<i32>(0));
    let high = min(vec2<i32>(ceil((center+reach)/4.0))+1,dims-1);
    return SurfBounds(low,high,all(high>=low));
}
// Returns front depth in view units, and a radial kernel weight. A broader
// support than the physical spacing lets neighboring control volumes overlap.
fn surf_intersection(at: vec3<f32>, q: vec2<i32>) -> vec2<f32> {
    let pix = surf_screen_pixel(q);
    let ray = camera_ray(pix);
    let a = dot(ray,ray);
    let b = dot(at,ray);
    let middle = b/a;
    let offset = at - ray*middle;
    let radial2 = dot(offset,offset)/(SURF_RADIUS*SURF_RADIUS);
    if radial2 >= 1.0 { return vec2<f32>(0.0); }
    let root = SURF_RADIUS * sqrt((1.0-radial2)/a);
    let z = middle-root;
    if z <= p.forward.w || z >= scene_z(vec2<i32>(pix)+vec2<i32>(p.viewport.zw)) {
        return vec2<f32>(0.0);
    }
    let k = 1.0-radial2;
    return vec2<f32>(z,k*k);
}

// Identical mode-4 deposits, with 64 independent particles per group.
@compute @workgroup_size(64)
fn deposit_foam_particles(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= SURF_COUNT { return; }
    let item=surf_particles[surf_destination()+id.x];
    if item.position.w>0.0 && item.velocity.w>=0.75 {
        deposit_surf_foam(item);
    }
}

@compute @workgroup_size(64)
fn project_surf_particles(@builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32) {
    if group.x >= SURF_COUNT { return; }
    let item = surf_particles[surf_destination()+group.x];
    if item.position.w <= 0.0 { return; }
    if item.velocity.w >= 0.75 {
        if lane == 0u { deposit_surf_foam(item); }
        return;
    }
    // The existing 0.65 m proxy spheres are too coarse to represent a
    // continuous liquid interface. Mode 4 uses the attached crest sheet
    // for geometry and the simulated parcels for persistent landed foam.
    if p.sun.w > 3.5 { return; }
    let at = surf_world(item.position.xyz);
    let rect = surf_bounds(at);
    if !rect.valid { return; }
    let dims = vec2<u32>(rect.high-rect.low+1);
    for (var index=lane; index<dims.x*dims.y; index+=64u) {
        let q = rect.low+vec2<i32>(i32(index%dims.x),i32(index/dims.x));
        let hit_info = surf_intersection(at,q);
        if hit_info.y < 0.04 { continue; }
        atomicMax(&surface_samples[surf_screen_base(q)],bitcast<u32>(p.forward.w/hit_info.x));
    }
}

// Blend only contributions close to the winning front layer. Integer sums
// are bounded: 4096 slots * 256 weight * 1024 offset fits u32.
@compute @workgroup_size(64)
fn blend_surf_particles(@builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32) {
    if group.x >= SURF_COUNT || p.sun.w > 3.5 { return; }
    let item = surf_particles[surf_destination()+group.x];
    if item.position.w <= 0.0 || item.velocity.w >= 0.75 { return; }
    let at = surf_world(item.position.xyz);
    let rect = surf_bounds(at);
    if !rect.valid { return; }
    let dims = vec2<u32>(rect.high-rect.low+1);
    for (var index=lane; index<dims.x*dims.y; index+=64u) {
        let q = rect.low+vec2<i32>(i32(index%dims.x),i32(index/dims.x));
        let hit_info = surf_intersection(at,q);
        if hit_info.y < 0.04 { continue; }
        let addr = surf_screen_base(q);
        let seed = bitcast<f32>(atomicLoad(&surface_samples[addr]));
        if seed <= 0.0 { continue; }
        let delta = max(hit_info.x - p.forward.w/seed,0.0);
        if delta >= 0.85 { continue; }
        let w = u32(round(256.0*hit_info.y*(1.0-smoothstep(0.25,0.85,delta))));
        if w == 0u { continue; }
        atomicAdd(&surface_samples[addr+1u],w);
        atomicAdd(&surface_samples[addr+2u],w*u32(round(delta*1024.0)));
        atomicAdd(&surface_samples[addr+3u],w*u32(round(clamp(item.velocity.w,0.0,1.0)*255.0)));
    }
}

struct SurfLayer { depth: f32, foam: f32, confidence: f32 }
fn surf_layer_cell(q: vec2<i32>) -> SurfLayer {
    if any(q < vec2<i32>(0)) || any(q >= vec2<i32>(surf_screen_size())) {
        return SurfLayer(0.0,0.0,0.0);
    }
    let addr = surf_screen_base(q);
    let seed = bitcast<f32>(atomicLoad(&surface_samples[addr]));
    let weight = f32(atomicLoad(&surface_samples[addr+1u]));
    if seed <= 0.0 || weight <= 0.0 { return SurfLayer(0.0,0.0,0.0); }
    let z = p.forward.w/seed+f32(atomicLoad(&surface_samples[addr+2u]))/(1024.0*weight);
    let foam = f32(atomicLoad(&surface_samples[addr+3u]))/(255.0*weight);
    // A single isolated sphere cannot create an opaque water surface.
    let confidence = smoothstep(260.0,460.0,weight);
    return SurfLayer(z,foam,confidence);
}
fn reconstruct_surf_layer(pixel: vec2<i32>) -> SurfLayer {
    let coord = (vec2<f32>(pixel)+0.5)/4.0-0.5;
    let q = vec2<i32>(floor(coord));
    let f = fract(coord);
    var nearest = 1e15;
    var layers: array<SurfLayer,4>;
    for (var i=0u;i<4u;i++) {
        let v = surf_layer_cell(q+vec2<i32>(i32(i%2u),i32(i/2u)));
        layers[i]=v;
        if v.confidence>0.0 { nearest=min(nearest,v.depth); }
    }
    var total=0.0;
    var depth=0.0;
    var foam=0.0;
    var confidence=0.0;
    for (var i=0u;i<4u;i++) {
        let v=layers[i];
        let w=select(1.0-f.x,f.x,(i&1u)!=0u)*select(1.0-f.y,f.y,i>=2u);
        if v.confidence<=0.0 || abs(v.depth-nearest)>0.85 { continue; }
        let mass=w*v.confidence;
        total+=mass;
        depth+=v.depth*mass;
        foam+=v.foam*mass;
        confidence+=mass;
    }
    if total<0.08 { return SurfLayer(0.0,0.0,0.0); }
    return SurfLayer(depth/total,foam/total,clamp(confidence,0.0,1.0));
}
fn surf_layer_normal(pixel: vec2<i32>, at: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let a=reconstruct_surf_layer(pixel+vec2<i32>(2,0));
    let b=reconstruct_surf_layer(pixel+vec2<i32>(0,2));
    if min(a.confidence,b.confidence)<0.15 { return fallback; }
    let va=camera_ray(vec2<f32>(pixel)+vec2<f32>(2.5,0.5))*a.depth-at;
    let vb=camera_ray(vec2<f32>(pixel)+vec2<f32>(0.5,2.5))*b.depth-at;
    if max(length(va),length(vb))>0.85 { return fallback; }
    return unit(cross(va,vb),fallback);
}

// At orbital distances every wave is subpixel. Evaluate the connected
// ocean directly in global radial coordinates, never the streamed local
// shelf or wave reconstruction. The output remains a depth-tested point.
fn orbital_water(primary: vec3<f32>, opaque_z: f32) -> vec4<f32> {
    let ray_length = length(primary);
    let ray = primary / ray_length;
    let z = ray_sphere(ray, 0.0).x / ray_length;
    if z <= p.forward.w || z >= opaque_z { return vec4<f32>(0.0); }
    let up = radial(primary * z);
    let bed = global_bed(up);
    // Match the sea-level coverage of the orbital pass throughout the blend.
    if bed.height > 0.0 { return vec4<f32>(0.0); }
    let color = orbital_water_color(ray, up, bed);
    return vec4<f32>(color, p.forward.w / z);
}

// Filtered water color for planetary scale. No local foam, refraction
// search, or high-frequency phases at million-meter viewing distances.
fn orbital_water_color(ray: vec3<f32>, up: vec3<f32>, bed: Bed) -> vec3<f32> {
    let daylight = smoothstep(-0.09, 0.13, dot(up, p.sun.xyz));
    let ndl = max(dot(up, p.sun.xyz), 0.0);
    let fresnel = water_fresnel(dot(up, -ray));
    let reflected = reflect(ray, up);
    let shallow = exp(min(bed.height, 0.0) / 85.0);
    let body = mix(vec3<f32>(0.012, 0.073, 0.105), vec3<f32>(0.032, 0.20, 0.19), shallow);
    let sky = reflect_sky(reflected, up);
    let half_vector = unit(p.sun.xyz - ray, up);
    let glint = pow(max(dot(up, half_vector), 0.0), 96.0) * 0.32;
    return (mix(body * (0.50 + 0.50 * ndl), sky, fresnel)
        + vec3<f32>(1.0, 0.86, 0.70) * glint) * p.optics.x * mix(0.055, 1.0, daylight);
}

var<workgroup> tile_visible: atomic<u32>;
var<workgroup> tile_dry: u32;
@compute @workgroup_size(8, 8)
fn generate_ocean(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    if lane == 0u {
        atomicStore(&tile_visible, 0u);
        tile_dry=0u;
        if p.radial.w < ORBIT_OCEAN_ALTITUDE && p.sun.w>3.5 && ocean_tile_dry(group.xy/4u) { tile_dry=1u; }
    }
    workgroupBarrier();
    if tile_dry==0u && all(id.xy < p.viewport.xy) {
        let pixel = vec2<i32>(id.xy);
        let frame_pixel = pixel + vec2<i32>(p.viewport.zw);
        let primary = camera_ray(vec2<f32>(pixel) + 0.5);
        let ray_length = length(primary);
        let ray = primary / ray_length;
        let opaque_z = scene_z(frame_pixel);
        if p.radial.w >= ORBIT_OCEAN_ALTITUDE {
            let water = orbital_water(primary, opaque_z);
            textureStore(point_depth, pixel, vec4<f32>(water.w));
            if water.w > 0.0 {
                textureStore(point_color, pixel, vec4<f32>(water.xyz, 1.0));
                atomicStore(&tile_visible, 1u);
            }
        } else {
        var d = sample_depth(pixel);
        let missing = d == 0.0;
        if missing {
            // Avoid neighborhood reads on sky, land in front of the wave envelope,
            // and pixels where the distant analytic surface is sufficient.
            let shell = ray_sphere(ray, WAVE_BOUND);
            if shell.y > p.forward.w * ray_length
                && shell.x < min(opaque_z * ray_length, GEOMETRY_END / pixel_angle() + 2.0) {
                if p.sun.w > 0.5 {
                    d = support_depth(pixel);
                }
                if d == 0.0 { d = interpolate_depth(pixel); }
            }
        }
        var color = vec3<f32>(0.0);
        var resolved_material = vec3<f32>(0.0);
        var resolved_bed = Bed(0.0, 0.0, vec3<f32>(0.0));
        var resolved_up = vec3<f32>(0.0);
        var has_resolved_material = false;
        // Reject interpolation crossing a crest silhouette or an unrelated
        // depth layer. Reconstructed depth must agree with the wave field.
        // Direct samples were already tested against scene depth and seabed
        // during generation. Only newly interpolated pixels need validation.
        if missing && d > 0.0 {
            var reconstruction = reconstruct_water(primary, d, opaque_z);
            // A support seed may lie on the wrong side of a crest.
            // If rejected, try the original bracketed interpolation once.
            if reconstruction.depth == 0.0 && p.sun.w > 0.5 && support_depth(pixel) > 0.0 {
                reconstruction = reconstruct_water(primary, interpolate_depth(pixel), opaque_z);
            }
            d = reconstruction.depth;
            if d > 0.0 {
                resolved_material = reconstruction.material;
                resolved_bed = reconstruction.bed;
                resolved_up = reconstruction.up;
                has_resolved_material = true;
            }
        }
        if d == 0.0 { d = distant_depth(ray, ray_length, opaque_z); }
        if d > 0.0 {
            let z = p.forward.w / d;
            let at = primary * z;
            if !has_resolved_material {
                let spatial = mean_position(at);
                resolved_up = radial(spatial);
                resolved_bed = seabed(spatial, resolved_up);
                resolved_material = inverse_material_position(spatial, resolved_up, resolved_bed);
            }
            let surface_height = elevation(at);
            let optical = optical_surface(resolved_material, resolved_up, resolved_bed, surface_height);
            var gradient = optical.gradient;
            var foam = optical.foam;
            if p.sun.w > 2.5 { foam = max(foam, physical_foam(at)); }
            if p.sun.w > 3.5 {
                let flow = shore_flow(resolved_material, resolved_up, resolved_bed, 0.0);
                gradient += flow.gradient * geometry_band(resolved_material);
                foam = max(foam, swash_foam(at, surface_height - resolved_bed.height, flow));
            }
            var normal = normalize(resolved_up - gradient);
            if dot(normal, ray) > 0.0 { normal = -normal; }
            if p.sun.w > 3.5 {
                color = shade_physical(pixel,at,ray,resolved_up,normal,resolved_bed,foam,z,false);
            } else {
                color = shade(pixel, at, ray, resolved_up, normal, resolved_bed, foam, z);
            }
        }
        if p.sun.w <= 0.5 {
            // Composite only the nearest visible droplet, using the existing
            // point presentation and reverse-Z depth (one final point per pixel).
            var spray_key = lip_sample(pixel);
            // Neighborhood reads only where a nearby water surface is already
            // visible, avoiding full-screen spray reconstruction.
            if spray_key == 0u && d > 0.0 && p.optics.y > 0.24
                && p.shelf_origin.w != 0.0 && abs(p.radial.w) <= 110.0
                && p.forward.w / d < 160.0 {
                spray_key = lip_resolve(pixel);
            }
            let spray_depth = bitcast<f32>(spray_key & 0xffffff00u);
            if spray_depth > max(d, p.forward.w / opaque_z) {
                if d == 0.0 { color = textureLoad(scene_color, frame_pixel, 0).rgb; }
                let spray_color = vec3<f32>(0.87, 0.94, 0.97) * p.optics.x;
                color = mix(color, spray_color, f32(spray_key & 255u) / 255.0);
                d = spray_depth;
            }
        }
        if p.sun.w > 2.5 && p.sun.w < 3.5 && p.physics_origin.w != 0.0 {
            let layer = reconstruct_surf_layer(pixel);
            if layer.confidence > 0.15 && layer.depth > p.forward.w && layer.depth < opaque_z {
                let depth = p.forward.w/layer.depth;
                if depth > d {
                    let at = primary*layer.depth;
                    let up = radial(at);
                    let bed = seabed(mean_position(at),up);
                    if bed.ocean > 0.025 && elevation(at) > bed.height + 0.005 {
                        var normal = surf_layer_normal(pixel,at,up);
                        if dot(normal,ray)>0.0 { normal=-normal; }
                        var liquid = shade(pixel,at,ray,up,normal,bed,layer.foam,layer.depth);
                        if p.sun.w > 3.5 {
                            liquid = shade_physical(pixel,at,ray,up,normal,bed,layer.foam,layer.depth,true);
                        }
                        let background = select(textureLoad(scene_color,frame_pixel,0).rgb,color,d>0.0);
                        color=mix(background,liquid,smoothstep(0.15,0.65,layer.confidence));
                        // Avoid writing nearly transparent edges as opaque water.
                        if layer.confidence>0.35 || d==0.0 { d=depth; }
                    }
                }
            }
        }
        if (p.sun.w > 1.5 && p.sun.w < 2.5) || p.sun.w > 3.5 {
            let key = breaker_sample(pixel);
            let lip_depth = bitcast<f32>(key & 0xffffff00u);
            if lip_depth > max(d, p.forward.w / opaque_z) {
                let z = p.forward.w / lip_depth;
                let at = primary * z;
                let up = radial(at);
                let bed = seabed(mean_position(at), up);
                if bed.ocean > 0.025 && elevation(at) > bed.height + 0.005 {
                    var normal = breaker_normal(pixel, at, up);
                    if dot(normal, ray) > 0.0 { normal = -normal; }
                    let foam = f32(key & 255u) / 255.0;
                    if p.sun.w > 3.5 {
                        let behind = select(textureLoad(scene_color,frame_pixel,0).rgb,color,d>0.0);
                        color = shade_attached_sheet(at,ray,up,normal,foam,behind);
                    } else {
                        color = shade(pixel, at, ray, up, normal, bed, foam, z);
                    }
                    d = lip_depth;
                }
            }
        }
        // Keep the depth-tested mean sea visible while detailed coverage and
        // optics take over. Pixels without a detailed sample fade to the scene.
        let orbit_blend = smoothstep(2000.0, ORBIT_OCEAN_ALTITUDE, p.radial.w);
        if orbit_blend > 0.0 {
            let mean_water = orbital_water(primary, opaque_z);
            if mean_water.w > 0.0 {
                if d == 0.0 {
                    color = textureLoad(scene_color, frame_pixel, 0).rgb;
                    d = mean_water.w;
                }
                color = mix(color, mean_water.xyz, orbit_blend);
            } else if d > 0.0 {
                let up = radial(primary * (p.forward.w / d));
                color = mix(color, orbital_water_color(ray, up, global_bed(up)), orbit_blend);
            }
        }
        textureStore(point_depth, pixel, vec4<f32>(d));
        if d > 0.0 {
            textureStore(point_color, pixel, vec4<f32>(color, 1.0));
            atomicStore(&tile_visible, 1u);
        }
        }
    }
    workgroupBarrier();
    if lane == 0u && atomicLoad(&tile_visible) != 0u {
        let i = atomicAdd(&indirect[0], 64u) / 64u;
        visible_tiles[i] = group.x + group.y * ((p.viewport.x + 7u) / 8u);
    }
}
