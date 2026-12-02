//! Screen-owned pixels, static model BVHs, CPU tile binning and local depth tests.
use super::*;
const TILE:u32=8;
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable,Debug)]
struct Node{lo:[f32;3],escape:u32,hi:[f32;3],descriptor:u32}
const INTERNAL:u32=u32::MAX;
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
pub(super) struct ScreenInstance{origin_scale:[f32;4],inverse:[f32;4],pub(super) info:[u32;4]}
#[derive(Clone,Copy)]
struct ModelIndex{root:u32,recipe:u32}
#[derive(Clone,Copy)]
struct Span{lo:[u32;2],hi:[u32;2],node:u32,near:f32}
#[derive(Clone,Copy)]
struct Reference{instance:u32,node:u32,near:f32,mask:u64}
// Rectangle clipped to the tile. Bit x+8*y corresponds to the GPU lane.
// This is possible coverage, never proof that an opaque surface exists.
fn tile_mask(span:Span,x:u32,y:u32)->u64{
 let x0=span.lo[0].saturating_sub(x*TILE).min(TILE);let x1=span.hi[0].saturating_sub(x*TILE).min(TILE);
 let y0=span.lo[1].saturating_sub(y*TILE).min(TILE);let y1=span.hi[1].saturating_sub(y*TILE).min(TILE);
 if x0>=x1||y0>=y1{return 0;}
 let row=(1u64<<x1)-(1u64<<x0);
 let mut mask=0;for y in y0..y1{mask|=row<<(y*TILE);}mask
}
pub(super) struct Plan{
 pub(super) instances:Vec<ScreenInstance>, words:Vec<u32>,
 pub(super) refs:u64,pub(super) node_upper:u64,
}
struct Frame{instances:wgpu::Buffer,lists:wgpu::Buffer}
pub(super) struct ScreenRenderer{
 nodes:Vec<Node>,models:Vec<ModelIndex>,node_buffer:wgpu::Buffer,recipes:wgpu::Buffer,
 layout:wgpu::BindGroupLayout,pipe:wgpu::ComputePipeline,frame:Option<Frame>,
}
fn build(nodes:&mut Vec<Node>,leaves:&mut [Node])->u32{
 let root=nodes.len() as u32;
 let mut lo=Vec3::splat(f32::INFINITY);let mut hi=Vec3::splat(f32::NEG_INFINITY);
 for n in leaves.iter(){lo=lo.min(Vec3::from_array(n.lo));hi=hi.max(Vec3::from_array(n.hi));}
 nodes.push(Node{lo:lo.to_array(),hi:hi.to_array(),descriptor:INTERNAL,escape:0});
 if leaves.len()==1{nodes[root as usize].descriptor=leaves[0].descriptor;}
 else{
  let e=hi-lo;let axis=if e.x>=e.y&&e.x>=e.z{0}else if e.y>=e.z{1}else{2};
  let mid=leaves.len()/2;
  leaves.select_nth_unstable_by(mid,|a,b|(a.lo[axis]+a.hi[axis]).total_cmp(&(b.lo[axis]+b.hi[axis])));
  let (a,b)=leaves.split_at_mut(mid);build(nodes,a);build(nodes,b);
 }
 nodes[root as usize].escape=nodes.len() as u32;
 root
}
// Conservative projection of the eight corners of a model-space AABB.
// Clip crossing box edges against the near plane before projection.
struct Projection{origin:Vec3,axis:[Vec3;3]}
impl Projection{
 fn new(instance:&Candidate,p:&Params)->Self{
  let right=Vec3::from_slice(&p.right);let up=Vec3::from_slice(&p.up);let forward=Vec3::from_slice(&p.forward);
  let camera=|v:Vec3|Vec3::new(v.dot(right),-v.dot(up),v.dot(forward));
  Self{origin:camera(instance.translation),axis:[Vec3::X,Vec3::Y,Vec3::Z].map(|v|camera(instance.rotation*v*instance.scale))}
 }
}
fn project(node:Node,projection:&Projection,p:&Params)->Option<Span>{
 let w=p.screen[0];let h=p.screen[1];let near=p.eye_near[3];
 let mut lo=[f32::INFINITY;2];let mut hi=[f32::NEG_INFINITY;2];
 let mut zmin=f32::INFINITY;let mut zmax=f32::NEG_INFINITY;
 let base=projection.origin+projection.axis[0]*node.lo[0]+projection.axis[1]*node.lo[1]+projection.axis[2]*node.lo[2];
 let delta=[projection.axis[0]*(node.hi[0]-node.lo[0]),projection.axis[1]*(node.hi[1]-node.lo[1]),projection.axis[2]*(node.hi[2]-node.lo[2])];
 let corners:[Vec3;8]=std::array::from_fn(|i|base+(if i&1!=0{delta[0]}else{Vec3::ZERO})+(if i&2!=0{delta[1]}else{Vec3::ZERO})+(if i&4!=0{delta[2]}else{Vec3::ZERO}));
 let clip=(near*0.9999).max(f32::MIN_POSITIVE);
 let mut include=|v:Vec3|{
  let x=w*0.5+v.x*p.right[3]/v.z+p.atmosphere[2];
  let y=h*0.5+v.y*p.screen[2]/v.z+p.atmosphere[3];
  lo[0]=lo[0].min(x);lo[1]=lo[1].min(y);hi[0]=hi[0].max(x);hi[1]=hi[1].max(y);
 };
 for v in corners{
  zmin=zmin.min(v.z);zmax=zmax.max(v.z);
  if v.z>=clip{include(v);}
 }
 if zmax<clip{return None;}
 if zmin<clip{
  for i in 0..8{
   for axis in [1usize,2,4]{
    if i&axis!=0{continue;}
    let a=corners[i];let b=corners[i|axis];
    if (a.z<clip)==(b.z<clip){continue;}
    let mut v=a.lerp(b,((clip-a.z)/(b.z-a.z)).clamp(0.0,1.0));v.z=clip;include(v);
   }
  }
 }
 // One-pixel safety padding also covers CPU/GPU rounding differences.
 let lower=[(lo[0]-1.0).floor().max(0.0),(lo[1]-1.0).floor().max(0.0)];
 let upper=[(hi[0]+1.0).ceil().min(w),(hi[1]+1.0).ceil().min(h)];
 if lower[0]>=upper[0]||lower[1]>=upper[1]{return None;}
 Some(Span{lo:[lower[0] as u32,lower[1] as u32],hi:[upper[0] as u32,upper[1] as u32],
 node:0,near:(zmin-0.0001-zmin.abs()*0.00001).max(near)})
}
impl ScreenRenderer{
 pub(super) fn new(d:&wgpu::Device,models:&Models)->Result<Self,Error>{
  let mut nodes=Vec::new();let mut indices=Vec::new();let mut recipes=Vec::new();
  for source in &models.point_sources{
   let base=u32::try_from(recipes.len())?;
   recipes.extend_from_slice(source.recipes());
   let mut leaves=Vec::new();
   source.upload(|level,_,blocks,_|{
    if level==0{for b in blocks{
     if b.count!=1||b.start<256||b.start as usize+24>source.recipes().len(){return Err("DNA screen requires native analytic domains".into());}
     leaves.push(Node{lo:b.lo,hi:b.hi,descriptor:b.start,escape:0});
    }}
    Ok(())
   })?;
   if leaves.is_empty(){return Err("DNA screen model has no domains".into());}
   indices.push(ModelIndex{root:build(&mut nodes,&mut leaves),recipe:base});
  }
  let limit=u64::from(d.limits().max_storage_buffer_binding_size);
  if (nodes.len()*size_of::<Node>()) as u64>limit||(recipes.len()*4) as u64>limit{return Err("DNA screen static binding too large".into());}
  let node_buffer=upload(d,"DNA screen BVH",bytemuck::cast_slice(&nodes));
  let recipes=upload(d,"DNA screen shared recipes",bytemuck::cast_slice(&recipes));
  let c=wgpu::ShaderStages::COMPUTE;
  let storage=|read_only|buffer_binding(wgpu::BufferBindingType::Storage{read_only},false,0);
  let layout=d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor{label:Some("DNA screen tile layout"),entries:&[
   entry(0,c,buffer_binding(wgpu::BufferBindingType::Uniform,false,size_of::<Params>() as u64)),
   entry(1,c,storage(true)),entry(2,c,storage(true)),entry(3,c,storage(true)),entry(4,c,storage(true)),entry(5,c,storage(false)),
   entry(9,c,storage(true)),entry(10,c,wgpu::BindingType::Texture{sample_type:wgpu::TextureSampleType::Float{filterable:true},view_dimension:wgpu::TextureViewDimension::D2Array,multisampled:false}),
   entry(11,c,wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),entry(12,c,storage(true)),
  ]});
  let pl=d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor{label:None,bind_group_layouts:&[Some(&layout)],immediate_size:0});
  // Reuse the native cylinder / fork evaluator and material ABI; only
  // substitute the per-instance palette base in the shared recipe array.
  let cylinders=include_str!("point_cylinders.wgsl").split_once("fn native_ring(c:TubeCurve").expect("DNA optimized coefficient evaluator").0.replace("palette[","palette[recipe_base+");
  let source=format!("{}\n{}\n{}",include_str!("point_screen_common.wgsl"),cylinders,include_str!("point_screen.wgsl"));
  let module=d.create_shader_module(wgpu::ShaderModuleDescriptor{label:Some("DNA screen analytic intersections"),source:wgpu::ShaderSource::Wgsl(source.into())});
  let pipe=d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor{label:Some("DNA screen-owned pixels"),layout:Some(&pl),module:&module,entry_point:Some(if env("IGOR_DNA_SCREEN_PACKET",1u32)!=0{"screen_packet"}else{"screen_render"}),compilation_options:Default::default(),cache:None});
  eprintln!("Igor DNA SCREEN: {} static BVH nodes, {} models; 8x8 tiles, exclusive pixel writes",nodes.len(),indices.len());
  Ok(Self{nodes,models:indices,node_buffer,recipes,layout,pipe,frame:None})
 }
 pub(super) fn static_bytes(&self)->u64{self.node_buffer.size()+self.recipes.size()}
 pub(super) fn plan(&self,candidates:&[Candidate],p:&Params)->Result<Plan,Error>{
  let tx=(p.screen[0] as u32).div_ceil(TILE);let ty=(p.screen[1] as u32).div_ceil(TILE);
  let nt=(tx as usize).checked_mul(ty as usize).ok_or("DNA screen tile overflow")?;
  let cut=env("IGOR_DNA_SCREEN_CUT_PX",8u32).clamp(4,128);
  let max_nodes=env("IGOR_DNA_SCREEN_SUBTREE",15u32).clamp(1,63);
  let max_refs=env("IGOR_DNA_SCREEN_MAX_REFS",1_000_000u64).min(2_000_000);
  let max_work=env("IGOR_DNA_SCREEN_MAX_WORK",80_000_000u64).min(160_000_000);
  let parts=parallel_chunks(candidates,1,|_,part|{
   let mut out=Vec::new();
   for c in part{
    if !c.visible||c.scale<=0.0{continue;}
    let m=self.models[c.model];let inv=c.rotation.conjugate();let projection=Projection::new(c,p);
    let mut spans=Vec::new();
    let mut i=m.root;let end=self.nodes[i as usize].escape;
    while i<end{
     let n=self.nodes[i as usize];
     let Some(mut span)=project(n,&projection,p) else{i=n.escape;continue;};
     if n.descriptor!=INTERNAL||(n.escape-i<=max_nodes&&(span.hi[0]-span.lo[0]).max(span.hi[1]-span.lo[1])<=cut){
      span.node=i;spans.push(span);i=n.escape;
     }else{i+=1;}
    }
    if !spans.is_empty(){out.push((ScreenInstance{origin_scale:(inv*(-c.translation)/c.scale).extend(c.scale.recip()).to_array(),inverse:inv.to_array(),info:[m.recipe,c.model as u32,0,0]},spans));}
   }
   out
  });
  let mut bins=vec![Vec::<Reference>::new();nt];
  let mut instances=Vec::new();let mut refs=0u64;let mut node_upper=0u64;
  for (instance,spans) in parts.into_iter().flatten(){
   let id=instances.len() as u32;instances.push(instance);
   for span in spans{
    let x0=span.lo[0]/TILE;let x1=span.hi[0].div_ceil(TILE).min(tx);
    let y0=span.lo[1]/TILE;let y1=span.hi[1].div_ceil(TILE).min(ty);
    let n=u64::from(self.nodes[span.node as usize].escape-span.node);
    for y in y0..y1{for x in x0..x1{
     let mask=tile_mask(span,x,y);if mask==0{continue;}
     refs=refs.saturating_add(1);
     // Only lanes in this conservative projection can enter the subtree.
     // Count a group/node visit too; no credit for speculative occlusion.
     node_upper=node_upper.saturating_add(n*(1+u64::from(mask.count_ones())));
     if refs>max_refs||node_upper>max_work{return Err(format!("DNA SCREEN preflight rejected: {refs} tile refs, {node_upper} masked worst-case visits; reduce forest/window or SCREEN_SUBTREE").into());}
     bins[(y*tx+x) as usize].push(Reference{instance:id,node:span.node,near:span.near,mask});
    }}
   }
  }
  let mut words=vec![0u32;nt*2];
  // Tile sorting is independent; no locks or shared per-pixel state.
  let sorted=parallel_chunks(&bins,64,|start,part|{
   let mut out=Vec::with_capacity(part.len());
   for (j,bin) in part.iter().enumerate(){
    let mut bin=bin.clone();
    bin.sort_unstable_by(|a,b|a.near.total_cmp(&b.near).then(a.instance.cmp(&b.instance)).then(a.node.cmp(&b.node)));
    out.push((start+j,bin));
   }
   out
  });
  for (i,bin) in sorted.into_iter().flatten(){
   words[i*2]=words.len() as u32;words[i*2+1]=bin.len() as u32;
   for r in bin{words.extend([r.instance,r.node,r.near.to_bits(),r.mask as u32,(r.mask>>32) as u32]);}
  }
  Ok(Plan{instances,words,refs,node_upper})
 }
 pub(super) fn encode(&mut self,d:&wgpu::Device,q:&wgpu::Queue,encoder:&mut wgpu::CommandEncoder,target:&Targets,
  materials:&wgpu::Buffer,atlas:&wgpu::TextureView,sampler:&wgpu::Sampler,masks:&wgpu::Buffer,p:&Params,plan:&Plan,budget:u64,
  profile:&mut impl FnMut(&mut wgpu::CommandEncoder,&'static str,&mut dyn FnMut(&mut wgpu::CommandEncoder)))->Result<(),Error>{
  let ib=((plan.instances.len()*size_of::<ScreenInstance>()) as u64).max(size_of::<ScreenInstance>() as u64);
  let lb=((plan.words.len()*4) as u64).max(8);
  let limit=u64::from(d.limits().max_storage_buffer_binding_size);
  let reuse=self.frame.as_ref().is_some_and(|f|f.instances.size()>=ib&&f.lists.size()>=lb&&f.instances.size()+f.lists.size()<=budget);
  if !reuse{
   let ib=ib.next_power_of_two();let lb=lb.next_power_of_two();
   if ib.max(lb)>limit||ib+lb>budget{return Err("DNA screen tile buffers exceed GPU budget".into());}
   let usage=wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_DST;
   self.frame=Some(Frame{instances:buf(d,"DNA screen instances",ib,usage),lists:buf(d,"DNA screen sorted tiles",lb,usage)});
  }
  let frame=self.frame.as_ref().unwrap();
  if !plan.instances.is_empty(){q.write_buffer(&frame.instances,0,bytemuck::cast_slice(&plan.instances));}
  q.write_buffer(&frame.lists,0,bytemuck::cast_slice(&plan.words));
  q.write_buffer(&target.uniform,0,bytemuck::bytes_of(p));
  let keys=target.fused_keys.as_ref().unwrap();
  let bind=d.create_bind_group(&wgpu::BindGroupDescriptor{label:Some("DNA screen frame"),layout:&self.layout,entries:&[
   wgpu::BindGroupEntry{binding:0,resource:wgpu::BindingResource::Buffer(wgpu::BufferBinding{buffer:&target.uniform,offset:0,size:wgpu::BufferSize::new(size_of::<Params>() as u64)})},
   wgpu::BindGroupEntry{binding:1,resource:self.node_buffer.as_entire_binding()},
   wgpu::BindGroupEntry{binding:2,resource:frame.instances.as_entire_binding()},
   wgpu::BindGroupEntry{binding:3,resource:frame.lists.as_entire_binding()},
   wgpu::BindGroupEntry{binding:4,resource:self.recipes.as_entire_binding()},
   wgpu::BindGroupEntry{binding:5,resource:keys.as_entire_binding()},
   wgpu::BindGroupEntry{binding:9,resource:materials.as_entire_binding()},
   wgpu::BindGroupEntry{binding:10,resource:wgpu::BindingResource::TextureView(atlas)},
   wgpu::BindGroupEntry{binding:11,resource:wgpu::BindingResource::Sampler(sampler)},
   wgpu::BindGroupEntry{binding:12,resource:masks.as_entire_binding()},
  ]});
  // The HUD's old sample counters remain zero. Every in-bounds pixel
  // is overwritten by its sole owner, so no winner clear is necessary.
  encoder.clear_buffer(&target.pixels,0,Some(16));
  profile(encoder,"igor_screen_pixels",&mut |encoder|{
   let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor{label:Some("DNA screen pixel owners"),timestamp_writes:None});
   pass.set_pipeline(&self.pipe);pass.set_bind_group(0,&bind,&[]);
   pass.dispatch_workgroups(target.width.div_ceil(TILE),target.height.div_ceil(TILE),1);
  });
  Ok(())
 }
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test] fn tile_mask_clips_across_edges(){
  let s=Span{lo:[6,7],hi:[10,9],node:0,near:1.0};
  assert_eq!(tile_mask(s,0,0),3u64<<62);
  assert_eq!(tile_mask(s,1,0),3u64<<56);
  assert_eq!(tile_mask(s,0,1),3u64<<6);
  assert_eq!(tile_mask(s,1,1),3);
  assert_eq!(tile_mask(s,2,1),0);
 }
 #[test] fn tile_mask_full(){
  let s=Span{lo:[0,0],hi:[8,8],node:0,near:1.0};
  assert_eq!(tile_mask(s,0,0),u64::MAX);
 }
 #[test] fn preorder_escape_is_conservative(){
  let mut leaves:Vec<_>=(0..7).map(|i|Node{lo:[i as f32,0.,0.],hi:[i as f32+1.,1.,1.],descriptor:i,escape:0}).collect();
  let mut nodes=Vec::new();assert_eq!(build(&mut nodes,&mut leaves),0);
  assert_eq!(nodes.len(),13);assert_eq!(nodes[0].escape,13);
  for (i,n) in nodes.iter().enumerate(){assert!(n.escape as usize>i&&n.escape<=13);if n.descriptor!=INTERNAL{assert_eq!(n.escape as usize,i+1);}}
 }
}
