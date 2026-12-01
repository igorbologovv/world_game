//! Screen-space receiver for the existing point-caster shadow maps.
//! Runs after host opaque geometry and before the point forest composite.
use crate::PipelineKey;
use bytemuck::{Pod,Zeroable};
use glam::Mat4;
use std::collections::HashMap;
use wgpu::util::DeviceExt;

#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Params {
 inverse_clip:[[f32;4];4],
 sun:[f32;4],near:[f32;4],far:[f32;4],
 viewport:[f32;4], settings:[f32;4],
}
struct Pipeline {
 layout:wgpu::BindGroupLayout,
 pipeline:wgpu::RenderPipeline,
}
pub(crate) struct Receiver {
 uniform:wgpu::Buffer,
 frame:Option<Params>,
 pipelines:HashMap<PipelineKey,Pipeline>,
 bind:Option<wgpu::BindGroup>,
}
impl Receiver {
 pub fn new(d:&wgpu::Device)->Self{
  let uniform=d.create_buffer_init(&wgpu::util::BufferInitDescriptor{
   label:Some("Igor shadow receiver uniform"),contents:bytemuck::bytes_of(&Params::zeroed()),
   usage:wgpu::BufferUsages::UNIFORM|wgpu::BufferUsages::COPY_DST,
  });
  Self{uniform,frame:None,pipelines:HashMap::new(),bind:None}
 }
 pub fn disable(&mut self){self.frame=None;self.bind=None;}
 pub fn set_frame(&mut self,inverse_clip:Mat4,sun:[f32;4],near:[f32;4],far:[f32;4],size:[f32;2]){
  if !inverse_clip.is_finite(){return;}
  self.frame=Some(Params{inverse_clip:inverse_clip.to_cols_array_2d(),sun,near,far,
   viewport:[0.,0.,size[0],size[1]],settings:[crate::env("IGOR_GROUND_SHADOW_STRENGTH",0.65f32).clamp(0.,1.)*sun[3].clamp(0.,1.),0.,0.,0.]});
 }
 pub fn prepare(&mut self,d:&wgpu::Device,q:&wgpu::Queue,key:PipelineKey,depth:&wgpu::Texture,shadow:&wgpu::Buffer,offset:[f32;2],depth_range:[f32;2])->bool{
  self.bind=None;
  let Some(mut p)=self.frame else{return false;};
  if crate::env("IGOR_GROUND_SHADOWS",1u32)==0||p.settings[0]<=0.0||!depth.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING){return false;}
  let depth_span=depth_range[1]-depth_range[0];
  if depth_span<=0.0{return false;}
  p.viewport[0]=offset[0];p.viewport[1]=offset[1];
  p.settings[1]=depth_range[0];p.settings[2]=depth_span.recip();
  q.write_buffer(&self.uniform,0,bytemuck::bytes_of(&p));
  let pipeline=self.pipelines.entry(key).or_insert_with(||{
   let f=wgpu::ShaderStages::FRAGMENT;
   let layout=d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor{
    label:Some("Igor ground shadow inputs"),entries:&[
     wgpu::BindGroupLayoutEntry{binding:0,visibility:f,ty:wgpu::BindingType::Texture{sample_type:wgpu::TextureSampleType::Depth,view_dimension:wgpu::TextureViewDimension::D2,multisampled:key.samples>1},count:None},
     wgpu::BindGroupLayoutEntry{binding:1,visibility:f,ty:wgpu::BindingType::Buffer{ty:wgpu::BufferBindingType::Storage{read_only:true},has_dynamic_offset:false,min_binding_size:None},count:None},
     wgpu::BindGroupLayoutEntry{binding:2,visibility:f,ty:wgpu::BindingType::Buffer{ty:wgpu::BufferBindingType::Uniform,has_dynamic_offset:false,min_binding_size:wgpu::BufferSize::new(std::mem::size_of::<Params>() as u64)},count:None},
    ],
   });
   let pl=d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor{label:Some("Igor ground shadows"),bind_group_layouts:&[Some(&layout)],immediate_size:0});
   let mut code=include_str!("shadow_receiver.wgsl").to_owned();
   if key.samples>1{
    code=code.replace("texture_depth_2d","texture_depth_multisampled_2d")
      .replace("fn fs(@builtin(position) pos:vec4<f32>)","fn fs(@builtin(position) pos:vec4<f32>,@builtin(sample_index) sample:u32)")
      .replace("textureLoad(scene_depth,vec2<i32>(pos.xy),0)","textureLoad(scene_depth,vec2<i32>(pos.xy),i32(sample))");
   }
   let shader=d.create_shader_module(wgpu::ShaderModuleDescriptor{label:Some("Igor ground shadow shader"),source:wgpu::ShaderSource::Wgsl(code.into())});
   let pipeline=d.create_render_pipeline(&wgpu::RenderPipelineDescriptor{
    label:Some("Igor ground shadow receiver"),layout:Some(&pl),
    vertex:wgpu::VertexState{module:&shader,entry_point:Some("vs"),compilation_options:Default::default(),buffers:&[]},
    fragment:Some(wgpu::FragmentState{module:&shader,entry_point:Some("fs"),compilation_options:Default::default(),
     targets:&[Some(wgpu::ColorTargetState{format:key.color,blend:Some(wgpu::BlendState::ALPHA_BLENDING),write_mask:wgpu::ColorWrites::RED|wgpu::ColorWrites::GREEN|wgpu::ColorWrites::BLUE})]}),
    primitive:Default::default(),depth_stencil:None,multisample:wgpu::MultisampleState{count:key.samples,..Default::default()},multiview_mask:None,cache:None,
   });
   Pipeline{layout,pipeline}
  });
  let view=depth.create_view(&wgpu::TextureViewDescriptor{aspect:wgpu::TextureAspect::DepthOnly,..Default::default()});
  self.bind=Some(d.create_bind_group(&wgpu::BindGroupDescriptor{label:Some("Igor opaque shadow receiver"),layout:&pipeline.layout,entries:&[
   wgpu::BindGroupEntry{binding:0,resource:wgpu::BindingResource::TextureView(&view)},
   wgpu::BindGroupEntry{binding:1,resource:shadow.as_entire_binding()},
   wgpu::BindGroupEntry{binding:2,resource:self.uniform.as_entire_binding()},
  ]}));
  true
 }
 pub fn draw(&self,pass:&mut wgpu::RenderPass<'_>,key:PipelineKey){
  if let Some(bind)=&self.bind{pass.set_pipeline(&self.pipelines[&key].pipeline);pass.set_bind_group(0,bind,&[]);pass.draw(0..3,0..1);}
 }
}
