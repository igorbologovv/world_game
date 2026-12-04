//! Analytic cloud prototype: fixed world-space hierarchical compact-density recipes and
//! a camera-independent directional optical-depth cache. No voxel density volume.
use bevy::{prelude::*,render::{render_resource::{BindingResource,ShaderType,UniformBuffer},renderer::{RenderDevice,RenderQueue}}};
use world_core::planet::RADIUS;

pub(super) mod field;

const GROUPS:usize=8;
const CHILDREN:usize=28;
const FINE:usize=GROUPS*CHILDREN;
const TOTAL:usize=FINE+GROUPS;
const SUPPORT:f32=1.0;
const CORE2:f32=0.64*0.64;
const CACHE_RADIUS:f32=0.80;
const SUN_EPS:f32=0.99985; // ~1 degree
const HORIZONTAL_SCALE:f32=2.0;
const VERTICAL_SCALE:f32=1.4;
const DENSITY_SCALE:f32=0.65;
fn recipe_vector(v:Vec3,up:Vec3)->Vec3{
 let vertical=up*v.dot(up);
 (v-vertical)/HORIZONTAL_SCALE+vertical/VERTICAL_SCALE
}
#[derive(Clone,Copy,ShaderType)]
pub(super) struct DnaUniform{
 root:Vec4,
 base:Vec4,
 up:Vec4,
 groups:[Vec4;GROUPS],
 centers:[Vec4;TOTAL], // world-space xyz, support radius in metres
 properties:[Vec4;TOTAL], // x: peak extinction, y: floor, z: vertical/horizontal radius (humilis)
 shadows_lo:[Vec4;TOTAL], // external optical depth at four lower-z corners
 shadows_hi:[Vec4;TOTAL], // and four upper-z corners
}
impl Default for DnaUniform{
 fn default()->Self{Self{root:Vec4::ZERO,base:Vec4::ZERO,up:Vec4::ZERO,groups:[Vec4::ZERO;GROUPS],centers:[Vec4::ZERO;TOTAL],
  properties:[Vec4::ZERO;TOTAL],shadows_lo:[Vec4::ZERO;TOTAL],shadows_hi:[Vec4::ZERO;TOTAL]}}
}
struct Rng(u32);
impl Rng{
 fn unit(&mut self)->f32{
  self.0^=self.0<<13;self.0^=self.0>>17;self.0^=self.0<<5;
  (self.0>>8) as f32/16777216.0
 }
 fn range(&mut self,a:f32,b:f32)->f32{a+(b-a)*self.unit()}
}
// A flat condensed core with a thin cubic transition in squared radius.
// The shell is polynomial of degree six along a ray. Four-point Gaussian
// quadrature integrates it exactly, avoiding subtraction of nearly equal
// antiderivatives at grazing angles. The core is integrated as a constant.
fn kernel(r2:f32)->f32{
 let x=((1.0-r2)/(1.0-CORE2)).clamp(0.0,1.0);
 x*x*(3.0-2.0*x)
}
fn shell_integral(impact:f32,a:f32,b:f32)->f32{
 if b<=a{return 0.0;}
 let m=(a+b)*0.5;let h=(b-a)*0.5;
 let eval=|t:f32|kernel(impact+t*t);
 h*(0.3478548451*(eval(m-h*0.8611363116)+eval(m+h*0.8611363116))
    +0.6521451549*(eval(m-h*0.3399810436)+eval(m+h*0.3399810436)))
}
fn compact_integral(impact:f32,a:f32,b:f32)->f32{
 if b<=a{return 0.0;}
 let inner=(CORE2-impact).max(0.0).sqrt();
 let l=a.max(-inner);let r=b.min(inner);
 shell_integral(impact,a,b.min(-inner))+(r-l).max(0.0)
  +shell_integral(impact,a.max(inner),b)
}
fn optical(center:Vec4,peak:f32,origin:Vec3,dir:Vec3,lo:f32,hi:f32)->f32{
 let radius=center.w;
 if radius<=0.0||peak<=0.0{return 0.0;}
 let rel=center.truncate()-origin;let mid=rel.dot(dir);
 let impact=(rel-dir*mid).length_squared()/(radius*radius);
 if impact>=1.0{return 0.0;}
 let half=(1.0-impact).sqrt();
 let a=((lo-mid)/radius).max(-half);let b=((hi-mid)/radius).min(half);
 peak*radius*compact_integral(impact,a,b)
}
// The same compact kernel in an oblate ellipsoid. Transform both the
// ray origin and direction and correct the optical path back to metres.
fn ellipsoid_vector(v:Vec3,up:Vec3,ratio:f32)->Vec3{
 v+up*v.dot(up)*(1.0/ratio-1.0)
}
fn ellipsoid_inverse(v:Vec3,up:Vec3,ratio:f32)->Vec3{
 v+up*v.dot(up)*(ratio-1.0)
}
fn ellipsoid_optical(center:Vec4,peak:f32,origin:Vec3,dir:Vec3,up:Vec3,ratio:f32,lo:f32,hi:f32)->f32{
 let local=ellipsoid_vector(origin-center.truncate(),up,ratio);
 let ray=ellipsoid_vector(dir,up,ratio);
 let speed=ray.length().max(1e-6);
 optical(Vec3::ZERO.extend(center.w),peak/speed,local,ray/speed,lo*speed,hi*speed)
}
fn bound(centers:&[Vec4])->Vec4{
 let mut lo=Vec3::splat(f32::INFINITY);let mut hi=Vec3::splat(f32::NEG_INFINITY);
 for v in centers{let margin=Vec3::splat(v.w*SUPPORT);lo=lo.min(v.truncate()-margin);hi=hi.max(v.truncate()+margin);}
 let c=(lo+hi)*0.5;
 let r=centers.iter().map(|v|v.truncate().distance(c)+v.w*SUPPORT).fold(0.0,f32::max);
 c.extend(r)
}
impl DnaUniform{
 fn generate(eye:Vec3,rotation:Quat,wind:Vec3,cumulus:bool)->Self{
  let mut d=Self::default();let mut rng=Rng(0x891f42ad);
  let up=eye.normalize_or_zero();
  let look=rotation*Vec3::NEG_Z;
  let tangent=(look-up*look.dot(up)).try_normalize().unwrap_or_else(||{
   let a=if up.y.abs()<0.9{Vec3::Y}else{Vec3::X};up.cross(a).normalize()
  });
  // Anchor the cloud 13.5 km along the surface, in the initial heading.
  let angle=(if cumulus{7500.0}else{13500.0})/RADIUS as f32;
  let up=(up*angle.cos()+tangent*angle.sin()).normalize();
  let right=tangent.cross(up).normalize();
  let forward=up.cross(right).normalize();
  // A low, connected condensation base with progressively higher towers.
  // All child billows overlap their parent; the smallest sit on exposed
  // surfaces rather than filling the already opaque interior.
  let origin=up*(RADIUS as f32+if cumulus{1600.0}else{3000.0})-wind;
  d.base=origin.extend(0.0);
  d.up=up.extend(if cumulus{1.0}else{0.0});
  // Uneven convective cells, a deep saddle, a detached bank and two
  // evaporating fragments. Offset in depth as well as across the sky.
  // Last column is condensation strength, not a screen-space opacity.
  // Eight independent fair-weather clouds at different distances,
  // heights and sizes. Each group has its own condensation floor.
  let layout=if cumulus{[
   (-2100.0,-5100.0,510.0,330.0,0.88),
   (-750.0,-2400.0,340.0,440.0,1.0),
   (2350.0,-3000.0,260.0,185.0,0.64),
   (3650.0,1200.0,460.0,420.0,0.95),
   (-5350.0,3100.0,370.0,280.0,0.78),
   (-2800.0,6200.0,520.0,540.0,0.97),
   (1050.0,4200.0,310.0,300.0,0.87),
   (6200.0,7200.0,440.0,380.0,0.72),
  ]}else{[
   (-1510.0,-420.0,470.0,640.0,1.0),(-820.0,170.0,790.0,730.0,1.0),
   (-370.0,-280.0,1320.0,490.0,0.86),(380.0,390.0,300.0,370.0,0.54),
   (1550.0,180.0,480.0,520.0,0.82),(2110.0,-400.0,650.0,300.0,0.52),
   (-2550.0,360.0,310.0,240.0,0.34),(2910.0,170.0,390.0,150.0,0.22),
  ]};
  for (g,(x,z,y,radius,strength)) in layout.into_iter().enumerate(){
   let first=g*CHILDREN;
   let c=origin+right*x+forward*z+up*y;
   let floor=if cumulus{y-0.64*radius}else{0.0};
   let lift=|p:Vec3,r:f32|p+up*(floor+0.50*r-(p-origin).dot(up)).max(0.0);
   if cumulus{
    // Humilis: broad condensation bed, shallow billows on top.
    // The vertical radius is independently encoded in properties.z.
    let angle=rng.range(0.0,std::f32::consts::TAU);
    let axis=right*angle.cos()+forward*angle.sin();
    let across=up.cross(axis).normalize();
    let width=[1.55,1.10,1.65,1.45,1.20,1.75,1.25,1.60][g];
    let thickness=[0.25,0.31,0.19,0.27,0.23,0.24,0.33,0.20][g];
    let base=c-up*(0.64*radius);
    let core_radius=[0.95,0.76,0.62];
    for i in 0..3{
     let k=i as f32-1.0;
     let rr=radius*core_radius[i]*rng.range(0.92,1.08);
     let ratio=thickness*rng.range(0.86,1.12);
     let p=base+axis*(k*radius*width*0.72)
       +across*(radius*rng.range(-0.25,0.25))
       +up*(rr*ratio*0.76);
     d.centers[first+i]=p.extend(rr);
     d.properties[first+i]=Vec4::new(rng.range(0.019,0.030)*strength,floor,ratio,0.0);
    }
    for i in 0..9{
     let p=d.centers[first+i%3];
     let a=i as f32*2.399963+rng.range(-0.45,0.45);
     let rr=p.w*rng.range(0.34,0.65);
     let ratio=(thickness*rng.range(1.3,1.9)).min(0.62);
     let horizontal=(axis*a.cos()+across*a.sin())*p.w*rng.range(0.30,0.77);
     let h=(p.truncate()-base).dot(up)+p.w*d.properties[first+i%3].z*rng.range(0.22,0.74);
     let pos=p.truncate()+horizontal+up*(h-(p.truncate()-base).dot(up)).max(0.0);
     d.centers[first+3+i]=pos.extend(rr);
     d.properties[first+3+i]=Vec4::new(rng.range(0.017,0.033)*strength,floor,ratio,0.0);
    }
    for i in 0..16{
     let parent=first+3+i%9;
     let p=d.centers[parent];
     let a=i as f32*2.399963+rng.range(-0.5,0.5);
     let rr=p.w*rng.range(0.20,0.45);
     let ratio=(thickness*rng.range(1.2,2.1)).min(0.72);
     let horizontal=(axis*a.cos()+across*a.sin())*p.w*rng.range(0.50,1.00);
     let h=p.w*d.properties[parent].z*rng.range(-0.18,0.70);
     let pos=p.truncate()+horizontal+up*h;
     let pos=pos+up*(rr*ratio*0.45-(pos-base).dot(up)).max(0.0);
     d.centers[first+12+i]=pos.extend(rr);
     d.properties[first+12+i]=Vec4::new(rng.range(0.012,0.032)*strength*if i%7==0{0.48}else{1.0},floor,ratio,0.0);
    }
   }else{
   d.centers[first]=c.extend(radius);
   d.properties[first].x=rng.range(0.010,0.016)*strength;
   for i in 0..7{
    let angle=i as f32*2.399963+rng.range(-0.25,0.25);
    let h=if cumulus{rng.range(-0.25,0.95)}else{rng.range(-0.45,0.60)};
    let radial=(right*angle.cos()+forward*angle.sin()+up*h).normalize();
    let r=radius*rng.range(0.42,0.60);
    let shear=right*(h*radius*0.40);
    let p=lift(c+radial*radius*rng.range(0.60,1.12)+shear,r);
    d.centers[first+1+i]=p.extend(r);
    d.properties[first+1+i].x=rng.range(0.011,0.024)*strength;
   }
   for i in 0..20{
    let parent=d.centers[first+1+i%7];
    let outward=(parent.truncate()-c).normalize_or_zero();
    let angle=i as f32*2.399963+rng.range(-0.45,0.45);
    let side=(right*angle.cos()+forward*angle.sin()+up*rng.range(-0.25,0.95)).normalize();
    let radial=(outward*0.82+side*0.65).normalize_or_zero();
    let r=parent.w*rng.range(0.22,0.43);
    let detached=if i%6==0{if cumulus{1.20}else{1.45}}else{1.0};
    let p=lift(parent.truncate()+radial*parent.w*rng.range(0.68,1.15)*detached,r);
    d.centers[first+8+i]=p.extend(r);
    d.properties[first+8+i].x=rng.range(0.012,0.033)*strength*if i%6==0{0.42}else{1.0};
   }
   }
   if cumulus{
    for i in first..first+CHILDREN{d.properties[i].y=floor;}
   }
   // Moment-matched far LOD for this compact radial kernel. Its normalized
   // variance per axis is approximately 0.144; mass is proportional to R^3.
   let mut mass=0.0;let mut mean=Vec3::ZERO;
   for i in first..first+CHILDREN{
    let c=d.centers[i];let ratio=if cumulus{d.properties[i].z}else{1.0};
    let m=d.properties[i].x*c.w.powi(3)*ratio;
    mass+=m;mean+=c.truncate()*m;
   }
   mean/=mass;
   let mut variance=0.0;let mut vertical_variance=0.0;
   for i in first..first+CHILDREN{
    let c=d.centers[i];let ratio=if cumulus{d.properties[i].z}else{1.0};
    let m=d.properties[i].x*c.w.powi(3)*ratio;
    if cumulus{
     let diff=c.truncate()-mean;let h=diff.dot(up);
     variance+=m*(c.w*c.w+(diff-up*h).length_squared()/(2.0*0.144));
     vertical_variance+=m*((c.w*ratio).powi(2)+h*h/0.144);
    }else{
     variance+=m*(c.w*c.w+c.truncate().distance_squared(mean)/(3.0*0.144));
    }
   }
   let s=(variance/mass).sqrt();
   let ratio=if cumulus{((vertical_variance/mass).sqrt()/s).clamp(0.12,1.0)}else{1.0};
   d.centers[FINE+g]=mean.extend(s);
   d.properties[FINE+g].x=mass/(s.powi(3)*ratio);
   d.properties[FINE+g].y=floor;
   if cumulus{d.properties[FINE+g].z=ratio;}
   let mut b=bound(&d.centers[first..first+CHILDREN]);
   b.w=b.w.max(b.truncate().distance(mean)+SUPPORT*s);
   d.groups[g]=b;
  }
  d.root=bound(&d.centers);
  d
 }
 fn other_depth(&self,index:usize,p:Vec3,sun:Vec3)->f32{
  let cumulus=self.up.w>0.5;
  let sun_recipe=if cumulus{sun}else{recipe_vector(sun,self.up.truncate())};
  let density_scale=if cumulus{1.0}else{DENSITY_SCALE};
  let speed=sun_recipe.length().max(1e-6);
  let sun=sun_recipe/speed;
  let mut tau=0.0;
  // Reject groups before tracing the finer billows. Keep the CPU lighting
  // rebuild bounded when the sun moves; the camera never triggers a rebuild.
  for g in 0..GROUPS{
   if index>=FINE&&g==index-FINE{continue;}
   let b=self.groups[g];let rel=b.truncate()-p;let mid=rel.dot(sun);
   if mid+b.w<=0.0||(rel-sun*mid).length_squared()>=b.w*b.w{continue;}
   for j in g*CHILDREN..(g+1)*CHILDREN{
    if j!=index{
     if cumulus{
      // Ignore the fully evaporated region below the condensation floor.
      let h=(p-self.base.truncate()).dot(self.up.truncate())-self.properties[j].y+24.0;
      let dy=sun.dot(self.up.truncate());
      let mut lo=0.0f32;let mut hi=f32::INFINITY;
      if dy>1e-6{lo=lo.max(-h/dy);}else if dy< -1e-6{hi=hi.min(-h/dy);}else if h<0.0{continue;}
      if hi<=lo{continue;}
      tau+=ellipsoid_optical(self.centers[j],self.properties[j].x,p,sun,self.up.truncate(),self.properties[j].z,lo,hi);
     }else{
      tau+=optical(self.centers[j],self.properties[j].x*density_scale/speed,p,sun,0.0,f32::INFINITY);
     }
    }
   }
   if tau>=24.0{return 24.0;}
  }
  tau
 }
 fn light(&mut self,sun:Vec3){
  // Eight directional shadow-cache probes per lobe. Interpolate optical
  // thickness rather than extrapolating one center gradient across a lobe.
  for i in 0..TOTAL{
   let c=self.centers[i];let p=c.truncate();let delta=c.w*CACHE_RADIUS;
   let taps:[f32;8]=std::array::from_fn(|k|{
    let corner=Vec3::new(if k&1!=0{1.0}else{-1.0},if k&2!=0{1.0}else{-1.0},
     if k&4!=0{1.0}else{-1.0});
    let offset=if self.up.w>0.5{ellipsoid_inverse(corner*delta,self.up.truncate(),self.properties[i].z)}else{corner*delta};
    self.other_depth(i,p+offset,sun)
   });
   self.shadows_lo[i]=Vec4::new(taps[0],taps[1],taps[2],taps[3]);
   self.shadows_hi[i]=Vec4::new(taps[4],taps[5],taps[6],taps[7]);
  }
 }
}
pub(super) struct DnaCache{
 data:DnaUniform,uniform:UniformBuffer<DnaUniform>,enabled:bool,sun:Option<Vec3>,initialized:bool,
}
impl DnaCache{
 pub(super) fn new(enabled:bool,cumulus:bool,eye:Vec3,rotation:Quat,wind:Vec3)->Self{
  let data=if enabled{DnaUniform::generate(eye,rotation,wind,cumulus)}else{DnaUniform::default()};
  if enabled{info!("Colibri Cloud DNA: {} fine billows + {} coarse groups, root {:?}, analytic uniform {} bytes",
   FINE,GROUPS,data.root,16*(3+GROUPS+4*TOTAL));}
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
 #[test]fn compact_integral_matches_quadrature(){
  let c=Vec4::new(10.0,1.1,0.0,3.0);
  let peak=0.13;let dir=Vec3::X;
  for (a,b) in [(0.0,30.0),(8.0,11.0),(12.0,40.0)]{
   let dt=(b-a)/20000.0;
   let sum:f32=(0..20000).map(|i|{
    let p=dir*(a+(i as f32+0.5)*dt);
    let r2=p.distance_squared(c.truncate());
    peak*kernel(r2/(c.w*c.w))*dt
   }).sum();
   assert!((optical(c,peak,Vec3::ZERO,dir,a,b)-sum).abs()<0.0002);
  }
 }
 #[test]fn compact_core_and_edge(){
  assert_eq!(kernel(0.0),1.0);
  assert_eq!(kernel(CORE2),1.0);
  assert_eq!(kernel(1.0),0.0);
  assert_eq!(kernel(1.1),0.0);
  for i in 0..100{assert!(kernel(i as f32/100.0)>=kernel((i+1) as f32/100.0));}
  assert!((optical(Vec4::new(0.0,0.0,0.0,1.0),1.0,Vec3::ZERO,Vec3::X,0.0,2.0)-compact_integral(0.0,0.0,1.0)).abs()<1e-6);
 }
 #[test]fn anisotropic_recipe_scales(){
  let up=Vec3::Y;
  assert!((recipe_vector(Vec3::X,up).length()-0.5).abs()<1e-6);
  assert!((recipe_vector(Vec3::Y,up).length()-1.0/1.4).abs()<1e-6);
 }
 #[test]fn ellipsoid_optical_paths(){
  let c=Vec3::ZERO.extend(300.0);
  let x=ellipsoid_optical(c,0.02,Vec3::ZERO,Vec3::X,Vec3::Y,0.25,0.0,1000.0);
  let y=ellipsoid_optical(c,0.02,Vec3::ZERO,Vec3::Y,Vec3::Y,0.25,0.0,1000.0);
  assert!((y/x-0.25).abs()<1e-5);
  let up=Vec3::new(0.3,0.8,0.5).normalize();
  let v=Vec3::new(12.0,-44.0,7.0);
  assert!(ellipsoid_inverse(ellipsoid_vector(v,up,0.31),up,0.31).distance(v)<1e-4);
 }
 #[test]fn generated_groups_and_light_are_finite(){
  for cumulus in [false,true]{
  let mut d=DnaUniform::generate(Vec3::Y*(RADIUS as f32+10.0),Quat::IDENTITY,Vec3::ZERO,cumulus);
  d.light(Vec3::new(0.2,1.0,-0.4).normalize());
  for i in 0..TOTAL{
   let c=d.centers[i];let g=if i<FINE{i/CHILDREN}else{i-FINE};
   assert!(c.is_finite()&&d.shadows_lo[i].is_finite()&&d.shadows_hi[i].is_finite());
   if cumulus{assert!(d.properties[i].z>0.0&&d.properties[i].z<=1.0);}
   assert!(c.truncate().distance(d.groups[g].truncate())+SUPPORT*c.w<=d.groups[g].w+0.1);
   assert!(c.truncate().distance(d.root.truncate())+SUPPORT*c.w<=d.root.w+0.1);
   assert!(d.shadows_lo[i].min_element()>=0.0&&d.shadows_hi[i].min_element()>=0.0);
  }
  }
 }
}
