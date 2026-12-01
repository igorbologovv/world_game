struct Params {
 clip:mat4x4<f32>, eye:vec4<f32>, right:vec4<f32>, up:vec4<f32>, forward:vec4<f32>,
 light:vec4<f32>, clearing:vec4<f32>, extent:vec4<u32>, tasks:vec4<u32>,
}
struct GroundVertex { position_height:vec4<f32>, normal_water:vec4<f32>, local:vec4<f32> }
struct Cell { corners:array<GroundVertex,4>, control:vec4<u32> }
@group(0) @binding(0) var<uniform> p:Params;
@group(0) @binding(1) var<storage,read> cells:array<Cell>;
fn interpolate(a:GroundVertex,b:GroundVertex,c:GroundVertex,u:f32,v:f32)->GroundVertex{
 return GroundVertex(a.position_height+(b.position_height-a.position_height)*u+(c.position_height-a.position_height)*v,
 a.normal_water+(b.normal_water-a.normal_water)*u+(c.normal_water-a.normal_water)*v,
 a.local+(b.local-a.local)*u+(c.local-a.local)*v);
}
fn ground_sample(cell_id:u32,sample_id:u32)->GroundVertex{
 let c=cells[cell_id];let nx=c.control.x;let ny=c.control.y;
 let u=(f32(sample_id%nx)+0.5)/f32(nx);let v=(f32(sample_id/nx)+0.5)/f32(ny);
 if u+v<=1.0{return interpolate(c.corners[0],c.corners[1],c.corners[2],u,v);}
 return interpolate(c.corners[3],c.corners[2],c.corners[1],1.0-u,1.0-v);
}
fn project(relative:vec3<f32>)->vec4<f32>{
 return p.clip*vec4<f32>(dot(relative,p.right.xyz),dot(relative,p.up.xyz),-dot(relative,p.forward.xyz),1.0);
}
// COMPUTE_ONLY
@group(0) @binding(2) var<storage,read_write> winners:array<atomic<u64>>;
@group(0) @binding(3) var<storage,read> tasks:array<vec2<u32>>;
@compute @workgroup_size(128)
fn paint(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_index) lane:u32){
 let task_index=g.x+g.y*p.tasks.y;
 if task_index>=p.tasks.x{return;}
 let task=tasks[task_index];let cell=task.x;let sample_id=task.y+lane;
 let n=cells[cell].control.xy;
 if sample_id>=n.x*n.y{return;}
 let point=ground_sample(cell,sample_id);
 let clip=project(point.position_height.xyz);
 if clip.w<=0.0||clip.z<=0.0||clip.z>clip.w{return;}
 let xy=(clip.xy/clip.w*vec2<f32>(0.5,-0.5)+0.5)*vec2<f32>(p.extent.xy);
 if any(xy<vec2<f32>(0.0))||any(xy>=vec2<f32>(p.extent.xy)){return;}
 let pixel=vec2<u32>(xy);let depth=bitcast<u32>(clip.z/clip.w);
 let id=(cell<<14u)|sample_id;
 atomicMax(&winners[pixel.x+pixel.y*p.extent.x],(u64(depth)<<32u)|u64(~id));
}
