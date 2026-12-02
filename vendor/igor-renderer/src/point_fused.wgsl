// Appended to the shared camera geometry and recipe code. Binding 7 is
// the packed winner buffer in this module, not the shadow map.
// Invert both words so a zero-cleared buffer and atomicMax implement
// exactly the baseline's lexicographic minimum (depth, owner).
fn fused_key(depth:u32,owner:u32)->u64{
 return (u64(~depth)<<32u)|u64(~owner);
}
// 0: unsupported footprint, 1: not fully hidden, 2: fully hidden.
// Work on the live winner buffer, including winners in the current band.
// Preserve all equal-depth candidates and fail open near the near plane.
fn live_small_occlusion(b:Block)->u32{
 let near=near_depth(b);
 if near<=p.eye_near.w+0.001{return 0u;}
 let key=bitcast<u32>(max(p.eye_near.w,near-0.0001*max(1.0,abs(near))));
 var lo=vec2<f32>(1e30);var hi=vec2<f32>(-1e30);
 for(var k=0u;k<8u;k++){
  let q=vec3<f32>(select(b.lo.x,b.hi.x,(k&1u)!=0u),select(b.lo.y,b.hi.y,(k&2u)!=0u),select(b.lo.z,b.hi.z,(k&4u)!=0u));
  let z=dot(q,p.forward.xyz);
  if z<=p.eye_near.w{return 0u;}
  let xy=projected_pixel(q,z);
  lo=min(lo,xy);hi=max(hi,xy);
 }
 let upper=vec2<f32>(padded()-1u);
 // A full pixel of margin guards projection rounding at pixel boundaries.
 let a=vec2<u32>(clamp(floor(lo-1.0),vec2<f32>(0.0),upper));
 let e=vec2<u32>(clamp(ceil(hi+1.0),vec2<f32>(0.0),upper));
 if (e.x-a.x+1u)*(e.y-a.y+1u)>16u{return 0u;}
 for(var y=a.y;y<=e.y;y++){for(var x=a.x;x<=e.x;x++){
  let d=winner_depth_bits(atomicLoad(&fused_keys[index(vec2<u32>(x,y))]));
  if d>=key{return 1u;}
 }}
 return 2u;
}
// Share the exact live-depth test and defer tube normal evaluation.
// In recurrent compact mode, preserve subpixel coordinates in the same
// 64 bits: inverted depth24 | fractional XY12 | oct12 | RGB565.
// Depth comparisons ignore fractional bits. Other paths retain depth32.
fn winner_depth_bits(key:u64)->u32{
 let d=~u32(key>>32u);
 if NATIVE_SUBPIXEL&&key!=u64(0u){return (d&0xffffff00u)|128u;}
 return d;
}
fn winner_depth_rank(depth:u32)->u32{
 return select(~depth,(~depth)&0xffffff00u,NATIVE_SUBPIXEL);
}
fn winner_previous_rank(key:u64)->u32{
 return select(u32(key>>32u),u32(key>>32u)&0xffffff00u,NATIVE_SUBPIXEL);
}
// In moving repair frames each fine word is a 4x4 dirty bitmask.
// Coarse words carry conservative maximum depth only for clean tiles.
fn repair_mask_on()->bool{return NATIVE_COMPACT&&p.flags.w==1u;}
fn repair_dirty(q:vec2<u32>)->bool{
 let tile=q/4u;
 let bit=(q.x&3u)+4u*(q.y&3u);
 return (atomicLoad(&pixels[fine_base()+tile.x+tile.y*fine_dims().x])&(1u<<bit))!=0u;
}
// A clean tile may still hide a genuinely new, closer surface. Skip
// only if the entire conservative bound is behind valid history.
fn repair_needed(b:Block)->bool{
 if !repair_mask_on(){return true;}
 let near=near_depth(b);
 if near<=p.eye_near.w+0.001{return true;}
 var lo=vec2<f32>(1e20);var hi=vec2<f32>(-1e20);
 for(var k=0u;k<8u;k++){
  let q=vec3<f32>(select(b.lo.x,b.hi.x,(k&1u)!=0u),select(b.lo.y,b.hi.y,(k&2u)!=0u),select(b.lo.z,b.hi.z,(k&4u)!=0u));
  let z=dot(q,p.forward.xyz);
  if z<=p.eye_near.w{return true;}
  let xy=projected_pixel(q,z);
  lo=min(lo,xy);hi=max(hi,xy);
 }
 let upper=vec2<f32>(padded()-1u);
 let a=vec2<u32>(clamp(floor(lo-1.0),vec2<f32>(0.0),upper))/16u;
 let e=vec2<u32>(clamp(ceil(hi+1.0),vec2<f32>(0.0),upper))/16u;
 if (e.x-a.x+1u)*(e.y-a.y+1u)>64u{return true;}
 let threshold=bitcast<u32>(max(p.eye_near.w,near-0.002*max(near,0.01)));
 for(var y=a.y;y<=e.y;y++){for(var x=a.x;x<=e.x;x++){
  if atomicLoad(&pixels[coarse_base()+x+y*coarse_dims().x])>=threshold{return true;}
 }}
 return false;
}
// Second layer has an independent coherent 64-bit winner plane.
fn hidden_peel_on()->bool{return NATIVE_LAYERS&&(u32(p.atmosphere.y)&4096u)!=0u;}
struct FusedProjection { at:u32, depth:u32, previous:u64, valid:bool, fraction:vec2<f32> }
fn fused_project(pos:vec3<f32>,word:u32,job:Job)->FusedProjection{
 let relative=deform_wind(world_point(pos,job),word,job);
 let z=dot(relative,p.forward.xyz);
 if z<=p.eye_near.w{return FusedProjection(0u,0u,u64(0u),false,vec2<f32>(0.0));}
 let xy=projected_pixel(relative,z);
 return fused_project_xy(xy,z);
}
fn fused_project_xy(xy:vec2<f32>,z:f32)->FusedProjection{
 if z<=p.eye_near.w||any(xy<vec2<f32>(0.0))||any(xy>=vec2<f32>(padded())){
  return FusedProjection(0u,0u,u64(0u),false,vec2<f32>(0.0));
 }
 let at=index(vec2<u32>(xy));
 let depth=bitcast<u32>(z);
 let front=atomicLoad(&fused_keys[at]);
 if hidden_peel_on(){
  if front==u64(0u){return FusedProjection(at,depth,u64(0u),false,fract(xy));}
  let front_z=bitcast<f32>(winner_depth_bits(front));
  // Skip nearby competing samples on the same apparent surface.
  // No upper limit: a distant trunk can be hidden by a near twig.
  let separation=max(0.0001,front_z*max(0.0025,2.0/min(p.right.w,p.screen.z)));
  let previous=atomicLoad(&fused_keys[count()+at]);
  let accept=z>front_z+separation&&winner_previous_rank(previous)<=winner_depth_rank(depth);
  return FusedProjection(at,depth,previous,accept,fract(xy));
 }
 let previous=front;
 var accept=winner_previous_rank(previous)<=winner_depth_rank(depth);
 if repair_mask_on()&&previous!=u64(0u)&&accept{
  // Preserve coherent history against nearly equal fresh samples.
  // Never block a substantially nearer surface (new occlusion).
  let old_z=bitcast<f32>(winner_depth_bits(previous));
  let dirty=repair_dirty(vec2<u32>(xy));
  let tolerance=select(0.0015,0.00035,dirty);
  accept=z<old_z-max(0.00005,old_z*tolerance);
 }
 return FusedProjection(at,depth,previous,accept,fract(xy));
}
fn fused_sample(s:LocalSample,job:Job){
 if !s.valid{return;}
 let hit=fused_project(s.pos,s.word,job);
 if hit.valid{fused_write(s,job,hit);}
}
fn uv_state_on()->bool{return NATIVE_UV_REPAIR&&(u32(p.atmosphere.y)&2048u)!=0u;}
fn uv_meta_rank(key:u64)->u32{return u32(key>>32u)&0xffffff00u;}
fn uv_meta_pack(rank:u32,d:u32,uv:vec2<f32>)->u64{
 let q=vec2<u32>(round(clamp(uv,vec2<f32>(0.0),vec2<f32>(1.0))*4095.0));
 return (u64(rank&0xffffff00u)<<32u)|(u64(d&65535u)<<24u)|u64(q.x|(q.y<<12u));
}
fn uv_capture(s:LocalSample,hit:FusedProjection){
 // Only full anchors record parameter seeds. Parallel reductions of
 // the color and metadata are independent, so validate before reuse.
 if !uv_state_on()||repair_mask_on(){return;}
 let d=s.descriptor&65535u;
 if palette[d+12u]!=4u{return;}
 atomicMax(&fused_keys[count()+hit.at],uv_meta_pack(winner_depth_rank(hit.depth),d,s.bary));
}
fn fused_write(s:LocalSample,job:Job,hit:FusedProjection){
  let at=hit.at+select(0u,count(),hidden_peel_on());let depth=hit.depth;let previous=hit.previous;
  if !mask_coverage(s.descriptor,s.bary){return;}
  if NATIVE_COMPACT{
   uv_capture(s,hit);
   // Exclude the rear wall of the occluding tube when possible.
   let normal=recipe_normal(s.descriptor,job);
   if hidden_peel_on(){
    let q=vec2<f32>(f32(hit.at%padded().x),f32(hit.at/padded().x))+hit.fraction;
    let screen=(q-vec2<f32>(padded())*0.5-p.atmosphere.zw)/vec2<f32>(p.right.w,p.screen.z);
    let ray=p.forward.xyz+screen.x*p.right.xyz-screen.y*p.up.xyz;
    if dot(oct_decode(normal),ray)>=0.0{return;}
   }
   let c=vec3<u32>(round(detailed_rgb(s.descriptor,s.bary)*vec3<f32>(31.0,63.0,31.0)));
   let rgb=c.x|(c.y<<5u)|(c.z<<11u);
   if NATIVE_SUBPIXEL{
    let xy=vec2<u32>(clamp(floor(hit.fraction*64.0),vec2<f32>(0.0),vec2<f32>(63.0)));
    let sub=xy.x|(xy.y<<6u);
    let oct=(normal&255u)*63u/255u|((((normal>>8u)&255u)*63u/255u)<<6u);
    let high=winner_depth_rank(depth)|(sub>>4u);
    let low=(oct<<20u)|((sub&15u)<<16u)|rgb;
    atomicMax(&fused_keys[at],(u64(high)<<32u)|u64(low));
   }else{
    atomicMax(&fused_keys[at],(u64(~depth)<<32u)|u64((normal<<16u)|rgb));
   }
   return;
  }
  // Tree ID dominates color in the tie break. Avoid a texture lookup if
  // a same-depth point from a smaller tree ID already owns the pixel.
  let tree=job.pad&65535u;
  if u32(previous>>32u)==~depth&&((~u32(previous))>>16u)<tree{return;}
  let c=vec3<u32>(round(detailed_rgb(s.descriptor,s.bary)*vec3<f32>(31.0,63.0,31.0)));
  let owner_id=(tree<<16u)|c.x|(c.y<<5u)|(c.z<<11u);
  atomicMax(&fused_keys[at],fused_key(depth,owner_id));
  if stable_normals(){
   // Separate lexicographic reduction over the same depth and tree ID.
   // If two samples of the same tree tie at exactly the same depth, the
   // normal tie is resolved by oct16 rather than by RGB565.
   let normal_id=(tree<<16u)|recipe_normal(s.descriptor,job);
   atomicMax(&fused_keys[count()+at],fused_key(depth,normal_id));
  }
}
// Transform the whole cosine/sine basis once, not every angular site.
fn native_camera_vector(v:vec3<f32>)->vec3<f32>{
 return vec3<f32>(dot(v,p.right.xyz)*p.right.w,-dot(v,p.up.xyz)*p.screen.z,dot(v,p.forward.xyz));
}
fn native_prepare_ring(c:TubeCurve,d:u32,t:f32,job:Job)->NativeRing{
 var r=native_ring(c,d,t);
 if NATIVE_SURFACE&&r.linked==0u&&all(job.wind.xy==vec2<f32>(0.0))&&job.wind.w==0.0{
  r.screen_center=native_camera_vector(world_point(r.center,job));
  let scale=r.radius.x*job.origin_scale.w;
  r.screen_x=native_camera_vector(rotate_point(r.ex,job.rotation)*scale);
  r.screen_y=native_camera_vector(rotate_point(r.ey,job.rotation)*scale);
  r.screen_valid=1u;
 }
 return r;
}
fn native_paint_ring_site(d:u32,c:TubeCurve,r:NativeRing,f:f32,job:Job){
 let theta=f*6.28318530718;
 native_paint_ring_radial(d,c,r,f,vec2<f32>(cos(theta),sin(theta)),job);
}
fn native_paint_ring_radial(d:u32,c:TubeCurve,r:NativeRing,f:f32,cs:vec2<f32>,job:Job){
 let radial=r.ex*cs.x+r.ey*cs.y;
 // The projected function yields (x*z,y*z,z) directly. Perspective
 // division, visibility and winner reduction are still necessary.
 if NATIVE_SURFACE&&r.screen_valid!=0u{
  let q=r.screen_center+r.screen_x*cs.x+r.screen_y*cs.y;
  if q.z<=p.eye_near.w{return;}
  let xy=p.screen.xy*0.5+p.atmosphere.zw+f32(p.flags.z)+q.xy/q.z;
  let hit=fused_project_xy(xy,q.z);
  if !hit.valid{return;}
  let n=native_ring_normal_cs(r,radial,cs);
  // fused_write only uses the descriptor and UV for material and normal.
  let sample=LocalSample(vec3<f32>(0.0),0u,vec3<f32>(0.0),true,d|(oct_encode(n)<<16u),vec2<f32>(r.t,f));
  fused_write(sample,job,hit);
  return;
 }
 let pos=r.center+r.radius.x*radial;
 var linked=r.linked!=0u;
 if linked{
  let table=palette[254u];
  let row=table+2u*((d-256u)/24u);
  let first=palette[row];let links=palette[row+1u];
  linked=false;
  for(var j=0u;j<links;j++){
   if fork_link_near(first+14u*j,pos,0.0){linked=true;break;}
  }
 }
 if !linked{
  let hit=fused_project(pos,0u,job);
  if !hit.valid{return;}
  let n=native_ring_normal_cs(r,radial,cs);
  let s=LocalSample(pos,0u,vec3<f32>(0.0),true,d|(oct_encode(n)<<16u),vec2<f32>(r.t,f));
  fused_write(s,job,hit);
  return;
 }
 // A moved fork sample cannot be rejected using the old point depth.
 if all(job.wind.xy==vec2<f32>(0.0))&&job.wind.w==0.0{
  let q=world_point(pos,job);
  let e=vec3<f32>(c.margin*job.origin_scale.w+0.00001);
  if !visible(Block(q-e,d,q+e,1u)){return;}
 }
 let n=native_ring_normal_cs(r,radial,cs);
 let joined=fork_surface_cached(d,c,r.t,f,pos,oct_decode(oct_encode(n)));
 if !joined.valid{return;}
 fused_sample(LocalSample(joined.pos,0u,vec3<f32>(0.0),true,
   d|(oct_encode(joined.normal)<<16u),vec2<f32>(r.t,f)),job);
}
// Inverse projection experiment: the camera ray is parameterized by
// camera-space depth, not normalized distance. A right tapered cylinder
// then reduces to one quadratic. No sample cloud or hardware draw.
struct InverseRect { lo:vec2<u32>, hi:vec2<u32> }
fn inverse_rect(b:Block)->InverseRect{
 var lo=vec2<f32>(1e20);var hi=vec2<f32>(-1e20);
 var corners:array<vec3<f32>,8>;
 let near=p.eye_near.w;
 for(var i=0u;i<8u;i++){
  let q=vec3<f32>(select(b.lo.x,b.hi.x,(i&1u)!=0u),select(b.lo.y,b.hi.y,(i&2u)!=0u),select(b.lo.z,b.hi.z,(i&4u)!=0u));
  corners[i]=q;
  let z=dot(q,p.forward.xyz);
  if z>=near{
   let xy=projected_pixel(q,z);lo=min(lo,xy);hi=max(hi,xy);
  }
 }
 // Include the twelve AABB edges cut by the near plane.
 for(var i=0u;i<8u;i++){
  for(var bit=1u;bit<=4u;bit*=2u){
   if (i&bit)!=0u{continue;}
   let a=corners[i];let b1=corners[i|bit];
   let za=dot(a,p.forward.xyz);let zb=dot(b1,p.forward.xyz);
   if (za>=near)!=(zb>=near){
    let q=mix(a,b1,clamp((near-za)/(zb-za),0.0,1.0));
    let xy=projected_pixel(q,near);lo=min(lo,xy);hi=max(hi,xy);
   }
  }
 }
 let limit=vec2<f32>(padded());
 return InverseRect(vec2<u32>(clamp(floor(lo-1.0),vec2<f32>(0.0),limit)),
                    vec2<u32>(clamp(ceil(hi+1.0),vec2<f32>(0.0),limit)));
}
// Solve a*z*z+2*b*z+c=0, using the cancellation-resistant root form.
// Shift ray origin toward the domain first to improve distant precision.
fn inverse_roots(a:f32,b:f32,c:f32,epsilon:f32)->vec2<f32>{
 if abs(a)<=epsilon{
  if abs(b)<=1e-20{return vec2<f32>(1e30);}
  let z=-c/(2.0*b);return vec2<f32>(z);
 }
 let disc=b*b-a*c;
 if disc<0.0{return vec2<f32>(1e30);}
 let q=-b-select(-1.0,1.0,b>=0.0)*sqrt(max(disc,0.0));
 if abs(q)<1e-20{return vec2<f32>(-b/a);}
 let u=q/a;let w=c/q;
 return vec2<f32>(min(u,w),max(u,w));
}
struct InverseDomain {
 a:vec4<f32>, b:vec4<f32>, q0:vec4<f32>, q1:vec4<f32>,
 axis:vec3<f32>, span:f32, slope:f32, eye:vec3<f32>, kind:u32,
}
fn inverse_domain(d:u32,job:Job)->InverseDomain{
 let a=cylinder_end(d);let b=cylinder_end(d+4u);
 let length_axis=length(b.xyz-a.xyz);
 let axis=(b.xyz-a.xyz)/max(length_axis,1e-8);
 let inv=vec4<f32>(-job.rotation.xyz,job.rotation.w);
 let eye=rotate_point(-job.origin_scale.xyz,inv)/job.origin_scale.w;
 return InverseDomain(a,b,cylinder_frame(d+8u),cylinder_frame(d+10u),
   axis,length_axis,(b.w-a.w)/max(length_axis,1e-8),eye,palette[d+12u]);
}
fn inverse_angle(radial:vec3<f32>,q:vec4<f32>)->f32{
 let local=rotate_point(radial,vec4<f32>(-q.xyz,q.w));
 return fract(atan2(local.y,local.x)/6.28318530718+1.0);
}
struct InverseHit { z:f32, pos:vec3<f32>, normal:vec3<f32>, uv:vec2<f32>, valid:bool }
fn inverse_intersection(c:InverseDomain,ray:vec3<f32>)->InverseHit{
 var hit=InverseHit(1e30,vec3<f32>(0.0),vec3<f32>(0.0),vec2<f32>(0.0),false);
 let near=p.eye_near.w;
 if c.kind==1u||c.kind==2u{
  let start=c.kind==1u;
  let endpoint=select(c.b,c.a,start);
  let frame=select(c.q1,c.q0,start);
  let axis=rotate_point(vec3<f32>(0.0,0.0,1.0),frame);
  let denom=dot(ray,axis);
  if abs(denom)<1e-10{return hit;}
  let z=dot(endpoint.xyz-c.eye,axis)/denom;
  if z<=near{return hit;}
  let pos=c.eye+ray*z;
  let radial=pos-endpoint.xyz;
  let rr=dot(radial,radial);
  if rr>endpoint.w*endpoint.w{return hit;}
  return InverseHit(z,pos,axis*select(1.0,-1.0,start),
    vec2<f32>(rr/max(endpoint.w*endpoint.w,1e-20),inverse_angle(radial,frame)),true);
 }
 let center=select((c.a.xyz+c.b.xyz)*0.5,c.a.xyz,c.kind==3u);
 let dd=dot(ray,ray);
 let shift=dot(center-c.eye,ray)/max(dd,1e-20);
 let origin=c.eye+ray*shift;
 let v=origin-c.a.xyz;
 if c.kind==3u{
  let roots=inverse_roots(dd,dot(v,ray),dot(v,v)-c.a.w*c.a.w,dd*1e-7);
  for(var i=0u;i<2u;i++){
   let z=roots[i]+shift;
   if z<=near||z>=1e29{continue;}
   let n=normalize(v+ray*roots[i]);
   return InverseHit(z,origin+ray*roots[i],n,
    vec2<f32>(0.5+0.5*n.z,fract(atan2(n.y,n.x)/6.28318530718+1.0)),true);
  }
  return hit;
 }
 if c.kind!=0u||c.span<=1e-8{return hit;}
 let h=dot(v,c.axis);let dz=dot(ray,c.axis);
 let op=v-c.axis*h;let dp=ray-c.axis*dz;
 let r=c.a.w+c.slope*h;let dr=c.slope*dz;
 let roots=inverse_roots(dot(dp,dp)-dr*dr,dot(op,dp)-r*dr,dot(op,op)-r*r,dd*1e-7);
 for(var i=0u;i<2u;i++){
  let z=roots[i]+shift;
  if z<=near||z>=1e29{continue;}
  let axial=h+dz*roots[i];
  if axial<0.0||axial>c.span{continue;}
  let radial=op+dp*roots[i];
  let radius=c.a.w+c.slope*axial;
  if radius<=1e-8{continue;}
  let n=normalize(radial/radius-c.axis*c.slope);
  return InverseHit(z,origin+ray*roots[i],n,
    vec2<f32>(axial/c.span,inverse_angle(radial,c.q0)),true);
 }
 return hit;
}
fn inverse_pixel(d:u32,c:InverseDomain,xy:vec2<u32>,job:Job){
 let at=index(xy);
 let old=atomicLoad(&fused_keys[at]);
 let mid=p.screen.xy*0.5+p.atmosphere.zw+f32(p.flags.z);
 let uv=(vec2<f32>(xy)+0.5-mid)/vec2<f32>(p.right.w,p.screen.z);
 let world_ray=p.forward.xyz+p.right.xyz*uv.x-p.up.xyz*uv.y;
 let ray=rotate_point(world_ray,vec4<f32>(-job.rotation.xyz,job.rotation.w))/job.origin_scale.w;
 let h=inverse_intersection(c,ray);
 if !h.valid{return;}
 let depth=bitcast<u32>(h.z);
 if u32(old>>32u)>~depth{return;}
 let s=LocalSample(h.pos,0u,vec3<f32>(0.0),true,d|(oct_encode(h.normal)<<16u),h.uv);
 // The destination pixel is known exactly; do not project again.
 fused_write(s,job,FusedProjection(at,depth,old,true,vec2<f32>(0.5)));
}
fn inverse_supported(d:u32,job:Job)->bool{
 return palette[d+12u]<=3u&&all(job.wind.xy==vec2<f32>(0.0))&&job.wind.w==0.0;
}
// Counter is candidate pixel tests, not successful intersections. All
// partitions share the existing frame work budget. No hidden overshoot.
fn inverse_reserve(n:u32)->u32{
 let at=counter_base()+1u;
 loop{
  let used=atomicLoad(&pixels[at]);let budget=u32(p.screen.w);
  if used>=budget{return 0u;}
  let take=min(n,budget-used);
  if take==0u{return 0u;}
  let r=atomicCompareExchangeWeak(&pixels[at],used,used+take);
  if r.exchanged{return take;}
 }
 return 0u;
}
var<workgroup> inverse_bounds:InverseRect;
var<workgroup> inverse_count:u32;
var<workgroup> inverse_start:u32;
var<workgroup> inverse_data:InverseDomain;
var<workgroup> inverse_mode:u32;
@compute @workgroup_size(128)
fn fused_inverse_paint(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_index) lane:u32){
 let job=jobs[p.flags.x+g.y];
 if g.x>=job.n{return;}
 if lane==0u{
  local_block=blocks[job_block_index(job,g.x)];
  inverse_mode=u32(inverse_supported(local_block.start,job));
 }
 let mode=workgroupUniformLoad(&inverse_mode);
 if mode==0u{
  // Do not change or approximate unsupported curved or moving geometry.
  if g.z==0u{native_near_paint(g,lane,job);}
  return;
 }
 if lane==0u{
  inverse_count=0u;
  let bound=native_swept(local_block,job);
  if native_domain_visible(bound,job){
   let rect=inverse_rect(bound);
   inverse_bounds=rect;
   if all(rect.hi>rect.lo){
    let size=rect.hi-rect.lo;
    let total=size.x*size.y;
    // Eight workgroups partition the rectangle with no duplicate pixels.
    let chunk=(total+7u)/8u;
    let first=min(total,g.z*chunk);
    let last=min(total,first+chunk);
    if first<last{
     inverse_start=first;
     inverse_count=inverse_reserve(last-first);
     inverse_data=inverse_domain(local_block.start,job);
     if g.z==0u{atomicAdd(&pixels[counter_base()],1u);}
    }
   }
  }
 }
 let n=workgroupUniformLoad(&inverse_count);
 if n==0u{return;}
 let rect=inverse_bounds;let size=rect.hi-rect.lo;
 let first=inverse_start;let data=inverse_data;
 for(var i=lane;i<n;i+=128u){
  let j=first+i;
  inverse_pixel(local_block.start,data,rect.lo+vec2<u32>(j%size.x,j/size.x),job);
 }
}
fn native_domain_visible(b:Block,job:Job)->bool{
 if !visible(b)||!repair_needed(b){return false;}
 if hierarchy_on()&&atomicLoad(&pixels[marks_base()+job._pad1])==0u{return false;}
 if p.up.w>0.5&&p.flags.y!=0u&&covered(b){return false;}
 return true;
}
// Measure potentially visible patch demand before painting. Native-only
// statistics slots 2 and 3 hold total desired sites and positive patch count.
fn native_add_demand(at:u32,n:u32){
 if n==0u{return;}
 loop{
  let old=atomicLoad(&pixels[at]);
  let value=old+min(n,0xffffffffu-old);
  let result=atomicCompareExchangeWeak(&pixels[at],old,value);
  if result.exchanged{return;}
 }
}
fn native_grid_pack(g:vec2<u32>)->u32{return g.x|(g.y<<16u);}
fn native_grid_unpack(w:u32)->vec2<u32>{return vec2<u32>(w&65535u,w>>16u);}
fn native_grid_cached(job:Job)->bool{return NATIVE_FAST&&NATIVE_FAIR_BUDGET&&job._pad1!=0xffffffffu;}
fn native_grid_address(job:Job,i:u32)->u32{
 return normal_base()+job._pad1+i*select(129u,1u,job.band>=2u);
}
// Reduce local demand before touching the shared global counter. All
// invocations reach the barriers even for empty or out-of-range domains.
var<workgroup> native_demand_sites:atomic<u32>;
var<workgroup> native_demand_patches:atomic<u32>;
fn native_measure_patch(b:Block,job:Job,uv0:vec2<f32>,uv1:vec2<f32>)->vec2<u32>{
 if repair_mask_on()&&!repair_needed(native_swept(native_patch_bounds(b,uv0,uv1),job)){return vec2<u32>(0u);}
 let grid=native_camera_grid(b,job,uv0,uv1,false);
 let n=grid.x*grid.y;
 if n!=0u{
  atomicAdd(&native_demand_sites,n);
  atomicAdd(&native_demand_patches,1u);
 }
 return grid;
}
@compute @workgroup_size(128)
fn fused_native_demand(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_index) lane:u32){
 if lane==0u{
  atomicStore(&native_demand_sites,0u);
  atomicStore(&native_demand_patches,0u);
 }
 workgroupBarrier();
 let job=jobs[p.flags.x+g.y];
 if job.band>=2u{
  let i=g.x*128u+lane;
  if i<job.n{
   let b=blocks[job_block_index(job,i)];
   var grid=vec2<u32>(0u);
   if visible(native_swept(b,job)){grid=native_measure_patch(b,job,vec2<f32>(0.0),vec2<f32>(1.0));}
   if native_grid_cached(job){atomicStore(&pixels[native_grid_address(job,i)],native_grid_pack(grid));}
  }
 }else if g.x<job.n{
  let b=blocks[job_block_index(job,g.x)];
  if visible(native_swept(b,job)){
   let parts=native_split(b,job);
   if lane==0u&&native_grid_cached(job){atomicStore(&pixels[native_grid_address(job,g.x)],native_grid_pack(parts));}
   for(var i=lane;i<parts.x*parts.y;i+=128u){
    let a=i%parts.x;let j=i/parts.x;
    let grid=native_measure_patch(b,job,vec2<f32>(f32(a),f32(j))/vec2<f32>(parts),
      vec2<f32>(f32(a+1u),f32(j+1u))/vec2<f32>(parts));
    if native_grid_cached(job){atomicStore(&pixels[native_grid_address(job,g.x)+1u+i],native_grid_pack(grid));}
   }
  }else if lane==0u&&native_grid_cached(job){
   atomicStore(&pixels[native_grid_address(job,g.x)],0u);
  }
 }
 workgroupBarrier();
 if lane==0u{
  native_add_demand(counter_base()+2u,atomicLoad(&native_demand_sites));
  native_add_demand(counter_base()+3u,atomicLoad(&native_demand_patches));
 }
}
// Reserve one sample for each nonempty patch, then share remaining
// budget in proportion to requested density. Integer floor avoids
// overcommit when the demand counter has not saturated.
fn native_fair_grid(requested:vec2<u32>)->vec2<u32>{
 if !NATIVE_FAIR_BUDGET||any(requested==vec2<u32>(0u)){return requested;}
 let demand=atomicLoad(&pixels[counter_base()+2u]);
 let patches=atomicLoad(&pixels[counter_base()+3u]);
 let budget=select(u32(p.screen.w),u32(p.viewport.z),hidden_peel_on());
 if demand<=budget{return requested;}
 let n=requested.x*requested.y;
 if patches>=budget||demand<=patches{return native_limit_grid(requested,1u);}
 let available=budget-patches;
 let weighted=demand-patches;
 let share=1u+u32((u64(available)*u64(n-1u))/u64(weighted));
 return native_limit_grid(requested,min(n,share));
}
// Reserve the actual number of generated sites before evaluating them.
fn native_reserve_grid(requested_grid:vec2<u32>)->vec2<u32>{
 if any(requested_grid==vec2<u32>(0u)){return vec2<u32>(0u);}
 let at=counter_base()+1u;
 let budget=u32(p.screen.w);
 let fair_grid=native_fair_grid(requested_grid);
 loop{
  let used=atomicLoad(&pixels[at]);
  if used>=budget{return vec2<u32>(0u);}
  let g=native_limit_grid(fair_grid,budget-used);
  let n=g.x*g.y;
  if n==0u{return vec2<u32>(0u);}
  let reservation=atomicCompareExchangeWeak(&pixels[at],used,used+n);
  if reservation.exchanged{return g;}
 }
 return vec2<u32>(0u);
}
var<workgroup> native_parts:vec2<u32>;
var<workgroup> native_grid:vec2<u32>;
var<workgroup> native_rings:array<NativeRing,16>;
var<workgroup> native_kind:u32;
// Retain the complete ring if the differential cannot certify a facing interval.
fn native_local_eye(job:Job)->vec3<f32>{
 return rotate_point(-job.origin_scale.xyz,vec4<f32>(-job.rotation.xyz,job.rotation.w))/job.origin_scale.w;
}
fn native_sector_safe(b:Block,job:Job)->bool{
 if !NATIVE_FAST||any(job.wind.xy!=vec2<f32>(0.0))||job.wind.w!=0.0{return false;}
 if near_depth(native_swept(b,job))<=p.eye_near.w+0.001{return false;}
 let eye=native_local_eye(job);
 if all(eye>=b.lo)&&all(eye<=b.hi){return false;}
 return alpha_masks[1u+palette[b.start+13u]]==0xffffffffu;
}
fn native_ring_sector(r:NativeRing,eye:vec3<f32>,can_cull:bool)->vec2<f32>{
 if !can_cull||r.linked!=0u{return vec2<f32>(0.0,0.5);}
 let axis=cross(r.ex,r.ey);
 let delta=eye-r.center;
 let axial=dot(delta,axis);
 let xy=vec2<f32>(dot(delta,r.ex),dot(delta,r.ey));
 let rho=length(xy);
 if rho<=r.radius.x*1.05+1e-6{return vec2<f32>(0.0,0.5);}
 let v=dot(r.velocity,axis);
 let minimum=v-r.radius.x*length(cross(axis,r.omega));
 if minimum<=1e-7{return vec2<f32>(0.0,0.5);}
 let tilt=(length(r.velocity-v*axis)+abs(r.radius.y))/minimum;
 let threshold=(r.radius.x-abs(axial)*tilt)/rho-0.18;
 if threshold<=-0.98{return vec2<f32>(0.0,0.5);}
 return vec2<f32>(fract(atan2(xy.y,xy.x)/6.28318530718+1.0),acos(clamp(threshold,-1.0,1.0))/6.28318530718);
}
// Walk the original angular lattice, with constant complex rotation.
fn native_ring_walk(d:u32,c:TubeCurve,r:NativeRing,grid:vec2<u32>,row:u32,
 uv0:vec2<f32>,uv1:vec2<f32>,lane:u32,width:u32,job:Job,sector:vec2<f32>){
 if !NATIVE_FAST||grid.y<=4u{
  for(var j=lane;j<grid.y;j+=width){
   native_paint_ring_site(d,c,r,native_ring_f(j,grid.y,row,uv0,uv1),job);
  }
  return;
 }
 let full=sector.y>=0.49;
 let delta=(uv1.y-uv0.y)/f32(grid.y);
 let phase=select(0.25,0.75,(row&1u)!=0u);
 let turn=delta*f32(width)*6.28318530718;
 let step_cs=vec2<f32>(cos(turn),sin(turn));
 var last=0u;
 for(var wrap_index=-1;wrap_index<=1;wrap_index++){
  var first=0u;var end=grid.y;
  if !full{
   let center=sector.x+f32(wrap_index);
   let lo=(center-sector.y-uv0.y)/delta-phase;
   let hi=(center+sector.y-uv0.y)/delta-phase;
   if hi< -1.0||lo>f32(grid.y){continue;}
   first=u32(clamp(floor(lo)-1.0,0.0,f32(grid.y)));
   end=u32(clamp(ceil(hi)+2.0,0.0,f32(grid.y)));
   first=max(first,last);
  }else if wrap_index!=0{continue;}
  last=max(last,end);
  if first>=end{continue;}
  var j=first+lane;
  if j>=end{continue;}
  var theta=native_ring_f(j,grid.y,row,uv0,uv1)*6.28318530718;
  var cs=vec2<f32>(cos(theta),sin(theta));
  var step_index=0u;
  loop{
   if j>=end{break;}
   let f=native_ring_f(j,grid.y,row,uv0,uv1);
   if (step_index&15u)==0u&&step_index!=0u{
    theta=f*6.28318530718;cs=vec2<f32>(cos(theta),sin(theta));
   }
   native_paint_ring_radial(d,c,r,f,cs,job);
   cs=vec2<f32>(cs.x*step_cs.x-cs.y*step_cs.y,cs.y*step_cs.x+cs.x*step_cs.y);
   j+=width;step_index+=1u;
  }
 }
}
// Experimental inverse projection of an actual curved tube.
// No triangles: solve the two projected analytic surface coordinates
// at a requested pixel center. Adjacent pixels reuse the previous root.
struct DiffEval{
 xy:vec2<f32>, z:f32, du:vec2<f32>, dv:vec2<f32>,
 normal:vec3<f32>, facing:f32, valid:bool,pos:vec3<f32>,
}
fn diff_cross(a:vec2<f32>,b:vec2<f32>)->f32{return a.x*b.y-a.y*b.x;}
fn diff_eval(c:TubeCurve,d:u32,uv:vec2<f32>,job:Job)->DiffEval{
 let poly=native_polynomial(c,d,uv.x);
 let basis=native_basis(c,d,uv.x,true);
 let angle=uv.y*6.28318530718;
 let cs=vec2<f32>(cos(angle),sin(angle));
 let radial=basis.ex*cs.x+basis.ey*cs.y;
 let angular=basis.ey*cs.x-basis.ex*cs.y;
 let radius=poly.value.w;
 let pos=poly.value.xyz+radius*radial;
 let tangent=poly.derivative.xyz+poly.derivative.w*radial+radius*(basis.dx*cs.x+basis.dy*cs.y);
 let around=radius*6.28318530718*angular;
 let rel=world_point(pos,job);
 let q=native_camera_vector(rel);
 let normal=cross(angular,tangent);
 let n2=dot(normal,normal);
 if q.z<=p.eye_near.w||n2<1e-14||radius<=1e-7{
  return DiffEval(vec2<f32>(0.0),0.0,vec2<f32>(0.0),vec2<f32>(0.0),vec3<f32>(0.0),0.0,false,pos);
 }
 let qu=native_camera_vector(rotate_point(tangent,job.rotation)*job.origin_scale.w);
 let qv=native_camera_vector(rotate_point(around,job.rotation)*job.origin_scale.w);
 let ratio=q.xy/q.z;
 let du=(qu.xy-ratio*qu.z)/q.z;
 let dv=(qv.xy-ratio*qv.z)/q.z;
 let xy=p.screen.xy*0.5+p.atmosphere.zw+f32(p.flags.z)+ratio;
 let n=normal*inverseSqrt(n2);
 let facing=dot(rotate_point(n,job.rotation),-rel)*inverseSqrt(max(dot(rel,rel),1e-14));
 return DiffEval(xy,q.z,du,dv,n,facing,true,pos);
}
fn diff_well_conditioned(e:DiffEval,span:vec2<f32>)->bool{
 if !e.valid{return false;}
 let a=e.du*span.x;let b=e.dv*span.y;
 let area=abs(diff_cross(a,b));
 // Also reject nearly collapsed projected cells, not merely parallel axes.
 return area>1.0&&area>0.15*length(a)*length(b)&&abs(e.facing)>0.12;
}
fn diff_inverse(e:DiffEval,delta:vec2<f32>)->vec2<f32>{
 let det=diff_cross(e.du,e.dv);
 return vec2<f32>(diff_cross(delta,e.dv),diff_cross(e.du,delta))/det;
}
fn diff_fallback(d:u32,job:Job,grid:vec2<u32>,first:vec2<u32>,last:vec2<u32>,uv0:vec2<f32>,uv1:vec2<f32>){
 // Reproduce the original ring lattice over this cell, including its
 // alternating angular phase. Never substitute a straight cylinder.
 let c=tube_curve(d);
 for(var a=first.x;a<last.x;a++){
  let t=native_ring_t(a,grid.x,uv0,uv1);
  let r=native_prepare_ring(c,d,t,job);
  for(var b=first.y;b<last.y;b++){
   let f=native_ring_f(b,grid.y,a,uv0,uv1);
   native_paint_ring_site(d,c,r,f,job);
  }
 }
}
fn diff_supported(b:Block,job:Job,grid:vec2<u32>)->bool{
 if !NATIVE_DIFFERENTIAL||hidden_peel_on()||palette[b.start+12u]!=4u||any(grid<vec2<u32>(8u)){return false;}
 if any(job.wind.xy!=vec2<f32>(0.0))||job.wind.w!=0.0{return false;}
 // Entire fork-influenced spans, cutout materials and near-plane
 // crossings retain the existing evaluator.
 let c=tube_curve(b.start);
 if c.margin>0.0||near_depth(native_swept(b,job))<=p.eye_near.w+0.001{return false;}
 let eye=native_local_eye(job);
 if all(eye>=b.lo)&&all(eye<=b.hi){return false;}
 return alpha_masks[1u+palette[b.start+13u]]==0xffffffffu;
}
fn diff_cell(d:u32,job:Job,grid:vec2<u32>,first:vec2<u32>,last:vec2<u32>,uv0:vec2<f32>,uv1:vec2<f32>,near:f32){
 let c=tube_curve(d);
 let a=mix(uv0,uv1,vec2<f32>(first)/vec2<f32>(grid));
 let b=mix(uv0,uv1,vec2<f32>(last)/vec2<f32>(grid));
 let span=b-a;
 let center=(a+b)*0.5;
 let seed=diff_eval(c,d,center,job);
 let quota=(last.x-first.x)*(last.y-first.y);
 if quota<24u||!diff_well_conditioned(seed,span){
  diff_fallback(d,job,grid,first,last,uv0,uv1);return;
 }
 var lo=seed.xy;var hi=seed.xy;
 var curvature=0.0;
 var good=true;
 let det=diff_cross(seed.du,seed.dv);
 // Validate the local differential at corners and edge midpoints.
 // This is a conservative experimental guard, not a proof of global
 // injectivity; folded cells are left to the original point path.
 for(var k=0u;k<8u;k++){
  let offset=array<vec2<f32>,8>(vec2<f32>(0.0,0.0),vec2<f32>(1.0,0.0),
    vec2<f32>(0.0,1.0),vec2<f32>(1.0,1.0),vec2<f32>(0.5,0.0),
    vec2<f32>(0.5,1.0),vec2<f32>(0.0,0.5),vec2<f32>(1.0,0.5));
  let uv=a+span*offset[k];
  let e=diff_eval(c,d,uv,job);
  if !diff_well_conditioned(e,span)||diff_cross(e.du,e.dv)*det<=0.0||e.facing*seed.facing<=0.0{
   good=false;break;
  }
  let predicted=seed.xy+seed.du*(uv.x-center.x)+seed.dv*(uv.y-center.y);
  curvature=max(curvature,length(e.xy-predicted));
  lo=min(lo,e.xy);hi=max(hi,e.xy);
 }
 if !good||curvature>1.0{
  diff_fallback(d,job,grid,first,last,uv0,uv1);return;
 }
 // Bounding rectangle of the projected smooth cell, with allowance
 // for the measured nonlinear error. Only solve pixel centers within it.
 let halo=1.0+curvature;
 let limit=vec2<f32>(padded());
 let lower=vec2<u32>(clamp(floor(lo-halo),vec2<f32>(0.0),limit));
 let upper=vec2<u32>(clamp(ceil(hi+halo),vec2<f32>(0.0),limit));
 if any(upper<=lower){return;}
 let size=upper-lower;
 let n=size.x*size.y;
 // Charge candidate tests against the already reserved lattice budget.
 // At most two corrections plus one final evaluation per candidate.
 // This keeps the experimental path bounded even at extreme zoom.
 if n>quota-9u||n>256u{
  diff_fallback(d,job,grid,first,last,uv0,uv1);return;
 }
 let eps=vec2<f32>(0.000002);
 let near_rank=winner_depth_rank(bitcast<u32>(max(p.eye_near.w,near-0.0001*max(near,1.0))));
 for(var y=lower.y;y<upper.y;y++){
  var previous_uv=center;
  var previous=seed;
  var have_previous=false;
  for(var x=lower.x;x<upper.x;x++){
   let q=vec2<u32>(x,y);
   let pixel_center=vec2<f32>(q)+0.5;
   // Early reject only when the entire domain is strictly behind the
   // live winner. Works with or without the temporal dirty mask.
   let old=atomicLoad(&fused_keys[index(q)]);
   if winner_previous_rank(old)>near_rank{have_previous=false;continue;}
   var uv=center+diff_inverse(seed,pixel_center-seed.xy);
   if have_previous{
    uv=previous_uv+diff_inverse(previous,pixel_center-previous.xy);
   }
   // The validated affine predictor rules out most rectangle pixels.
   // Allow a curvature-dependent margin before rejecting a root.
   let allowance=abs(diff_inverse(seed,vec2<f32>(halo,0.0)))+
                 abs(diff_inverse(seed,vec2<f32>(0.0,halo)))+eps;
   if any(uv<a-allowance)||any(uv>b+allowance){have_previous=false;continue;}
   uv=clamp(uv,a,b);
   var e=diff_eval(c,d,uv,job);
   for(var it=0u;it<2u;it++){
    if !diff_well_conditioned(e,span){break;}
    let error=pixel_center-e.xy;
    if dot(error,error)<=0.01{break;}
    let correction=diff_inverse(e,error);
    uv=clamp(uv+clamp(correction,-span*0.75,span*0.75),a-eps,b+eps);
    // Never evaluate outside the actual domain.
    uv=clamp(uv,vec2<f32>(0.0),vec2<f32>(1.0));
    e=diff_eval(c,d,uv,job);
   }
   if !diff_well_conditioned(e,span)||e.facing*seed.facing<=0.0||
      any(uv<a-eps)||any(uv>b+eps)||dot(e.xy-pixel_center,e.xy-pixel_center)>0.0225{
    have_previous=false;continue;
   }
   // Retain the successful root even if another surface wins depth.
   previous_uv=uv;previous=e;have_previous=true;
   let hit=fused_project_xy(pixel_center,e.z);
   if hit.valid{
    let sample=LocalSample(vec3<f32>(0.0),0u,vec3<f32>(0.0),true,
      d|(oct_encode(e.normal)<<16u),uv);
    fused_write(sample,job,hit);
   }
  }
 }
}
fn diff_grid(b:Block,job:Job,grid:vec2<u32>,uv0:vec2<f32>,uv1:vec2<f32>,lane:u32,width:u32){
 // One lane owns a contiguous UV cell and follows neighboring roots
 // along screen rows. No point list or extra global scratch.
 let cells=(grid+vec2<u32>(11u))/12u;
 let near=near_depth(native_swept(b,job));
 for(var i=lane;i<cells.x*cells.y;i+=width){
  let first=vec2<u32>(i%cells.x,i/cells.x)*12u;
  let last=min(first+12u,grid);
  diff_cell(b.start,job,grid,first,last,uv0,uv1,near);
 }
}
var<workgroup> native_sectors:array<vec2<f32>,16>;
fn native_paint_tube_grid(d:u32,grid:vec2<u32>,uv0:vec2<f32>,uv1:vec2<f32>,lane:u32,job:Job){
 let c=tube_curve(d);
 var width=8u;
 if grid.y>8u{width=16u;}
 if grid.y>16u{width=32u;}
 if grid.y>32u{width=64u;}
 if grid.y>64u{width=128u;}
 let rings=128u/width;
 let ring_lane=lane/width;let angular_lane=lane%width;
 let can_cull=native_sector_safe(local_block,job);
 let eye=native_local_eye(job);
 for(var first=0u;first<grid.x;first+=rings){
  let row=first+ring_lane;
  if angular_lane==0u&&row<grid.x{
   let ring=native_prepare_ring(c,d,native_ring_t(row,grid.x,uv0,uv1),job);
   native_rings[ring_lane]=ring;
   native_sectors[ring_lane]=native_ring_sector(ring,eye,can_cull);
  }
  workgroupBarrier();
  if row<grid.x{
   let r=native_rings[ring_lane];
   native_ring_walk(d,c,r,grid,row,uv0,uv1,angular_lane,width,job,native_sectors[ring_lane]);
  }
  workgroupBarrier();
 }
}
fn native_near_paint(g:vec3<u32>,lane:u32,job:Job){
 if lane==0u{
  local_block=blocks[job_block_index(job,g.x)];
  active_block=select(0u,1u,native_domain_visible(native_swept(local_block,job),job));
  if active_block!=0u{
   if native_grid_cached(job){
     native_parts=native_grid_unpack(atomicLoad(&pixels[native_grid_address(job,g.x)]));
    }else{native_parts=native_split(local_block,job);}
   native_kind=palette[local_block.start+12u];
   atomicAdd(&pixels[counter_base()],1u);
  }
 }
 if workgroupUniformLoad(&active_block)==0u{return;}
 let parts=workgroupUniformLoad(&native_parts);
 let kind=workgroupUniformLoad(&native_kind);
 for(var a=0u;a<parts.x;a++){
  for(var b=0u;b<parts.y;b++){
   let uv0=vec2<f32>(f32(a),f32(b))/vec2<f32>(parts);
   let uv1=vec2<f32>(f32(a+1u),f32(b+1u))/vec2<f32>(parts);
   if lane==0u{
    native_grid=vec2<u32>(0u);
    if atomicLoad(&pixels[counter_base()+1u])<u32(p.screen.w){
     var requested=vec2<u32>(0u);
     if native_grid_cached(job){
      requested=native_grid_unpack(atomicLoad(&pixels[native_grid_address(job,g.x)+1u+b*parts.x+a]));
      if p.up.w>0.5&&p.flags.y!=0u&&all(requested>vec2<u32>(0u)){
       if covered(native_swept(native_patch_bounds(local_block,uv0,uv1),job)){requested=vec2<u32>(0u);}
      }
     }else if !repair_mask_on()||repair_needed(native_swept(native_patch_bounds(local_block,uv0,uv1),job)){requested=native_camera_grid(local_block,job,uv0,uv1,true);}
     native_grid=native_reserve_grid(requested);
    }
   }
   let grid=workgroupUniformLoad(&native_grid);
   if diff_supported(local_block,job,grid){
    diff_grid(local_block,job,grid,uv0,uv1,lane,128u);
   }else if kind==4u&&NATIVE_RING_CACHE&&grid.y>=4u{
    native_paint_tube_grid(local_block.start,grid,uv0,uv1,lane,job);
   }else{
    for(var i=lane;i<grid.x*grid.y;i+=128u){
     let uv=native_grid_uv(i,grid,uv0,uv1);
     fused_sample(native_camera_sample(local_block.start,uv,job),job);
    }
   }
   workgroupBarrier();
  }
 }
}
// One GPU lane per far domain, instead of an entire group per tiny branch.
@compute @workgroup_size(128)
fn fused_native_far(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_index) lane:u32){
 let job=jobs[p.flags.x+g.y];
 let i=g.x*128u+lane;
 if i>=job.n{return;}
 let b=blocks[job_block_index(job,i)];
 if !native_domain_visible(native_swept(b,job),job){return;}
 if NATIVE_INVERSE&&inverse_supported(b.start,job){
  let rect=inverse_rect(native_swept(b,job));
  if any(rect.hi<=rect.lo){return;}
  let size=rect.hi-rect.lo;
  let n=inverse_reserve(size.x*size.y);
  if n==0u{return;}
  atomicAdd(&pixels[counter_base()],1u);
  let data=inverse_domain(b.start,job);
  for(var i=0u;i<n;i++){
   inverse_pixel(b.start,data,rect.lo+vec2<u32>(i%size.x,i/size.x),job);
  }
  return;
 }
 let uv0=vec2<f32>(0.0);let uv1=vec2<f32>(1.0);
 if atomicLoad(&pixels[counter_base()+1u])>=u32(p.screen.w){return;}
 var requested=vec2<u32>(0u);
 if native_grid_cached(job){requested=native_grid_unpack(atomicLoad(&pixels[native_grid_address(job,i)]));}
 else{requested=native_camera_grid(b,job,uv0,uv1,true);}
 let grid=native_reserve_grid(requested);
 if grid.x==0u||grid.y==0u{return;}
 atomicAdd(&pixels[counter_base()],1u);
 if NATIVE_RING_CACHE&&palette[b.start+12u]==4u{
  let c=tube_curve(b.start);
  let can_cull=native_sector_safe(b,job);let eye=native_local_eye(job);
  for(var row=0u;row<grid.x;row++){
   let r=native_prepare_ring(c,b.start,native_ring_t(row,grid.x,uv0,uv1),job);
   native_ring_walk(b.start,c,r,grid,row,uv0,uv1,0u,1u,job,native_ring_sector(r,eye,can_cull));
  }
 }else{
  for(var j=0u;j<grid.x*grid.y;j++){
   let uv=native_grid_uv(j,grid,uv0,uv1);
   fused_sample(native_camera_sample(b.start,uv,job),job);
  }
 }
}
@compute @workgroup_size(128)
fn fused_paint(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_index) lane:u32){
 let job=jobs[p.flags.x+g.y];
 if g.x>=job.n{return;}
 if NATIVE_CYLINDERS{native_near_paint(g,lane,job);return;}
 if lane==0u{
  var b=blocks[job_block_index(job,g.x)];local_block=b;b.count=b.count&0x7fffffffu;
  chosen=world_bounds(b,job);
  let margin=vec3<f32>(abs(job.wind.x)+job.wind.w,job.wind.w*0.28,abs(job.wind.y)+job.wind.w);
  let swept=Block(chosen.lo-margin,chosen.start,chosen.hi+margin,chosen.count);
  active_block=select(0u,1u,visible(swept));
  if hierarchy_on()&&atomicLoad(&pixels[marks_base()+job._pad1])==0u{active_block=0u;}
  var occluded=false;
  if active_block!=0u&&p.up.w>0.5{
   var live=0u;
   if (u32(p.atmosphere.y)&256u)!=0u&&job.band==3u&&p.flags.z==0u{live=live_small_occlusion(swept);}
   occluded=live==2u;
   if live==0u&&p.flags.y!=0u{occluded=covered(swept);}
  }
  if occluded{
   atomicAdd(&pixels[counter_base()+2u],1u);
   atomicAdd(&pixels[counter_base()+3u],(b.count+job.stride-1u)/job.stride);
   active_block=0u;
  }
  camera_density=1u;
  if active_block!=0u{
   camera_density=near_density(swept,job);
   atomicAdd(&pixels[counter_base()],1u);
   atomicAdd(&pixels[counter_base()+1u],(b.count+job.stride-1u)/job.stride*camera_density);
  }
 }
 workgroupBarrier();
 if active_block==0u{return;}
 load_recipe_segments(local_block,lane);workgroupBarrier();
 for(var i=lane*job.stride;i<chosen.count*camera_density;i+=128u*job.stride){
  var j=i;var layer=0u;
  if i>=chosen.count{j=i%chosen.count;layer=i/chosen.count;}
  let s=local_sample(local_block,j,false,layer);
  fused_sample(s,job);
 }
}
// This runs after all writers in a completed band, not concurrently with
// fused_paint. Existing Hi-Z and Resolve continue to use their original arrays.
@compute @workgroup_size(8,8)
fn fused_unpack(@builtin(global_invocation_id) id:vec3<u32>){
 if any(id.xy>=padded()){return;}
 let at=index(id.xy);
 let v=atomicLoad(&fused_keys[at]);
 atomicStore(&pixels[at],~u32(v>>32u));
 atomicStore(&pixels[count()+at],~u32(v));
 if stable_normals(){
  let n=atomicLoad(&fused_keys[count()+at]);
  var code=0u;
  if v!=u64(0u)&&n!=u64(0u)&&u32(v>>32u)==u32(n>>32u)&&(u32(v)>>16u)==(u32(n)>>16u){code=((~u32(n))&65535u)+1u;}
  atomicStore(&pixels[normal_base()+at],code);
 }
}

