//! Dense *point* data only. Source mesh is sampled at startup, not rendered.
use crate::trees::TreeGeometry;
use glam::{Vec2,Vec3};
use bytemuck::{Pod,Zeroable};
use std::time::Instant;
pub const BLOCK:usize=512;
pub const SECTORS:usize=64;
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
pub struct Point{pub xy:u32,pub z:u32,pub color:u32}
impl Point{
    fn new(p:Vec3,color:Vec3)->Self{
        let q=(p.clamp(Vec3::ZERO,Vec3::splat(15.9997))*4096.0).round().as_uvec3();
        let rgb=color.clamp(Vec3::ZERO,Vec3::ONE).to_array().map(|x|(x.powf(1.0/2.2)*255.0+0.5) as u32);
        Self{xy:q.x|(q.y<<16),z:q.z,color:rgb[0]|rgb[1]<<8|rgb[2]<<16|0xff000000}
    }
    pub fn pos(self)->Vec3{Vec3::new((self.xy&65535) as f32,(self.xy>>16) as f32,self.z as f32)/4096.0}
}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
pub struct Block{pub lo:[f32;3],pub start:u32,pub hi:[f32;3],pub count:u32}
pub struct Cloud{pub bins:Vec<Vec<Point>>,pub count:usize,pub center:Vec3,pub height:f32,pub spacing:f32}
struct Triangle{anchor:Vec3,e1:Vec3,e2:Vec3,patch:usize,cdf:f64}
pub(crate) fn generate_stratified_from_geometry(geo:&TreeGeometry,model:usize,count:usize,lo:Vec3,hi:Vec3)->Result<Cloud,Box<dyn std::error::Error>>{
    if count==0{return Err("point count must be positive".into());}
    let t=Instant::now();
    let ids=0..geo.patches.len();
    let mut triangles=Vec::new();let mut area=0.0f64;
    for id in ids{
        let (anchor,e1,e2)=geo.patches[id].point_sample_triangle();
        let a=e1.cross(e2).length() as f64;
        if a.is_finite()&&a>1e-10{area+=a;triangles.push(Triangle{anchor,e1,e2,patch:id,cdf:area});}
    }
    if triangles.is_empty(){return Err("empty model surface".into());}
    let center=(lo+hi)*0.5;
    // Sector first, then 0.25m height and 0.5m radial cell. No per-frame sort.
    const HEIGHT:usize=64;const RADIAL:usize=32;
    let mut bins:Vec<Vec<Point>>=(0..SECTORS*HEIGHT*RADIAL).map(|_|Vec::new()).collect();
    let mut accepted=0;let mut attempts=0u64;
    // R3 additive low-discrepancy sequence: area CDF + two barycentric
    // coordinates. Advance on rejected alpha samples too.
    let mut sequence=[0.5f64;3];
    let increment=[0.8191725133961645,0.6710436067037893,0.5497004779019703];
    while accepted<count{
        attempts+=1;
        if attempts>(count as u64).saturating_mul(100).saturating_add(1000){return Err("too many alpha-rejected samples".into());}
        for j in 0..3{sequence[j]=(sequence[j]+increment[j]).fract();}
        let [a,bu,bv]=sequence;
        let a=a*area;
        let i=triangles.partition_point(|t|t.cdf<=a).min(triangles.len()-1);
        let tr=&triangles[i];let patch=&geo.patches[tr.patch];
        let mut u=bu as f32;let mut v=bv as f32;
        if u+v>1.0{u=1.0-u;v=1.0-v;}
        let b=Vec2::new(u,v);
        if !geo.alpha_visible(patch,b){continue;}
        let p=tr.anchor+tr.e1*u+tr.e2*v;
        let (color,n)=geo.surface(patch,b);
        let color=color*(0.45+0.55*n.dot(Vec3::new(-0.5,0.8,-0.4).normalize()).abs());
        let point=Point::new(p,color);let q=point.pos();
        let d=q-center;
        let sector=((d.z.atan2(d.x).rem_euclid(std::f32::consts::TAU)/std::f32::consts::TAU*SECTORS as f32) as usize).min(SECTORS-1);
        let h=((q.y*4.0) as usize).min(HEIGHT-1);
        let radial=((d.x.hypot(d.z)*2.0) as usize).min(RADIAL-1);
        bins[(sector*HEIGHT+h)*RADIAL+radial].push(point);
        accepted+=1;
        if accepted%10_000_000==0{println!("sampled {accepted}/{count} points");}
    }
    println!("Dense model={model}: {count} points, {} source patches, {attempts} attempts, {:.2?}",triangles.len(),t.elapsed());
    // Cross-product area is twice triangle area. Acceptance estimates alpha-visible area.
    let visible_area=0.5*area*count as f64/attempts as f64;
    let spacing=(visible_area/count as f64).sqrt() as f32;
    println!("Estimated visible surface area={visible_area:.3} m2, mean sample spacing={spacing:.6} m");
    Ok(Cloud{bins,count,center,height:(hi.y-lo.y).max(1.0),spacing})
}
