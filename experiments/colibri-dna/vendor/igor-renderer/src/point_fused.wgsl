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
  let d=~u32(atomicLoad(&fused_keys[index(vec2<u32>(x,y))])>>32u);
  if d>=key{return 1u;}
 }}
 return 2u;
}
// Share the exact live-depth test and defer tube normal evaluation.
struct FusedProjection { at:u32, depth:u32, previous:u64, valid:bool }
fn fused_project(pos:vec3<f32>,word:u32,job:Job)->FusedProjection{
 let relative=deform_wind(world_point(pos,job),word,job);
 let z=dot(relative,p.forward.xyz);
 if z<=p.eye_near.w{return FusedProjection(0u,0u,u64(0u),false);}
 let xy=projected_pixel(relative,z);
 return fused_project_xy(xy,z);
}
fn fused_project_xy(xy:vec2<f32>,z:f32)->FusedProjection{
 if z<=p.eye_near.w||any(xy<vec2<f32>(0.0))||any(xy>=vec2<f32>(padded())){
  return FusedProjection(0u,0u,u64(0u),false);
 }
 let at=index(vec2<u32>(xy));
 let depth=bitcast<u32>(z);
 let previous=atomicLoad(&fused_keys[at]);
 return FusedProjection(at,depth,previous,u32(previous>>32u)<=~depth);
}
fn fused_sample(s:LocalSample,job:Job){
 if !s.valid{return;}
 let hit=fused_project(s.pos,s.word,job);
 if hit.valid{fused_write(s,job,hit);}
}
fn fused_write(s:LocalSample,job:Job,hit:FusedProjection){
  let at=hit.at;let depth=hit.depth;let previous=hit.previous;
  if !mask_coverage(s.descriptor,s.bary){return;}
  if NATIVE_COMPACT{
   // One coherent winner: exact depth + RGB565 + oct16.
   let c=vec3<u32>(round(detailed_rgb(s.descriptor,s.bary)*vec3<f32>(31.0,63.0,31.0)));
   let rgb=c.x|(c.y<<5u)|(c.z<<11u);
   let normal=recipe_normal(s.descriptor,job);
   atomicMax(&fused_keys[at],(u64(~depth)<<32u)|u64((normal<<16u)|rgb));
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
fn native_prepare_ring(d:u32,t:f32,at:u32,surface:NativeSurface,view:NativeCamera,job:Job)->NativeRing{
 var r=native_ring(d,t,at,surface);
 if NATIVE_SURFACE&&native_rigid(job){
  // A baked identity cell uses the base surface even inside a fork ring.
  // Align its eight angular bits with the low bit of each nibble.
  var mask=0xffffffffu;
  if r.linked!=0u{
   let table=palette[253u];
   if table==0u{return r;}
   let row=table+3u*((d-256u)/24u);
   mask=(palette[row+2u]>>min(u32(t*4.0),3u))&0x11111111u;
   if mask==0u{return r;}
  }
  let q=native_camera_coefficients(view,r.center,r.radius.x,mat2x3<f32>(r.ex,r.ey));
  r.screen_center=q[0];
  r.screen_x=q[1];
  r.screen_y=q[2];
  r.screen_mask=mask;
 }
 return r;
}
fn native_paint_ring_site(d:u32,r:NativeRing,f:f32,job:Job){
 let theta=f*6.28318530718;
 native_paint_ring_radial(d,r,f,vec2<f32>(cos(theta),sin(theta)),job);
}
fn native_paint_ring_radial(d:u32,r:NativeRing,f:f32,cs:vec2<f32>,job:Job){
 // The projected function yields (x*z,y*z,z) directly. Perspective
 // division, visibility and winner reduction are still necessary.
 if NATIVE_SURFACE&&(r.screen_mask==0xffffffffu||(r.screen_mask&(1u<<(4u*min(u32(f*8.0),7u))))!=0u){
  let q=r.screen_center+r.screen_x*cs.x+r.screen_y*cs.y;
  if q.z<=p.eye_near.w{return;}
  let xy=p.screen.xy*0.5+p.atmosphere.zw+f32(p.flags.z)+q.xy/q.z;
  let hit=fused_project_xy(xy,q.z);
  if !hit.valid{return;}
  let n=native_ring_normal(r,r.ex*cs.x+r.ey*cs.y,cs);
  // fused_write only uses the descriptor and UV for material and normal.
  let sample=LocalSample(vec3<f32>(0.0),0u,vec3<f32>(0.0),true,d|(oct_encode(n)<<16u),vec2<f32>(r.t,f));
  fused_write(sample,job,hit);
  return;
 }
 let radial=r.ex*cs.x+r.ey*cs.y;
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
  let n=native_ring_normal(r,radial,cs);
  let s=LocalSample(pos,0u,vec3<f32>(0.0),true,d|(oct_encode(n)<<16u),vec2<f32>(r.t,f));
  fused_write(s,job,hit);
  return;
 }
 // A moved fork sample cannot be rejected using the old point depth.
 if native_rigid(job){
  let q=world_point(pos,job);
  let e=vec3<f32>(native_margin(d)*job.origin_scale.w+0.00001);
  if !visible(Block(q-e,d,q+e,1u)){return;}
 }
 let n=native_ring_normal(r,radial,cs);
 let joined=fork_surface_cached(d,tube_curve(d),r.t,f,pos,oct_decode(oct_encode(n)));
 if !joined.valid{return;}
 fused_sample(LocalSample(joined.pos,0u,vec3<f32>(0.0),true,
   d|(oct_encode(joined.normal)<<16u),vec2<f32>(r.t,f)),job);
}
fn native_domain_visible(b:Block,job:Job)->bool{
 if hierarchy_on()&&atomicLoad(&pixels[marks_base()+job._pad1])==0u{return false;}
 let occlusion=p.up.w>0.5&&p.flags.y!=0u;
 let live=NATIVE_COMPACT&&job.band>=2u;
 if native_grid_cached(job)&&!occlusion&&!live{return true;}
 let swept=native_swept(b,job);
 if !native_grid_cached(job)&&!visible(swept){return false;}
 // Sparse wood often leaves holes elsewhere in a 4x4 Hi-Z tile. Test
 // the actual covered pixels for tiny domains, including this paint band.
 if live{
  let near=near_depth(swept);
  if native_small_candidate(swept,near){
   let rect=native_footprint(swept,near);
   let upper=vec2<f32>(padded()-1u);
   let a=vec2<u32>(clamp(floor(rect.center-rect.outer),vec2<f32>(0.0),upper));
   let e=vec2<u32>(clamp(floor(rect.center+rect.outer),vec2<f32>(0.0),upper));
   if all(e-a<=vec2<u32>(1u)){
    let depth=bitcast<u32>(near-0.0001*max(1.0,near));
    for(var y=a.y;y<=e.y;y++){for(var x=a.x;x<=e.x;x++){
     let key=atomicLoad(&fused_keys[index(vec2<u32>(x,y))]);
     if ~u32(key>>32u)>=depth{return true;}
    }}
    return false;
   }
  }
 }
 return !occlusion||!covered(swept);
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
// A far workgroup traverses four spatial leaves. A packed visibility range
// can straddle leaves; defer those lanes to the individual domain tests.
var<workgroup> native_leaf_visible:array<u32,4>;
fn native_test_leaf(job:Job,first:u32,occlusion:bool)->u32{
 if first>=job.n{return 0u;}
 let leaf=job_block_index(job,first)/32u;
 if job_block_index(job,min(first+31u,job.n-1u))/32u!=leaf{return 1u;}
 let at=leaf*6u;
 let lo=bitcast<vec3<f32>>(vec3<u32>(points[at],points[at+1u],points[at+2u]));
 let hi=bitcast<vec3<f32>>(vec3<u32>(points[at+3u],points[at+4u],points[at+5u]));
 let swept=native_swept(Block(lo,0u,hi,0u),job);
 if !visible(swept){return 0u;}
 return u32(!occlusion||!covered(swept));
}
// Reduce local demand before touching the shared global counter. All
// invocations reach the barriers even for empty or out-of-range domains.
var<workgroup> native_demand_sites:atomic<u32>;
var<workgroup> native_demand_patches:atomic<u32>;
fn native_measure_patch(b:Block,job:Job,uv0:vec2<f32>,uv1:vec2<f32>)->vec2<u32>{
 let grid=native_camera_grid(b,job,uv0,uv1,(p.flags.y&2u)!=0u);
 let n=grid.x*grid.y;
 if n!=0u{
  atomicAdd(&native_demand_sites,n);
  atomicAdd(&native_demand_patches,1u);
 }
 return grid;
}
@compute @workgroup_size(128)
fn fused_native_demand(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_index) lane:u32){
 let job=jobs[p.flags.x+g.y];
 if job.band>=2u&&lane<4u{
  native_leaf_visible[lane]=native_test_leaf(job,g.x*128u+lane*32u,(p.flags.y&2u)!=0u);
 }
 if lane==0u{
  atomicStore(&native_demand_sites,0u);
  atomicStore(&native_demand_patches,0u);
  if job.band<2u&&g.x<job.n{
   local_block=blocks[job_block_index(job,g.x)];
   native_parts=vec2<u32>(0u);
   if visible(native_swept(local_block,job)){native_parts=native_split(local_block,job);}
   if native_grid_cached(job){atomicStore(&pixels[native_grid_address(job,g.x)],native_grid_pack(native_parts));}
  }
 }
 workgroupBarrier();
 if job.band>=2u{
  let i=g.x*128u+lane;
  if i<job.n{
   var grid=vec2<u32>(0u);
   if native_leaf_visible[lane/32u]!=0u{
    let b=blocks[job_block_index(job,i)];
    if visible(native_swept(b,job)){
     grid=native_measure_patch(b,job,vec2<f32>(0.0),vec2<f32>(1.0));
    }
   }
   if native_grid_cached(job){atomicStore(&pixels[native_grid_address(job,i)],native_grid_pack(grid));}
  }
 }else if g.x<job.n{
  let parts=native_parts;
  for(var i=lane;i<parts.x*parts.y;i+=128u){
   let a=i%parts.x;let j=i/parts.x;
   let grid=native_measure_patch(local_block,job,vec2<f32>(f32(a),f32(j))/vec2<f32>(parts),
     vec2<f32>(f32(a+1u),f32(j+1u))/vec2<f32>(parts));
   if native_grid_cached(job){atomicStore(&pixels[native_grid_address(job,g.x)+1u+i],native_grid_pack(grid));}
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
 let budget=u32(p.screen.w);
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
 return native_reserve_fair_grid(native_fair_grid(requested_grid));
}
fn native_reserve_fair_grid(fair_grid:vec2<u32>)->vec2<u32>{
 let at=counter_base()+1u;
 let budget=u32(p.screen.w);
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
var<workgroup> native_basis_address:u32;
var<workgroup> native_span:NativeSurface;
var<workgroup> native_view:NativeCamera;
var<workgroup> native_eye:vec3<f32>;
var<workgroup> native_can_cull:bool;
// Retain the complete ring if the differential cannot certify a facing interval.
fn native_local_eye(job:Job)->vec3<f32>{
 return rotate_point(-job.origin_scale.xyz,vec4<f32>(-job.rotation.xyz,job.rotation.w))/job.origin_scale.w;
}
fn native_sector_safe(b:Block,job:Job,eye:vec3<f32>)->bool{
 if !NATIVE_FAST||!native_rigid(job){return false;}
 if near_depth(native_swept(b,job))<=p.eye_near.w+0.001{return false;}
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
fn native_ring_walk(d:u32,r:NativeRing,grid:vec2<u32>,row:u32,
 uv0:vec2<f32>,uv1:vec2<f32>,lane:u32,width:u32,job:Job,sector:vec2<f32>){
 if !NATIVE_FAST||grid.y<=4u{
  for(var j=lane;j<grid.y;j+=width){
   native_paint_ring_site(d,r,native_ring_f(j,grid.y,row,uv0,uv1),job);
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
   native_paint_ring_radial(d,r,f,cs,job);
   cs=vec2<f32>(cs.x*step_cs.x-cs.y*step_cs.y,cs.y*step_cs.x+cs.x*step_cs.y);
   j+=width;step_index+=1u;
  }
 }
}
var<workgroup> native_sectors:array<vec2<f32>,16>;
fn native_paint_tube_grid(d:u32,grid:vec2<u32>,uv0:vec2<f32>,uv1:vec2<f32>,lane:u32,job:Job){
 var width=8u;
 if grid.y>8u{width=16u;}
 if grid.y>16u{width=32u;}
 if grid.y>32u{width=64u;}
 if grid.y>64u{width=128u;}
 let rings=128u/width;
 let ring_lane=lane/width;let angular_lane=lane%width;
 for(var first=0u;first<grid.x;first+=rings){
  let row=first+ring_lane;
  if angular_lane==0u&&row<grid.x{
   let ring=native_prepare_ring(d,native_ring_t(row,grid.x,uv0,uv1),native_basis_address,native_span,native_view,job);
   native_rings[ring_lane]=ring;
   native_sectors[ring_lane]=native_ring_sector(ring,native_eye,native_can_cull);
  }
  workgroupBarrier();
  if row<grid.x{
   let r=native_rings[ring_lane];
   native_ring_walk(d,r,grid,row,uv0,uv1,angular_lane,width,job,native_sectors[ring_lane]);
  }
  workgroupBarrier();
 }
}
fn native_near_paint(g:vec3<u32>,lane:u32,job:Job){
 if lane==0u{
  let cached=native_grid_cached(job);
  if cached{native_parts=native_grid_unpack(atomicLoad(&pixels[native_grid_address(job,g.x)]));}
  active_block=0u;
  if !cached||native_parts.x!=0u{
   local_block=blocks[job_block_index(job,g.x)];
   active_block=u32(native_domain_visible(local_block,job));
  }
  if active_block!=0u{
   if !cached{native_parts=native_split(local_block,job);}
   native_kind=palette[local_block.start+12u];
   atomicAdd(&pixels[counter_base()],1u);
  }
 }
 if workgroupUniformLoad(&active_block)==0u{return;}
 let parts=workgroupUniformLoad(&native_parts);
 let kind=workgroupUniformLoad(&native_kind);
 var ring_ready=false;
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
     }else{requested=native_camera_grid(local_block,job,uv0,uv1,true);}
     native_grid=native_reserve_grid(requested);
     if NATIVE_RING_CACHE&&kind==4u&&native_grid.y>=4u&&!ring_ready{
      let d=local_block.start;
      native_eye=native_local_eye(job);
      native_can_cull=native_sector_safe(local_block,job,native_eye);
      if NATIVE_SURFACE{
       native_basis_address=native_surface_at(d);
       if native_basis_address!=0u{native_span=native_surface(d,native_basis_address);}
       if native_rigid(job){native_view=native_camera_transform(job,cylinder_end(d).xyz);}
      }
      ring_ready=true;
     }
    }
   }
   let grid=workgroupUniformLoad(&native_grid);
   if kind==4u&&NATIVE_RING_CACHE&&grid.y>=4u{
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
// Claim a whole workgroup's fair grids when they fit. At the budget
// boundary individual grids still use the original bounded reservation.
var<workgroup> far_sites:atomic<u32>;
var<workgroup> far_domains:atomic<u32>;
var<workgroup> far_reserved:u32;
fn native_reserve_batch(sites:u32)->bool{
 if sites==0u{return false;}
 let at=counter_base()+1u;
 let budget=u32(p.screen.w);
 loop{
  let used=atomicLoad(&pixels[at]);
  if used>=budget||sites>budget-used{return false;}
  if atomicCompareExchangeWeak(&pixels[at],used,used+sites).exchanged{return true;}
 }
 return false;
}
@compute @workgroup_size(128)
fn fused_native_far(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_index) lane:u32){
 let job=jobs[p.flags.x+g.y];
 let first=g.x*128u;
 if lane<4u{
  native_leaf_visible[lane]=native_test_leaf(job,first+lane*32u,p.up.w>0.5&&p.flags.y!=0u);
 }
 workgroupBarrier();
 let i=first+lane;
 let uv0=vec2<f32>(0.0);let uv1=vec2<f32>(1.0);
 var b:Block;
 var grid=vec2<u32>(0u);
 if i<job.n&&native_leaf_visible[lane/32u]!=0u&&atomicLoad(&pixels[counter_base()+1u])<u32(p.screen.w){
  let cached=native_grid_cached(job);
  var requested=vec2<u32>(0u);
  if cached{requested=native_grid_unpack(atomicLoad(&pixels[native_grid_address(job,i)]));}
  if !cached||requested.x!=0u{
   b=blocks[job_block_index(job,i)];
   if native_domain_visible(b,job){
    if !cached{requested=native_camera_grid(b,job,uv0,uv1,true);}
    grid=native_fair_grid(requested);
   }
  }
 }
 if grid.x!=0u{
  atomicAdd(&far_sites,grid.x*grid.y);
  atomicAdd(&far_domains,1u);
 }
 workgroupBarrier();
 if lane==0u{
  far_reserved=u32(native_reserve_batch(atomicLoad(&far_sites)));
  if far_reserved!=0u{atomicAdd(&pixels[counter_base()],atomicLoad(&far_domains));}
 }
 let reserved=workgroupUniformLoad(&far_reserved);
 if grid.x==0u{return;}
 if reserved==0u{
  grid=native_reserve_fair_grid(grid);
  if grid.x==0u{return;}
  atomicAdd(&pixels[counter_base()],1u);
 }
 if NATIVE_RING_CACHE&&palette[b.start+12u]==4u{
  let at=native_surface_at(b.start);
  var surface:NativeSurface;
  var view:NativeCamera;
  if at!=0u{surface=native_surface(b.start,at);}
  if NATIVE_SURFACE&&native_rigid(job){view=native_camera_transform(job,cylinder_end(b.start).xyz);}
  let eye=native_local_eye(job);
  let can_cull=native_sector_safe(b,job,eye);
  for(var row=0u;row<grid.x;row++){
   let r=native_prepare_ring(b.start,native_ring_t(row,grid.x,uv0,uv1),at,surface,view,job);
   native_ring_walk(b.start,r,grid,row,uv0,uv1,0u,1u,job,native_ring_sector(r,eye,can_cull));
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
  if all(q<padded()){d=max(d,~u32(atomicLoad(&fused_keys[index(q)])>>32u));}
 }}
 atomicStore(&pixels[fine_base()+id.x+id.y*fine_dims().x],d);
}
