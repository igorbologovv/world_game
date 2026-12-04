use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use serde::Deserialize;
use serde_json::Value;
use std::{path::{Path, PathBuf}, fs};
use super::Error;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct End {
    pub center: [f32;4],
    pub u: [f32;4],
    pub v: [f32;4],
    pub colors: [[f32;4];4],
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Span {
    pub a: End,
    pub b: End,
    // start, count, axial grid, transverse grid
    pub grid: [u32;4],
    // kind: circle, diamond, blade, cap; cap orientation in y
    pub flags: [u32;4],
}
#[derive(Deserialize)]
struct Descriptor {
    format: String,
    source_triangles: usize,
    represented_triangles: usize,
    parts: Vec<Part>,
    unsupported: Vec<Value>,
}
#[derive(Deserialize)]
struct Part {
    kind: String,
    #[serde(default)] caps: [bool;2],
    #[serde(default)] cross_section: String,
    #[serde(default)] closed: bool,
    sections: Vec<Section>,
}
#[derive(Deserialize)]
struct Section {
    center: [f32;3],
    #[serde(default)] radius: f32,
    #[serde(default)] axis_u: [f32;3],
    #[serde(default)] axis_v: [f32;3],
    #[serde(default)] left: [f32;3],
    #[serde(default)] right: [f32;3],
    #[serde(default)] color: Value,
    #[serde(default)] ring_colors: Vec<Value>,
    #[serde(default)] underside: Option<Box<Section>>,
}
fn rgb(v: &Value) -> [f32;4] {
    let mut c=[0.13,0.32,0.07,1.0];
    if let Some(a)=v.as_array() {
        for (i,x) in a.iter().take(3).enumerate() {
            if let Some(x)=x.as_f64() { c[i]=(x as f32).clamp(0.0,1.0); }
        }
    }
    c
}
fn arr(a:[f32;3],w:f32)->[f32;4] { [a[0],a[1],a[2],w] }
fn xyz(a:[f32;4])->Vec3 { Vec3::new(a[0],a[1],a[2]) }
fn end(s:&Section,blade:bool)->End {
    let mut colors=[rgb(&s.color);4];
    if blade {
        if let Some(a)=s.color.as_array() {
            for (i,v) in a.iter().take(3).enumerate() { colors[i]=rgb(v); }
        }
    } else if s.ring_colors.len()==4 {
        for (i,v) in s.ring_colors.iter().enumerate() { colors[i]=rgb(v); }
    }
    End{center:arr(s.center,s.radius),u:arr(if blade{s.left}else{s.axis_u},0.0),
        v:arr(if blade{s.right}else{s.axis_v},0.0),colors}
}
fn span(a:End,b:End,kind:u32,side:u32)->Span {
    Span{a,b,grid:[0;4],flags:[kind,side,0,0]}
}
pub struct Plant {
    pub name:String,
    pub source:usize,
    pub represented:usize,
    pub unsupported:usize,
    pub tubes:usize,
    pub blades:usize,
    pub bytes:usize,
    pub spans:Vec<Span>,
    pub center:Vec3,
    pub radius:f32,
    pub ground:f32,
}
impl Plant {
    pub fn load(path:&Path)->Result<Self,Error> {
        let bytes=fs::read(path)?;
        let d:Descriptor=serde_json::from_slice(&bytes)?;
        if d.format!="colibri-plant-dna-v1" {return Err("unsupported DNA format".into());}
        let mut spans=Vec::new();
        let (mut tubes,mut blades)=(0,0);
        for p in &d.parts {
            if p.sections.len()<2 {return Err("part has fewer than two sections".into());}
            let blade=p.kind=="blade";
            let kind=match p.kind.as_str() {"blade"=>{blades+=1;2},"tube"=>{tubes+=1;if p.cross_section=="polygon4"{1}else{0}},_=>return Err("unknown DNA part".into())};
            for pair in p.sections.windows(2) {
                spans.push(span(end(&pair[0],blade),end(&pair[1],blade),kind,0));
                if blade && p.closed {
                    let a=pair[0].underside.as_ref().ok_or("missing closed blade underside")?;
                    let b=pair[1].underside.as_ref().ok_or("missing closed blade underside")?;
                    spans.push(span(end(a,true),end(b,true),2,1));
                }
            }
            if !blade {
                for (i,s) in [p.sections.first().unwrap(),p.sections.last().unwrap()].into_iter().enumerate() {
                    if p.caps[i] && s.radius>0.0 {let e=end(s,false);spans.push(span(e,e,3,i as u32));}
                }
            }
        }
        if spans.is_empty() || spans.len()>100_000 {return Err("empty or oversized plant".into());}
        let mut lo=Vec3::splat(f32::INFINITY);
        let mut hi=Vec3::splat(f32::NEG_INFINITY);
        for s in &spans {
            for e in [s.a,s.b] {
                let c=xyz(e.center);
                let u=xyz(e.u);
                let v=xyz(e.v);
                if !c.is_finite() || !u.is_finite() || !v.is_finite() || !e.center[3].is_finite() || e.center[3]<0.0 {return Err("invalid control section".into());}
                let delta=if s.flags[0]==2 {u.abs().max(v.abs())} else {Vec3::splat(e.center[3])};
                lo=lo.min(c-delta);hi=hi.max(c+delta);
            }
        }
        let center=(lo+hi)*0.5;
        let radius=((hi-lo).length()*0.5).max(0.005);
        let name=path.file_name().unwrap_or_default().to_string_lossy().trim_end_matches(".dna.json").to_owned();
        Ok(Self{name,source:d.source_triangles,represented:d.represented_triangles,
            unsupported:d.unsupported.len(),tubes,blades,bytes:bytes.len(),spans,center,radius,ground:lo.y})
    }
    // Only the integer sampling schedule is camera-dependent. No expanded
    // positions, normals, triangles or per-point descriptors are stored.
    pub fn schedule(&mut self,eye:Vec3,focal:f32,pixel_step:f32)->u32 {
        const BUDGET:u32=1_500_000;
        let mut step=pixel_step.max(0.5);
        let mut total=0;
        for _ in 0..16 {
            total=0;
            for s in &mut self.spans {
                let a=xyz(s.a.center);let b=xyz(s.b.center);
                let r=s.a.center[3].max(s.b.center[3]);
                let u=xyz(s.a.u).length().max(xyz(s.b.u).length());
                let v=xyz(s.a.v).length().max(xyz(s.b.v).length());
                let is_blade=s.flags[0]==2;
                let extent=if is_blade{u.max(v)}else{r};
                let distance=(eye.distance((a+b)*0.5)-(b-a).length()*0.5-extent).max(self.radius*0.025);
                let scale=focal/distance/step;
                let axial=if s.flags[0]==3 {r} else {(b-a).length()+
                    if is_blade{(xyz(s.b.u)-xyz(s.a.u)).length().max((xyz(s.b.v)-xyz(s.a.v)).length())}
                    else {(s.b.center[3]-s.a.center[3]).abs()}};
                let transverse=if is_blade{u+v}else{std::f32::consts::TAU*r};
                let nx=(axial*scale).ceil().clamp(1.0,1024.0) as u32;
                let min_y=if is_blade{2}else{4};
                let ny=((transverse*scale).ceil().clamp(min_y as f32,1024.0) as u32).div_ceil(min_y)*min_y;
                let count=nx*ny;
                s.grid=[total,count,nx,ny];
                total=total.saturating_add(count);
            }
            if total<=BUDGET {break;}
            step*=((total as f32/BUDGET as f32).sqrt()*1.08).max(1.2);
        }
        // A pathological descriptor is rejected before upload rather than
        // drawing a prefix with incorrect instance mapping.
        total
    }
}
pub fn paths(dir:&Path)->Result<Vec<PathBuf>,Error> {
    let mut out=Vec::new();
    for p in fs::read_dir(dir)? {
        let p=p?.path();
        if p.file_name().is_some_and(|n|n.to_string_lossy().ends_with(".dna.json")) {out.push(p);}
    }
    out.sort();
    if out.is_empty() {return Err("no .dna.json files; run tools/plant_dna_compile.py --all first".into());}
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout() {
        assert_eq!(std::mem::size_of::<End>(),112);
        assert_eq!(std::mem::size_of::<Span>(),256);
    }
    #[test]
    fn colors() {
        assert_eq!(rgb(&serde_json::json!([0.2,0.4,0.6,1.0])),[0.2,0.4,0.6,1.0]);
    }
}
