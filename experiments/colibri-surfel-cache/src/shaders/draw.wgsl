struct Draw {
    x: i32, z: i32, base: u32, layers: f32, opacity: f32, pad: array<f32,3>,
}
@group(1) @binding(0) var<storage,read> pool: array<Record>;
@group(1) @binding(1) var<storage,read> draws: array<Draw>;
const PAGE: u32 = 65536u; // cache::PAGE_SAMPLES (1024 * 64)
struct Out {
    @builtin(position) clip: vec4<f32>,
    @location(0) offset: vec2<f32>,
    @location(1) @interpolate(flat) pigment: vec4<f32>,
    @location(2) @interpolate(flat) normal_fade: vec4<f32>,
    @location(3) @interpolate(flat) view_ao: vec4<f32>,
    @location(4) @interpolate(flat) material: u32,
}
fn skip() -> Out {
    return Out(vec4<f32>(2.0,2.0,0.0,1.0),vec2<f32>(0.0),vec4<f32>(0.0),vec4<f32>(0.0),vec4<f32>(0.0),0u);
}
fn position(draw: Draw, record: Record, y: f32) -> vec3<f32> {
    let v = 2.0*unpack2x16unorm(record.position) - 0.5;
    return vec3<f32>(f32(draw.x)+v.x,y,f32(draw.z)+v.y);
}

@vertex
fn point_vs(@builtin(vertex_index) corner: u32, @builtin(instance_index) index: u32) -> Out {
    let draw = draws[index/PAGE];
    let local = index % PAGE;
    let layer = local >> 10u;
    let record = pool[draw.base+local];
    let yr = unpack2x16float(record.vertical);
    var fade = draw.opacity*clamp(draw.layers-f32(layer),0.0,1.0);
    if yr.y <= 0.0 || fade <= 0.001 { return skip(); }
    let at = position(draw, record, yr.x);
    let clip = g.clip * vec4<f32>(at,1.0);
    if clip.w <= 0.025 { return skip(); }
    let n = oct_decode(record.normal_material & 65535u);
    let mat = (record.normal_material>>16u)&3u;
    if mat==1u && layer==0u {
        fade *= 1.0-smoothstep(4.0,20.0,draw.layers);
        if fade<=0.001 { return skip(); }
    }
    if mat==0u && layer==0u {
        fade *= 1.0-smoothstep(12.0,40.0,draw.layers);
        if fade<=0.001 { return skip(); }
    }
    let view = normalize(g.eye_threshold.xyz-at);
    let facing = select(normalize(mix(n,view*sign(dot(view,n)),0.12)),n,(mat==0u||mat==1u)&&layer!=0u);
    let base_tangent = tangent_axis(facing);
    let base_bitangent = cross(facing,base_tangent);
    let direction = recipes.orientation[(record.normal_material>>18u)&63u].xy;
    let tangent = base_tangent*direction.x+base_bitangent*direction.y;
    let bitangent = cross(facing,tangent);
    let p = vec2<f32>(select(-1.0,1.0,(corner&1u)!=0u),select(-1.0,1.0,corner>=2u));
    let proxy = select(1.0, mix(1.03,0.43,smoothstep(1.0,9.0,draw.layers)),layer==0u);
    let pixel_min = 0.46*clip.w/g.dimensions.z;
    var radius = clamp(yr.y*proxy,pixel_min,22.0*clip.w/g.dimensions.z);
    // Leaf radii encode actual local sample spacing. Do not truncate their
    // physical coverage at the old 22-pixel cap. Coarse prefixes expand
    // smoothly; finer prefixes converge to the cached physical radii.
    if mat==1u {
        let count = min(draw.layers,16.0)+21.0*clamp(draw.layers-16.0,0.0,4.0);
        let scale = select(sqrt(100.0/max(1.0,count)),proxy,layer==0u);
        radius = max(pixel_min,yr.y*scale);
    }
    if mat==0u && layer!=0u {
        // True millimetre-scale leaf/tube samples. More nearby samples
        // narrow the footprint instead of building oversized green rosettes.
        radius = max(0.28*clip.w/g.dimensions.z,yr.y*mix(1.0,0.72,smoothstep(20.0,64.0,draw.layers)));
    }
    let ratio = select(select(select(select(0.51,0.29,mat==2u||mat==3u),0.36,mat==0u),0.79,layer==0u),0.78,mat==1u);
    let offset = radius*(tangent*p.x+bitangent*p.y*ratio);
    let color = unpack4x8unorm(record.color);
    let ao = f32(record.normal_material>>24u)/255.0;
    return Out(g.clip*vec4<f32>(at+offset,1.0),p,color,vec4<f32>(n,fade),vec4<f32>(view,ao),mat|select(0u,4u,layer==0u));
}

