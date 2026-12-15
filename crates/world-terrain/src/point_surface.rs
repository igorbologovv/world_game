//! Extract heightfield tiles and bind the existing GPU terrain textures.
use bevy::{
 camera::{Exposure,MainPassResolutionOverride,Viewport},
 core_pipeline::{core_3d::{main_opaque_pass_3d,main_transparent_pass_3d},schedule::Core3d,Core3dSystems},
 math::DVec3,prelude::*,
 render::{camera::{ExtractedCamera,TemporalJitter},diagnostic::RecordDiagnostics,render_asset::RenderAssets,
 renderer::{RenderContext,RenderDevice,RenderQueue,ViewQuery},sync_world::RenderEntity,texture::GpuImage,
 view::{ExtractedView,ViewDepthStencilTexture,ViewTarget},Extract,ExtractSchedule,RenderApp},
};
use igor_renderer::{PipelineKey,terrain::{Patch,TerrainTextures,TerrainView},terrain_gpu::{GeologyDebugMode,InspectionLight,RidgeOverlay,TerrainRenderer}};
use world_core::{planet::RADIUS,runtime::{GridCell,OpaquePointRendering,ReferenceFrames,WorldCamera}};
use crate::{orbital_geography, TerrainMaterial,terrain_surface::TerrainSurface};
pub(super) fn enabled()->bool{std::env::var("IGOR_TERRAIN_POINTS").as_deref()==Ok("1")}
fn number(name:&str,default:f32,min:f32,max:f32)->f32{
 std::env::var(name).ok().and_then(|v|v.parse::<f32>().ok()).filter(|v|v.is_finite()).unwrap_or(default).clamp(min,max)
}
pub(super) fn range()->f32{number("IGOR_TERRAIN_POINT_RANGE",2000.0,8.0,20000.0)}
#[derive(Resource,Default)]
pub(super) struct Frame {
 pub camera: Option<Entity>,
 pub eye: DVec3,
 pub radius: f32,
 pub patches: Vec<Patch>,
 pub material: Option<TerrainMaterial>,
 pub sun: Vec3,
 pub debug: bool,
 pub geology_debug: GeologyDebugMode,
 pub ridge_overlay: Option<RidgeOverlay>,
 pub inspection_light: InspectionLight,
}
pub(super) fn install(app:&mut App){
 if !enabled(){return;}
 if let Some(render) = install_draw(app) {
  render.add_systems(ExtractSchedule, extract);
 }
}

pub(super) fn install_orbit(app: &mut App) -> bool {
 let Some(render) = install_draw(app) else { return false; };
 render.add_systems(ExtractSchedule, orbital_geography::extract);
 true
}

