//! Colibri ground vegetation bridge. Source meshes are never submitted in point mode.
use std::sync::Arc;
use bevy::{
 camera::{Exposure,MainPassResolutionOverride,Viewport},
 core_pipeline::{core_3d::{main_opaque_pass_3d,main_transparent_pass_3d},schedule::Core3d,Core3dSystems},
 math::DVec3,prelude::*,
 render::{camera::{ExtractedCamera,TemporalJitter},diagnostic::RecordDiagnostics,
 renderer::{RenderContext,RenderDevice,RenderQueue,ViewQuery},sync_world::RenderEntity,
 view::{ExtractedView,ViewDepthStencilTexture,ViewTarget},Extract,ExtractSchedule,RenderApp},
};
use igor_renderer::{PipelineKey,terrain::TerrainView,plant_gpu::{ClusterLod,PlantRenderer,PlantGeometry,SourceVertex,PlantPatch}};
use world_core::{planet::RADIUS,runtime::{Explorer,GridCell,OpaquePointRendering,ReferenceFrames,WorldCamera},SurfaceHeights};
use super::{birds, MeshBuilder,ground_cover::{self,GroundCover},fern::{self,FernWorld},insects,
 hybrid::ModelLoading,streaming::ForestStream};
use super::ground_cover::distant::{self, GroundClusters};
pub(super) fn dna_enabled()->bool{std::env::var("IGOR_PLANT_DNA").as_deref()==Ok("1")}
pub(super) fn enabled()->bool{dna_enabled()||std::env::var("IGOR_PLANT_POINTS").as_deref()==Ok("1")}
pub(super) fn geometry(mesh:&MeshBuilder,spacing:f32,max_points:usize)->Arc<PlantGeometry>{
 let vertices:Vec<_>=mesh.positions.iter().enumerate().map(|(i,&position)|SourceVertex{
  position,normal:mesh.normals[i],color:mesh.colors[i],wind:mesh.wind.get(i).copied().unwrap_or([0.0,0.0])
 }).collect();
 Arc::new(igor_renderer::plant_gpu::bake(&vertices,&mesh.indices,spacing,max_points))
}
#[derive(Resource,Default)]
struct Frame{camera:Option<Entity>,eye:DVec3,patches:Vec<PlantPatch>,clusters:Vec<PlantPatch>,sun:Vec3,time:f32,debug:bool}
pub(super) fn install(app:&mut App){
 if !enabled()&&!insects::bees_enabled()&&!insects::dragonflies_enabled()&&!birds::enabled(){return;}
 if let Some(render)=app.get_sub_app_mut(RenderApp){
  render.init_resource::<Frame>().add_systems(ExtractSchedule,extract).add_systems(
   Core3d,draw.in_set(Core3dSystems::MainPass).after(main_opaque_pass_3d).after(OpaquePointRendering).before(main_transparent_pass_3d));
 }
}
fn extract(mut frame:ResMut<Frame>,
 cover:Extract<Res<GroundCover>>,ferns:Extract<Res<FernWorld>>,clusters:Extract<Res<GroundClusters>>,
 cameras:Extract<Query<(Entity,RenderEntity,&GridCell,&Transform),With<WorldCamera>>>,
 explorers:Extract<Query<(&GridCell,&Transform),With<Explorer>>>,
 frames:Extract<ReferenceFrames>,lights:Extract<Query<(&DirectionalLight,&GlobalTransform)>>,time:Extract<Res<Time>>,
 heights:Extract<Res<SurfaceHeights>>,mut butterflies:Local<Option<super::butterflies::Butterflies>>,
 mut fauna:Local<insects::Fauna>,mut birds:Local<birds::Birds>,
 forest:Extract<Res<ForestStream>>,models:Extract<Res<ModelLoading>>){
 frame.camera=None;frame.patches.clear();frame.clusters.clear();
 let Ok((entity,render_entity,cell,transform))=cameras.single() else{return;};
 let Some(grid)=frames.parent_frame(entity) else{return;};
 let eye=grid.grid_position_double(cell,transform);frame.eye=eye;
 if enabled(){
  ground_cover::point_patches(&cover,&clusters,eye,&mut frame.patches);
  clusters.append(&mut frame.clusters);
  fern::point_patches(&ferns,&mut frame.patches);
  if std::env::var("IGOR_BUTTERFLIES").as_deref()==Ok("1"){
   butterflies.get_or_insert_with(super::butterflies::Butterflies::new)
    .append(eye,time.elapsed_secs_f64(),&heights,&mut frame.patches);
  }
 }
 let explorer=explorers.single().map_or(eye,|(cell,transform)|grid.grid_position_double(cell,transform));
 let view=insects::View{eye,explorer,forward:(transform.rotation*Vec3::NEG_Z).as_dvec3(),time:time.elapsed_secs_f64()};
 if birds::enabled(){
  birds.append(&view,&heights,&forest,&models,&mut frame.patches);
 }
 fauna.append(view,&heights,&cover,&mut frame.patches);
 frame.camera=Some(render_entity);frame.time=time.elapsed_secs();
 frame.debug=std::env::var("IGOR_PLANT_POINT_DEBUG").as_deref()==Ok("1");
 frame.sun=lights.iter().max_by(|(a,_),(b,_)|a.illuminance.total_cmp(&b.illuminance))
  .map_or(Vec3::new(-0.5,0.8,0.3).normalize(),|(_,t)|t.back().as_vec3());
}
#[derive(Default)]
struct State{renderer:Option<PlantRenderer>,failed:bool,last_report:Option<std::time::Instant>,last_error:Option<std::time::Instant>}
fn draw(view:ViewQuery<(&ExtractedCamera,&ExtractedView,&ViewTarget,&ViewDepthStencilTexture,&Msaa,Option<&TemporalJitter>,Option<&MainPassResolutionOverride>)>,
 frame:Res<Frame>,device:Res<RenderDevice>,queue:Res<RenderQueue>,mut ctx:RenderContext,mut state:Local<State>){
 if frame.camera!=Some(view.entity())||(frame.patches.is_empty()&&frame.clusters.is_empty())||state.failed{return;}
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
  match PlantRenderer::new(gpu){Ok(r)=>state.renderer=Some(r),Err(e)=>{warn!("Colibri plants disabled (no mesh fallback): {e}");state.failed=true;return;}}
 }
 let v=TerrainView{eye:frame.eye.to_array(),radius:RADIUS as f32,clip:clip.to_cols_array_2d(),
 right:(rotation*Vec3::X).to_array(),up:(rotation*Vec3::Y).to_array(),forward:(rotation*Vec3::NEG_Z).to_array(),
 sun:frame.sun.to_array(),exposure:camera.exposure/(Exposure{ev100:13.0}).exposure(),size:size.to_array(),
 clearing:[0.0;4],biome:false,detail:false,debug:frame.debug};
 let recorder=ctx.diagnostic_recorder();let diagnostics=recorder.as_deref();
 let state=&mut *state;
 let renderer=state.renderer.as_mut().unwrap();
 let encoder=ctx.command_encoder();
 let timer=diagnostics.time_span(encoder,"igor_plant_prepare");
 let ground=(!frame.clusters.is_empty()).then(|| {
  let focal=(clip.x_axis.x.abs()*size.x as f32).max(clip.y_axis.y.abs()*size.y as f32)*0.5;
  ClusterLod{patches:&frame.clusters,detail_blend:distant::DETAIL_BLEND,reach:distant::reach(focal)}
 });
 let work=renderer.prepare_with_clusters(gpu,&queue,encoder,key,v,&frame.patches,frame.time,ground);
 timer.end(encoder);
 let work=match work{
  Ok(w)=>{state.last_error=None;w},
  Err(e)=>{
   // A changing resident set can exceed a limit transiently. Retry on
   // subsequent frames, without restoring legacy meshes or spamming logs.
   if state.last_error.is_none_or(|t|t.elapsed().as_secs_f32()>=1.0){
    warn!("Colibri plant frame (will retry; no mesh fallback): {e}");
    state.last_error=Some(std::time::Instant::now());
   }
   return;
  }
 };
 if state.last_report.is_none()||(std::env::var("IGOR_PLANT_GPU_STATS").as_deref()==Ok("1")&&state.last_report.is_some_and(|t|t.elapsed().as_secs_f32()>=1.0)){
  info!("Colibri GPU plants: {} batches/instances, {} selected points, {} geometry upload bytes, CPU {:.3} ms, {} resident models, {} pending models, {} deferred instances, {} cache MiB; {} DNA points generated ({} prefetched), {} near-detail points, {} pending near chunks, {:.1} near cache MiB; NO mesh fallback",work.patches,work.cells,work.upload_bytes,work.cpu_ms,work.resident_models,work.pending_models,work.deferred_instances,work.cache_bytes/1048576,work.generated_points,work.prefetched_points,work.near_points,work.near_pending,work.near_cache_bytes as f64/1048576.0);
  if !frame.clusters.is_empty(){info!("Colibri distant ground cover: {} resident clusters, {} selected points",frame.clusters.len(),work.cluster_points);}
  state.last_report=Some(std::time::Instant::now());
 }
 if work.cells==0{return;}
 let mut pass=ctx.command_encoder().begin_render_pass(&bevy::render::render_resource::RenderPassDescriptor{
  label:Some("Colibri plant points"),color_attachments:&[Some(color.get_color_attachment())],
  depth_stencil_attachment:Some(depth.get_attachment(bevy::render::render_resource::StoreOp::Store)),..default()});
 pass.set_viewport(origin.x as f32,origin.y as f32,size.x as f32,size.y as f32,range[0],range[1]);
 let timer=diagnostics.pass_span(&mut pass,"igor_plant_material");
 renderer.draw(&mut pass,key);timer.end(&mut pass);
}
