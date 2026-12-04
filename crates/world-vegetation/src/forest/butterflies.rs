//! Local animated butterflies made directly from sampled mathematical surfaces.
//! Each wing and body shares a persistent point cloud with all its instances.
use std::{f32::consts::{PI, TAU}, sync::Arc};
use bevy::{math::DVec3, prelude::*};
use igor_renderer::plant_gpu::{PlantGeometry, PlantPatch, PlantPoint};
use world_core::{planet::{RADIUS, WATER_SURFACE_ELEVATION}, SurfaceHeights};

const VARIANTS: usize = 6;
const COUNT: usize = 24;
const WING_POINTS: usize = 16_384;
const BODY_POINTS: usize = 4_096;
const RANGE: f64 = 55.0;

#[derive(Clone, Copy)]
struct Sample { p: Vec3, n: Vec3, c: Vec3 }

fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846ca68b);
    x ^ (x >> 16)
}
fn unit(x: u32) -> f32 { (hash(x) >> 8) as f32 / 16_777_216.0 }
fn q8(x: f32) -> u32 { (x.clamp(0.0,1.0)*255.0).round() as u32 }
fn q16(x: f32) -> u32 { (x.clamp(0.0,1.0)*65535.0).round() as u32 }
fn encode(samples: Vec<Sample>, area: f32) -> Arc<PlantGeometry> {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for s in &samples { lo = lo.min(s.p); hi = hi.max(s.p); }
    let extent = (hi-lo).max(Vec3::splat(1e-6));
    let points = samples.into_iter().map(|s| {
        let p=(s.p-lo)/extent;
        let n=s.n.normalize_or_zero()*0.5+Vec3::splat(0.5);
        PlantPoint([q16(p.x)|(q16(p.y)<<16),q16(p.z),
            q8(n.x)|(q8(n.y)<<8)|(q8(n.z)<<16),
            q8(s.c.x)|(q8(s.c.y)<<8)|(q8(s.c.z)<<16)|0xff000000])
    }).collect();
    Arc::new(PlantGeometry {
        points,
            dna: None,
        min: igor_renderer::glam::Vec3::from_array(lo.to_array()),
        extent: igor_renderer::glam::Vec3::from_array(extent.to_array()),
        area,
    })
}

fn palette(v: usize) -> (Vec3,Vec3,Vec3) {
    // Linear display colors: blue morpho, monarch-inspired, emerald,
    // yellow swallowtail, red lacewing, and ivory with dark markings.
    let colors = [
        ([0.025,0.28,0.95],[0.015,0.07,0.29],[0.004,0.009,0.022]),
        ([0.98,0.30,0.035],[0.78,0.10,0.012],[0.022,0.012,0.006]),
        ([0.035,0.80,0.34],[0.012,0.19,0.11],[0.009,0.019,0.012]),
        ([0.95,0.78,0.12],[0.92,0.48,0.035],[0.025,0.019,0.008]),
        ([0.88,0.085,0.13],[0.47,0.018,0.04],[0.018,0.007,0.013]),
        ([0.90,0.87,0.66],[0.38,0.51,0.66],[0.025,0.028,0.036]),
    ];
    let (a,b,c)=colors[v];
    (Vec3::from_array(a),Vec3::from_array(b),Vec3::from_array(c))
}

// Right wing in local X/Z; both lobes are a single continuous point surface.
// Root at X=0, head toward +Z. No mesh, faces or triangle sampling.
fn wing(v: usize) -> Arc<PlantGeometry> {
    let (base,accent,dark)=palette(v);
    let mut points=Vec::with_capacity(WING_POINTS);
    let mut i=0u32;
    while points.len()<WING_POINTS {
        let seed=i.wrapping_mul(0x9e3779b9);
        i+=1;
        let x=unit(seed^17)*0.116;
        let z=unit(seed^93)*0.156-0.080;
        let fz=(z-0.027-0.37*(x-0.052))/0.048;
        let fore=((x-0.051)/0.061).powi(2)+fz*fz;
        let hz=(z+0.030+0.14*(x-0.038))/0.046;
        let hind=((x-0.038)/0.045).powi(2)+hz*hz;
        let edge=fore.min(hind);
        let theta=z.atan2(x.max(0.0001));
        let scallop=1.0+0.034*(theta*21.0).sin();
        if edge>scallop || x<0.003 { continue; }
        let y=0.0038*(x/0.116).sin()*((z+0.013)*22.0).cos();
        let normal=Vec3::new(-0.0328*(x/0.116).cos()*((z+0.013)*22.0).cos(),
            1.0,0.0836*(x/0.116).sin()*((z+0.013)*22.0).sin());
        let radial=(x*x+z*z).sqrt();
        let mut color=base.lerp(accent,(radial/0.14).clamp(0.0,1.0)*0.40);
        let margin=if v==0 {0.76} else {0.83};
        if edge>margin {
            color=dark;
            // Small pale spots embedded in the dark margin.
            let spot=(theta*12.0+0.7).sin();
            if v!=0 && edge<0.96 && spot>0.88 { color=Vec3::splat(0.84); }
        } else {
            // Radial primary veins and fine branching veins.
            let vein=(theta*8.0+0.18*(radial*88.0).sin()).sin().abs()*radial;
            let secondary=(theta*19.0-radial*54.0).sin().abs()*radial;
            if vein<0.00075 || (secondary<0.00036 && radial>0.038) {
                color=color.lerp(dark,if v==1||v==3 {0.82} else {0.48});
            }
            if v==2 && (radial-0.067).abs()<0.007 { color=accent.lerp(base,0.55); }
            if v==4 && z<0.0 && (radial-0.052).abs()<0.008 { color=dark; }
            if v==5 && (radial-0.061).abs()<0.005 { color=dark; }
        }
        // Tiny scale-color variations without changing silhouette.
        color*=0.86+0.28*unit(seed^121);
        points.push(Sample{p:Vec3::new(x,y,z),n:normal,c:color});
    }
    encode(points,0.012)
}