fn install_draw(app: &mut App) -> Option<&mut SubApp> {
 let render = app.get_sub_app_mut(RenderApp)?;
 render.init_resource::<Frame>().add_systems(
   Core3d,draw.in_set(Core3dSystems::MainPass).after(main_opaque_pass_3d).before(OpaquePointRendering).before(main_transparent_pass_3d));
 Some(render)
}
fn extract(mut frame:ResMut<Frame>,
 terrain:Extract<Option<Res<TerrainSurface>>>,materials:Extract<Res<Assets<TerrainMaterial>>>,
 cameras:Extract<Query<(Entity,RenderEntity,&GridCell,&Transform),With<WorldCamera>>>,
 frames:Extract<ReferenceFrames>,lights:Extract<Query<(&DirectionalLight,&GlobalTransform)>>){
 frame.camera=None;frame.patches.clear();frame.material=None;frame.ridge_overlay=None;
 let Some(terrain)=terrain.as_ref() else{return;};
 let Some(material)=materials.get(&terrain.material) else{return;};
 let Ok((entity,render_entity,cell,transform))=cameras.single() else{return;};
 let Some(grid)=frames.parent_frame(entity) else{return;};
 frame.eye=grid.grid_position_double(cell,transform);
 frame.radius = RADIUS as f32;
 frame.debug=std::env::var("IGOR_TERRAIN_POINT_DEBUG").as_deref()==Ok("1");
 frame.patches=terrain.point_patches(frame.eye,f64::from(range()));
 frame.material=Some(material.clone());frame.camera=Some(render_entity);
 frame.sun=lights.iter().max_by(|(a,_),(b,_)|a.illuminance.total_cmp(&b.illuminance))
  .map_or(Vec3::new(-0.5,0.8,0.3).normalize(),|(_,t)|t.back().as_vec3());
}
#[derive(Default)]
struct State{renderer:Option<TerrainRenderer>,failed:bool,last_report:Option<std::time::Instant>}
fn draw(view:ViewQuery<(&ExtractedCamera,&ExtractedView,&ViewTarget,&ViewDepthStencilTexture,&Msaa,Option<&TemporalJitter>,Option<&MainPassResolutionOverride>)>,
 frame:Res<Frame>,images:Res<RenderAssets<GpuImage>>,device:Res<RenderDevice>,queue:Res<RenderQueue>,
 mut ctx:RenderContext,mut state:Local<State>){
 if frame.camera!=Some(view.entity())||frame.patches.is_empty()||state.failed{return;}
 let Some(m)=&frame.material else{return;};
 let (Some(a),Some(n),Some(da),Some(dn),Some(ba),Some(bn))=(
  images.get(&m.albedo),images.get(&m.normal_roughness),images.get(&m.detail_albedo),
  images.get(&m.detail_normal_roughness),images.get(&m.biome_albedo_height),images.get(&m.biome_normal_roughness)) else{return;};
 let (camera,view,color,depth,msaa,jitter,resolution)=view.into_inner();
 let viewport=Viewport::from_viewport_and_override(camera.viewport.as_ref(),resolution);
 let size=viewport.as_ref().map_or(view.viewport.zw(),|v|v.physical_size);
 if size.min_element()==0{return;}
 let origin=viewport.as_ref().map_or(view.viewport.xy(),|v|v.physical_position);
 let range=viewport.as_ref().map_or([0.0,1.0],|v|[v.depth.start,v.depth.end]);
 let mut clip=view.clip_from_view;
 if let Some(jitter)=jitter{jitter.jitter_projection(&mut clip,size.as_vec2());}
 let rotation=view.world_from_view.rotation();
 let key=PipelineKey{color:color.main_texture_format(),depth:depth.texture().format(),samples:msaa.samples()};
 let gpu=device.wgpu_device();
 if state.renderer.is_none(){
  match TerrainRenderer::new(gpu){Ok(r)=>state.renderer=Some(r),Err(e)=>{warn!("Colibri terrain disabled (no mesh fallback): {e}");state.failed=true;return;}}
 }
 let v=TerrainView{eye:frame.eye.to_array(),radius:frame.radius,clip:clip.to_cols_array_2d(),
  right:(rotation*Vec3::X).to_array(),up:(rotation*Vec3::Y).to_array(),forward:(rotation*Vec3::NEG_Z).to_array(),
  sun:frame.sun.to_array(),exposure:camera.exposure/(Exposure{ev100:13.0}).exposure(),size:size.to_array(),
  clearing:m.canopy_layout.clearing.to_array(),biome:m.biome_enabled!=0,detail:m.detail_enabled!=0,debug:frame.debug};
 let textures=TerrainTextures{sampler:&a.sampler,arrays:[&a.texture_view,&n.texture_view,&da.texture_view,&dn.texture_view,&ba.texture_view,&bn.texture_view]};
 let recorder=ctx.diagnostic_recorder();let diagnostics=recorder.as_deref();
 let state=&mut *state;
 let renderer=state.renderer.as_mut().unwrap();
 let encoder=ctx.command_encoder();
 let timer=diagnostics.time_span(encoder,"igor_terrain_visibility");
 let work=renderer.prepare_with_inspection(gpu,&queue,encoder,key,v,&frame.patches,textures,frame.geology_debug,frame.ridge_overlay.as_ref(),frame.inspection_light);
 timer.end(encoder);
 let work=match work{Ok(w)=>w,Err(e)=>{warn!("Colibri terrain point frame (no mesh fallback): {e}");state.failed=true;return;}};
 if work.cells==0{return;}
 if state.last_report.is_none() || (std::env::var("IGOR_TERRAIN_GPU_STATS").as_deref()==Ok("1") && state.last_report.is_some_and(|t|t.elapsed().as_secs_f32()>=1.0)){
  info!("Colibri GPU terrain: {} resident tiles, {} source regions, {} geometry upload bytes, CPU {:.3} ms; NO underlay",work.patches,work.cells,work.upload_bytes,work.cpu_ms);
  state.last_report=Some(std::time::Instant::now());
 }
 let mut pass=ctx.command_encoder().begin_render_pass(&bevy::render::render_resource::RenderPassDescriptor{
  label:Some("Colibri terrain point materials"),color_attachments:&[Some(color.get_color_attachment())],
  depth_stencil_attachment:Some(depth.get_attachment(bevy::render::render_resource::StoreOp::Store)),..default()});
 pass.set_viewport(origin.x as f32,origin.y as f32,size.x as f32,size.y as f32,range[0],range[1]);
 let timer=diagnostics.pass_span(&mut pass,"igor_terrain_material");
 renderer.draw(&mut pass,key);timer.end(&mut pass);
}
