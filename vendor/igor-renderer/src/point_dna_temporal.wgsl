// Reproject the last complete keyframe, not an accumulated image.
// Camera coordinates are relative to the old and new eyes respectively.
struct Reprojection {
 old_forward:vec4<f32>,old_right:vec4<f32>,old_up:vec4<f32>,
 new_forward:vec4<f32>,new_right:vec4<f32>,new_up:vec4<f32>,
 delta_near:vec4<f32>,offsets:vec4<f32>,size:vec4<u32>,
}
@group(0) @binding(0) var<storage,read> history:array<u64>;
@group(0) @binding(1) var<storage,read_write> winners:array<atomic<u64>>;
@group(0) @binding(2) var<uniform> p:Reprojection;
fn temporal_oct12(code:u32)->vec3<f32>{
 let xy=vec2<f32>(f32(code&63u),f32((code>>6u)&63u))*(2.0/63.0)-1.0;
 var n=vec3<f32>(xy,1.0-abs(xy.x)-abs(xy.y));
 if n.z<0.0{n=vec3<f32>((1.0-abs(n.yx))*select(vec2<f32>(-1.0),vec2<f32>(1.0),n.xy>=vec2<f32>(0.0)),n.z);}
 return normalize(n);
}
// Stochastic rounding prevents tiny persistent camera steps from sticking
// to one of the 64 fractional grid positions indefinitely.
fn temporal_noise(x:u32)->f32{
 var h=x;
 h=(h^(h>>16u))*0x7feb352du;
 h=(h^(h>>15u))*0x846ca68bu;
 h=h^(h>>16u);
 return f32(h&65535u)/65536.0;
}
fn reproject_key(id:vec2<u32>,at:u32,key:u64,carry_uv:bool){
 if key==u64(0u){return;}
 let high=u32(key>>32u);
 let low=u32(key);
 let bits=~high;
 let z=bitcast<f32>(select(bits,(bits&0xffffff00u)|128u,NATIVE_SUBPIXEL));
 let sub=((high&255u)<<4u)|((low>>16u)&15u);
 let frac=select(vec2<f32>(0.5),(vec2<f32>(f32(sub&63u),f32(sub>>6u))+0.5)/64.0,NATIVE_SUBPIXEL);
 let half_screen=vec2<f32>(p.size.xy)*0.5;
 let uv=(vec2<f32>(id)+frac-half_screen-p.offsets.xy)/vec2<f32>(p.old_right.w,p.old_up.w);
 let relative=z*(p.old_forward.xyz+uv.x*p.old_right.xyz-uv.y*p.old_up.xyz)+p.delta_near.xyz;
 // Discard samples whose normal has clearly turned away since the
 // preceding frame. Keep grazing samples and originally backfacing
 // samples, which may be legitimate on open surfaces.
 if NATIVE_SUBPIXEL{
  let n=temporal_oct12(low>>20u);
  let old_relative=relative-p.delta_near.xyz;
  if dot(n,old_relative)<=0.08*length(old_relative)&&dot(n,relative)>0.12*length(relative){return;}
 }
 let new_z=dot(relative,p.new_forward.xyz);
 if new_z<=p.delta_near.w{return;}
 let xy=half_screen+p.offsets.zw+vec2<f32>(dot(relative,p.new_right.xyz)*p.new_right.w,-dot(relative,p.new_up.xyz)*p.new_up.w)/new_z;
 if any(xy<vec2<f32>(0.0))||any(xy>=vec2<f32>(p.size.xy)){return;}
 if NATIVE_SUBPIXEL{
  let seed=at^(p.size.z*0x9e3779b9u);
  let noise=vec2<f32>(temporal_noise(seed),temporal_noise(seed^0x85ebca6bu));
  // Quantize relative to bin centers; allow carry across pixel edges.
  // Deterministic nearest-bin rounding in masked mode. The former
  // stochastic mode remains available for comparison.
  let q=vec2<i32>(floor(xy*64.0-0.5+select(noise,vec2<f32>(0.5),NATIVE_MASKED_REPAIR)));
  if any(q<vec2<i32>(0))||any(q>=vec2<i32>(p.size.xy)*64){return;}
  let dst=vec2<u32>(q/64);
  let subxy=vec2<u32>(q%64);
  let packed=subxy.x|(subxy.y<<6u);
  let new_high=((~bitcast<u32>(new_z))&0xffffff00u)|(packed>>4u);
  let new_low=(low&0xfff0ffffu)|((packed&15u)<<16u);
  let dest=dst.x+dst.y*p.size.x;
  // During inverse image warp the second *current* plane is scratch.
  // The immutable second history plane remains a real hidden surface.
  let plane=select(0u,p.size.x*p.size.y,(p.size.w&4u)!=0u);
  atomicMax(&winners[plane+dest],(u64(new_high)<<32u)|u64(new_low));
  if carry_uv&&(p.size.w&1u)!=0u{
   let count=p.size.x*p.size.y;
   let m=history[count+at];
   if m!=u64(0u)&&(u32(m>>32u)&0xffffff00u)==(high&0xffffff00u){
    let moved=(u64(new_high&0xffffff00u)<<32u)|(m&((u64(1u)<<40u)-u64(1u)));
    atomicMax(&winners[count+dest],moved);
   }
  }
 }else{
  let dst=vec2<u32>(xy);
  let projected=(u64(~bitcast<u32>(new_z))<<32u)|u64(low);
  atomicMax(&winners[dst.x+dst.y*p.size.x],projected);
 }
}

