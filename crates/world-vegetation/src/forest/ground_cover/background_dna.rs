//! Small shared botanical recipes, generated once per catalogue.
//! The existing terrain/seed layout selects and transforms these shapes.
//! No intermediate MeshBuilder, triangle indices or full CPU point clouds.
use std::sync::Arc;
use bevy::prelude::*;
use igor_renderer::plant_gpu::{dna::{self,RecipeBuilder},PlantGeometry};
use super::{BackgroundKind,Random};

pub(super) struct Template{
 pub(super) geometry:Arc<PlantGeometry>,
 pub(super) preview:PlantGeometry,
 pub(super) blooms:Vec<Vec3>,
}
pub(super) struct Catalogue{
 grass:[[Template;3];3],reeds:[[Template;3];3],stones:[[Template;3];3],
 ferns:[Template;3],flowers:[Template;4],
}
impl Catalogue{
 pub(super) fn new()->Self{
  let variants=|kind,seed:u64|std::array::from_fn(|wet|
   std::array::from_fn(|variant|make(kind,seed+variant as u64,wet as f32*0.5,None)));
  Self{
   grass:variants(BackgroundKind::Grass,82),reeds:variants(BackgroundKind::Reed,982),
   stones:variants(BackgroundKind::Gravel,1922),
   ferns:std::array::from_fn(|i|make(BackgroundKind::Fern,1282+i as u64,0.5,None)),
   flowers:std::array::from_fn(|i|make(BackgroundKind::Flower,1822+i as u64,0.5,Some(i))),
  }
 }
 pub(super) fn get(&self,kind:BackgroundKind,wet:f32,rng:&Random)->&Template{
  let v=((rng.0>>31)%3) as usize;
  let w=(wet.clamp(0.0,1.0)*2.0).round() as usize;
  match kind{
   BackgroundKind::Grass=>&self.grass[w][v],
   BackgroundKind::Reed=>&self.reeds[w][v],
   BackgroundKind::Gravel=>&self.stones[w][v],
   BackgroundKind::Fern=>&self.ferns[v],
   BackgroundKind::Flower=>&self.flowers[(Random(rng.0).next_u32()%4) as usize],
  }
 }
}
fn section(p:Vec3,w:Vec3)->[[f32;3];3]{[p.to_array(),(-w).to_array(),w.to_array()]}
fn colors(c:Vec3,k:[f32;3])->[[f32;3];3]{k.map(|s|(c*s).to_array())}
fn ribbon(b:&mut RecipeBuilder,start:Vec3,tip:Vec3,width:Vec3,c:Vec3){
 let delta=tip-start;
 let middle=start+delta*0.46+Vec3::Y*delta.length()*0.21;
 let a=section(start,width*0.55);let m=section(middle,width);let e=section(tip,Vec3::ZERO);
 let ca=colors(c,[0.43,0.465,0.50]);let cm=colors(c,[0.76,0.83,0.90]);let ce=colors(c,[1.20;3]);
 b.blade_span(a,m,ca,cm);b.blade_span(m,e,cm,ce);
}
fn axis(angle:f32)->Vec3{let(s,c)=angle.sin_cos();Vec3::new(c,0.0,s)}
fn make(kind:BackgroundKind,seed:u64,wet:f32,flower_color:Option<usize>)->Template{
 let mut b=RecipeBuilder::default();let mut rng=Random::new(seed);let mut blooms=Vec::new();
 match kind{
  BackgroundKind::Grass|BackgroundKind::Reed=>{
   let reed=kind==BackgroundKind::Reed;
   let color=Vec3::new(0.18,0.22,0.043).lerp(Vec3::new(0.068,0.23,0.046),wet);
   for blade in 0..if reed{8}else{6}{
    let d=axis(blade as f32*2.39996+rng.range(-0.28,0.28));
    let start=d*rng.range(0.03,0.24);
    let height=if reed{rng.range(0.75,1.52)}else{rng.range(0.28,0.67)};
    let tip=start+Vec3::Y*height+d*rng.range(0.08,0.47);
    let tint=color*rng.range(0.73,1.36);
    ribbon(&mut b,start,tip,Vec3::Y.cross(d)*rng.range(0.018,0.044),tint);
    if reed&&blade%3==0{
     let head=tip+Vec3::Y*0.18;let c=Vec3::new(0.22,0.125,0.036);
     ribbon(&mut b,tip-Vec3::Y*0.08,head,d*0.039,c);
     ribbon(&mut b,tip-Vec3::Y*0.08,head,d.cross(Vec3::Y)*0.039,c);
    }
   }
  }
  BackgroundKind::Fern=>{
   for frond in 0..6{
    let f=axis(frond as f32*2.39996);let side=Vec3::Y.cross(f);
    let length=rng.range(0.57,1.06);let green=Vec3::new(0.069,0.28,0.058)*rng.range(0.75,1.22);
    let shape=|t:f32|f*length*t+Vec3::Y*(0.22+1.9*t-1.36*t*t)*length;
    ribbon(&mut b,Vec3::ZERO,shape(0.64),side*0.023,green);
    for row in 1..=5{
     let t=row as f32/6.0;let spread=(std::f32::consts::PI*t).sin()*length*0.28;
     for sign in [-1.0,1.0]{
      ribbon(&mut b,shape(t),shape((t+0.18).min(1.0))+side*spread*sign,f*spread*0.18,green);
     }
    }
    ribbon(&mut b,shape(0.62),shape(1.0),side*0.05,green*1.16);
   }
  }
  BackgroundKind::Flower=>{
   let color=[Vec3::new(0.72,0.53,0.13),Vec3::new(0.48,0.21,0.64),
    Vec3::new(0.77,0.75,0.61),Vec3::new(0.63,0.26,0.35)][flower_color.unwrap_or(0)];
   let green=Vec3::new(0.084,0.23,0.032);
   for stem in 0..4{
    let d=axis(stem as f32*2.4);let start=d*rng.range(0.02,0.22);
    let bloom=start+Vec3::Y*rng.range(0.40,0.77)+d*0.11;
    ribbon(&mut b,start,bloom,d*0.019,green);
    let leaf=start.lerp(bloom,0.48);
    ribbon(&mut b,leaf,leaf+d*0.23+Vec3::Y*0.13,Vec3::Y.cross(d)*0.042,green);
    let crown=bloom+Vec3::Y*0.027;
    blooms.push(crown);
    for petal in 0..5{
     let d=axis(petal as f32*std::f32::consts::TAU/5.0);
     let width=d.cross(Vec3::Y)*0.044;
     let a=section(crown,Vec3::ZERO);let m=section(bloom+d*0.085,width);
     let e=section(bloom+d*0.125+Vec3::Y*0.034,Vec3::ZERO);
     let ca=colors(Vec3::new(0.65,0.33,0.055),[1.0;3]);let cm=colors(color,[0.82,0.88,0.94]);let ce=colors(color,[1.0;3]);
     b.blade_span(a,m,ca,cm);b.blade_span(m,e,cm,ce);
    }
   }
  }
  BackgroundKind::Gravel=>{
   let tone=Vec3::new(0.22,0.20,0.16).lerp(Vec3::new(0.087,0.095,0.076),wet);
   for rock in 0..3{
    let center=axis(rock as f32*2.39996)*rng.range(0.03,0.27)+Vec3::Y*0.12;
    let r=rng.range(0.075,0.26);let c=tone*rng.range(0.83,1.19);let aspect=rng.range(0.72,1.0);
    // Closed pebble profile built from Tube spans; no polygonal rock mesh.
    let profile=[(-0.25,0.0),(-0.12,0.86),(0.06,1.0),(0.42,0.64),(0.58,0.0)];
    for pair in profile.windows(2){
     let (y0,r0)=pair[0];let (y1,r1)=pair[1];
     b.tube_span((center+Vec3::Y*(r*y0)).to_array(),(center+Vec3::Y*(r*y1)).to_array(),r*r0,r*r1,aspect,c.to_array());
    }
   }
  }
 }
 let geometry=Arc::new(b.finish(0.004,65536).expect("nonempty botanical recipe"));
 let n=match kind{BackgroundKind::Grass=>16,BackgroundKind::Reed=>25,_=>24};
 let preview=dna::preview(&geometry,n);
 Template{geometry,preview,blooms}
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn catalogue_is_analytic_and_shared(){
  let c=Catalogue::new();let rng=Random::new(12);
  for kind in [BackgroundKind::Grass,BackgroundKind::Reed,BackgroundKind::Fern,BackgroundKind::Flower,BackgroundKind::Gravel]{
   for wet in [0.0,0.5,1.0]{
    let a=c.get(kind,wet,&rng);let b=c.get(kind,wet,&rng);
    assert!(Arc::ptr_eq(&a.geometry,&b.geometry));assert!(a.geometry.dna.is_some());
    assert!(a.geometry.points.is_empty());assert!(a.geometry.point_count()<=65536);
    assert!(!a.preview.points.is_empty());
    assert_eq!(a.blooms.len(),if kind==BackgroundKind::Flower{4}else{0});
   }
  }
 }
}
