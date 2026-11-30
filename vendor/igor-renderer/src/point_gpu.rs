//! Shared camera-space compute point forest on the host's wgpu device.
use crate::{Camera, Models, Region, PipelineKey, Stats, packed_cache, env};
use glam::{Vec3,Mat3,Quat,DVec3,DQuat};
use crate::directional_index::{self,DirectionalIndex,RangeSet,MIN_INDEX_BLOCKS};
use crate::point_budget::{self,Request};
use bytemuck::{Pod,Zeroable};
use bevy_tasks::ComputeTaskPool;
use std::{collections::{BTreeMap,HashMap},mem::size_of};
use wgpu::util::DeviceExt;
type Error=Box<dyn std::error::Error>;
const SHADOW_RES:u32=1024;
const SHADOW_BYTES:u64=2*1024*1024*4;
const SPACING_BYTES:u64=65536*4;
type TreeKey=[i64;4];
// Do not use the frame-local sorted owner ID as a random seed.
fn tree_seed(key:TreeKey)->u32{
 let mut h=0x811c9dc5u32;
 for v in key{
  for b in v.to_le_bytes(){h=(h^u32::from(b)).wrapping_mul(0x01000193);}
 }
 h
}


// Use the host's existing compute workers. Ordered results preserve instance IDs.
fn planner_workers()->usize{
 ComputeTaskPool::try_get().map_or(1,|p|p.thread_num().max(1))
}
fn parallel_chunks<T:Sync,R:Send+'static>(
 items:&[T],min_chunk:usize,f:impl Fn(usize,&[T])->R+Sync
)->Vec<R>{
 if items.is_empty(){return Vec::new();}
 let Some(pool)=ComputeTaskPool::try_get() else{return vec![f(0,items)];};
 let workers=pool.thread_num().max(1);
 if workers<=1||items.len()<=min_chunk{return vec![f(0,items)];}
 let chunk=items.len().div_ceil(workers.saturating_mul(2)).max(min_chunk);
 let f=&f;
 let mut results=pool.scope(|scope|{
  for (i,part) in items.chunks(chunk).enumerate(){
   scope.spawn(async move{(i,f(i*chunk,part))});
  }
 });
 results.sort_unstable_by_key(|(i,_)|*i);
 results.into_iter().map(|(_,result)|result).collect()
}
#[cfg(test)]
mod planner_tests{
 use super::*;
 #[test]
 fn scoped_chunks_preserve_input_order_and_offsets(){
  ComputeTaskPool::get_or_init(||bevy_tasks::TaskPoolBuilder::new().num_threads(4).build());
  let values:Vec<_>=(0..4097usize).collect();
  let chunks=parallel_chunks(&values,128,|offset,part|{
   assert_eq!(offset,part[0]);part.iter().map(|v|v*3).collect::<Vec<_>>()
  });
  assert_eq!(chunks.into_iter().flatten().collect::<Vec<_>>(),values.iter().map(|v|v*3).collect::<Vec<_>>());
 }
}


