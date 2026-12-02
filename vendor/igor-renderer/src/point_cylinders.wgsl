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
// Center and scalar radius use Hermite interpolation; the cross section
// is rotated by a unit quaternion, so orientation cannot change its width.
// Transported frames and shared knot derivatives preserve continuity.
struct TubeCurve {
    a:vec4<f32>, b:vec4<f32>, q0:vec4<f32>, q1:vec4<f32>,
    slope:vec2<f32>, tangent_scale:f32, margin:f32, span:f32,
}
fn tube_curve(d:u32)->TubeCurve{
 let a=cylinder_end(d);let b=cylinder_end(d+4u);
 let at=palette[255u]+((d-256u)/24u)*4u;
 let ext=bitcast<vec4<f32>>(vec4<u32>(palette[at],palette[at+1u],palette[at+2u],palette[at+3u]));
 return TubeCurve(a,b,cylinder_frame(d+8u),cylinder_frame(d+10u),ext.xy,ext.z,ext.w,length(b.xyz-a.xyz));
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
 return Cubic(c.a.xyz,c.b.xyz,rotate_point(vec3<f32>(0.0,0.0,c.span*c.tangent_scale),c.q0),
                    rotate_point(vec3<f32>(0.0,0.0,c.span),c.q1));
}
// Radius and its derivative in the span parameter. A monotone scalar
// Hermite curve cannot shrink and grow merely because the frame turns.
fn tube_radius(c:TubeCurve,t:f32)->vec2<f32>{
 let s=t*t;let z=s*t;
 let da=c.slope.x*c.span;let db=c.slope.y*c.span;
 let r=(2.0*z-3.0*s+1.0)*c.a.w+(z-2.0*s+t)*da+(-2.0*z+3.0*s)*c.b.w+(z-s)*db;
 let dr=(6.0*s-6.0*t)*(c.a.w-c.b.w)+(3.0*s-4.0*t+1.0)*da+(3.0*s-2.0*t)*db;
 return vec2<f32>(clamp(r,min(c.a.w,c.b.w),max(c.a.w,c.b.w)),dr);
}
struct TubeFrame { q:vec4<f32>, omega:vec3<f32> }
fn tube_frame(c:TubeCurve,t:f32)->TubeFrame{
 let q1=select(c.q1,-c.q1,dot(c.q0,c.q1)<0.0);
 let delta=q1-c.q0;
 let x=c.q0+delta*(t*t*(3.0-2.0*t));
 let inv=inverseSqrt(dot(x,x));
 let q=x*inv;
 let dq=(delta-q*dot(q,delta))*(inv*6.0*t*(1.0-t));
 let omega=2.0*(q.w*dq.xyz-dq.w*q.xyz+cross(q.xyz,dq.xyz));
 return TubeFrame(q,omega);
}
// Restrict a cubic to a parameter interval and bound its Bezier control hull.
fn cubic_bounds(c:Cubic,t0:f32,t1:f32)->mat2x3<f32>{
 let a=cubic_value(c,t0);let b=cubic_value(c,t1);let k=(t1-t0)/3.0;
 let x=a+cubic_derivative(c,t0)*k;let y=b-cubic_derivative(c,t1)*k;
 return mat2x3<f32>(min(min(a,b),min(x,y)),max(max(a,b),max(x,y)));
}
fn tube_radius_bound(c:TubeCurve)->f32{
 return max(c.a.w,c.b.w);
}
// Local implicit fork field. Solve the other tube's ring-plane equation,
// then use its tapered circular cross section as a signed-distance proxy.
// End planes limit the field to the span; they are not rendered as geometry.
struct ForkDistance { value:f32, normal:vec3<f32>, t:f32, cap:bool }
fn fork_plane(curve:Cubic,q0:vec4<f32>,dq:vec4<f32>,pos:vec3<f32>,t:f32)->f32{
 let q=q0+dq*(t*t*(3.0-2.0*t));
 let axis=vec3<f32>(2.0*(q.x*q.z+q.w*q.y),2.0*(q.y*q.z-q.w*q.x),
                    dot(q,q)-2.0*(q.x*q.x+q.y*q.y));
 return dot(pos-cubic_value(curve,t),axis);
}
// Keep the CPU fork baker and live evaluator on the same bounded bracket.
fn fork_parameter(c:TubeCurve,curve:Cubic,pos:vec3<f32>,seed:f32)->f32{
 let dq=select(c.q1,-c.q1,dot(c.q0,c.q1)<0.0)-c.q0;
 let tolerance=1e-6*max(c.span,1e-4);
 var a=seed;
 var fa=fork_plane(curve,c.q0,dq,pos,a);
 if abs(fa)<=tolerance{return a;}
 var b=select(0.0,1.0,fa>0.0);
 var fb=fork_plane(curve,c.q0,dq,pos,b);
 if (fa>0.0)==(fb>0.0)||abs(fb)<=tolerance{return b;}
 for(var i=0u;i<12u;i++){
  let t=mix(a,b,fa/(fa-fb));
  let h=fork_plane(curve,c.q0,dq,pos,t);
  if abs(h)<=tolerance||abs(b-a)<=1e-6{return t;}
  if (h>0.0)!=(fb>0.0){a=b;fa=fb;}else{fa*=0.5;}
  b=t;fb=h;
 }
 return mix(a,b,fa/(fa-fb));
}
fn fork_distance(c:TubeCurve,pos:vec3<f32>,seed:f32)->ForkDistance{
 let curve=tube_center(c);
 // Chord projection supplies a second seed for long, almost straight spans.
 let chord=c.b.xyz-c.a.xyz;
 let guess=clamp(dot(pos-c.a.xyz,chord)/max(dot(chord,chord),1e-12),0.0,1.0);
 let t=fork_parameter(c,curve,pos,mix(seed,guess,0.75));
 let frame=tube_frame(c,t);
 let axis=rotate_point(vec3<f32>(0.0,0.0,1.0),frame.q);
 let delta=pos-cubic_value(curve,t);
 let h=dot(delta,axis);
 let radial=delta-axis*h;
 let length_r=length(radial);
 let r=tube_radius(c,t);
 var n=rotate_point(vec3<f32>(1.0,0.0,0.0),frame.q);
 if length_r>1e-7 {n=radial/length_r;}
 let dt=cubic_derivative(curve,t)+r.y*n+r.x*cross(frame.omega,n);
 let side_normal=cross(cross(axis,n),dt);
 if dot(side_normal,side_normal)>1e-12 {n=normalize(side_normal);}
 let side=length_r-r.x;
 if t<0.00001 && -h>side {return ForkDistance(-h,-axis,t,true);}
 if t>0.99999 && h>side {return ForkDistance(h,axis,t,true);}
 return ForkDistance(side,n,t,false);
}
struct ForkSurface { pos:vec3<f32>, normal:vec3<f32>, valid:bool }
fn fork_vec(at:u32)->vec3<f32>{
 return bitcast<vec3<f32>>(vec3<u32>(palette[at],palette[at+1u],palette[at+2u]));
}
fn fork_link_near(at:u32,pos:vec3<f32>,radius:f32)->bool{
 let reach=bitcast<f32>(palette[at+7u])+radius;
 let delta=pos-fork_vec(at+4u);
 if dot(delta,delta)>reach*reach{return false;}
 let lo=fork_vec(at+8u);let hi=fork_vec(at+11u);
 let gap=max(max(lo-pos,pos-hi),vec3<f32>(0.0));
 return dot(gap,gap)<=radius*radius;
}
fn fork_ring_near(d:u32,center:vec3<f32>,radius:f32,margin:f32)->bool{
 let table=palette[254u];
 if table==0u||margin<=0.0{return false;}
 let row=table+2u*((d-256u)/24u);
 let first=palette[row];let links=palette[row+1u];
 for(var j=0u;j<links;j++){
  if fork_link_near(first+14u*j,center,radius+margin){return true;}
 }
 return false;
}
// Project the two exposed source patches onto the same local smooth-min
// envelope. Interior source samples are discarded.
fn fork_surface(d:u32,own:TubeCurve,t:f32,pos:vec3<f32>,normal:vec3<f32>)->ForkSurface{
 let table=palette[254u];
 if table==0u || own.margin<=0.0 {return ForkSurface(pos,normal,true);}
 let row=table+2u*((d-256u)/24u);
 let first=palette[row];let count_links=palette[row+1u];
 var x=pos;var n=normal;
 for(var j=0u;j<count_links;j++){
  let at=first+14u*j;
  let k0=bitcast<f32>(palette[at+3u]);
  if !fork_link_near(at,x,0.0){continue;}
  let other=tube_curve(palette[at]);
  let hit=fork_distance(other,x,bitcast<f32>(palette[at+1u]));
  let child_t=select(hit.t,t,palette[at+2u]==1u);
  let child_span=select(other.span,own.span,palette[at+2u]==1u);
  // No bulge at the shared ring. Fade the rounded envelope in as the
  // arm departs and out at a span boundary; retain ordinary union clipping.
  let child_dist=child_t*child_span;
  let k=k0*smoothstep(0.0,2.0*k0,child_dist)*
       smoothstep(0.0,2.0*k0,(1.0-child_t)*child_span);
  if hit.value < -max(k*0.12,0.000001) {
   return ForkSurface(x,n,false);
  }
  if hit.cap || k<1e-7 || hit.value>=k {continue;}
  let h=clamp(0.5+0.5*hit.value/k,0.0,1.0);
  let grad=mix(hit.normal,n,h);
  if dot(grad,grad)<0.04{continue;}
  // Equal increments of both plane distances preserve h along the bisector.
  let bisector=n+hit.normal;
  let rise=k*(1.0-h)*(1.0-h);
  let norm2=max(dot(bisector,bisector),1e-12);
  x+=bisector*min(2.0*rise/norm2,k*inverseSqrt(norm2));
  n=normalize(grad);
 }
 // Multiple adjacent forks must still respect the expanded domain bound.
 let displacement=x-pos;let l=length(displacement);
 if l>own.margin{x=pos+displacement*(own.margin/l);}
 return ForkSurface(x,n,true);
}
// Sparse 4x8 parameter-space polynomial cells. The table contains only
// validated correction coefficients, no final surface positions.
fn baked_fork_corner(at:u32,margin:f32)->vec4<f32>{
 let xy=unpack2x16snorm(palette[at]);
 let z=unpack2x16snorm(palette[at+1u]).x;
 return vec4<f32>(vec3<f32>(xy,z)*margin,f32(palette[at+1u]>>16u));
}
fn fork_surface_cached(d:u32,own:TubeCurve,t:f32,f:f32,pos:vec3<f32>,normal:vec3<f32>)->ForkSurface{
 let table=palette[253u];
 if table!=0u&&own.margin>0.0{
  let row=table+3u*((d-256u)/24u);
  let uv=vec2<f32>(clamp(t,0.0,1.0)*4.0,clamp(f,0.0,1.0)*8.0);
  let cell=min(vec2<u32>(uv),vec2<u32>(3u,7u));
  let local=uv-vec2<f32>(cell);
  let bit=1u<<(cell.y*4u+cell.x);
  if (palette[row+2u]&bit)!=0u{return ForkSurface(pos,normal,true);}
  let mask=palette[row+1u];
  if (mask&bit)!=0u{
   let at=palette[row]+8u*countOneBits(mask&(bit-1u));
   let a=baked_fork_corner(at,own.margin);let b=baked_fork_corner(at+2u,own.margin);
   let c=baked_fork_corner(at+4u,own.margin);let e=baked_fork_corner(at+6u,own.margin);
   let delta=mix(mix(a.xyz,b.xyz,local.x),mix(c.xyz,e.xyz,local.x),local.y);
   let n=mix(mix(oct_decode(u32(a.w)),oct_decode(u32(b.w)),local.x),
             mix(oct_decode(u32(c.w)),oct_decode(u32(e.w)),local.x),local.y);
   if dot(n,n)>1e-12{return ForkSurface(pos+delta,normalize(n),true);}
  }
 }
 return fork_surface(d,own,t,pos,normal);
}
fn cylinder_sample(d: u32, id: u32, check_mask: bool) -> LocalSample {
    let t = f32((id*0xc13fa9a9u+palette[d+21u]) >> 8u) / 16777216.0;
    let f = f32((id*0x91e10da5u+palette[d+22u]) >> 8u) / 16777216.0;
    return cylinder_at(d,t,f,check_mask,true);
}