// In sparse mode retain at least one real sample from every nonempty
// 2x2 source cell per layer. Prefer the closest (not averaged) sample.
fn reproject_seed(origin:vec2<u32>,layer:u32,stride:u32){
 let count=p.size.x*p.size.y;
 var best=u64(0u);var source=origin;
 for(var y=0u;y<stride;y++){
  for(var x=0u;x<stride;x++){
   let q=origin+vec2<u32>(x,y);
   if any(q>=p.size.xy){continue;}
   let key=history[layer*count+q.x+q.y*p.size.x];
   if key>best{best=key;source=q;}
  }
 }
 if best!=u64(0u){
  reproject_key(source,source.x+source.y*p.size.x,best,layer==0u);
 }
}
@compute @workgroup_size(8,8)
fn reproject(@builtin(global_invocation_id) id:vec3<u32>){
 let stride=select(1u,2u,(p.size.w&8u)!=0u);
 let q=id.xy*stride;
 if any(q>=p.size.xy){return;}
 if stride==1u{
  let at=q.x+q.y*p.size.x;
  reproject_key(q,at,history[at],true);
  if (p.size.w&2u)!=0u{
   reproject_key(q,at,history[p.size.x*p.size.y+at],false);
  }
 }else{
  reproject_seed(q,0u,stride);
  if (p.size.w&2u)!=0u{reproject_seed(q,1u,stride);}
 }
}