#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Params{
 origin:[f32;4],forward:[f32;4],right:[f32;4],up:[f32;4],screen:[f32;4],flags:[u32;4],wind:[f32;4],
 sun:[f32;4],shadow0:[f32;4],shadow1:[f32;4],lighting:[f32;4],atmosphere:[f32;4],clip:[[f32;4];4],
}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Job{
 origin_scale:[f32;4],lo:[f32;3],first:u32,hi:[f32;3],n:u32,turn:u32,stride:u32,band:u32,pad:u32,wind:[f32;4],rotation:[f32;4],range_starts:[u32;4],range_ends:[u32;4],
}
struct Page{points:wgpu::Buffer,blocks:wgpu::Buffer,n:u32,model:usize,index:Option<DirectionalIndex>}
struct Template{levels:Vec<Vec<usize>>,counts:Vec<usize>,spacing:f32}
struct Batch{page:usize,band:u32,start:u32,len:u32,width:u32,seed:bool}
struct Candidate{key:TreeKey,model:usize,translation:Vec3,rotation:Quat,scale:f32,lo:Vec3,hi:Vec3,near:f32,motion:[f32;4],visible:bool}
/// One resident chunk with its stable planetary frame and view.
pub struct PointRegion<'a>{
    pub region:&'a Region,
    pub camera:Camera,
    pub anchor:[f64;3],
    pub rotation:[f64;4],
}
fn upload(d:&wgpu::Device,label:&str,data:&[u8])->wgpu::Buffer{
 d.create_buffer_init(&wgpu::util::BufferInitDescriptor{label:Some(label),contents:data,usage:wgpu::BufferUsages::STORAGE})
}
fn buf(d:&wgpu::Device,label:&str,size:u64,usage:wgpu::BufferUsages)->wgpu::Buffer{
 d.create_buffer(&wgpu::BufferDescriptor{label:Some(label),size,usage,mapped_at_creation:false})
}
fn buffer_binding(ty:wgpu::BufferBindingType,dynamic:bool,min:u64)->wgpu::BindingType{
 wgpu::BindingType::Buffer{ty,has_dynamic_offset:dynamic,min_binding_size:wgpu::BufferSize::new(min)}
}
fn entry(binding:u32,visibility:wgpu::ShaderStages,ty:wgpu::BindingType)->wgpu::BindGroupLayoutEntry{
 wgpu::BindGroupLayoutEntry{binding,visibility,ty,count:None}
}
fn storage_texture(format:wgpu::TextureFormat)->wgpu::BindingType{
 wgpu::BindingType::StorageTexture{access:wgpu::StorageTextureAccess::WriteOnly,format,view_dimension:wgpu::TextureViewDimension::D2}
}
fn texture_binding()->wgpu::BindingType{
 wgpu::BindingType::Texture{sample_type:wgpu::TextureSampleType::Float{filterable:false},view_dimension:wgpu::TextureViewDimension::D2,multisampled:false}
}
fn tex(d:&wgpu::Device,w:u32,h:u32,format:wgpu::TextureFormat)->wgpu::TextureView{
 d.create_texture(&wgpu::TextureDescriptor{label:Some("Igor point resolve"),size:wgpu::Extent3d{width:w,height:h,depth_or_array_layers:1},mip_level_count:1,sample_count:1,dimension:wgpu::TextureDimension::D2,format,usage:wgpu::TextureUsages::STORAGE_BINDING|wgpu::TextureUsages::TEXTURE_BINDING,view_formats:&[]}).create_view(&Default::default())
}
fn pixel_bytes(w:u32,h:u32,r:u32)->u64{
 let w=u64::from(w+2*r);let h=u64::from(h+2*r);
 w*h*8+16+4*(w.div_ceil(4)*h.div_ceil(4)+w.div_ceil(16)*h.div_ceil(16))+SPACING_BYTES
}
struct Targets{width:u32,height:u32,radius:u32,job_capacity:u64,uniform_capacity:u64,jobs:wgpu::Buffer,uniform:wgpu::Buffer,pixels:wgpu::Buffer,binds:Vec<wgpu::BindGroup>,present:wgpu::BindGroup}
/// CPU-side submission counters; GPU culling can reject more blocks.
#[derive(Clone,Copy,Debug,Default)]
pub struct PointWork {
 pub baseline:u64,pub kept:u64,pub shadow_baseline:u64,pub shadow_kept:u64,
 pub scheduled:u64,pub seed_blocks:u64,pub selected:u64,pub dispatches:usize,
 pub lods:[usize;32],pub plan_ms:f32,pub index_mode:u32,
 pub workers:usize,pub cull_ms:f32,pub index_ms:f32,pub merge_ms:f32,
 pub requested:u64,pub minimum:u64,pub sample_budget:u64,pub degraded:usize,pub omitted:usize,pub shadow_samples:u64,
 pub lod_changes:usize,pub lod_held:usize,pub max_radius:u32,pub masked_splats:bool,pub reconstruct_surface:bool,
}
/// Packed point renderer using a single shared visibility buffer across streamed chunks.
pub struct PointRenderer{
 pages:Vec<Page>,templates:Vec<Template>,palettes:Vec<wgpu::Buffer>,sun_depth:wgpu::Buffer,
 materials:wgpu::Buffer,atlas:wgpu::TextureView,atlas_sampler:wgpu::Sampler,alpha_masks:wgpu::Buffer,procedural:bool,submitted:[usize;128],
 layout:wgpu::BindGroupLayout,composite_layout:wgpu::BindGroupLayout,composite_pl:wgpu::PipelineLayout,composite_shader:wgpu::ShaderModule,
 pipelines:HashMap<PipelineKey,wgpu::RenderPipeline>,compute:Vec<wgpu::ComputePipeline>,
 targets:Option<Targets>,stride:u64,static_bytes:u64,budget:u64,radius:u32,
 dirs:Vec<Vec3>,index_mode:u32,adaptive:bool,work:PointWork,
 receiver:crate::shadow_receiver::Receiver,
 base_radius:u32,lod_history:HashMap<TreeKey,point_budget::History>,frame_number:u64,
}
fn native_view()->bool{env("IGOR_NATIVE_VIEW",1u32)!=0&&env("IGOR_POINT_FOREST",1u32)!=0}
const COMPOSITE:&str=r#"
struct Params { origin:vec4<f32>,forward:vec4<f32>,right:vec4<f32>,up:vec4<f32>,screen:vec4<f32>,flags:vec4<u32>,wind:vec4<f32>,sun:vec4<f32>,shadow0:vec4<f32>,shadow1:vec4<f32>,lighting:vec4<f32>,atmosphere:vec4<f32>,clip:mat4x4<f32> }
@group(0) @binding(0) var rgb:texture_2d<f32>;
@group(0) @binding(1) var depth:texture_2d<f32>;
@group(0) @binding(2) var<uniform> p:Params;
struct VertexOut { @builtin(position) position:vec4<f32>, @location(0) uv:vec2<f32> }
@vertex fn vs(@builtin(vertex_index) i:u32)->VertexOut{
 let xy=vec2<f32>(select(-1.0,3.0,i==1u),select(-1.0,3.0,i==2u));
 return VertexOut(vec4<f32>(xy,0.0,1.0),xy*vec2<f32>(0.5,-0.5)+0.5);
}
struct FragmentOut { @location(0) color:vec4<f32>, @builtin(frag_depth) depth:f32 }
fn native_sky(ray:vec3<f32>)->vec3<f32>{
 let h=clamp(ray.y,0.0,1.0);let s=max(dot(ray,p.sun.xyz),0.0);
 let sky=mix(vec3<f32>(0.78,0.83,0.86),vec3<f32>(0.23,0.48,0.77),sqrt(h));
 let glow=pow(s,24.0)*0.13;let disc=smoothstep(0.99986,0.99995,s)*0.65;
 return clamp(sky+vec3<f32>(1.0,0.77,0.43)*(glow+disc),vec3<f32>(0.0),vec3<f32>(1.0));
}
fn to_linear(c:vec3<f32>)->vec3<f32>{
 return select(c/12.92,pow((c+0.055)/1.055,vec3<f32>(2.4)),c>vec3<f32>(0.04045));
}
// The temporary reference ground is a sphere tangent to the nearest
// streamed forest region, not the actual heightfield. Use an analytic
// intersection in local coordinates; no ground mesh is submitted.
fn native_scene(uv:vec2<f32>,tree:vec4<f32>,tree_z:f32)->FragmentOut{
 let xy=(uv-0.5)*p.screen.xy/p.screen.z;
 let ray=normalize(p.forward.xyz+p.right.xyz*xy.x-p.up.xyz*xy.y);
 let sky=native_sky(ray);
 var color=sky;var depth=0.00000001;var distance=0.0;
 let radius=p.wind.z;let o=p.origin.xyz;
 let b=dot(o,ray)+radius*ray.y;
 let c=dot(o,o)+2.0*radius*o.y;
 let disc=b*b-c;
 if disc>=0.0{
  let root=sqrt(disc);
  // Stable near root when looking at the surface from above.
  var t=-b-root;
  if -b+root>0.00001{t=c/(-b+root);}
  if t>0.05{
   let world=o+ray*t;
   let clip=p.clip*vec4<f32>(world,1.0);
   if clip.w>0.0{
    depth=clamp(clip.z/clip.w,0.00000001,1.0);
    let a=sin(world.x*0.47+sin(world.z*0.29))*sin(world.z*0.43+world.x*0.09);
    let base=mix(vec3<f32>(0.27,0.34,0.16),vec3<f32>(0.39,0.43,0.23),0.5+0.25*a);
    let n=normalize(world+vec3<f32>(0.0,radius,0.0));
    let light=0.55+0.45*max(dot(n,p.sun.xyz),0.0);
    color=base*light;distance=t;
   }
  }
 }
 if tree.a>=0.5&&tree_z>depth{
  color=tree.rgb;depth=tree_z;
  // Reverse-Z infinite perspective: recover the forward distance from
  // the near coefficient of the host projection using its camera ray.
  let clip=p.clip*vec4<f32>(o+ray,1.0);
  let clip0=p.clip*vec4<f32>(o,1.0);
  let dz=clip.z-clip0.z;let dw=clip.w-clip0.w;
  distance=clamp((clip0.z-tree_z*clip0.w)/max(tree_z*dw-dz,0.00000001),0.0,4000.0);
 }
 if distance>0.0{
  let haze=native_sky(vec3<f32>(ray.x,max(ray.y,0.0),ray.z));
  color=mix(color,haze,1.0-exp(-p.wind.w*min(distance,4000.0)));
 }
 return FragmentOut(vec4<f32>(to_linear(color),1.0),depth);
}
@fragment fn fs(input:VertexOut)->FragmentOut{
 let size=textureDimensions(rgb);
 let q=vec2<i32>(clamp(input.uv*vec2<f32>(size),vec2<f32>(0.0),vec2<f32>(size-1u)));
 let c=textureLoad(rgb,q,0);
 let z=textureLoad(depth,q,0).x;
 if p.wind.z>0.0{return native_scene(input.uv,c,z);}
 if c.a<0.5||z<=0.0{discard;}
 let linear=select(c.rgb/12.92,pow((c.rgb+0.055)/1.055,vec3<f32>(2.4)),c.rgb>vec3<f32>(0.04045));
 return FragmentOut(vec4<f32>(linear*p.atmosphere.x,1.0),z);
}
"#;
impl PointRenderer{
 pub fn new(d:&wgpu::Device,q:&wgpu::Queue,models:&Models)->Result<Self,Error>{
  let limits=d.limits();
  if limits.max_storage_buffers_per_shader_stage<8||limits.max_storage_textures_per_shader_stage<2||limits.max_compute_invocations_per_workgroup<128||limits.max_compute_workgroup_size_x<128||limits.max_compute_workgroups_per_dimension<packed_cache::MAX_BLOCKS as u32||(limits.max_storage_buffer_binding_size as u64)<(packed_cache::MAX_POINTS as u64*4).max(SHADOW_BYTES){return Err("device limits too small for packed point forest".into());}
  if models.point_sources.len()>128||!models.point_enabled(){return Err("packed model collection unavailable or exceeds owner encoding".into());}
  let budget=env("IGOR_GPU_BUDGET_MIB",4096u64).saturating_mul(1048576);
  // Preflight serialized or transient page bytes, not a uniform per-model density.
  let model_bytes=models.point_sources.iter().try_fold(0u64,|total,source|source.bytes().map(|n|total.saturating_add(n)))?;
  if model_bytes.saturating_add(SHADOW_BYTES)>budget{return Err("packed models exceed GPU budget; lower IGOR_DENSE_POINTS or IGOR_LIBRARY_DENSE_POINTS".into());}
  let procedural=models.point_procedural;
  let binding=u64::from(limits.max_storage_buffer_binding_size).min(limits.max_buffer_size);
  let material_words=if procedural{bytemuck::cast_slice(&models.geometry.materials)}else{&[0u8;64]};
  let masks=if procedural{models.geometry.procedural_alpha_masks(env("IGOR_ALPHA_MASK_RES",512u32))}else{vec![u32::MAX;2]};
  let atlas_bytes=if procedural{models.geometry.texture_bytes()}else{4};
  let resource_bytes=material_words.len() as u64+masks.len() as u64*4+atlas_bytes;
  let extent=models.geometry.texture_extent();
  if (procedural&&(extent.width>limits.max_texture_dimension_2d||extent.height>limits.max_texture_dimension_2d||extent.depth_or_array_layers>limits.max_texture_array_layers))
    ||material_words.len() as u64>binding||masks.len() as u64*4>binding
    ||model_bytes.saturating_add(SHADOW_BYTES).saturating_add(resource_bytes)>budget {
   return Err("Igor material, alpha mask, atlas or recipe budget exceeded".into());
  }
  let materials=upload(d,"Igor source materials",material_words);
  let alpha_masks=upload(d,"Igor packed alpha masks",bytemuck::cast_slice(&masks));
  let atlas=if procedural{let [base,_]=models.geometry.upload_textures(d,q);base}else{
   let t=d.create_texture(&wgpu::TextureDescriptor{label:Some("Igor dummy atlas"),size:wgpu::Extent3d{width:1,height:1,depth_or_array_layers:1},mip_level_count:1,sample_count:1,dimension:wgpu::TextureDimension::D2,format:wgpu::TextureFormat::Rgba8UnormSrgb,usage:wgpu::TextureUsages::TEXTURE_BINDING,view_formats:&[]});
   t.create_view(&wgpu::TextureViewDescriptor{dimension:Some(wgpu::TextureViewDimension::D2Array),..Default::default()})
  };
  let atlas_sampler=d.create_sampler(&wgpu::SamplerDescriptor{mag_filter:wgpu::FilterMode::Linear,min_filter:wgpu::FilterMode::Linear,..Default::default()});
  let index_mode=env("IGOR_SUPERSORTED_BLOCKS",4u32).min(4);
  let dirs=if index_mode==0{Vec::new()}else{directional_index::directions()};
  let mut index_bytes=0usize;
  let mut pages=Vec::new();let mut templates=Vec::new();let mut colors=Vec::<u32>::new();let mut palettes=Vec::new();
  let mut static_bytes=SHADOW_BYTES+resource_bytes+if procedural{0}else{models.point_sources.len() as u64*1024};
  for (id,source) in models.point_sources.iter().enumerate(){
   let mut levels=Vec::<Vec<usize>>::new();
   if procedural{
    let words=source.recipes();let bytes=words.len() as u64*4;
    if words.len()<=256||bytes>binding||static_bytes+bytes>budget{return Err("PROC4 per-model shared descriptors exceed GPU binding or budget".into());}
    palettes.push(upload(d,"Igor PROC4 shared recipes and palette",bytemuck::cast_slice(words)));
    static_bytes+=bytes;
   }
   let (spacing,counts)=source.upload(|level,pts,blocks,pal|{
    let bytes=pts.len() as u64*4+blocks.len() as u64*32;
    if static_bytes+bytes>budget||pts.len() as u64*4>binding||blocks.len() as u64*32>binding{return Err("point pages exceed device binding or budget".into());}
    if !procedural&&colors.len()==id*256{colors.extend_from_slice(pal);}
    while levels.len()<=level{levels.push(Vec::new());}
    levels[level].push(pages.len());
    let index=if !dirs.is_empty()&&blocks.len()>=MIN_INDEX_BLOCKS{Some(DirectionalIndex::build_fine(blocks,&dirs))}else{None};
    index_bytes+=index.as_ref().map_or(0,DirectionalIndex::bytes);
    if blocks.len()>limits.max_compute_workgroups_per_dimension as usize{return Err("PROC4 page exceeds dispatch dimension".into());}
    pages.push(Page{points:upload(d,"Igor XYZ8 palette8",bytemuck::cast_slice(pts)),blocks:upload(d,"Igor point blocks",bytemuck::cast_slice(blocks)),n:blocks.len() as u32,model:id,index});
    static_bytes+=bytes;Ok(())
   })?;
   templates.push(Template{levels,counts,spacing});
  }
  eprintln!("Igor forest PROC{}: {} models, {} pages, {:.1} MiB static",if procedural{4}else{0},templates.len(),pages.len(),static_bytes as f64/1048576.0);
  eprintln!("Igor IDX{index_mode}: {:.1} MiB CPU lookup tables",index_bytes as f64/1048576.0);
  if !procedural{palettes.push(upload(d,"Igor point palettes",bytemuck::cast_slice(&colors)));}
  let sun_depth=buf(d,"Igor point sun maps",SHADOW_BYTES,wgpu::BufferUsages::STORAGE);
  let c=wgpu::ShaderStages::COMPUTE;
  let storage=|read_only|buffer_binding(wgpu::BufferBindingType::Storage{read_only},false,0);
  let layout=d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor{label:Some("Igor point compute"),entries:&[
   entry(0,c,buffer_binding(wgpu::BufferBindingType::Uniform,true,size_of::<Params>() as u64)),
   entry(1,c,storage(true)),entry(2,c,storage(true)),entry(3,c,storage(true)),entry(4,c,storage(false)),
   entry(5,c,storage_texture(wgpu::TextureFormat::Rgba8Unorm)),entry(6,c,storage(true)),entry(7,c,storage(false)),entry(8,c,storage_texture(wgpu::TextureFormat::R32Float)),
   entry(9,c,storage(true)),entry(10,c,wgpu::BindingType::Texture{sample_type:wgpu::TextureSampleType::Float{filterable:true},view_dimension:wgpu::TextureViewDimension::D2Array,multisampled:false}),entry(11,c,wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),entry(12,c,storage(true)),
  ]});
  let pl=d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor{label:Some("Igor point compute layout"),bind_group_layouts:&[Some(&layout)],immediate_size:0});
  let shader=d.create_shader_module(wgpu::ShaderModuleDescriptor{label:Some("Igor packed point shader"),source:wgpu::ShaderSource::Wgsl(include_str!("point_forest.wgsl").into())});
  let compute=["clear","depth","depth1","depth2","depth3","owner","hiz_fine","hiz_coarse","resolve","resolve_smooth","shadow_clear","shadow_paint"].into_iter().map(|name|d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor{label:Some(name),layout:Some(&pl),module:&shader,entry_point:Some(name),compilation_options:Default::default(),cache:None})).collect();
  let f=wgpu::ShaderStages::FRAGMENT;
  let composite_layout=d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor{label:Some("Igor point composite"),entries:&[entry(0,f,texture_binding()),entry(1,f,texture_binding()),entry(2,f,buffer_binding(wgpu::BufferBindingType::Uniform,false,size_of::<Params>() as u64))]});
  let composite_pl=d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor{label:None,bind_group_layouts:&[Some(&composite_layout)],immediate_size:0});
  let composite_shader=d.create_shader_module(wgpu::ShaderModuleDescriptor{label:Some("Igor point depth composite"),source:wgpu::ShaderSource::Wgsl(COMPOSITE.into())});
  let stride=(size_of::<Params>() as u64).div_ceil(u64::from(limits.min_uniform_buffer_offset_alignment).max(1))*u64::from(limits.min_uniform_buffer_offset_alignment).max(1);
  let base_radius=env("IGOR_SPLAT_RADIUS",if native_view(){2u32}else{1u32}).min(12);
  let radius=env("IGOR_ADAPTIVE_SPLAT_MAX",if native_view(){base_radius}else{3u32}).clamp(base_radius,12);
  Ok(Self{pages,templates,palettes,sun_depth,materials,atlas,atlas_sampler,alpha_masks,procedural,submitted:[0;128],dirs,index_mode,adaptive:false,work:PointWork::default(),receiver:crate::shadow_receiver::Receiver::new(d),layout,composite_layout,composite_pl,composite_shader,pipelines:HashMap::new(),compute,targets:None,stride,static_bytes,budget,radius,base_radius,lod_history:HashMap::new(),frame_number:0})
 }
 fn ensure_targets(&mut self,d:&wgpu::Device,w:u32,h:u32,jobs:u64,uniforms:u64)->Result<(),Error>{
  let r=self.radius;
  if self.targets.as_ref().is_some_and(|t|t.width==w&&t.height==h&&t.radius==r&&t.job_capacity>=jobs&&t.uniform_capacity>=uniforms){return Ok(());}
  let jb=jobs.max(size_of::<Job>() as u64).next_power_of_two();let ub=uniforms.max(self.stride).next_power_of_two();
  let pb=pixel_bytes(w,h,r);
  if pb.max(jb)>d.limits().max_storage_buffer_binding_size as u64||ub>d.limits().max_buffer_size||self.static_bytes+jb+ub+pb+u64::from(w)*u64::from(h)*8>self.budget{return Err("point frame buffers exceed device or GPU budget".into());}
  let jobs=buf(d,"Igor frame point jobs",jb,wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_DST);
  let uniform=buf(d,"Igor point parameters",ub,wgpu::BufferUsages::UNIFORM|wgpu::BufferUsages::COPY_DST);
  let pixels=buf(d,"Igor point depth owner Hi-Z spacing",pb,wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_DST);
  let image=tex(d,w,h,wgpu::TextureFormat::Rgba8Unorm);
  let depth=tex(d,w,h,wgpu::TextureFormat::R32Float);
  let uniform_binding=||wgpu::BindingResource::Buffer(wgpu::BufferBinding{buffer:&uniform,offset:0,size:wgpu::BufferSize::new(size_of::<Params>() as u64)});
  let binds=self.pages.iter().map(|page|d.create_bind_group(&wgpu::BindGroupDescriptor{label:None,layout:&self.layout,entries:&[
   wgpu::BindGroupEntry{binding:0,resource:uniform_binding()},
   wgpu::BindGroupEntry{binding:1,resource:page.points.as_entire_binding()},
   wgpu::BindGroupEntry{binding:2,resource:page.blocks.as_entire_binding()},
   wgpu::BindGroupEntry{binding:3,resource:self.palettes[if self.procedural{page.model}else{0}].as_entire_binding()},
   wgpu::BindGroupEntry{binding:4,resource:pixels.as_entire_binding()},
   wgpu::BindGroupEntry{binding:5,resource:wgpu::BindingResource::TextureView(&image)},
   wgpu::BindGroupEntry{binding:6,resource:jobs.as_entire_binding()},
   wgpu::BindGroupEntry{binding:7,resource:self.sun_depth.as_entire_binding()},
   wgpu::BindGroupEntry{binding:8,resource:wgpu::BindingResource::TextureView(&depth)},
   wgpu::BindGroupEntry{binding:9,resource:self.materials.as_entire_binding()},
   wgpu::BindGroupEntry{binding:10,resource:wgpu::BindingResource::TextureView(&self.atlas)},
   wgpu::BindGroupEntry{binding:11,resource:wgpu::BindingResource::Sampler(&self.atlas_sampler)},
   wgpu::BindGroupEntry{binding:12,resource:self.alpha_masks.as_entire_binding()},
  ]})).collect();
  let present=d.create_bind_group(&wgpu::BindGroupDescriptor{label:None,layout:&self.composite_layout,entries:&[
   wgpu::BindGroupEntry{binding:0,resource:wgpu::BindingResource::TextureView(&image)},
   wgpu::BindGroupEntry{binding:1,resource:wgpu::BindingResource::TextureView(&depth)},
   wgpu::BindGroupEntry{binding:2,resource:uniform_binding()},
  ]});
  self.targets=Some(Targets{width:w,height:h,radius:r,job_capacity:jb,uniform_capacity:ub,jobs,uniform,pixels,binds,present});
  Ok(())
 }
 fn pipeline(&mut self,d:&wgpu::Device,key:PipelineKey){
  self.pipelines.entry(key).or_insert_with(||d.create_render_pipeline(&wgpu::RenderPipelineDescriptor{
   label:Some("Igor depth-correct point composite"),layout:Some(&self.composite_pl),
   vertex:wgpu::VertexState{module:&self.composite_shader,entry_point:Some("vs"),compilation_options:Default::default(),buffers:&[]},
   fragment:Some(wgpu::FragmentState{module:&self.composite_shader,entry_point:Some("fs"),compilation_options:Default::default(),targets:&[Some(wgpu::ColorTargetState{format:key.color,blend:None,write_mask:wgpu::ColorWrites::ALL})]}),
   primitive:Default::default(),
   depth_stencil:Some(wgpu::DepthStencilState{format:key.depth,depth_write_enabled:Some(true),depth_compare:Some(wgpu::CompareFunction::Greater),stencil:Default::default(),bias:Default::default()}),
   multisample:wgpu::MultisampleState{count:key.samples,..Default::default()},multiview_mask:None,cache:None,
  }));
 }
 /// Prepare and encode all point visibility, shadow and resolve work before the host render pass.
 pub fn prepare(&mut self,d:&wgpu::Device,q:&wgpu::Queue,encoder:&mut wgpu::CommandEncoder,key:PipelineKey,regions:&[PointRegion<'_>],time:f32,mut profile:impl FnMut(&mut wgpu::CommandEncoder,&'static str,&mut dyn FnMut(&mut wgpu::CommandEncoder)))->Result<Stats,Error>{
  let plan_start=std::time::Instant::now();
  self.work=PointWork{index_mode:self.index_mode,..Default::default()};
  self.submitted.fill(0);
  self.receiver.disable();
  let Some(first)=regions.first() else{return Ok(Stats::default());};
  let cam=first.camera;let w=cam.width;let h=cam.height;
  let focal=h as f32*0.5/cam.tan_half_fov[1];
  let wind_on=env("IGOR_WIND",1u32)!=0;
  let wind_strength=env("IGOR_WIND_STRENGTH",0.18f32).clamp(0.0,1.0);
  let gust_strength=env("IGOR_WIND_GUST",0.65f32).clamp(0.0,2.0);
  let flutter=env("IGOR_WIND_LEAF",0.035f32).clamp(0.0,0.25);
  let wind_margin=if wind_on{wind_strength*(1.0+gust_strength)*1.35+flutter+0.002}else{0.0};
  let wind_dir=Vec3::new(0.9,0.0,0.35).normalize();
  let sun=cam.sun_direction.normalize_or(Vec3::Y);
  let lighting=env("IGOR_LIGHTING",1u32)!=0;
  let shadow_on=lighting&&env("IGOR_SHADOWS",1u32)!=0&&sun.y>0.03&&sun.y.abs()<0.99999;
  let ao=env("IGOR_AO",1u32)!=0;
  let spans=[96.0f32,384.0];
  let sun_r=Vec3::Y.cross(sun).normalize_or(Vec3::X);let sun_u=sun.cross(sun_r);
  let shadow_center=cam.origin+cam.forward*24.0;
  let centers=spans.map(|span|{let texel=span/SHADOW_RES as f32;shadow_center+sun_r*((shadow_center.dot(sun_r)/texel).round()*texel-shadow_center.dot(sun_r))+sun_u*((shadow_center.dot(sun_u)/texel).round()*texel-shadow_center.dot(sun_u))});
  let ref_basis=Mat3::from_cols(cam.right,cam.up,cam.forward);
  let cull_start=std::time::Instant::now();
  let sx=cam.tan_half_fov[0]+(self.radius+2) as f32/focal;
  let sy=cam.tan_half_fov[1]+(self.radius+2) as f32/focal;
  let planes=[cam.right+cam.forward*sx,-cam.right+cam.forward*sx,cam.up+cam.forward*sy,-cam.up+cam.forward*sy];
  // Split large regions as well as small ones; keep conservative bounds.
  let mut chunks=Vec::new();
  for (region_id,source) in regions.iter().enumerate(){
   for start in (0..source.region.placed.len()).step_by(256){
    chunks.push((region_id,start,(start+256).min(source.region.placed.len())));
   }
  }
  let mut candidates:Vec<Candidate>=parallel_chunks(&chunks,1,|_,chunks|{
   let mut candidates=Vec::new();
   for &(region_id,start,end) in chunks{
   let source=&regions[region_id];
   let sc=source.camera;
   let basis=Mat3::from_cols(sc.right,sc.up,sc.forward);
   let rot=ref_basis*basis.transpose();
   let quat=Quat::from_mat3(&rot).normalize();
   let trans=cam.origin-rot*sc.origin;
   let world_rot=DQuat::from_array(source.rotation);
   let world_anchor=DVec3::from_array(source.anchor);
   let region_center=rot*((source.region.bounds.lo+source.region.bounds.hi)*0.5)+trans;
   let region_extent=(source.region.bounds.hi-source.region.bounds.lo)*0.5;
   let region_extent=rot.x_axis.abs()*region_extent.x+rot.y_axis.abs()*region_extent.y+rot.z_axis.abs()*region_extent.z+Vec3::splat(wind_margin+0.002);
   let rel=region_center-cam.origin;
   let region_visible=rel.dot(cam.forward)+region_extent.dot(cam.forward.abs())>0.05&&planes.iter().all(|p|rel.dot(*p)+region_extent.dot(p.abs())>=0.0);
   let region_shadow=shadow_on&&(0..2).any(|k|{let delta=region_center-centers[k];delta.dot(sun_r).abs()<=spans[k]*0.5+region_extent.dot(sun_r.abs())&&delta.dot(sun_u).abs()<=spans[k]*0.5+region_extent.dot(sun_u.abs())});
   if !region_visible&&!region_shadow{continue;}
   for tree in &source.region.placed[start..end]{
    let model=source.region.models[tree.model];
    let (s,c)=(tree.instance.rotation[1],tree.instance.rotation[0]);
    let rotation=quat*Quat::from_rotation_y(s.atan2(c));
    let translation=rot*Vec3::from_slice(&tree.instance.translation)+trans;
    let scale=tree.instance.translation[3];
    let mut lo=Vec3::splat(f32::INFINITY);let mut hi=Vec3::splat(f32::NEG_INFINITY);
    for p in tree.bounds.corners(){let p=rot*p+trans;lo=lo.min(p);hi=hi.max(p);}
    let center=(lo+hi)*0.5;let extent=(hi-lo)*0.5+Vec3::splat(wind_margin+0.002);
    let rel=center-cam.origin;
    let near=(rel.dot(cam.forward)-extent.dot(cam.forward.abs())).max(0.05);
    if cam.origin.distance_squared(cam.origin.clamp(lo-Vec3::splat(wind_margin),hi+Vec3::splat(wind_margin)))>cam.forest_band[1]*cam.forest_band[1]{continue;}
    let visible=rel.dot(cam.forward)+extent.dot(cam.forward.abs())>0.05&&planes.iter().all(|p|rel.dot(*p)+extent.dot(p.abs())>=0.0);
    let shadow_candidate=shadow_on&&(0..2).any(|k|{let delta=center-centers[k];delta.dot(sun_r).abs()<=spans[k]*0.5+extent.dot(sun_r.abs())&&delta.dot(sun_u).abs()<=spans[k]*0.5+extent.dot(sun_u.abs())});
    if !visible&&!shadow_candidate{continue;}
    let phase_pos=world_anchor+world_rot*DVec3::from(((tree.bounds.lo+tree.bounds.hi)*0.5).to_array().map(f64::from));
    let along=(phase_pos.dot(DVec3::new(0.73,0.17,0.66))*0.075).rem_euclid(std::f64::consts::TAU) as f32;
    let across=(phase_pos.dot(DVec3::new(-0.6,0.0,0.8))*0.13).rem_euclid(std::f64::consts::TAU) as f32;
    let motion=if wind_on&&near<160.0{
     let fade=1.0-((near-80.0)/80.0).clamp(0.0,1.0);
     let leaf_fade=1.0-((near-25.0)/65.0).clamp(0.0,1.0);
     let gust=1.0+gust_strength*(0.5+0.5*(0.55*time-along).sin());
     let phase=1.8*time-along+0.7*across.sin();
     let sway=0.50+0.34*phase.sin()+0.16*(phase*1.71+across).sin();
     let side=Vec3::new(-wind_dir.z,0.0,wind_dir.x);
     let bend=(wind_dir*sway+side*((phase*1.21+across).sin()*0.35))*(wind_strength*gust*fade);
     [bend.x,bend.z,time*2.2+along+across,flutter*leaf_fade]
    }else{[0.0;4]};
    // Quantized planetary-space center and model, independent of floating
    // origin and per-frame sorting. Distinct placements are metres apart.
    let key=[(phase_pos.x*100.0).round() as i64,(phase_pos.y*100.0).round() as i64,(phase_pos.z*100.0).round() as i64,model as i64];
    candidates.push(Candidate{key,model,translation,rotation,scale,lo,hi,near,motion,visible});
   }
  }
   candidates
  }).into_iter().flatten().collect();
  candidates.sort_unstable_by(|a,b|a.near.total_cmp(&b.near).then_with(||a.key.cmp(&b.key)));
  // Owner encoding uses 16 instance bits and 7 model bits. Never alias IDs.
  candidates.truncate(65535);
  let cull_ms=cull_start.elapsed().as_secs_f32()*1000.0;
  let index_start=std::time::Instant::now();
  let mut stats=Stats::default();
  let step=env("IGOR_FOREST_PIXEL_STEP",if native_view(){0.8f32}else{0.6f32}).clamp(0.1,4.0);let budget=env("IGOR_POINT_BUDGET",20_000_000u64);
  let shadow_step=env("IGOR_SHADOW_PIXEL_STEP",0.9f32).clamp(0.5,3.0);
  let lod_factor=if self.procedural{2.0}else{1.0};
  let level_for=|m:&Template,scale:f32,spacing:f32|((spacing/(m.spacing*scale).max(0.000001)).log2()*lod_factor).floor().max(0.0).min((m.levels.len()-1) as f32) as usize;
  // Determine screen-space demand once. The allocator reserves the
  // cheapest full LOD for every visible tree before assigning detail.
  let visible_ids:Vec<_>=candidates.iter().enumerate().filter_map(|(id,t)|t.visible.then_some(id)).collect();
  let requests:Vec<_>=visible_ids.iter().map(|&id|{
   let t=&candidates[id];let m=&self.templates[t.model];
   let desired=level_for(m,t.scale,step*t.near/focal);
   let weight=if t.near<16.0{4}else if t.near<48.0{2}else{1};
   Request{counts:&m.counts,desired,weight}
  }).collect();
  let mut allocation=point_budget::allocate(&requests,budget);
  self.frame_number=self.frame_number.wrapping_add(1);
  let frame_number=self.frame_number;
  let history=&mut self.lod_history;
  // Delayed upgrades eliminate oscillation without exceeding the hard cap.
  // If pressure forces a downgrade, apply immediately; reuse freed quota for
  // a previous finer level when it still fits. Do not retain offscreen jobs.
  let mut previous:Vec<_>=visible_ids.iter().map(|&id|history.get(&candidates[id].key).copied()).collect();
  let (lod_changes,lod_held)=point_budget::stabilize(&requests,budget,&mut allocation,&mut previous,frame_number);
  for (&id,state) in visible_ids.iter().zip(previous){
   if let Some(state)=state{history.insert(candidates[id].key,state);}else{history.remove(&candidates[id].key);}
  }
  if frame_number%60==0{history.retain(|_,v|frame_number.saturating_sub(v.last_seen)<=120);}
  let smooth=env("IGOR_POINT_SMOOTH",1u32)!=0;
  let reconstruct_surface=self.procedural&&smooth&&env("IGOR_SURFACE_RECONSTRUCT",if native_view(){0u32}else{1u32})!=0;
  // Reconstruction deliberately uses round support, not the experimental
  // binary masks, so it can interpolate without discontinuous mask edges.
  let masked_splats=self.procedural&&!reconstruct_surface&&env("IGOR_SPLAT_MASKS",if native_view(){0u32}else{1u32})!=0;
  let mut work=PointWork{index_mode:self.index_mode,workers:planner_workers(),cull_ms,masked_splats,reconstruct_surface,
   requested:allocation.requested,minimum:allocation.minimum,selected:allocation.selected,
   sample_budget:budget,degraded:allocation.degraded,omitted:allocation.omitted,lod_changes,lod_held,max_radius:self.radius,..Default::default()};
  let mut plans=vec![None;candidates.len()];
  let mut spacings=vec![0.0f32;candidates.len()];
  let mut load=0u64;
  for (&id,level) in visible_ids.iter().zip(allocation.levels){
   let Some(level)=level else{continue;};
   let t=&candidates[id];let m=&self.templates[t.model];
   self.submitted[t.model]+=1;
   let band=if t.near<16.0{0}else if t.near<48.0{1}else if t.near<128.0{2}else{3};
   stats.levels[if level==0{0}else if level<=if self.procedural{6}else{3}{1}else{2}]+=1;
   work.lods[level.min(31)]+=1;
   // Full LOD counts are exact, unlike per-block stride estimates.
   plans[id]=Some((level,1u32,band));
   // Model-local sample spacing scaled to the selected LOD and world instance.
   spacings[id]=m.spacing*t.scale*(m.counts[0] as f32/m.counts[level].max(1) as f32).sqrt();
   load+=m.levels[level].iter().map(|&p|u64::from(self.pages[p].n)).sum::<u64>();
  }
  // Adaptive seed follows the allocated workload, not unconstrained demand.
  let seed_on=env("IGOR_SEED_ON_BLOCKS",500_000u64).max(1);
  let seed_off=env("IGOR_SEED_OFF_BLOCKS",350_000u64).min(seed_on);
  self.adaptive=self.index_mode==4&&if self.adaptive{load>=seed_off}else{load>=seed_on};
  let seed_mode=self.index_mode==3||self.adaptive;
  let shadow_index=env("IGOR_SHADOW_INDEX",1u32)!=0&&self.index_mode!=0;
  let pages=&self.pages;let templates=&self.templates;let dirs=&self.dirs;
  let parts=parallel_chunks(&candidates,128,|offset,part|{
   let mut groups=BTreeMap::<(usize,u32,bool),Vec<Job>>::new();
   let mut shadows=BTreeMap::<(usize,u32,bool),Vec<Job>>::new();
   let mut work=PointWork::default();
   for (local_id,t) in part.iter().enumerate(){
   let id=offset+local_id;
   let m=&templates[t.model];
   let stable_seed=tree_seed(t.key);
   let job=|ranges:RangeSet,band:u32,stride:u32|{
    let (range_starts,range_ends,n)=ranges.packed();
    Job{origin_scale:t.translation.extend(t.scale).to_array(),lo:t.lo.to_array(),first:range_starts[0],hi:t.hi.to_array(),n,turn:stable_seed,stride,band,pad:id as u32|((t.model as u32)<<16),wind:t.motion,rotation:t.rotation.to_array(),range_starts,range_ends}
   };
   if let Some((level,stride,band))=plans[id]{
    let indexed=m.levels[level].iter().any(|&p|pages[p].index.is_some());
    let local=if indexed{directional_index::local_planes(t.translation,t.rotation,t.scale,[cam.origin;4],planes,t.motion,dirs)}else{None};
    let seed_dir=if indexed&&seed_mode{Some(directional_index::nearest_direction(t.rotation.conjugate()*(-cam.forward),dirs))}else{None};
    for &page in &m.levels[level]{
     let pg=&pages[page];work.baseline+=u64::from(pg.n);
     let ranges=match (&pg.index,local.as_ref()){(Some(index),Some(local))=>index.select_ranges(local,dirs),_=>RangeSet::single(0,pg.n)};
     let (seed,rest)=match (&pg.index,seed_dir){(Some(index),Some(dir))=>index.split_seed(ranges,dir),_=>(RangeSet::EMPTY,ranges)};
     for (is_seed,ranges) in [(true,seed),(false,rest)]{
      let j=job(ranges,band,stride);if j.n==0{continue;}
      work.kept+=u64::from(j.n);if is_seed{work.seed_blocks+=u64::from(j.n);}
      groups.entry((page,band,is_seed)).or_default().push(j);
     }
    }
   }
   if shadow_on{
    let center=(t.lo+t.hi)*0.5;let extent=(t.hi-t.lo)*0.5+Vec3::splat(wind_margin);
    for k in 0..2{
     let delta=center-centers[k];
     if delta.dot(sun_r).abs()>spans[k]*0.5+extent.dot(sun_r.abs())||delta.dot(sun_u).abs()>spans[k]*0.5+extent.dot(sun_u.abs()){continue;}
     let texel=spans[k]/SHADOW_RES as f32;let level=level_for(m,t.scale,texel*shadow_step);
     work.shadow_samples+=m.counts[level] as u64;
     let edge=spans[k]*0.5+texel;
     let indexed=shadow_index&&m.levels[level].iter().any(|&p|pages[p].index.is_some());
     let local=if indexed{directional_index::local_planes(t.translation,t.rotation,t.scale,[centers[k]-sun_r*edge,centers[k]+sun_r*edge,centers[k]-sun_u*edge,centers[k]+sun_u*edge],[sun_r,-sun_r,sun_u,-sun_u],t.motion,dirs)}else{None};
     for &page in &m.levels[level]{
      let pg=&pages[page];work.shadow_baseline+=u64::from(pg.n);
      let ranges=match (&pg.index,local.as_ref()){(Some(index),Some(local))=>index.select_ranges(local,dirs),_=>RangeSet::single(0,pg.n)};
      let j=job(ranges,k as u32,1);work.shadow_kept+=u64::from(j.n);
      if j.n!=0{shadows.entry((page,k as u32,false)).or_default().push(j);}
     }
    }
   }
  }
   (groups,shadows,work)
  });
  work.index_ms=index_start.elapsed().as_secs_f32()*1000.0;
  let merge_start=std::time::Instant::now();
  let mut groups=BTreeMap::<(usize,u32,bool),Vec<Job>>::new();
  let mut shadows=BTreeMap::<(usize,u32,bool),Vec<Job>>::new();
  // Merge in original candidate order. No shared locks during traversal.
  for (g,s,counters) in parts{
   for (key,mut jobs) in g{groups.entry(key).or_default().append(&mut jobs);}
   for (key,mut jobs) in s{shadows.entry(key).or_default().append(&mut jobs);}
   work.baseline+=counters.baseline;work.kept+=counters.kept;
   work.shadow_baseline+=counters.shadow_baseline;work.shadow_kept+=counters.shadow_kept;
   work.seed_blocks+=counters.seed_blocks;work.shadow_samples+=counters.shadow_samples;
  }
  let mut jobs=Vec::new();let mut batches=Vec::new();let mut shadow_batches=Vec::new();
  for (map,out) in [(groups,&mut batches),(shadows,&mut shadow_batches)]{
   for ((page,band,seed),mut group) in map{
    // Similar width jobs share dispatches, reducing empty workgroups.
    group.sort_unstable_by_key(|j|j.n);
    let limit=d.limits().max_compute_workgroups_per_dimension as usize;
    let mut begin=0;
    while begin<group.len(){
     let mut end=(begin+limit).min(group.len());
     if end-begin>=32{
      let max=group[begin].n.saturating_mul(4);
      let split=begin+group[begin..end].partition_point(|j|j.n<=max);
      if split-begin>=16&&end-split>=16{end=split;}
     }
     let part=&group[begin..end];
     let start=jobs.len() as u32;let len=part.len() as u32;let width=part.last().unwrap().n;
     work.scheduled+=u64::from(width)*u64::from(len);
     jobs.extend_from_slice(part);out.push(Batch{page,band,start,len,width,seed});
     begin=end;
    }
   }
  }
  work.merge_ms=merge_start.elapsed().as_secs_f32()*1000.0;
  work.plan_ms=plan_start.elapsed().as_secs_f32()*1000.0;
  let n=batches.len()+shadow_batches.len();
  self.ensure_targets(d,w,h,jobs.len() as u64*size_of::<Job>() as u64,self.stride*(n+1) as u64)?;
  self.pipeline(d,key);
  let target=self.targets.as_ref().unwrap();
  let clip=cam.clip_from_local*(cam.origin+cam.forward).extend(1.0);
  let jitter=[clip.x/clip.w*w as f32*0.5,-clip.y/clip.w*h as f32*0.5];
  let p=Params{origin:cam.origin.extend(0.0).to_array(),forward:cam.forward.extend(0.0).to_array(),right:cam.right.extend(0.0).to_array(),up:cam.up.extend(1.0).to_array(),screen:[w as f32,h as f32,focal,env("IGOR_SMOOTH_STRENGTH",0.85f32).clamp(0.0,1.0)],flags:[0,1,self.radius,self.base_radius],wind:[wind_dir.x,wind_dir.z,if native_view(){DVec3::from_array(first.anchor).length() as f32}else{0.0},env("IGOR_FOG_DENSITY",0.0018f32).clamp(0.0,0.03)],sun:sun.extend(shadow_on as u32 as f32).to_array(),shadow0:centers[0].extend(spans[0]).to_array(),shadow1:centers[1].extend(spans[1]).to_array(),lighting:[lighting as u32 as f32,ao as u32 as f32,masked_splats as u32 as f32,if self.procedural{4.0}else{0.0}],atmosphere:[cam.exposure_scale,reconstruct_surface as u32 as f32,jitter[0],jitter[1]],clip:cam.clip_from_local.to_cols_array_2d()};
  if !jobs.is_empty(){q.write_buffer(&target.jobs,0,bytemuck::cast_slice(&jobs));}
  if !spacings.is_empty(){q.write_buffer(&target.pixels,pixel_bytes(w,h,self.radius)-SPACING_BYTES,bytemuck::cast_slice(&spacings));}
  let mut uniforms=vec![0u8;self.stride as usize*(n+1)];
  uniforms[..size_of::<Params>()].copy_from_slice(bytemuck::bytes_of(&p));
  for (i,b) in batches.iter().chain(shadow_batches.iter()).enumerate(){let mut bparams=p;bparams.flags[0]=b.start;bparams.flags[1]=if work.seed_blocks>0{2}else{1};if b.seed{bparams.flags[1]|=4;}let offset=(i+1)*self.stride as usize;uniforms[offset..offset+size_of::<Params>()].copy_from_slice(bytemuck::bytes_of(&bparams));}
  q.write_buffer(&target.uniform,0,&uniforms);
  let mut dispatches=0usize;
  // Encode one compute pass per stage (not per model page). The host measures
  // stage boundaries with its asynchronous GPU diagnostics recorder.
  let mut stage=|encoder:&mut wgpu::CommandEncoder,name:&'static str,commands:&[(usize,usize,usize,u32,u32)]|{
   if commands.is_empty(){return;}
   dispatches+=commands.len();
   profile(encoder,name,&mut |encoder|{
    let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor{label:Some(name),timestamp_writes:None});
    let mut previous=usize::MAX;
    for &(index,page,slot,x,y) in commands{
     if x==0||y==0{continue;}
     if previous!=index{pass.set_pipeline(&self.compute[index]);previous=index;}
     pass.set_bind_group(0,&target.binds[page],&[(slot as u64*self.stride) as u32]);
     pass.dispatch_workgroups(x,y,1);
    }
   });
  };
  if shadow_on{
   stage(encoder,"igor_shadow_clear",&[(10,0,0,SHADOW_RES.div_ceil(8),SHADOW_RES.div_ceil(8))]);
   let commands:Vec<_>=shadow_batches.iter().enumerate().map(|(i,b)|(11,b.page,batches.len()+i+1,b.width,b.len)).collect();
   stage(encoder,"igor_shadows",&commands);
  }
  let pw=w+2*self.radius;let ph=h+2*self.radius;
  stage(encoder,"igor_clear",&[(0,0,0,pw.div_ceil(8),ph.div_ceil(8))]);
  let hiz=[(6,0,0,pw.div_ceil(32),ph.div_ceil(32)),(7,0,0,pw.div_ceil(128),ph.div_ceil(128))];
  if work.seed_blocks>0{
   let commands:Vec<_>=batches.iter().enumerate().filter(|(_,b)|b.seed).map(|(i,b)|(1+b.band as usize,b.page,i+1,b.width,b.len)).collect();
   stage(encoder,"igor_seed",&commands);
   stage(encoder,"igor_hiz_seed",&hiz);
  }
  let depth_names=["igor_depth_0","igor_depth_1","igor_depth_2","igor_depth_3"];
  let hiz_names=["igor_hiz_0","igor_hiz_1","igor_hiz_2","igor_hiz_3"];
  for band in 0..4{
   let commands:Vec<_>=batches.iter().enumerate().filter(|(_,b)|!b.seed&&b.band==band).map(|(i,b)|(1+band as usize,b.page,i+1,b.width,b.len)).collect();
   if !commands.is_empty(){
    stage(encoder,depth_names[band as usize],&commands);
    stage(encoder,hiz_names[band as usize],&hiz);
   }
  }
  let commands:Vec<_>=batches.iter().enumerate().map(|(i,b)|(5,b.page,i+1,b.width,b.len)).collect();
  stage(encoder,"igor_owner",&commands);
  stage(encoder,"igor_resolve",&[(if smooth{9}else{8},0,0,w.div_ceil(8),h.div_ceil(8))]);
  drop(stage);
  work.dispatches=dispatches;
  self.work=work;
  if shadow_on && work.shadow_kept>0 {
   self.receiver.set_frame(cam.clip_from_local.inverse(),p.sun,p.shadow0,p.shadow1,[w as f32,h as f32]);
  }
  Ok(stats)
 }
 /// Selected camera-pass instances by model, before GPU block and pixel culling.
 pub fn work(&self)->PointWork{self.work}
 pub fn submitted_models(&self)->&[usize;128]{&self.submitted}
 /// Active procedural mode, 4 for shared recipes or 0 for packed points.
 pub fn procedural_mode(&self)->u32{if self.procedural{4}else{0}}
 /// Build a receiver bind group for the host's opaque depth. The depth
 /// must have TEXTURE_BINDING usage and must not be attached during this pass.
 pub fn prepare_shadow_receiver(&mut self,d:&wgpu::Device,q:&wgpu::Queue,key:PipelineKey,depth:&wgpu::Texture,offset:[f32;2])->bool{
  self.receiver.prepare(d,q,key,depth,&self.sun_depth,offset)
 }
 /// Apply point-caster shadows to previously rendered opaque surfaces.
 pub fn draw_shadow_receiver(&self,pass:&mut wgpu::RenderPass<'_>,key:PipelineKey){
  self.receiver.draw(pass,key);
 }
 /// Composite measured point coverage into the host's reverse-Z color/depth attachments.
 pub fn draw(&self,pass:&mut wgpu::RenderPass<'_>,key:PipelineKey){
  if let Some(target)=&self.targets{
   pass.set_pipeline(&self.pipelines[&key]);pass.set_bind_group(0,&target.present,&[]);pass.draw(0..3,0..1);
  }
 }
}
