struct GroundOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
}
const QUAD = array<vec2<u32>,6>(vec2<u32>(0,0),vec2<u32>(1,0),vec2<u32>(1,1),
                                vec2<u32>(0,0),vec2<u32>(1,1),vec2<u32>(0,1));
@vertex
fn ground_vs(@builtin(vertex_index) i: u32) -> GroundOut {
    let n = g.world.z;
    let tile = i/6u;
    let grid_p = vec2<u32>(tile%n,tile/n) + QUAD[i%6u];
    let p = vec2<f32>(grid_p)*(f32(g.world.y)/f32(n))-f32(g.world.y/2u);
    let world = vec3<f32>(p.x,bed(p),p.y);
    return GroundOut(g.clip*vec4<f32>(world,1.0),world);
}

@fragment
fn ground_fs(input: GroundOut) -> @location(0) vec4<f32> {
    let p = input.world.xz;
    let moisture = cover(p);
    let soil = noise2(p,3.4,491u);
    let tone = noise2(p,13.5,671u);
    let uv = p*3.2;
    let felt = textureSample(felt_map,felt_sampler,uv);
    let dark = mix(vec3<f32>(0.19,0.13,0.087),vec3<f32>(0.32,0.239,0.146),soil);
    let green = mix(vec3<f32>(0.22,0.30,0.108),vec3<f32>(0.43,0.49,0.225),soil*0.63+tone*0.37);
    let palette = mix(dark,green,moisture);
    let n = normalize(cross(dpdy(input.world),dpdx(input.world)));
    let perturb = normalize(vec3<f32>(n.x + (felt.g-0.5)*0.20,n.y,n.z+(felt.r-0.5)*0.23));
    let base = srgb_to_linear(palette * (0.77+0.30*felt.r+0.15*tone));
    let lit = fauna_light(base,perturb,0.66+0.29*felt.b,4u,0.86,normalize(g.eye_threshold.xyz-input.world));
    let fog = 1.0-exp(-length(g.eye_threshold.xyz-input.world)*0.005);
    let tint = mix(vec3<f32>(0.042,0.059,0.105),vec3<f32>(0.18,0.23,0.24),smoothstep(-0.04,0.15,g.sun_strength.y));
    return vec4<f32>(mix(lit,tint,fog),1.0);
}

struct SkyOut { @builtin(position) clip: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex
fn sky_vs(@builtin(vertex_index) i: u32) -> SkyOut {
    let p = array<vec2<f32>,3>(vec2<f32>(-1.0,-1.0),vec2<f32>(3.0,-1.0),vec2<f32>(-1.0,3.0))[i];
    return SkyOut(vec4<f32>(p,1.0,1.0),p*0.5+0.5);
}
@fragment
fn sky_fs(i: SkyOut) -> @location(0) vec4<f32> {
    let horizon = smoothstep(0.02,0.95,i.uv.y);
    let daylight = smoothstep(-0.04,0.15,g.sun_strength.y);
    let dusk = mix(vec3<f32>(0.052,0.078,0.116),vec3<f32>(0.012,0.022,0.05),horizon);
    let day = mix(vec3<f32>(0.29,0.36,0.37),vec3<f32>(0.09,0.16,0.22),horizon);
    return vec4<f32>(mix(dusk,day,daylight),1.0);
}
