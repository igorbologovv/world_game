// GPU resident heightfield; source vertices stay tile-local in VRAM.
struct Params {
 clip:mat4x4<f32>,eye:vec4<f32>,right:vec4<f32>,up:vec4<f32>,forward:vec4<f32>,
 light:vec4<f32>,clearing:vec4<f32>,extent:vec4<u32>,tasks:vec4<u32>,
}
struct PlantVertex { position_weight:vec4<f32>, normal_phase:vec4<f32>, color:vec4<f32> }
struct TileDesc { offset:vec4<f32>,rotation:vec4<f32>,scale:vec4<f32> }
struct Cell { row0:vec4<f32>,row1:vec4<f32>,row2:vec4<f32>,bounds:vec4<u32>,ids:vec4<u32> }
@group(0) @binding(0) var<uniform> p:Params;
@group(0) @binding(1) var<storage,read> cells:array<Cell>;
@group(0) @binding(10) var<storage,read> tile_info:array<TileDesc>;
@group(0) @binding(11) var<storage,read> vertices:array<PlantVertex>;
fn weights(c:Cell,pixel:vec2<u32>)->vec3<f32>{
 let xy=vec3<f32>(vec2<f32>(pixel)-vec2<f32>(c.bounds.xy),1.0);
 return vec3<f32>(dot(c.row0.xyz,xy),dot(c.row1.xyz,xy),dot(c.row2.xyz,xy));
}
fn rotate(v:vec3<f32>,q:vec4<f32>)->vec3<f32>{
 let t=2.0*cross(q.xyz,v);return v+q.w*t+cross(q.xyz,t);
}
fn plant_position(v:PlantVertex,tile:TileDesc)->vec3<f32>{
 var pos=v.position_weight.xyz;let w=v.position_weight.w;let phase=v.normal_phase.w;
 if w>0.0{
  let time=p.clearing.x;
  let gust=0.64*sin(time*1.3+phase)+0.36*sin(time*2.8+phase*1.6);
  let flutter=sin(time*4.4+phase*2.1);
  pos.x+=w*gust;pos.z+=w*(gust*0.43+flutter*0.27);
 }
 return rotate(pos*tile.scale.x,tile.rotation)+tile.offset.xyz;
}
