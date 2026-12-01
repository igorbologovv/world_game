//! GPU screen-adaptive vegetation points.
use std::{collections::HashMap,error::Error,sync::Arc,time::Instant};
use bytemuck::{Pod,Zeroable};
use glam::{DVec3,Vec3};
use crate::{PipelineKey,terrain::TerrainView};
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable,Debug)]
pub struct PlantVertex{pub position_weight:[f32;4],pub normal_phase:[f32;4],pub color:[f32;4]}
pub struct PlantGeometry{pub vertices:Vec<PlantVertex>,pub indices:Vec<u32>}
#[derive(Clone)]
pub struct PlantPatch{pub anchor:[f64;3],pub rotation:[f32;4],pub scale:f32,pub geometry:Arc<PlantGeometry>,pub coverage:f32}
type Result<T>=std::result::Result<T,Box<dyn Error>>;
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct TileDesc{offset:[f32;4],rotation:[f32;4],scale:[f32;4]}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Params{clip:[[f32;4];4],eye:[f32;4],right:[f32;4],up:[f32;4],forward:[f32;4],light:[f32;4],clearing:[f32;4],extent:[u32;4],tasks:[u32;4]}
const CELL_BYTES:u64=80;
// A wider 2D dispatch supports dense fern populations without forcing
// the entire source count into the old fixed 256-column worst-case bound.
fn paint_width(limit:u32)->u32{limit.min(4096)}
#[derive(Default,Debug)]
pub struct PlantWork{pub patches:usize,pub cells:usize,pub upload_bytes:u64,pub cpu_ms:f64}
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

