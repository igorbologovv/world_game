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
