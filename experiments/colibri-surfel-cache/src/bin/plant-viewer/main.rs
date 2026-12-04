mod loader;
#[path="../../hud.rs"]
mod hud;
use bytemuck::{Pod,Zeroable};
use clap::Parser;
use glam::{Mat4,Vec3};
use std::{path::PathBuf,sync::{Arc,mpsc},time::{Instant,Duration},mem::size_of};
use wgpu as w;
use winit::{application::ApplicationHandler,event::{WindowEvent,ElementState,MouseButton,MouseScrollDelta},event_loop::{ActiveEventLoop,ControlFlow,EventLoop},keyboard::{KeyCode,PhysicalKey},window::{Window,WindowId},dpi::PhysicalSize};
type Error=Box<dyn std::error::Error>;
const SHADER:&str=include_str!("surface.wgsl");
const HUD:&str=include_str!("../../shaders/hud.wgsl");
const DEPTH:w::TextureFormat=w::TextureFormat::Depth32Float;
const MAX_SPANS:usize=100_000;
const MAX_POINTS:u32=1_500_000;
const FOV:f32=0.8;

#[derive(Parser,Clone)]
struct Settings {
    #[arg(long,default_value=concat!(env!("CARGO_MANIFEST_DIR"),"/../../target/colibri-plant-dna"))]
    dir:PathBuf,
    #[arg(long)]
    plant:Option<String>,
    #[arg(long,default_value_t=1280)]
    width:u32,
    #[arg(long,default_value_t=720)]
    height:u32,
    #[arg(long,default_value_t=1.15)]
    pixel_step:f32,
    #[arg(long)]
    vsync:bool,
}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Globals {
    clip:[[f32;4];4],
    eye:[f32;4],
    dimensions:[f32;4],
    ground:[f32;4],
    flags:[u32;4],
}
fn buffer(d:&w::Device,label:&str,size:u64,usage:w::BufferUsages)->w::Buffer{
    d.create_buffer(&w::BufferDescriptor{label:Some(label),size,usage,mapped_at_creation:false})
}
fn depth(d:&w::Device,width:u32,height:u32)->w::Texture{
    d.create_texture(&w::TextureDescriptor{label:Some("viewer depth"),size:w::Extent3d{width,height,depth_or_array_layers:1},
        mip_level_count:1,sample_count:1,dimension:w::TextureDimension::D2,format:DEPTH,usage:w::TextureUsages::RENDER_ATTACHMENT,view_formats:&[]})
}
fn binding(binding:u32,uniform:bool)->w::BindGroupLayoutEntry {
    w::BindGroupLayoutEntry{binding,visibility:w::ShaderStages::VERTEX_FRAGMENT,
        ty:w::BindingType::Buffer{ty:if uniform{w::BufferBindingType::Uniform}else{w::BufferBindingType::Storage{read_only:true}},has_dynamic_offset:false,min_binding_size:None},count:None}
}
fn entry(binding:u32,b:&w::Buffer)->w::BindGroupEntry<'_>{
    w::BindGroupEntry{binding,resource:b.as_entire_binding()}
}
fn pipeline(d:&w::Device,m:&w::ShaderModule,l:&w::PipelineLayout,format:w::TextureFormat,
    vs:&str,fs:&str,topology:w::PrimitiveTopology,hud:bool)->w::RenderPipeline{
    d.create_render_pipeline(&w::RenderPipelineDescriptor{
        label:Some(vs),layout:Some(l),
        vertex:w::VertexState{module:m,entry_point:Some(vs),buffers:&[],compilation_options:Default::default()},
        fragment:Some(w::FragmentState{module:m,entry_point:Some(fs),targets:&[Some(w::ColorTargetState{format,
            blend:if hud{Some(w::BlendState::ALPHA_BLENDING)}else{None},write_mask:w::ColorWrites::ALL})],compilation_options:Default::default()}),
        primitive:w::PrimitiveState{topology,cull_mode:None,..Default::default()},
        depth_stencil:Some(w::DepthStencilState{format:DEPTH,depth_write_enabled:Some(!hud),
            depth_compare:Some(if hud{w::CompareFunction::Always}else{w::CompareFunction::LessEqual}),stencil:Default::default(),bias:Default::default()}),
        multisample:Default::default(),multiview_mask:None,cache:None})
}
struct Timing {query:w::QuerySet,resolved:w::Buffer,read:w::Buffer,period:f64}
struct Gpu {
    d:w::Device,q:w::Queue,surface:w::Surface<'static>,config:w::SurfaceConfiguration,depth:w::Texture,
    globals:w::Buffer,spans:w::Buffer,items:w::Buffer,bind:w::BindGroup,hud_bind:w::BindGroup,
    plant:w::RenderPipeline,ground:w::RenderPipeline,hud:w::RenderPipeline,timing:Option<Timing>,
}
impl Gpu {
    async fn new(window:Arc<Window>,s:&Settings)->Result<Self,Error>{
        let mut desc=w::InstanceDescriptor::new_without_display_handle();
        desc.backends=w::Backends::VULKAN;
        let instance=w::Instance::new(desc);
        let surface=instance.create_surface(window)?;
        let a=instance.request_adapter(&w::RequestAdapterOptions{power_preference:w::PowerPreference::HighPerformance,compatible_surface:Some(&surface),..Default::default()}).await?;
        let features=a.features() & w::Features::TIMESTAMP_QUERY;
        let limits=w::Limits::default().using_resolution(a.limits());
        if limits.max_storage_buffer_binding_size<(MAX_SPANS*size_of::<loader::Span>()) as u64 {return Err("adapter storage binding too small".into());}
        let (d,q)=a.request_device(&w::DeviceDescriptor{label:Some("Colibri Plant Viewer"),required_features:features,required_limits:limits,..Default::default()}).await?;
        let mut config=surface.get_default_config(&a,s.width,s.height).ok_or("no Vulkan surface configuration")?;
        config.format=surface.get_capabilities(&a).formats.iter().copied().find(w::TextureFormat::is_srgb).unwrap_or(config.format);
        config.present_mode=if s.vsync{w::PresentMode::AutoVsync}else{w::PresentMode::AutoNoVsync};
        surface.configure(&d,&config);
        let depth=depth(&d,s.width,s.height);
        let globals=buffer(&d,"viewer globals",size_of::<Globals>() as u64,w::BufferUsages::UNIFORM|w::BufferUsages::COPY_DST);
        let spans=buffer(&d,"surface coefficients",(MAX_SPANS*size_of::<loader::Span>()) as u64,w::BufferUsages::STORAGE|w::BufferUsages::COPY_DST);
        let items=buffer(&d,"HUD",(hud::MAX_ITEMS*size_of::<hud::Item>()) as u64,w::BufferUsages::STORAGE|w::BufferUsages::COPY_DST);
        let layout=d.create_bind_group_layout(&w::BindGroupLayoutDescriptor{label:None,entries:&[binding(0,true),binding(1,false)]});
        let hud_layout=d.create_bind_group_layout(&w::BindGroupLayoutDescriptor{label:None,entries:&[binding(0,false)]});
        let bind=d.create_bind_group(&w::BindGroupDescriptor{label:None,layout:&layout,entries:&[entry(0,&globals),entry(1,&spans)]});
        let hud_bind=d.create_bind_group(&w::BindGroupDescriptor{label:None,layout:&hud_layout,entries:&[entry(0,&items)]});
        let l=d.create_pipeline_layout(&w::PipelineLayoutDescriptor{label:None,bind_group_layouts:&[Some(&layout)],immediate_size:0});
        let hl=d.create_pipeline_layout(&w::PipelineLayoutDescriptor{label:None,bind_group_layouts:&[Some(&layout),Some(&hud_layout)],immediate_size:0});
        let m=d.create_shader_module(w::ShaderModuleDescriptor{label:Some("plant analytic surfaces"),source:w::ShaderSource::Wgsl(format!("{SHADER}\n{HUD}").into())});
        let plant=pipeline(&d,&m,&l,config.format,"plant_vs","plant_fs",w::PrimitiveTopology::TriangleStrip,false);
        let ground=pipeline(&d,&m,&l,config.format,"ground_vs","ground_fs",w::PrimitiveTopology::TriangleList,false);
        let hud=pipeline(&d,&m,&hl,config.format,"hud_vs","hud_fs",w::PrimitiveTopology::TriangleStrip,true);
        let timing=features.contains(w::Features::TIMESTAMP_QUERY).then(||Timing{
            query:d.create_query_set(&w::QuerySetDescriptor{label:None,ty:w::QueryType::Timestamp,count:2}),
            resolved:buffer(&d,"timing resolve",256,w::BufferUsages::QUERY_RESOLVE|w::BufferUsages::COPY_SRC),
            read:buffer(&d,"timing read",16,w::BufferUsages::MAP_READ|w::BufferUsages::COPY_DST),period:f64::from(q.get_timestamp_period())});
        println!("Adapter: {:?}; GPU timestamps: {}",a.get_info(),timing.is_some());
        Ok(Self{d,q,surface,config,depth,globals,spans,items,bind,hud_bind,plant,ground,hud,timing})
    }
    fn resize(&mut self,width:u32,height:u32){
        if width==0||height==0 {return;}
        self.config.width=width;self.config.height=height;
        self.depth=depth(&self.d,width,height);
        self.surface.configure(&self.d,&self.config);
    }
    fn draw(&mut self,p:&loader::Plant,g:Globals,count:u32,overlay:&[hud::Item])->Result<Option<f64>,Error>{
        let frame=match self.surface.get_current_texture(){
            w::CurrentSurfaceTexture::Success(f)|w::CurrentSurfaceTexture::Suboptimal(f)=>f,
            w::CurrentSurfaceTexture::Timeout|w::CurrentSurfaceTexture::Occluded=>return Ok(None),
            w::CurrentSurfaceTexture::Outdated|w::CurrentSurfaceTexture::Lost=>{self.surface.configure(&self.d,&self.config);return Ok(None);}
            w::CurrentSurfaceTexture::Validation=>return Err("surface validation failed".into()),
        };
        let view=frame.texture.create_view(&Default::default());
        let depth=self.depth.create_view(&Default::default());
        self.q.write_buffer(&self.globals,0,bytemuck::bytes_of(&g));
        self.q.write_buffer(&self.spans,0,bytemuck::cast_slice(&p.spans));
        if !overlay.is_empty(){self.q.write_buffer(&self.items,0,bytemuck::cast_slice(overlay));}
        let mut e=self.d.create_command_encoder(&Default::default());
        {
            let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some("direct analytic plant and ground"),
                color_attachments:&[Some(w::RenderPassColorAttachment{view:&view,depth_slice:None,resolve_target:None,
                    ops:w::Operations{load:w::LoadOp::Clear(w::Color{r:0.032,g:0.042,b:0.052,a:1.0}),store:w::StoreOp::Store}})],
                depth_stencil_attachment:Some(w::RenderPassDepthStencilAttachment{view:&depth,depth_ops:Some(w::Operations{load:w::LoadOp::Clear(1.0),store:w::StoreOp::Discard}),stencil_ops:None}),
                timestamp_writes:self.timing.as_ref().map(|t|w::RenderPassTimestampWrites{query_set:&t.query,beginning_of_pass_write_index:Some(0),end_of_pass_write_index:Some(1)}),..Default::default()});
            pass.set_pipeline(&self.ground);pass.set_bind_group(0,&self.bind,&[]);pass.draw(0..6,0..1);
            pass.set_pipeline(&self.plant);pass.draw(0..4,0..count);
            if !overlay.is_empty(){pass.set_pipeline(&self.hud);pass.set_bind_group(1,&self.hud_bind,&[]);pass.draw(0..4,0..overlay.len() as u32);}
        }
        if let Some(t)=&self.timing {e.resolve_query_set(&t.query,0..2,&t.resolved,0);e.copy_buffer_to_buffer(&t.resolved,0,&t.read,0,16);}
        let ticket=self.q.submit([e.finish()]);
        let ms=if let Some(t)=&self.timing {
            let slice=t.read.slice(..);
            let (tx,rx)=mpsc::sync_channel(1);
            slice.map_async(w::MapMode::Read,move |r|{let _=tx.send(r);});
            self.d.poll(w::PollType::Wait{submission_index:Some(ticket),timeout:Some(Duration::from_secs(30))})?;
            rx.recv_timeout(Duration::from_secs(3))??;
            let ms={let data=slice.get_mapped_range()?;
                let a=u64::from_le_bytes(data[0..8].try_into().unwrap());
                let b=u64::from_le_bytes(data[8..16].try_into().unwrap());
                b.saturating_sub(a) as f64*t.period/1e6};
            t.read.unmap();Some(ms)
        }else{None};
        self.q.present(frame);
        Ok(ms)
    }
}
struct App {
    settings:Settings,paths:Vec<PathBuf>,index:usize,plant:loader::Plant,
    window:Option<Arc<Window>>,gpu:Option<Gpu>,failure:Option<String>,
    yaw:f32,pitch:f32,distance:f32,mode:u32,drag:bool,cursor:Option<(f64,f64)>,
    last:Instant,fps:f64,gpu_ms:Option<f64>,overlay:bool,
}
impl App {
    fn reset(&mut self){self.yaw=0.7;self.pitch=0.25;self.distance=self.plant.radius*3.4;}
    fn switch(&mut self,delta:isize)->Result<(),Error>{
        let i=(self.index as isize+delta).rem_euclid(self.paths.len() as isize) as usize;
        let p=loader::Plant::load(&self.paths[i])?;
        self.index=i;self.plant=p;self.reset();Ok(())
    }
    fn zoom(&mut self,delta:f32){
        self.distance=(self.distance*(-delta*0.13).exp()).clamp(self.plant.radius*0.16,self.plant.radius*20.0);
    }
    fn tick(&mut self)->Result<(),Error>{
        let Some(gpu)=self.gpu.as_mut() else{return Ok(());};
        let now=Instant::now();
        let dt=(now-self.last).as_secs_f64().max(0.000001);
        self.last=now;self.fps=self.fps*0.9+0.1/dt;
        let r=self.plant.radius;
        let direction=Vec3::new(self.yaw.sin()*self.pitch.cos(),self.pitch.sin(),self.yaw.cos()*self.pitch.cos());
        let eye=self.plant.center+direction*self.distance;
        let w=gpu.config.width;let h=gpu.config.height;
        let focal=h as f32*0.5/(FOV*0.5).tan();
        let view=Mat4::look_at_rh(eye,self.plant.center,Vec3::Y);
        let project=Mat4::perspective_rh(FOV,w as f32/h as f32,r*0.005,r*60.0);
        let count=self.plant.schedule(eye,focal,self.settings.pixel_step);
        if count>MAX_POINTS{return Err("plant sample budget exceeded".into());}
        let g=Globals{clip:(project*view).to_cols_array_2d(),eye:eye.extend(0.0).to_array(),dimensions:[w as f32,h as f32,focal,0.0],
            ground:[self.plant.center.x,self.plant.ground-r*0.002,self.plant.center.z,r],
            flags:[self.plant.spans.len() as u32,self.mode,0,0]};
        let mode=["SHADED","POINTS","NORMALS"][self.mode as usize];
        let time=self.gpu_ms.map_or("N/A".into(),|t|format!("{t:.2} MS"));
        let lines=vec![
            format!("COLIBRI DNA  {}/{}  {}",self.index+1,self.paths.len(),self.plant.name.replace('_'," ")),
            format!("{mode}  FPS {:.0}  GPU {time}",self.fps),
            format!("TUBE {}  BLADE {}  SPANS {}",self.plant.tubes,self.plant.blades,self.plant.spans.len()),
            format!("POINTS {count}  SOURCE TRI {}/{}",self.plant.represented,self.plant.source),
            format!("DNA JSON {:.1} KIB  UPLOAD {:.1} KIB",self.plant.bytes as f32/1024.0,(self.plant.spans.len()*size_of::<loader::Span>()) as f32/1024.0),
            format!("UNSUPPORTED {}  STEP {:.2} PX",self.plant.unsupported,self.settings.pixel_step),
            "LEFT/RIGHT PLANT  DRAG ORBIT  WHEEL ZOOM".into(),
            "1/2/3 VIEW  +/- DENSITY  R RESET  H HUD".into()];
        let overlay=if self.overlay{hud::panel(&lines,w,h)}else{vec![]};
        self.gpu_ms=gpu.draw(&self.plant,g,count,&overlay)?;
        Ok(())
    }
}
impl ApplicationHandler for App {
    fn resumed(&mut self,events:&ActiveEventLoop){
        if self.window.is_some(){return;}
        let result=(||->Result<(),Error>{
            let window=Arc::new(events.create_window(Window::default_attributes().with_title("Colibri Plant DNA Viewer")
                .with_inner_size(PhysicalSize::new(self.settings.width,self.settings.height)))?);
            self.gpu=Some(futures_lite::future::block_on(Gpu::new(window.clone(),&self.settings))?);
            self.window=Some(window);self.last=Instant::now();Ok(())
        })();
        if let Err(e)=result{self.failure=Some(e.to_string());events.exit();}
    }
    fn window_event(&mut self,events:&ActiveEventLoop,_:WindowId,event:WindowEvent){
        let result:Result<(),Error>=match event{
            WindowEvent::CloseRequested=>{events.exit();Ok(())}
            WindowEvent::Resized(s)=>{if let Some(g)=self.gpu.as_mut(){g.resize(s.width,s.height);}Ok(())}
            WindowEvent::KeyboardInput{event,..} if event.state==ElementState::Pressed&&!event.repeat=>{
                match event.physical_key{
                    PhysicalKey::Code(KeyCode::Escape)=>{events.exit();Ok(())}
                    PhysicalKey::Code(KeyCode::ArrowRight)=>self.switch(1),
                    PhysicalKey::Code(KeyCode::ArrowLeft)=>self.switch(-1),
                    PhysicalKey::Code(KeyCode::Digit1)=>{self.mode=0;Ok(())}
                    PhysicalKey::Code(KeyCode::Digit2)=>{self.mode=1;Ok(())}
                    PhysicalKey::Code(KeyCode::Digit3)=>{self.mode=2;Ok(())}
                    PhysicalKey::Code(KeyCode::Equal)|PhysicalKey::Code(KeyCode::NumpadAdd)=>{self.settings.pixel_step=(self.settings.pixel_step/1.2).max(0.5);Ok(())}
                    PhysicalKey::Code(KeyCode::Minus)|PhysicalKey::Code(KeyCode::NumpadSubtract)=>{self.settings.pixel_step=(self.settings.pixel_step*1.2).min(8.0);Ok(())}
                    PhysicalKey::Code(KeyCode::KeyR)=>{self.reset();Ok(())}
                    PhysicalKey::Code(KeyCode::KeyH)=>{self.overlay=!self.overlay;Ok(())}
                    _=>Ok(())
                }
            }
            WindowEvent::MouseInput{state,button:MouseButton::Left,..}=>{self.drag=state==ElementState::Pressed;Ok(())}
            WindowEvent::CursorMoved{position,..}=>{
                if self.drag {if let Some((x,y))=self.cursor{self.yaw-=(position.x-x) as f32*0.007;self.pitch=(self.pitch+(position.y-y) as f32*0.007).clamp(-1.35,1.35);}}
                self.cursor=Some((position.x,position.y));Ok(())
            }
            WindowEvent::Focused(false)=>{self.drag=false;self.cursor=None;Ok(())}
            WindowEvent::MouseWheel{delta,..}=>{self.zoom(match delta{MouseScrollDelta::LineDelta(_,y)=>y,MouseScrollDelta::PixelDelta(p)=>p.y as f32/60.0});Ok(())}
            WindowEvent::RedrawRequested=>self.tick(),
            _=>Ok(())
        };
        if let Err(e)=result{self.failure=Some(e.to_string());events.exit();}
    }
    fn about_to_wait(&mut self,_:&ActiveEventLoop){if let Some(w)=&self.window{w.request_redraw();}}
}
fn main()->Result<(),Error>{
    let s=Settings::parse();
    if !(64..=8192).contains(&s.width)||!(64..=8192).contains(&s.height)||!(0.5..=8.0).contains(&s.pixel_step){return Err("invalid size or pixel step".into());}
    let paths=loader::paths(&s.dir)?;
    let index=if let Some(name)=&s.plant {paths.iter().position(|p|p.file_name().unwrap_or_default().to_string_lossy().trim_end_matches(".dna.json")==name).ok_or("plant not found")?}else{0};
    let plant=loader::Plant::load(&paths[index])?;
    let mut app=App{settings:s,paths,index,plant,window:None,gpu:None,failure:None,yaw:0.0,pitch:0.0,distance:1.0,mode:0,drag:false,cursor:None,last:Instant::now(),fps:0.0,gpu_ms:None,overlay:true};
    app.reset();
    let events=EventLoop::new()?;events.set_control_flow(ControlFlow::Poll);events.run_app(&mut app)?;
    if let Some(e)=app.failure{return Err(e.into());}
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shader_validates(){
        let code=format!("{SHADER}\n{HUD}");
        let m=naga::front::wgsl::parse_str(&code).unwrap_or_else(|e|panic!("{}",e.emit_to_string(&code)));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(),naga::valid::Capabilities::all()).validate(&m).unwrap_or_else(|e|panic!("{}",e.emit_to_string(&code)));
    }
}
