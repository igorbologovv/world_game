//! Shared camera-space compute point forest on the host's wgpu device.
use crate::{Bounds, Camera, Models, Region, PipelineKey, Stats, packed_cache, env};
use glam::{Vec3,Vec4,Mat4,Quat,DVec3,DQuat};
use crate::directional_index::{self,DirectionalIndex,RangeSet,MIN_INDEX_BLOCKS};
#[path="spatial_lod.rs"] mod spatial_lod;
#[path="bit_packed.rs"] mod bit_packed;
#[path="recipe_normals.rs"] mod recipe_normals;
#[path="point_screen.rs"] mod point_screen;
use bytemuck::{Pod,Zeroable};
use bevy_tasks::ComputeTaskPool;
use std::{collections::{BTreeMap,HashMap},mem::size_of};
use wgpu::util::DeviceExt;
type Error=Box<dyn std::error::Error>;
const SHADOW_RES:u32=1024;
const SHADOW_BYTES:u64=2*1024*1024*4;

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
 eye_near:[f32;4],forward:[f32;4],right:[f32;4],up:[f32;4],screen:[f32;4],flags:[u32;4],wind:[f32;4],
 sun:[f32;4],shadow0:[f32;4],shadow1:[f32;4],lighting:[f32;4],atmosphere:[f32;4],viewport:[f32;4],
}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Job{
 origin_scale:[f32;4],lo:[f32;3],_pad0:u32,hi:[f32;3],n:u32,_pad1:u32,stride:u32,band:u32,pad:u32,wind:[f32;4],rotation:[f32;4],range_starts:[u32;4],range_ends:[u32;4],sector_lo:[f32;4],sector_hi:[f32;4],
}
struct Page{points:wgpu::Buffer,blocks:wgpu::Buffer,n:u32,model:usize,index:Option<DirectionalIndex>}
struct Template{levels:Vec<Vec<usize>>,counts:Vec<usize>,spacing:f32,bounds:Bounds,sectors:Vec<spatial_lod::Sector>}
struct Batch{page:usize,band:u32,start:u32,len:u32,width:u32,seed:bool}
struct Candidate{model:usize,translation:Vec3,rotation:Quat,scale:f32,lo:Vec3,hi:Vec3,near:f32,motion:[f32;4],visible:bool,sector_lo:Vec3,sector_hi:Vec3}
/// One resident chunk with its stable planetary frame.
pub struct PointRegion<'a>{
    /// Models and placements in the chunk's local frame.
    pub region:&'a Region,
    /// Planet-space position of the chunk's local origin.
    pub anchor:[f64;3],
    /// Unit quaternion from chunk-local axes to planet-space axes.
    pub rotation:[f64;4],
}
/// Perspective camera and viewport used by the point passes.
pub struct PointView{
    /// Camera in the first region's local frame, including the viewport size.
    pub camera:Camera,
    /// Planet-space eye before narrowing to renderer coordinates.
    pub eye:[f64;3],
    /// Host infinite reverse-Z perspective projection, including any jitter.
    pub clip_from_view:Mat4,
    /// Physical pixel coordinates of the viewport's top-left corner.
    pub viewport_origin:[u32;2],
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
 w*h*8+16+4*(w.div_ceil(4)*h.div_ceil(4)+w.div_ceil(16)*h.div_ceil(16))
}
struct ShadowCache{eye:DVec3,rotation:DQuat,centers:[Vec3;2],sun:Vec3,scene:u64,time:f32,age:u32}
struct Targets{temporal:Option<TemporalTargets>,width:u32,height:u32,radius:u32,job_capacity:u64,uniform_capacity:u64,mark_capacity:u64,pixels:wgpu::Buffer,jobs:wgpu::Buffer,uniform:wgpu::Buffer,binds:Vec<wgpu::BindGroup>,fused_keys:Option<wgpu::Buffer>,fused_binds:Vec<wgpu::BindGroup>,present:wgpu::BindGroup}
/// CPU-side submission counters; GPU culling can reject more blocks.
#[derive(Clone,Copy,Debug,Default)]
pub struct PointWork {
 pub baseline:u64,pub kept:u64,pub shadow_baseline:u64,pub shadow_kept:u64,
 pub scheduled:u64,pub seed_blocks:u64,pub selected:u64,pub dispatches:usize,
 pub lods:[usize;32],pub plan_ms:f32,pub index_mode:u32,
 pub workers:usize,pub cull_ms:f32,pub index_ms:f32,pub merge_ms:f32,
 pub requested:u64,pub sample_budget:u64,pub half_stride:usize,pub shadow_samples:u64,
 pub radius:u32,pub smooth:bool,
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
 shadow_cache:Option<ShadowCache>,
 fused:bool,
 packed_jobs:bool,
 stable_normals:bool,
 native_cylinders:bool,
 compact:bool,
 screen:Option<point_screen::ScreenRenderer>,
 temporal:Option<TemporalPipeline>,
 temporal_frame:Option<TemporalFrame>,
}
#[derive(Clone,Copy,PartialEq)]
struct TemporalPose{
 eye:DVec3, forward:Vec3,right:Vec3,up:Vec3,
 projection:[f32;4],size:[u32;2],near:f32,
}
#[derive(Clone,Copy)]
struct TemporalFrame{key:TemporalPose,last:TemporalPose,scene:u64,age:u32,cursor:usize,last_motion:std::time::Instant,key_time:std::time::Instant,image_scene:Option<u64>,anchor_stats:Stats}
struct TemporalPipeline{layout:wgpu::BindGroupLayout,pipe:wgpu::ComputePipeline,gather:Option<wgpu::ComputePipeline>}
#[derive(Clone)]
struct TemporalTargets{history:wgpu::Buffer,uniform:wgpu::Buffer,bind:wgpu::BindGroup}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct TemporalUniform{
 old_forward:[f32;4],old_right:[f32;4],old_up:[f32;4],
 new_forward:[f32;4],new_right:[f32;4],new_up:[f32;4],
 delta_near:[f32;4],offsets:[f32;4],size:[u32;4],
}
impl TemporalPipeline{
 fn new(d:&wgpu::Device)->Self{
  let c=wgpu::ShaderStages::COMPUTE;
  let layout=d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor{label:Some("Igor DNA temporal layout"),entries:&[
   entry(0,c,buffer_binding(wgpu::BufferBindingType::Storage{read_only:true},false,8)),
   entry(1,c,buffer_binding(wgpu::BufferBindingType::Storage{read_only:false},false,8)),
   entry(2,c,buffer_binding(wgpu::BufferBindingType::Uniform,false,size_of::<TemporalUniform>() as u64)),
  ]});
  let pl=d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor{label:None,bind_group_layouts:&[Some(&layout)],immediate_size:0});
  let module=d.create_shader_module(wgpu::ShaderModuleDescriptor{label:Some("Igor DNA keyframe reprojection"),source:wgpu::ShaderSource::Wgsl((format!("const NATIVE_SUBPIXEL: bool = {};\nconst NATIVE_MASKED_REPAIR: bool = {};\n",temporal_subpixel(),env("IGOR_DNA_MASK_REPAIR",1u32)!=0&&env("IGOR_DNA_RECURRENT",0u32)!=0)+include_str!("point_dna_temporal.wgsl")).into())});
  let pipe=d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor{label:Some("Igor DNA keyframe reprojection"),layout:Some(&pl),module:&module,entry_point:Some("reproject"),compilation_options:Default::default(),cache:None});
  let gather=temporal_layers().then(||env("IGOR_DNA_IMAGE_WARP",0u32)!=0).unwrap_or(false).then(||d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor{label:Some("Igor DNA inverse image warp"),layout:Some(&pl),module:&module,entry_point:Some("gather_image"),compilation_options:Default::default(),cache:None}));
  Self{layout,pipe,gather}
 }
 fn targets(&self,d:&wgpu::Device,keys:&wgpu::Buffer,bytes:u64)->TemporalTargets{
  let history=buf(d,"Igor DNA keyframe",bytes,wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_DST);
  let uniform=buf(d,"Igor DNA reprojection parameters",size_of::<TemporalUniform>() as u64,wgpu::BufferUsages::UNIFORM|wgpu::BufferUsages::COPY_DST);
  let bind=d.create_bind_group(&wgpu::BindGroupDescriptor{label:None,layout:&self.layout,entries:&[
   wgpu::BindGroupEntry{binding:0,resource:history.as_entire_binding()},
   wgpu::BindGroupEntry{binding:1,resource:keys.as_entire_binding()},
   wgpu::BindGroupEntry{binding:2,resource:uniform.as_entire_binding()},
  ]});
  TemporalTargets{history,uniform,bind}
 }
}
fn temporal_uniform(old:TemporalPose,new:TemporalPose,rotation:DQuat,frame:u32)->TemporalUniform{
 let delta=(rotation*(old.eye-new.eye)).as_vec3();
 TemporalUniform{
  old_forward:old.forward.extend(0.0).to_array(),old_right:old.right.extend(old.projection[0]).to_array(),old_up:old.up.extend(old.projection[1]).to_array(),
  new_forward:new.forward.extend(0.0).to_array(),new_right:new.right.extend(new.projection[0]).to_array(),new_up:new.up.extend(new.projection[1]).to_array(),
  delta_near:delta.extend(new.near).to_array(),
  offsets:[old.projection[2],old.projection[3],new.projection[2],new.projection[3]],
  size:[new.size[0],new.size[1],frame,0],
 }
}
// Cheap anchor identity for a static scene. Deliberately do NOT visit
// individual placements on the image-only path. Region replacement,
// count/storage changes, rebase and camera budget changes invalidate it.
// In-place placement mutations with the same storage/count are not detected.
fn image_scene_signature(regions:&[PointRegion<'_>])->u64{
 use std::hash::Hasher;
 let mut h=std::collections::hash_map::DefaultHasher::new();
 h.write_usize(regions.len());
 h.write_u64(env("IGOR_POINT_BUDGET",20_000_000u64));
 h.write_u32(env("IGOR_DNA_PIXEL_STEP",0.8f32).to_bits());
 h.write_u8((std::env::var("IGOR_FOREST_LOD").as_deref()!=Ok("0")) as u8);
 for r in regions{
  h.write_usize(r.region as *const Region as usize);
  h.write_usize(r.region.placed.as_ptr() as usize);
  h.write_usize(r.region.placed.len());
  for x in r.anchor.iter().chain(r.rotation.iter()){h.write_u64(x.to_bits());}
 }
 h.finish()
}
fn temporal_scene(regions:&[PointRegion<'_>],budget:u64,step:f32,lod:bool)->u64{
 use std::hash::Hasher;
 let mut h=std::collections::hash_map::DefaultHasher::new();
 h.write_u64(budget);h.write_u32(step.to_bits());h.write_u8(lod as u8);
 for r in regions{
  h.write_usize(r.region as *const Region as usize);
  for x in r.anchor.iter().chain(r.rotation.iter()){h.write_u64(x.to_bits());}
  h.write_usize(r.region.placed.len());
  for t in &r.region.placed{
   h.write_usize(t.model as usize);
   for x in t.instance.translation.iter().chain(t.instance.rotation.iter()){h.write_u32(x.to_bits());}
  }
 }
 h.finish()
}
// Rotate through small domain chunks, charging worst-case padded dispatch width.
fn repair_groups(groups:&mut BTreeMap<(usize,u32,bool),Vec<Job>>,cursor:usize,limit:u64)->usize{
 let mut chunks=Vec::new();
 for (&key,group) in groups.iter(){
  let width=if key.1>=2{128u32}else{8u32};
  let charge=if key.1>=2{128u64}else{1024u64};
  for job in group{
   for begin in (0..job.n).step_by(width as usize){
    let end=(begin+width).min(job.n);
    let mut ranges=Vec::with_capacity(4);
    let mut previous=0u32;
    for k in 0..4{
     let last=job.range_ends[k];
     let a=begin.max(previous);let b=end.min(last);
     if a<b{ranges.push((job.range_starts[k]+a-previous,job.range_starts[k]+b-previous));}
     previous=last;
    }
    let (starts,ends,n)=RangeSet::exact(&ranges).packed();
    if n==0{continue;}
    let mut part=*job;
    part.range_starts=starts;part.range_ends=ends;part.n=n;
    chunks.push((key,part,charge));
   }
  }
 }
 groups.clear();
 if chunks.is_empty(){return 0;}
 let start=cursor%chunks.len();
 let mut spent=0u64;let mut taken=0usize;
 while taken<chunks.len(){
  let (key,job,charge)=chunks[(start+taken)%chunks.len()];
  if spent+charge>limit{break;}
  groups.entry(key).or_default().push(job);
  spent+=charge;taken+=1;
 }
 (start+taken.max(1))%chunks.len()
}
fn native_view()->bool{std::env::var("IGOR_NATIVE_VIEW").as_deref()==Ok("1")&&env("IGOR_POINT_FOREST",1u32)!=0}
const COMPOSITE:&str=r#"
struct Params { eye_near:vec4<f32>,forward:vec4<f32>,right:vec4<f32>,up:vec4<f32>,screen:vec4<f32>,flags:vec4<u32>,wind:vec4<f32>,sun:vec4<f32>,shadow0:vec4<f32>,shadow1:vec4<f32>,lighting:vec4<f32>,atmosphere:vec4<f32>,viewport:vec4<f32> }
@group(0) @binding(0) var rgb:texture_2d<f32>;
@group(0) @binding(1) var depth:texture_2d<f32>;
@group(0) @binding(2) var<uniform> p:Params;
@vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4<f32>{
 return vec4<f32>(select(-1.0,3.0,i==1u),select(-1.0,3.0,i==2u),0.0,1.0);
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
fn native_scene(pixel:vec2<f32>,tree:vec4<f32>,tree_z:f32)->FragmentOut{
 let xy=(pixel-p.screen.xy*0.5-p.atmosphere.zw)/vec2<f32>(p.right.w,p.screen.z);
 let camera_ray=p.forward.xyz+p.right.xyz*xy.x-p.up.xyz*xy.y;
 let ray_length=length(camera_ray);
 let ray=camera_ray/ray_length;
 let sky=native_sky(ray);
 var color=sky;var depth=0.00000001;var distance=0.0;
 let radius=p.wind.z;let o=p.eye_near.xyz;let near=p.eye_near.w;
 let b=dot(o,ray)+radius*ray.y;
 let c=dot(o,o)+2.0*radius*o.y;
 let disc=b*b-c;
 if disc>=0.0{
  let root=sqrt(disc);
  // Stable near root when looking at the surface from above.
  var t=-b-root;
  if -b+root>0.00001{t=c/(-b+root);}
  let forward_depth=t/ray_length;
  if forward_depth>near{
   let world=o+ray*t;
   depth=near/forward_depth;
   let a=sin(world.x*0.47+sin(world.z*0.29))*sin(world.z*0.43+world.x*0.09);
   let base=mix(vec3<f32>(0.27,0.34,0.16),vec3<f32>(0.39,0.43,0.23),0.5+0.25*a);
   let n=normalize(world+vec3<f32>(0.0,radius,0.0));
   let light=0.55+0.45*max(dot(n,p.sun.xyz),0.0);
   color=base*light;distance=t;
  }
 }
 if tree.a>=0.5&&tree_z>depth{
  color=tree.rgb;depth=tree_z;
  distance=(near/tree_z)*ray_length;
 }
 if distance>0.0{
  let haze=native_sky(vec3<f32>(ray.x,max(ray.y,0.0),ray.z));
  color=mix(color,haze,1.0-exp(-p.wind.w*min(distance,4000.0)));
 }
 return FragmentOut(vec4<f32>(to_linear(color),1.0),depth);
}
@fragment fn fs(@builtin(position) position:vec4<f32>)->FragmentOut{
 let pixel=position.xy-p.viewport.xy;
 let q=vec2<i32>(floor(pixel));
 let c=textureLoad(rgb,q,0);
 let z=textureLoad(depth,q,0).x;
 if p.wind.z>0.0{return native_scene(vec2<f32>(q)+0.5,c,z);}
 if c.a<0.5||z<=0.0{discard;}
 let linear=select(c.rgb/12.92,pow((c.rgb+0.055)/1.055,vec3<f32>(2.4)),c.rgb>vec3<f32>(0.04045));
 return FragmentOut(vec4<f32>(linear*p.atmosphere.x,1.0),z);
}
"#;
fn compact_dna(native:bool)->bool{
 native&&env("IGOR_DNA_COMPACT",0u32)!=0
 && !(env("IGOR_DNA_INVERSE",0u32)!=0&&env("IGOR_DNA_STRAIGHT",0u32)==1)
}
fn temporal_layers()->bool{
 env("IGOR_DNA_LAYERS",0u32)!=0&&temporal_subpixel()
 &&env("IGOR_DNA_ANCHOR",1u32)!=0
}
// Experimental benchmark: no geometry planning or dispatch on motion.
fn temporal_image_only()->bool{
 temporal_layers()&&env("IGOR_DNA_IMAGE_ONLY",0u32)!=0
}
fn temporal_uv_repair()->bool{
 !temporal_layers()&&env("IGOR_DNA_UV_REPAIR",0u32)!=0&&temporal_subpixel()
 &&env("IGOR_DNA_ANCHOR",1u32)!=0&&env("IGOR_DNA_MASK_REPAIR",1u32)!=0
 &&env("IGOR_DNA_SURFACE",0u32)!=0
}
fn temporal_subpixel()->bool{
 env("IGOR_DNA_TEMPORAL",0u32)!=0&&env("IGOR_DNA_RECURRENT",0u32)!=0&&env("IGOR_DNA_SUBPIXEL",1u32)!=0
}
fn composite_source(compact:bool)->String{
 if !compact{return COMPOSITE.to_owned();}
 format!("const NATIVE_SUBPIXEL: bool = {};\n",temporal_subpixel())+ &COMPOSITE.replace(
 "@group(0) @binding(0) var rgb:texture_2d<f32>;\n@group(0) @binding(1) var depth:texture_2d<f32>;",
 "@group(0) @binding(0) var<storage,read> winners:array<u64>;")
 .replace("let c=textureLoad(rgb,q,0);\n let z=textureLoad(depth,q,0).x;",
 "let hit=compact_pixel(q);\n let c=hit.color;\n let z=hit.depth;")
 + include_str!("point_dna_present.wgsl")
}
// The two geometry sources specialize only the shared input decoder.
fn point_shader(source: &str, packed_jobs: bool, packed_segments: bool, cylinders: bool, native_cylinders: bool) -> String {
 let ring_cache=native_cylinders&&env("IGOR_DNA_RING_CACHE",1u32)!=0;
 let inverse=native_cylinders&&env("IGOR_DNA_INVERSE",0u32)!=0&&env("IGOR_DNA_STRAIGHT",0u32)==1;
 let fair_budget=native_cylinders&&!inverse&&env("IGOR_DNA_FAIR_BUDGET",1u32)!=0;
 let compact=compact_dna(native_cylinders);
 let fast=compact&&env("IGOR_DNA_FAST",0u32)!=0;
 let subpixel=compact&&temporal_subpixel();
 let surface=compact&&env("IGOR_DNA_SURFACE",0u32)!=0;
 let differential=surface&&env("IGOR_DNA_DIFFERENTIAL",0u32)!=0;
 let uv_repair=surface&&temporal_uv_repair();
 let layers=compact&&temporal_layers();
 format!("const CYLINDER_POINTS: bool = {cylinders};\nconst NATIVE_CYLINDERS: bool = {native_cylinders};\nconst NATIVE_RING_CACHE: bool = {ring_cache};\nconst NATIVE_INVERSE: bool = {inverse};\nconst NATIVE_FAIR_BUDGET: bool = {fair_budget};\nconst NATIVE_COMPACT: bool = {compact};\nconst NATIVE_FAST: bool = {fast};\nconst NATIVE_SUBPIXEL: bool = {subpixel};\nconst NATIVE_SURFACE: bool = {surface};\nconst NATIVE_DIFFERENTIAL: bool = {differential};\nconst NATIVE_UV_REPAIR: bool = {uv_repair};\nconst NATIVE_LAYERS: bool = {layers};\n{}\n{}",
    bit_packed::shader(source,packed_jobs,packed_segments),include_str!("point_cylinders.wgsl"))
}

impl PointRenderer{
 pub fn new(d:&wgpu::Device,q:&wgpu::Queue,models:&Models)->Result<Self,Error>{
  let limits=d.limits();
  if limits.max_storage_buffers_per_shader_stage<8||limits.max_storage_textures_per_shader_stage<2||limits.max_compute_invocations_per_workgroup<128||limits.max_compute_workgroup_size_x<128||limits.max_compute_workgroups_per_dimension<packed_cache::MAX_BLOCKS as u32||(limits.max_storage_buffer_binding_size as u64)<(packed_cache::MAX_POINTS as u64*4).max(SHADOW_BYTES){return Err("device limits too small for packed point forest".into());}
  if models.point_sources.len()>128||!models.point_enabled(){return Err("packed model collection unavailable or exceeds owner encoding".into());}
  let prebuilt=models.prebuilt_page_limits.is_some();
  let budget=env("IGOR_GPU_BUDGET_MIB",if prebuilt{6144u64}else{4096u64}).saturating_mul(1048576);
  // Preflight serialized or transient page bytes, not a uniform per-model density.
  let model_bytes=models.point_sources.iter().try_fold(0u64,|total,source|source.bytes().map(|n|total.saturating_add(n)))?;
  
  let procedural=models.point_procedural;
  let normals_requested=env("IGOR_FOREST_STABLE_NORMALS",0u32)!=0;
  let stable_normals=normals_requested&&procedural&&env("IGOR_FOREST_FUSED",0u32)!=0&&d.features().contains(wgpu::Features::SHADER_INT64|wgpu::Features::SHADER_INT64_ATOMIC_ALL_OPS);
  if normals_requested&&!stable_normals{eprintln!("Igor stable recipe normals unavailable: fused PROC4 required");}
  if stable_normals{eprintln!("Igor stable recipe normals active (oct16, independent depth/tree reduction)");}
  let spatial=procedural&&env("IGOR_FOREST_SPATIAL_LOD",0u32)!=0;
  let cylinders=models.point_sources.iter().any(packed_cache::Source::cylinders);
  let native_cylinders=cylinders&&env("IGOR_DNA_NATIVE",0u32)!=0;
  let compact=compact_dna(native_cylinders);
  let screen_on=env("IGOR_DNA_SCREEN",0u32)!=0;
  if screen_on&&(!compact||env("IGOR_WIND",1u32)!=0||env("IGOR_DNA_TEMPORAL",0u32)!=0){
   return Err("DNA_SCREEN requires NATIVE=1 COMPACT=1 WIND=0 TEMPORAL=0".into());
  }
  let shadow_bytes=if compact{4}else{SHADOW_BYTES};
  if model_bytes.saturating_add(shadow_bytes)>budget{return Err("packed models exceed GPU budget; lower IGOR_DENSE_POINTS or IGOR_LIBRARY_DENSE_POINTS".into());}
  if cylinders&&(!procedural||spatial||models.point_sources.iter().any(|source|!source.cylinders())){
   return Err("cylindrical points require PROC4, a uniform source kind and tree-level LOD".into());
  }
  let packed_jobs=procedural&&env("IGOR_FOREST_PACK_JOBS",0u32)!=0;
  let pack_requested=procedural&&env("IGOR_FOREST_PACK_SEGMENTS",0u32)!=0;
  let packed_segments=pack_requested&&!native_cylinders&&models.point_sources.iter().all(|s|s.recipes().len()<=bit_packed::DESCRIPTOR_LIMIT);
  if pack_requested&&!packed_segments{eprintln!("Igor segment packing unavailable: descriptor offset exceeds 22 bits; keeping full segment words");}
  let mut segment_saved=0u64;
  let binding=u64::from(limits.max_storage_buffer_binding_size).min(limits.max_buffer_size);
  let material_words=if procedural{bytemuck::cast_slice(&models.geometry.materials)}else{&[0u8;64]};
  let masks=if procedural{models.geometry.procedural_alpha_masks(env("IGOR_ALPHA_MASK_RES",512u32))}else{vec![u32::MAX;2]};
  let atlas_bytes=if procedural{models.geometry.texture_bytes()}else{4};
  let resource_bytes=material_words.len() as u64+masks.len() as u64*4+atlas_bytes;
  let extent=models.geometry.texture_extent();
  if (procedural&&(extent.width>limits.max_texture_dimension_2d||extent.height>limits.max_texture_dimension_2d||extent.depth_or_array_layers>limits.max_texture_array_layers))
    ||material_words.len() as u64>binding||masks.len() as u64*4>binding
    ||model_bytes.saturating_add(shadow_bytes).saturating_add(resource_bytes)>budget {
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
  let mut static_bytes=shadow_bytes+resource_bytes+if procedural{0}else{models.point_sources.len() as u64*1024};
  for (id,source) in models.point_sources.iter().enumerate(){
   let mut levels=Vec::<Vec<usize>>::new();
   let mut bounds=Bounds::empty();
   let mut sectors=BTreeMap::<spatial_lod::Cell,spatial_lod::Sector>::new();
   if procedural{
    let original=source.recipes();
    let normal_words=if stable_normals&&!cylinders{Some(recipe_normals::append(original)?)}else{None};
    let words=normal_words.as_deref().unwrap_or(original);let bytes=words.len() as u64*4;
    if words.len()<=256||bytes>binding||static_bytes+bytes>budget{return Err("PROC4 per-model shared descriptors exceed GPU binding or budget".into());}
    palettes.push(upload(d,"Igor PROC4 shared recipes and palette",bytemuck::cast_slice(words)));
    static_bytes+=bytes;
   }
   let (spacing,counts)=source.upload(|level,pts,blocks,pal|{
    let mut emit=|pts:&[u32],blocks:&[crate::dense_points::Block],runs:&[spatial_lod::Run]|->Result<(),Error>{
    // Convert only the GPU copy after spatial repartition; existing cache and
    // exact AABB/point sequence are unchanged.
    let packed=if packed_segments{Some(bit_packed::pack_segments(pts,blocks)?)}else{None};
    let (pts,blocks)=if let Some((words,bounds))=&packed{
     segment_saved+=(pts.len()-words.len()) as u64*4;
     (words.as_slice(),bounds.as_slice())
    }else{(pts,blocks)};
    let bytes=pts.len() as u64*4+blocks.len() as u64*32;
    if static_bytes+bytes>budget||pts.len() as u64*4>binding||blocks.len() as u64*32>binding{return Err("point pages exceed device binding or budget".into());}
    if !procedural&&colors.len()==id*256{colors.extend_from_slice(pal);}
    if level==0{
     for block in blocks{
      bounds.add(Vec3::from_array(block.lo));
      bounds.add(Vec3::from_array(block.hi));
     }
    }
    while levels.len()<=level{levels.push(Vec::new());}
    levels[level].push(pages.len());
    let index=if !dirs.is_empty()&&blocks.len()>=MIN_INDEX_BLOCKS{Some(DirectionalIndex::build_fine(blocks,&dirs))}else{None};
    index_bytes+=index.as_ref().map_or(0,DirectionalIndex::bytes);
    if blocks.len()>limits.max_compute_workgroups_per_dimension as usize{return Err("PROC4 page exceeds dispatch dimension".into());}
    let page=pages.len();
    for run in runs{
     let sector=sectors.entry(run.cell).or_insert_with(spatial_lod::Sector::new);
     sector.bounds.merge(run.bounds);
     sector.levels[level].push(spatial_lod::Span{page,first:run.first,end:run.end,samples:run.samples});
    }
    pages.push(Page{points:upload(d,"Igor XYZ8 palette8",bytemuck::cast_slice(pts)),blocks:upload(d,"Igor point blocks",bytemuck::cast_slice(blocks)),n:blocks.len() as u32,model:id,index});
    static_bytes+=bytes;Ok(())
    };
    if spatial&&level<spatial_lod::LEVELS{
     let max_blocks=(limits.max_compute_workgroups_per_dimension as usize).min(16_384);
     let max_words=(binding/4).min(8_388_608) as usize;
     for p in spatial_lod::repack(pts,blocks,source.recipes(),max_blocks,max_words){emit(&p.words,&p.blocks,&p.runs)?;}
    }else{emit(pts,blocks,&[])?;}
    Ok(())
   })?;
   if prebuilt{
    // Retire one model's upload staging before allocating the next.
    let submission=q.submit([]);
    d.poll(wgpu::PollType::Wait{submission_index:Some(submission),timeout:None})?;
   }
   if spatial{eprintln!("Igor spatial LOD model {id}: {} sectors",sectors.len());}
   templates.push(Template{levels,counts,spacing,bounds,sectors:sectors.into_values().collect()});
  }
  eprintln!("Igor forest PROC{}: {} models, {} pages, {:.1} MiB static",if procedural{4}else{0},templates.len(),pages.len(),static_bytes as f64/1048576.0);
  eprintln!("Igor IDX{index_mode}: {:.1} MiB CPU lookup tables",index_bytes as f64/1048576.0);
  if packed_jobs{eprintln!("Igor packed jobs active: {} -> {} bytes",size_of::<Job>(),size_of::<bit_packed::PackedJob>());}
  if packed_segments{eprintln!("Igor packed segments active: 12 -> 8 bytes, {:.1} MiB GPU page data saved",segment_saved as f64/1048576.0);}
  if !procedural{palettes.push(upload(d,"Igor point palettes",bytemuck::cast_slice(&colors)));}
  let sun_depth=buf(d,"Igor point sun maps",shadow_bytes,wgpu::BufferUsages::STORAGE);
  let c=wgpu::ShaderStages::COMPUTE;
  let storage=|read_only|buffer_binding(wgpu::BufferBindingType::Storage{read_only},false,0);
  let layout=d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor{label:Some("Igor point compute"),entries:&[
   entry(0,c,buffer_binding(wgpu::BufferBindingType::Uniform,true,size_of::<Params>() as u64)),
   entry(1,c,storage(true)),entry(2,c,storage(true)),entry(3,c,storage(true)),entry(4,c,storage(false)),
   entry(5,c,storage_texture(wgpu::TextureFormat::Rgba8Unorm)),entry(6,c,storage(true)),entry(7,c,storage(false)),entry(8,c,storage_texture(wgpu::TextureFormat::R32Float)),
   entry(9,c,storage(true)),entry(10,c,wgpu::BindingType::Texture{sample_type:wgpu::TextureSampleType::Float{filterable:true},view_dimension:wgpu::TextureViewDimension::D2Array,multisampled:false}),entry(11,c,wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),entry(12,c,storage(true)),
  ]});
  let pl=d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor{label:Some("Igor point compute layout"),bind_group_layouts:&[Some(&layout)],immediate_size:0});
  let shader=d.create_shader_module(wgpu::ShaderModuleDescriptor{label:Some("Igor packed point shader"),source:wgpu::ShaderSource::Wgsl(point_shader(include_str!("point_forest.wgsl"),packed_jobs,packed_segments,cylinders,native_cylinders).into())});
  let mut compute:Vec<wgpu::ComputePipeline>=["clear","depth","depth1","depth2","depth3","owner","hiz_fine","hiz_coarse","resolve","resolve_smooth","shadow_clear","shadow_paint","cull_jobs"].into_iter().map(|name|d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor{label:Some(name),layout:Some(&pl),module:&shader,entry_point:Some(name),compilation_options:Default::default(),cache:None})).collect();
  // No unsupported shader is compiled on devices without the native feature.
  let requested=env("IGOR_FOREST_FUSED",0u32)!=0;
  let fused=requested&&procedural&&d.features().contains(wgpu::Features::SHADER_INT64|wgpu::Features::SHADER_INT64_ATOMIC_ALL_OPS);
  if native_cylinders&&!fused{return Err("native DNA requires fused 64-bit point reduction".into());}
  if requested&&!fused{eprintln!("Igor fused Depth+Owner unavailable: PROC4 and native int64 atomics required; using separate passes");}
  if fused{
   // Reuse the exact geometry and density code from the baseline module.
   // The separate entry points bind the packed keys in place of the shadow
   // map at binding 7, so no additional storage binding limit is needed.
   let common=include_str!("point_forest.wgsl");
   let (prefix,_)=common.split_once("fn sun_right()").expect("camera common prefix");
   let (_,density)=common.split_once("fn near_density(").expect("camera density");
   let (density,_)=density.split_once("fn paint(").expect("camera paint");
   let prefix=prefix.replace("var<storage,read_write> sun_depth:array<atomic<u32>>;","var<storage,read_write> fused_keys:array<atomic<u64>>;");
   let source=format!("{prefix}fn near_density({density}\n{}",include_str!("point_fused.wgsl"));
   let module=d.create_shader_module(wgpu::ShaderModuleDescriptor{label:Some("Igor fused depth owner"),source:wgpu::ShaderSource::Wgsl(point_shader(&source,packed_jobs,packed_segments,cylinders,native_cylinders).into())});
   let names=if compact{&["fused_paint","fused_unpack","fused_native_far","fused_native_demand","compact_hiz_fine","compact_repair_mask","compact_uv_repair"][..]}else if native_cylinders&&env("IGOR_DNA_INVERSE",0u32)!=0&&env("IGOR_DNA_STRAIGHT",0u32)==1{&["fused_paint","fused_unpack","fused_native_far","fused_inverse_paint"][..]}else if native_cylinders&&env("IGOR_DNA_FAIR_BUDGET",1u32)!=0{&["fused_paint","fused_unpack","fused_native_far","fused_native_demand"][..]}else if native_cylinders{&["fused_paint","fused_unpack","fused_native_far"][..]}else{&["fused_paint","fused_unpack"][..]};
   for &name in names{
    compute.push(d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor{label:Some(name),layout:Some(&pl),module:&module,entry_point:Some(name),compilation_options:Default::default(),cache:None}));
   }
   eprintln!("Igor fused Depth+Owner active (exact 64-bit winner)");
  }
  let f=wgpu::ShaderStages::FRAGMENT;
  let uniform_entry=entry(2,f,buffer_binding(wgpu::BufferBindingType::Uniform,false,size_of::<Params>() as u64));
  let composite_entries=if compact{vec![entry(0,f,buffer_binding(wgpu::BufferBindingType::Storage{read_only:true},false,8)),uniform_entry]}
   else{vec![entry(0,f,texture_binding()),entry(1,f,texture_binding()),uniform_entry]};
  let composite_layout=d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor{label:Some("Igor point composite"),entries:&composite_entries});
  let composite_pl=d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor{label:None,bind_group_layouts:&[Some(&composite_layout)],immediate_size:0});
  let composite_shader=d.create_shader_module(wgpu::ShaderModuleDescriptor{label:Some("Igor point depth composite"),source:wgpu::ShaderSource::Wgsl(composite_source(compact).into())});
  let stride=(size_of::<Params>() as u64).div_ceil(u64::from(limits.min_uniform_buffer_offset_alignment).max(1))*u64::from(limits.min_uniform_buffer_offset_alignment).max(1);
  let screen=if screen_on{
   let renderer=point_screen::ScreenRenderer::new(d,models)?;
   static_bytes+=renderer.static_bytes();
   if static_bytes>budget{return Err("DNA screen static buffers exceed GPU budget".into());}
   Some(renderer)
  }else{None};
  let radius=if screen_on{0}else if native_cylinders{
   if compact&&temporal_layers(){env("IGOR_DNA_GUARD_PX",16u32).min(32)}else{0}
  }else{env("IGOR_SPLAT_RADIUS",2u32).min(12)};
  Ok(Self{pages,templates,palettes,sun_depth,materials,atlas,atlas_sampler,alpha_masks,procedural,submitted:[0;128],dirs,index_mode,adaptive:false,work:PointWork::default(),receiver:crate::shadow_receiver::Receiver::new(d),shadow_cache:None,fused,packed_jobs,stable_normals,native_cylinders,compact,screen,temporal:(compact&&env("IGOR_DNA_TEMPORAL",0u32)!=0).then(||TemporalPipeline::new(d)),temporal_frame:None,layout,composite_layout,composite_pl,composite_shader,pipelines:HashMap::new(),compute,targets:None,stride,static_bytes,budget,radius})
 }
 fn ensure_targets(&mut self,d:&wgpu::Device,w:u32,h:u32,jobs:u64,uniforms:u64,mark_bytes:u64)->Result<(),Error>{
  let r=self.radius;
  if self.targets.as_ref().is_some_and(|t|t.width==w&&t.height==h&&t.radius==r&&t.job_capacity>=jobs&&t.uniform_capacity>=uniforms&&t.mark_capacity>=mark_bytes){return Ok(());}
  let min_job=if self.packed_jobs{size_of::<bit_packed::PackedJob>()}else{size_of::<Job>()};
  let jb=jobs.max(min_job as u64).next_power_of_two();let ub=uniforms.max(self.stride).next_power_of_two();
  let mark_capacity=if mark_bytes==0{0}else{mark_bytes.next_power_of_two()};
  let centers=u64::from(w+2*r)*u64::from(h+2*r);
  let normal_bytes=if self.stable_normals&&!self.compact{centers*4}else{0};
  let pb=pixel_bytes(w,h,r)-(if self.compact{centers*8}else{0})+normal_bytes+mark_capacity;
  let uv_bytes=self.compact&&self.temporal.is_some()&&(temporal_uv_repair()||temporal_layers());
  let fused_bytes=if self.fused{centers*if uv_bytes||(self.stable_normals&&!self.compact){16}else{8}}else{0};
  let output_bytes=if self.compact{8}else{u64::from(w)*u64::from(h)*8};
  let history_bytes=if self.temporal.is_some(){fused_bytes+size_of::<TemporalUniform>() as u64}else{0};
  if pb.max(jb).max(fused_bytes)>d.limits().max_storage_buffer_binding_size as u64||ub>d.limits().max_buffer_size||self.static_bytes+jb+ub+pb+fused_bytes+output_bytes+history_bytes>self.budget{return Err("point frame buffers exceed device or GPU budget".into());}
  let jobs=buf(d,"Igor frame point jobs",jb,wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_DST);
  let uniform=buf(d,"Igor point parameters",ub,wgpu::BufferUsages::UNIFORM|wgpu::BufferUsages::COPY_DST);
  let pixels=buf(d,"Igor point depth owner Hi-Z",pb,wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_DST|wgpu::BufferUsages::COPY_SRC);
  // Preserve same-size temporal resources across scratch capacity changes.
  let previous=self.targets.as_ref().filter(|t|self.temporal.is_some()&&t.temporal.is_some()&&t.width==w&&t.height==h&&t.radius==r);
  let preserved=previous.is_some();
  let fused_keys=if let Some(t)=previous{t.fused_keys.clone()}else{
   self.fused.then(||buf(d,"Igor packed 64-bit winners",fused_bytes,wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_DST|wgpu::BufferUsages::COPY_SRC))
  };
  let temporal=if let Some(t)=previous{t.temporal.clone()}else{
   self.temporal.as_ref().map(|t|t.targets(d,fused_keys.as_ref().expect("temporal winner buffer"),fused_bytes))
  };
  let (tw,th)=if self.compact{(1,1)}else{(w,h)};
  let image=tex(d,tw,th,wgpu::TextureFormat::Rgba8Unorm);
  let depth=tex(d,tw,th,wgpu::TextureFormat::R32Float);
  let uniform_binding=||wgpu::BindingResource::Buffer(wgpu::BufferBinding{buffer:&uniform,offset:0,size:wgpu::BufferSize::new(size_of::<Params>() as u64)});
  let make_binds=|light_or_keys:&wgpu::Buffer|self.pages.iter().map(|page|d.create_bind_group(&wgpu::BindGroupDescriptor{label:None,layout:&self.layout,entries:&[
   wgpu::BindGroupEntry{binding:0,resource:uniform_binding()},
   wgpu::BindGroupEntry{binding:1,resource:page.points.as_entire_binding()},
   wgpu::BindGroupEntry{binding:2,resource:page.blocks.as_entire_binding()},
   wgpu::BindGroupEntry{binding:3,resource:self.palettes[if self.procedural{page.model}else{0}].as_entire_binding()},
   wgpu::BindGroupEntry{binding:4,resource:pixels.as_entire_binding()},
   wgpu::BindGroupEntry{binding:5,resource:wgpu::BindingResource::TextureView(&image)},
   wgpu::BindGroupEntry{binding:6,resource:jobs.as_entire_binding()},
   wgpu::BindGroupEntry{binding:7,resource:light_or_keys.as_entire_binding()},
   wgpu::BindGroupEntry{binding:8,resource:wgpu::BindingResource::TextureView(&depth)},
   wgpu::BindGroupEntry{binding:9,resource:self.materials.as_entire_binding()},
   wgpu::BindGroupEntry{binding:10,resource:wgpu::BindingResource::TextureView(&self.atlas)},
   wgpu::BindGroupEntry{binding:11,resource:wgpu::BindingResource::Sampler(&self.atlas_sampler)},
   wgpu::BindGroupEntry{binding:12,resource:self.alpha_masks.as_entire_binding()},
  ]})).collect::<Vec<_>>();
  let binds=make_binds(&self.sun_depth);
  let fused_binds=fused_keys.as_ref().map_or_else(Vec::new,|keys|make_binds(keys));
  let present=if self.compact{
   let keys=fused_keys.as_ref().expect("compact DNA winner buffer");
   d.create_bind_group(&wgpu::BindGroupDescriptor{label:None,layout:&self.composite_layout,entries:&[
    wgpu::BindGroupEntry{binding:0,resource:keys.as_entire_binding()},
    wgpu::BindGroupEntry{binding:2,resource:uniform_binding()},
   ]})
  }else{d.create_bind_group(&wgpu::BindGroupDescriptor{label:None,layout:&self.composite_layout,entries:&[
   wgpu::BindGroupEntry{binding:0,resource:wgpu::BindingResource::TextureView(&image)},
   wgpu::BindGroupEntry{binding:1,resource:wgpu::BindingResource::TextureView(&depth)},
   wgpu::BindGroupEntry{binding:2,resource:uniform_binding()},
  ]})};
  if self.compact{eprintln!("Igor compact DNA: {} winner bytes, {} hierarchy/counter bytes, no full-screen resolve textures or shadow maps",fused_bytes,pb);}
  if !preserved{self.temporal_frame=None;}
  self.targets=Some(Targets{temporal,width:w,height:h,radius:r,job_capacity:jb,uniform_capacity:ub,mark_capacity,pixels,jobs,uniform,binds,fused_keys,fused_binds,present});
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
 pub fn prepare(&mut self,d:&wgpu::Device,q:&wgpu::Queue,encoder:&mut wgpu::CommandEncoder,key:PipelineKey,regions:&[PointRegion<'_>],view:PointView,time:f32,mut profile:impl FnMut(&mut wgpu::CommandEncoder,&'static str,&mut dyn FnMut(&mut wgpu::CommandEncoder)))->Result<Stats,Error>{
  let plan_start=std::time::Instant::now();
  self.work=PointWork{index_mode:self.index_mode,..Default::default()};
  self.receiver.disable();
  let Some(first)=regions.first() else{self.temporal_frame=None;return Ok(Stats::default());};
  let cam=view.camera;let w=cam.width;let h=cam.height;
  let clip=view.clip_from_view;
  let near_plane=clip.w_axis.z;
  let focal=h as f32/(2.0*clip.y_axis.y.recip());
  let aspect=w as f32/h as f32;
  // Match V4's single focal length when the projection and viewport have the same aspect.
  let focal_x=if (clip.x_axis.x*aspect-clip.y_axis.y).abs()<=2.0*f32::EPSILON*clip.y_axis.y{
   focal
  }else{w as f32/(2.0*clip.x_axis.x.recip())};
  // The host matrix uses view -Z forward and the screen has +Y down.
  let pixel_offset=[-clip.z_axis.x*w as f32*0.5,clip.z_axis.y*h as f32*0.5];
  let wind_on=env("IGOR_WIND",1u32)!=0;
  let wind_strength=env("IGOR_WIND_STRENGTH",0.18f32).clamp(0.0,1.0);
  let gust_strength=env("IGOR_WIND_GUST",0.65f32).clamp(0.0,2.0);
  let flutter=env("IGOR_WIND_LEAF",0.035f32).clamp(0.0,0.25);
  let wind_margin=if wind_on{wind_strength*(1.0+gust_strength)*1.35+flutter+0.002}else{0.0};
  let wind_dir=Vec3::new(0.9,0.0,0.35).normalize();
  let sun=cam.sun_direction.normalize_or(Vec3::Y);
  let lighting=env("IGOR_LIGHTING",1u32)!=0;
  let shadow_on=!self.compact&&lighting&&env("IGOR_SHADOWS",1u32)!=0&&sun.y>0.03&&sun.y.abs()<0.99999;
  let ao=env("IGOR_AO",1u32)!=0;
  let spans=[96.0f32,384.0];
  let sun_r=Vec3::Y.cross(sun).normalize_or(Vec3::X);let sun_u=sun.cross(sun_r);
  let ref_anchor=DVec3::from_array(first.anchor);
  let ref_from_world=DQuat::from_array(first.rotation).conjugate();
  let eye=DVec3::from_array(view.eye);
  let eye_in_chunk=(ref_from_world*(eye-ref_anchor)).as_vec3();
  // IMAGE_ONLY deliberately branches before chunks, candidates, LODs,
  // full scene hash, repair groups, job uploads and all DNA passes.
  // Immutable complete anchor; never refresh it because of motion.
  let image_only=self.compact&&self.temporal.is_some()&&!wind_on&&temporal_image_only();
  let image_scene=image_only.then(||image_scene_signature(regions));
  if image_only{
   let pose=TemporalPose{eye,forward:cam.forward,right:cam.right,up:cam.up,
    projection:[focal_x,focal,pixel_offset[0],pixel_offset[1]],
    size:[w+2*self.radius,h+2*self.radius],near:near_plane};
   let compatible=self.targets.as_ref().is_some_and(|t|
    t.width==w&&t.height==h&&t.radius==self.radius&&t.temporal.is_some()&&t.fused_keys.is_some());
   let old=self.temporal_frame.filter(|f|compatible&&f.image_scene==image_scene
    &&f.key.size==pose.size&&f.key.projection==pose.projection&&f.key.near==pose.near);
   if let Some(frame)=old{
    let moving=frame.last!=pose;
    let settle=env("IGOR_DNA_SETTLE_MS",120u64).min(2000);
    // Allow a single full geometry refresh after a genuine stop.
    // Zero disables the delay, not the motion-only path.
    if moving||frame.age==0||frame.last_motion.elapsed().as_millis()<u128::from(settle){
     self.pipeline(d,key);
     let target=self.targets.as_ref().unwrap();
     let p=Params{
      eye_near:eye_in_chunk.extend(near_plane).to_array(),
      forward:cam.forward.extend(0.0).to_array(),right:cam.right.extend(focal_x).to_array(),up:cam.up.extend(1.0).to_array(),
      screen:[w as f32,h as f32,focal,0.0],
      flags:[0,0,self.radius,u32::from(env("IGOR_DNA_IMAGE_GAP",0u32)!=0&& (moving||frame.age>0))],
      wind:[wind_dir.x,wind_dir.z,if native_view(){ref_anchor.length() as f32}else{0.0},env("IGOR_FOG_DENSITY",0.0018f32).clamp(0.0,0.03)],
      sun:sun.extend(0.0).to_array(),shadow0:[0.0;4],shadow1:[0.0;4],
      lighting:[lighting as u32 as f32,ao as u32 as f32,0.0,4.0],
      atmosphere:[cam.exposure_scale,0.0,pixel_offset[0],pixel_offset[1]],
      viewport:[view.viewport_origin[0] as f32,view.viewport_origin[1] as f32,0.0,0.0],
     };
     q.write_buffer(&target.uniform,0,bytemuck::bytes_of(&p));
     encoder.clear_buffer(&target.pixels,0,Some(16));
     let mut dispatches=0;
     if moving{
      let pipe=self.temporal.as_ref().unwrap();
      let t=target.temporal.as_ref().unwrap();
      let keys=target.fused_keys.as_ref().unwrap();
      let gather=pipe.gather.is_some();
      let stride=if gather{env("IGOR_DNA_IMAGE_STRIDE",1u32).clamp(1,2)}else{1};
      let mut u=temporal_uniform(frame.key,pose,ref_from_world,frame.age);
      u.size[3]=2u32|(u32::from(gather)<<2)|(u32::from(stride==2)<<3);
      q.write_buffer(&t.uniform,0,bytemuck::bytes_of(&u));
      encoder.clear_buffer(keys,0,None);
      profile(encoder,"igor_temporal_reproject",&mut |encoder|{
       let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor{label:Some("Igor IMAGE_ONLY scatter"),timestamp_writes:None});
       pass.set_pipeline(&pipe.pipe);pass.set_bind_group(0,&t.bind,&[]);
       pass.dispatch_workgroups(pose.size[0].div_ceil(8*stride),pose.size[1].div_ceil(8*stride),1);
      });
      dispatches+=1;
      if let Some(gather)=&pipe.gather{
       profile(encoder,"igor_temporal_image_gather",&mut |encoder|{
        let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor{label:Some("Igor IMAGE_ONLY gather"),timestamp_writes:None});
        pass.set_pipeline(gather);pass.set_bind_group(0,&t.bind,&[]);
        pass.dispatch_workgroups(pose.size[0].div_ceil(8),pose.size[1].div_ceil(8),1);
       });
       dispatches+=1;
      }
      self.temporal_frame=Some(TemporalFrame{last:pose,age:frame.age.saturating_add(1),
       last_motion:std::time::Instant::now(),..frame});
     }
     // Keep the anchor's submitted tree count and LODs for the HUD,
     // but all geometry/sample/traversal counters are zero on this path.
     self.work=PointWork{index_mode:self.index_mode,radius:self.radius,
      dispatches,plan_ms:plan_start.elapsed().as_secs_f32()*1000.0,..Default::default()};
     return Ok(frame.anchor_stats);
    }
    // Settling completed; fall through to build a fresh anchor, once.
   }else{
    // Do not let the hybrid path reuse an incompatible old anchor.
    self.temporal_frame=None;
   }
  }
  self.submitted.fill(0);
  let shadow_center=cam.forward*24.0;
  let chunk_shadow_center=eye_in_chunk+shadow_center;
  let centers=spans.map(|span|{let texel=span/SHADOW_RES as f32;shadow_center+sun_r*((chunk_shadow_center.dot(sun_r)/texel).round()*texel-chunk_shadow_center.dot(sun_r))+sun_u*((chunk_shadow_center.dot(sun_u)/texel).round()*texel-chunk_shadow_center.dot(sun_u))});
  let cull_start=std::time::Instant::now();
  let frustum_planes=|pad:f32|{
   let sx=w as f32*0.5+pad;
   let sy=h as f32*0.5+pad;
   [cam.right+cam.forward*((sx+pixel_offset[0])/focal_x),-cam.right+cam.forward*((sx-pixel_offset[0])/focal_x),
    cam.up+cam.forward*((sy-pixel_offset[1])/focal),-cam.up+cam.forward*((sy+pixel_offset[1])/focal)]
  };
  let planes=frustum_planes(self.radius as f32);
  let index_planes=frustum_planes((self.radius+2) as f32);
  let templates=&self.templates;
  // Split large regions as well as small ones; keep conservative bounds.
  let mut chunks=Vec::new();
  let chunk_size=if self.screen.is_some(){8}else{256};
  for (region_id,source) in regions.iter().enumerate(){
   for start in (0..source.region.placed.len()).step_by(chunk_size){
    chunks.push((region_id,start,(start+chunk_size).min(source.region.placed.len())));
   }
  }
  let mut candidates:Vec<Candidate>=parallel_chunks(&chunks,1,|_,chunks|{
   let mut candidates=Vec::new();
   for &(region_id,start,end) in chunks{
   let source=&regions[region_id];
   let world_rot=DQuat::from_array(source.rotation);
   let world_anchor=DVec3::from_array(source.anchor);
   // Rebase to the eye in f64 before adding model-space points in the shader.
   let rot64=ref_from_world*world_rot;
   let rot=rot64.as_quat().normalize();
   let trans=ref_from_world*(world_anchor-eye);
   let transform=|p:Vec3|(trans+rot64*p.as_dvec3()).as_vec3();
   let region_center=transform((source.region.bounds.lo+source.region.bounds.hi)*0.5);
   let region_extent=(source.region.bounds.hi-source.region.bounds.lo)*0.5;
   let region_extent=(rot*Vec3::X).abs()*region_extent.x+(rot*Vec3::Y).abs()*region_extent.y+(rot*Vec3::Z).abs()*region_extent.z+Vec3::splat(wind_margin+0.002);
   let region_visible=region_center.dot(cam.forward)+region_extent.dot(cam.forward.abs())>near_plane&&planes.iter().all(|p|region_center.dot(*p)+region_extent.dot(p.abs())>=0.0);
   let region_shadow=shadow_on&&(0..2).any(|k|{let delta=region_center-centers[k];delta.dot(sun_r).abs()<=spans[k]*0.5+region_extent.dot(sun_r.abs())&&delta.dot(sun_u).abs()<=spans[k]*0.5+region_extent.dot(sun_u.abs())});
   if !region_visible&&!region_shadow{continue;}
   for tree in &source.region.placed[start..end]{
    let model=source.region.models[tree.model];
    let (s,c)=(tree.instance.rotation[1],tree.instance.rotation[0]);
    let rotation=rot*Quat::from_rotation_y(s.atan2(c));
    let translation=transform(Vec3::from_slice(&tree.instance.translation));
    let scale=tree.instance.translation[3];
    let mut lo=Vec3::splat(f32::INFINITY);let mut hi=Vec3::splat(f32::NEG_INFINITY);
    for p in templates[model].bounds.corners(){let p=(rotation*p)*scale+translation;lo=lo.min(p);hi=hi.max(p);}
    let center=(lo+hi)*0.5;let extent=(hi-lo)*0.5+Vec3::splat(0.001);
    let expanded=extent+Vec3::splat(wind_margin);
    let near=(center.dot(cam.forward)-extent.dot(cam.forward.abs())).max(near_plane);
    if Vec3::ZERO.clamp(lo-Vec3::splat(wind_margin),hi+Vec3::splat(wind_margin)).length_squared()>cam.forest_band[1]*cam.forest_band[1]{continue;}
    let visible=center.dot(cam.forward)+expanded.dot(cam.forward.abs())>near_plane&&planes.iter().all(|p|center.dot(*p)+expanded.dot(p.abs())>=0.0);
    let shadow_candidate=shadow_on&&(0..2).any(|k|{let delta=center-centers[k];delta.dot(sun_r).abs()<=spans[k]*0.5+expanded.dot(sun_r.abs())&&delta.dot(sun_u).abs()<=spans[k]*0.5+expanded.dot(sun_u.abs())});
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
    candidates.push(Candidate{model,translation,rotation,scale,lo,hi,near,motion,visible,sector_lo:region_center-region_extent,sector_hi:region_center+region_extent});
   }
  }
   candidates
  }).into_iter().flatten().collect();
  // Keep owner IDs in placement order. Bound streamed views to V4's owner encoding.
  if candidates.len()>65535{
   candidates.sort_unstable_by(|a,b|a.near.total_cmp(&b.near));
   candidates.truncate(65535);
  }
  let cull_ms=cull_start.elapsed().as_secs_f32()*1000.0;
  if self.screen.is_some(){
   let p=Params{
    eye_near:eye_in_chunk.extend(near_plane).to_array(),forward:cam.forward.extend(0.0).to_array(),
    right:cam.right.extend(focal_x).to_array(),up:cam.up.extend(1.0).to_array(),
    screen:[w as f32,h as f32,focal,0.0],flags:[0;4],
    wind:[wind_dir.x,wind_dir.z,if native_view(){ref_anchor.length() as f32}else{0.0},env("IGOR_FOG_DENSITY",0.0018f32).clamp(0.0,0.03)],
    sun:sun.extend(0.0).to_array(),shadow0:[0.0;4],shadow1:[0.0;4],
    lighting:[lighting as u32 as f32,ao as u32 as f32,0.0,4.0],
    atmosphere:[cam.exposure_scale,0.0,pixel_offset[0],pixel_offset[1]],
    viewport:[view.viewport_origin[0] as f32,view.viewport_origin[1] as f32,0.0,0.0],
   };
   let plan=self.screen.as_ref().unwrap().plan(&candidates,&p)?;
   self.ensure_targets(d,w,h,0,self.stride,0)?;
   self.pipeline(d,key);
   let target=self.targets.as_ref().unwrap();
   let extra_budget=self.budget.saturating_sub(self.static_bytes)
    .saturating_sub(target.pixels.size()+target.jobs.size()+target.uniform.size()+target.fused_keys.as_ref().unwrap().size()+8);
   self.screen.as_mut().unwrap().encode(d,q,encoder,target,&self.materials,&self.atlas,&self.atlas_sampler,&self.alpha_masks,&p,&plan,extra_budget,&mut profile)?;
   let mut stats=Stats::default();
   for instance in &plan.instances{
    let model=instance.info[1] as usize;
    self.submitted[model]+=1;
    stats.levels[0]+=1;
   }
   self.work=PointWork{index_mode:self.index_mode,workers:planner_workers(),cull_ms,
    baseline:plan.refs,kept:plan.refs,scheduled:plan.node_upper,dispatches:1,
    plan_ms:plan_start.elapsed().as_secs_f32()*1000.0,..Default::default()};
   return Ok(stats);
  }
  let index_start=std::time::Instant::now();
  let mut stats=Stats::default();
  let lod=std::env::var("IGOR_FOREST_LOD").as_deref()!=Ok("0");
  let step=env("IGOR_FOREST_PIXEL_STEP",0.8f32).clamp(0.1,4.0);
  let budget=env("IGOR_POINT_BUDGET",20_000_000u64);
   // Exact integer representation in the existing native-only uniform.
   let native_budget=if budget==0{4_000_000}else{budget.min(16_000_000)};
  let shadow_step=env("IGOR_SHADOW_PIXEL_STEP",0.9f32).clamp(0.5,3.0);
  // Experimental camera-only thinning beyond the existing Depth 3 boundary.
  let far_stride=env("IGOR_FOREST_FAR_STRIDE",1u32).clamp(1,32);
  // Optional additional thinning for the most distant camera jobs only.
  let horizon_stride=env("IGOR_FOREST_HORIZON_STRIDE",far_stride).clamp(far_stride,32);
  let horizon_start=env("IGOR_FOREST_HORIZON_START",1024.0f32).clamp(128.0,2000.0);
  let smooth=!self.native_cylinders&&env("IGOR_POINT_SMOOTH",1u32)!=0;
  let far_bands=self.fused&&env("IGOR_FOREST_FAR_BANDS",0u32)!=0;
  let mut visible_ids:Vec<_>=candidates.iter().enumerate().filter_map(|(id,t)|t.visible.then_some(id)).collect();
  visible_ids.sort_unstable_by(|&a,&b|candidates[a].near.total_cmp(&candidates[b].near));
  let mut work=PointWork{index_mode:self.index_mode,workers:planner_workers(),cull_ms,sample_budget:if self.native_cylinders{native_budget}else{budget},radius:self.radius,smooth,..Default::default()};
  let mut plans=vec![None;candidates.len()];
  let mut spatial_plans:Vec<Option<Vec<(usize,RangeSet)>>>=vec![None;candidates.len()];
  let mut load=0u64;
  for id in visible_ids{
   let t=&candidates[id];let m=&self.templates[t.model];
   let spacing=m.spacing*t.scale*focal/t.near;
   let level=if lod{(step/spacing.max(0.000001)).log2().floor().max(0.0) as usize}else{0};
   let level=level.min(m.levels.len()-1);
   let samples=m.counts[level] as u64;
   // V4 keeps the selected LOD and applies at most one half-density stride.
   let mut stride=1u32;
   if !self.native_cylinders&&lod&&t.near>=16.0&&budget!=0&&work.selected.saturating_add(samples)>budget{
    stride=2;
    work.half_stride+=1;
   }
   // Reuse the same deterministic sample subset in depth, seed and owner.
   // Shadows use their own jobs with stride=1, and near trees are unchanged.
   if !self.native_cylinders{
    if t.near>=horizon_start{stride=stride.max(horizon_stride);}
    else if t.near>=128.0{stride=stride.max(far_stride);}
   }
   work.requested+=samples;
   // Only the expensive near/high-detail trees use mixed sector LODs.
   // Each recipe belongs to exactly one sector at every stored level.
   if lod&&level<=3&&t.near<48.0&&!m.sectors.is_empty(){
    let mut by_page=BTreeMap::<usize,Vec<(u32,u32)>>::new();
    let mut selected=0u64;let mut blocks=0u64;
    for sector in &m.sectors{
     let c=(sector.bounds.lo+sector.bounds.hi)*0.5;
     let e=(sector.bounds.hi-sector.bounds.lo)*0.5*t.scale;
     let center=t.rotation*c*t.scale+t.translation;
     let extent=(t.rotation*Vec3::X).abs()*e.x+(t.rotation*Vec3::Y).abs()*e.y+(t.rotation*Vec3::Z).abs()*e.z+Vec3::splat(wind_margin+0.002);
     if center.dot(cam.forward)+extent.dot(cam.forward.abs())<=near_plane||index_planes.iter().any(|p|center.dot(*p)+extent.dot(p.abs())<0.0){continue;}
     let near=(center.dot(cam.forward)-extent.dot(cam.forward.abs())).max(near_plane);
     let distance=Vec3::ZERO.clamp(center-extent,center+extent).length();
     let spacing=m.spacing*t.scale*focal/near;
     let desired=if distance<=3.0{level}else{((step/spacing.max(0.000001)).log2().floor().max(0.0) as usize).max(level)};
     let mut chosen=desired.min(spatial_lod::LEVELS-1).min(m.levels.len()-1);
     while chosen>0&&sector.levels[chosen].is_empty(){chosen-=1;}
     for span in &sector.levels[chosen]{
      by_page.entry(span.page).or_default().push((span.first,span.end));
      selected+=span.samples.div_ceil(u64::from(stride));blocks+=u64::from(span.end-span.first);
     }
    }
    let mut ranges=Vec::new();
    for (page,mut intervals) in by_page{
     intervals.sort_unstable();
     let mut merged:Vec<(u32,u32)>=Vec::new();
     for (a,b) in intervals{
      if let Some(last)=merged.last_mut().filter(|last|last.1==a){last.1=b;}else{merged.push((a,b));}
     }
     for part in merged.chunks(4){ranges.push((page,RangeSet::exact(part)));}
    }
    spatial_plans[id]=Some(ranges);
    work.selected+=selected;load+=blocks;
   }else{
    work.selected+=samples.div_ceil(u64::from(stride));
    load+=m.levels[level].iter().map(|&p|u64::from(self.pages[p].n)).sum::<u64>();
   }
   self.submitted[t.model]+=1;
   let band=if t.near<16.0{0}else if t.near<48.0{1}else if t.near<128.0{2}else{3};
   stats.levels[if level==0{0}else if level<=3{1}else{2}]+=1;
   work.lods[level.min(31)]+=1;
   plans[id]=Some((level,stride,band));
  }
  // V4 switches seed traversal using the pre-index block count of the chosen LODs.
  let seed_on=env("IGOR_SEED_ON_BLOCKS",500_000u64).max(1);
  let seed_off=env("IGOR_SEED_OFF_BLOCKS",350_000u64).min(seed_on);
  self.adaptive=self.index_mode==4&&if self.adaptive{load>=seed_off}else{load>=seed_on};
  let seed_mode=!self.native_cylinders&&(self.index_mode==3||self.adaptive);
  let shadow_index=env("IGOR_SHADOW_INDEX",1u32)!=0&&self.index_mode!=0;
  let pages=&self.pages;let templates=&self.templates;let dirs=&self.dirs;
  let parts=parallel_chunks(&candidates,128,|offset,part|{
   let mut groups=BTreeMap::<(usize,u32,bool),Vec<Job>>::new();
   let mut shadows=BTreeMap::<(usize,u32,bool),Vec<Job>>::new();
   let mut work=PointWork::default();
   for (local_id,t) in part.iter().enumerate(){
   let id=offset+local_id;
   let m=&templates[t.model];
   let job=|ranges:RangeSet,band:u32,stride:u32|{
    let (range_starts,range_ends,n)=ranges.packed();
    Job{origin_scale:t.translation.extend(t.scale).to_array(),lo:t.lo.to_array(),_pad0:0,hi:t.hi.to_array(),n,_pad1:0,stride,band,pad:id as u32|((t.model as u32)<<16),wind:t.motion,rotation:t.rotation.to_array(),range_starts,range_ends,sector_lo:t.sector_lo.extend(0.0).to_array(),sector_hi:t.sector_hi.extend(0.0).to_array()}
   };
   if let Some((level,stride,band))=plans[id]{
    // Keep the 2-bit shader band unchanged; only the dispatch stage changes.
    let stage_band=if far_bands&&band==3{if t.near>=1024.0{6}else if t.near>=512.0{5}else if t.near>=256.0{4}else{3}}else{band};
    if let Some(spatial)=&spatial_plans[id]{
     let seed_dir=if seed_mode&&!dirs.is_empty(){Some(directional_index::nearest_direction(t.rotation.conjugate()*(-cam.forward),dirs))}else{None};
     for &(page,ranges) in spatial{
      let pg=&pages[page];work.baseline+=u64::from(ranges.packed().2);
      let (seed,rest)=match (&pg.index,seed_dir){(Some(index),Some(dir))=>index.split_seed(ranges,dir),_=>(RangeSet::EMPTY,ranges)};
      for (is_seed,ranges) in [(true,seed),(false,rest)]{
       let j=job(ranges,band,stride);if j.n==0{continue;}
       work.kept+=u64::from(j.n);if is_seed{work.seed_blocks+=u64::from(j.n);}
       groups.entry((page,stage_band,is_seed)).or_default().push(j);
      }
     }
    }else{
    let indexed=m.levels[level].iter().any(|&p|pages[p].index.is_some());
    let local=if indexed{directional_index::local_planes(t.translation,t.rotation,t.scale,[Vec3::ZERO;4],index_planes,t.motion,dirs)}else{None};
    let seed_dir=if indexed&&seed_mode{Some(directional_index::nearest_direction(t.rotation.conjugate()*(-cam.forward),dirs))}else{None};
    for &page in &m.levels[level]{
     let pg=&pages[page];work.baseline+=u64::from(pg.n);
     let ranges=match (&pg.index,local.as_ref()){(Some(index),Some(local))=>index.select_ranges(local,dirs),_=>RangeSet::single(0,pg.n)};
     let (seed,rest)=match (&pg.index,seed_dir){(Some(index),Some(dir))=>index.split_seed(ranges,dir),_=>(RangeSet::EMPTY,ranges)};
     for (is_seed,ranges) in [(true,seed),(false,rest)]{
      let j=job(ranges,band,stride);if j.n==0{continue;}
      work.kept+=u64::from(j.n);if is_seed{work.seed_blocks+=u64::from(j.n);}
      groups.entry((page,stage_band,is_seed)).or_default().push(j);
     }
    }
    }
   }
   if shadow_on{
    let center=(t.lo+t.hi)*0.5;let extent=(t.hi-t.lo)*0.5+Vec3::splat(0.001+wind_margin);
    for k in 0..2{
     let delta=center-centers[k];
     if delta.dot(sun_r).abs()>spans[k]*0.5+extent.dot(sun_r.abs())||delta.dot(sun_u).abs()>spans[k]*0.5+extent.dot(sun_u.abs()){continue;}
     let texel=spans[k]/SHADOW_RES as f32;
     let level=((texel*shadow_step/(m.spacing*t.scale).max(0.000001)).log2().floor().max(0.0) as usize).min(m.levels.len()-1);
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
  let pose=TemporalPose{eye,forward:cam.forward,right:cam.right,up:cam.up,
   projection:[focal_x,focal,pixel_offset[0],pixel_offset[1]],size:[w+2*self.radius,h+2*self.radius],near:near_plane};
  let temporal_on=self.temporal.is_some()&&!wind_on&&(self.radius==0||temporal_layers());
  let temporal_scene_id=if temporal_on{temporal_scene(regions,native_budget,env("IGOR_DNA_PIXEL_STEP",0.8f32).clamp(0.15,4.0),lod)}else{0};
  let recurrent=temporal_on&&env("IGOR_DNA_RECURRENT",0u32)!=0;
  let layers_active=recurrent&&temporal_layers();
  // A descriptor is only unique within one model and instance. Restrict
  // this first experiment to a scene with exactly one placed tree.
  let uv_active=recurrent&&temporal_uv_repair()&&candidates.len()==1
   &&regions.iter().map(|r|r.region.placed.len()).sum::<usize>()==1;
  let recurrent_old=self.temporal_frame.filter(|f|recurrent&&f.scene==temporal_scene_id
   &&f.last.size==pose.size&&f.last.projection==pose.projection&&f.last.near==pose.near);
  // A recurrent scatter is lossy: when several samples collide, all but
  // the depth winner disappear from history. Never use that diminished
  // image as the sole source of another scatter in anchored mode.
  let anchored=recurrent&&env("IGOR_DNA_ANCHOR",1u32)!=0;
  let near_visible=candidates.iter().filter(|t|t.visible).map(|t|t.near).fold(f32::INFINITY,f32::min);
  let angle=env("IGOR_DNA_ANCHOR_ANGLE",10.0f32).clamp(1.0,45.0).to_radians().cos();
  let shift_ratio=env("IGOR_DNA_ANCHOR_SHIFT",0.15f32).clamp(0.01,0.5);
  let shift=(near_visible*shift_ratio).clamp(0.12,4.0) as f64;
  let min_key_ms=env("IGOR_DNA_ANCHOR_MIN_MS",100u64).min(1000);
  let refresh_anchor=!image_only&&anchored&&recurrent_old.is_some_and(|f|f.last!=pose
   &&f.key_time.elapsed().as_millis()>=u128::from(min_key_ms)
   &&(f.key.eye.distance(pose.eye)>shift||f.key.forward.dot(pose.forward)<angle
      ||f.key.right.dot(pose.right)<angle||f.key.up.dot(pose.up)<angle));
  let recurrent_move=!refresh_anchor&&recurrent_old.is_some_and(|f|f.last!=pose);
  let settle_ms=env("IGOR_DNA_SETTLE_MS",120u64).min(2000);
  let recurrent_idle=recurrent_old.is_some_and(|f|f.last==pose&&
   (f.age==0||f.last_motion.elapsed().as_millis()<u128::from(settle_ms)));
  let mut repair_cursor=0usize;
  if recurrent_move{
   let safety=env("IGOR_DNA_MAX_TRAVERSAL",500_000u64);
   let limit=env("IGOR_DNA_REPAIR_TRAVERSAL",8192u64).clamp(128,65536);
   let limit=if safety==0{limit}else{limit.min(safety)};
   repair_cursor=repair_groups(&mut groups,recurrent_old.unwrap().cursor,limit);
   work.kept=groups.values().flatten().map(|j|u64::from(j.n)).sum();
   work.seed_blocks=0;
  }else if recurrent_idle{
   groups.clear();work.kept=0;work.seed_blocks=0;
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
  // Bound scheduled traversal, not merely the number of accepted sites.
  // Near domains can contain up to 128 parameter patches. Far dispatches
  // launch one lane per domain, rounded to the workgroup size.
  // Refuse the frame before any GPU submission rather than hang a desktop
  // or silently remove branches/instances. Zero explicitly opts out.
  let mut peel_capture=layers_active&&!recurrent_move&&!recurrent_idle&&!batches.is_empty();
  if self.native_cylinders{
   let limit=env("IGOR_DNA_MAX_TRAVERSAL",500_000u64);
   let units=batches.iter().map(|b|{
    let per_job=if b.band>=2{u64::from(b.width.div_ceil(128))*128}else{u64::from(b.width)*128};
    per_job.saturating_mul(u64::from(b.len))
   }).fold(0u64,u64::saturating_add);
   if limit!=0&&units>limit{
    return Err(format!("native DNA traversal safety limit: {units} scheduled lane/patch slots exceeds {limit}; reduce tree count or change camera").into());
   }
   // The extra geometry pass must fit the same traversal guard.
   if limit!=0&&units.saturating_mul(2)>limit{peel_capture=false;}
  }
  let peel_budget=if peel_capture{
   (native_budget*env("IGOR_DNA_HIDDEN_PERCENT",25u64).clamp(5,40)/100).min(1_000_000)
  }else{0};
  peel_capture=peel_capture&&peel_budget>0;
  // Each camera job owns a disjoint range of per-block depth-winner flags.
  let hierarchy=!self.compact&&env("IGOR_FOREST_HIERARCHY",0u32)!=0;
  let shared=env("IGOR_FOREST_SHARED_RECIPES",0u32)!=0;
  // Camera-only, opt-in expansion of existing procedural sampling domains.
  let near_density=env("IGOR_FOREST_NEAR_DENSITY",1u32).clamp(1,8);
  let far_smooth=if self.native_cylinders{0}else{env("IGOR_FOREST_FAR_SMOOTH",0u32).min(1)};
  let small_headers=env("IGOR_FOREST_SMALL_HEADERS",0u32).min(1);
  let live_z=if self.fused{env("IGOR_FOREST_LIVE_Z",0u32).min(1)}else{0};
  let shadow_basis=env("IGOR_FOREST_SHADOW_BASIS",0u32).min(1);
  let mark_owner=!self.fused&&env("IGOR_FOREST_OWNER_MARKS",0u32)!=0;
  let mut mark_count=0u32;
  if mark_owner{
   for b in &batches{
    for j in &mut jobs[b.start as usize..(b.start+b.len) as usize]{
     j._pad0=mark_count;
     mark_count=mark_count.checked_add(j.n).ok_or("forest owner mark count overflow")?;
    }
   }
  }
  if hierarchy{
   for b in &batches{
    for j in &mut jobs[b.start as usize..(b.start+b.len) as usize]{
     j._pad1=mark_count;
     mark_count=mark_count.checked_add(1).ok_or("forest hierarchy count overflow")?;
    }
   }
  }
  // Reuse scratch after the compact hierarchy, bounded to 2 MiB.
  // Jobs which do not fit retain the reference grid recomputation path.
  if self.compact&&env("IGOR_DNA_FAST",0u32)!=0&&env("IGOR_DNA_FAIR_BUDGET",1u32)!=0{
   const GRID_WORDS:u32=2*1024*1024/4;
   for b in &batches{
    for j in &mut jobs[b.start as usize..(b.start+b.len) as usize]{
     let words=j.n.saturating_mul(if b.band>=2{1}else{129});
     j._pad1=u32::MAX;
     if words<=GRID_WORDS.saturating_sub(mark_count){
      j._pad1=mark_count;mark_count+=words;
     }
    }
   }
  }
  let mark_bytes=u64::from(mark_count)*4;
  work.merge_ms=merge_start.elapsed().as_secs_f32()*1000.0;
  work.plan_ms=plan_start.elapsed().as_secs_f32()*1000.0;
  let n=batches.len()+shadow_batches.len();
  let packed_jobs=if self.packed_jobs{Some(jobs.iter().map(bit_packed::PackedJob::from_job).collect::<Result<Vec<_>,_>>()?)}else{None};
  let job_bytes:&[u8]=if let Some(packed)=&packed_jobs{bytemuck::cast_slice(packed)}else{bytemuck::cast_slice(&jobs)};
  let uniform_slots=n+1+if peel_capture{batches.len()}else{0};
  self.ensure_targets(d,w,h,job_bytes.len() as u64,self.stride*uniform_slots as u64,mark_bytes)?;
  self.pipeline(d,key);
  let target=self.targets.as_ref().unwrap();
  // A short temporal reuse window, invalidated on stream or reference-frame
  // changes. Rebase cached light-space origins into the current eye frame.
  let cache_frames=env("IGOR_FOREST_SHADOW_CACHE",0u32).min(3);
  let mut scene_hash=std::collections::hash_map::DefaultHasher::new();
  if cache_frames>0{
   use std::hash::Hasher;
   for region in regions{
    scene_hash.write_usize(region.region as *const Region as usize);
    scene_hash.write_usize(region.region.placed.len());
    for x in region.anchor.iter().chain(region.rotation.iter()){scene_hash.write_u64(x.to_bits());}
   }
  }
  let scene=std::hash::Hasher::finish(&scene_hash);
  let mut reused=false;
  let mut map_centers=centers;
  let mut map_sun=sun;
  if cache_frames>0&&shadow_on&&work.shadow_kept>0{
   if let Some(old)=self.shadow_cache.as_mut(){
    let delta=(ref_from_world*(old.eye-eye)).as_vec3();
    let rebased=old.centers.map(|c|c+delta);
    if old.scene==scene&&old.rotation==ref_from_world&&old.age<cache_frames
     &&time>=old.time&&time-old.time<=0.10&&old.sun.dot(sun)>0.999999
     &&delta.length_squared()<=0.25
     &&(0..2).all(|k|rebased[k].distance_squared(centers[k])<=0.25){
      map_centers=rebased;map_sun=old.sun;old.age+=1;reused=true;
    }
   }
  }
  if !reused{
   self.shadow_cache=if cache_frames>0&&shadow_on&&work.shadow_kept>0{
    Some(ShadowCache{eye,rotation:ref_from_world,centers,sun,scene,time,age:0})
   }else{None};
  }
  let mut p=Params{
   eye_near:eye_in_chunk.extend(near_plane).to_array(),
   forward:cam.forward.extend(0.0).to_array(),right:cam.right.extend(focal_x).to_array(),up:cam.up.extend(1.0).to_array(),
   screen:[w as f32,h as f32,focal,if self.native_cylinders{native_budget as f32}else{env("IGOR_SMOOTH_STRENGTH",0.85f32).clamp(0.0,1.0)}],
   flags:[0,0,self.radius,if self.native_cylinders{0}else{env("IGOR_SHELL_REACH",0u32).min(16)}],
   wind:[wind_dir.x,wind_dir.z,if native_view(){ref_anchor.length() as f32}else{0.0},env("IGOR_FOG_DENSITY",0.0018f32).clamp(0.0,0.03)],
   sun:map_sun.extend(shadow_on as u32 as f32).to_array(),shadow0:map_centers[0].extend(spans[0]).to_array(),shadow1:map_centers[1].extend(spans[1]).to_array(),
   lighting:[lighting as u32 as f32,ao as u32 as f32,if self.native_cylinders{env("IGOR_DNA_PIXEL_STEP",0.8f32).clamp(0.15,4.0)}else{mark_owner as u32 as f32},if self.procedural{4.0}else{0.0}],
   atmosphere:[cam.exposure_scale,(u32::from(hierarchy)| (u32::from(shared)<<1) | (near_density<<2) | (far_smooth<<6) | (small_headers<<7) | (live_z<<8) | (shadow_basis<<9) | (u32::from(self.stable_normals)<<10)) as f32,pixel_offset[0],pixel_offset[1]],
   viewport:[view.viewport_origin[0] as f32,view.viewport_origin[1] as f32,if self.compact{0.0}else{env("IGOR_FOREST_HIZ_REFINE",1u32).min(1) as f32},env("IGOR_FOREST_EARLY_Z",1u32).min(1) as f32],
  };
  // Reference mode retains a complete keyframe; recurrent mode advances history.
  let old=self.temporal_frame.filter(|f|temporal_on&&f.scene==temporal_scene_id);
  let unchanged=if recurrent{recurrent_idle}else{old.is_some_and(|f|f.age==0&&f.key==pose)};
  let max_delta=(near_visible*0.025).clamp(0.005,0.5) as f64;
  let max_age=env("IGOR_DNA_TEMPORAL_AGE",3u32).min(8);
  let moving=if recurrent{
   old.filter(|_|recurrent_move)
  }else{old.filter(|f|f.age<max_age&&f.last!=pose&&f.key.size==pose.size
   &&f.key.near==pose.near&&f.key.projection==pose.projection
   &&f.key.eye.distance(pose.eye)<=max_delta&&f.key.forward.dot(pose.forward)>0.9994
   &&f.key.right.dot(pose.right)>0.9994&&f.key.up.dot(pose.up)>0.9994)};
  if recurrent&&(recurrent_move||recurrent_idle)&&old.is_none(){
   return Err("DNA recurrent history invalidated during frame preparation".into());
  }
  let masked=recurrent&&env("IGOR_DNA_MASK_REPAIR",1u32)!=0;
  // Native mode does not otherwise use flags.w (legacy shell reach).
  // Keep the display-only gap resolve active during the settling delay.
  if masked&&(moving.is_some()||(recurrent_idle&&old.is_some_and(|f|f.age>0))){p.flags[3]=1;}
  if uv_active{p.atmosphere[1]=(p.atmosphere[1] as u32|2048) as f32;}
  if peel_capture{p.screen[3]=native_budget.saturating_sub(peel_budget) as f32;}
  if moving.is_some(){
   let repair=env("IGOR_DNA_TEMPORAL_REPAIR",0.08f32).clamp(0.0,1.0);
   p.screen[3]=if repair==0.0{0.0}else{(native_budget as f32*repair).max(1.0).floor()};
   if recurrent{p.screen[3]=p.screen[3].min(env("IGOR_DNA_REPAIR_SITES",64_000u32).min(250_000) as f32);}
   work.sample_budget=p.screen[3] as u64;
  }
  if !job_bytes.is_empty(){q.write_buffer(&target.jobs,0,job_bytes);}
  let mut uniforms=vec![0u8;self.stride as usize*uniform_slots];
  uniforms[..size_of::<Params>()].copy_from_slice(bytemuck::bytes_of(&p));
  let has_seed=work.seed_blocks>0;
  let first_depth_band=batches.iter().filter(|b|!b.seed).map(|b|b.band).min();
  for (i,b) in batches.iter().chain(shadow_batches.iter()).enumerate(){
   let mut bparams=p;
   bparams.flags[0]=b.start;
   bparams.forward[3]=b.len as f32;
   // Empty earlier bands leave Hi-Z from the previous frame. The first
   // depth stage can only read it if this frame already ran a seed pass.
   bparams.flags[1]=u32::from(!(recurrent&&moving.is_some())&&!b.seed&&(has_seed||first_depth_band.is_some_and(|band|band<b.band)));
   let offset=(i+1)*self.stride as usize;
   uniforms[offset..offset+size_of::<Params>()].copy_from_slice(bytemuck::bytes_of(&bparams));
   if peel_capture&&i<batches.len(){
    // Keep the front winner fixed and perform a depth peel with the
    // same jobs and camera. Total reservations remain under native_budget.
    let mut hidden=bparams;
    hidden.flags[1]=0;hidden.flags[3]=0;hidden.up[3]=0.0;
    hidden.atmosphere[1]=(hidden.atmosphere[1] as u32|4096) as f32;
    hidden.screen[3]=native_budget as f32;
    hidden.viewport[2]=peel_budget as f32;
    let offset=(n+1+i)*self.stride as usize;
    uniforms[offset..offset+size_of::<Params>()].copy_from_slice(bytemuck::bytes_of(&hidden));
   }
  }
  q.write_buffer(&target.uniform,0,&uniforms);
  let inverse=self.native_cylinders&&env("IGOR_DNA_INVERSE",0u32)!=0&&env("IGOR_DNA_STRAIGHT",0u32)==1;
  let fair_budget=self.native_cylinders&&!inverse&&self.compute.len()>16&&env("IGOR_DNA_FAIR_BUDGET",1u32)!=0;
  // A stationary exact keyframe requires no GPU geometry work.
  if unchanged{
   encoder.clear_buffer(&target.pixels,0,Some(16));
   self.work=work;
   return Ok(stats);
  }
  if let Some(keys)=&target.fused_keys{encoder.clear_buffer(keys,0,None);}
  if let (Some(frame),Some(pipe),Some(t))=(moving,self.temporal.as_ref(),target.temporal.as_ref()){
   let mut u=temporal_uniform(if recurrent&&!anchored{frame.last}else{frame.key},pose,ref_from_world,frame.age);
   let image_warp=layers_active&&pipe.gather.is_some();
   let image_stride=if image_warp{env("IGOR_DNA_IMAGE_STRIDE",1u32).clamp(1,2)}else{1};
   u.size[3]=u32::from(uv_active)|(u32::from(layers_active)<<1)|(u32::from(image_warp)<<2)|(u32::from(image_stride==2)<<3);
   q.write_buffer(&t.uniform,0,bytemuck::bytes_of(&u));
   profile(encoder,"igor_temporal_reproject",&mut |encoder|{
    let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor{label:Some("Igor DNA temporal reproject"),timestamp_writes:None});
    pass.set_pipeline(&pipe.pipe);pass.set_bind_group(0,&t.bind,&[]);
    pass.dispatch_workgroups((w+2*self.radius).div_ceil(8*image_stride),(h+2*self.radius).div_ceil(8*image_stride),1);
   });
   if image_warp{
    profile(encoder,"igor_temporal_image_gather",&mut |encoder|{
     let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor{label:Some("Igor DNA inverse image warp"),timestamp_writes:None});
     pass.set_pipeline(pipe.gather.as_ref().unwrap());pass.set_bind_group(0,&t.bind,&[]);
     pass.dispatch_workgroups((w+2*self.radius).div_ceil(8),(h+2*self.radius).div_ceil(8),1);
    });
   }
  }
  let mut dispatches=usize::from(moving.is_some())+usize::from(moving.is_some()&&layers_active&&self.temporal.as_ref().is_some_and(|t|t.gather.is_some()));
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
     let binds=if index>=13{&target.fused_binds}else{&target.binds};
     pass.set_bind_group(0,&binds[page],&[(slot as u64*self.stride) as u32]);
     pass.dispatch_workgroups(x,y,if index==16&&inverse{8}else{1});
    }
   });
  };
  if mark_bytes>0&&!self.compact{
   let normal_bytes=if self.stable_normals{u64::from(w+2*self.radius)*u64::from(h+2*self.radius)*4}else{0};
   encoder.clear_buffer(&target.pixels,pixel_bytes(w,h,self.radius)+normal_bytes,Some(mark_bytes));
  }
  if shadow_on&&!reused{
   stage(encoder,"igor_shadow_clear",&[(10,0,0,SHADOW_RES.div_ceil(8),SHADOW_RES.div_ceil(8))]);
   let commands:Vec<_>=shadow_batches.iter().enumerate().map(|(i,b)|(11,b.page,batches.len()+i+1,b.width,b.len)).collect();
   stage(encoder,"igor_shadows",&commands);
  }
  let pw=w+2*self.radius;let ph=h+2*self.radius;
  if self.compact{encoder.clear_buffer(&target.pixels,0,Some(16));}
  else{stage(encoder,"igor_clear",&[(0,0,0,pw.div_ceil(8),ph.div_ceil(8))]);}
  if masked&&moving.is_some()&&p.screen[3]>0.0{
   // Mask reuses the fine/coarse Hi-Z scratch; no extra allocation.
   stage(encoder,"igor_repair_mask",&[(18,0,0,pw.div_ceil(16),ph.div_ceil(16))]);
   // All camera batches describe the same instance in this mode.
   // Use its real transform and palette even for a domain omitted
   // from the bounded rotating repair subset.
   if uv_active{
    if let Some(b)=batches.first(){
     stage(encoder,"igor_uv_repair",&[(19,b.page,1,pw.div_ceil(8),ph.div_ceil(8))]);
    }
   }
  }
  if fair_budget&&p.screen[3]>0.0{
   let demand:Vec<_>=batches.iter().enumerate().map(|(i,b)|
    (16,b.page,i+1,if b.band>=2{b.width.div_ceil(128)}else{b.width},b.len)).collect();
   stage(encoder,"igor_native_demand",&demand);
  }
  let hiz=[(if self.compact{17}else{6},0,0,pw.div_ceil(32),ph.div_ceil(32)),(7,0,0,pw.div_ceil(128),ph.div_ceil(128))];
  if has_seed{
   let commands:Vec<_>=batches.iter().enumerate().filter(|(_,b)|b.seed).map(|(i,b)|(if self.fused{13}else{1+b.band as usize},b.page,i+1,b.width,b.len)).collect();
   if hierarchy{let c:Vec<_>=commands.iter().map(|&(_,p,s,_,y)|(12,p,s,y.div_ceil(64),1)).collect();stage(encoder,"igor_cull_seed",&c);}
   stage(encoder,"igor_seed",&commands);
   if self.fused&&!self.compact{stage(encoder,"igor_unpack_seed",&[(14,0,0,pw.div_ceil(8),ph.div_ceil(8))]);}
   stage(encoder,"igor_hiz_seed",&hiz);
  }
  let depth_names=["igor_depth_0","igor_depth_1","igor_depth_2","igor_depth_3","igor_depth_4","igor_depth_5","igor_depth_6"];
  let hiz_names=["igor_hiz_0","igor_hiz_1","igor_hiz_2","igor_hiz_3","igor_hiz_4","igor_hiz_5","igor_hiz_6"];
  for band in 0..if moving.is_some()&&p.screen[3]==0.0{0}else if far_bands{7}else{4}{
   let commands:Vec<_>=batches.iter().enumerate().filter(|(_,b)|!b.seed&&b.band==band).map(|(i,b)|{
    let far=self.native_cylinders&&band>=2;
    
    (if far{15}else if inverse{16}else if self.fused{13}else{1+band as usize},b.page,i+1,if far{b.width.div_ceil(128)}else{b.width},b.len)
   }).collect();
   if !commands.is_empty(){
    if hierarchy{let c:Vec<_>=commands.iter().map(|&(_,p,s,_,y)|(12,p,s,y.div_ceil(64),1)).collect();stage(encoder,"igor_cull_jobs",&c);}
    stage(encoder,depth_names[band as usize],&commands);
    if self.fused&&!self.compact{stage(encoder,"igor_unpack_depth",&[(14,0,0,pw.div_ceil(8),ph.div_ceil(8))]);}
    if !(recurrent&&moving.is_some()){stage(encoder,hiz_names[band as usize],&hiz);}
   }
  }
  if peel_capture{
   // Reuse the demand cache but never the front Hi-Z culling for the
   // hidden layer. One extra stage, only on complete anchors.
   let commands:Vec<_>=batches.iter().enumerate().map(|(i,b)|{
    let far=b.band>=2;
    (if far{15}else{13},b.page,n+1+i,if far{b.width.div_ceil(128)}else{b.width},b.len)
   }).collect();
   stage(encoder,"igor_hidden_anchor",&commands);
  }
  let commands:Vec<_>=batches.iter().enumerate().map(|(i,b)|(5,b.page,i+1,b.width,b.len)).collect();
  if !self.fused{stage(encoder,"igor_owner",&commands);}
  let resolve=if smooth{9}else{8};
  if !self.compact{stage(encoder,"igor_resolve",&[(resolve,0,0,w.div_ceil(8),h.div_ceil(8))]);}
  drop(stage);
  if temporal_on{
   if let Some(frame)=moving{
    // Keep the full anchor intact, including samples that lost the
    // current screen-space depth competition or left the viewport.
    if recurrent&&!anchored{
     if let (Some(keys),Some(t))=(&target.fused_keys,&target.temporal){
      encoder.copy_buffer_to_buffer(keys,0,&t.history,0,keys.size());
     }
    }
    self.temporal_frame=Some(TemporalFrame{last:pose,age:frame.age.saturating_add(1),
     cursor:repair_cursor,last_motion:std::time::Instant::now(),..frame});
   }else if let (Some(keys),Some(t))=(&target.fused_keys,&target.temporal){
    encoder.copy_buffer_to_buffer(keys,0,&t.history,0,keys.size());
    self.temporal_frame=Some(TemporalFrame{key:pose,last:pose,scene:temporal_scene_id,age:0,cursor:0,last_motion:std::time::Instant::now(),key_time:std::time::Instant::now(),image_scene,anchor_stats:stats});
    if image_only{eprintln!("Igor IMAGE_ONLY anchor captured: {} trees, {}x{}, hidden peel={}",stats.levels.iter().sum::<usize>(),w,h,peel_capture);}
   }
  }else{self.temporal_frame=None;}
  work.dispatches=dispatches;
  self.work=work;
  if shadow_on && work.shadow_kept>0 {
   let view_from_eye=Mat4::from_cols(cam.right.extend(0.0),cam.up.extend(0.0),(-cam.forward).extend(0.0),Vec4::W).transpose();
   self.receiver.set_frame((clip*view_from_eye).inverse(),p.sun,p.shadow0,p.shadow1,[w as f32,h as f32]);
  }
  Ok(stats)
 }
 /// Set common bounds for regions and the point planner in a one-template comparison.
 /// Bounds and surface area are in normalized model space.
 pub fn set_comparison_profile(
  &mut self, model: &mut crate::Model, bounds: [[f32; 3]; 2], area: f32,
 ) -> Result<(), Error> {
  let [lo, hi] = bounds.map(Vec3::from_array);
  if self.templates.len() != 1 || model.index != 0
      || !lo.is_finite() || !hi.is_finite() || !lo.cmplt(hi).all()
      || !area.is_finite() || area <= 0.0 {
   return Err("invalid single-model point comparison profile".into());
  }
  let template = &mut self.templates[0];
  model.bounds = Bounds { lo, hi };
  template.bounds = model.bounds;
  template.spacing = (area / template.counts[0] as f32).sqrt();
  Ok(())
 }
 /// Selected camera-pass instances by model, before GPU block and pixel culling.
 pub fn work(&self)->PointWork{self.work}
 /// Native geometry schedules domains; actual sample counts are GPU-side.
 pub fn native_cylinders(&self)->bool{self.native_cylinders}
 pub fn copy_camera_counters(&self,encoder:&mut wgpu::CommandEncoder,dst:&wgpu::Buffer,offset:u64){
  if let Some(t)=&self.targets{
   let centers=u64::from(t.width+2*t.radius)*u64::from(t.height+2*t.radius);
   encoder.copy_buffer_to_buffer(&t.pixels,if self.compact{0}else{centers*8},dst,offset,8);
  }
 }
 pub fn submitted_models(&self)->&[usize;128]{&self.submitted}
 /// Active procedural mode, 4 for shared recipes or 0 for packed points.
 pub fn procedural_mode(&self)->u32{if self.procedural{4}else{0}}
 /// Build a receiver bind group for the host's opaque depth. The depth
 /// must have TEXTURE_BINDING usage and must not be attached during this pass.
 /// Supply the host viewport's pixel offset and depth range.
 pub fn prepare_shadow_receiver(&mut self,d:&wgpu::Device,q:&wgpu::Queue,key:PipelineKey,depth:&wgpu::Texture,offset:[f32;2],depth_range:[f32;2])->bool{
  if self.compact{return false;}
  self.receiver.prepare(d,q,key,depth,&self.sun_depth,offset,depth_range)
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
