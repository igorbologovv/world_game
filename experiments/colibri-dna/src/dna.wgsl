@group(0) @binding(1) var<storage, read> cylinders: array<Cylinder>;
@group(0) @binding(2) var<storage, read> placements: array<Placement>;
@group(0) @binding(3) var<storage, read> jobs: array<Job>;

const TAU: f32 = 6.28318530718;

struct Sample {
    p: vec3<f32>,
    axial: vec3<f32>,
    angular: vec3<f32>,
    normal: vec3<f32>,
    uv: vec2<f32>,
    uv_span: vec3<f32>,
}

fn qrot(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    let t = 2. * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

fn decode(frame_words: vec2<u32>) -> vec4<f32> {
    return normalize(vec4(unpack2x16snorm(frame_words.x), unpack2x16snorm(frame_words.y)));
}

fn site(item: Cylinder, index: u32, axis: u32, radial: u32, skeleton: bool) -> Sample {
    let row = index / radial;
    let col = index % radial;
    // Keep the angular origin fixed through every continuation ring.
    let f = (f32(col) + 0.5) / f32(radial);
    let theta = f * TAU;
    let theta_step = TAU / f32(radial);
    let circle = vec3(cos(theta), sin(theta), 0.);
    let tangent = vec3(-circle.y, circle.x, 0.);
    let a = item.start.xyz;
    let b = item.end.xyz;
    let r0 = item.start.w;
    let r1 = item.end.w;
    let q0 = decode(item.frames.xy);
    let q1 = decode(item.frames.zw);
    if skeleton {
        let t = (f32(row) + 0.5) / f32(axis);
        return Sample(mix(a, b, t), (b - a) * (0.82 / f32(axis)), vec3(0.),
                      vec3(0., 1., 0.), vec2(0.), vec3(0.));
    }

    var t = (f32(row) + 0.5) / f32(axis);
    var p: vec3<f32>;
    var du: vec3<f32>;
    var dv: vec3<f32>;
    var n: vec3<f32>;
    var du_t = 0.;
    var dv_f = 0.81 / f32(radial);
    if item.options.z == 1u {
        let phi = (t - 0.5) * 3.14159265;
        let dir = vec3(circle.xy * cos(phi), sin(phi));
        p = a + r0 * dir;
        du = vec3(-circle.xy * sin(phi), cos(phi)) * (r0 * 2.55 / f32(axis));
        dv = tangent * (r0 * cos(phi) * theta_step * 0.82);
        n = dir;
        du_t = 0.81 / f32(axis);
    } else {
        let cap0 = u32(axis >= 6u && (item.options.y & 1u) != 0u);
        let cap1 = u32(axis >= 6u && (item.options.y & 2u) != 0u);
        if (row == 0u && cap0 != 0u) || (row == axis - 1u && cap1 != 0u) {
            let start_cap = row == 0u;
            t = select(1., 0., start_cap);
            let q = select(q1, q0, start_cap);
            let r = mix(r0, r1, t);
            p = mix(a, b, t) + qrot(q, circle) * (r * 0.50);
            du = qrot(q, circle) * (r * 0.56);
            dv = qrot(q, tangent) * (r * theta_step * 0.65);
            n = qrot(q, vec3(0., 0., select(1., -1., start_cap)));
            dv_f = 0.65 / f32(radial);
        } else {
            let body_rows = axis - cap0 - cap1;
            t = (f32(row - cap0) + 0.5) / f32(body_rows);
            let edge0 = a + qrot(q0, circle) * r0;
            let edge1 = b + qrot(q1, circle) * r1;
            let axial = edge1 - edge0;
            let angular = mix(qrot(q0, tangent) * r0, qrot(q1, tangent) * r1, t);
            p = mix(edge0, edge1, t);
            du_t = 0.86 / f32(body_rows);
            du = axial * du_t;
            dv = angular * theta_step * 0.81;
            let cross_n = cross(angular, axial);
            n = select(qrot(q0, circle), normalize(cross_n), dot(cross_n, cross_n) > 1e-14);
        }
    }
    let repeat = f32(bitcast<i32>(item.options.x));
    let uv = vec2(mix(item.uv.x, item.uv.y, t) + repeat * f, mix(item.uv.z, item.uv.w, t));
    let uv_span = vec3((item.uv.y - item.uv.x) * du_t, (item.uv.w - item.uv.z) * du_t, repeat * dv_f);
    return Sample(p, du, dv, n, uv, uv_span);
}

struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(linear) disk: vec2<f32>,
    @location(1) @interpolate(flat) world: vec3<f32>,
    @location(2) @interpolate(flat) normal: vec3<f32>,
    @location(3) @interpolate(flat) tangent: vec3<f32>,
    @location(4) uv: vec2<f32>,
    @location(5) @interpolate(flat) distance: f32,
    @location(6) @interpolate(flat) uv_handedness: f32,
}

