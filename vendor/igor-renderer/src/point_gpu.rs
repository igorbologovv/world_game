//! Shared camera-space compute point forest on the host's wgpu device.
use crate::{Camera, Models, Region, PipelineKey, Stats, packed_cache, env};
use glam::{Vec3,Mat3,Quat,DVec3,DQuat};
use bytemuck::{Pod,Zeroable};
use std::{collections::{BTreeMap,HashMap},mem::size_of};
use wgpu::util::DeviceExt;
type Error=Box<dyn std::error::Error>;
const SHADOW_RES:u32=1024;
const SHADOW_BYTES:u64=2*1024*1024*4;

#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Params{
 origin:[f32;4],forward:[f32;4],right:[f32;4],up:[f32;4],screen:[f32;4],flags:[u32;4],wind:[f32;4],
 sun:[f32;4],shadow0:[f32;4],shadow1:[f32;4],lighting:[f32;4],atmosphere:[f32;4],clip:[[f32;4];4],
}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Job{
 origin_scale:[f32;4],lo:[f32;3],first:u32,hi:[f32;3],n:u32,turn:u32,stride:u32,band:u32,pad:u32,wind:[f32;4],rotation:[f32;4],
}
struct Page{points:wgpu::Buffer,blocks:wgpu::Buffer,n:u32,model:usize}
struct Template{levels:Vec<Vec<usize>>,counts:Vec<usize>,spacing:f32}
struct Batch{page:usize,band:u32,start:u32,len:u32}
struct Candidate{model:usize,translation:Vec3,rotation:Quat,scale:f32,lo:Vec3,hi:Vec3,near:f32,motion:[f32;4],visible:bool}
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
 w*h*8+16+4*(w.div_ceil(4)*h.div_ceil(4)+w.div_ceil(16)*h.div_ceil(16))
}
struct Targets{width:u32,height:u32,radius:u32,job_capacity:u64,uniform_capacity:u64,jobs:wgpu::Buffer,uniform:wgpu::Buffer,binds:Vec<wgpu::BindGroup>,present:wgpu::BindGroup}
/// Packed point renderer using a single shared visibility buffer across streamed chunks.
pub struct PointRenderer{
 pages:Vec<Page>,templates:Vec<Template>,palettes:Vec<wgpu::Buffer>,sun_depth:wgpu::Buffer,
 materials:wgpu::Buffer,atlas:wgpu::TextureView,atlas_sampler:wgpu::Sampler,alpha_masks:wgpu::Buffer,procedural:bool,submitted:[usize;128],
 layout:wgpu::BindGroupLayout,composite_layout:wgpu::BindGroupLayout,composite_pl:wgpu::PipelineLayout,composite_shader:wgpu::ShaderModule,
 pipelines:HashMap<PipelineKey,wgpu::RenderPipeline>,compute:Vec<wgpu::ComputePipeline>,
 targets:Option<Targets>,stride:u64,static_bytes:u64,budget:u64,radius:u32,
}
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
@fragment fn fs(input:VertexOut)->FragmentOut{
 let size=textureDimensions(rgb);
 let q=vec2<i32>(clamp(input.uv*vec2<f32>(size),vec2<f32>(0.0),vec2<f32>(size-1u)));
 let c=textureLoad(rgb,q,0);
 let z=textureLoad(depth,q,0).x;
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
    pages.push(Page{points:upload(d,"Igor XYZ8 palette8",bytemuck::cast_slice(pts)),blocks:upload(d,"Igor point blocks",bytemuck::cast_slice(blocks)),n:blocks.len() as u32,model:id});
    static_bytes+=bytes;Ok(())
   })?;
   templates.push(Template{levels,counts,spacing});
  }
  eprintln!("Igor forest PROC{}: {} models, {} pages, {:.1} MiB static",if procedural{4}else{0},templates.len(),pages.len(),static_bytes as f64/1048576.0);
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
  Ok(Self{pages,templates,palettes,sun_depth,materials,atlas,atlas_sampler,alpha_masks,procedural,submitted:[0;128],layout,composite_layout,composite_pl,composite_shader,pipelines:HashMap::new(),compute,targets:None,stride,static_bytes,budget,radius:env("IGOR_SPLAT_RADIUS",1u32).min(12)})
 }
 fn ensure_targets(&mut self,d:&wgpu::Device,w:u32,h:u32,jobs:u64,uniforms:u64)->Result<(),Error>{
  let r=self.radius;
  if self.targets.as_ref().is_some_and(|t|t.width==w&&t.height==h&&t.radius==r&&t.job_capacity>=jobs&&t.uniform_capacity>=uniforms){return Ok(());}
  let jb=jobs.max(size_of::<Job>() as u64).next_power_of_two();let ub=uniforms.max(self.stride).next_power_of_two();
  let pb=pixel_bytes(w,h,r);
  if pb.max(jb)>d.limits().max_storage_buffer_binding_size as u64||ub>d.limits().max_buffer_size||self.static_bytes+jb+ub+pb+u64::from(w)*u64::from(h)*8>self.budget{return Err("point frame buffers exceed device or GPU budget".into());}
  let jobs=buf(d,"Igor frame point jobs",jb,wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_DST);
  let uniform=buf(d,"Igor point parameters",ub,wgpu::BufferUsages::UNIFORM|wgpu::BufferUsages::COPY_DST);
  let pixels=buf(d,"Igor point depth owner Hi-Z",pb,wgpu::BufferUsages::STORAGE);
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
  self.targets=Some(Targets{width:w,height:h,radius:r,job_capacity:jb,uniform_capacity:ub,jobs,uniform,binds,present});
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
 pub fn prepare(&mut self,d:&wgpu::Device,q:&wgpu::Queue,encoder:&mut wgpu::CommandEncoder,key:PipelineKey,regions:&[PointRegion<'_>],time:f32)->Result<Stats,Error>{
  self.submitted.fill(0);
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
  let mut candidates=Vec::new();
  let sx=cam.tan_half_fov[0]+(self.radius+2) as f32/focal;
  let sy=cam.tan_half_fov[1]+(self.radius+2) as f32/focal;
  let planes=[cam.right+cam.forward*sx,-cam.right+cam.forward*sx,cam.up+cam.forward*sy,-cam.up+cam.forward*sy];
  for source in regions{
   let sc=source.camera;
   let basis=Mat3::from_cols(sc.right,sc.up,sc.forward);
   let rot=ref_basis*basis.transpose();
   let quat=Quat::from_mat3(&rot).normalize();
   let trans=cam.origin-rot*sc.origin;
   let world_rot=DQuat::from_array(source.rotation);
   let world_anchor=DVec3::from_array(source.anchor);
   for tree in &source.region.placed{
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
    candidates.push(Candidate{model,translation,rotation,scale,lo,hi,near,motion,visible});
   }
  }
  candidates.sort_unstable_by(|a,b|a.near.total_cmp(&b.near));
  // Owner encoding uses 16 instance bits and 7 model bits. Never alias IDs.
  candidates.truncate(65535);
  let mut stats=Stats::default();let mut groups=BTreeMap::<(usize,u32),Vec<Job>>::new();
  let mut shadows=BTreeMap::<(usize,u32),Vec<Job>>::new();let mut selected=0u64;
  let step=env("IGOR_FOREST_PIXEL_STEP",0.6f32).clamp(0.1,4.0);let budget=env("IGOR_POINT_BUDGET",20_000_000u64);
  let shadow_step=env("IGOR_SHADOW_PIXEL_STEP",0.9f32).clamp(0.5,3.0);
  for (id,t) in candidates.iter().enumerate(){
   let m=&self.templates[t.model];
   let level_for=|spacing:f32|((spacing/(m.spacing*t.scale).max(0.000001)).log2().floor().max(0.0) as usize).min(m.levels.len()-1);
   let job=|page:usize,band:u32,stride:u32|Job{origin_scale:t.translation.extend(t.scale).to_array(),lo:t.lo.to_array(),first:0,hi:t.hi.to_array(),n:self.pages[page].n,turn:0,stride,band,pad:id as u32|((t.model as u32)<<16),wind:t.motion,rotation:t.rotation.to_array()};
   if t.visible{
    self.submitted[t.model]+=1;
    let level=level_for(step*t.near/focal);
    let stride=if t.near>=16.0&&budget!=0&&selected+m.counts[level] as u64>budget{2}else{1};
    selected+=(m.counts[level] as u64).div_ceil(stride as u64);
    let band=if t.near<16.0{0}else if t.near<48.0{1}else if t.near<128.0{2}else{3};
    stats.levels[if level==0{0}else if level<=3{1}else{2}]+=1;
    for &page in &m.levels[level]{groups.entry((page,band)).or_default().push(job(page,band,stride));}
   }
   if shadow_on{
    let center=(t.lo+t.hi)*0.5;let extent=(t.hi-t.lo)*0.5+Vec3::splat(wind_margin);
    for k in 0..2{
     let delta=center-centers[k];
     if delta.dot(sun_r).abs()>spans[k]*0.5+extent.dot(sun_r.abs())||delta.dot(sun_u).abs()>spans[k]*0.5+extent.dot(sun_u.abs()){continue;}
     let level=level_for(spans[k]/SHADOW_RES as f32*shadow_step);
     for &page in &m.levels[level]{shadows.entry((page,k as u32)).or_default().push(job(page,k as u32,1));}
    }
   }
  }
  let mut jobs=Vec::new();let mut batches=Vec::new();let mut shadow_batches=Vec::new();
  for (map,out) in [(groups,&mut batches),(shadows,&mut shadow_batches)]{
   for ((page,band),group) in map{
    for part in group.chunks(d.limits().max_compute_workgroups_per_dimension as usize){
     let start=jobs.len() as u32;let len=part.len() as u32;
     jobs.extend_from_slice(part);out.push(Batch{page,band,start,len});
    }
   }
  }
  let n=batches.len()+shadow_batches.len();
  self.ensure_targets(d,w,h,jobs.len() as u64*size_of::<Job>() as u64,self.stride*(n+1) as u64)?;
  self.pipeline(d,key);
  let target=self.targets.as_ref().unwrap();
  let clip=cam.clip_from_local*(cam.origin+cam.forward).extend(1.0);
  let jitter=[clip.x/clip.w*w as f32*0.5,-clip.y/clip.w*h as f32*0.5];
  let p=Params{origin:cam.origin.extend(0.0).to_array(),forward:cam.forward.extend(0.0).to_array(),right:cam.right.extend(0.0).to_array(),up:cam.up.extend(1.0).to_array(),screen:[w as f32,h as f32,focal,env("IGOR_SMOOTH_STRENGTH",0.85f32).clamp(0.0,1.0)],flags:[0,1,self.radius,0],wind:[wind_dir.x,wind_dir.z,0.0,0.0],sun:sun.extend(shadow_on as u32 as f32).to_array(),shadow0:centers[0].extend(spans[0]).to_array(),shadow1:centers[1].extend(spans[1]).to_array(),lighting:[lighting as u32 as f32,ao as u32 as f32,0.0,if self.procedural{4.0}else{0.0}],atmosphere:[cam.exposure_scale,0.0,jitter[0],jitter[1]],clip:cam.clip_from_local.to_cols_array_2d()};
  if !jobs.is_empty(){q.write_buffer(&target.jobs,0,bytemuck::cast_slice(&jobs));}
  let mut uniforms=vec![0u8;self.stride as usize*(n+1)];
  uniforms[..size_of::<Params>()].copy_from_slice(bytemuck::bytes_of(&p));
  for (i,b) in batches.iter().chain(shadow_batches.iter()).enumerate(){let mut bparams=p;bparams.flags[0]=b.start;let offset=(i+1)*self.stride as usize;uniforms[offset..offset+size_of::<Params>()].copy_from_slice(bytemuck::bytes_of(&bparams));}
  q.write_buffer(&target.uniform,0,&uniforms);
  let mut dispatch=|index:usize,page:usize,slot:usize,x:u32,y:u32|{
   if x==0||y==0{return;}
   let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor{label:Some("Igor points"),timestamp_writes:None});
   pass.set_pipeline(&self.compute[index]);
   pass.set_bind_group(0,&target.binds[page],&[(slot as u64*self.stride) as u32]);
   pass.dispatch_workgroups(x,y,1);
  };
  if shadow_on{
   dispatch(10,0,0,SHADOW_RES.div_ceil(8),SHADOW_RES.div_ceil(8));
   for (i,b) in shadow_batches.iter().enumerate(){dispatch(11,b.page,batches.len()+i+1,self.pages[b.page].n,b.len);}
  }
  let pw=w+2*self.radius;let ph=h+2*self.radius;
  dispatch(0,0,0,pw.div_ceil(8),ph.div_ceil(8));
  for band in 0..4{
   for (i,b) in batches.iter().enumerate(){if b.band==band{dispatch(1+band as usize,b.page,i+1,self.pages[b.page].n,b.len);}}
   dispatch(6,0,0,pw.div_ceil(32),ph.div_ceil(32));
   dispatch(7,0,0,pw.div_ceil(128),ph.div_ceil(128));
  }
  for (i,b) in batches.iter().enumerate(){dispatch(5,b.page,i+1,self.pages[b.page].n,b.len);}
  dispatch(if env("IGOR_POINT_SMOOTH",1u32)!=0{9}else{8},0,0,w.div_ceil(8),h.div_ceil(8));
  Ok(stats)
 }
 /// Selected camera-pass instances by model, before GPU block and pixel culling.
 pub fn submitted_models(&self)->&[usize;128]{&self.submitted}
 /// Active procedural mode, 4 for shared recipes or 0 for packed points.
 pub fn procedural_mode(&self)->u32{if self.procedural{4}else{0}}
 /// Composite measured point coverage into the host's reverse-Z color/depth attachments.
 pub fn draw(&self,pass:&mut wgpu::RenderPass<'_>,key:PipelineKey){
  if let Some(target)=&self.targets{
   pass.set_pipeline(&self.pipelines[&key]);pass.set_bind_group(0,&target.present,&[]);pass.draw(0..3,0..1);
  }
 }
}
