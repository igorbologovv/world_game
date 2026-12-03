//! Camera-only spatial LOD for shared recipes and dense point blocks.
use crate::{Bounds,dense_points::Block};
use glam::Vec3;
use std::collections::BTreeMap;
pub(super) const LEVELS:usize=5;
pub(super) type Cell=[i32;3];
#[derive(Clone,Copy)]
pub(super) struct Run{
 pub cell:Cell,pub first:u32,pub end:u32,pub samples:u64,pub bounds:Bounds,
}
/// IGP's first five levels use aligned cells of 0.25, 0.5, 1, 2 and
/// 4 m. All five therefore share a 4 m grid without splitting blocks.
pub(super) fn packed_runs(blocks: &[Block]) -> Option<Vec<Run>> {
    let mut runs: Vec<Run> = Vec::new();
    for (i, block) in blocks.iter().enumerate() {
        let bounds = Bounds { lo: block.lo.into(), hi: block.hi.into() };
        let cell = (bounds.lo / 4.0).floor().as_ivec3();
        if bounds.hi.cmpge((cell.as_vec3() + 1.0) * 4.0).any() {
            return None;
        }
        let cell = cell.to_array();
        let samples = u64::from(block.count & 0x7fff_ffff);
        if let Some(run) = runs.last_mut().filter(|run| run.cell == cell) {
            run.end += 1;
            run.samples += samples;
            run.bounds.merge(bounds);
        } else {
            runs.push(Run { cell, first: i as u32, end: i as u32 + 1, samples, bounds });
        }
    }
    Some(runs)
}
#[derive(Default)]
pub(super) struct Page{
 pub words:Vec<u32>,pub blocks:Vec<Block>,pub runs:Vec<Run>,
}
#[derive(Clone,Copy)]
struct Segment{descriptor:u32,offset:u32,len:u32,bounds:Bounds}
fn geometry(recipes:&[u32],d:u32)->(Cell,Bounds){
 let i=d as usize;
 let read=|o:usize|Vec3::new(f32::from_bits(recipes[i+o]),f32::from_bits(recipes[i+o+1]),f32::from_bits(recipes[i+o+2]));
 let a=read(0);let b=a+read(3);let c=a+read(6);
 let cell=(a/1.5).floor().as_ivec3().to_array();
 let margin=Vec3::splat(0.001);
 (cell,Bounds{lo:a.min(b).min(c)-margin,hi:a.max(b).max(c)+margin})
}
fn flush(out:&mut Vec<Page>,page:&mut Page,cell:Cell,segments:&mut Vec<[u32;3]>,n:u32,bounds:Bounds,max_blocks:usize,max_words:usize){
 if n==0{return;}
 let words=1+3*segments.len();
 if page.blocks.len()>=max_blocks||page.words.len()+words>max_words{
  out.push(std::mem::take(page));
 }
 let first=page.blocks.len() as u32;
 let start=page.words.len() as u32;
 page.words.push(segments.len() as u32);
 for s in segments.drain(..){page.words.extend(s);}
 page.blocks.push(Block{lo:bounds.lo.to_array(),hi:bounds.hi.to_array(),start,count:n});
 if let Some(run)=page.runs.last_mut().filter(|r|r.cell==cell){
  run.end=first+1;run.samples+=u64::from(n);run.bounds.merge(bounds);
 }else{page.runs.push(Run{cell,first,end:first+1,samples:u64::from(n),bounds});}
}
pub(super) fn repack(words:&[u32],blocks:&[Block],recipes:&[u32],max_blocks:usize,max_words:usize)->Vec<Page>{
 let mut cells=BTreeMap::<Cell,Vec<Segment>>::new();
 for b in blocks{
  let start=b.start as usize;let n=words[start] as usize;
  let mut prev=0;
  for s in words[start+1..start+1+n*3].chunks_exact(3){
   let (cell,bounds)=geometry(recipes,s[0]);
   cells.entry(cell).or_default().push(Segment{descriptor:s[0],offset:s[1],len:s[2]-prev,bounds});
   prev=s[2];
  }
 }
 let mut out=Vec::new();let mut page=Page::default();
 let mut pending=Vec::with_capacity(512);
 for (cell,segments) in cells{
  let mut n=0u32;let mut bounds=Bounds::empty();
  for s in segments{
   let mut used=0;
   while used<s.len{
    let take=(512-n).min(s.len-used);
    n+=take;bounds.merge(s.bounds);
    pending.push([s.descriptor,s.offset+used,n]);
    used+=take;
    if n==512{
     flush(&mut out,&mut page,cell,&mut pending,n,bounds,max_blocks,max_words);
     n=0;bounds=Bounds::empty();
    }
   }
  }
  flush(&mut out,&mut page,cell,&mut pending,n,bounds,max_blocks,max_words);
 }
 if !page.blocks.is_empty(){out.push(page);}
 debug_assert_eq!(blocks.iter().map(|b|u64::from(b.count)).sum::<u64>(),out.iter().flat_map(|p|&p.blocks).map(|b|u64::from(b.count)).sum::<u64>());
 out
}
#[derive(Clone,Copy)]
pub(super) struct Span{pub page:usize,pub first:u32,pub end:u32,pub samples:u64}
pub(super) struct Sector{pub bounds:Bounds,pub levels:[Vec<Span>;LEVELS]}
impl Sector{
 pub(super) fn new()->Self{Self{bounds:Bounds::empty(),levels:std::array::from_fn(|_|Vec::new())}}
}
#[cfg(test)]
mod tests{
 use super::*;
 fn ids(words:&[u32],blocks:&[Block])->Vec<(u32,u32)>{
  let mut out=Vec::new();
  for b in blocks{let at=b.start as usize;let mut prev=0;for s in words[at+1..at+1+3*words[at] as usize].chunks_exact(3){for j in 0..s[2]-prev{out.push((s[0],s[1]+j));}prev=s[2];}}
  out.sort_unstable();out
 }
 #[test]
 fn spatial_repack_preserves_every_sample_and_page_limits(){
  let mut recipes=vec![0u32;300];recipes[280]=4.0f32.to_bits();recipes[259]=0.1f32.to_bits();recipes[283]=0.1f32.to_bits();
  let words=[3,256,0,200,280,0,400,256,200,512,2,280,200,300,256,312,512];
  let b=|start|Block{lo:[0.0;3],hi:[5.0;3],start,count:512};
  let blocks=[b(0),b(10)];
  let pages=repack(&words,&blocks,&recipes,1,1537);
  let mut got=Vec::new();
  for p in pages{
   assert_eq!(p.blocks.len(),1);assert!(p.words.len()<=1537);assert_eq!(p.runs.len(),1);
   got.extend(ids(&p.words,&p.blocks));
  }
  got.sort_unstable();assert_eq!(got,ids(&words,&blocks));
 }
}
