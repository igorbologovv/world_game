@group(1) @binding(0) var bark: texture_2d<f32>;
@group(1) @binding(1) var bark_normal: texture_2d<f32>;
@group(1) @binding(2) var bark_sampler: sampler;

struct BarkMaterial {
    base: vec3<f32>,
    normal: vec3<f32>,
}

fn bark_material(normal: vec3<f32>, tangent: vec3<f32>, uv: vec2<f32>,
                 distance: f32, uv_handedness: f32) -> BarkMaterial {
    var n = normal;
    var base = vec3(0.31, 0.22, 0.14);
    if frame.flags.y != 0u {
        let lod = clamp(log2(max(distance * 0.055, 1.0)), 0., 8.);
        base = textureSampleLevel(bark, bark_sampler, uv, lod).rgb;
        if frame.detail.x != 0u && dot(tangent, tangent) > 0.01 {
            let normal_sample = textureSampleLevel(bark_normal, bark_sampler, uv, lod).rgb * 2. - 1.;
            let bitangent = cross(n, tangent) * uv_handedness;
            n = normalize(tangent * normal_sample.x + bitangent * normal_sample.y + n * max(normal_sample.z, 0.4));
        }
    }
    return BarkMaterial(base, n);
}

fn shade_bark(material: BarkMaterial, visibility: f32) -> vec3<f32> {
    let light = 0.38 + 0.69 * max(0., dot(material.normal, frame.sun.xyz)) * visibility;
    return material.base * light;
}
