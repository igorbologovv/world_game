// Distant sea-level surface. No point samples, local shelf, wave simulation or compute pass.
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

fn unit(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let length2 = dot(v, v);
    if length2 < 0.00000001 { return fallback; }
    return v * inverseSqrt(length2);
}

fn camera_ray(pixel: vec2<f32>) -> vec3<f32> {
    let ndc = pixel / vec2<f32>(p.viewport.xy) * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let plane = (ndc + p.projection.zw) / p.projection.xy;
    return p.forward.xyz + p.right.xyz * plane.x + p.up.xyz * plane.y;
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
fn reflect_sky(direction: vec3<f32>, up: vec3<f32>) -> vec3<f32> {
    let h = clamp(dot(direction, up), 0.0, 1.0);
    let horizon = vec3<f32>(0.35, 0.43, 0.48);
    let zenith = vec3<f32>(0.12, 0.20, 0.30);
    let sun_glow = pow(max(dot(direction, p.sun.xyz), 0.0), 12.0);
    return mix(horizon, zenith, sqrt(h)) + vec3<f32>(0.78, 0.57, 0.34) * sun_glow * 0.32;
}
fn water_fresnel(cos_i: f32) -> f32 {
    let ci = clamp(cos_i, 0.0, 1.0);
    let ct = sqrt(max(1.0 - (1.0 - ci*ci)/(1.333*1.333), 0.0));
    let rs = (ci - 1.333*ct) / max(ci + 1.333*ct, 0.0001);
    let rp = (1.333*ci - ct) / max(1.333*ci + ct, 0.0001);
    return 0.5 * (rs*rs + rp*rp);
}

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


@vertex
fn vs(@builtin(vertex_index) id: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((id << 1u) & 2u), f32(id & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

struct Fragment {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
}

@fragment
fn fs(@builtin(position) pixel: vec4<f32>) -> Fragment {
    let primary = camera_ray(pixel.xy - vec2<f32>(p.viewport.zw));
    let ray_length = length(primary);
    let ray = primary / ray_length;
    let radius_ratio = 1.0 + p.radial.w / p.sea.x;
    let b = radius_ratio * dot(p.radial.xyz, ray);
    let c = (radius_ratio - 1.0) * (radius_ratio + 1.0);
    let discriminant = b*b - c;
    if discriminant < 0.0 || b >= 0.0 { discard; }
    let distance = c / max(-b + sqrt(discriminant), 0.000001) * p.sea.x;
    let z = distance / ray_length;
    if z <= p.forward.w { discard; }
    let up = normalize(p.radial.xyz * radius_ratio + ray * (distance / p.sea.x));
    let bed = global_bed(up);
    // At planetary scale use a continuous flooded sea-level datum. The
    // coastal mask and detailed bathymetry become authoritative again in
    // the near renderer. This also fills sub-sea-level enclosed basins
    // in the simplified orbital representation.
    if bed.height > 0.0 { discard; }
    let color = orbital_water_color(ray, up, bed);
    return Fragment(vec4<f32>(color, 1.0), clamp(p.right.w + (p.forward.w / z) / p.up.w, 0.0, 1.0));
}
