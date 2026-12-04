//! Four-byte XYZ+palette points, with bounded spatial quantization and nested LOD.
use crate::dense_points::{Block,Cloud,Point};
use glam::Vec3;

const BLOCK:usize=512;
const HIST:usize=32768;
// High bit is metadata in Block.count, never in the four-byte point.
pub const SHELL:u32=1<<31;
fn shell_bins(bins:&[Vec<Point>])->Vec<bool>{
 let mut flags=vec![false;bins.len()];
 // Dense sampler bins: 64 azimuths × 64 height slices × 32 radial rings.
 if bins.len()!=64*64*32{return flags;}
 for (i,ring) in bins.chunks_exact(32).enumerate(){
  if let Some(outer)=ring.iter().rposition(|b|!b.is_empty()){
   let thickness=(outer/4).max(1);
   for j in outer.saturating_sub(thickness)..=outer{flags[i*32+j]=true;}
  }
 }
 flags
}
#[derive(Clone,Copy,Default)]
struct Bin{n:u64,sum:[u64;3]}
#[derive(Clone,Copy)]
struct Entry{key:usize,n:u64,rgb:[u32;3]}
fn rgb(c:u32)->[u32;3]{[c&255,(c>>8)&255,(c>>16)&255]}
fn color_key(c:u32)->usize{let [r,g,b]=rgb(c);((r>>3)|((g>>3)<<5)|((b>>3)<<10)) as usize}
fn pack_rgb(c:[u32;3])->u32{c[0]|c[1]<<8|c[2]<<16}
fn distance(a:[u32;3],b:[u32;3])->u32{(0..3).map(|i|(a[i] as i32-b[i] as i32).pow(2) as u32).sum()}
fn bounds(e:&[Entry])->([u32;3],[u32;3],u64){
 let mut lo=[255;3];let mut hi=[0;3];let mut n=0;
 for v in e{for i in 0..3{lo[i]=lo[i].min(v.rgb[i]);hi[i]=hi[i].max(v.rgb[i]);}n+=v.n;}
 (lo,hi,n)
}
fn palette(cloud:&Cloud)->([u32;256],Vec<u8>){
 let mut hist=vec![Bin::default();HIST];
 for p in cloud.bins.iter().flatten(){let b=&mut hist[color_key(p.color)];b.n+=1;let c=rgb(p.color);for i in 0..3{b.sum[i]+=u64::from(c[i]);}}
 let entries:Vec<_>=hist.iter().enumerate().filter(|(_,b)|b.n>0).map(|(key,b)|Entry{key,n:b.n,rgb:b.sum.map(|s|((s+b.n/2)/b.n) as u32)}).collect();
 let mut groups=vec![entries.clone()];
 while groups.len()<256{
  let best=groups.iter().enumerate().filter(|(_,g)|g.len()>1).max_by_key(|(_,g)|{let (lo,hi,n)=bounds(g);u64::from((0..3).map(|i|hi[i]-lo[i]).max().unwrap())*n}).map(|(i,_)|i);
  let Some(i)=best else{break};
  let g=&mut groups[i];let (lo,hi,n)=bounds(g);let axis=(0..3).max_by_key(|&a|hi[a]-lo[a]).unwrap();
  g.sort_unstable_by_key(|e|e.rgb[axis]);let mut sum=0;let mut cut=1;
  for (j,e) in g.iter().enumerate().take(g.len()-1){sum+=e.n;cut=j+1;if sum*2>=n{break;}}
  let tail=g.split_off(cut);groups.push(tail);
 }
 let mut colors=[0;256];
 for (i,g) in groups.iter().enumerate(){
  let n:u64 = g.iter().map(|e|e.n).sum();
  let c=std::array::from_fn(|a|((g.iter().map(|e|e.n*u64::from(e.rgb[a])).sum::<u64>()+n/2)/n) as u32);
  colors[i]=pack_rgb(c);
 }
 let mut lut=vec![0;HIST];
 for e in entries{lut[e.key]=(0..groups.len()).min_by_key(|&i|distance(e.rgb,rgb(colors[i]))).unwrap() as u8;}
 (colors,lut)
}
// Morton order within a bucket groups nearby samples before decimation.
fn spread16(v:u32)->u64{
 let x=u64::from(v&65535);
 let x=(x|x<<16)&0x0000_ff00_00ff;
 let x=(x|x<<8)&0x00f0_0f00_f00f;
 let x=(x|x<<4)&0x0c30_c30c_30c3;
 (x|x<<2)&0x2492_4924_9249
}
fn spatial_key(p:&Point)->u64{
 spread16(p.xy)|spread16(p.xy>>16)<<1|spread16(p.z)<<2
}
// Exact quarter-size quota. When possible, keep at least one sample in every
// occupied bucket, then allocate the rest proportionally to its population.
fn coverage_quotas(grid:&[Vec<Point>],total:usize)->Vec<usize>{
 let target=total.div_ceil(4);
 let occupied=grid.iter().filter(|b|!b.is_empty()).count();
 let minimum=usize::from(occupied<=target);
 let base=occupied*minimum;
 let available=total-base;
 let residual=target-base;
 let mut cumulative=0u128;
 let mut previous=0usize;
 grid.iter().map(|bucket|{
  if bucket.is_empty(){return 0;}
  cumulative+=(bucket.len()-minimum) as u128*residual as u128;
  let assigned=if available==0{0}else{(cumulative/available as u128) as usize};
  let quota=minimum+assigned-previous;
  previous=assigned;
  quota
 }).collect()
}
fn spatial_subset(bucket:&[Point],quota:usize)->impl Iterator<Item=Point>+'_{
 (0..quota).map(move |i|{
  // One representative from the middle of each equal-population interval.
  let lo=i*bucket.len()/quota;
  let hi=(i+1)*bucket.len()/quota;
  bucket[lo+(hi-lo)/2]
 })
}
// Cell width is 0.25m at level zero; doubles at each level.
// Original coordinates are 16-bit fixed point, so indexing is integer-only.
fn cell(p:Point,level:usize)->usize{
 let l=level.min(6);let shift=10+l;let side=64>>l;
 let x=((p.xy&65535)>>shift) as usize;let y=((p.xy>>16)>>shift) as usize;let z=((p.z.min(65535))>>shift) as usize;
 x+side*(y+side*z)
}
fn cells(level:usize)->Vec<Vec<Point>>{let side=64usize>>level.min(6);(0..side*side*side).map(|_|Vec::new()).collect()}
fn encode(p:Point,lo:Vec3,hi:Vec3,color:u8)->u32{
 let span=hi-lo;let q=p.pos()-lo;
 let quant=|v:f32,s:f32|if s>0.0{(v/s*255.0).round().clamp(0.0,255.0) as u32}else{0};
 quant(q.x,span.x)|(quant(q.y,span.y)<<8)|(quant(q.z,span.z)<<16)|(u32::from(color)<<24)
}
/// One palette per model, reused across all its pages and all LODs.
/// Callback receives one complete binding-sized page. Each level is a nested
/// subset (roughly 1/4 of previous); no render-time stride over full blocks.
pub fn build(mut cloud:Cloud,max_points:usize,max_blocks:usize,mut upload:impl FnMut(usize,&[u32],&[Block],&[u32;256])->Result<(),Box<dyn std::error::Error>>)->Result<Vec<usize>,Box<dyn std::error::Error>>{
 let (colors,lut)=palette(&cloud);let mut grid=cells(0);
 let shell=shell_bins(&cloud.bins);
 for (i,bin) in cloud.bins.iter_mut().enumerate(){for mut p in std::mem::take(bin){p.color=(p.color&0xffffff)|if shell[i]{SHELL}else{0};grid[cell(p,0)].push(p);}}
 drop(cloud);
 let mut counts=Vec::new();let mut level=0;
 loop{
  let total:usize=grid.iter().map(Vec::len).sum();
  if total==0{break;}
  counts.push(total);let mut next=cells(level+1);
  let mut points=Vec::with_capacity(max_points.min(total));let mut blocks=Vec::new();
  let quotas=if total>256{coverage_quotas(&grid,total)}else{vec![0;grid.len()]};
  for (mut bucket,quota) in grid.into_iter().zip(quotas) {
   bucket.sort_unstable_by_key(spatial_key);
   for p in spatial_subset(&bucket,quota){next[cell(p,level+1)].push(p);}
   // Coarser levels split shell from interior so metadata is exact there.
   // Spatial order also makes intermediate stride-2 levels locally distributed.
   let groups=if level==0{vec![bucket]}else{
    let (outer,inner):(Vec<_>,Vec<_>)=bucket.into_iter().partition(|p|p.color&SHELL!=0);
    vec![outer,inner]
   };
   for group in groups{for chunk in group.chunks(BLOCK){
    if points.len()+chunk.len()>max_points||blocks.len()>=max_blocks{upload(level,&points,&blocks,&colors)?;points.clear();blocks.clear();}
    let mut lo=Vec3::splat(f32::INFINITY);let mut hi=Vec3::splat(f32::NEG_INFINITY);
    for &p in chunk{let q=p.pos();lo=lo.min(q);hi=hi.max(q);}
    let tag=if chunk.iter().all(|p|p.color&SHELL!=0){SHELL}else{0};
    blocks.push(Block{lo:lo.to_array(),hi:hi.to_array(),start:points.len() as u32,count:chunk.len() as u32|tag});
    for &p in chunk{points.push(encode(p,lo,hi,lut[color_key(p.color)]));}
   }}
  }
  if !points.is_empty(){upload(level,&points,&blocks,&colors)?;}
  if total<=256{break;}
  grid=next;level+=1;
 }
 Ok(counts)
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test] fn packed_roundtrip_and_zero_extent(){
  let p=Point{xy:1234|(2222<<16),z:3456,color:0x123456};
  let q=p.pos();let lo=q-Vec3::new(0.14,0.0,0.05);let hi=lo+Vec3::new(0.25,0.0,0.25);
  let v=encode(p,lo,hi,197);
  let decoded=lo+Vec3::new((v&255) as f32,((v>>8)&255) as f32,((v>>16)&255) as f32)/255.0*(hi-lo);
  assert!((decoded-q).abs().max_element()<=0.25/510.0+0.000001);assert_eq!(v>>24,197);
 }
 #[test] fn outer_ring_follows_each_height_and_angle(){
  let mut bins:Vec<Vec<Point>>=(0..64*64*32).map(|_|Vec::new()).collect();
  let p=Point{xy:0,z:0,color:0};
  for i in [0,2,7,8,32+1,32+3,32+4]{bins[i].push(p);}
  let f=shell_bins(&bins);
  assert!(!f[0]&&!f[2]&&f[7]&&f[8]);assert!(!f[33]&&f[35]&&f[36]);
 }
 #[test] fn coverage_preserves_sparse_cells_and_exact_budget(){
  let p=Point{xy:0,z:0,color:0};
  let grid=vec![vec![p;97],vec![p],vec![p],vec![p],vec![]];
  let quotas=coverage_quotas(&grid,100);
  assert_eq!(quotas.iter().sum::<usize>(),25);
  assert_eq!(&quotas[1..4],&[1,1,1]);
  let sparse=vec![vec![p];100];
  assert_eq!(coverage_quotas(&sparse,100).iter().sum::<usize>(),25);
 }
 #[test] fn pages_and_nested_counts(){
  let mut bins=vec![Vec::new();64];for i in 0..1025u32{bins[0].push(Point{xy:i|(i<<16),z:i,color:0x006633});}
  let cloud=Cloud{bins,count:1025,center:Vec3::ZERO,height:1.0,spacing:0.01};
  let mut seen=[0usize;3];
  let levels=build(cloud,512,2,|level,p,b,pal|{
   assert!(p.len()<=512&&b.len()<=2);seen[level]+=p.len();
   for blk in b{assert!((blk.start+(blk.count&!SHELL)) as usize<=p.len());}
   for &v in p{assert_eq!(pal[(v>>24) as usize],0x006633);}Ok(())
  }).unwrap();
  assert_eq!(levels,vec![1025,257,65]);assert_eq!(seen,[1025,257,65]);
 }
}
