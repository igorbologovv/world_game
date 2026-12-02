@group(0) @binding(1) var<storage, read> cylinders: array<Cylinder>;
@group(0) @binding(2) var<storage, read> placements: array<Placement>;
@group(0) @binding(3) var<storage, read> jobs: array<Job>;


fn triangle_corner(index: u32) -> vec2<f32> {
    return array<vec2<f32>, 6>(
        vec2(-1., -1.), vec2(1., -1.), vec2(-1., 1.),
        vec2(-1., 1.), vec2(1., -1.), vec2(1., 1.)
    )[index];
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
    let material = bark_material(input.normal, input.tangent, input.uv,
                                 input.distance, input.uv_handedness);
    let visibility = sun_visibility(input.world + material.normal * 0.035);
    return vec4(shade_bark(material, visibility), 1.);
}
