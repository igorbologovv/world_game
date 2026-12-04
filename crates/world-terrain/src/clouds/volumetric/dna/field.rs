//! Spatially grouped, deterministic 160-cloud humilis test field.
//! Storage buffer, with one flat vec4 record array; no per-frame regeneration.
use super::{bound,ellipsoid_inverse,ellipsoid_optical,Rng,CACHE_RADIUS,SUN_EPS};
use bevy::{prelude::*,render::{render_resource::{BindingResource,ShaderType,Buffer,BufferDescriptor,BufferUsages},renderer::{RenderDevice,RenderQueue}}};
use world_core::planet::RADIUS;
const TILES:usize=20;
const PER_TILE:usize=8;
const GROUPS:usize=TILES*PER_TILE;
const CHILDREN:usize=28;
const FINE:usize=GROUPS*CHILDREN;
const TOTAL:usize=FINE+GROUPS;
const GROUP_OFFSET:usize=TILES;
const META_OFFSET:usize=GROUP_OFFSET+GROUPS;
const CENTER_OFFSET:usize=META_OFFSET+GROUPS;
const PROP_OFFSET:usize=CENTER_OFFSET+TOTAL;
const LO_OFFSET:usize=PROP_OFFSET+TOTAL;
const HI_OFFSET:usize=LO_OFFSET+TOTAL;
const RECORDS:usize=HI_OFFSET+TOTAL;
const WARP_BOUND:f32=156.0;

