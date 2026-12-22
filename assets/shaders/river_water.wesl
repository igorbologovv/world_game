import bevy_pbr::render::forward_io::{Vertex, decompress_vertex};
import bevy_pbr::render::mesh_functions::get_world_from_local;
import bevy_pbr::render::mesh_view_bindings as bindings;
import bevy_pbr::render::view_transformations::position_world_to_clip;
import super::colibri_cloud_light::{cloud_light_layout, cloud_light_sample, cloud_downwelling};

@group(constants::MATERIAL_BIND_GROUP) @binding(0)
var ripple_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(1)
var ripple_sampler: sampler;
// Colibri's cloud sunlight (world_core::cloud_light).
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var cloud_map: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(3) var cloud_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(4) var cloud_irradiance: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(5) var cloud_layout_texels: texture_2d<f32>;

struct InlandVertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) local: vec3<f32>,
    @location(2) radial: vec3<f32>,
    @location(3) current: vec3<f32>,
    @location(4) depth: f32,
    @location(5) bank: f32,
    @location(6) @interpolate(flat) kind: f32,
    // Hydraulic water: (whitewater cover, 3 + turbulence), interpolated.
    @location(7) hydraulic: vec2<f32>,
}

@vertex
fn vertex(input: Vertex) -> InlandVertex {
    let mesh = decompress_vertex(input, input.instance_index);
    let world = get_world_from_local(mesh.instance_index) * vec4<f32>(mesh.position, 1.0);
    return InlandVertex(position_world_to_clip(world.xyz), world.xyz, mesh.position,
        mesh.normal, mesh.color.xyz, mesh.color.w, mesh.uv.x, mesh.uv.y, mesh.uv);
}

struct Ripples {
    slope: vec3<f32>,
    foam: f32,
    sediment: f32,
}

fn ripples(point: vec3<f32>, up: vec3<f32>, scale: f32) -> Ripples {
    let x = textureSample(ripple_texture, ripple_sampler, point.yz * scale);
    let y = textureSample(ripple_texture, ripple_sampler, point.zx * scale);
    let z = textureSample(ripple_texture, ripple_sampler, point.xy * scale);
    let weight = pow(abs(up), vec3<f32>(6.0));
    let w = weight / max(dot(weight, vec3<f32>(1.0)), 0.0001);
    let gx = vec3<f32>(0.0, x.r * 2.0 - 1.0, x.g * 2.0 - 1.0);
    let gy = vec3<f32>(y.g * 2.0 - 1.0, 0.0, y.r * 2.0 - 1.0);
    let gz = vec3<f32>(z.r * 2.0 - 1.0, z.g * 2.0 - 1.0, 0.0);
    return Ripples(gx * w.x + gy * w.y + gz * w.z, dot(vec3<f32>(x.b, y.b, z.b), w),
        dot(vec3<f32>(x.a, y.a, z.a), w));
}


const GRAVITY: f32 = 9.81;
const TAU: f32 = 6.2831853;
// Water meshes are placed relative to anchors on a 128 m lattice. Every
// wave vector below is a lattice vector of that period in its projection
// plane, so the pattern is identical across differently anchored tiles.
const LATTICE_M: f32 = 128.0;

fn lattice_wave(angle: f32, wavelength: f32) -> vec2<f32> {
    let n = round(vec2<f32>(cos(angle), sin(angle)) * (LATTICE_M / wavelength));
    return select(n, vec2<f32>(1.0, 0.0), dot(n, n) < 0.5) * (TAU / LATTICE_M);
}

fn hash11(x: f32) -> f32 {
    return fract(sin(x * 127.1 + 311.7) * 43758.5453);
}

struct Waves {
    // Height gradient in the projection plane, and the crest signal of the
    // stationary trains (1 at their crests, for crest foam).
    gradient: vec2<f32>,
    crest: f32,
}

// One stationary component, faded where the pixel footprint resolves it
// poorly. Returns the gradient in .xy and the normalised height in .z.
fn standing(q: vec2<f32>, k: vec2<f32>, steepness: f32, footprint: f32, seed: f32) -> vec3<f32> {
    let wavenumber = length(k);
    let fade = smoothstep(2.0 * footprint, 4.0 * footprint, TAU / wavenumber);
    let amplitude = steepness / wavenumber * fade;
    let phase = dot(k, q) + TAU * hash11(seed);
    return vec3<f32>(-amplitude * sin(phase) * k, cos(phase) * fade);
}