fn ellipsoid(center:Vec3,radii:Vec3,u:f32,v:f32,color:Vec3)->Sample {
    let z=2.0*u-1.0;
    let r=(1.0-z*z).max(0.0).sqrt();
    let a=TAU*v;
    let n=Vec3::new(r*a.cos(),r*a.sin(),z);
    Sample{p:center+n*radii,n:n/radii,c:color}
}
fn body(v:usize)->Arc<PlantGeometry> {
    let (_,accent,dark)=palette(v);
    let mut points=Vec::with_capacity(BODY_POINTS);
    for i in 0..BODY_POINTS {
        let seed=(i as u32).wrapping_mul(0x85ebca6b);
        let u=unit(seed^11);
        let w=unit(seed^37);
        let segment=i%16;
        let c=dark.lerp(accent,0.12+0.14*unit(seed^89));
        let s=match segment {
            0..=6=>ellipsoid(Vec3::new(0.0,0.001,-0.025),Vec3::new(0.006,0.007,0.032),u,w,c),
            7..=10=>ellipsoid(Vec3::new(0.0,0.001,0.007),Vec3::new(0.010,0.011,0.018),u,w,c),
            11..=12=>ellipsoid(Vec3::new(0.0,0.003,0.026),Vec3::new(0.007,0.007,0.008),u,w,c),
            13..=14=>{
                let sign=if segment==13 {1.0} else {-1.0};
                let p=Vec3::new(sign*(0.003+0.023*u*u),0.007+0.021*u,0.029+0.026*u);
                let n=Vec3::new((TAU*w).cos(),(TAU*w).sin(),0.0);
                Sample{p:p+n*0.0011,n,c:dark.lerp(Vec3::splat(0.18),0.35)}
            }
            _=>{
                let leg=(hash(seed^44)%6) as usize;
                let side=if leg%2==0 {1.0} else {-1.0};
                let start=0.011-(leg/2) as f32*0.013;
                let p=Vec3::new(side*(0.005+0.011*u),-0.005-0.012*u,start-0.008*u);
                let n=Vec3::new((TAU*w).cos(),0.0,(TAU*w).sin());
                Sample{p:p+n*0.0008,n,c:dark.lerp(Vec3::splat(0.16),0.30)}
            }
        };
        points.push(s);
    }
    encode(points,0.003)
}

struct Model { wing:Arc<PlantGeometry>, body:Arc<PlantGeometry> }
struct Site { up:DVec3, height:f64, phase:f64, variant:usize, scale:f32, radius:f64 }
pub(super) struct Butterflies {
    models:Vec<Model>, sites:Vec<Site>, center:Option<DVec3>,
}
impl Butterflies {
    pub(super) fn new()->Self {
        let models=(0..VARIANTS).map(|v|Model{wing:wing(v),body:body(v)}).collect();
        info!("Colibri butterflies: six procedural species-style palettes, {} shared points, no meshes",VARIANTS*(WING_POINTS+BODY_POINTS));
        Self{models,sites:Vec::new(),center:None}
    }