// Fixed GPU layout used only for the bind-group minimum size. Keep the
// actual CPU data on the heap: a 295 KiB inline array and its copies could
// overflow a render worker stack. Every member is a 16-byte vec4.
#[derive(ShaderType)]
#[allow(dead_code)]
pub(in super::super) struct FieldLayout{
 root:Vec4,
 base:Vec4,
 up:Vec4,
 records:[Vec4;RECORDS],
}
struct FieldData{
 root:Vec4,
 base:Vec4,
 up:Vec4,
 records:Vec<Vec4>,
}
const BUFFER_BYTES:usize=16*(3+RECORDS);
impl FieldData{
 fn generate(eye:Vec3,rotation:Quat,wind:Vec3)->Self{
  let up=eye.normalize_or_zero();
  let look=rotation*Vec3::NEG_Z;
  let forward=(look-up*look.dot(up)).try_normalize().unwrap_or_else(||{
   let axis=if up.y.abs()<0.9{Vec3::Y}else{Vec3::X};up.cross(axis).normalize()
  });
  let right=forward.cross(up).normalize();
  let base=up*(RADIUS as f32+2200.0)-wind;
  let mut d=Self{root:Vec4::ZERO,base:base.extend(0.0),up:up.extend(0.0),records:vec![Vec4::ZERO;RECORDS]};
  let mut rng=Rng(0xaf31d87b);
  for tile in 0..TILES{
   let tx=(tile%5) as f32-2.0;
   let tz=(tile/5) as f32-1.5;
   // Jittered regional weather cells; local cloud positions are also jittered.
   let anchor=right*(tx*12500.0)+forward*(tz*12500.0+3500.0);
   let moisture=rng.range(0.60,1.15);
   for j in 0..PER_TILE{
    let g=tile*PER_TILE+j;
    let first=g*CHILDREN;
    let ix=(j%3) as f32-1.0;let iz=(j/3) as f32-1.0;
    let horizontal=anchor+right*(ix*3600.0+rng.range(-1200.0,1200.0))
        +forward*(iz*3600.0+rng.range(-1200.0,1200.0));
    // Keep cloud altitude on a curved planet instead of a giant flat plane.
    let curvature=-horizontal.length_squared()/(2.0*RADIUS as f32);
    let floor=curvature+rng.range(-350.0,950.0);
    let base=horizontal+up*floor;
    let radius=rng.range(260.0,720.0);
    let width=rng.range(0.95,2.1);
    let thickness=rng.range(0.22,0.43);
    let strength=rng.range(0.60,1.12)*moisture;
    let broken=rng.range(0.0,1.0);
    let angle=rng.range(0.0,std::f32::consts::TAU);
    let axis=right*angle.cos()+forward*angle.sin();
    let across=up.cross(axis).normalize();
    // Four unequal, offset condensation beds. Some cells have a real
    // horizontal gap and a dilute remnant, rather than a smooth chain.
    for i in 0..4{
     let k=i as f32-1.5;
     let rr=radius*rng.range(0.52,0.97);
     let ratio=thickness*rng.range(0.75,1.15);
     let gap=if broken>0.52 && i>=2{radius*0.52}else{0.0};
     let p=base+axis*(k*radius*width*0.66+gap)
       +across*(radius*rng.range(-0.65,0.65))
       +up*(rr*ratio*rng.range(0.62,0.95));
     d.records[CENTER_OFFSET+first+i]=p.extend(rr);
     let fade=if i==3&&broken>0.7{0.30}else{1.0};
     d.records[PROP_OFFSET+first+i]=Vec4::new(rng.range(0.016,0.029)*strength*fade,floor,ratio,broken);
    }
    for i in 0..8{
     let parent=first+i%4;
     let p=d.records[CENTER_OFFSET+parent];
     let ratio_p=d.records[PROP_OFFSET+parent].z;
     let a=rng.range(0.0,std::f32::consts::TAU);
     let rr=p.w*rng.range(0.32,0.66);
     let ratio=(thickness*rng.range(1.05,1.85)).min(0.70);
     let pos=p.truncate()+(axis*a.cos()+across*a.sin())*p.w*rng.range(0.28,0.90)
       +up*(p.w*ratio_p*rng.range(0.05,0.83));
     d.records[CENTER_OFFSET+first+4+i]=pos.extend(rr);
     d.records[PROP_OFFSET+first+4+i]=Vec4::new(rng.range(0.014,0.030)*strength,floor,ratio,broken);
    }
    for i in 0..16{
     let parent=first+4+i%8;
     let p=d.records[CENTER_OFFSET+parent];
     let a=rng.range(0.0,std::f32::consts::TAU);
     let rr=p.w*rng.range(0.18,0.44);
     let ratio=(thickness*rng.range(1.2,2.0)).min(0.78);
     let detached=broken>0.45&&i%5==0;
     let offset=if detached{rng.range(1.05,1.8)}else{rng.range(0.45,0.98)};
     let pos=p.truncate()+(axis*a.cos()+across*a.sin())*p.w*offset
       +up*(p.w*d.records[PROP_OFFSET+parent].z*rng.range(-0.2,0.65));
     let pos=pos+up*(floor+rr*ratio*0.4-pos.dot(up)).max(0.0);
     d.records[CENTER_OFFSET+first+12+i]=pos.extend(rr);
     d.records[PROP_OFFSET+first+12+i]=Vec4::new(rng.range(0.010,0.027)*strength*if detached{0.38}else{1.0},floor,ratio,broken);
    }
    // Moment-matched far ellipse; mass and horizontal/vertical variance.
    let mut mass=0.0;let mut mean=Vec3::ZERO;
    for i in first..first+CHILDREN{
     let c=d.records[CENTER_OFFSET+i];let p=d.records[PROP_OFFSET+i];
     let m=p.x*c.w.powi(3)*p.z;mass+=m;mean+=c.truncate()*m;
    }
    mean/=mass;
    let mut vh=0.0;let mut vv=0.0;
    for i in first..first+CHILDREN{
     let c=d.records[CENTER_OFFSET+i];let p=d.records[PROP_OFFSET+i];
     let m=p.x*c.w.powi(3)*p.z;
     let diff=c.truncate()-mean;let h=diff.dot(up);
     vh+=m*(c.w*c.w+(diff-up*h).length_squared()/(2.0*0.144));
     vv+=m*((c.w*p.z).powi(2)+h*h/0.144);
    }
    let rr=(vh/mass).sqrt();
    let ratio=((vv/mass).sqrt()/rr).clamp(0.12,1.0);
    d.records[CENTER_OFFSET+FINE+g]=mean.extend(rr);
    d.records[PROP_OFFSET+FINE+g]=Vec4::new(mass/(rr.powi(3)*ratio),floor,ratio,broken);
    let mut b=bound(&d.records[CENTER_OFFSET+first..CENTER_OFFSET+first+CHILDREN]);
    b.w=b.w.max(b.truncate().distance(mean)+rr);
    d.records[GROUP_OFFSET+g]=b;
    // Vertical slab conservatively encloses fine and coarse ellipsoids,
    // with an independent margin for the contracted vertical warp.
    let mut bottom=f32::INFINITY;let mut top=f32::NEG_INFINITY;
    for i in (first..first+CHILDREN).chain(std::iter::once(FINE+g)){
     let c=d.records[CENTER_OFFSET+i];let h=c.truncate().dot(up);
     let r=c.w*d.records[PROP_OFFSET+i].z;
     bottom=bottom.min(h-r);top=top.max(h+r);
    }
    d.records[META_OFFSET+g]=Vec4::new((bottom-WARP_BOUND).max(floor-40.0),top+WARP_BOUND,broken,0.0);
   }
   d.records[tile]=bound(&d.records[GROUP_OFFSET+tile*PER_TILE..GROUP_OFFSET+(tile+1)*PER_TILE]);
  }
  d.root=bound(&d.records[..TILES]);
  d
 }
 fn external_depth(&self,index:usize,p:Vec3,sun:Vec3)->f32{
  let group=if index<FINE{index/CHILDREN}else{index-FINE};
  if index>=FINE{return 0.0;}
  let mut tau=0.0;
  let up=self.up.truncate();
  // Per-cloud cache: nearby cores and wisps shade each other. Cross-cloud
  // shadows deliberately omitted in this sparse fair-weather experiment.
  for j in group*CHILDREN..(group+1)*CHILDREN{
   if j==index{continue;}
   let props=self.records[PROP_OFFSET+j];
   let h=p.dot(up)-props.y+24.0;
   let dy=sun.dot(up);
   let mut lo=0.0f32;let mut hi=f32::INFINITY;
   if dy>1e-6{lo=lo.max(-h/dy);}else if dy< -1e-6{hi=hi.min(-h/dy);}else if h<0.0{continue;}
   if hi<=lo{continue;}
   tau+=ellipsoid_optical(self.records[CENTER_OFFSET+j],props.x,p,sun,up,props.z,lo,hi);
   if tau>=24.0{return 24.0;}
  }
  tau
 }
 fn light(&mut self,sun:Vec3){
  for i in 0..TOTAL{
   let c=self.records[CENTER_OFFSET+i];let ratio=self.records[PROP_OFFSET+i].z;
   let taps:[f32;8]=std::array::from_fn(|k|{
    let corner=Vec3::new(if k&1!=0{1.0}else{-1.0},if k&2!=0{1.0}else{-1.0},if k&4!=0{1.0}else{-1.0});
    let p=c.truncate()+ellipsoid_inverse(corner*c.w*CACHE_RADIUS,self.up.truncate(),ratio);
    self.external_depth(i,p,sun)
   });
   self.records[LO_OFFSET+i]=Vec4::new(taps[0],taps[1],taps[2],taps[3]);
   self.records[HI_OFFSET+i]=Vec4::new(taps[4],taps[5],taps[6],taps[7]);
  }
 }
}
pub(in super::super) struct FieldCache{
 data:FieldData,buffer:Option<Buffer>,sun:Option<Vec3>,
}
impl FieldCache{
 pub(in super::super) fn new(eye:Vec3,rotation:Quat,wind:Vec3)->Self{
  let data=FieldData::generate(eye,rotation,wind);
  info!("Colibri Cloud DNA field: {} clouds, {} fine billows, {} tiles, {} bytes of coefficients",GROUPS,FINE,TILES,16*(3+RECORDS));
  Self{data,buffer:None,sun:None}
 }
 pub(in super::super) fn update(&mut self,sun:Vec3,device:&RenderDevice,queue:&RenderQueue){
  let sun=sun.normalize_or_zero();
  if self.sun.is_none_or(|old|old.dot(sun)<SUN_EPS){
   let start=std::time::Instant::now();
   self.data.light(sun);
   let buffer=self.buffer.get_or_insert_with(||device.create_buffer(&BufferDescriptor{
    label:Some("Colibri cloud field coefficients"),
    size:BUFFER_BYTES as u64,
    usage:BufferUsages::STORAGE|BufferUsages::COPY_DST,
    mapped_at_creation:false,
   }));
   // Explicit little-endian vec4 packing exactly matches WGSL storage
   // layout. No runtime-array derive or large stack allocation is needed.
   let mut bytes=Vec::with_capacity(BUFFER_BYTES);
   for value in [self.data.root,self.data.base,self.data.up].iter().chain(self.data.records.iter()){
    for component in value.to_array(){bytes.extend_from_slice(&component.to_le_bytes());}
   }
   debug_assert_eq!(bytes.len(),BUFFER_BYTES);
   queue.write_buffer(buffer,0,&bytes);
   self.sun=Some(sun);
   debug!("Cloud field light cache: {:.3} ms",start.elapsed().as_secs_f64()*1000.0);
  }
 }
 pub(in super::super) fn binding(&self)->BindingResource<'_>{
  self.buffer.as_ref().expect("cloud field storage initialized").as_entire_binding()
 }
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn field_has_160_finite_enclosed_clouds(){
  let d=FieldData::generate(Vec3::Y*(RADIUS as f32+10.0),Quat::IDENTITY,Vec3::ZERO);
  assert_eq!(GROUPS,160);assert_eq!(d.records.len(),RECORDS);
  for g in 0..GROUPS{
   let b=d.records[GROUP_OFFSET+g];let tile=d.records[g/PER_TILE];
   assert!(b.truncate().distance(tile.truncate())+b.w<=tile.w+0.1);
   for i in (g*CHILDREN..(g+1)*CHILDREN).chain(std::iter::once(FINE+g)){
    let c=d.records[CENTER_OFFSET+i];let p=d.records[PROP_OFFSET+i];
    assert!(c.is_finite()&&p.is_finite()&&p.x>0.0&&p.z>0.0&&p.z<=1.0);
    assert!(c.truncate().distance(b.truncate())+c.w<=b.w+0.1);
   }
  }
 }
}
