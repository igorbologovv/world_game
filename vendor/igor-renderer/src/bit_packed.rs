//! Lossless GPU transport layouts. Original CPU jobs and disk caches remain intact.
use super::Job;
use crate::dense_points::Block;
use bytemuck::{Pod,Zeroable};
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
pub(super) struct PackedJob{
 origin_scale:[f32;4],
 lo:[f32;3],mark_offset:u32,
 hi:[f32;3],control:u32,
 wind:[f32;4],
 rotation:[f32;4],
 ranges:[u32;4],
 sector_lo:[f32;3],hierarchy_offset:u32,
 sector_hi:[f32;3],owner:u32,
}
impl PackedJob{
 pub(super) fn from_job(j:&Job)->Result<Self,&'static str>{
  if j.n>65535||j.stride==0||j.stride>63||j.band>3||
   j.range_starts.iter().chain(j.range_ends.iter()).any(|&v|v>65535){
   return Err("packed job integer field overflow");
  }
  Ok(Self{origin_scale:j.origin_scale,lo:j.lo,mark_offset:j._pad0,hi:j.hi,
   control:j.n|(j.stride<<16)|(j.band<<22),wind:j.wind,rotation:j.rotation,
   ranges:std::array::from_fn(|i|j.range_starts[i]|(j.range_ends[i]<<16)),
   sector_lo:[j.sector_lo[0],j.sector_lo[1],j.sector_lo[2]],hierarchy_offset:j._pad1,
   sector_hi:[j.sector_hi[0],j.sector_hi[1],j.sector_hi[2]],owner:j.pad})
 }
}
pub(super) const DESCRIPTOR_LIMIT:usize=1<<22;
pub(super) fn pack_segments(words:&[u32],blocks:&[Block])->Result<(Vec<u32>,Vec<Block>),&'static str>{
 let mut out=Vec::with_capacity(words.len());
 let mut bounds=Vec::with_capacity(blocks.len());
 for b in blocks{
  let at=b.start as usize;
  let n=*words.get(at).ok_or("packed block header")? as usize;
  if !(1..=512).contains(&n){return Err("packed segment count");}
  let source=words.get(at+1..at+1+3*n).ok_or("packed segment range")?;
  let mut block=*b;block.start=u32::try_from(out.len()).map_err(|_|"packed page offset")?;
  out.push(n as u32);
  let mut prev=0;
  for s in source.chunks_exact(3){
   if s[0] as usize>=DESCRIPTOR_LIMIT||s[2]<=prev||s[2]>512{return Err("packed segment integer field overflow");}
   out.push(s[0]|(s[2]<<22));out.push(s[1]);prev=s[2];
  }
  if prev!=(b.count&0x7fffffff){return Err("packed segment coverage");}
  bounds.push(block);
 }
 Ok((out,bounds))
}
pub(super) fn shader(source:&str,jobs:bool,segments:bool)->String{
 let mut s=source.to_owned();
 if jobs{
  s=s.replace("@group(0) @binding(6) var<storage,read> jobs:array<Job>;",include_str!("point_job_packed.wgsl"));
  s=s.replace("jobs[ji]","load_job(ji)").replace("jobs[p.flags.x+g.y]","load_job(p.flags.x+g.y)");
 }
 if segments{
  s=s.replace("recipe_segments:array<vec3<u32>,512>","recipe_segments:array<vec2<u32>,512>")
   .replace("let at=b.start+1u+i*3u;","let at=b.start+1u+i*2u;")
   .replace("recipe_segments[i]=vec3<u32>(points[at],points[at+1u],points[at+2u]);","recipe_segments[i]=vec2<u32>(points[at],points[at+1u]);")
   .replace("let descriptor=points[b.start+1u+(i/13u)*3u];","let descriptor=points[b.start+1u+(i/13u)*2u]&0x003fffffu;")
   .replace("recipe_segments[mid].z","(recipe_segments[mid].x>>22u)")
   .replace("recipe_segments[lo-1u].z","(recipe_segments[lo-1u].x>>22u)")
   .replace("let d=seg.x;","let d=seg.x&0x003fffffu;");
 }
 s
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn layout_and_limits(){
  assert_eq!(std::mem::size_of::<Job>(),160);
  assert_eq!(std::mem::size_of::<PackedJob>(),128);
  let mut j=Job::zeroed();j.n=16384;j.stride=32;j.band=3;j.pad=u32::MAX;
  j.range_starts=[0,16383,65535,0];j.range_ends=[1,16384,16384,16384];
  let p=PackedJob::from_job(&j).unwrap();
  assert_eq!(p.control&65535,j.n);
  assert_eq!((p.control>>16)&63,j.stride);
  assert_eq!((p.control>>22)&3,j.band);
  for i in 0..4{assert_eq!(p.ranges[i]&65535,j.range_starts[i]);assert_eq!(p.ranges[i]>>16,j.range_ends[i]);}
  j.stride=64;assert!(PackedJob::from_job(&j).is_err());
 }
 #[test]fn segment_roundtrip(){
  let b=Block{lo:[-1.0;3],hi:[1.0;3],start:0,count:512};
  let words=[2,256,123,1,0x3fffff,u32::MAX,512];
  let (out,blocks)=pack_segments(&words,&[b]).unwrap();
  assert_eq!(out.len(),5);assert_eq!(blocks[0].start,0);
  for i in 0..2{
   assert_eq!(out[1+2*i]&0x3fffff,words[1+3*i]);
   assert_eq!(out[1+2*i]>>22,words[3+3*i]);
   assert_eq!(out[2+2*i],words[2+3*i]);
  }
  assert!(pack_segments(&[1,0x400000,0,512],&[b]).is_err());
 }
}