fn emit(vertex: u32, instance: u32, shadow: bool) -> Vertex {
    var tier = frame.tiers[0];
    for (var level = 0u; level < 5u; level++) {
        let candidate = frame.tiers[level];
        if instance >= candidate.range.w && instance < candidate.range.w + candidate.density.z {
            tier = candidate;
            break;
        }
    }
    let job = jobs[instance];
    let plant = placements[job.tree];
    let cylinder = cylinders[job.cylinder];
    let skeleton = frame.flags.w == 1u;
    let sample = site(cylinder, vertex / 6u, tier.density.x, tier.density.y, skeleton);
    let corner = triangle_corner(vertex % 6u);
    let model_pos = world(sample.p, plant);
    var projection = frame.view_proj;
    var viewport = frame.viewport.xy;
    if shadow {
        projection = frame.light_proj;
        viewport = vec2(frame.viewport.z);
    }
    let c = projection * vec4(model_pos, 1.);
    let du = projection * vec4(rotate(sample.axial, plant) * plant.offset.w, 0.);
    let dv = projection * vec4(rotate(sample.angular, plant) * plant.offset.w, 0.);
    var p = c + du * corner.x + dv * corner.y;
    if frame.flags.w == 2u && !shadow {
        p = c + vec4(corner * (1.55 * c.w / viewport), 0., 0.);
    } else {
        // A projected disk smaller than a pixel in either direction can miss
        // the sample grid entirely. Give it a minimum footprint on both axes.
        let min_px = select(0.78, 1.3, skeleton);
        let pixel_a = (du.xy - c.xy * du.w / max(c.w, 0.001)) * viewport * 0.5;
        let pixel_b = (dv.xy - c.xy * dv.w / max(c.w, 0.001)) * viewport * 0.5;
        let length_a = length(pixel_a);
        let length_b = length(pixel_b);
        let fallback_a = select(vec2(1., 0.), vec2(pixel_b.y, -pixel_b.x) / max(length_b, 0.01), length_b > 0.01);
        let along = select(fallback_a, pixel_a / max(length_a, 0.01), length_a > 0.01);
        let across = vec2(-along.y, along.x);
        let width_b = abs(dot(pixel_b, across));
        let b_sign = select(-1., 1., dot(pixel_b, across) >= 0.);
        let adjust_a = along * max(0., min_px * c.w - length_a) * corner.x;
        let adjust_b = across * b_sign * max(0., min_px * c.w - width_b) * corner.y;
        let adjust = adjust_a + adjust_b;
        p = vec4(p.xy + adjust * 2. / viewport, p.zw);
    }
    if c.w <= 0.02 {
        p = vec4(0., 0., -2., 1.);
    }
    let u_sign = select(1., -1., bitcast<i32>(cylinder.options.x) < 0);
    let v_sign = select(1., -1., cylinder.uv.w < cylinder.uv.z);
    let angular = rotate(sample.angular, plant) * u_sign;
    let tangent = angular * inverseSqrt(max(dot(angular, angular), 1e-12));
    let uv = sample.uv + sample.uv_span.xy * corner.x + vec2(sample.uv_span.z * corner.y, 0.);
    return Vertex(p, corner, model_pos, rotate(sample.normal, plant), tangent,
                  uv, distance(model_pos, frame.eye.xyz), u_sign * v_sign);
}

@vertex
fn vs_splat(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> Vertex {
    return emit(vertex, instance, false);
}

@vertex
fn vs_shadow(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> Vertex {
    return emit(vertex, instance, true);
}

@fragment
fn fs_shadow(input: Vertex) {
    if dot(input.disk, input.disk) > 1. {
        discard;
    }
}

@fragment
fn fs_splat(input: Vertex) -> @location(0) vec4<f32> {
    if dot(input.disk, input.disk) > 1. {
        discard;
    }
    if frame.flags.w == 1u {
        return vec4(0.24, 0.82, 0.9, 1.0);
    }
    var n = input.normal;
    let lod = clamp(log2(max(input.distance * 0.055, 1.0)), 0., 8.);
    var base = vec3(0.31, 0.22, 0.14);
    if frame.flags.y != 0u {
        base = textureSampleLevel(bark, bark_sampler, input.uv, lod).rgb;
        if frame.detail.x != 0u && dot(input.tangent, input.tangent) > 0.01 {
            let normal_sample = textureSampleLevel(bark_normal, bark_sampler, input.uv, lod).rgb * 2. - 1.;
            let bitangent = cross(n, input.tangent) * input.uv_handedness;
            n = normalize(input.tangent * normal_sample.x + bitangent * normal_sample.y + n * max(normal_sample.z, 0.4));
        }
    }
    let light = 0.38 + 0.69 * max(0., dot(n, frame.sun.xyz)) * sun_visibility(input.world + n * 0.035);
    return vec4(base * light, 1.);
}
