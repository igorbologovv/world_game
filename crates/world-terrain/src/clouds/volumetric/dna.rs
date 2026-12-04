//! Analytic cloud prototype: fixed world-space hierarchical Gaussian recipes and
//! a camera-independent directional optical-depth cache. No voxel density volume.
use bevy::{prelude::*,render::{render_resource::{BindingResource,ShaderType,UniformBuffer},renderer::{RenderDevice,RenderQueue}}};
use world_core::planet::RADIUS;

const GROUPS:usize=8;
const CHILDREN:usize=12;
const FINE:usize=GROUPS*CHILDREN;
const TOTAL:usize=FINE+GROUPS;
const SUPPORT:f32=3.5;
const SUN_EPS:f32=0.99985; // ~1 degree
#[derive(Clone,Copy,ShaderType)]
pub(super) struct DnaUniform{
 root:Vec4,
 groups:[Vec4;GROUPS],
 centers:[Vec4;TOTAL], // world-space xyz, sigma in metres
 properties:[Vec4;TOTAL], // peak extinction in inverse metres
 shadows:[Vec4;TOTAL], // optical depth from OTHER lobes, gradient per sigma
}
impl Default for DnaUniform{
 fn default()->Self{Self{root:Vec4::ZERO,groups:[Vec4::ZERO;GROUPS],centers:[Vec4::ZERO;TOTAL],
  properties:[Vec4::ZERO;TOTAL],shadows:[Vec4::ZERO;TOTAL]}}
}
struct Rng(u32);
impl Rng{
 fn unit(&mut self)->f32{
  self.0^=self.0<<13;self.0^=self.0>>17;self.0^=self.0<<5;
  (self.0>>8) as f32/16777216.0
 }
 fn range(&mut self,a:f32,b:f32)->f32{a+(b-a)*self.unit()}
}
fn erf(x:f32)->f32{
 let a=x.abs();let t=1.0/(1.0+0.3275911*a);
 let p=(((((1.061405429*t-1.453152027)*t)+1.421413741)*t-0.284496736)*t+0.254829592)*t;
 x.signum()*(1.0-p*(-a*a).exp())
}
// Exact integral of a Gaussian along a unit ray inside its compact support,
// except the bounded polynomial approximation of erf.
fn optical(center:Vec4,peak:f32,origin:Vec3,dir:Vec3,lo:f32,hi:f32)->f32{
 let sigma=center.w;
 if sigma<=0.0||peak<=0.0{return 0.0;}
 let rel=center.truncate()-origin;let mid=rel.dot(dir);
 let impact=(rel-dir*mid).length_squared();
 let r=SUPPORT*sigma;
 if impact>=r*r{return 0.0;}
 let half=(r*r-impact).sqrt();
 let a=lo.max(mid-half);let b=hi.min(mid+half);
 if b<=a{return 0.0;}
 let inv=0.70710678118/sigma;
 (peak*sigma*1.25331413732*(-0.5*impact/(sigma*sigma)).exp()*(erf((b-mid)*inv)-erf((a-mid)*inv))).max(0.0)
}
fn bound(centers:&[Vec4])->Vec4{
 let mut lo=Vec3::splat(f32::INFINITY);let mut hi=Vec3::splat(f32::NEG_INFINITY);
 for v in centers{let margin=Vec3::splat(v.w*SUPPORT);lo=lo.min(v.truncate()-margin);hi=hi.max(v.truncate()+margin);}
 let c=(lo+hi)*0.5;
 let r=centers.iter().map(|v|v.truncate().distance(c)+v.w*SUPPORT).fold(0.0,f32::max);
 c.extend(r)
}
impl DnaUniform{
 fn generate(eye:Vec3,rotation:Quat,wind:Vec3)->Self{
  let mut d=Self::default();let mut rng=Rng(0x891f42ad);
  let up=eye.normalize_or_zero();
  let look=rotation*Vec3::NEG_Z;
  let tangent=(look-up*look.dot(up)).try_normalize().unwrap_or_else(||{
   let a=if up.y.abs()<0.9{Vec3::Y}else{Vec3::X};up.cross(a).normalize()
  });
  // Lock the cloud to the initial planet location. Move ~5.5 km in the
  // initial look direction so ground-level observers can see it in the sky.
  let up=(up+tangent*(5500.0/RADIUS as f32)).normalize();
  let right=tangent.cross(up).normalize();
  let forward=up.cross(right).normalize();
  let origin=up*(RADIUS as f32+2350.0)-wind;
  let layout=[
   (-1250.0,-100.0,40.0,250.0),(-670.0,280.0,160.0,300.0),
   (-80.0,-220.0,180.0,330.0),(560.0,240.0,240.0,290.0),
   (1100.0,-170.0,80.0,240.0),(-430.0,60.0,720.0,265.0),
   (230.0,-80.0,850.0,290.0),(800.0,200.0,550.0,230.0),
  ];
  for (g,(x,z,y,sigma)) in layout.into_iter().enumerate(){
   let first=g*CHILDREN;
   let c=origin+right*x+forward*z+up*y;
   d.centers[first]=c.extend(sigma);
   d.properties[first].x=rng.range(0.0028,0.0040);
   // Medium billows overlap the parent instead of making isolated balls.
   for i in 0..5{
    let angle=i as f32*2.399963+rng.range(-0.33,0.33);
    let radial=right*angle.cos()+forward*angle.sin();
    let p=c+radial*sigma*rng.range(0.75,1.52)+up*sigma*rng.range(-0.15,1.35);
    let s=sigma*rng.range(0.42,0.66);
    d.centers[first+1+i]=p.extend(s);
    d.properties[first+1+i].x=rng.range(0.0025,0.0050);
   }
   for i in 0..6{
    let parent=d.centers[first+1+i%5];
    let angle=i as f32*2.399963+rng.range(-0.45,0.45);
    let radial=(right*angle.cos()+forward*angle.sin()+up*rng.range(-0.2,0.9)).normalize();
    let p=parent.truncate()+radial*parent.w*rng.range(0.85,1.55);
    d.centers[first+6+i]=p.extend(parent.w*rng.range(0.30,0.52));
    d.properties[first+6+i].x=rng.range(0.0028,0.006);
   }
   // Moment-matched far LOD. Preserve the integrated Gaussian mass and
   // average variance instead of simply removing the smaller billows.
   let mut mass=0.0;let mut mean=Vec3::ZERO;
   for i in first..first+CHILDREN{
    let c=d.centers[i];let m=d.properties[i].x*c.w.powi(3);
    mass+=m;mean+=c.truncate()*m;
   }
   mean/=mass;
   let mut variance=0.0;
   for i in first..first+CHILDREN{
    let c=d.centers[i];let m=d.properties[i].x*c.w.powi(3);
    variance+=m*(c.w*c.w+c.truncate().distance_squared(mean)/3.0);
   }
   let s=(variance/mass).sqrt();
   d.centers[FINE+g]=mean.extend(s);
   d.properties[FINE+g].x=mass/s.powi(3);
   let mut b=bound(&d.centers[first..first+CHILDREN]);
   b.w=b.w.max(b.truncate().distance(mean)+SUPPORT*s);
   d.groups[g]=b;
  }
  d.root=bound(&d.centers);
  d
 }
 fn other_depth(&self,index:usize,p:Vec3,sun:Vec3)->f32{
  (0..FINE).filter(|&j|if index<FINE{j!=index}else{j/CHILDREN!=index-FINE})
   .map(|j|optical(self.centers[j],self.properties[j].x,p,sun,0.0,f32::INFINITY)).sum()
 }
 fn light(&mut self,sun:Vec3){
  // Cache a local affine approximation of the other billows' optical
  // depths. The shader adds the exact self integral at each slice.
  for i in 0..TOTAL{
   let c=self.centers[i];let p=c.truncate();let delta=c.w*0.65;
   let center=self.other_depth(i,p,sun);
   let derivative=|axis:Vec3|(self.other_depth(i,p+axis*delta,sun)-self.other_depth(i,p-axis*delta,sun))/1.3;
   let gradient=Vec3::new(derivative(Vec3::X),derivative(Vec3::Y),derivative(Vec3::Z));
   self.shadows[i]=Vec4::new(center,gradient.x,gradient.y,gradient.z);
  }
 }
}
pub(super) struct DnaCache{
 data:DnaUniform,uniform:UniformBuffer<DnaUniform>,enabled:bool,sun:Option<Vec3>,initialized:bool,
}
impl DnaCache{
 pub(super) fn new(enabled:bool,eye:Vec3,rotation:Quat,wind:Vec3)->Self{
  let data=if enabled{DnaUniform::generate(eye,rotation,wind)}else{DnaUniform::default()};
  if enabled{info!("Colibri Cloud DNA: {} fine billows + {} coarse groups, root {:?}, analytic uniform {} bytes",
   FINE,GROUPS,data.root,16*(1+GROUPS+3*TOTAL));}
  Self{data,uniform:UniformBuffer::default(),enabled,sun:None,initialized:false}
 }
 pub(super) fn update(&mut self,sun:Vec3,device:&RenderDevice,queue:&RenderQueue){
  let sun=sun.normalize_or_zero();
  let dirty=self.enabled&&self.sun.is_none_or(|old|old.dot(sun)<SUN_EPS);
  if !self.initialized||dirty{
   if dirty{
    let start=std::time::Instant::now();
    self.data.light(sun);self.sun=Some(sun);
    debug!("Colibri Cloud DNA light cache refresh: {:.3} ms",start.elapsed().as_secs_f64()*1000.0);
   }
   self.uniform.set(self.data);
   self.uniform.write_buffer(device,queue);self.initialized=true;
  }
 }
 pub(super) fn binding(&self)->BindingResource<'_>{self.uniform.binding().expect("cloud DNA uniform initialized")}
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn gaussian_integral_matches_quadrature(){
  let c=Vec4::new(10.0,4.0,0.0,3.0);
  let peak=0.13;let dir=Vec3::X;
  for (a,b) in [(0.0,30.0),(8.0,11.0),(12.0,40.0)]{
   let dt=(b-a)/20000.0;
   let sum:f32=(0..20000).map(|i|{
    let p=dir*(a+(i as f32+0.5)*dt);
    let r2=p.distance_squared(c.truncate());
    if r2<(SUPPORT*c.w).powi(2){peak*(-0.5*r2/(c.w*c.w)).exp()*dt}else{0.0}
   }).sum();
   assert!((optical(c,peak,Vec3::ZERO,dir,a,b)-sum).abs()<0.0002);
  }
 }
 #[test]fn generated_groups_and_light_are_finite(){
  let mut d=DnaUniform::generate(Vec3::Y*(RADIUS as f32+10.0),Quat::IDENTITY,Vec3::ZERO);
  d.light(Vec3::new(0.2,1.0,-0.4).normalize());
  for i in 0..TOTAL{
   let c=d.centers[i];let g=if i<FINE{i/CHILDREN}else{i-FINE};
   assert!(c.is_finite()&&d.shadows[i].is_finite());
   assert!(c.truncate().distance(d.groups[g].truncate())+SUPPORT*c.w<=d.groups[g].w+0.1);
   assert!(c.truncate().distance(d.root.truncate())+SUPPORT*c.w<=d.root.w+0.1);
   assert!(d.shadows[i].x>=0.0);
  }
 }
}
