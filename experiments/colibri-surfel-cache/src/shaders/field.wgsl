struct Globals {
    clip: mat4x4<f32>,
    eye_threshold: vec4<f32>,
    sun_strength: vec4<f32>,
    dimensions: vec4<f32>,
    world: vec4<u32>,
}
struct Recipes {
    profile: array<vec4<f32>, 32>,
    samples: array<vec4<f32>, 16>,
    orientation: array<vec4<f32>, 64>,
    shoots: array<vec4<f32>, 12>,
    pigment: array<vec4<f32>, 16>,
    leaf_rows: array<array<array<vec4<f32>, 2>, 13>, 10>,
    leaf_stems: array<array<vec4<f32>, 3>, 10>,
    moss_parts: array<array<array<vec4<f32>, 3>, 32>, 12>,
    moss_meta: array<vec4<f32>, 12>,
}
struct Record { position: u32, vertical: u32, normal_material: u32, color: u32 }
@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var<storage, read> recipes: Recipes;
@group(0) @binding(2) var felt_map: texture_2d<f32>;
@group(0) @binding(3) var felt_sampler: sampler;

fn hash32(value: u32) -> u32 {
    var v = (value ^ (value >> 16u)) * 0x7feb352du;
    v = (v ^ (v >> 15u)) * 0x846ca68bu;
    return v ^ (v >> 16u);
}
fn random01(v: u32) -> f32 { return f32(hash32(v) >> 8u) * (1.0 / 16777216.0); }
fn grid(p: vec2<i32>, seed: u32) -> f32 {
    return random01(bitcast<u32>(p.x) * 0x9e3779b1u ^ bitcast<u32>(p.y) * 0x85ebca77u ^ seed);
}
fn noise2(p: vec2<f32>, rate: f32, salt: u32) -> f32 {
    let v = p * rate;
    let i = vec2<i32>(floor(v));
    let f = fract(v);
    let s = f * f * (3.0 - 2.0 * f);
    let seed = g.world.x + salt;
    return mix(mix(grid(i,seed), grid(i+vec2<i32>(1,0),seed),s.x),
               mix(grid(i+vec2<i32>(0,1),seed),grid(i+vec2<i32>(1,1),seed),s.x),s.y);
}
fn growth(p: vec2<f32>) -> f32 {
    let q = p + vec2<f32>(0.65,0.61) * (vec2<f32>(noise2(p,0.95,31u),noise2(p,1.08,57u))-0.5);
    return 0.55 * noise2(q,1.13,83u) + 0.27 * noise2(vec2<f32>(q.x+q.y*0.28,q.y),2.45,191u)
        + 0.13 * noise2(p,9.9,101u) + 0.05 * noise2(p,24.0,107u);
}
fn cover(p: vec2<f32>) -> f32 {
    let threshold = g.eye_threshold.w;
    return smoothstep(threshold-0.048, threshold+0.048, growth(p));
}
fn bed(p: vec2<f32>) -> f32 {
    return 0.24 * (noise2(p,0.17,401u)-0.5) + 0.038 * (noise2(p,0.63,403u)-0.5)
        + 0.010 * (noise2(p,1.4,407u)-0.5);
}
// The terrain is rasterized as two planar triangles per cell. Sample that
// exact height under roots rather than the continuous field, otherwise
// millimetre-scale shoots can disappear into a coarse terrain triangle.
fn rendered_bed(p: vec2<f32>) -> f32 {
    let step = f32(g.world.y)/f32(g.world.z);
    let origin = -f32(g.world.y/2u);
    let grid_p = clamp((p-vec2<f32>(origin))/step,vec2<f32>(0.0),vec2<f32>(f32(g.world.z)-0.0001));
    let f = fract(grid_p);
    let cell = floor(grid_p)*step+vec2<f32>(origin);
    let a = bed(cell);
    let b = bed(cell+vec2<f32>(step,0.0));
    let c = bed(cell+vec2<f32>(0.0,step));
    let d = bed(cell+vec2<f32>(step,step));
    if f.x>=f.y { return a+f.x*(b-a)+f.y*(d-b); }
    return a+f.y*(c-a)+f.x*(d-c);
}
fn rotate2(v: vec2<f32>, cs: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(v.x*cs.x-v.y*cs.y, v.x*cs.y+v.y*cs.x);
}
fn rotate3(v: vec3<f32>, cs: vec2<f32>) -> vec3<f32> {
    let q = rotate2(v.xz, cs);
    return vec3<f32>(q.x,v.y,q.y);
}
fn tangent_axis(n: vec3<f32>) -> vec3<f32> {
    let axis = select(vec3<f32>(0.0,1.0,0.0),vec3<f32>(0.0,0.0,1.0),abs(n.y)>0.88);
    return normalize(cross(axis,n));
}
fn fauna_light(color: vec3<f32>, n: vec3<f32>, ao: f32, mat: u32, roughness: f32, view: vec3<f32>) -> vec3<f32> {
    let sun = g.sun_strength.xyz;
    let day = smoothstep(-0.04,0.15,sun.y) * g.sun_strength.w;
    let foliage = mat == 0u || mat == 2u;
    let nd = dot(n,sun);
    let diffuse = select(max(nd,0.03), 0.34 + 0.66*abs(nd), foliage);
    let hemi = 0.76 + 0.24*abs(n.y);
    let ambient = mix(vec3<f32>(0.16,0.23,0.38),vec3<f32>(0.48,0.57,0.69),day) * hemi * ao;
    let direct = vec3<f32>(1.05,0.93,0.73)*0.82*diffuse*day*select(1.0,0.55+0.45*ao,mat==0u);
    let glint = pow(abs(dot(n,normalize(sun+view))), mix(84.0,13.0,roughness));
    let transmit = select(vec3<f32>(0.0),vec3<f32>(0.09,0.13,0.03),foliage)*day;
    return color * (ambient + direct + transmit) + glint*day*(1.0-roughness)*0.032;
}

// Same 16-bit octahedral convention as the existing point and plant streams.
fn oct_sign(v: vec2<f32>) -> vec2<f32> {
    return select(vec2<f32>(-1.0),vec2<f32>(1.0),v>=vec2<f32>(0.0));
}
fn oct_decode(code: u32) -> vec3<f32> {
    let v = vec2<f32>(f32(code&255u),f32((code>>8u)&255u))*(2.0/255.0)-1.0;
    var n = vec3<f32>(v,1.0-abs(v.x)-abs(v.y));
    if n.z<0.0 { n=vec3<f32>((1.0-abs(n.yx))*oct_sign(n.xy),n.z); }
    return normalize(n);
}
fn oct_encode(n: vec3<f32>) -> u32 {
    let v = n/(abs(n.x)+abs(n.y)+abs(n.z));
    var p = v.xy;
    if v.z<0.0 { p=(1.0-abs(v.yx))*oct_sign(v.xy); }
    let q = vec2<u32>(round(clamp(p*0.5+0.5,vec2<f32>(0.0),vec2<f32>(1.0))*255.0));
    return q.x | (q.y<<8u);
}
fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(c/12.92,pow((c+0.055)/1.055,vec3<f32>(2.4)),c>vec3<f32>(0.04045));
}
