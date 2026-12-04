//! Independent, pre-baked vegetation point clouds. No source connectivity in the renderer.
use std::{collections::{HashMap,HashSet},error::Error,sync::Arc,time::Instant};
use bytemuck::{Pod,Zeroable};
use glam::{DVec3,Vec3};
use crate::{PipelineKey,terrain::TerrainView};
#[path="plant_dna.rs"]
pub mod dna;
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable,Debug)]
pub struct PlantPoint(pub [u32;4]);
/// Import-only source attributes. Not stored in GPU model data.
#[derive(Clone,Copy)]
pub struct SourceVertex{pub position:[f32;3],pub normal:[f32;3],pub color:[f32;4],pub wind:[f32;2]}
pub struct PlantGeometry{
 pub points:Vec<PlantPoint>,pub min:Vec3,pub extent:Vec3,pub area:f32,
 pub dna:Option<dna::Dna>,
}
impl PlantGeometry{
 pub fn point_count(&self)->usize{self.dna.as_ref().map_or(self.points.len(),|d|d.count)}
}
#[derive(Clone)]
pub struct PlantPatch{
 pub anchor:[f64;3],pub rotation:[f32;4],pub scale:[f32;3],pub phase:f32,
 /// True for shared authored plants; false for already-batched background or static ferns.
 pub instance_wind:bool,pub geometry:Arc<PlantGeometry>,pub coverage:f32,
}
fn q16(x:f32)->u32{(x.clamp(0.0,1.0)*65535.0).round() as u32}
fn q8(x:f32)->u32{(x.clamp(0.0,1.0)*255.0).round() as u32}
fn hash(mut x:u32)->u32{x^=x>>16;x=x.wrapping_mul(0x7feb352d);x^=x>>15;x=x.wrapping_mul(0x846ca68b);x^(x>>16)}
fn unit(x:u32)->f32{(hash(x)>>8) as f32*(1.0/16777216.0)}
/// Deterministic area-weighted point conversion at asset/patch preparation.
/// No triangles, barycentric data, or references to source faces are retained.
pub fn bake(source:&[SourceVertex],indices:&[u32],spacing:f32,max_points:usize)->PlantGeometry{
 let mut lo=Vec3::splat(f32::INFINITY);let mut hi=Vec3::splat(f32::NEG_INFINITY);
 for v in source{let p=Vec3::from_array(v.position);lo=lo.min(p);hi=hi.max(p);}
 if source.is_empty(){return PlantGeometry{points:Vec::new(),min:Vec3::ZERO,extent:Vec3::ONE,area:0.0,dna:None};}
 let extent=(hi-lo).max(Vec3::splat(1e-6));
 let mut cumulative=Vec::new();let mut area=0.0f64;
 for f in indices.chunks_exact(3){
  let [a,b,c]=[f[0] as usize,f[1] as usize,f[2] as usize];
  if a>=source.len()||b>=source.len()||c>=source.len(){continue;}
  let x=Vec3::from_array(source[a].position);let y=Vec3::from_array(source[b].position);let z=Vec3::from_array(source[c].position);
  let weight=f64::from((y-x).cross(z-x).length())*0.5;
  if weight>0.0&&weight.is_finite(){area+=weight;cumulative.push((area,[a,b,c]));}
 }
 if cumulative.is_empty(){return PlantGeometry{points:Vec::new(),min:lo,extent,area:0.0,dna:None};}
 let count=((area/f64::from(spacing.max(0.0005)).powi(2)).ceil() as usize).max(512).min(max_points.max(1));
 let mut points=Vec::with_capacity(count);
 // Low-discrepancy prefix in the area domain, decorrelated surface samples.
 // Every prefix is a valid lower-density point cloud.
 for i in 0..count{
  let id=i as u32;
  let target=(f64::from(id.reverse_bits())+0.5)/4294967296.0*area;
  let k=cumulative.partition_point(|(end,_)|*end<=target).min(cumulative.len()-1);
  let [a,b,c]=cumulative[k].1.map(|j|source[j]);
  let mut u=unit(id.wrapping_mul(0x9e3779b9).wrapping_add(17));let mut v=unit(id.wrapping_mul(0x85ebca6b).wrapping_add(91));
  if u+v>1.0{u=1.0-u;v=1.0-v;}
  let w=1.0-u-v;
  let pos=Vec3::from_array(a.position)*w+Vec3::from_array(b.position)*u+Vec3::from_array(c.position)*v;
  let normal=(Vec3::from_array(a.normal)*w+Vec3::from_array(b.normal)*u+Vec3::from_array(c.normal)*v).normalize_or_zero();
  let q=(pos-lo)/extent;
  let color=std::array::from_fn::<_,4,_>(|j|q8(a.color[j]*w+b.color[j]*u+c.color[j]*v));
  let weight=q8((a.wind[0]*w+b.wind[0]*u+c.wind[0]*v)/0.17);
  let phase=q8(a.wind[1].rem_euclid(std::f32::consts::TAU)/std::f32::consts::TAU);
  points.push(PlantPoint([q16(q.x)|(q16(q.y)<<16),q16(q.z)|(weight<<16)|(phase<<24),
   q8(normal.x*0.5+0.5)|(q8(normal.y*0.5+0.5)<<8)|(q8(normal.z*0.5+0.5)<<16),
   color[0]|(color[1]<<8)|(color[2]<<16)|(color[3]<<24)]));
 }
 PlantGeometry{points,min:lo,extent,area:area as f32,dna:None}
}
type Result<T>=std::result::Result<T,Box<dyn Error>>;
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct TileDesc{offset:[f32;4],rotation:[f32;4],scale:[f32;4],lo:[f32;4],extent:[f32;4],data:[u32;4]}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Params{clip:[[f32;4];4],eye:[f32;4],right:[f32;4],up:[f32;4],forward:[f32;4],light:[f32;4],clearing:[f32;4],extent:[u32;4],tasks:[u32;4]}
#[derive(Default,Debug)]
pub struct PlantWork{pub patches:usize,pub cells:usize,pub upload_bytes:u64,pub cpu_ms:f64,pub resident_models:usize,pub pending_models:usize,pub deferred_instances:usize,pub cache_bytes:u64,pub cluster_points:usize,pub generated_points:usize,pub prefetched_points:usize,pub near_points:usize,pub near_pending:usize,pub near_cache_bytes:u64}
/// Ground-cover handoff from detailed patches to static, size-tagged point clusters.
pub struct ClusterLod<'a> {
    /// Compact clouds with each plant's span in the packed color's high byte, in units of 4/255 m.
    pub patches: &'a [PlantPatch],
    /// Start and end of the complementary fade from detailed ground cover, in meters.
    pub detail_blend: [f32; 2],
    /// Outer distance of the compact point stream, in meters.
    pub reach: f32,
}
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

