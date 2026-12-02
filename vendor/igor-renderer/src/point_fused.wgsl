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
// Shared, unchanged single-pixel depth/owner reduction.
fn fused_sample(s:LocalSample,job:Job){
  if !s.valid{return;}
  let relative=deform_wind(world_point(s.pos,job),s.word,job);
  let z=dot(relative,p.forward.xyz);
  if z<=p.eye_near.w{return;}
  let xy=projected_pixel(relative,z);
  if any(xy<vec2<f32>(0.0))||any(xy>=vec2<f32>(padded())){return;}
  let at=index(vec2<u32>(xy));
  let depth=bitcast<u32>(z);
  // A strictly closer existing winner can never be replaced by this point.
  // Equal depths must still participate in the original RGB/ID tie break.
  let previous=atomicLoad(&fused_keys[at]);
  if u32(previous>>32u)>~depth{return;}
  if !mask_coverage(s.descriptor,s.bary){return;}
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
fn native_domain_visible(b:Block,job:Job)->bool{
 if !visible(b){return false;}
 if hierarchy_on()&&atomicLoad(&pixels[marks_base()+job._pad1])==0u{return false;}
 if p.up.w>0.5&&p.flags.y!=0u&&covered(b){return false;}
 return true;
}
// Reserve the actual number of generated sites before evaluating them.
fn native_reserve_grid(requested_grid:vec2<u32>)->vec2<u32>{
 if any(requested_grid==vec2<u32>(0u)){return vec2<u32>(0u);}
 let at=count()*2u+1u;
 let budget=u32(p.screen.w);
 loop{
  let used=atomicLoad(&pixels[at]);
  if used>=budget{return vec2<u32>(0u);}
  let g=native_limit_grid(requested_grid,budget-used);
  let n=g.x*g.y;
  if n==0u{return vec2<u32>(0u);}
  let reservation=atomicCompareExchangeWeak(&pixels[at],used,used+n);
  if reservation.exchanged{return g;}
 }
 return vec2<u32>(0u);
}
var<workgroup> native_parts:vec2<u32>;
var<workgroup> native_grid:vec2<u32>;
fn native_near_paint(g:vec3<u32>,lane:u32,job:Job){
 if lane==0u{
  local_block=blocks[job_block_index(job,g.x)];
  active_block=select(0u,1u,native_domain_visible(native_swept(local_block,job),job));
  if active_block!=0u{
   native_parts=native_split(local_block,job);
   atomicAdd(&pixels[count()*2u],1u);
  }
 }
 if workgroupUniformLoad(&active_block)==0u{return;}
 let parts=workgroupUniformLoad(&native_parts);
 for(var a=0u;a<parts.x;a++){
  for(var b=0u;b<parts.y;b++){
   let uv0=vec2<f32>(f32(a),f32(b))/vec2<f32>(parts);
   let uv1=vec2<f32>(f32(a+1u),f32(b+1u))/vec2<f32>(parts);
   if lane==0u{
    native_grid=vec2<u32>(0u);
    if atomicLoad(&pixels[count()*2u+1u])<u32(p.screen.w){
     native_grid=native_reserve_grid(native_camera_grid(local_block,job,uv0,uv1));
    }
   }
   let grid=workgroupUniformLoad(&native_grid);
   for(var i=lane;i<grid.x*grid.y;i+=128u){
    let uv=native_grid_uv(i,grid,uv0,uv1);
    fused_sample(native_camera_sample(local_block.start,uv,job),job);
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
 let uv0=vec2<f32>(0.0);let uv1=vec2<f32>(1.0);
 if atomicLoad(&pixels[count()*2u+1u])>=u32(p.screen.w){return;}
 let grid=native_reserve_grid(native_camera_grid(b,job,uv0,uv1));
 if grid.x==0u||grid.y==0u{return;}
 atomicAdd(&pixels[count()*2u],1u);
 for(var j=0u;j<grid.x*grid.y;j++){
  let uv=native_grid_uv(j,grid,uv0,uv1);
  fused_sample(native_camera_sample(b.start,uv,job),job);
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
   atomicAdd(&pixels[count()*2u+2u],1u);
   atomicAdd(&pixels[count()*2u+3u],(b.count+job.stride-1u)/job.stride);
   active_block=0u;
  }
  camera_density=1u;
  if active_block!=0u{
   camera_density=near_density(swept,job);
   atomicAdd(&pixels[count()*2u],1u);
   atomicAdd(&pixels[count()*2u+1u],(b.count+job.stride-1u)/job.stride*camera_density);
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