@compute @workgroup_size(8,8)
fn compact_hiz_fine(@builtin(global_invocation_id) id:vec3<u32>){
 if any(id.xy>=fine_dims()){return;}
 var d=0u;
 for(var y=0u;y<4u;y++){for(var x=0u;x<4u;x++){
  let q=id.xy*4u+vec2<u32>(x,y);
  if all(q<padded()){d=max(d,winner_depth_bits(atomicLoad(&fused_keys[index(q)])));}
 }}
 atomicStore(&pixels[fine_base()+id.x+id.y*fine_dims().x],d);
}

// One workgroup per 16x16 tile; each lane classifies a 4x4 cell.
// Unknown background is deliberately not certified empty. Partial cells
// and depth discontinuities stay dirty; complete stable cells retain
// their previous winners. The coarse maximum enables conservative
// culling before evaluating a mathematical patch.
var<workgroup> repair_max_depth:atomic<u32>;
@compute @workgroup_size(4,4)
fn compact_repair_mask(@builtin(workgroup_id) g:vec3<u32>,
 @builtin(local_invocation_id) l:vec3<u32>,@builtin(local_invocation_index) lane:u32){
 if lane==0u{atomicStore(&repair_max_depth,0u);}
 workgroupBarrier();
 let tile=g.xy*4u+l.xy;
 if all(tile<fine_dims()){
  var mask=0u;
  var valid=0u;
  var min_depth=0xffffffffu;
  var max_depth=0u;
  for(var y=0u;y<4u;y++){for(var x=0u;x<4u;x++){
   let q=tile*4u+vec2<u32>(x,y);
   if all(q<padded()){
    let key=atomicLoad(&fused_keys[index(q)]);
    if key==u64(0u){mask|=1u<<(x+4u*y);}
    else{
     let z=winner_depth_bits(key);
     min_depth=min(min_depth,z);max_depth=max(max_depth,z);valid+=1u;
    }
   }
  }}
  // Dilation within a small cell and depth-edge classification.
  // Mark the whole cell on a mixed silhouette / depth discontinuity.
  if valid!=0u{
   let z0=bitcast<f32>(min_depth);let z1=bitcast<f32>(max_depth);
   if mask!=0u||z1-z0>max(0.001,z0*0.025){mask=65535u;}
  }
  // Upper bit indicates existing surface coverage, not another dirty bit.
  // Coarse culling still uses the original unmodified mask.
  atomicStore(&pixels[fine_base()+tile.x+tile.y*fine_dims().x],mask|select(0u,65536u,uv_state_on()&&valid!=0u));
  atomicMax(&repair_max_depth,select(max_depth,0xffffffffu,mask!=0u));
 }
 workgroupBarrier();
 if lane==0u{
  atomicStore(&pixels[coarse_base()+g.x+g.y*coarse_dims().x],atomicLoad(&repair_max_depth));
 }
}


