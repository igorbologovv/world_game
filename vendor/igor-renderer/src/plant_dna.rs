//! Packed analytic plant recipes and GPU reconstruction. Source meshes are not needed
//! for the near-field model. The same 16-byte point representation is used by PlantRenderer.
use bytemuck::{Pod,Zeroable};
use glam::Vec3;
use std::{path::Path,fs};
use wgpu::util::DeviceExt;
use super::PlantGeometry;

#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct End {
 center:[f32;4],u:[f32;4],v:[f32;4],colors:[[f32;4];4],
}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Surface {
 a:End,b:End,grid:[u32;4],flags:[u32;4],
}
pub struct Dna {
 surfaces:Vec<Surface>,
 pub(super) count:usize,
}
type Result<T>=std::result::Result<T,Box<dyn std::error::Error>>;
const MAX_SURFACES:usize=100_000;
pub fn load(path:&Path)->Result<PlantGeometry>{
 let data=fs::read(path)?;
 parse(&data)
}
fn parse(data:&[u8])->Result<PlantGeometry>{
 if data.len()<40||&data[..4]!=b"PDN1"{return Err("invalid Plant DNA header".into());}
 let u=|i:usize|u32::from_le_bytes(data[i..i+4].try_into().unwrap());
 let f=|i:usize|f32::from_bits(u(i));
 let n=u(4) as usize;let count=u(8) as usize;let area=f(12);
 let lo=Vec3::new(f(16),f(20),f(24));
 let extent=Vec3::new(f(28),f(32),f(36));
 if n==0||n>MAX_SURFACES||count==0||count>262_144||!area.is_finite()||area<=0.0||
    !lo.is_finite()||!extent.is_finite()||extent.min_element()<=0.0||
    data.len()!=40+n*std::mem::size_of::<Surface>(){return Err("invalid Plant DNA sizes or bounds".into());}
 if cfg!(target_endian="big"){return Err("Plant DNA requires little endian host".into());}
 let surfaces:Vec<Surface>=data[40..].chunks_exact(std::mem::size_of::<Surface>()).map(bytemuck::pod_read_unaligned::<Surface>).collect();
 let mut previous=0;
 for s in &surfaces {
  if s.grid[0]<=previous||s.grid[0]>16777216||s.flags[0]>3||s.flags[1]>1{return Err("invalid Plant DNA surface rank or kind".into());}
  for e in [s.a,s.b] {
   if e.center.iter().chain(e.u.iter()).chain(e.v.iter()).chain(e.colors.iter().flatten()).any(|x|!x.is_finite())||e.center[3]<0.0{return Err("invalid Plant DNA coefficient".into());}
  }
  previous=s.grid[0];
 }
 if previous!=16777216{return Err("incomplete Plant DNA rank domain".into());}
 Ok(PlantGeometry{points:Vec::new(),min:lo,extent,area,dna:Some(Dna{surfaces,count})})
}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Job{lo:[f32;4],extent:[f32;4],range:[u32;4]}
pub(super) struct Generator {
 layout:wgpu::BindGroupLayout,
 pipeline:wgpu::ComputePipeline,
}
impl Generator {
 pub(super) fn new(d:&wgpu::Device)->Self{
  let entry=|binding,ty|wgpu::BindGroupLayoutEntry{binding,visibility:wgpu::ShaderStages::COMPUTE,
   ty:wgpu::BindingType::Buffer{ty,has_dynamic_offset:false,min_binding_size:None},count:None};
  let layout=d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor{label:Some("plant DNA reconstruction"),entries:&[
   entry(0,wgpu::BufferBindingType::Uniform),
   entry(1,wgpu::BufferBindingType::Storage{read_only:true}),
   entry(2,wgpu::BufferBindingType::Storage{read_only:false})]});
  let pl=d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor{label:None,bind_group_layouts:&[Some(&layout)],immediate_size:0});
  let module=d.create_shader_module(wgpu::ShaderModuleDescriptor{label:Some("plant DNA analytic surface reconstruction"),source:wgpu::ShaderSource::Wgsl(include_str!("plant_dna.wgsl").into())});
  let pipeline=d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor{label:Some("plant DNA cache miss"),layout:Some(&pl),module:&module,entry_point:Some("reconstruct"),compilation_options:Default::default(),cache:None});
  Self{layout,pipeline}
 }
 pub(super) fn encode(&self,d:&wgpu::Device,encoder:&mut wgpu::CommandEncoder,output:&wgpu::Buffer,g:&PlantGeometry,base:u32,start:u32,count:u32)->u64{
  let dna=g.dna.as_ref().expect("DNA source");
  let job=Job{lo:g.min.extend(0.0).to_array(),extent:g.extent.extend(0.0).to_array(),range:[base,start,count,dna.surfaces.len() as u32]};
  let input=d.create_buffer_init(&wgpu::util::BufferInitDescriptor{label:Some("plant DNA coefficients"),contents:bytemuck::cast_slice(&dna.surfaces),usage:wgpu::BufferUsages::STORAGE});
  let uniform=d.create_buffer_init(&wgpu::util::BufferInitDescriptor{label:Some("plant DNA job"),contents:bytemuck::bytes_of(&job),usage:wgpu::BufferUsages::UNIFORM});
  let binding=|binding,resource|wgpu::BindGroupEntry{binding,resource};
  let bind=d.create_bind_group(&wgpu::BindGroupDescriptor{label:None,layout:&self.layout,entries:&[
   binding(0,uniform.as_entire_binding()),binding(1,input.as_entire_binding()),binding(2,output.as_entire_binding())]});
  let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor{label:Some("plant DNA cache suffix"),timestamp_writes:None});
  pass.set_pipeline(&self.pipeline);pass.set_bind_group(0,&bind,&[]);pass.dispatch_workgroups(count.div_ceil(64),1,1);
  (dna.surfaces.len()*std::mem::size_of::<Surface>()+std::mem::size_of::<Job>()) as u64
 }
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn layout(){assert_eq!(std::mem::size_of::<End>(),112);assert_eq!(std::mem::size_of::<Surface>(),256);assert_eq!(std::mem::size_of::<Job>(),48);}
 #[test]fn malformed(){assert!(parse(b"PDN1").is_err());assert!(parse(&[0;40]).is_err());}
}