// Stationary waves of wavelength `wavelength` whose crests face `angle`
// (standing waves are symmetric in direction), interpolated between the
// fixed directions and wavelengths of a ladder so the components never
// change discontinuously with the flow.
fn standing_train(q: vec2<f32>, angle: f32, wavelength: f32, steepness: f32, footprint: f32, seed: f32) -> vec3<f32> {
    let steps = 16.0;
    let a = fract(angle / 3.14159265) * steps;
    let ai = floor(a);
    let af = a - ai;
    let b = clamp(log2(wavelength / 0.35) / log2(1.5), 0.0, 8.0);
    let bi = min(floor(b), 7.0);
    let bf = b - bi;
    var sum = vec3<f32>(0.0);
    for (var i = 0; i < 2; i++) {
        for (var j = 0; j < 2; j++) {
            let ia = (ai + f32(i)) % steps;
            let jb = bi + f32(j);
            let w = select(1.0 - af, af, i == 1) * select(1.0 - bf, bf, j == 1);
            let k = lattice_wave(ia * 3.14159265 / steps, 0.35 * pow(1.5, jb));
            sum += w * standing(q, k, steepness, footprint, seed + ia * 17.0 + jb * 3.0);
        }
    }
    return sum;
}

// Hydraulically driven waves in one projection plane: `flow` is the
// current in the plane, `depth` the local depth, `froude` the local Froude
// number and `turbulence` the bed-shear intensity of the water field.
fn hydraulic_waves(q: vec2<f32>, flow: vec2<f32>, depth: f32, froude: f32, turbulence: f32, footprint: f32, time: f32) -> Waves {
    var out = Waves(vec2<f32>(0.0), 0.0);
    let speed = length(flow);
    // Travelling capillary-gravity waves, Doppler-shifted by the current:
    // the observed frequency is ω0(k) + k·U. The advection restarts every
    // period in two offset phases (as the ripple flow map does), which
    // bounds the stretching by a sheared current.
    let period = 2.5;
    let cycle = fract(time / period);
    let blend = 1.0 - abs(2.0 * cycle - 1.0);
    let roughness = mix(0.035, 0.16, turbulence);
    for (var i = 0; i < 8; i++) {
        let fi = f32(i);
        let wavelength = 0.22 * pow(1.55, fi);
        let k = lattice_wave(fi * 2.39996 + 0.7, wavelength);
        let wavenumber = length(k);
        let omega = sqrt((GRAVITY * wavenumber + 7.4e-5 * wavenumber * wavenumber * wavenumber) * tanh(wavenumber * max(depth, 0.02)));
        let fade = smoothstep(2.0 * footprint, 4.0 * footprint, wavelength);
        // A k^-1 slope spectrum: shorter waves are steeper.
        let amplitude = roughness * pow(wavelength / 0.22, -0.25) / wavenumber * fade;
        for (var h = 0; h < 2; h++) {
            let tau = fract(cycle + 0.5 * f32(h)) * period;
            let weight = select(blend, 1.0 - blend, h == 1);
            let phase = dot(k, q - flow * tau) - omega * tau + TAU * hash11(fi + 5.0 * f32(h));
            out.gradient += weight * -amplitude * sin(phase) * k;
        }
    }
    if speed > 0.15 {
        let angle = atan2(flow.y, flow.x);
        // Standing waves: the train whose upstream phase speed equals the
        // current, c(k) = sqrt(g tanh(kd) / k) = U, exists for Fr < 1.
        if froude < 1.1 {
            var k = GRAVITY / (speed * speed);
            for (var n = 0; n < 6; n++) {
                k = GRAVITY * tanh(k * max(depth, 0.02)) / (speed * speed);
            }
            let steep = 0.13 * smoothstep(0.45, 0.95, froude) * (1.0 - smoothstep(1.0, 1.1, froude)) * (0.3 + 0.7 * turbulence);
            if steep > 0.002 {
                let train = standing_train(q, angle, TAU / max(k, 0.05), steep, footprint, 1.0);
                out.gradient += train.xy;
                out.crest = max(out.crest, train.z * smoothstep(0.06, 0.12, steep));
            }
        }
        // Supercritical flow: oblique standing waves at the Mach angle
        // asin(1/Fr), their wave vectors 90° − μ off the current.
        if froude > 1.0 {
            let mach = asin(1.0 / froude);
            let steep = 0.11 * smoothstep(1.0, 1.5, froude) * (0.4 + 0.6 * turbulence);
            let wavelength = clamp(6.0 * depth, 0.5, 5.0);
            let left = standing_train(q, angle + 1.5707963 - mach, wavelength, steep, footprint, 7.0);
            let right = standing_train(q, angle - 1.5707963 + mach, wavelength, steep, footprint, 13.0);
            out.gradient += left.xy + right.xy;
            out.crest = max(out.crest, max(left.z + right.z, 0.0) * 0.5 * smoothstep(0.05, 0.1, steep));
        }
    }
    return out;
}

