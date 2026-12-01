// Appended to the shared camera geometry and recipe code. Binding 7 is
// the packed winner buffer in this module, not the shadow map.
// Invert both words so a zero-cleared buffer and atomicMax implement
// exactly the baseline's lexicographic minimum (depth, owner).
fn fused_key(depth:u32,owner:u32)->u64{
 return (u64(~depth)<<32u)|u64(~owner);
}
@compute @workgroup_size(128)
fn fused_paint(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_index) lane:u32){
 let job=jobs[p.flags.x+g.y];
 if g.x>=job.n{return;}
 if lane==0u{
  var b=blocks[job_block_index(job,g.x)];local_block=b;b.count=b.count&0x7fffffffu;
  chosen=world_bounds(b,job);
  let margin=vec3<f32>(abs(job.wind.x)+job.wind.w,job.wind.w*0.28,abs(job.wind.y)+job.wind.w);
  let swept=Block(chosen.lo-margin,chosen.start,chosen.hi+margin,chosen.count);
  active_block=select(0u,1u,visible(swept));
  if hierarchy_on()&&atomicLoad(&pixels[marks_base()+job._pad1])==0u{active_block=0u;}
  if active_block!=0u&&p.up.w>0.5&&p.flags.y!=0u&&covered(swept){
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
  if !s.valid{continue;}
  let relative=deform_wind(world_point(s.pos,job),s.word,job);
  let z=dot(relative,p.forward.xyz);
  if z<=p.eye_near.w{continue;}
  let xy=projected_pixel(relative,z);
  if any(xy<vec2<f32>(0.0))||any(xy>=vec2<f32>(padded())){continue;}
  let at=index(vec2<u32>(xy));
  let depth=bitcast<u32>(z);
  // A strictly closer existing winner can never be replaced by this point.
  // Equal depths must still participate in the original RGB/ID tie break.
  let previous=atomicLoad(&fused_keys[at]);
  if u32(previous>>32u)>~depth{continue;}
  if !mask_coverage(s.descriptor,s.bary){continue;}
  // Tree ID dominates color in the tie break. Avoid a texture lookup if
  // a same-depth point from a smaller tree ID already owns the pixel.
  let tree=job.pad&65535u;
  if u32(previous>>32u)==~depth&&((~u32(previous))>>16u)<tree{continue;}
  let c=vec3<u32>(round(detailed_rgb(s.descriptor,s.bary)*vec3<f32>(31.0,63.0,31.0)));
  let owner_id=(tree<<16u)|c.x|(c.y<<5u)|(c.z<<11u);
  atomicMax(&fused_keys[at],fused_key(depth,owner_id));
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
}
