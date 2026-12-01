//! Colibri near ground: projected heightfield samples and winner-only textures.
use std::{collections::HashMap,error::Error,sync::Arc};
use bytemuck::{Pod,Zeroable};
use glam::{DVec3,Mat4,Vec3,Vec4};
use crate::PipelineKey;
type Result<T>=std::result::Result<T,Box<dyn Error>>;
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable,Debug)]
pub struct GroundVertex{pub position_height:[f32;4],pub normal_water:[f32;4],pub local:[f32;4]}
#[derive(Clone)]
pub struct Patch{pub anchor:[f64;3],pub grid:usize,pub vertices:Arc<[GroundVertex]>}
#[derive(Clone,Copy)]
pub struct TerrainView{
 pub eye:[f64;3],pub radius:f32,pub clip:[[f32;4];4],pub right:[f32;3],pub up:[f32;3],pub forward:[f32;3],
 pub sun:[f32;3],pub exposure:f32,pub size:[u32;2],pub clearing:[f32;4],pub biome:bool,pub detail:bool,pub step:f32,pub debug:bool,
}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Cell{corners:[GroundVertex;4],control:[u32;4]}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Params{clip:[[f32;4];4],eye:[f32;4],right:[f32;4],up:[f32;4],forward:[f32;4],light:[f32;4],clearing:[f32;4],extent:[u32;4],tasks:[u32;4]}
#[derive(Default,Debug)]
pub struct TerrainWork{pub cells:usize,pub samples:u64,pub tasks:usize}
struct Buffer{gpu:wgpu::Buffer,capacity:u64}
impl Buffer{
 fn new(d:&wgpu::Device,label:&str,size:u64,usage:wgpu::BufferUsages)->Self{
  let capacity=size.max(16);Self{gpu:d.create_buffer(&wgpu::BufferDescriptor{label:Some(label),size:capacity,usage,mapped_at_creation:false}),capacity}
 }
 fn ensure(&mut self,d:&wgpu::Device,label:&str,size:u64,usage:wgpu::BufferUsages){if self.capacity<size{*self=Self::new(d,label,size,usage);}}
}
fn entry(binding:u32,visibility:wgpu::ShaderStages,ty:wgpu::BindingType)->wgpu::BindGroupLayoutEntry{wgpu::BindGroupLayoutEntry{binding,visibility,ty,count:None}}
fn buffer(ty:wgpu::BufferBindingType)->wgpu::BindingType{wgpu::BindingType::Buffer{ty,has_dynamic_offset:false,min_binding_size:None}}
fn storage(read_only:bool)->wgpu::BindingType{buffer(wgpu::BufferBindingType::Storage{read_only})}
fn layout(d:&wgpu::Device,label:&str,entries:&[wgpu::BindGroupLayoutEntry])->wgpu::BindGroupLayout{d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor{label:Some(label),entries})}
fn pipeline_layout(d:&wgpu::Device,bind:&wgpu::BindGroupLayout)->wgpu::PipelineLayout{d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor{label:None,bind_group_layouts:&[Some(bind)],immediate_size:0})}
fn xyz(v:[f32;4])->Vec3{Vec3::new(v[0],v[1],v[2])}
fn subdivisions(length:f32,step:f32)->u32{((length/step).ceil().clamp(1.0,128.0) as u32).next_power_of_two().min(128)}
fn plan(patches:&[Patch],view:TerrainView)->Result<(Vec<Cell>,Vec<[u32;2]>,TerrainWork)>{
 let eye=DVec3::from_array(view.eye);let right=Vec3::from_array(view.right);let up=Vec3::from_array(view.up);let forward=Vec3::from_array(view.forward);
 let clip=Mat4::from_cols_array_2d(&view.clip);let size=glam::Vec2::new(view.size[0] as f32,view.size[1] as f32);
 let step=view.step.clamp(0.35,2.0);
 let mut cells=Vec::new();let mut tasks=Vec::new();let mut work=TerrainWork::default();
 let project=|v:Vec3|clip*Vec4::new(v.dot(right),v.dot(up),-v.dot(forward),1.0);
 for patch in patches{
  let grid=patch.grid;let stride=grid+1;
  if grid==0||patch.vertices.len()!=stride*stride{return Err("invalid terrain point grid".into());}
  let offset=(DVec3::from_array(patch.anchor)-eye).as_vec3();
  let verts:Vec<_>=patch.vertices.iter().map(|v|{let mut v=*v;v.position_height=(xyz(v.position_height)+offset).extend(v.position_height[3]).to_array();v}).collect();
  for y in 0..grid{for x in 0..grid{
   let a=y*stride+x;let corners=[verts[a],verts[a+1],verts[a+stride],verts[a+stride+1]];
   let q=corners.map(|v|project(xyz(v.position_height)));
   if q.iter().all(|v|v.w<=0.0)||q.iter().all(|v|v.x< -v.w)||q.iter().all(|v|v.x>v.w)||q.iter().all(|v|v.y< -v.w)||q.iter().all(|v|v.y>v.w)||q.iter().all(|v|v.z<0.0)||q.iter().all(|v|v.z>v.w){continue;}
   let (nx,ny)=if q.iter().any(|v|v.w<=0.001||v.z>v.w){(128,128)}else{
    let s=q.map(|v|glam::Vec2::new(v.x,v.y)/v.w*size*0.5);
    (subdivisions(s[0].distance(s[1]).max(s[2].distance(s[3])),step),subdivisions(s[0].distance(s[2]).max(s[1].distance(s[3])),step))
   };
   if cells.len()>=1<<18{return Err("terrain cell ID overflow".into());}
   let id=cells.len() as u32;cells.push(Cell{corners,control:[nx,ny,0,0]});
   let n=nx*ny;work.samples+=u64::from(n);for i in 0..n.div_ceil(128){tasks.push([id,i*128]);}
  }}
 }
 work.cells=cells.len();work.tasks=tasks.len();Ok((cells,tasks,work))
}
pub struct TerrainTextures<'a>{pub sampler:&'a wgpu::Sampler,pub arrays:[&'a wgpu::TextureView;6]}
pub struct TerrainRenderer{
 compute_layout:wgpu::BindGroupLayout,draw_layout:wgpu::BindGroupLayout,compute:wgpu::ComputePipeline,shader:wgpu::ShaderModule,
 draws:HashMap<PipelineKey,wgpu::RenderPipeline>,uniform:Buffer,cells:Buffer,tasks:Buffer,winners:Buffer,draw_bind:Option<wgpu::BindGroup>,pixels:u32,
}
impl TerrainRenderer{
 pub fn new(d:&wgpu::Device)->Result<Self>{
  if !d.features().contains(wgpu::Features::SHADER_INT64|wgpu::Features::SHADER_INT64_ATOMIC_ALL_OPS){return Err("terrain points require native 64-bit atomics".into());}
  let c=wgpu::ShaderStages::COMPUTE;let v=wgpu::ShaderStages::VERTEX;let f=wgpu::ShaderStages::FRAGMENT;
  let compute_layout=layout(d,"Colibri terrain visibility",&[entry(0,c,buffer(wgpu::BufferBindingType::Uniform)),entry(1,c,storage(true)),entry(2,c,storage(false)),entry(3,c,storage(true))]);
  let mut entries=vec![entry(0,v|f,buffer(wgpu::BufferBindingType::Uniform)),entry(1,v,storage(true)),entry(2,v,storage(true)),entry(3,f,wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering))];
  for i in 4..10{entries.push(entry(i,f,wgpu::BindingType::Texture{sample_type:wgpu::TextureSampleType::Float{filterable:true},view_dimension:wgpu::TextureViewDimension::D2Array,multisampled:false}));}
  let draw_layout=layout(d,"Colibri terrain material",&entries);
  let source=include_str!("terrain_points.wgsl");
  let cs=d.create_shader_module(wgpu::ShaderModuleDescriptor{label:Some("terrain points"),source:wgpu::ShaderSource::Wgsl(source.into())});
  let compute=d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor{label:Some("terrain visibility"),layout:Some(&pipeline_layout(d,&compute_layout)),module:&cs,entry_point:Some("paint"),compilation_options:Default::default(),cache:None});
  let common=source.split_once("// COMPUTE_ONLY").expect("terrain common").0;
  let shader=d.create_shader_module(wgpu::ShaderModuleDescriptor{label:Some("terrain materials"),source:wgpu::ShaderSource::Wgsl(format!("{common}\n{}",include_str!("terrain_shade.wgsl")).into())});
  let s=wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_DST;
  Ok(Self{compute_layout,draw_layout,compute,shader,draws:HashMap::new(),uniform:Buffer::new(d,"terrain view",std::mem::size_of::<Params>() as u64,wgpu::BufferUsages::UNIFORM|wgpu::BufferUsages::COPY_DST),cells:Buffer::new(d,"terrain cells",16,s),tasks:Buffer::new(d,"terrain tasks",16,s),winners:Buffer::new(d,"terrain winners",16,s),draw_bind:None,pixels:0})
 }
 pub fn prepare(&mut self,d:&wgpu::Device,q:&wgpu::Queue,encoder:&mut wgpu::CommandEncoder,key:PipelineKey,view:TerrainView,patches:&[Patch],textures:TerrainTextures<'_>)->Result<TerrainWork>{
  self.draw_bind=None;self.pixels=0;
  let (cells,tasks,work)=plan(patches,view)?;
  if cells.is_empty()||view.size.contains(&0){return Ok(work);}
  let pixels=view.size[0].checked_mul(view.size[1]).ok_or("terrain pixel overflow")?;
  let limits=d.limits();let limit=u64::from(limits.max_storage_buffer_binding_size).min(limits.max_buffer_size);
  let cb=bytemuck::cast_slice::<Cell,u8>(&cells);let tb=bytemuck::cast_slice::<[u32;2],u8>(&tasks);let wb=u64::from(pixels)*8;
  if (cb.len() as u64).max(tb.len() as u64).max(wb)>limit{return Err("terrain storage exceeds device limit".into());}
  let n=u32::try_from(tasks.len())?;let width=n.min(limits.max_compute_workgroups_per_dimension);let height=n.div_ceil(width);
  if height>limits.max_compute_workgroups_per_dimension{return Err("terrain dispatch exceeds device limit".into());}
  let s=wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_DST;
  self.cells.ensure(d,"terrain cells",cb.len() as u64,s);self.tasks.ensure(d,"terrain tasks",tb.len() as u64,s);self.winners.ensure(d,"terrain winners",wb,s);
  let params=Params{clip:view.clip,eye:DVec3::from_array(view.eye).as_vec3().extend(view.radius).to_array(),right:Vec3::from_array(view.right).extend(0.0).to_array(),up:Vec3::from_array(view.up).extend(0.0).to_array(),forward:Vec3::from_array(view.forward).extend(0.0).to_array(),light:Vec3::from_array(view.sun).extend(view.exposure).to_array(),clearing:view.clearing,extent:[view.size[0],view.size[1],u32::from(view.biome),u32::from(view.detail)],tasks:[n,width,u32::from(view.debug),0]};
  q.write_buffer(&self.uniform.gpu,0,bytemuck::bytes_of(&params));q.write_buffer(&self.cells.gpu,0,cb);q.write_buffer(&self.tasks.gpu,0,tb);
  let common=||vec![wgpu::BindGroupEntry{binding:0,resource:self.uniform.gpu.as_entire_binding()},wgpu::BindGroupEntry{binding:1,resource:self.cells.gpu.as_entire_binding()},wgpu::BindGroupEntry{binding:2,resource:self.winners.gpu.as_entire_binding()}];
  let mut ce=common();ce.push(wgpu::BindGroupEntry{binding:3,resource:self.tasks.gpu.as_entire_binding()});
  let bind=d.create_bind_group(&wgpu::BindGroupDescriptor{label:Some("terrain visibility frame"),layout:&self.compute_layout,entries:&ce});
  let mut de=common();de.push(wgpu::BindGroupEntry{binding:3,resource:wgpu::BindingResource::Sampler(textures.sampler)});
  for (i,t) in textures.arrays.into_iter().enumerate(){de.push(wgpu::BindGroupEntry{binding:4+i as u32,resource:wgpu::BindingResource::TextureView(t)});}
  let draw_bind=d.create_bind_group(&wgpu::BindGroupDescriptor{label:Some("terrain material frame"),layout:&self.draw_layout,entries:&de});
  self.draw_bind=Some(draw_bind);
  self.draws.entry(key).or_insert_with(||{
   let pl=pipeline_layout(d,&self.draw_layout);
   d.create_render_pipeline(&wgpu::RenderPipelineDescriptor{label:Some("Colibri terrain PointList"),layout:Some(&pl),
    vertex:wgpu::VertexState{module:&self.shader,entry_point:Some("vs"),compilation_options:Default::default(),buffers:&[]},
    fragment:Some(wgpu::FragmentState{module:&self.shader,entry_point:Some("fs"),compilation_options:Default::default(),targets:&[Some(wgpu::ColorTargetState{format:key.color,blend:None,write_mask:wgpu::ColorWrites::ALL})]}),
    primitive:wgpu::PrimitiveState{topology:wgpu::PrimitiveTopology::PointList,..Default::default()},
    depth_stencil:Some(wgpu::DepthStencilState{format:key.depth,depth_write_enabled:Some(true),depth_compare:Some(wgpu::CompareFunction::GreaterEqual),stencil:Default::default(),bias:Default::default()}),
    multisample:wgpu::MultisampleState{count:key.samples,..Default::default()},multiview_mask:None,cache:None})
  });
  encoder.clear_buffer(&self.winners.gpu,0,Some(wb));
  {let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor{label:Some("Colibri terrain visibility"),timestamp_writes:None});pass.set_pipeline(&self.compute);pass.set_bind_group(0,&bind,&[]);pass.dispatch_workgroups(width,height,1);}
  self.pixels=pixels;Ok(work)
 }
 pub fn draw(&self,pass:&mut wgpu::RenderPass<'_>,key:PipelineKey){if let Some(bind)=&self.draw_bind{pass.set_pipeline(&self.draws[&key]);pass.set_bind_group(0,bind,&[]);pass.draw(0..self.pixels,0..1);}}
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn layout_and_id(){assert_eq!(std::mem::size_of::<GroundVertex>(),48);assert_eq!(std::mem::size_of::<Cell>(),208);assert_eq!(std::mem::size_of::<Params>(),192);assert_eq!(subdivisions(9.0,0.65),16);assert_eq!(subdivisions(1e8,0.65),128);assert_eq!((((1u32<<18)-1)<<14)|16383,u32::MAX);}
}