fn bind(d:&wgpu::Device,l:&wgpu::BindGroupLayout,buffers:&[(u32,&wgpu::Buffer)])->wgpu::BindGroup{
 let entries:Vec<_>=buffers.iter().map(|(binding,b)|wgpu::BindGroupEntry{binding:*binding,resource:b.as_entire_binding()}).collect();
 d.create_bind_group(&wgpu::BindGroupDescriptor{label:Some("plant cloud frame"),layout:l,entries:&entries})
}
fn usage()->wgpu::BufferUsages{wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_DST}
fn identity(g:&Arc<PlantGeometry>)->usize{Arc::as_ptr(g) as usize}
// Fixed-size GPU pages: no relocation or re-upload when the active set changes.
// Allocation and eviction operate on point ranges, never on a global point budget.
const PAGE_BYTES:u64=32*1024*1024;
const CACHE_TARGET:u64=512*1024*1024;
const UPLOAD_BYTES:u64=8*1024*1024;
const PREFETCH_BYTES:u64=1024*1024;
const PREFETCH_RADIUS:f64=32.0;
const PREFETCH_MAX:usize=32768;
// Forest-style density refinement. Only analytic plants have an unlimited
// deterministic sample sequence; legacy point clouds retain their old LOD.
const NEAR_FACTOR:usize=16;
const NEAR_LIMIT:usize=4_194_304;
const NEAR_CHUNK:usize=65_536;
type CacheKey=(usize,usize); // model identity, 0=base; 1..=close suffix chunks
fn near_capacity(base:usize)->usize{base.saturating_mul(NEAR_FACTOR).min(NEAR_LIMIT).max(base)}
// Continuous cap across the near and middle distance bands. The projected
// surface demand still decides how many samples are actually submitted.
fn near_factor(distance:f32)->f32{
 if distance<=1.0{NEAR_FACTOR as f32}
 else if distance<3.0{16.0-8.0*((distance-1.0)/2.0)}
 else if distance<6.0{8.0-4.0*((distance-3.0)/3.0)}
 else{1.0+3.0*((12.0-distance)/6.0).clamp(0.0,1.0)}
}
fn near_count(base:usize,wanted:usize,distance:f32)->usize{
 wanted.min(((base as f32*near_factor(distance)).ceil() as usize).min(near_capacity(base)))
}
// Both scheduling and drawing use exactly the same non-overlapping intervals.
fn ranges(base:usize,count:usize)->impl Iterator<Item=(usize,usize)>{
 let extra=count.saturating_sub(base);
 std::iter::once((0,count.min(base))).chain((0..extra.div_ceil(NEAR_CHUNK)).map(move |i|
  (i+1,(extra-i*NEAR_CHUNK).min(NEAR_CHUNK))))
}
fn range_slot(base:usize,chunk:usize)->(usize,usize){
 if chunk==0{(0,base)}else{
  let first=base+(chunk-1)*NEAR_CHUNK;
  (first,near_capacity(base).saturating_sub(first).min(NEAR_CHUNK))
 }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Span{start:u32,len:u32}
struct FreeList{spans:Vec<Span>}
impl FreeList{
 fn new(n:u32)->Self{Self{spans:vec![Span{start:0,len:n}]}}
 fn take(&mut self,n:u32)->Option<u32>{
  let i=self.spans.iter().position(|s|s.len>=n)?;
  let at=self.spans[i].start;
  self.spans[i].start+=n;self.spans[i].len-=n;
  if self.spans[i].len==0{self.spans.remove(i);}
  Some(at)
 }
 fn release(&mut self,span:Span){
  let i=self.spans.partition_point(|s|s.start<span.start);
  self.spans.insert(i,span);
  let mut i=i.saturating_sub(1);
  while i+1<self.spans.len(){
   let a=self.spans[i];let b=self.spans[i+1];
   debug_assert!(a.start+a.len<=b.start);
   if a.start+a.len==b.start{self.spans[i].len+=b.len;self.spans.remove(i+1);}
   else{i+=1;}
  }
 }
}
struct Resident{
 geometry:Arc<PlantGeometry>,page:usize,offset:u32,capacity:u32,uploaded:u32,last_used:u64,
}
struct Page{
 points:Buffer,tiles:Buffer,jobs:Buffer,free:FreeList,
 bind:Option<wgpu::BindGroup>,vertices:u32,
}
impl Page{
 fn new(d:&wgpu::Device,bytes:u64)->Self{
  Self{points:Buffer::new(d,"stable plant cloud page",bytes,usage()),
   tiles:Buffer::new(d,"plant instances",16,usage()),jobs:Buffer::new(d,"plant point jobs",16,usage()),
   free:FreeList::new((bytes/16) as u32),bind:None,vertices:0}
 }
}
pub struct PlantRenderer{
 draw_layout:wgpu::BindGroupLayout,shader:wgpu::ShaderModule,draws:HashMap<PipelineKey,wgpu::RenderPipeline>,uniform:Buffer,
 pages:Vec<Page>,resident:HashMap<CacheKey,Resident>,frame:u64,generator:Option<dna::Generator>,previous_eye:Option<(DVec3,f32)>,
}
impl PlantRenderer{
 pub fn new(d:&wgpu::Device)->Result<Self>{
  let v=wgpu::ShaderStages::VERTEX;let f=wgpu::ShaderStages::FRAGMENT;
  let draw_layout=layout(d,"plant clouds",&[entry(0,v|f,buffer(wgpu::BufferBindingType::Uniform)),entry(1,v,storage(true)),entry(2,v,storage(true)),entry(3,v,storage(true))]);
  let shader=shader(d,"plant cloud points",include_str!("plant_cloud.wgsl").to_owned());
  Ok(Self{draw_layout,shader,draws:HashMap::new(),uniform:Buffer::new(d,"plant cloud view",std::mem::size_of::<Params>() as u64,wgpu::BufferUsages::UNIFORM|wgpu::BufferUsages::COPY_DST),pages:Vec::new(),resident:HashMap::new(),frame:0,generator:None,previous_eye:None})
 }
 /// Select a prefix from the progressive cloud, based on the projected surface
 /// area. There is no global point budget or triangle/coverage reconstruction.
 fn count(g:&PlantGeometry,p:&PlantPatch,view:&TerrainView,eye:DVec3,cluster:bool)->usize{
  let scale=Vec3::from_array(p.scale).abs();
  let radius=(g.extent*scale).length()*0.5+0.25;
  let rotation=glam::Quat::from_array(p.rotation);
  let center=(DVec3::from_array(p.anchor)-eye).as_vec3()+rotation*((g.min+g.extent*0.5)*Vec3::from_array(p.scale));
  let z=center.dot(Vec3::from_array(view.forward));
  if z+radius<=0.0{return 0;}
  let focal=(view.clip[0][0].abs()*view.size[0] as f32).max(view.clip[1][1].abs()*view.size[1] as f32)*0.5;
  // Conservative frustum rejection with a swept sphere.
  let x=center.dot(Vec3::from_array(view.right));let y=center.dot(Vec3::from_array(view.up));
  let ax=view.clip[0][0].abs();let ay=view.clip[1][1].abs();
  if ax*x.abs()>z+radius*(1.0+ax*ax).sqrt()+0.01||ay*y.abs()>z+radius*(1.0+ay*ay).sqrt()+0.01{return 0;}
  let depth = (z - radius * if cluster { 0.26 } else { 1.0 }).max(0.05);
  let density=(focal/depth).powi(2);
  let area=g.area*(scale.x*scale.y).max(scale.y*scale.z).max(scale.x*scale.z);
  // Extra samples counter projected holes for thin leaves; never splat >1 pixel.
  let wanted=((area*density*3.0).ceil() as usize).max(128);
  let base=g.point_count();
  if cluster||g.dna.is_none(){return wanted.min(base);}
  // Distance to the rotated, scaled local bounding box, not merely the root.
  let local=rotation.conjugate()*((eye-DVec3::from_array(p.anchor)).as_vec3());
  let a=g.min*Vec3::from_array(p.scale);let b=(g.min+g.extent)*Vec3::from_array(p.scale);
  let distance=(local-local.clamp(a.min(b),a.max(b))).length();
  // Random one-pixel samples need oversampling to fill holes. Increase
  // the existing 3 samples/pixel target toward 6 only in the close band.
  let extra=1.0+((12.0-distance)/9.0).clamp(0.0,1.0);
  near_count(base,((wanted as f32)*extra).ceil() as usize,distance)
 }
 pub fn prepare(&mut self,d:&wgpu::Device,q:&wgpu::Queue,encoder:&mut wgpu::CommandEncoder,key:PipelineKey,view:TerrainView,patches:&[PlantPatch],time:f32)->Result<PlantWork>{
  self.prepare_with_clusters(d,q,encoder,key,view,patches,time,None)
 }
 /// Prepare detail patches and optional ground clusters in the same point pass.
 pub fn prepare_with_clusters(&mut self,d:&wgpu::Device,q:&wgpu::Queue,encoder:&mut wgpu::CommandEncoder,key:PipelineKey,view:TerrainView,patches:&[PlantPatch],time:f32,clusters:Option<ClusterLod<'_>>)->Result<PlantWork>{
  let clock=Instant::now();
  for page in &mut self.pages{page.bind=None;page.vertices=0;}
  let ground = clusters.as_ref().map_or(&[][..], |lod| lod.patches);
  if (patches.is_empty() && ground.is_empty()) || view.size.contains(&0){return Ok(PlantWork::default());}
  let limits=d.limits();let limit=u64::from(limits.max_storage_buffer_binding_size).min(limits.max_buffer_size);
  self.frame=self.frame.wrapping_add(1);
  let eye=DVec3::from_array(view.eye);
  // Predict translation over a short horizon. A bounded omnidirectional
  // guard also warms models behind the camera before a rapid turn.
  let predicted=self.previous_eye.map_or(eye,|(prev,at)|{
   let dt=time-at;
   if !(0.001..=0.25).contains(&dt){return eye;}
   let delta=(eye-prev)*(0.35/f64::from(dt));
   eye+delta.clamp_length_max(12.0)
  });
  self.previous_eye=Some((eye,time));
  let page_bytes=(limit.min(PAGE_BYTES)/16)*16;
  if page_bytes<16{return Err("plant page size unsupported".into());}
  // Keep the entire currently streamed set protected, including off-screen
  // instances. A camera turn therefore cannot evict their models.
  let active:HashSet<CacheKey>=patches.iter().chain(ground).map(|p|(identity(&p.geometry),0)).collect();
  for id in &active{if let Some(r)=self.resident.get_mut(id){r.last_used=self.frame;}}
  let mut visible=Vec::new();
  let mut needed=HashMap::<CacheKey,(Arc<PlantGeometry>,f64,usize,bool)>::new();
  for (p,cluster) in patches.iter().map(|p|(p,false)).chain(ground.iter().map(|p|(p,true))){
   if p.coverage<=0.0||p.geometry.point_count()==0{continue;}
   let n=Self::count(&p.geometry,p,&view,eye,cluster);
   let id=identity(&p.geometry);
   let anchor=DVec3::from_array(p.anchor);
   let dist=eye.distance_squared(anchor);
   if n>0{
    visible.push((p,n,cluster));
    for (chunk,count) in ranges(p.geometry.point_count(),n){
     needed.entry((id,chunk)).and_modify(|v|{
      if !v.3{v.1=dist;v.2=count;v.3=true;}else{v.1=v.1.min(dist);v.2=v.2.max(count);}
     }).or_insert_with(||(Arc::clone(&p.geometry),dist,count,true));
    }
   }else if !cluster&&p.geometry.dna.is_some(){
    let distance=dist.min(predicted.distance_squared(anchor));
    if distance<=PREFETCH_RADIUS*PREFETCH_RADIUS{
     let focal=(view.clip[0][0].abs()*view.size[0] as f32).max(view.clip[1][1].abs()*view.size[1] as f32)*0.5;
     let scale=Vec3::from_array(p.scale).abs();
     let area=p.geometry.area*(scale.x*scale.y).max(scale.y*scale.z).max(scale.x*scale.z);
     let target=((area*focal*focal*3.0/distance.max(1.0) as f32).ceil() as usize).clamp(128,PREFETCH_MAX).min(p.geometry.point_count());
     needed.entry((id,0)).and_modify(|v|{if !v.3{v.1=v.1.min(distance);v.2=v.2.max(target);}})
      .or_insert_with(||(Arc::clone(&p.geometry),distance,target,false));
    }
   }
  }
  // Never reuse a range that another request in this frame could draw or write.
  let protected:HashSet<_>=needed.keys().copied().collect();
  for id in &protected{if let Some(r)=self.resident.get_mut(id){r.last_used=self.frame;}}
  let mut needed:Vec<_>=needed.into_iter().collect();
  needed.sort_unstable_by(|a,b|b.1.3.cmp(&a.1.3)
   .then(a.0.1.cmp(&b.0.1))
   .then_with(||a.1.1.total_cmp(&b.1.1)).then(a.0.cmp(&b.0)));
  let mut remaining=UPLOAD_BYTES;
  let mut uploaded=0u64;
  let mut generated_points=0usize;
  let mut pending=0usize;
  let mut speculative=PREFETCH_BYTES;
  let mut prefetched_points=0usize;
  let mut near_pending=0usize;
  for (id,(geometry,_,requested,visible_now)) in needed{
   if !visible_now&&speculative==0{continue;}
   let (first,capacity)=range_slot(geometry.point_count(),id.1);
   let first=u32::try_from(first)?;
   let n=u32::try_from(capacity)?;
   let target=if geometry.dna.is_some(){(requested as u32).max(128).next_power_of_two().min(n)}else{n};
   if u64::from(n)*16>page_bytes{
    if id.1!=0{near_pending+=1;continue;}
    return Err("single plant cloud exceeds stable GPU page size".into());
   }
   if !self.resident.contains_key(&id){
    if remaining==0{if id.1!=0{near_pending+=1;}else{pending+=1;}continue;}
    let mut slot=self.pages.iter_mut().enumerate().find_map(|(i,p)|p.free.take(n).map(|at|(i,at)));
    // Close-detail chunks are the first victims, then inactive base
    // models. For visible refinement only, off-screen streamed bases may
    // also yield space, but no current request may be evicted.
    if slot.is_none()&&(self.pages.len() as u64+1)*page_bytes>CACHE_TARGET{
     let mut victims:Vec<_>=self.resident.iter()
      .filter(|(k,_)|!protected.contains(*k)&&(!active.contains(*k)||(visible_now&&id.1!=0)))
      .map(|(&k,r)|(if k.1!=0{0}else if !active.contains(&k){1}else{2},r.last_used,k)).collect();
     victims.sort_unstable();
     for (_,_,victim) in victims{
      let old=self.resident.remove(&victim).expect("cache victim");
      self.pages[old.page].free.release(Span{start:old.offset,len:old.capacity});
      slot=self.pages[old.page].free.take(n).map(|at|(old.page,at));
      if slot.is_some(){break;}
     }
    }
    // Hard limit for the shared point-page pool, including legacy batches.
    if slot.is_none()&&(self.pages.len() as u64+1)*page_bytes>CACHE_TARGET{if id.1!=0{near_pending+=1;}else{pending+=1;}continue;}
    let (page,offset)=if let Some(slot)=slot{slot}else{
     let mut page=Page::new(d,page_bytes);
     let offset=page.free.take(n).expect("validated cloud size");
     let index=self.pages.len();self.pages.push(page);(index,offset)
    };
    self.resident.insert(id,Resident{geometry,page,offset,capacity:n,uploaded:0,last_used:self.frame});
   }
   let r=self.resident.get_mut(&id).expect("stable slot");
   let budget=if visible_now{remaining}else{remaining.min(speculative)};
   let count=target.saturating_sub(r.uploaded).min((budget/16) as u32);
   if count>0{
    if r.geometry.dna.is_some(){
     let generator=self.generator.get_or_insert_with(||dna::Generator::new(d));
     uploaded+=generator.encode(d,encoder,&self.pages[r.page].points.gpu,&r.geometry,r.offset+r.uploaded,first+r.uploaded,count);
     generated_points+=count as usize;
    }else{
     let start=r.uploaded as usize;let end=start+count as usize;
     q.write_buffer(&self.pages[r.page].points.gpu,u64::from(r.offset+r.uploaded)*16,bytemuck::cast_slice(&r.geometry.points[start..end]));
     uploaded+=u64::from(count)*16;
    }
    r.uploaded+=count;remaining-=u64::from(count)*16;
    if !visible_now{speculative-=u64::from(count)*16;prefetched_points+=count as usize;}
   }
   if r.uploaded<target{if id.1!=0{near_pending+=1;}else{pending+=1;}}
  }
  let mut tiles:Vec<Vec<TileDesc>>=(0..self.pages.len()).map(|_|Vec::new()).collect();
  let mut jobs:Vec<Vec<[u32;2]>>=(0..self.pages.len()).map(|_|Vec::new()).collect();
  let mut selected=0usize;let mut deferred=0usize;let mut cluster_points=0usize;let mut near_points=0usize;
  for (p,n,cluster) in visible{
   let g=&p.geometry;
   let model=identity(g);
   let mut drawn=0usize;
   // The base prefix remains visible even if refinement is still pending.
   // Each resident range contributes only initialized samples.
   for (chunk,requested) in ranges(g.point_count(),n){
    let Some(r)=self.resident.get(&(model,chunk)) else{continue;};
    let n=if g.dna.is_some(){requested.min(r.uploaded as usize)}else{requested};
    if n==0||(r.uploaded as usize)<n{continue;}
    let (page,offset)=(r.page,r.offset);
    let id=u32::try_from(tiles[page].len())?;let n32=u32::try_from(n)?;
    tiles[page].push(TileDesc{offset:(DVec3::from_array(p.anchor)-eye).as_vec3().extend(p.coverage).to_array(),rotation:p.rotation,
     scale:Vec3::from_array(p.scale).extend(p.phase).to_array(),lo:g.min.extend(0.0).to_array(),extent:g.extent.extend(0.0).to_array(),data:[offset,n32,u32::from(p.instance_wind),u32::from(cluster)]});
    for start in (0..n32).step_by(128){jobs[page].push([id,start]);}
    selected+=n;drawn+=n;
    if chunk!=0{near_points+=n;}
    if cluster{cluster_points+=n;}
   }
   if drawn==0{deferred+=1;}
  }
  let settings = clusters.map_or([time, 0.0, 0.0, 0.0], |lod| [time, lod.detail_blend[0], lod.detail_blend[1], lod.reach]);
  let params=Params{clip:view.clip,eye:eye.as_vec3().extend(view.radius).to_array(),right:Vec3::from_array(view.right).extend(0.0).to_array(),up:Vec3::from_array(view.up).extend(0.0).to_array(),forward:Vec3::from_array(view.forward).extend(0.0).to_array(),light:Vec3::from_array(view.sun).extend(view.exposure).to_array(),clearing:settings,extent:[view.size[0],view.size[1],0,0],tasks:[0,0,u32::from(view.debug),0]};
  q.write_buffer(&self.uniform.gpu,0,bytemuck::bytes_of(&params));
  for (i,page) in self.pages.iter_mut().enumerate(){
   if jobs[i].is_empty(){continue;}
   let tb=bytemuck::cast_slice::<TileDesc,u8>(&tiles[i]);let jb=bytemuck::cast_slice::<[u32;2],u8>(&jobs[i]);
   if (tb.len() as u64).max(jb.len() as u64)>limit{return Err("plant job table exceeds binding limit".into());}
   page.tiles.ensure(d,"plant instances",tb.len() as u64,usage());page.jobs.ensure(d,"plant point jobs",jb.len() as u64,usage());
   q.write_buffer(&page.tiles.gpu,0,tb);q.write_buffer(&page.jobs.gpu,0,jb);
   page.vertices=u32::try_from(jobs[i].len())?.checked_mul(128).ok_or("plant draw count overflow")?;
   page.bind=Some(bind(d,&self.draw_layout,&[(0,&self.uniform.gpu),(1,&page.points.gpu),(2,&page.tiles.gpu),(3,&page.jobs.gpu)]));
  }
  self.draws.entry(key).or_insert_with(||{
   let pl=pipeline_layout(d,&self.draw_layout);
   d.create_render_pipeline(&wgpu::RenderPipelineDescriptor{label:Some("Colibri plants PointList"),layout:Some(&pl),
    vertex:wgpu::VertexState{module:&self.shader,entry_point:Some("vs"),compilation_options:Default::default(),buffers:&[]},
    fragment:Some(wgpu::FragmentState{module:&self.shader,entry_point:Some("fs"),compilation_options:Default::default(),targets:&[Some(wgpu::ColorTargetState{format:key.color,blend:None,write_mask:wgpu::ColorWrites::ALL})]}),
    primitive:wgpu::PrimitiveState{topology:wgpu::PrimitiveTopology::PointList,..Default::default()},
    depth_stencil:Some(wgpu::DepthStencilState{format:key.depth,depth_write_enabled:Some(true),depth_compare:Some(wgpu::CompareFunction::GreaterEqual),stencil:Default::default(),bias:Default::default()}),
    multisample:wgpu::MultisampleState{count:key.samples,..Default::default()},multiview_mask:None,cache:None})
  });

  Ok(PlantWork{patches:patches.len()+ground.len(),cells:selected,upload_bytes:uploaded,cpu_ms:clock.elapsed().as_secs_f64()*1000.0,resident_models:self.resident.keys().filter(|k|k.1==0).count(),pending_models:pending,deferred_instances:deferred,cache_bytes:self.pages.len() as u64*page_bytes,cluster_points,generated_points,prefetched_points,near_points,near_pending,near_cache_bytes:self.resident.iter().filter(|(k,_)|k.1!=0).map(|(_,r)|u64::from(r.capacity)*16).sum()})
 }
 pub fn draw(&self,pass:&mut wgpu::RenderPass<'_>,key:PipelineKey){
  if let Some(pipeline)=self.draws.get(&key){
   pass.set_pipeline(pipeline);
   for page in &self.pages{if let Some(bind)=&page.bind{pass.set_bind_group(0,bind,&[]);pass.draw(0..page.vertices,0..1);}}
  }
 }
}
#[cfg(test)] mod tests{
 use super::*;
 #[test]fn close_density_and_ranges_are_bounded(){
  let base=262144;
  assert_eq!(near_count(base,usize::MAX,12.0),base);
  assert_eq!(near_count(base,usize::MAX,6.0),base*4);
  assert_eq!(near_count(base,usize::MAX,3.0),base*8);
  assert_eq!(near_count(base,usize::MAX,1.0),base*16);
  assert_eq!(near_count(base,100,0.0),100);
  assert_eq!(near_capacity(base),4_194_304);
  assert!((0..120).all(|i|near_factor(i as f32/10.0)>=near_factor((i+1) as f32/10.0)));
  for base in [512,12345,65536,262144]{
   for count in [128,base,base+1,near_capacity(base)]{
    let mut end=0;
    for (chunk,n) in ranges(base,count){
     let (first,capacity)=range_slot(base,chunk);
     assert_eq!(first,end);assert!(n<=capacity);end+=n;
    }
    assert_eq!(end,count);
   }
  }
 }
 #[test]fn stable_slots_and_reuse(){let mut f=FreeList::new(100);assert_eq!(f.take(20),Some(0));assert_eq!(f.take(30),Some(20));assert_eq!(f.take(10),Some(50));f.release(Span{start:20,len:30});assert_eq!(f.take(25),Some(20));f.release(Span{start:0,len:20});f.release(Span{start:20,len:25});f.release(Span{start:50,len:10});assert_eq!(f.spans,vec![Span{start:0,len:100}]);assert_eq!(f.take(100),Some(0));assert_eq!(f.take(1),None);}
 #[test]fn bake_deterministic_and_bounded(){
  let v=|p|SourceVertex{position:p,normal:[0.0,0.0,1.0],color:[0.3,0.5,0.1,1.0],wind:[0.0;2]};
  let src=[v([0.0,0.0,0.0]),v([1.0,0.0,0.0]),v([0.0,1.0,0.0])];
  let a=bake(&src,&[0,1,2],0.01,4096);let b=bake(&src,&[0,1,2],0.01,4096);
  assert_eq!(a.points.len(),4096);assert_eq!(a.points.iter().map(|p|p.0).collect::<Vec<_>>(),b.points.iter().map(|p|p.0).collect::<Vec<_>>());
  for p in a.points{assert!((p.0[0]&65535)+(p.0[0]>>16)<=65536);}
  assert_eq!(std::mem::size_of::<PlantPoint>(),16);assert_eq!(std::mem::size_of::<TileDesc>(),96);assert_eq!(std::mem::size_of::<Params>(),192);
 }
}
