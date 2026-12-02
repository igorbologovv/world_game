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
@compute @workgroup_size(8,8)
fn reproject(@builtin(global_invocation_id) id:vec3<u32>){
 if any(id.xy>=p.size.xy){return;}
 let at=id.x+id.y*p.size.x;
 let key=history[at];
 if key==u64(0u){return;}
 let z=bitcast<f32>(~u32(key>>32u));
 let half_screen=vec2<f32>(p.size.xy)*0.5;
 let uv=(vec2<f32>(id.xy)+0.5-half_screen-p.offsets.xy)/vec2<f32>(p.old_right.w,p.old_up.w);
 let relative=z*(p.old_forward.xyz+uv.x*p.old_right.xyz-uv.y*p.old_up.xyz)+p.delta_near.xyz;
 let new_z=dot(relative,p.new_forward.xyz);
 if new_z<=p.delta_near.w{return;}
 let xy=half_screen+p.offsets.zw+vec2<f32>(dot(relative,p.new_right.xyz)*p.new_right.w,-dot(relative,p.new_up.xyz)*p.new_up.w)/new_z;
 if any(xy<vec2<f32>(0.0))||any(xy>=vec2<f32>(p.size.xy)){return;}
 let dst=vec2<u32>(xy);
 let projected=(u64(~bitcast<u32>(new_z))<<32u)|u64(u32(key));
 atomicMax(&winners[dst.x+dst.y*p.size.x],projected);
}