struct SurfaceWaves {
    // Tangential height gradient: the normal is normalize(up - slope).
    slope: vec3<f32>,
    crest: f32,
}

// The hydraulic waves on a surface with normal `up`, projected per axis
// plane like the ripple texture and blended by the plane weights.
fn hydraulic_surface(point: vec3<f32>, up: vec3<f32>, current: vec3<f32>, depth: f32, turbulence: f32, footprint: f32, time: f32) -> SurfaceWaves {
    let weight = pow(abs(up), vec3<f32>(6.0));
    let w = weight / max(dot(weight, vec3<f32>(1.0)), 0.0001);
    let speed = length(current);
    let froude = speed / sqrt(GRAVITY * max(depth, 0.02));
    var gradient = vec3<f32>(0.0);
    var crest = 0.0;
    if w.x > 0.02 {
        let p = hydraulic_waves(point.yz, current.yz, depth, froude, turbulence, footprint, time);
        gradient += w.x * vec3<f32>(0.0, p.gradient.x, p.gradient.y);
        crest += w.x * p.crest;
    }
    if w.y > 0.02 {
        let p = hydraulic_waves(point.zx, current.zx, depth, froude, turbulence, footprint, time);
        gradient += w.y * vec3<f32>(p.gradient.y, 0.0, p.gradient.x);
        crest += w.y * p.crest;
    }
    if w.z > 0.02 {
        let p = hydraulic_waves(point.xy, current.xy, depth, froude, turbulence, footprint, time);
        gradient += w.z * vec3<f32>(p.gradient.x, p.gradient.y, 0.0);
        crest += w.z * p.crest;
    }
    return SurfaceWaves(gradient - up * dot(gradient, up), crest);
}

