// Alternate input to local_sample. The original raster stages receive the
// same LocalSample fields. DNA uses the high half of the descriptor value
// for its sampled oct16 normal, leaving sixteen bits for the recipe address.
fn cylinder_word(address: u32) -> u32 {
    let index = address & 65535u;
    if index >= 256u && (index - 256u) % 24u == 20u {
        // Same baked-light law as procedural_points::recipes.
        let n = oct_decode(address >> 16u);
        let sun = normalize(vec3(-0.5, 0.8, -0.4));
        return bitcast<u32>(0.45 + 0.55 * abs(dot(n, sun)));
    }
    return palette[index];
}

fn cylinder_end(d: u32) -> vec4<f32> {
    return bitcast<vec4<f32>>(vec4(palette[d], palette[d+1u], palette[d+2u], palette[d+3u]));
}

fn cylinder_frame(d: u32) -> vec4<f32> {
    return normalize(vec4(unpack2x16snorm(palette[d]), unpack2x16snorm(palette[d+1u])));
}

fn cylinder_sample(d: u32, id: u32, check_mask: bool) -> LocalSample {
    let a = cylinder_end(d);
    let b = cylinder_end(d+4u);
    let kind = palette[d+12u];
    // R2 sequence with a separate phase for each domain. Consecutive prefixes
    // distribute sites across the axial and angular dimensions at every LOD.
    var t = f32((id*0xc13fa9a9u+palette[d+21u]) >> 8u) / 16777216.0;
    let f = f32((id*0x91e10da5u+palette[d+22u]) >> 8u) / 16777216.0;
    let theta = f * 6.28318530718;
    let ring = vec3(cos(theta), sin(theta), 0.);
    let cross_section = vec3(-ring.y, ring.x, 0.);
    var pos: vec3<f32>;
    var normal: vec3<f32>;
    if kind == 3u {
        let axial = t * 2.0 - 1.0;
        normal = vec3(ring.xy * sqrt(max(1.0-axial*axial, 0.0)), axial);
        pos = a.xyz + normal*a.w;
    } else if kind == 1u || kind == 2u {
        let start = kind == 1u;
        let endpoint = select(b, a, start);
        let q = cylinder_frame(select(d+10u, d+8u, start));
        pos = endpoint.xyz + rotate_point(ring, q) * (endpoint.w * sqrt(t));
        normal = rotate_point(vec3(0., 0., select(1., -1., start)), q);
    } else {
        let dr = b.w - a.w;
        // Sample equal lateral area along a linearly tapered radius.
        if abs(dr) > 0.00001 {
            let r = sqrt(max(mix(a.w*a.w, b.w*b.w, t), 0.));
            t = clamp((r-a.w)/dr, 0., 1.);
        }
        let q0 = cylinder_frame(d+8u);
        let q1 = cylinder_frame(d+10u);
        let p0 = a.xyz + rotate_point(ring, q0)*a.w;
        let p1 = b.xyz + rotate_point(ring, q1)*b.w;
        let angular = mix(rotate_point(cross_section, q0)*a.w,
                          rotate_point(cross_section, q1)*b.w, t);
        let n = cross(angular, p1-p0);
        pos = mix(p0, p1, t);
        normal = rotate_point(ring, q0);
        if dot(n,n) > 1e-14 { normal = normalize(n); }
    }
    let params = vec2(t, f);
    let owner = d | (oct_encode(normal) << 16u);
    var valid = true;
    if check_mask { valid = mask_coverage(owner, params); }
    return LocalSample(pos, 0u, vec3(0.), valid, owner, params);
}
