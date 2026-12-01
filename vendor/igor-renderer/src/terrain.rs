//! Colibri near ground: projected heightfield samples and winner-only textures.
use std::{collections::HashMap,error::Error,sync::Arc};
use bytemuck::{Pod,Zeroable};
use glam::{DVec3,DMat3,Mat4,Vec3,Vec4};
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
 pub sun:[f32;3],pub exposure:f32,pub size:[u32;2],pub clearing:[f32;4],pub biome:bool,pub detail:bool,pub debug:bool,
}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Cell{corners:[GroundVertex;3],row0:[f32;4],row1:[f32;4],row2:[f32;4],bounds:[u32;4]}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Params{clip:[[f32;4];4],eye:[f32;4],right:[f32;4],up:[f32;4],forward:[f32;4],light:[f32;4],clearing:[f32;4],extent:[u32;4],tasks:[u32;4]}
#[derive(Default,Debug)]
pub struct TerrainWork{pub cells:usize,pub samples:u64,pub tasks:usize,pub packed_tasks:usize}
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
// Conservative screen bounds from homogeneous frustum clipping. The
// clipped polygon is never drawn: points are evaluated on the source surface.
fn pixel_bounds(q:[Vec4;3],size:[u32;2])->Option<[u32;4]>{
 let mut poly=[Vec4::ZERO;12];poly[..3].copy_from_slice(&q);
 let mut len=3usize;
 let plane=|p:Vec4,k:usize|match k{0=>p.x+p.w,1=>p.w-p.x,2=>p.y+p.w,3=>p.w-p.y,4=>p.z,_=>p.w-p.z};
 for k in 0..6{
  if len==0{return None;}
  let mut next=[Vec4::ZERO;12];let mut n=0usize;
  let mut prev=poly[len-1];let mut dp=plane(prev,k);
  for &curr in &poly[..len]{
   let dc=plane(curr,k);
   if (dp>=0.0)!=(dc>=0.0){next[n]=prev+(curr-prev)*(dp/(dp-dc));n+=1;}
   if dc>=0.0{next[n]=curr;n+=1;}
   prev=curr;dp=dc;
  }
  poly=next;len=n;
 }
 if len==0{return None;}
 let mut lo=glam::Vec2::splat(f32::INFINITY);let mut hi=glam::Vec2::splat(f32::NEG_INFINITY);
 let extent=glam::Vec2::new(size[0] as f32,size[1] as f32);
 for &v in &poly[..len]{
  if v.w<=0.0{return Some([0,0,size[0],size[1]]);}
  let xy=(glam::Vec2::new(v.x,-v.y)/v.w*0.5+0.5)*extent;
  lo=lo.min(xy);hi=hi.max(xy);
 }
 // Halo only expands the candidate search; it does not paint outside the surface.
 let a=(lo.floor()-1.0).clamp(glam::Vec2::ZERO,extent).as_uvec2();
 let b=(hi.ceil()+1.0).clamp(glam::Vec2::ZERO,extent).as_uvec2();
 (a.x<b.x&&a.y<b.y).then_some([a.x,a.y,b.x-a.x,b.y-a.y])
}
fn make_cell(corners:[GroundVertex;3],q:[Vec4;3],size:[u32;2])->Option<Cell>{
 let bounds=pixel_bounds(q,size)?;
 // Invert the homogeneous source map once in f64. Shift the coordinate
 // origin to the bounding rectangle, so even tiny far cells avoid f32
 // cancellation in the shader. Row.w retains the source clip-space z.
 let m=DMat3::from_cols_array(&[
  q[0].x as f64,q[0].y as f64,q[0].w as f64,
  q[1].x as f64,q[1].y as f64,q[1].w as f64,
  q[2].x as f64,q[2].y as f64,q[2].w as f64]);
 let det=m.determinant();
 if !det.is_finite()||det.abs()<1e-18{return None;}
 let inv=m.inverse().transpose();
 let sx=2.0/f64::from(size[0]);let sy=-2.0/f64::from(size[1]);
 let ox=(f64::from(bounds[0])+0.5)*sx-1.0;
 let oy=(f64::from(bounds[1])+0.5)*sy+1.0;
 let row=|v:DVec3,z:f32|[(v.x*sx) as f32,(v.y*sy) as f32,(v.x*ox+v.y*oy+v.z) as f32,z];
 let row0=row(inv.x_axis,q[0].z);let row1=row(inv.y_axis,q[1].z);let row2=row(inv.z_axis,q[2].z);
 if !row0.iter().chain(&row1).chain(&row2).all(|x|x.is_finite()){return None;}
 Some(Cell{corners,row0,row1,row2,bounds})
}
fn plan(patches:&[Patch],view:TerrainView)->Result<(Vec<Cell>,Vec<[u32;2]>,TerrainWork)>{
 let eye=DVec3::from_array(view.eye);let right=Vec3::from_array(view.right);let up=Vec3::from_array(view.up);let forward=Vec3::from_array(view.forward);
 let clip=Mat4::from_cols_array_2d(&view.clip);
 let mut cells=Vec::new();let mut tasks=Vec::new();let mut small=Vec::new();let mut work=TerrainWork::default();
 let project=|v:Vec3|clip*Vec4::new(v.dot(right),v.dot(up),-v.dot(forward),1.0);
 for patch in patches{
  let grid=patch.grid;let stride=grid+1;
  if grid==0||patch.vertices.len()!=stride*stride{return Err("invalid terrain point grid".into());}
  let offset=(DVec3::from_array(patch.anchor)-eye).as_vec3();
  let verts:Vec<_>=patch.vertices.iter().map(|v|{let mut v=*v;v.position_height=(xyz(v.position_height)+offset).extend(v.position_height[3]).to_array();v}).collect();
  let clips:Vec<_>=verts.iter().map(|v|project(xyz(v.position_height))).collect();
  for y in 0..grid{for x in 0..grid{
   let a=y*stride+x;let b=a+1;let c=a+stride;let e=c+1;
   let q=[clips[a],clips[b],clips[c],clips[e]];
   if q.iter().all(|v|v.w<=0.0)||q.iter().all(|v|v.x< -v.w)||q.iter().all(|v|v.x>v.w)||q.iter().all(|v|v.y< -v.w)||q.iter().all(|v|v.y>v.w)||q.iter().all(|v|v.z<0.0)||q.iter().all(|v|v.z>v.w){continue;}
   // Retain the two affine heightfield regions of the original cell.
   // No triangle draw calls; output is one surface point per covered pixel.
   for ix in [[a,b,c],[e,c,b]]{
    let Some(cell)=make_cell(ix.map(|i|verts[i]),ix.map(|i|clips[i]),view.size) else{continue;};
    let n=cell.bounds[2].checked_mul(cell.bounds[3]).ok_or("terrain pixel region overflow")?;
    let id=u32::try_from(cells.len())?;
    cells.push(cell);work.samples+=u64::from(n);
    // Compact short regions into mixed-cell workgroups. Every candidate
    // is still evaluated exactly once; no coverage stride or point budget.
    if n<=64{for i in 0..n{small.push([id,i]);}}
    else{for i in 0..n.div_ceil(128){tasks.push([id,i*128]);}}
   }
  }}
 }
 let large=tasks.len();
 work.packed_tasks=small.len().div_ceil(128);
 work.tasks=large+work.packed_tasks;
 small.resize(work.packed_tasks*128,[u32::MAX,0]);
 tasks.extend(small);
 work.cells=cells.len();Ok((cells,tasks,work))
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
  let n=u32::try_from(work.tasks)?;let large=u32::try_from(work.tasks-work.packed_tasks)?;let width=n.min(limits.max_compute_workgroups_per_dimension);let height=n.div_ceil(width);
  if height>limits.max_compute_workgroups_per_dimension{return Err("terrain dispatch exceeds device limit".into());}
  let s=wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_DST;
  self.cells.ensure(d,"terrain cells",cb.len() as u64,s);self.tasks.ensure(d,"terrain tasks",tb.len() as u64,s);self.winners.ensure(d,"terrain winners",wb,s);
  let params=Params{clip:view.clip,eye:DVec3::from_array(view.eye).as_vec3().extend(view.radius).to_array(),right:Vec3::from_array(view.right).extend(0.0).to_array(),up:Vec3::from_array(view.up).extend(0.0).to_array(),forward:Vec3::from_array(view.forward).extend(0.0).to_array(),light:Vec3::from_array(view.sun).extend(view.exposure).to_array(),clearing:view.clearing,extent:[view.size[0],view.size[1],u32::from(view.biome),u32::from(view.detail)],tasks:[n,width,u32::from(view.debug),large]};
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
 #[test]fn layout(){assert_eq!(std::mem::size_of::<GroundVertex>(),48);assert_eq!(std::mem::size_of::<Cell>(),208);assert_eq!(std::mem::size_of::<Params>(),192);}
 #[test]fn perspective_weights(){
  let q=[Vec4::new(-1.0,-1.0,0.2,2.0),Vec4::new(1.0,-1.0,0.2,2.0),Vec4::new(0.0,2.0,0.2,4.0)];
  let c=make_cell([GroundVertex::zeroed();3],q,[101,101]).unwrap();
  let v=Vec3::new(50.0-c.bounds[0] as f32,50.0-c.bounds[1] as f32,1.0);
  let b=Vec3::new(xyz(c.row0).dot(v),xyz(c.row1).dot(v),xyz(c.row2).dot(v));
  assert!(b.min_element()>0.0);
  let p=q[0]*b.x+q[1]*b.y+q[2]*b.z;
  assert!(p.x.abs()<1e-5&&p.y.abs()<1e-5&&(p.w-1.0).abs()<1e-5);
 }
 #[test]fn clipped_bounds(){
  let q=[Vec4::new(-2.0,-1.0,0.2,1.0),Vec4::new(1.0,-1.0,0.2,1.0),Vec4::new(0.0,1.0,0.2,1.0)];
  assert_eq!(pixel_bounds(q,[100,100]),Some([0,0,100,100]));
 }
}
