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
    let t = f32((id*0xc13fa9a9u+palette[d+21u]) >> 8u) / 16777216.0;
    let f = f32((id*0x91e10da5u+palette[d+22u]) >> 8u) / 16777216.0;
    return cylinder_at(d,t,f,check_mask,true);
}

// Explicit surface coordinates for native sampling; legacy area sampling
// uses the exact same sequence and parameter remapping as before.
fn cylinder_at(d:u32, axial:f32, f:f32, check_mask:bool, area_sampling:bool)->LocalSample{
    let a = cylinder_end(d);
    let b = cylinder_end(d+4u);
    let kind = palette[d+12u];
    var t = axial;
    let theta = f * 6.28318530718;
    let ring = vec3(cos(theta), sin(theta), 0.);
    let cross_section = vec3(-ring.y, ring.x, 0.);
    var pos: vec3<f32>;
    var normal: vec3<f32>;
    if kind == 3u {
        if !area_sampling { t = 0.5 + 0.5*sin((t-0.5)*3.14159265359); }
        let z_axis = t * 2.0 - 1.0;
        normal = vec3(ring.xy * sqrt(max(1.0-z_axis*z_axis, 0.0)), z_axis);
        pos = a.xyz + normal*a.w;
    } else if kind == 1u || kind == 2u {
        let start = kind == 1u;
        let endpoint = select(b, a, start);
        let q = cylinder_frame(select(d+10u, d+8u, start));
        if !area_sampling { t = t*t; }
        pos = endpoint.xyz + rotate_point(ring, q) * (endpoint.w * sqrt(t));
        normal = rotate_point(vec3(0., 0., select(1., -1., start)), q);
    } else {
        let dr = b.w - a.w;
        // Sample equal lateral area along a linearly tapered radius.
        if area_sampling && abs(dr) > 0.00001 {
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

fn native_lengths(d:u32)->vec2<f32>{
 let a=cylinder_end(d);let b=cylinder_end(d+4u);let kind=palette[d+12u];
 if kind==3u{return vec2<f32>(3.14159265*a.w,6.28318531*a.w);}
 if kind==1u||kind==2u{
  let r=select(b.w,a.w,kind==1u);
  return vec2<f32>(r,6.28318531*r);
 }
 let q0=cylinder_frame(d+8u);let q1=cylinder_frame(d+10u);
 let cosine=clamp(dot(q0,q1),-1.0,1.0);
 let turn=2.0*sqrt(max(1.0-cosine*cosine,0.0));
 return vec2<f32>(length(b.xyz-a.xyz)+abs(b.w-a.w)+min(a.w,b.w)*turn,
                   6.28318531*max(a.w,b.w));
}
// Conservative bound on a lateral parameter patch: the two midpoint-ring
// endpoints plus the maximum angular chord deviation. For caps and spheres
// use the existing complete domain bounds.
fn native_patch_bounds(b:Block,uv0:vec2<f32>,uv1:vec2<f32>)->Block{
 let d=b.start;
 if palette[d+12u]!=0u{return b;}
 let a=cylinder_end(d);let c=cylinder_end(d+4u);
 let r=max(mix(a.w,c.w,uv0.x),mix(a.w,c.w,uv1.x));
 var x=mix(a.xyz,c.xyz,uv0.x);var y=mix(a.xyz,c.xyz,uv1.x);
 var reach=r;
 if uv1.y-uv0.y<0.99999{
  let theta=(uv0.y+uv1.y)*3.14159265359;
  let ring=vec3<f32>(cos(theta),sin(theta),0.0);
  let u=a.xyz+rotate_point(ring,cylinder_frame(d+8u))*a.w;
  let w=c.xyz+rotate_point(ring,cylinder_frame(d+10u))*c.w;
  x=mix(u,w,uv0.x);y=mix(u,w,uv1.x);
  reach=2.0*r*sin((uv1.y-uv0.y)*1.57079632679);
 }
 return Block(min(x,y)-vec3<f32>(reach+0.00001),d,
              max(x,y)+vec3<f32>(reach+0.00001),1u);
}
fn native_swept(b:Block,job:Job)->Block{
 let w=world_bounds(b,job);
 let m=vec3<f32>(abs(job.wind.x)+job.wind.w,job.wind.w*0.28,abs(job.wind.y)+job.wind.w);
 return Block(w.lo-m,w.start,w.hi+m,w.count);
}
fn native_pixel_scale(b:Block)->f32{
 let c=(b.lo+b.hi)*0.5;let e=(b.hi-b.lo)*0.5;
 let z=max(p.eye_near.w,dot(c,p.forward.xyz)-dot(e,abs(p.forward.xyz)));
 return 1.5*max(p.right.w,p.screen.z)/max(z,0.0001);
}
fn native_grid_dims(lengths:vec2<f32>,pixels_per_unit:f32,step:f32)->vec2<u32>{
 var n=clamp(ceil(lengths*pixels_per_unit/max(step,0.15)),vec2<f32>(1.0),vec2<f32>(2048.0));
 // Per-patch safety ceiling for near-plane crossings; not a stored LOD.
 let factor=min(1.0,sqrt(262144.0/(n.x*n.y)));
 n=max(floor(n*factor),vec2<f32>(1.0));
 return vec2<u32>(n);
}
fn native_camera_grid(b:Block,job:Job,uv0:vec2<f32>,uv1:vec2<f32>)->vec2<u32>{
 let bound=native_swept(native_patch_bounds(b,uv0,uv1),job);
 if !visible(bound){return vec2<u32>(0u);}
 let lengths=native_lengths(b.start)*(uv1-uv0)*job.origin_scale.w;
 return native_grid_dims(lengths,native_pixel_scale(bound),p.lighting.z);
}
fn native_split(b:Block,job:Job)->vec2<u32>{
 if palette[b.start+12u]!=0u{return vec2<u32>(1u);}
 let px=native_lengths(b.start)*job.origin_scale.w*native_pixel_scale(native_swept(b,job));
 return vec2<u32>(u32(clamp(ceil(px.x/96.0),1.0,16.0)),select(1u,8u,px.y>128.0));
}
fn native_grid_uv(i:u32,grid:vec2<u32>,uv0:vec2<f32>,uv1:vec2<f32>)->vec2<f32>{
 let row=i/grid.x;let col=i%grid.x;
 let a=(f32(col)+select(0.25,0.75,(row&1u)!=0u))/f32(grid.x);
 let b=(f32(row)+0.5)/f32(grid.y);
 return mix(uv0,uv1,vec2<f32>(a,b));
}
