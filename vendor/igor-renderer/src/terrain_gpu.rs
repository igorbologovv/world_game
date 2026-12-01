//! GPU-driven point terrain. Tile-local source arrays are resident; only the
//! active tile table changes with camera motion. No CPU per-cell work.
use std::{collections::{HashMap,HashSet},error::Error,sync::Arc,time::Instant};
use bytemuck::{Pod,Zeroable};
use glam::{DVec3,Vec3};
use crate::{PipelineKey,terrain::{GroundVertex,Patch,TerrainView,TerrainTextures}};
type Result<T>=std::result::Result<T,Box<dyn Error>>;
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct TileDesc{offset:[f32;4],data:[u32;4]}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Params{clip:[[f32;4];4],eye:[f32;4],right:[f32;4],up:[f32;4],forward:[f32;4],light:[f32;4],clearing:[f32;4],extent:[u32;4],tasks:[u32;4]}
const CELL_BYTES:u64=80;
#[derive(Default,Debug)]
pub struct TerrainWork{pub patches:usize,pub cells:usize,pub upload_bytes:u64,pub cpu_ms:f64}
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
fn identity(v:&Arc<[GroundVertex]>)->usize{Arc::as_ptr(v) as *const GroundVertex as usize}
#[derive(Default)]
struct Residency{
 slots:Vec<Option<Arc<[GroundVertex]>>>,
 index:HashMap<usize,usize>,
 grid:usize,
}
impl Residency{
 fn update(&mut self,patches:&[Patch])->Result<(Vec<usize>,Vec<usize>)>{
  let grid=patches[0].grid;
  if grid==0||patches.iter().any(|p|p.grid!=grid||p.vertices.len()!=(grid+1)*(grid+1)){return Err("inconsistent point terrain grid".into());}
  if self.grid!=grid{self.slots.clear();self.index.clear();self.grid=grid;}
  let active:HashSet<_>=patches.iter().map(|p|identity(&p.vertices)).collect();
  let slots=&mut self.slots;
  self.index.retain(|key,slot|{
   if active.contains(key){true}else{slots[*slot]=None;false}
  });
  let mut free:Vec<_>=self.slots.iter().enumerate().filter_map(|(i,v)|v.is_none().then_some(i)).collect();
  let mut mapping=Vec::with_capacity(patches.len());let mut dirty=Vec::new();
  for p in patches{
   let key=identity(&p.vertices);
   let i=if let Some(&i)=self.index.get(&key){i}else{
    let i=if let Some(i)=free.pop(){self.slots[i]=Some(Arc::clone(&p.vertices));i}
     else{let i=self.slots.len();self.slots.push(Some(Arc::clone(&p.vertices)));i};
    self.index.insert(key,i);dirty.push(i);i
   };
   mapping.push(i);
  }
  Ok((mapping,dirty))
 }
}
pub struct TerrainRenderer{
 plan_layout:wgpu::BindGroupLayout,finish_layout:wgpu::BindGroupLayout,paint_layout:wgpu::BindGroupLayout,draw_layout:wgpu::BindGroupLayout,
 plan:wgpu::ComputePipeline,finish:wgpu::ComputePipeline,paint:[wgpu::ComputePipeline;3],shader:wgpu::ShaderModule,
 draws:HashMap<PipelineKey,wgpu::RenderPipeline>,uniform:Buffer,vertices:Buffer,tiles:Buffer,cells:Buffer,lists:Buffer,counts:Buffer,args:Buffer,winners:Buffer,
 resident:Residency,draw_bind:Option<wgpu::BindGroup>,pixels:u32,
}
impl TerrainRenderer{
 pub fn new(d:&wgpu::Device)->Result<Self>{
  if !d.features().contains(wgpu::Features::SHADER_INT64|wgpu::Features::SHADER_INT64_ATOMIC_ALL_OPS){return Err("terrain points require native 64-bit atomics".into());}
  let c=wgpu::ShaderStages::COMPUTE;let v=wgpu::ShaderStages::VERTEX;let f=wgpu::ShaderStages::FRAGMENT;
  let uniform=||buffer(wgpu::BufferBindingType::Uniform);
  let plan_layout=layout(d,"terrain GPU setup",&[entry(0,c,uniform()),entry(1,c,storage(false)),entry(5,c,storage(false)),entry(6,c,storage(false)),entry(10,c,storage(true)),entry(11,c,storage(true))]);
  let finish_layout=layout(d,"terrain indirect args",&[entry(6,c,storage(true)),entry(7,c,storage(false))]);
  let paint_layout=layout(d,"terrain GPU visibility",&[entry(0,c,uniform()),entry(1,c,storage(true)),entry(2,c,storage(false)),entry(5,c,storage(true)),entry(6,c,storage(true))]);
  let mut entries=vec![entry(0,v|f,uniform()),entry(1,v,storage(true)),entry(2,v,storage(true)),entry(3,f,wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering))];
  for i in 4..10{entries.push(entry(i,f,wgpu::BindingType::Texture{sample_type:wgpu::TextureSampleType::Float{filterable:true},view_dimension:wgpu::TextureViewDimension::D2Array,multisampled:false}));}
  entries.push(entry(10,v,storage(true)));entries.push(entry(11,v,storage(true)));
  let draw_layout=layout(d,"terrain GPU material",&entries);
  let common=include_str!("terrain_gpu_common.wgsl");
  let setup_common=common.replace("var<storage,read> cells:","var<storage,read_write> cells:");
  let plan_shader=shader(d,"terrain GPU setup",format!("{setup_common}\n{}",include_str!("terrain_gpu_plan.wgsl")));
  let plan=compute(d,&plan_layout,&plan_shader,"prepare_cells");
  let finish_shader=shader(d,"terrain indirect args",include_str!("terrain_gpu_indirect.wgsl").to_owned());
  let finish=compute(d,&finish_layout,&finish_shader,"finish");
  let paint_shader=shader(d,"terrain GPU paint",format!("{common}\n{}",include_str!("terrain_gpu_paint.wgsl")));
  let paint=["paint_small","paint_medium","paint_large"].map(|name|compute(d,&paint_layout,&paint_shader,name));
  let shader=shader(d,"terrain point materials",format!("{common}\n{}",include_str!("terrain_shade.wgsl")));
  let s=storage_usage();
  Ok(Self{plan_layout,finish_layout,paint_layout,draw_layout,plan,finish,paint,shader,draws:HashMap::new(),
   uniform:Buffer::new(d,"terrain view",std::mem::size_of::<Params>() as u64,wgpu::BufferUsages::UNIFORM|wgpu::BufferUsages::COPY_DST),
   vertices:Buffer::new(d,"resident terrain vertices",16,s),tiles:Buffer::new(d,"terrain tile table",16,s),
   cells:Buffer::new(d,"GPU projected terrain cells",16,s),lists:Buffer::new(d,"terrain region lists",16,s),counts:Buffer::new(d,"terrain region counts",16,s),
   args:Buffer::new(d,"terrain indirect dispatch",36,s|wgpu::BufferUsages::INDIRECT),winners:Buffer::new(d,"terrain winners",16,s),
   resident:Residency::default(),draw_bind:None,pixels:0})
 }
 fn sync_tiles(&mut self,d:&wgpu::Device,q:&wgpu::Queue,patches:&[Patch],eye:DVec3,limit:u64)->Result<u64>{
  let (mapping,mut dirty)=self.resident.update(patches)?;
  let grid=self.resident.grid;
  let per_tile=(grid+1)*(grid+1);
  let slot_bytes=(per_tile*std::mem::size_of::<GroundVertex>()) as u64;
  let bytes=slot_bytes*self.resident.slots.len() as u64;
  if bytes>limit{return Err("resident terrain vertex storage exceeds device limit".into());}
  if self.vertices.capacity<bytes{
   let capacity=bytes.next_power_of_two().min(limit);
   self.vertices=Buffer::new(d,"resident terrain vertices",capacity,storage_usage());
   dirty=self.resident.slots.iter().enumerate().filter_map(|(i,v)|v.as_ref().map(|_|i)).collect();
  }
  let mut uploaded=0;
  for i in dirty{
   let v=self.resident.slots[i].as_ref().expect("active slot");
   q.write_buffer(&self.vertices.gpu,i as u64*slot_bytes,bytemuck::cast_slice(v.as_ref()));uploaded+=slot_bytes;
  }
  let mut desc=Vec::with_capacity(patches.len());
  for (p,slot) in patches.iter().zip(mapping){
   desc.push(TileDesc{offset:(DVec3::from_array(p.anchor)-eye).as_vec3().extend(0.0).to_array(),data:[u32::try_from(slot*per_tile)?,grid as u32,0,0]});
  }
  let tb=bytemuck::cast_slice::<TileDesc,u8>(&desc);
  self.tiles.ensure(d,"terrain tile table",tb.len() as u64,storage_usage());q.write_buffer(&self.tiles.gpu,0,tb);
  Ok(uploaded)
 }
 pub fn prepare(&mut self,d:&wgpu::Device,q:&wgpu::Queue,encoder:&mut wgpu::CommandEncoder,key:PipelineKey,view:TerrainView,patches:&[Patch],textures:TerrainTextures<'_>)->Result<TerrainWork>{
  let clock=Instant::now();
  self.draw_bind=None;self.pixels=0;
  if patches.is_empty()||view.size.contains(&0){return Ok(TerrainWork::default());}
  let pixels=view.size[0].checked_mul(view.size[1]).ok_or("terrain pixel overflow")?;
  let limits=d.limits();let limit=u64::from(limits.max_storage_buffer_binding_size).min(limits.max_buffer_size);
  let grid=patches[0].grid;
  let per_tile=u32::try_from(grid.checked_mul(grid).and_then(|n|n.checked_mul(2)).ok_or("terrain grid overflow")?)?;
  let regions=u32::try_from(patches.len())?.checked_mul(per_tile).ok_or("terrain region overflow")?;
  let wb=u64::from(pixels)*8;let cb=u64::from(regions)*CELL_BYTES;let lb=u64::from(regions)*12;
  if wb.max(cb).max(lb)>limit{return Err("GPU terrain storage exceeds device limit".into());}
  let max_dispatch=limits.max_compute_workgroups_per_dimension;
  if max_dispatch<256||u64::from(regions)*16>256*u64::from(max_dispatch){return Err("GPU terrain indirect dispatch exceeds device limit".into());}
  let uploaded=self.sync_tiles(d,q,patches,DVec3::from_array(view.eye),limit)?;
  let groups=regions.div_ceil(128);
  let width=groups.min(256);let height=groups.div_ceil(width);
  let s=storage_usage();
  self.cells.ensure(d,"GPU projected terrain cells",cb,s);self.lists.ensure(d,"terrain region lists",lb,s);self.winners.ensure(d,"terrain winners",wb,s);
  let params=Params{clip:view.clip,eye:DVec3::from_array(view.eye).as_vec3().extend(view.radius).to_array(),right:Vec3::from_array(view.right).extend(0.0).to_array(),up:Vec3::from_array(view.up).extend(0.0).to_array(),forward:Vec3::from_array(view.forward).extend(0.0).to_array(),light:Vec3::from_array(view.sun).extend(view.exposure).to_array(),clearing:view.clearing,extent:[view.size[0],view.size[1],u32::from(view.biome),u32::from(view.detail)],tasks:[regions,width,u32::from(view.debug),per_tile]};
  q.write_buffer(&self.uniform.gpu,0,bytemuck::bytes_of(&params));
  let setup=bind(d,&self.plan_layout,"terrain setup frame",&[(0,&self.uniform.gpu),(1,&self.cells.gpu),(5,&self.lists.gpu),(6,&self.counts.gpu),(10,&self.tiles.gpu),(11,&self.vertices.gpu)]);
  let finish=bind(d,&self.finish_layout,"terrain indirect frame",&[(6,&self.counts.gpu),(7,&self.args.gpu)]);
  let paint=bind(d,&self.paint_layout,"terrain visibility frame",&[(0,&self.uniform.gpu),(1,&self.cells.gpu),(2,&self.winners.gpu),(5,&self.lists.gpu),(6,&self.counts.gpu)]);
  let mut de=vec![wgpu::BindGroupEntry{binding:0,resource:self.uniform.gpu.as_entire_binding()},wgpu::BindGroupEntry{binding:1,resource:self.cells.gpu.as_entire_binding()},wgpu::BindGroupEntry{binding:2,resource:self.winners.gpu.as_entire_binding()},wgpu::BindGroupEntry{binding:3,resource:wgpu::BindingResource::Sampler(textures.sampler)},wgpu::BindGroupEntry{binding:10,resource:self.tiles.gpu.as_entire_binding()},wgpu::BindGroupEntry{binding:11,resource:self.vertices.gpu.as_entire_binding()}];
  for (i,t) in textures.arrays.into_iter().enumerate(){de.push(wgpu::BindGroupEntry{binding:4+i as u32,resource:wgpu::BindingResource::TextureView(t)});}
  self.draw_bind=Some(d.create_bind_group(&wgpu::BindGroupDescriptor{label:Some("terrain material frame"),layout:&self.draw_layout,entries:&de}));
  self.draws.entry(key).or_insert_with(||{
   let pl=pipeline_layout(d,&self.draw_layout);
   d.create_render_pipeline(&wgpu::RenderPipelineDescriptor{label:Some("Colibri terrain PointList"),layout:Some(&pl),
    vertex:wgpu::VertexState{module:&self.shader,entry_point:Some("vs"),compilation_options:Default::default(),buffers:&[]},
    fragment:Some(wgpu::FragmentState{module:&self.shader,entry_point:Some("fs"),compilation_options:Default::default(),targets:&[Some(wgpu::ColorTargetState{format:key.color,blend:None,write_mask:wgpu::ColorWrites::ALL})]}),
    primitive:wgpu::PrimitiveState{topology:wgpu::PrimitiveTopology::PointList,..Default::default()},
    depth_stencil:Some(wgpu::DepthStencilState{format:key.depth,depth_write_enabled:Some(true),depth_compare:Some(wgpu::CompareFunction::GreaterEqual),stencil:Default::default(),bias:Default::default()}),
    multisample:wgpu::MultisampleState{count:key.samples,..Default::default()},multiview_mask:None,cache:None})
  });

  encoder.clear_buffer(&self.winners.gpu,0,Some(wb));encoder.clear_buffer(&self.counts.gpu,0,None);
  // Separate passes keep storage writes and indirect reads in distinct usage scopes.
  {let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor{label:Some("terrain GPU projection"),timestamp_writes:None});pass.set_pipeline(&self.plan);pass.set_bind_group(0,&setup,&[]);pass.dispatch_workgroups(width,height,1);}
  {let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor{label:Some("terrain GPU indirect args"),timestamp_writes:None});pass.set_pipeline(&self.finish);pass.set_bind_group(0,&finish,&[]);pass.dispatch_workgroups(1,1,1);}
  {let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor{label:Some("terrain GPU pixel visibility"),timestamp_writes:None});pass.set_bind_group(0,&paint,&[]);for (i,p) in self.paint.iter().enumerate(){pass.set_pipeline(p);pass.dispatch_workgroups_indirect(&self.args.gpu,12*i as u64);}}
  self.pixels=pixels;Ok(TerrainWork{patches:patches.len(),cells:regions as usize,upload_bytes:uploaded,cpu_ms:clock.elapsed().as_secs_f64()*1000.0})
 }
 pub fn draw(&self,pass:&mut wgpu::RenderPass<'_>,key:PipelineKey){if let Some(bind)=&self.draw_bind{pass.set_pipeline(&self.draws[&key]);pass.set_bind_group(0,bind,&[]);pass.draw(0..self.pixels,0..1);}}
}

#[cfg(test)]
mod tests{
 use super::*;
 fn tile()->Patch{Patch{anchor:[0.0;3],grid:1,vertices:vec![GroundVertex::zeroed();4].into()}}
 #[test]fn stable_slots(){
  let mut r=Residency::default();let a=tile();let b=tile();let c=tile();
  let (first,dirty)=r.update(&[a.clone(),b.clone()]).unwrap();assert_eq!(first,vec![0,1]);assert_eq!(dirty,vec![0,1]);
  let (second,dirty)=r.update(&[b.clone(),a.clone()]).unwrap();assert_eq!(second,vec![1,0]);assert!(dirty.is_empty());
  let (third,dirty)=r.update(&[b.clone(),c]).unwrap();assert_eq!(third,vec![1,0]);assert_eq!(dirty,vec![0]);
 }
 #[test]fn layout(){assert_eq!(std::mem::size_of::<TileDesc>(),32);assert_eq!(std::mem::size_of::<Params>(),192);assert_eq!(CELL_BYTES,80);}
}
