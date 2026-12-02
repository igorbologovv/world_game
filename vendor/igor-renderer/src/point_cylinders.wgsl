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

// One spline span is a compact cubic surface, not a generated mesh.
// Center and both radius vectors use the same Hermite basis. Transported
// frames and equal knot derivatives give C1 continuity across branch spans
// in the common chord-length parameter.
struct TubeCurve {
    a:vec4<f32>, b:vec4<f32>, q0:vec4<f32>, q1:vec4<f32>,
    slope:vec2<f32>, collar:vec2<f32>, span:f32,
}
fn tube_curve(d:u32)->TubeCurve{
 let a=cylinder_end(d);let b=cylinder_end(d+4u);
 let at=palette[255u]+((d-256u)/24u)*4u;
 let ext=bitcast<vec4<f32>>(vec4<u32>(palette[at],palette[at+1u],palette[at+2u],palette[at+3u]));
 return TubeCurve(a,b,cylinder_frame(d+8u),cylinder_frame(d+10u),ext.xy,ext.zw,length(b.xyz-a.xyz));
}
struct Cubic { a:vec3<f32>, b:vec3<f32>, da:vec3<f32>, db:vec3<f32> }
fn cubic_value(c:Cubic,t:f32)->vec3<f32>{
 let s=t*t;let z=s*t;
 return (2.0*z-3.0*s+1.0)*c.a+(z-2.0*s+t)*c.da+(-2.0*z+3.0*s)*c.b+(z-s)*c.db;
}
fn cubic_derivative(c:Cubic,t:f32)->vec3<f32>{
 let s=t*t;
 return (6.0*s-6.0*t)*(c.a-c.b)+(3.0*s-4.0*t+1.0)*c.da+(3.0*s-2.0*t)*c.db;
}
fn tube_center(c:TubeCurve)->Cubic{
 return Cubic(c.a.xyz,c.b.xyz,rotate_point(vec3<f32>(0.0,0.0,c.span),c.q0),
                    rotate_point(vec3<f32>(0.0,0.0,c.span),c.q1));
}
fn tube_ring(c:TubeCurve,ring:vec3<f32>)->Cubic{
 let u=rotate_point(ring,c.q0);let v=rotate_point(ring,c.q1);
 return Cubic(u*c.a.w,v*c.b.w,u*(c.slope.x*c.span),v*(c.slope.y*c.span));
}
fn tube_sum(a:Cubic,b:Cubic)->Cubic{
 return Cubic(a.a+b.a,a.b+b.b,a.da+b.da,a.db+b.db);
}
// Restrict a cubic to a parameter interval and bound its Bezier control hull.
fn cubic_bounds(c:Cubic,t0:f32,t1:f32)->mat2x3<f32>{
 let a=cubic_value(c,t0);let b=cubic_value(c,t1);let k=(t1-t0)/3.0;
 let x=a+cubic_derivative(c,t0)*k;let y=b-cubic_derivative(c,t1)*k;
 return mat2x3<f32>(min(min(a,b),min(x,y)),max(max(a,b),max(x,y)));
}
fn tube_radius_bound(c:TubeCurve)->f32{
 return max(max(c.a.w,c.b.w),max(abs(c.a.w+c.slope.x*c.span/3.0),
                                abs(c.b.w-c.slope.y*c.span/3.0)));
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
    } else if kind == 4u {
        let c=tube_curve(d);
        let center=tube_center(c);
        let radial=tube_ring(c,ring);
        let angular=tube_ring(c,cross_section);
        var factor=1.0;var derivative=0.0;
        if c.collar.y>0.0 && t<c.collar.y {
            let x=clamp(t/c.collar.y,0.0,1.0);
            factor=mix(c.collar.x,1.0,x*x*(3.0-2.0*x));
            derivative=(1.0-c.collar.x)*6.0*x*(1.0-x)/c.collar.y;
        }
        let r=cubic_value(radial,t);
        pos=cubic_value(center,t)+factor*r;
        let dt=cubic_derivative(center,t)+factor*cubic_derivative(radial,t)+derivative*r;
        let df=cubic_value(angular,t)*factor;
        let n=cross(df,dt);
        normal=rotate_point(ring,c.q0);
        if dot(n,n)>1e-14{normal=normalize(n);}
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
 if kind==4u{
  let c=tube_curve(d);
  let r=tube_radius_bound(c);
  let ax=tube_center(c);
  // Upper bound from the center's Bezier derivative control vectors,
  // plus radial taper/rotation and the short root collar.
  let center_speed=max(max(length(ax.da),length(ax.db)),length(3.0*(ax.b-ax.a)-ax.da-ax.db));
  let turn=2.0*sqrt(max(0.0,1.0-pow(clamp(dot(c.q0,c.q1),-1.0,1.0),2.0)));
  let radial_speed=3.0*(abs(c.b.w-c.a.w)+r*turn)+2.0*c.span*max(abs(c.slope.x),abs(c.slope.y));
  // Collar density is handled per-patch below, not for the entire branch.
  return vec2<f32>(center_speed+radial_speed,6.28318531*r);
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
 let kind=palette[d+12u];
 if kind==4u{
  let c=tube_curve(d);let center=tube_center(c);
  let center_bound=cubic_bounds(center,uv0.x,uv1.x);
  let radius=tube_radius_bound(c);
  var lo=center_bound[0]-vec3<f32>(radius);
  var hi=center_bound[1]+vec3<f32>(radius);
  if uv1.y-uv0.y<0.99999{
   let theta=(uv0.y+uv1.y)*3.14159265359;
   let ring=vec3<f32>(cos(theta),sin(theta),0.0);
   let middle=cubic_bounds(tube_sum(center,tube_ring(c,ring)),uv0.x,uv1.x);
   let reach=2.0*radius*sin((uv1.y-uv0.y)*1.57079632679);
   lo=middle[0]-vec3<f32>(reach);hi=middle[1]+vec3<f32>(reach);
   // The collar is a convex interpolation between the center and the
   // unmodified ring. Include center bounds wherever it can be active.
   if c.collar.y>0.0&&uv0.x<c.collar.y{lo=min(lo,center_bound[0]);hi=max(hi,center_bound[1]);}
  }
  return Block(lo-vec3<f32>(0.0001),d,hi+vec3<f32>(0.0001),1u);
 }
 if kind!=0u{return b;}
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
 var lengths=native_lengths(b.start)*(uv1-uv0)*job.origin_scale.w;
 if palette[b.start+12u]==4u{
  let c=tube_curve(b.start);
  if c.collar.y>0.0&&uv0.x<c.collar.y{
   let overlap=max(0.0,min(uv1.x,c.collar.y)-uv0.x);
   lengths.x+=1.5*(1.0-c.collar.x)*tube_radius_bound(c)*overlap/c.collar.y*job.origin_scale.w;
  }
 }
 return native_grid_dims(lengths,native_pixel_scale(bound),p.lighting.z);
}
fn native_split(b:Block,job:Job)->vec2<u32>{
 let kind=palette[b.start+12u];
 if kind!=0u&&kind!=4u{return vec2<u32>(1u);}
 let px=native_lengths(b.start)*job.origin_scale.w*native_pixel_scale(native_swept(b,job));
 return vec2<u32>(u32(clamp(ceil(px.x/96.0),1.0,16.0)),select(1u,8u,px.y>128.0));
}
fn native_grid_uv(i:u32,grid:vec2<u32>,uv0:vec2<f32>,uv1:vec2<f32>)->vec2<f32>{
 let row=i/grid.x;let col=i%grid.x;
 let a=(f32(col)+select(0.25,0.75,(row&1u)!=0u))/f32(grid.x);
 let b=(f32(row)+0.5)/f32(grid.y);
 return mix(uv0,uv1,vec2<f32>(a,b));
}
