// GPU resident heightfield; source vertices stay tile-local in VRAM.
struct Params {
 clip:mat4x4<f32>,eye:vec4<f32>,right:vec4<f32>,up:vec4<f32>,forward:vec4<f32>,
 light:vec4<f32>,clearing:vec4<f32>,extent:vec4<u32>,tasks:vec4<u32>,
}
struct GroundVertex { position_height:vec4<f32>,normal_water:vec4<f32>,local:vec4<f32> }
struct TileDesc { offset:vec4<f32>,data:vec4<u32> }
struct Cell { row0:vec4<f32>,row1:vec4<f32>,row2:vec4<f32>,bounds:vec4<u32>,ids:vec4<u32> }
@group(0) @binding(0) var<uniform> p:Params;
@group(0) @binding(1) var<storage,read> cells:array<Cell>;
@group(0) @binding(10) var<storage,read> tile_info:array<TileDesc>;
@group(0) @binding(11) var<storage,read> vertices:array<GroundVertex>;
fn weights(c:Cell,pixel:vec2<u32>)->vec3<f32>{
 let xy=vec3<f32>(vec2<f32>(pixel)-vec2<f32>(c.bounds.xy),1.0);
 return vec3<f32>(dot(c.row0.xyz,xy),dot(c.row1.xyz,xy),dot(c.row2.xyz,xy));
}
fn ground_sample(cell_id:u32,pixel:vec2<u32>)->GroundVertex{
 let c=cells[cell_id];let raw=max(weights(c,pixel),vec3<f32>(0.0));
 let n=raw/max(dot(raw,vec3<f32>(1.0)),1e-30);
 let a=vertices[c.ids.x];let b=vertices[c.ids.y];let d=vertices[c.ids.z];
 let offset=tile_info[c.ids.w].offset;
 return GroundVertex(
  a.position_height+(b.position_height-a.position_height)*n.y+(d.position_height-a.position_height)*n.z+offset,
  a.normal_water+(b.normal_water-a.normal_water)*n.y+(d.normal_water-a.normal_water)*n.z,
  a.local+(b.local-a.local)*n.y+(d.local-a.local)*n.z);
}
