//! Packed analytic plant recipes and GPU reconstruction. Source meshes are not needed
//! for the near-field model. The same 16-byte point representation is used by PlantRenderer.
use bytemuck::{Pod,Zeroable};
use glam::Vec3;
use std::{path::Path,fs,sync::OnceLock};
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
 // Immutable per-species coefficients survive point-cache eviction.
 gpu:OnceLock<wgpu::Buffer>,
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
 Ok(PlantGeometry{points:Vec::new(),min:lo,extent,area,dna:Some(Dna{surfaces,count,gpu:OnceLock::new()})})
}
// Direct authoring of analytic sections. No vertices or connectivity are
// constructed: a blade is a ruled surface with a piecewise-linear width profile.
#[derive(Default)]
pub struct RecipeBuilder{surfaces:Vec<(Surface,f64)>}
impl RecipeBuilder{
 pub fn blade_span(&mut self,a:[[f32;3];3],b:[[f32;3];3],ca:[[f32;3];3],cb:[[f32;3];3]){
  let end=|p:[[f32;3];3],c:[[f32;3];3]|{
   let center=Vec3::from_array(p[0]);
   End{center:center.extend(0.0).to_array(),u:Vec3::from_array(p[1]).extend(0.0).to_array(),
       v:Vec3::from_array(p[2]).extend(0.0).to_array(),
       colors:std::array::from_fn(|i|Vec3::from_array(c[i.min(2)]).extend(1.0).to_array())}
  };
  self.push(Surface{a:end(a,ca),b:end(b,cb),grid:[0;4],flags:[2,0,0,0]});
 }
 // A horizontal circular section (with optional elliptical axes) for stones,
 // seed heads, berries and other closed profiles. End radius can be zero.
 pub fn tube_span(&mut self,a:[f32;3],b:[f32;3],ra:f32,rb:f32,aspect:f32,c:[f32;3]){
  let end=|p:[f32;3],r:f32|End{center:Vec3::from_array(p).extend(r).to_array(),
   u:[1.0,0.0,0.0,0.0],v:[0.0,0.0,aspect,0.0],
   colors:[Vec3::from_array(c).extend(1.0).to_array();4]};
  self.push(Surface{a:end(a,ra),b:end(b,rb),grid:[0;4],flags:[0,0,0,0]});
 }
 fn push(&mut self,s:Surface){
  // Surface area quadrature is over the analytic map, not source triangles.
  let mut area=0.0f64;
  let m=if s.flags[0]==2{4}else{12};
  for i in 0..4{
   for j in 0..m{
    let t=(i as f32+0.5)/4.0;let q=(j as f32+0.5)/m as f32;
    let da=position(s,t+0.001,q)-position(s,t-0.001,q);
    let db=position(s,t,q+0.001)-position(s,t,q-0.001);
    area+=f64::from(da.cross(db).length())/0.000004/(4*m) as f64;
   }
  }
  if area.is_finite()&&area>1e-10{self.surfaces.push((s,area));}
 }
 pub fn finish(self,spacing:f32,max_points:usize)->Option<PlantGeometry>{
  if self.surfaces.is_empty()||self.surfaces.len()>MAX_SURFACES||max_points==0{return None;}
  let area:f64=self.surfaces.iter().map(|(_,a)|*a).sum();
  let count=((area/f64::from(spacing.max(0.0005)).powi(2)).ceil() as usize).max(128).min(max_points).min(262144);
  let mut lo=Vec3::splat(f32::INFINITY);let mut hi=Vec3::splat(f32::NEG_INFINITY);
  let mut sum=0.0;let mut previous=0u32;
  let total=self.surfaces.len();
  let surfaces=self.surfaces.into_iter().enumerate().map(|(i,(mut s,w))|{
   for e in [s.a,s.b]{
    let c=xyz(e.center);
    if s.flags[0]==2{
     for p in [c,c+xyz(e.u),c+xyz(e.v)]{lo=lo.min(p);hi=hi.max(p);}
    }else{
     let r=(xyz(e.u).abs()+xyz(e.v).abs())*e.center[3];
     lo=lo.min(c-r);hi=hi.max(c+r);
    }
   }
   sum+=w;
   let end=((sum/area*16777216.0).round() as u32)
    .clamp(previous+1,16777216-(total-i-1) as u32);
   s.grid[0]=end;previous=end;s
  }).collect();
  Some(PlantGeometry{points:Vec::new(),min:lo,extent:(hi-lo).max(Vec3::splat(1e-6)),area:area as f32,
   dna:Some(Dna{surfaces,count,gpu:OnceLock::new()})})
 }
}
// The distant cluster builder only needs a tiny CPU prefix, not a source mesh.
// Evaluate the same deterministic surface/rank functions as plant_dna.wgsl.
fn xyz(v:[f32;4])->Vec3{Vec3::new(v[0],v[1],v[2])}
fn ring(e:End,q:f32,kind:u32)->Vec3{
 let (mut y,mut x)=(q*std::f32::consts::TAU).sin_cos();
 if kind==1{let l=(x.abs()+y.abs()).max(1e-6);x/=l;y/=l;}
 (xyz(e.u)*x+xyz(e.v)*y)*e.center[3]
}
fn edge(e:End,q:f32)->Vec3{
 let s=q*2.0-1.0;xyz(if s<0.0{e.u}else{e.v})*s.abs()
}
fn position(s:Surface,t:f32,q:f32)->Vec3{
 let kind=s.flags[0];
 if kind==3{return xyz(s.a.center)+ring(s.a,q,0)*t;}
 let c=xyz(s.a.center).lerp(xyz(s.b.center),t);
 if kind==2{c+edge(s.a,q).lerp(edge(s.b,q),t)}
 else{c+ring(s.a,q,kind).lerp(ring(s.b,q,kind),t)}
}
fn color(e:End,q:f32,kind:u32)->Vec3{
 let x=if kind==2{q*2.0}else{q.fract()*4.0};
 let a=(x.floor() as usize).min(if kind==2{1}else{3});
 xyz(e.colors[a]).lerp(xyz(e.colors[(a+1)%4]),x-a as f32)
}
fn sample(dna:&Dna,i:u32)->(Vec3,Vec3,Vec3){
 let rank=i.reverse_bits()>>8;
 let s=dna.surfaces[dna.surfaces.partition_point(|s|s.grid[0]<=rank).min(dna.surfaces.len()-1)];
 let unit=|x:u32|((super::hash(x)>>8) as f32+0.5)/16777216.0;
 let t=unit(i.wrapping_mul(0x9e3779b9).wrapping_add(17));
 let q=unit(i.wrapping_mul(0x85ebca6b).wrapping_add(91));
 let p=position(s,t,q);
 let da=position(s,(t+0.001).min(1.0),q)-position(s,(t-0.001).max(0.0),q);
 let db=position(s,t,(q+0.001).min(1.0))-position(s,t,(q-0.001).max(0.0));
 let normal=|v:Vec3,fallback:Vec3|if v.length_squared()<1e-20{fallback}else{v.normalize()};
 let mut n=normal(da.cross(db),Vec3::Y);
 if s.flags[0]<2{
  if n.dot(p-xyz(s.a.center).lerp(xyz(s.b.center),t))<0.0{n=-n;}
 }else if s.flags[0]==3{
  n=normal(xyz(s.a.u).cross(xyz(s.a.v)),n);if s.flags[1]==0{n=-n;}
 }else if s.flags[1]==1{n=-n;}
 (p,n,color(s.a,q,s.flags[0]).lerp(color(s.b,q,s.flags[0]),t))
}
pub fn preview(g:&PlantGeometry,count:usize)->PlantGeometry{
 let dna=g.dna.as_ref().expect("analytic preview source");
 let pack=|v:Vec3|super::q8(v.x)|(super::q8(v.y)<<8)|(super::q8(v.z)<<16);
 let points=(0..count.min(dna.count)).map(|i|{
  let (p,n,c)=sample(dna,i as u32);let p=(p-g.min)/g.extent;
  super::PlantPoint([super::q16(p.x)|(super::q16(p.y)<<16),super::q16(p.z),pack(n*0.5+0.5),pack(c)|0xff000000])
 }).collect();
 PlantGeometry{points,min:g.min,extent:g.extent,area:g.area,dna:None}
}
pub fn bloom(g:&PlantGeometry)->Option<Vec3>{
 let dna=g.dna.as_ref()?;
 (0..dna.count.min(512)).filter_map(|i|{
  let (p,n,c)=sample(dna,i as u32);
  (n.y>0.24&&c.x.max(c.z)>=0.056&&c.x.max(c.z)>=c.y*0.96).then_some((p.y+n.y*0.028,p))
 }).max_by(|a,b|a.0.total_cmp(&b.0)).map(|(_,p)|p)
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
  let mut coefficient_bytes=0;
  let input=dna.gpu.get_or_init(||{
   let contents=bytemuck::cast_slice(&dna.surfaces);
   coefficient_bytes=contents.len() as u64;
   d.create_buffer_init(&wgpu::util::BufferInitDescriptor{label:Some("resident plant DNA coefficients"),contents,usage:wgpu::BufferUsages::STORAGE})
  });
  let uniform=d.create_buffer_init(&wgpu::util::BufferInitDescriptor{label:Some("plant DNA job"),contents:bytemuck::bytes_of(&job),usage:wgpu::BufferUsages::UNIFORM});
  let binding=|binding,resource|wgpu::BindGroupEntry{binding,resource};
  let bind=d.create_bind_group(&wgpu::BindGroupDescriptor{label:None,layout:&self.layout,entries:&[
   binding(0,uniform.as_entire_binding()),binding(1,input.as_entire_binding()),binding(2,output.as_entire_binding())]});
  let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor{label:Some("plant DNA cache suffix"),timestamp_writes:None});
  pass.set_pipeline(&self.pipeline);pass.set_bind_group(0,&bind,&[]);pass.dispatch_workgroups(count.div_ceil(64),1,1);
  coefficient_bytes+std::mem::size_of::<Job>() as u64
 }
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn layout(){assert_eq!(std::mem::size_of::<End>(),112);assert_eq!(std::mem::size_of::<Surface>(),256);assert_eq!(std::mem::size_of::<Job>(),48);}
 #[test]fn malformed(){assert!(parse(b"PDN1").is_err());assert!(parse(&[0;40]).is_err());}
 #[test]fn direct_recipe_has_bounded_prefix(){
  let mut b=RecipeBuilder::default();
  b.blade_span([[0.0,0.0,0.0],[-0.1,0.0,0.0],[0.1,0.0,0.0]],
   [[0.0,1.0,0.0],[0.0;3],[0.0;3]],[[0.1,0.3,0.05];3],[[0.2,0.4,0.1];3]);
  b.tube_span([0.0,0.0,0.0],[0.0,0.2,0.0],0.1,0.0,0.8,[0.2;3]);
  let g=b.finish(0.004,32768).unwrap();assert!(g.points.is_empty());assert!(g.point_count()<=32768);
  let d=g.dna.as_ref().unwrap();assert_eq!(d.surfaces.last().unwrap().grid[0],16777216);
  assert!(d.surfaces.windows(2).all(|w|w[0].grid[0]<w[1].grid[0]));
  assert_eq!(preview(&g,32).points.len(),32);
  for i in 0..4096{let (p,n,c)=sample(d,i);assert!(p.is_finite()&&n.is_finite()&&c.is_finite());
   assert!((p-g.min).min_element()>=-1e-5);assert!((g.min+g.extent-p).min_element()>=-1e-5);}
 }
}