fn pixel_threshold(p: vec2<f32>) -> f32 {
    // Colibri's ground-cloud interleaved gradient noise is frame invariant.
    return fract(52.9829189*fract(dot(floor(p),vec2<f32>(0.06711056,0.00583715))));
}

@fragment
fn point_fs(input: Out) -> @location(0) vec4<f32> {
    let species = input.material&3u;
    let is_leaf = input.material<4u && species==2u;
    let camber = select(1.0,1.0-0.23*input.offset.x,is_leaf);
    let p = vec2<f32>(input.offset.x,input.offset.y/camber);
    let d = dot(p,p);
    if d>1.0 { discard; }
    let fade = input.normal_fade.w * (1.0-smoothstep(0.78,1.0,d));
    if pixel_threshold(input.clip.xy) >= fade { discard; }
    let vein = select(0.0,0.12*(1.0-smoothstep(0.015,0.12,abs(p.y))),is_leaf);
    let color = srgb_to_linear(input.pigment.rgb) * select(1.01-0.18*d+vein,1.0,species==1u||(species==0u&&input.material<4u));
    let lit = fauna_light(color,input.normal_fade.xyz,input.view_ao.w,species,input.pigment.a,input.view_ao.xyz);
    return vec4<f32>(lit,1.0);
}

@vertex
fn triangle_vs(@location(0) local: vec3<f32>, @location(1) normal: vec3<f32>,
               @builtin(instance_index) index: u32) -> Out {
    let draw = draws[index/1024u];
    let i = index%1024u;
    let root = pool[draw.base+i];
    let vertical = unpack2x16float(root.vertical);
    if vertical.y<=0.0 || draw.opacity<=0.0 { return skip(); }
    let stride = select(select(1u,2u,draw.layers<5.0),4u,draw.layers<2.1);
    let tile_seed = bitcast<u32>(draw.x)*0x9e3779b1u ^ bitcast<u32>(draw.z)*0x85ebca77u;
    if i<960u && (hash32(i ^ tile_seed) % stride)!=0u { return skip(); }
    let mat = select(select(select(0u,1u,i>=960u),2u,i>=1008u),3u,i>=1020u);
    let heading = unpack2x16snorm(root.normal_material);
    let p = position(draw,root,vertical.x)+rotate3(local,heading)*vertical.y;
    let n = rotate3(normal,heading);
    let tint = unpack4x8unorm(root.color);
    let age = clamp(local.y*35.0,0.0,1.0);
    return Out(g.clip*vec4<f32>(p,1.0),vec2<f32>(0.0),vec4<f32>(tint.rgb*(0.78+0.20*age),tint.a),
               vec4<f32>(n,draw.opacity),vec4<f32>(normalize(g.eye_threshold.xyz-p),0.66+0.28*age),mat);
}
@fragment
fn triangle_fs(input: Out) -> @location(0) vec4<f32> {
    if pixel_threshold(input.clip.xy) >= input.normal_fade.w { discard; }
    return vec4<f32>(fauna_light(srgb_to_linear(input.pigment.rgb),input.normal_fade.xyz,
              input.view_ao.w,input.material,input.pigment.a,input.view_ao.xyz),1.0);
}