// Explicit surface coordinates for native sampling; legacy area sampling
// uses the exact same sequence and parameter remapping as before.
fn cylinder_base_at(d:u32, axial:f32, f:f32, check_mask:bool, area_sampling:bool)->LocalSample{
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
        let frame=tube_frame(c,t);
        let radial=rotate_point(ring,frame.q);
        let angular=rotate_point(cross_section,frame.q);
        let r=tube_radius(c,t);
        pos=cubic_value(center,t)+r.x*radial;
        let dt=cubic_derivative(center,t)+r.y*radial+r.x*cross(frame.omega,radial);
        let n=cross(angular,dt);
        normal=radial;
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
    if check_mask { valid = valid && mask_coverage(owner, params); }
    return LocalSample(pos, 0u, vec3(0.), valid, owner, params);
}

// Camera-only early rejection before the expensive fork solve.
fn finish_cylinder(d:u32,s:LocalSample)->LocalSample{
 var sample_result=s;
 if NATIVE_CYLINDERS && s.valid && palette[d+12u]==4u{
  let c=tube_curve(d);
  if c.margin>0.0{
   let joined=fork_surface_cached(d,c,s.bary.x,s.bary.y,s.pos,oct_decode(s.descriptor>>16u));
   sample_result.pos=joined.pos;sample_result.valid=joined.valid;
   sample_result.descriptor=d|(oct_encode(joined.normal)<<16u);
  }
 }
 return sample_result;
}
fn cylinder_at(d:u32,axial:f32,f:f32,check_mask:bool,area_sampling:bool)->LocalSample{
 return finish_cylinder(d,cylinder_base_at(d,axial,f,check_mask,area_sampling));
}
// Power-basis center and radius share a Horner evaluation and derivative.
struct TubePower {
 a:vec4<f32>, b:vec4<f32>, c:vec4<f32>, d:vec4<f32>, end_radius:f32,
}
fn native_power(d:u32)->TubePower{
 let at=palette[d+20u];
 return TubePower(cylinder_end(d),cylinder_end(at),cylinder_end(at+4u),cylinder_end(at+8u),
                  bitcast<f32>(palette[d+7u]));
}
fn native_value(c:TubePower,t:f32)->vec4<f32>{
 let value=((c.d*t+c.c)*t+c.b)*t+c.a;
 return vec4<f32>(value.xyz,clamp(value.w,min(c.a.w,c.end_radius),max(c.a.w,c.end_radius)));
}
fn native_derivative(c:TubePower,t:f32)->vec4<f32>{
 return (3.0*c.d*t+2.0*c.c)*t+c.b;
}
struct TubeBasis {
 x0:vec4<f32>, x1:vec4<f32>, x2:vec4<f32>,
 y0:vec4<f32>, y1:vec4<f32>, y2:vec4<f32>,
}
fn native_surface_at(d:u32)->u32{
 if !NATIVE_SURFACE{return 0u;}
 return palette[d+23u];
}
fn native_basis(at:u32)->TubeBasis{
 return TubeBasis(cylinder_end(at),cylinder_end(at+4u),cylinder_end(at+8u),
                  cylinder_end(at+12u),cylinder_end(at+16u),cylinder_end(at+20u));
}
fn native_frame_s(t:f32)->f32{return t*t*(3.0-2.0*t);}
fn native_frame_den(b:TubeBasis,s:f32)->f32{return (b.x2.w*s+b.x1.w)*s+b.x0.w;}
fn native_frame_axes(b:TubeBasis,s:f32,inv:f32)->mat2x3<f32>{
 return mat2x3<f32>(((b.x2.xyz*s+b.x1.xyz)*s+b.x0.xyz)*inv,
                   ((b.y2.xyz*s+b.y1.xyz)*s+b.y0.xyz)*inv);
}
fn native_margin(d:u32)->f32{
 return bitcast<f32>(palette[palette[255u]+4u*((d-256u)/24u)+3u]);
}
struct NativeSurface { power:TubePower, basis:TubeBasis, margin:f32 }
fn native_surface(d:u32,at:u32)->NativeSurface{
 return NativeSurface(native_power(d),native_basis(at),native_margin(d));
}
struct NativePolynomial { value:vec4<f32>, derivative:vec4<f32> }
fn native_polynomial(c:TubeCurve,d:u32,t:f32)->NativePolynomial{
 if (NATIVE_FAST||NATIVE_SURFACE)&&palette[d+20u]!=0u{
  let power=native_power(d);
  return NativePolynomial(native_value(power,t),native_derivative(power,t));
 }
 let axis=tube_center(c);let r=tube_radius(c,t);
 return NativePolynomial(vec4<f32>(cubic_value(axis,t),r.x),vec4<f32>(cubic_derivative(axis,t),r.y));
}
// Center, frame and differential are shared by angular sites.
struct NativeRing {
 center:vec3<f32>, velocity:vec3<f32>, ex:vec3<f32>, ey:vec3<f32>,
 omega:vec3<f32>, radius:vec2<f32>, t:f32, linked:u32,
 dx:vec3<f32>, dy:vec3<f32>,
 // Homogeneous camera-space coefficients, filled once per ring.
 screen_center:vec3<f32>, screen_x:vec3<f32>, screen_y:vec3<f32>, screen_mask:u32,
}
fn native_ring_frame(c:TubeCurve,t:f32,poly:NativePolynomial,linked:bool)->NativeRing{
 let frame=tube_frame(c,t);
 let ex=rotate_point(vec3<f32>(1.0,0.0,0.0),frame.q);
 let ey=rotate_point(vec3<f32>(0.0,1.0,0.0),frame.q);
 let zero=vec3<f32>(0.0);
 var r=NativeRing(poly.value.xyz,poly.derivative.xyz,ex,ey,frame.omega,
                  vec2<f32>(poly.value.w,poly.derivative.w),t,u32(linked),zero,zero,zero,zero,zero,0u);
 if NATIVE_SURFACE&&!linked{
  r.dx=r.radius.y*ex+r.radius.x*cross(frame.omega,ex);
  r.dy=r.radius.y*ey+r.radius.x*cross(frame.omega,ey);
 }
 return r;
}
fn native_ring(d:u32,t:f32,at:u32,surface:NativeSurface)->NativeRing{
 if at==0u{
  let c=tube_curve(d);
  let poly=native_polynomial(c,d,t);
  return native_ring_frame(c,t,poly,fork_ring_near(d,poly.value.xyz,poly.value.w,c.margin));
 }
 let value=native_value(surface.power,t);
 let derivative=native_derivative(surface.power,t);
 // Baked fork corrections use the reference frame and normal.
 if fork_ring_near(d,value.xyz,value.w,surface.margin){
  return native_ring_frame(tube_curve(d),t,NativePolynomial(value,derivative),true);
 }
 let b=surface.basis;
 let s=native_frame_s(t);
 let inv=1.0/native_frame_den(b,s);
 let axes=native_frame_axes(b,s,inv);
 let omega=vec3<f32>(b.y0.w,b.y1.w,b.y2.w)*(6.0*t*(1.0-t)*inv);
 let spin=value.w*omega;
 let dx=derivative.w*axes[0]+cross(spin,axes[0]);
 let dy=derivative.w*axes[1]+cross(spin,axes[1]);
 let zero=vec3<f32>(0.0);
 return NativeRing(value.xyz,derivative.xyz,axes[0],axes[1],omega,
                   vec2<f32>(value.w,derivative.w),t,0u,dx,dy,zero,zero,zero,0u);
}
fn native_ring_normal(r:NativeRing,radial:vec3<f32>,cs:vec2<f32>)->vec3<f32>{
 var angular:vec3<f32>;
 var dt:vec3<f32>;
 if NATIVE_SURFACE&&r.linked==0u{
  angular=r.ey*cs.x-r.ex*cs.y;
  dt=r.velocity+r.dx*cs.x+r.dy*cs.y;
 }else{
  angular=cross(cross(r.ex,r.ey),radial);
  dt=r.velocity+r.radius.y*radial+r.radius.x*cross(r.omega,radial);
 }
 let n=cross(angular,dt);
 if dot(n,n)>1e-14{return normalize(n);}
 return radial;
}
fn native_ring_t(i:u32,n:u32,uv0:vec2<f32>,uv1:vec2<f32>)->f32{
 return mix(uv0.x,uv1.x,(f32(i)+0.5)/f32(n));
}
fn native_ring_f(i:u32,n:u32,row:u32,uv0:vec2<f32>,uv1:vec2<f32>)->f32{
 let phase=select(0.25,0.75,(row&1u)!=0u);
 return mix(uv0.y,uv1.y,(f32(i)+phase)/f32(n));
}
fn native_camera_sample(d:u32,uv:vec2<f32>,job:Job)->LocalSample{
 var s=cylinder_base_at(d,uv.x,uv.y,false,false);
 // A fork can move the base sample by at most its stored margin.
 // Wind uses a nonlinear deformation; fail open in that case.
 if palette[d+12u]==4u{
  let c=tube_curve(d);
  if c.margin>0.0&&all(job.wind.xy==vec2<f32>(0.0))&&job.wind.w==0.0{
   let q=world_point(s.pos,job);
   let e=vec3<f32>(c.margin*job.origin_scale.w+0.00001);
   if !visible(Block(q-e,d,q+e,1u)){s.valid=false;return s;}
  }
 }
 return finish_cylinder(d,s);
}
// Position-only probes: no fork solve, normal encoding or texture read.
fn native_probe(d:u32,uv:vec2<f32>)->vec3<f32>{
 let a=cylinder_end(d);let b=cylinder_end(d+4u);
 let kind=palette[d+12u];
 let t=uv.x;let theta=uv.y*6.28318530718;
 let ring=vec3<f32>(cos(theta),sin(theta),0.0);
 if kind==4u{
  let c=tube_curve(d);
  let value=native_polynomial(c,d,t).value;
  return value.xyz+value.w*rotate_point(ring,tube_frame(c,t).q);
 }
 if kind==3u{
  let z=sin((t-0.5)*3.14159265359);
  return a.xyz+a.w*vec3<f32>(ring.xy*sqrt(max(1.0-z*z,0.0)),z);
 }
 if kind==1u||kind==2u{
  let start=kind==1u;
  let end_ring=select(b,a,start);
  return end_ring.xyz+rotate_point(ring,cylinder_frame(select(d+10u,d+8u,start)))*(end_ring.w*t);
 }
 return mix(a.xyz+a.w*rotate_point(ring,cylinder_frame(d+8u)),
            b.xyz+b.w*rotate_point(ring,cylinder_frame(d+10u)),t);
}
fn native_lengths(d:u32)->vec2<f32>{
 if NATIVE_SURFACE&&palette[250u]!=0u{
  let i=palette[250u]+2u*((d-256u)/24u);
  return bitcast<vec2<f32>>(vec2<u32>(palette[i],palette[i+1u]));
 }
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
  // Upper bounds from the cubic derivative control vectors and unit-frame turn.
  let center_speed=max(max(length(ax.da),length(ax.db)),length(3.0*(ax.b-ax.a)-ax.da-ax.db));
  let cosine=clamp(abs(dot(c.q0,c.q1)),0.0,1.0);
  let turn=2.0*sqrt(max(0.0,1.0-cosine*cosine));
  let da=c.slope.x*c.span;let db=c.slope.y*c.span;
  let radial_speed=max(max(abs(da),abs(db)),abs(3.0*(c.b.w-c.a.w)-da-db))+3.0*r*turn;
  return vec2<f32>(center_speed+radial_speed,6.28318531*r);
 }
 let q0=cylinder_frame(d+8u);let q1=cylinder_frame(d+10u);
 let cosine=clamp(dot(q0,q1),-1.0,1.0);
 let turn=2.0*sqrt(max(1.0-cosine*cosine,0.0));
 return vec2<f32>(length(b.xyz-a.xyz)+abs(b.w-a.w)+min(a.w,b.w)*turn,
                   6.28318531*max(a.w,b.w));
}
// Conservative bounds use the cubic center hull, endpoint radii, and
// the maximum displacement of the frame over the parameter interval.
fn native_patch_bounds(b:Block,uv0:vec2<f32>,uv1:vec2<f32>)->Block{
 let d=b.start;
 let kind=palette[d+12u];
 if kind==4u{
  // Import already bounded the complete Bezier hull, taper and fork margin.
  if all(uv0==vec2<f32>(0.0))&&all(uv1==vec2<f32>(1.0)){return b;}
  let at=native_surface_at(d);
  var curve:TubeCurve;
  var center_bound:mat2x3<f32>;
  var radii:vec2<f32>;
  var margin:f32;
  if at!=0u{
   let power=native_power(d);
   let a=native_value(power,uv0.x);
   let b=native_value(power,uv1.x);
   let k=(uv1.x-uv0.x)/3.0;
   let x=a.xyz+native_derivative(power,uv0.x).xyz*k;
   let y=b.xyz-native_derivative(power,uv1.x).xyz*k;
   center_bound=mat2x3<f32>(min(min(a.xyz,b.xyz),min(x,y)),max(max(a.xyz,b.xyz),max(x,y)));
   radii=vec2<f32>(a.w,b.w);
   margin=native_margin(d);
  }else{
   curve=tube_curve(d);
   center_bound=cubic_bounds(tube_center(curve),uv0.x,uv1.x);
   radii=vec2<f32>(tube_radius(curve,uv0.x).x,tube_radius(curve,uv1.x).x);
   margin=curve.margin;
  }
  let radius=max(radii.x,radii.y);
  var lo=center_bound[0]-vec3<f32>(radius);
  var hi=center_bound[1]+vec3<f32>(radius);
  if uv1.y-uv0.y<0.99999{
   let theta=(uv0.y+uv1.y)*3.14159265359;
   let cs=vec2<f32>(cos(theta),sin(theta));
   let mid=(uv0.x+uv1.x)*0.5;
   var u:vec3<f32>;
   var frame_reach:f32;
   if at!=0u{
    let basis=native_basis(at);
    let s=native_frame_s(mid);
    let h=native_frame_den(basis,s);
    u=native_frame_axes(basis,s,1.0/h)*cs;
    let s0=native_frame_s(uv0.x);
    let s1=native_frame_s(uv1.x);
    // Twice the area of the quaternion parallelogram, normalized at
    // both ends, gives the maximum chord displacement of a unit axis.
    let spin=length(vec3<f32>(basis.y0.w,basis.y1.w,basis.y2.w));
    frame_reach=spin*max((s-s0)*inverseSqrt(h*native_frame_den(basis,s0)),
                         (s1-s)*inverseSqrt(h*native_frame_den(basis,s1)));
   }else{
    let q=tube_frame(curve,mid).q;
    u=rotate_point(vec3<f32>(cs,0.0),q);
    let q0=tube_frame(curve,uv0.x).q;let q1=tube_frame(curve,uv1.x).q;
    let cosine=clamp(min(abs(dot(q,q0)),abs(dot(q,q1))),0.0,1.0);
    frame_reach=2.0*sqrt(max(0.0,1.0-cosine*cosine));
   }
   let angular_reach=2.0*sin((uv1.y-uv0.y)*1.57079632679);
   let reach=radius*min(2.0,frame_reach+angular_reach);
   lo=max(lo,center_bound[0]+min(u*radii.x,u*radii.y)-vec3<f32>(reach));
   hi=min(hi,center_bound[1]+max(u*radii.x,u*radii.y)+vec3<f32>(reach));
  }
  return Block(lo-vec3<f32>(margin+0.0001),d,hi+vec3<f32>(margin+0.0001),1u);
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
// Clip in homogeneous camera space before division by depth.
fn native_clip_edge(a:vec3<f32>,b:vec3<f32>)->f32{
 let mid=p.screen.xy*0.5+p.atmosphere.zw+f32(p.flags.z);
 let limit=vec2<f32>(padded());
 let a0=array<f32,5>(a.z-p.eye_near.w,a.x+mid.x*a.z,(limit.x-mid.x)*a.z-a.x,
                    a.y+mid.y*a.z,(limit.y-mid.y)*a.z-a.y);
 let b0=array<f32,5>(b.z-p.eye_near.w,b.x+mid.x*b.z,(limit.x-mid.x)*b.z-b.x,
                    b.y+mid.y*b.z,(limit.y-mid.y)*b.z-b.y);
 var lo=0.0;var hi=1.0;
 for(var k=0u;k<5u;k++){
  let x=a0[k];let y=b0[k];
  if x<0.0&&y<0.0{return 0.0;}
  if x<0.0{lo=max(lo,x/(x-y));}
  if y<0.0{hi=min(hi,x/(x-y));}
 }
 if lo>=hi{return 0.0;}
 let u=mix(a,b,lo);let w=mix(a,b,hi);
 return length(w.xy/max(w.z,p.eye_near.w)-u.xy/max(u.z,p.eye_near.w));
}
fn native_camera_vector(v:vec3<f32>)->vec3<f32>{
 return vec3<f32>(dot(v,p.right.xyz)*p.right.w,-dot(v,p.up.xyz)*p.screen.z,dot(v,p.forward.xyz));
}
fn native_rigid(job:Job)->bool{
 return all(job.wind.xy==vec2<f32>(0.0))&&job.wind.w==0.0;
}
struct NativeCamera { linear:mat3x3<f32>, origin:vec3<f32>, anchor:vec3<f32> }
fn native_camera_transform(job:Job,anchor:vec3<f32>)->NativeCamera{
 let inverse=vec4<f32>(-job.rotation.xyz,job.rotation.w);
 let scale=job.origin_scale.w;
 let x=rotate_point(p.right.xyz,inverse)*(scale*p.right.w);
 let y=rotate_point(p.up.xyz,inverse)*(-scale*p.screen.z);
 let z=rotate_point(p.forward.xyz,inverse)*scale;
 // Rebase at the span start before scaling by focal length.
 return NativeCamera(transpose(mat3x3<f32>(x,y,z)),native_camera_vector(world_point(anchor,job)),anchor);
}
fn native_camera_coefficients(view:NativeCamera,center:vec3<f32>,radius:f32,axes:mat2x3<f32>)->mat3x3<f32>{
 return mat3x3<f32>(view.origin+view.linear*(center-view.anchor),
                   view.linear*(radius*axes[0]),view.linear*(radius*axes[1]));
}
fn native_probe_camera(pos:vec3<f32>,job:Job)->vec3<f32>{
 return native_camera_vector(deform_wind(world_point(pos,job),0u,job));
}
fn native_surface_probes(surface:NativeSurface,uv0:vec2<f32>,uv1:vec2<f32>,job:Job)->array<vec3<f32>,9>{
 let rigid=native_rigid(job);
 var view:NativeCamera;
 if rigid{view=native_camera_transform(job,surface.power.a.xyz);}
 var angles:array<vec2<f32>,3>;
 for(var y=0u;y<3u;y++){
  let theta=mix(uv0.y,uv1.y,f32(y)*0.5)*6.28318530718;
  angles[y]=vec2<f32>(cos(theta),sin(theta));
 }
 var q:array<vec3<f32>,9>;
 for(var x=0u;x<3u;x++){
  let t=mix(uv0.x,uv1.x,f32(x)*0.5);
  let value=native_value(surface.power,t);
  let s=native_frame_s(t);
  let axes=native_frame_axes(surface.basis,s,1.0/native_frame_den(surface.basis,s));
  if rigid{
   let projected=native_camera_coefficients(view,value.xyz,value.w,axes);
   for(var y=0u;y<3u;y++){
    q[y*3u+x]=projected*vec3<f32>(1.0,angles[y]);
   }
  }else{
   for(var y=0u;y<3u;y++){
    q[y*3u+x]=native_probe_camera(value.xyz+value.w*(axes*angles[y]),job);
   }
  }
 }
 return q;
}
// Bound the projected AABB about its projected center without projecting
// eight corners. For an offset v, the horizontal screen displacement is
// dot(fx*right - projected_x*forward, v) / (z + dot(forward,v)).
// Both signs of the numerator's support are attained at box corners.
struct NativeFootprint { center:vec2<f32>, inner:vec2<f32>, outer:vec2<f32> }
fn native_footprint(b:Block,zmin:f32)->NativeFootprint{
 let c=(b.lo+b.hi)*0.5;
 let e=(b.hi-b.lo)*0.5;
 let z=dot(c,p.forward.xyz);
 let xy=vec2<f32>(dot(c,p.right.xyz)*p.right.w,-dot(c,p.up.xyz)*p.screen.z)/z;
 let reach=vec2<f32>(dot(abs(p.right.xyz*p.right.w-p.forward.xyz*xy.x),e),
                     dot(abs(-p.up.xyz*p.screen.z-p.forward.xyz*xy.y),e));
 let zmax=z+dot(abs(p.forward.xyz),e);
 let center=p.screen.xy*0.5+p.atmosphere.zw+f32(p.flags.z)+xy;
 let slack=vec2<f32>(0.01)+4e-6*(abs(center)+abs(xy)+p.screen.xy);
 return NativeFootprint(center,reach/zmax-slack,reach/zmin+slack);
}
fn native_small_candidate(b:Block,zmin:f32)->bool{
 let e=b.hi-b.lo;
 return zmin>p.eye_near.w+0.001&&max(max(e.x,e.y),e.z)*max(p.right.w,p.screen.z)<12.0*zmin;
}
fn native_rect(b:Block)->vec2<f32>{
 if near_depth(b)<=p.eye_near.w{return vec2<f32>(padded());}
 var lo=vec2<f32>(1e20);var hi=vec2<f32>(-1e20);
 for(var i=0u;i<8u;i++){
  let q=vec3<f32>(select(b.lo.x,b.hi.x,(i&1u)!=0u),select(b.lo.y,b.hi.y,(i&2u)!=0u),select(b.lo.z,b.hi.z,(i&4u)!=0u));
  let xy=projected_pixel(q,dot(q,p.forward.xyz));
  lo=min(lo,xy);hi=max(hi,xy);
 }
 let limit=vec2<f32>(padded());
 return max(clamp(hi+1.0,vec2<f32>(0.0),limit)-clamp(lo-1.0,vec2<f32>(0.0),limit),vec2<f32>(1.0));
}
fn native_limit_grid(n:vec2<u32>,limit:u32)->vec2<u32>{
 if limit==0u||any(n==vec2<u32>(0u)){return vec2<u32>(0u);}
 if n.x*n.y<=limit{return n;}
 let factor=sqrt(f32(limit)/f32(n.x*n.y));
 var g=max(vec2<u32>(floor(vec2<f32>(n)*factor)),vec2<u32>(1u));
 if g.x*g.y>limit{
  if g.x>=g.y{g.x=max(1u,limit/g.y);}else{g.y=max(1u,limit/g.x);}
 }
 return g;
}
fn native_camera_grid(b:Block,job:Job,uv0:vec2<f32>,uv1:vec2<f32>,occlusion:bool)->vec2<u32>{
 let bound=native_swept(native_patch_bounds(b,uv0,uv1),job);
 if !visible(bound){return vec2<u32>(0u);}
 if occlusion&&p.up.w>0.5&&p.flags.y!=0u&&covered(bound){return vec2<u32>(0u);}
 let step=max(p.lighting.z,0.15);
 let zmin=near_depth(bound);
 if job.band>=2u&&native_small_candidate(bound,zmin){
  let footprint=native_footprint(bound,zmin);
  if all(footprint.outer<vec2<f32>(5.0)){
   // The existing 12 px LOD test is certain. If even the inscribed
   // rectangle accommodates the grid, its exact area cannot limit it.
   let limit=vec2<f32>(padded());
   let lower=max(clamp(footprint.center+footprint.inner+1.0,vec2<f32>(0.0),limit)-
                 clamp(footprint.center-footprint.inner-1.0,vec2<f32>(0.0),limit),vec2<f32>(1.0));
   let min_cap=u32(clamp(ceil(4.0*lower.x*lower.y/(step*step)),4.0,65536.0));
   let lengths=native_lengths(b.start)*(uv1-uv0)*job.origin_scale.w;
   let grid=native_grid_dims(lengths,1.5*max(p.right.w,p.screen.z)/max(zmin,0.0001),step);
   if grid.x*grid.y<=min_cap{return grid;}
  }
 }
 let rect=native_rect(bound);
 let cap=u32(clamp(ceil(4.0*rect.x*rect.y/(step*step)),4.0,65536.0));
 if max(rect.x,rect.y)<=12.0&&near_depth(bound)>p.eye_near.w{
  let lengths=native_lengths(b.start)*(uv1-uv0)*job.origin_scale.w;
  return native_limit_grid(native_grid_dims(lengths,native_pixel_scale(bound),step),cap);
 }
 var q:array<vec3<f32>,9>;
 let at=native_surface_at(b.start);
 if at!=0u{
  q=native_surface_probes(native_surface(b.start,at),uv0,uv1,job);
 }else{
  for(var y=0u;y<3u;y++){
   for(var x=0u;x<3u;x++){
    let uv=mix(uv0,uv1,vec2<f32>(f32(x),f32(y))*0.5);
    q[y*3u+x]=native_probe_camera(native_probe(b.start,uv),job);
   }
  }
 }
 var extent=vec2<f32>(0.0);
 for(var i=0u;i<3u;i++){
  extent.x=max(extent.x,native_clip_edge(q[i*3u],q[i*3u+1u])+native_clip_edge(q[i*3u+1u],q[i*3u+2u]));
  extent.y=max(extent.y,native_clip_edge(q[i],q[i+3u])+native_clip_edge(q[i+3u],q[i+6u]));
 }
 // Curved interiors may intersect the view even when probe edges miss.
 if max(extent.x,extent.y)<0.001{
  let lengths=native_lengths(b.start)*(uv1-uv0)*job.origin_scale.w;
  return native_limit_grid(native_grid_dims(lengths,native_pixel_scale(bound),step),min(cap,256u));
 }
 let diagonal=length(rect);
 let n=vec2<u32>(clamp(ceil(min(extent*1.35+vec2<f32>(2.0),vec2<f32>(2.0*diagonal))/step),vec2<f32>(1.0),vec2<f32>(2048.0)));
 return native_limit_grid(n,cap);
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
