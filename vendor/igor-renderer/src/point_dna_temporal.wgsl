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
  atomicMax(&winners[dest],(u64(new_high)<<32u)|u64(new_low));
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

@compute @workgroup_size(8,8)
fn reproject(@builtin(global_invocation_id) id:vec3<u32>){
 if any(id.xy>=p.size.xy){return;}
 let at=id.x+id.y*p.size.x;
 reproject_key(id.xy,at,history[at],true);
 // Both real surfaces compete in the new view.
 if (p.size.w&2u)!=0u{
  let count=p.size.x*p.size.y;
  reproject_key(id.xy,at,history[count+at],false);
 }
}