// Image-only backward mapping. A source sample defines a local tangent
// plane. Intersect the new pixel ray with that plane, project into the
// immutable image, then check the actual stored source sample before
// accepting the result. No geometry, UV search or forward point cloud.
fn image_depth(key:u64)->f32{
 return bitcast<f32>(((~u32(key>>32u))&0xffffff00u)|128u);
}
fn image_fraction(key:u64)->vec2<f32>{
 let high=u32(key>>32u);let low=u32(key);
 let sub=((high&255u)<<4u)|((low>>16u)&15u);
 return (vec2<f32>(f32(sub&63u),f32(sub>>6u))+0.5)/64.0;
}
fn image_new_ray(xy:vec2<f32>)->vec3<f32>{
 let uv=(xy-vec2<f32>(p.size.xy)*0.5-p.offsets.zw)/vec2<f32>(p.new_right.w,p.new_up.w);
 return p.new_forward.xyz+uv.x*p.new_right.xyz-uv.y*p.new_up.xyz;
}
fn image_old_ray(xy:vec2<f32>)->vec3<f32>{
 let uv=(xy-vec2<f32>(p.size.xy)*0.5-p.offsets.xy)/vec2<f32>(p.old_right.w,p.old_up.w);
 return p.old_forward.xyz+uv.x*p.old_right.xyz-uv.y*p.old_up.xyz;
}
fn image_old_project(r:vec3<f32>,z:f32)->vec2<f32>{
 return vec2<f32>(p.size.xy)*0.5+p.offsets.xy+
  vec2<f32>(dot(r,p.old_right.xyz)*p.old_right.w,-dot(r,p.old_up.xyz)*p.old_up.w)/z;
}
fn image_seed(q:vec2<i32>)->u64{
 if any(q<vec2<i32>(0))||any(q>=vec2<i32>(p.size.xy)){return u64(0u);}
 let at=u32(q.x)+u32(q.y)*p.size.x;
 return atomicLoad(&winners[p.size.x*p.size.y+at]);
}
fn image_pack(key:u64,z:f32)->u64{
 // Target is the pixel center, not a forward scatter coordinate.
 let sub=32u|(32u<<6u);
 let high=((~bitcast<u32>(z))&0xffffff00u)|(sub>>4u);
 let low=(u32(key)&0xfff0ffffu)|((sub&15u)<<16u);
 return (u64(high)<<32u)|u64(low);
}
fn image_try_sample(key:u64,src:vec2<u32>,old_xy:vec2<f32>,old_pred_z:f32,
 normal:vec3<f32>,ray:vec3<f32>,pred_z:f32)->u64{
 if key==u64(0u){return u64(0u);}
 let z=image_depth(key);
 if abs(z-old_pred_z)>max(0.00015,old_pred_z*0.012){return u64(0u);}
 let n=temporal_oct12(u32(key)>>20u);
 if dot(n,normal)<0.90{return u64(0u);}
 let sample_xy=vec2<f32>(src)+image_fraction(key);
 // Never invent an image sample further than a real source pixel.
 if any(abs(sample_xy-old_xy)>vec2<f32>(1.0)){return u64(0u);}
 let r=z*image_old_ray(sample_xy)+p.delta_near.xyz;
 let denom=dot(n,ray);
 if denom>=-0.12*length(ray){return u64(0u);}
 let new_z=dot(n,r)/denom;
 if new_z<=p.delta_near.w||abs(new_z-pred_z)>max(0.00015,pred_z*0.015){return u64(0u);}
 // Verify the refined target still maps to the sampled source pixel,
 // allowing only subpixel error from the local planar approximation.
 let refined=ray*new_z-p.delta_near.xyz;
 let refined_z=dot(refined,p.old_forward.xyz);
 if refined_z<=p.delta_near.w{return u64(0u);}
 let refined_xy=image_old_project(refined,refined_z);
 if any(abs(refined_xy-sample_xy)>vec2<f32>(1.0)){return u64(0u);}
 return image_pack(key,new_z);
}
fn image_inverse(seed:u64,source:vec2<i32>,ray:vec3<f32>)->u64{
 let normal=temporal_oct12(u32(seed)>>20u);
 let denom=dot(normal,ray);
 if denom>=-0.12*length(ray){return u64(0u);}
 let pos=image_depth(seed)*image_new_ray(vec2<f32>(source)+image_fraction(seed));
 let z=dot(normal,pos)/denom;
 if z<=p.delta_near.w{return u64(0u);}
 let old=ray*z-p.delta_near.xyz;
 let old_z=dot(old,p.old_forward.xyz);
 if old_z<=p.delta_near.w{return u64(0u);}
 let xy=image_old_project(old,old_z);
 if any(xy<vec2<f32>(0.0))||any(xy>=vec2<f32>(p.size.xy)){return u64(0u);}
 let src=vec2<u32>(xy);let at=src.x+src.y*p.size.x;
 let a=image_try_sample(history[at],src,xy,old_z,normal,ray,z);
 let b=image_try_sample(history[p.size.x*p.size.y+at],src,xy,old_z,normal,ray,z);
 return max(a,b);
}
var<workgroup> image_tile_has_seed:atomic<u32>;
@compute @workgroup_size(8,8)
fn gather_image(@builtin(global_invocation_id) id:vec3<u32>,
 @builtin(local_invocation_index) lane:u32){
 if lane==0u{atomicStore(&image_tile_has_seed,0u);}
 workgroupBarrier();
 let q=vec2<i32>(id.xy);
 let seed=image_seed(q);
 if seed!=u64(0u){atomicOr(&image_tile_has_seed,1u);}
 workgroupBarrier();
 // Completely empty tiles cannot produce a local inverse. They are
 // left to the existing masked DNA repair.
 if atomicLoad(&image_tile_has_seed)==0u||any(id.xy>=p.size.xy){return;}
 let at=id.x+id.y*p.size.x;
 if seed!=u64(0u){
  atomicStore(&winners[at],seed);return;
 }
 let ray=image_new_ray(vec2<f32>(id.xy)+0.5);
 let directions=array<vec2<i32>,8>(vec2<i32>(1,0),vec2<i32>(-1,0),
  vec2<i32>(0,1),vec2<i32>(0,-1),vec2<i32>(1,1),vec2<i32>(-1,1),
  vec2<i32>(1,-1),vec2<i32>(-1,-1));
 var best=u64(0u);var tried=0u;
 // Limit expensive inverse solves to two actual seeds per target.
 // Search is read-only against the completed scratch plane; repaired
 // pixels never recursively become new seeds in the same dispatch.
 for(var k=0u;k<3u;k++){
  let step=i32(1u<<k);
  for(var j=0u;j<8u;j++){
   let source=q+directions[j]*step;
   let key=image_seed(source);
   if key==u64(0u){continue;}
   best=max(best,image_inverse(key,source,ray));
   tried+=1u;
   if tried>=2u{break;}
  }
  if tried>=2u||best!=u64(0u){break;}
 }
 if best!=u64(0u){atomicStore(&winners[at],best);}
}
