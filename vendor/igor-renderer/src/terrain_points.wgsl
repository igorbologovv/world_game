struct Params {
 clip:mat4x4<f32>, eye:vec4<f32>, right:vec4<f32>, up:vec4<f32>, forward:vec4<f32>,
 light:vec4<f32>, clearing:vec4<f32>, extent:vec4<u32>, tasks:vec4<u32>,
}
struct GroundVertex { position_height:vec4<f32>, normal_water:vec4<f32>, local:vec4<f32> }
struct Cell { corners:array<GroundVertex,3>, row0:vec4<f32>, row1:vec4<f32>, row2:vec4<f32>, bounds:vec4<u32> }
@group(0) @binding(0) var<uniform> p:Params;
@group(0) @binding(1) var<storage,read> cells:array<Cell>;
fn interpolate(a:GroundVertex,b:GroundVertex,c:GroundVertex,u:f32,v:f32)->GroundVertex{
 return GroundVertex(a.position_height+(b.position_height-a.position_height)*u+(c.position_height-a.position_height)*v,
 a.normal_water+(b.normal_water-a.normal_water)*u+(c.normal_water-a.normal_water)*v,
 a.local+(b.local-a.local)*u+(c.local-a.local)*v);
}
// Screen-local inverse mapping: each candidate is an actual point of
// the source heightfield. No ray march, no neighbor hole filling.
fn weights(c:Cell,pixel:vec2<u32>)->vec3<f32>{
 let xy=vec3<f32>(vec2<f32>(pixel)-vec2<f32>(c.bounds.xy),1.0);
 return vec3<f32>(dot(c.row0.xyz,xy),dot(c.row1.xyz,xy),dot(c.row2.xyz,xy));
}
fn ground_sample(cell_id:u32,pixel:vec2<u32>)->GroundVertex{
 let c=cells[cell_id];let raw=weights(c,pixel);
 let b=max(raw,vec3<f32>(0.0));let n=b/max(dot(b,vec3<f32>(1.0)),1e-30);
 return interpolate(c.corners[0],c.corners[1],c.corners[2],n.y,n.z);
}
// COMPUTE_ONLY
@group(0) @binding(2) var<storage,read_write> winners:array<atomic<u64>>;
@group(0) @binding(3) var<storage,read> tasks:array<vec2<u32>>;
@compute @workgroup_size(128)
fn paint(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_index) lane:u32){
 let task_index=g.x+g.y*p.tasks.y;
 if task_index>=p.tasks.x{return;}
 var at=task_index;var offset=lane;
 if task_index>=p.tasks.w{at=p.tasks.w+(task_index-p.tasks.w)*128u+lane;offset=0u;}
 let task=tasks[at];let cell=task.x;let i=task.y+offset;
 if cell==0xffffffffu{return;}
 let c=cells[cell];let n=c.bounds.zw;
 if i>=n.x*n.y{return;}
 let pixel=c.bounds.xy+vec2<u32>(i%n.x,i/n.x);
 let b=weights(c,pixel);let total=dot(b,vec3<f32>(1.0));
 if total<=0.0||any(b<vec3<f32>(-1e-5*total)){return;}
 let depth=dot(b,vec3<f32>(c.row0.w,c.row1.w,c.row2.w));
 if depth<=0.0||depth>1.0{return;}
 atomicMax(&winners[pixel.x+pixel.y*p.extent.x],(u64(bitcast<u32>(depth))<<32u)|u64(~cell));
}
