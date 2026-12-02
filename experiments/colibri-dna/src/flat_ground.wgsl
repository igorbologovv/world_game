fn sky(ray: vec3<f32>) -> vec3<f32> {
    return mix(vec3(0.57, 0.68, 0.72), vec3(0.22, 0.43, 0.56), clamp(ray.y * 1.5, 0., 1.));
}

struct GroundSite {
    depth: f32,
    sky_color: vec3<f32>,
    surface: vec3<f32>,
    world: vec3<f32>,
    fog: f32,
}

fn ground_site(ndc: vec2<f32>) -> GroundSite {
    let h = frame.inverse_view_proj * vec4(ndc, 1., 1.);
    let ray = normalize(h.xyz / h.w - frame.eye.xyz);
    let t = -frame.eye.y / select(ray.y, 0.000001, abs(ray.y) < 0.000001);
    if t >= 0.1 && t < 14000. {
        let p = frame.eye.xyz + ray * t;
        let clip = frame.view_proj * vec4(p, 1.);
        let grid = abs(fract(p.xz / 24. + 0.5) - 0.5) * 24.;
        let on_grid = 1. - smoothstep(0.02, 0.13 + t * 0.00065, min(grid.x, grid.y));
        let surface = mix(vec3(0.16, 0.19, 0.142), vec3(0.205, 0.238, 0.177), on_grid * 0.46);
        return GroundSite(clamp(clip.z / clip.w, 0., 1.), sky(vec3(0.)), surface, p, 1. - exp(-t * 0.00025));
    }
    return GroundSite(0., sky(ray), vec3(0.), vec3(0.), 1.);
}

fn ground_color(ground: GroundSite, visibility: f32) -> vec3<f32> {
    return mix(ground.surface * visibility, ground.sky_color, ground.fog);
}