fn shader(d:&wgpu::Device,label:&str,source:String)->wgpu::ShaderModule{
 d.create_shader_module(wgpu::ShaderModuleDescriptor{label:Some(label),source:wgpu::ShaderSource::Wgsl(source.into())})
}
fn compute(d:&wgpu::Device,l:&wgpu::BindGroupLayout,s:&wgpu::ShaderModule,name:&str)->wgpu::ComputePipeline{
 d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor{label:Some(name),layout:Some(&pipeline_layout(d,l)),module:s,entry_point:Some(name),compilation_options:Default::default(),cache:None})
}
fn bind(d:&wgpu::Device,l:&wgpu::BindGroupLayout,label:&str,buffers:&[(u32,&wgpu::Buffer)])->wgpu::BindGroup{
 let entries:Vec<_>=buffers.iter().map(|(binding,b)|wgpu::BindGroupEntry{binding:*binding,resource:b.as_entire_binding()}).collect();
 d.create_bind_group(&wgpu::BindGroupDescriptor{label:Some(label),layout:l,entries:&entries})
}
fn storage_usage()->wgpu::BufferUsages{wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_DST}
pub struct PlantRenderer{
 plan_layout:wgpu::BindGroupLayout,finish_layout:wgpu::BindGroupLayout,paint_layout:wgpu::BindGroupLayout,draw_layout:wgpu::BindGroupLayout,
 plan:wgpu::ComputePipeline,finish:wgpu::ComputePipeline,paint:[wgpu::ComputePipeline;3],shader:wgpu::ShaderModule,
 draws:HashMap<PipelineKey,wgpu::RenderPipeline>,uniform:Buffer,vertices:Buffer,tiles:Buffer,cells:Buffer,lists:Buffer,counts:Buffer,args:Buffer,winners:Buffer,
 resident:Vec<Arc<PlantGeometry>>,source_regions:Buffer,region_count:u32,draw_bind:Option<wgpu::BindGroup>,pixels:u32,
}
impl PlantRenderer{
 pub fn new(d:&wgpu::Device)->Result<Self>{
  if !d.features().contains(wgpu::Features::SHADER_INT64|wgpu::Features::SHADER_INT64_ATOMIC_ALL_OPS){return Err("plant points require native 64-bit atomics".into());}
  let c=wgpu::ShaderStages::COMPUTE;let v=wgpu::ShaderStages::VERTEX;let f=wgpu::ShaderStages::FRAGMENT;
  let uniform=||buffer(wgpu::BufferBindingType::Uniform);
  let plan_layout=layout(d,"plant GPU setup",&[entry(0,c,uniform()),entry(1,c,storage(false)),entry(5,c,storage(false)),entry(6,c,storage(false)),entry(10,c,storage(true)),entry(11,c,storage(true)),entry(12,c,storage(true))]);
  let finish_layout=layout(d,"plant indirect args",&[entry(6,c,storage(true)),entry(7,c,storage(false))]);
  let paint_layout=layout(d,"plant GPU visibility",&[entry(0,c,uniform()),entry(1,c,storage(true)),entry(2,c,storage(false)),entry(5,c,storage(true)),entry(6,c,storage(true)),entry(10,c,storage(true))]);
  let entries=[entry(0,v|f,uniform()),entry(1,v,storage(true)),entry(2,v,storage(true)),entry(10,v,storage(true)),entry(11,v,storage(true))];
  let draw_layout=layout(d,"plant point material",&entries);
  let common=include_str!("plant_points_common.wgsl");
  let setup_common=common.replace("var<storage,read> cells:","var<storage,read_write> cells:");
  let plan_shader=shader(d,"plant GPU setup",format!("{setup_common}\n{}",include_str!("plant_points_plan.wgsl")));
  let plan=compute(d,&plan_layout,&plan_shader,"prepare_cells");
  let width=paint_width(d.limits().max_compute_workgroups_per_dimension);
  let finish_shader=shader(d,"plant indirect args",format!("const PAINT_WIDTH:u32={width}u;\n{}",include_str!("plant_points_indirect.wgsl")));
  let finish=compute(d,&finish_layout,&finish_shader,"finish");
  let paint_shader=shader(d,"plant GPU paint",format!("{common}\n{}",include_str!("plant_points_paint.wgsl")));
  let paint=["paint_small","paint_medium","paint_large"].map(|name|compute(d,&paint_layout,&paint_shader,name));
  let shader=shader(d,"plant point materials",format!("{common}\n{}",include_str!("plant_points_shade.wgsl")));
  let s=storage_usage();
  Ok(Self{plan_layout,finish_layout,paint_layout,draw_layout,plan,finish,paint,shader,draws:HashMap::new(),
   uniform:Buffer::new(d,"plant view",std::mem::size_of::<Params>() as u64,wgpu::BufferUsages::UNIFORM|wgpu::BufferUsages::COPY_DST),
   vertices:Buffer::new(d,"resident plant vertices",16,s),tiles:Buffer::new(d,"plant tile table",16,s),
   cells:Buffer::new(d,"GPU projected plant cells",16,s),lists:Buffer::new(d,"plant region lists",16,s),counts:Buffer::new(d,"plant region counts",16,s),
   args:Buffer::new(d,"plant indirect dispatch",36,s|wgpu::BufferUsages::INDIRECT),winners:Buffer::new(d,"plant winners",16,s),
   resident:Vec::new(),source_regions:Buffer::new(d,"plant source regions",16,s),region_count:0,draw_bind:None,pixels:0})
 }
 fn sync_tiles(&mut self,d:&wgpu::Device,q:&wgpu::Queue,patches:&[PlantPatch],eye:DVec3,limit:u64)->Result<u64>{
  let changed=self.resident.len()!=patches.len()||self.resident.iter().zip(patches).any(|(a,b)|!Arc::ptr_eq(a,&b.geometry));
  let mut uploaded=0;
  if changed{
   let mut vertices=Vec::new();let mut regions=Vec::<[u32;4]>::new();let mut models=HashMap::<usize,u32>::new();
   for (ti,patch) in patches.iter().enumerate(){
    let geo=&patch.geometry;let identity=Arc::as_ptr(geo) as usize;
    let base=if let Some(&base)=models.get(&identity){base}else{
     if geo.indices.len()%3!=0||geo.indices.iter().any(|&i|i as usize>=geo.vertices.len()){return Err("invalid plant source geometry".into());}
     let base=u32::try_from(vertices.len())?;
     u32::try_from(vertices.len().checked_add(geo.vertices.len()).ok_or("plant vertex overflow")?)?;
     vertices.extend_from_slice(&geo.vertices);models.insert(identity,base);base
    };
    for f in geo.indices.chunks_exact(3){regions.push([base+f[0],base+f[1],base+f[2],u32::try_from(ti)?]);}
   }
   self.region_count=u32::try_from(regions.len())?;
   let vb=bytemuck::cast_slice::<PlantVertex,u8>(&vertices);let rb=bytemuck::cast_slice::<[u32;4],u8>(&regions);
   if (vb.len() as u64).max(rb.len() as u64)>limit{return Err("plant source storage exceeds device limit".into());}
   self.vertices.ensure(d,"plant resident vertices",vb.len() as u64,storage_usage());
   self.source_regions.ensure(d,"plant resident regions",rb.len() as u64,storage_usage());
   if !vb.is_empty(){q.write_buffer(&self.vertices.gpu,0,vb);}
   if !rb.is_empty(){q.write_buffer(&self.source_regions.gpu,0,rb);}
   uploaded=(vb.len()+rb.len()) as u64;
   self.resident=patches.iter().map(|p|Arc::clone(&p.geometry)).collect();
  }
  let desc:Vec<_>=patches.iter().map(|p|TileDesc{offset:(DVec3::from_array(p.anchor)-eye).as_vec3().extend(p.coverage).to_array(),rotation:p.rotation,scale:[p.scale,0.0,0.0,0.0]}).collect();
  let tb=bytemuck::cast_slice::<TileDesc,u8>(&desc);
  if tb.len() as u64>limit{return Err("plant tile table exceeds device limit".into());}
  self.tiles.ensure(d,"plant tile table",tb.len() as u64,storage_usage());q.write_buffer(&self.tiles.gpu,0,tb);
  Ok(uploaded)
 }
 pub fn prepare(&mut self,d:&wgpu::Device,q:&wgpu::Queue,encoder:&mut wgpu::CommandEncoder,key:PipelineKey,view:TerrainView,patches:&[PlantPatch],time:f32)->Result<PlantWork>{
  let clock=Instant::now();
  self.draw_bind=None;self.pixels=0;
  if patches.is_empty()||view.size.contains(&0){return Ok(PlantWork::default());}
  let pixels=view.size[0].checked_mul(view.size[1]).ok_or("terrain pixel overflow")?;
  let limits=d.limits();let limit=u64::from(limits.max_storage_buffer_binding_size).min(limits.max_buffer_size);
  let uploaded=self.sync_tiles(d,q,patches,DVec3::from_array(view.eye),limit)?;
  let regions=self.region_count;
  if regions==0{return Ok(PlantWork::default());}
  let wb=u64::from(pixels)*8;let cb=u64::from(regions)*CELL_BYTES;let lb=u64::from(regions)*12;
  if wb.max(cb).max(lb)>limit{return Err(format!("GPU plant storage exceeds device limit: {regions} regions, projected cells {cb} bytes, limit {limit} bytes").into());}
  let max_dispatch=limits.max_compute_workgroups_per_dimension;
  let paint_width=paint_width(max_dispatch);
  if paint_width==0||u64::from(regions)*16>u64::from(paint_width)*u64::from(max_dispatch)||regions>u32::MAX/16{return Err(format!("GPU plant indirect dispatch exceeds device limit: {regions} regions, width {paint_width}, limit {max_dispatch}").into());}
  let groups=regions.div_ceil(128);
  let width=groups.min(paint_width);let height=groups.div_ceil(width);
  let s=storage_usage();
  self.cells.ensure(d,"GPU projected plant cells",cb,s);self.lists.ensure(d,"plant region lists",lb,s);self.winners.ensure(d,"plant winners",wb,s);
  let params=Params{clip:view.clip,eye:DVec3::from_array(view.eye).as_vec3().extend(view.radius).to_array(),right:Vec3::from_array(view.right).extend(0.0).to_array(),up:Vec3::from_array(view.up).extend(0.0).to_array(),forward:Vec3::from_array(view.forward).extend(0.0).to_array(),light:Vec3::from_array(view.sun).extend(view.exposure).to_array(),clearing:[time,0.0,0.0,0.0],extent:[view.size[0],view.size[1],u32::from(view.biome),u32::from(view.detail)],tasks:[regions,width,u32::from(view.debug),0]};
  q.write_buffer(&self.uniform.gpu,0,bytemuck::bytes_of(&params));
  let setup=bind(d,&self.plan_layout,"terrain setup frame",&[(0,&self.uniform.gpu),(1,&self.cells.gpu),(5,&self.lists.gpu),(6,&self.counts.gpu),(10,&self.tiles.gpu),(11,&self.vertices.gpu),(12,&self.source_regions.gpu)]);
  let finish=bind(d,&self.finish_layout,"plant indirect frame",&[(6,&self.counts.gpu),(7,&self.args.gpu)]);
  let paint=bind(d,&self.paint_layout,"plant visibility frame",&[(0,&self.uniform.gpu),(1,&self.cells.gpu),(2,&self.winners.gpu),(5,&self.lists.gpu),(6,&self.counts.gpu),(10,&self.tiles.gpu)]);
  self.draw_bind=Some(bind(d,&self.draw_layout,"plant material frame",&[(0,&self.uniform.gpu),(1,&self.cells.gpu),(2,&self.winners.gpu),(10,&self.tiles.gpu),(11,&self.vertices.gpu)]));
  self.draws.entry(key).or_insert_with(||{
   let pl=pipeline_layout(d,&self.draw_layout);
   d.create_render_pipeline(&wgpu::RenderPipelineDescriptor{label:Some("Colibri plants PointList"),layout:Some(&pl),
    vertex:wgpu::VertexState{module:&self.shader,entry_point:Some("vs"),compilation_options:Default::default(),buffers:&[]},
    fragment:Some(wgpu::FragmentState{module:&self.shader,entry_point:Some("fs"),compilation_options:Default::default(),targets:&[Some(wgpu::ColorTargetState{format:key.color,blend:None,write_mask:wgpu::ColorWrites::ALL})]}),
    primitive:wgpu::PrimitiveState{topology:wgpu::PrimitiveTopology::PointList,..Default::default()},
    depth_stencil:Some(wgpu::DepthStencilState{format:key.depth,depth_write_enabled:Some(true),depth_compare:Some(wgpu::CompareFunction::GreaterEqual),stencil:Default::default(),bias:Default::default()}),
    multisample:wgpu::MultisampleState{count:key.samples,..Default::default()},multiview_mask:None,cache:None})
  });

  encoder.clear_buffer(&self.winners.gpu,0,Some(wb));encoder.clear_buffer(&self.counts.gpu,0,None);
  // Separate passes keep storage writes and indirect reads in distinct usage scopes.
  {let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor{label:Some("plant GPU projection"),timestamp_writes:None});pass.set_pipeline(&self.plan);pass.set_bind_group(0,&setup,&[]);pass.dispatch_workgroups(width,height,1);}
  {let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor{label:Some("plant GPU indirect args"),timestamp_writes:None});pass.set_pipeline(&self.finish);pass.set_bind_group(0,&finish,&[]);pass.dispatch_workgroups(1,1,1);}
  {let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor{label:Some("plant GPU pixel visibility"),timestamp_writes:None});pass.set_bind_group(0,&paint,&[]);for (i,p) in self.paint.iter().enumerate(){pass.set_pipeline(p);pass.dispatch_workgroups_indirect(&self.args.gpu,12*i as u64);}}
  self.pixels=pixels;Ok(PlantWork{patches:patches.len(),cells:regions as usize,upload_bytes:uploaded,cpu_ms:clock.elapsed().as_secs_f64()*1000.0})
 }
 pub fn draw(&self,pass:&mut wgpu::RenderPass<'_>,key:PipelineKey){if let Some(bind)=&self.draw_bind{pass.set_pipeline(&self.draws[&key]);pass.set_bind_group(0,bind,&[]);pass.draw(0..self.pixels,0..1);}}
}


#[cfg(test)] mod tests{use super::*;#[test]fn layout(){assert_eq!(std::mem::size_of::<PlantVertex>(),48);assert_eq!(std::mem::size_of::<TileDesc>(),48);assert_eq!(std::mem::size_of::<Params>(),192);}}