// UV continuation uses the reprojected, immutable metadata plane.
// One invocation owns one missing screen pixel. No cascading propagation
// through fabricated UVs, no interpolation of color or depth.
// One reservation per workgroup, not one contended CAS per candidate.
// Each attempted root costs four sites, conservatively including the
// optional refinements. Leave at least 3/4 of repair sites for DNA.
fn uv_repair_reserve_group(n:u32)->u32{
 let at=counter_base()+1u;
 let cap=u32(p.screen.w)/4u;
 for(var retry=0u;retry<16u;retry++){
  let used=atomicLoad(&pixels[at]);
  if used>=cap{return 0u;}
  let take=min(n,(cap-used)/4u);
  if take==0u{return 0u;}
  let r=atomicCompareExchangeWeak(&pixels[at],used,used+4u*take);
  if r.exchanged{return take;}
 }
 return 0u;
}
fn uv_seed_key(q:vec2<i32>)->u64{
 if any(q<vec2<i32>(0))||any(q>=vec2<i32>(padded())){return u64(0u);}
 let at=index(vec2<u32>(q));
 let m=atomicLoad(&fused_keys[count()+at]);
 if m==u64(0u){return m;}
 let color=atomicLoad(&fused_keys[at]);
 if color==u64(0u)||uv_meta_rank(m)!=winner_previous_rank(color){return u64(0u);}
 return m;
}
fn uv_seed_descriptor(m:u64)->u32{return u32((m>>24u)&u64(65535u));}
fn uv_seed_params(m:u64)->vec2<f32>{
 let code=u32(m)&0xffffffu;
 return vec2<f32>(f32(code&4095u),f32(code>>12u))/4095.0;
}
fn uv_seed_depth(m:u64)->f32{
 return bitcast<f32>((~uv_meta_rank(m)&0xffffff00u)|128u);
}
fn uv_repair_safe(e:DiffEval)->bool{
 if !e.valid||e.facing<=0.10{return false;}
 let a=length(e.du);let b=length(e.dv);
 return a>1e-4&&b>1e-4&&abs(diff_cross(e.du,e.dv))>max(1e-5,0.12*a*b);
}
struct UVPair{a:u64,b:u64,weight:f32};
fn uv_find_pair(q:vec2<i32>)->UVPair{
 // A true gap has support on opposite sides. Do not spend the
 // mathematical budget extrapolating every silhouette into the sky.
 let directions=array<vec2<i32>,4>(vec2<i32>(1,0),vec2<i32>(0,1),
   vec2<i32>(1,1),vec2<i32>(1,-1));
 for(var j=0u;j<4u;j++){
  var a=u64(0u);var b=u64(0u);var sa=0;var sb=0;
  // Sparse bounded search, including larger disocclusion stripes.
  for(var k=0u;k<5u;k++){
   let step=i32(1u<<k);
   if a==u64(0u){a=uv_seed_key(q-directions[j]*step);if a!=u64(0u){sa=step;}}
   if b==u64(0u){b=uv_seed_key(q+directions[j]*step);if b!=u64(0u){sb=step;}}
   if a!=u64(0u)&&b!=u64(0u){break;}
  }
  if a==u64(0u)||b==u64(0u)||uv_seed_descriptor(a)!=uv_seed_descriptor(b){continue;}
  let za=uv_seed_depth(a);let zb=uv_seed_depth(b);
  if abs(za-zb)>max(0.0005,min(za,zb)*0.08){continue;}
  let x=uv_seed_params(a);let y=uv_seed_params(b);
  let dy=fract(y.y-x.y+0.5)-0.5;
  if abs(x.x-y.x)>0.20||abs(dy)>0.20{continue;}
  return UVPair(a,b,f32(sa)/f32(sa+sb));
 }
 return UVPair(u64(0u),u64(0u),0.0);
}
var<workgroup> uv_tile_active:u32;
var<workgroup> uv_attempts:atomic<u32>;
var<workgroup> uv_granted:u32;
@compute @workgroup_size(8,8)
fn compact_uv_repair(@builtin(workgroup_id) g:vec3<u32>,
 @builtin(global_invocation_id) id:vec3<u32>,@builtin(local_invocation_index) lane:u32){
 if !NATIVE_UV_REPAIR{return;}
 if lane==0u{
  uv_tile_active=0u;atomicStore(&uv_attempts,0u);
  // A pair spanning a 32-pixel crack has a seed on each side.
  // Search only workgroups within a bounded halo of existing coverage.
  let center=vec2<i32>(g.xy*2u);
  let lo=max(center-4,vec2<i32>(0));
  let hi=min(center+5,vec2<i32>(fine_dims())-1);
  for(var y=lo.y;y<=hi.y;y++){
   for(var x=lo.x;x<=hi.x;x++){
    let word=atomicLoad(&pixels[fine_base()+u32(x)+u32(y)*fine_dims().x]);
    if (word&65536u)!=0u{uv_tile_active=1u;break;}
   }
   if uv_tile_active!=0u{break;}
  }
 }
 if workgroupUniformLoad(&uv_tile_active)==0u{return;}
 var pair=UVPair(u64(0u),u64(0u),0.0);
 var ticket=0xffffffffu;
 if all(id.xy<padded())&&uv_state_on(){
  let at=index(id.xy);
  if atomicLoad(&fused_keys[at])==u64(0u)&&repair_dirty(id.xy){
   pair=uv_find_pair(vec2<i32>(id.xy));
   if pair.a!=u64(0u){
    let d=uv_seed_descriptor(pair.a);
    if d>=256u&&d<palette[255u]&&(d-256u)%24u==0u{
     if palette[d+12u]==4u&&alpha_masks[1u+palette[d+13u]]==0xffffffffu{
      ticket=atomicAdd(&uv_attempts,1u);
     }
    }
   }
  }
 }
 workgroupBarrier();
 if lane==0u{uv_granted=uv_repair_reserve_group(atomicLoad(&uv_attempts));}
 let granted=workgroupUniformLoad(&uv_granted);
 if ticket>=granted{return;}
 let d=uv_seed_descriptor(pair.a);
 let ji=p.flags.x;
 let job=jobs[ji];
 let c=tube_curve(d);
 let a=uv_seed_params(pair.a);let b=uv_seed_params(pair.b);
 let delta=vec2<f32>(b.x-a.x,fract(b.y-a.y+0.5)-0.5);
 let initial=a+delta*pair.weight;
 let pixel_center=vec2<f32>(id.xy)+0.5;
 var uv=initial;
 var e=diff_eval(c,d,vec2<f32>(uv.x,fract(uv.y+1.0)),job);
 for(var i=0u;i<2u;i++){
  if !uv_repair_safe(e){return;}
  let error=pixel_center-e.xy;
  if dot(error,error)<=0.01{break;}
  uv+=diff_inverse(e,error);
  if any(abs(uv-initial)>vec2<f32>(0.035))||uv.x<0.0||uv.x>1.0{return;}
  e=diff_eval(c,d,vec2<f32>(uv.x,fract(uv.y+1.0)),job);
 }
 if !uv_repair_safe(e)||dot(e.xy-pixel_center,e.xy-pixel_center)>0.0225{return;}
 let za=uv_seed_depth(pair.a);let zb=uv_seed_depth(pair.b);
 let margin=max(0.0005,min(za,zb)*0.02);
 if e.z<min(za,zb)-margin||e.z>max(za,zb)+margin{return;}
 // Never replace the actual smooth-union calculation with a base tube.
 if fork_ring_near(d,e.pos,0.0001,c.margin){return;}
 let hit=fused_project_xy(pixel_center,e.z);
 if !hit.valid{return;}
 let sample=LocalSample(vec3<f32>(0.0),0u,vec3<f32>(0.0),true,
    d|(oct_encode(e.normal)<<16u),vec2<f32>(uv.x,fract(uv.y+1.0)));
 fused_write(sample,job,hit);
}