    fn populate(&mut self, eye:DVec3, up:DVec3, ground:f64, heights:&SurfaceHeights) {
        self.sites.clear();
        let center=up*(RADIUS+ground);
        self.center=Some(center);
        let east=up.any_orthonormal_vector();
        let north=up.cross(east);
        let cell=(center/16.0).floor();
        let seed=hash((cell.x as i32 as u32).wrapping_mul(73856093)
            ^(cell.y as i32 as u32).wrapping_mul(19349663)
            ^(cell.z as i32 as u32).wrapping_mul(83492791));
        for i in 0..COUNT*4 {
            if self.sites.len()>=COUNT {break;}
            let key=seed.wrapping_add((i as u32).wrapping_mul(0x9e3779b9));
            let angle=f64::from(unit(key^5))*std::f64::consts::TAU;
            let r=f64::from(unit(key^7));
            let radius=match self.sites.len() {
                0..=7=>3.0+r*6.0,
                8..=15=>8.0+r*14.0,
                _=>22.0+r*25.0,
            };
            let dir=(center+east*(angle.cos()*radius)+north*(angle.sin()*radius)).normalize();
            let Some(h)=heights.sample(dir) else {continue;};
            if h<WATER_SURFACE_ELEVATION+0.4 || h>3000.0
                || heights.construction_clears(dir) || heights.open_water_at(dir,h).is_some() {continue;}
            if eye.distance(dir*(RADIUS+h))>RANGE {continue;}
            self.sites.push(Site{up:dir,height:h,phase:f64::from(unit(key^19))*40.0,
                variant:i%VARIANTS,scale:0.72+unit(key^41)*0.47,
                radius:0.8+f64::from(unit(key^67))*2.2});
        }
    }

    pub(super) fn append(&mut self,eye:DVec3,time:f64,heights:&SurfaceHeights,out:&mut Vec<PlantPatch>) {
        let Some(up)=eye.try_normalize() else {return;};
        let Some(ground)=heights.sample(up) else {return;};
        if eye.length()-RADIUS-ground>34.0 || ground>3000.0 {return;}
        let center=up*(RADIUS+ground);
        if self.center.is_none_or(|old|old.distance(center)>26.0) {
            self.populate(eye,up,ground,heights);
        }
        for site in &self.sites {
            let origin=site.up*(RADIUS+site.height);
            if eye.distance(origin)>RANGE+site.radius+4.0 {continue;}
            let east=site.up.any_orthonormal_vector();
            let north=site.up.cross(east);
            let t=time+site.phase;
            let a=t*0.66;
            let b=t*0.92;
            let drift=east*(site.radius*a.cos())+north*(site.radius*0.72*b.sin());
            let dir=(origin+drift).normalize();
            let floor=heights.sample(dir).unwrap_or(site.height);
            if floor<WATER_SURFACE_ELEVATION+0.15 {continue;}
            let height=0.78+0.48*(t*1.1).sin()+0.12*(t*5.2).sin();
            let pos=dir*(RADIUS+floor+height);
            let distance=eye.distance(pos);
            let coverage=(1.0-((distance-39.0)/(RANGE-39.0)).clamp(0.0,1.0)) as f32;
            if coverage<=0.0 {continue;}
            let tangent=east*(-site.radius*0.66*a.sin())+north*(site.radius*0.72*0.92*b.cos());
            let forward=(tangent-dir*tangent.dot(dir)).normalize_or_zero().as_vec3();
            if forward.length_squared()<0.1 {continue;}
            let up=dir.as_vec3();
            let right=up.cross(forward).normalize();
            let rotation=Quat::from_mat3(&Mat3::from_cols(right,forward.cross(right),forward));
            let bank=0.15*(t*1.3).sin() as f32;
            let rotation=rotation*Quat::from_rotation_z(bank);
            let flap=(0.24+0.94*(t*std::f64::consts::TAU*7.0).sin()) as f32;
            let model=&self.models[site.variant];
            let patch=|g:&Arc<PlantGeometry>,q:Quat|PlantPatch{
                anchor:pos.to_array(),rotation:q.to_array(),scale:[site.scale;3],phase:0.0,
                instance_wind:false,geometry:Arc::clone(g),coverage,
            };
            out.push(patch(&model.body,rotation));
            out.push(patch(&model.wing,rotation*Quat::from_rotation_z(flap)));
            out.push(patch(&model.wing,rotation*Quat::from_rotation_z(PI-flap)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn procedural_clouds_are_bounded_and_complete() {
        for v in 0..VARIANTS {
            let w=wing(v);
            let b=body(v);
            assert_eq!(w.points.len(),WING_POINTS);
            assert_eq!(b.points.len(),BODY_POINTS);
            assert!(w.min.is_finite() && w.extent.is_finite());
            assert!(b.min.is_finite() && b.extent.is_finite());
            assert!(w.min.x>=0.0 && w.min.x+w.extent.x<=0.1161);
            assert!(w.extent.x>0.09 && w.extent.z>0.10);
        }
    }
}