@fragment
fn fragment(mesh: InlandVertex) -> @location(0) vec4<f32> {
    let up = normalize(mesh.radial);
    let eye = normalize(bindings::view.world_position.xyz - mesh.world);
    let footprint = max(length(dpdx(mesh.local)), length(dpdy(mesh.local)));
    // Kinds: 0 river ribbon, 1 lake, 2 wetland, ≥ 3 hydraulic water of an
    // analytical landscape (its whitewater and turbulence interpolated).
    let hydraulic = mesh.kind > 2.5;
    let wetland = mesh.kind > 1.5 && !hydraulic;
    let river = mesh.kind < 0.5;
    let turbulence = select(0.0, saturate(mesh.hydraulic.y - 3.0), hydraulic);
    let aerated = select(0.0, saturate(mesh.hydraulic.x), hydraulic);
    let speed = length(mesh.current);
    let depth = max(mesh.depth, 0.0);
    let contact = smoothstep(-0.035, max(0.055, fwidth(mesh.depth) * 0.55), mesh.depth);
    let bank = select(1.0, 1.0 - smoothstep(0.985, 1.04, abs(mesh.bank)), river);
    let coverage = contact * bank;

    var surface = up;
    var sediment = 0.5;
    // Seen from afar, aerated water keeps its mean cover.
    var foam = aerated * 0.62;
    if footprint < 3.0 {
        let detail = 1.0 - smoothstep(0.45, 3.0, footprint);
        // Two offset phases keep direction changes at confluences stable even
        // after long sessions. The flow field advects both wave slopes and flecks.
        let clock = bindings::globals.time;
        let phase = fract(clock / 4.0);
        let blend = 1.0 - abs(2.0 * phase - 1.0);
        // Patch anchors are multiples of 128 m, so all projections meet
        // continuously across different patch origins and floating-origin shifts.
        // Hydraulic water carries the flow map with its actual current.
        let velocity = select(mesh.current * 0.61, mesh.current, hydraulic) + vec3<f32>(0.16, 0.035, 0.10);
        let a = ripples(mesh.local - velocity * (phase * 4.0), up, 0.125);
        let b = ripples(mesh.local - velocity * (fract(phase + 0.5) * 4.0) + vec3<f32>(1.7),
            up, 0.125);
        let fine = ripples(mesh.local + velocity * (blend * 1.8) + vec3<f32>(0.0, 0.4, -1.6),
            up, 0.5);
        let ripple = mix(b.slope, a.slope, blend) + fine.slope * 0.30;
        let slope = ripple - up * dot(ripple, up);
        let calm = select(0.31, 0.105, wetland);
        surface = normalize(up - slope * (calm * detail) * smoothstep(0.015, 0.21, depth));
        sediment = mix(0.5, mix(b.sediment, a.sediment, blend), detail);
        let current = length(mesh.current);
        let broken = smoothstep(0.55, 0.87, mix(b.foam, a.foam, blend) * (0.78 + 0.32 * fine.foam));
        let shallow = smoothstep(0.05, 0.25, depth) * (1.0 - smoothstep(0.7, 2.2, depth));
        foam = detail * shallow * broken * smoothstep(0.75, 2.8, current) * 0.53;
        if hydraulic {
            // Waves from the local hydraulics, plus boils: the advected
            // ripple field scaled by the bed-shear turbulence.
            let waves = hydraulic_surface(mesh.local, up, mesh.current, depth, turbulence, footprint, clock);
            let boils = slope * mix(0.06, 0.42, turbulence) * detail;
            surface = normalize(up - (waves.slope + boils) * smoothstep(0.015, 0.21, depth));
            // Aerated cover: the field's whitewater broken up by the
            // advected foam pattern, and foam on steep standing crests.
            let pattern = mix(b.foam, a.foam, blend) * (0.78 + 0.32 * fine.foam);
            let cover = smoothstep(1.0 - aerated, 1.0 - 0.55 * aerated, pattern) * aerated;
            let crests = smoothstep(0.55, 0.95, waves.crest) * 0.7;
            foam = mix(aerated * 0.62, max(cover, crests), detail);
        }
    }

    let facing = max(dot(up, eye), 0.0);
    let grazing = 1.0 - saturate(dot(surface, eye));
    let fresnel = 0.018 + 0.982 * pow(grazing, 5.0);
    let path = depth / mix(0.47, 1.0, sqrt(facing));
    let absorption = select(vec3<f32>(1.10, 0.55, 0.36), vec3<f32>(2.5, 1.65, 3.3), wetland);
    let transmittance = exp(-absorption * path);
    let clarity = dot(transmittance, vec3<f32>(0.28, 0.45, 0.27));
    let river_color = vec3<f32>(0.084, 0.189, 0.152);
    let lake_color = vec3<f32>(0.046, 0.142, 0.166);
    let wetland_color = vec3<f32>(0.114, 0.125, 0.056);
    // Hydraulic water is lake-coloured where still, river-coloured where
    // it flows (suspended load follows the current).
    let flowing = select(select(0.0, 1.0, river), smoothstep(0.08, 0.45, speed), hydraulic);
    let body = select(mix(lake_color, river_color, flowing), wetland_color, wetland)
        * mix(0.86, 1.14, sediment);

    var sun = vec3<f32>(0.0, 1.0, 0.0);
    var sun_color = vec3<f32>(0.0);
    var sun_up = -1.0;
    if bindings::lights.n_directional_lights > 0u {
        let light = &bindings::lights.directional_lights[0];
        sun = (*light).direction_to_light;
        sun_color = (*light).color.rgb * bindings::view.exposure;
        sun_up = dot(up, sun);
    }
    // Clouds take the direct sun from the glint and dim the light the
    // water body scatters (sky, direct and cloud-scattered sun).
    let cloud = cloud_light_sample(cloud_map, cloud_irradiance, cloud_sampler, cloud_light_layout(cloud_layout_texels), mesh.world);
    let downwelling = cloud_downwelling(cloud);
    let daylight = mix(0.11, 1.0, smoothstep(-0.12, 0.63, sun_up));
    let reflection = reflect(-eye, surface);
    let sky_height = smoothstep(0.0, 0.91, dot(reflection, up));
    let sky_horizon = mix(vec3<f32>(0.26, 0.38, 0.43), vec3<f32>(0.21, 0.28, 0.23), select(0.0, 1.0, wetland));
    let sky = mix(sky_horizon, vec3<f32>(0.067, 0.173, 0.33), sky_height) * daylight;
    let glint = pow(max(dot(reflection, sun), 0.0), select(190.0, 350.0, wetland));
    let sunlit = min(sun_color * glint * smoothstep(0.0, 0.14, sun_up) * 0.14, vec3<f32>(2.2)) * cloud.direct;

    let opacity = clamp(1.0 - (1.0 - fresnel) * clarity, 0.0, 1.0);
    // Standard alpha compositing leaves the real terrain visible through the
    // shallows, including the wet gravel, mud, rocks and vegetation on the bed.
    let scatter = body * daylight * downwelling * (1.0 - clarity);
    let reflected = (sky * fresnel + sunlit * (0.12 + 0.88 * fresnel));
    let color = (scatter + reflected) / max(opacity, 0.045);
    let whitewater = select(vec3<f32>(0.56, 0.66, 0.61), vec3<f32>(0.74, 0.79, 0.79), hydraulic) * daylight * downwelling;
    return vec4<f32>(mix(color, whitewater, foam), coverage * mix(opacity, 0.94, foam));
}
