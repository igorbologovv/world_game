//! Procedural point recipes: source patches are sampling domains, never
//! rasterized. Alpha and color are approximated by an 8x8 barycentric LUT.
use crate::{trees::TreeGeometry,dense_points::Block};
use glam::{Vec2,Vec3};
type Error=Box<dyn std::error::Error>;
const GRID:u32=8;
struct Recipe{a:Vec3,e1:Vec3,e2:Vec3,lo:Vec3,hi:Vec3,seed:u32,cells:Vec<(u32,u32)>,area:f64,material:u32,uv:[Vec2;3],light:f32}
fn rgb(c:u32)->[u32;3]{[c&255,(c>>8)&255,(c>>16)&255]}
fn key(c:u32)->usize{let [r,g,b]=rgb(c);((r>>3)|((g>>3)<<5)|((b>>3)<<10)) as usize}
fn bake(c:Vec3)->u32{let v=c.clamp(Vec3::ZERO,Vec3::ONE).to_array().map(|x|(x.powf(1.0/2.2)*255.0+0.5) as u32);v[0]|v[1]<<8|v[2]<<16}
fn fold(b:Vec2)->Vec2{if b.x+b.y>1.0{Vec2::ONE-b}else{b}}
fn recipes(geo:&TreeGeometry,_model:usize)->Result<Vec<Recipe>,Error>{
 // The host imports one model at a time and clears pending patches afterwards.
 let ids=0..geo.patches.len();
 let mut out=Vec::new();let mut seed=1u32;
 let light=Vec3::new(-0.5,0.8,-0.4).normalize();
 for id in ids{
  let patch=&geo.patches[id];let(a,e1,e2)=patch.point_sample_triangle();
  if e1.cross(e2).length_squared()<=1e-16{continue;}
  let mut stack=vec![[Vec2::ZERO,Vec2::X,Vec2::Y]];
  while let Some(b)=stack.pop(){
   let p=b.map(|v|a+e1*v.x+e2*v.y);
   let lengths=[p[0].distance_squared(p[1]),p[1].distance_squared(p[2]),p[2].distance_squared(p[0])];
   let edge=(0..3).max_by(|&i,&j|lengths[i].total_cmp(&lengths[j])).unwrap();
   if lengths[edge]>0.5*0.5{
    let next=(edge+1)%3;let mid=(b[edge]+b[next])*0.5;
    let mut left=b;let mut right=b;left[edge]=mid;right[next]=mid;stack.push(right);stack.push(left);continue;
   }
   let x=p[1]-p[0];let y=p[2]-p[0];let area=0.5*x.cross(y).length() as f64;
   if !area.is_finite()||area<=1e-12{continue;}
   let mut cells=Vec::new();
   for cell in 0..GRID*GRID{
    let uv=fold(Vec2::new((cell%GRID) as f32+0.5,(cell/GRID) as f32+0.5)/GRID as f32);
    let bary=b[0]+(b[1]-b[0])*uv.x+(b[2]-b[0])*uv.y;
    if !geo.alpha_visible(patch,bary){continue;}
    let(c,n)=geo.surface(patch,bary);
    cells.push((cell,bake(c*(0.45+0.55*n.dot(light).abs()))));
   }
   if cells.is_empty(){continue;}
   let visible=area*cells.len() as f64/(GRID*GRID) as f64;
   out.push(Recipe{a:p[0],e1:x,e2:y,lo:p[0].min(p[1]).min(p[2])-Vec3::splat(0.0001),hi:p[0].max(p[1]).max(p[2])+Vec3::splat(0.0001),seed,cells,area:visible,material:patch.material,uv:b.map(|v|patch.point_sample_uv(v)),light:0.45+0.55*x.cross(y).normalize_or_zero().dot(light).abs()});
   seed=seed.wrapping_add(1);
  }
 }
 out.sort_unstable_by_key(|r|{let q=(((r.lo+r.hi)*0.5)*4.0).floor().max(Vec3::ZERO).as_uvec3();
  let mut morton=0u64;for bit in 0..16{morton|=u64::from((q.x>>bit)&1)<<(3*bit);morton|=u64::from((q.y>>bit)&1)<<(3*bit+1);morton|=u64::from((q.z>>bit)&1)<<(3*bit+2);} (morton,r.seed)
 });
 if out.is_empty(){return Err("empty procedural model".into());}
 Ok(out)
}
// Weighted histogram; median-cut palette preserves colors better than RGB332.
#[derive(Clone,Copy,Default)]
struct Hist{w:f64,sum:[f64;3]}
#[derive(Clone,Copy)]
struct Color{k:usize,w:f64,c:[u32;3]}
fn bounds(g:&[Color])->([u32;3],[u32;3],f64){
 let mut lo=[255;3];let mut hi=[0;3];let mut w=0.0;
 for e in g{for i in 0..3{lo[i]=lo[i].min(e.c[i]);hi[i]=hi[i].max(e.c[i]);}w+=e.w;}
 (lo,hi,w)
}
fn palette(rs:&[Recipe])->([u32;256],Vec<u8>){
 let mut hist=vec![Hist::default();32768];
 for r in rs{let w=r.area/r.cells.len() as f64;for &(_,c) in &r.cells{let h=&mut hist[key(c)];h.w+=w;for (s,v) in h.sum.iter_mut().zip(rgb(c)){*s+=w*v as f64;}}}
 let entries:Vec<_>=hist.iter().enumerate().filter(|(_,h)|h.w>0.0).map(|(k,h)|Color{k,w:h.w,c:h.sum.map(|s|(s/h.w).round() as u32)}).collect();
 let mut groups=vec![entries.clone()];
 while groups.len()<256{
  let score=|g:&[Color]|{let(lo,hi,w)=bounds(g);w*(0..3).map(|i|hi[i]-lo[i]).max().unwrap() as f64};
  let best=groups.iter().enumerate().filter(|(_,g)|g.len()>1).max_by(|(_,a),(_,b)|score(a).total_cmp(&score(b))).map(|(i,_)|i);
  let Some(i)=best else{break;};
  let g=&mut groups[i];let(lo,hi,w)=bounds(g);let axis=(0..3).max_by_key(|&i|hi[i]-lo[i]).unwrap();
  g.sort_unstable_by_key(|e|e.c[axis]);let mut sum=0.0;let mut cut=1;
  for (j,e) in g.iter().enumerate().take(g.len()-1){sum+=e.w;cut=j+1;if sum>=w*0.5{break;}}
  let tail=g.split_off(cut);groups.push(tail);
 }
 let mut colors=[0u32;256];let mut lut=vec![0u8;32768];
 for (i,g) in groups.iter().enumerate(){
  let w=g.iter().map(|e|e.w).sum::<f64>();
  let c:[u32;3]=std::array::from_fn(|axis|(g.iter().map(|e|e.w*e.c[axis] as f64).sum::<f64>()/w).round() as u32);
  colors[i]=c[0]|c[1]<<8|c[2]<<16;
  for e in g{lut[e.k]=i as u8;}
 }
 (colors,lut)
}
pub(crate) fn sample_hash(mut h:u32)->u32{h=(h^(h>>16)).wrapping_mul(0x7feb352d);h=(h^(h>>15)).wrapping_mul(0x846ca68b);h^(h>>16)}
// 9 float words, three precomputed sequence phases, cell count, cell/color pairs.
fn descriptor(words:&mut Vec<u32>,r:&Recipe,lut:&[u8],textured:bool)->u32{
 let start=words.len() as u32;
 for v in [r.a,r.e1,r.e2]{words.extend(v.to_array().map(f32::to_bits));}
 words.extend([sample_hash(r.seed),sample_hash(r.seed^0x12345678),sample_hash(r.seed^0x87654321),r.cells.len() as u32]);
 if textured{words.push(r.material);for uv in [r.uv[0],r.uv[1]-r.uv[0],r.uv[2]-r.uv[0]]{words.extend(uv.to_array().map(f32::to_bits));}words.push(r.light.to_bits());}
 for pair in r.cells.chunks(2){
  let encode=|(cell,c):(u32,u32)|cell|(u32::from(lut[key(c)])<<8);
  words.push(encode(pair[0])|(pair.get(1).copied().map(encode).unwrap_or(0)<<16));
 }
 start
}
pub(crate) fn decimate(counts:&[usize],target:usize)->Vec<usize>{
 let total=counts.iter().sum::<usize>();let mut sum=0u128;let mut prev=0;
 counts.iter().map(|&n|{sum+=n as u128*target as u128;let end=(sum/total as u128) as usize;let q=end-prev;prev=end;q}).collect()
}
pub(crate) fn build(geo:&TreeGeometry,model:usize,count:usize,max_words:usize,max_blocks:usize,textured:bool,shared_words:&mut Vec<u32>,mut upload:impl FnMut(usize,&[u32],&[Block],&[u32;256])->Result<(),Error>)->Result<(f32,Vec<usize>),Error>{
 if count==0||max_words<512||max_blocks==0{return Err("invalid procedural limits".into());}
 let rs=recipes(geo,model)?;let area=rs.iter().map(|r|r.area).sum::<f64>();
 let spacing=(area/count as f64).sqrt() as f32;
 let (colors,lut)=palette(&rs);
 let mut cum=0.0;let mut prev=0;
 let mut quotas:Vec<_>=rs.iter().enumerate().map(|(i,r)|{cum+=r.area;let end=if i+1==rs.len(){count}else{((cum/area*count as f64).floor() as usize).clamp(prev,count)};let q=end-prev;prev=end;q}).collect();
 // A nonempty prefix reserves the global palette in binding 3. Each
 // recipe is serialized once and all LOD/page segments keep its absolute offset.
 let shared=!shared_words.is_empty();
 let prefix=shared_words.len();
 let shared_offsets:Vec<u32>=if shared{rs.iter().zip(&quotas).map(|(r,&n)|if n>0{descriptor(shared_words,r,&lut,textured)}else{u32::MAX}).collect()}else{Vec::new()};
 if shared{println!("procedural model {model}: shared descriptors {:.2} MiB",(shared_words.len()-prefix) as f64*4.0/1048576.0);}
 let mut counts=Vec::new();let mut level=0;
 loop{
  let total:usize=quotas.iter().sum();if total==0{break;}
  counts.push(total);
  let mut words=Vec::new();let mut blocks=Vec::new();let mut virtual_count=0usize;
  let mut segments:Vec<[u32;3]>=Vec::new();
  let mut block_count=0usize;let mut lo=Vec3::splat(f32::INFINITY);let mut hi=Vec3::splat(f32::NEG_INFINITY);
  let mut level_blocks=0usize;let mut level_segments=0usize;let mut level_bytes=0usize;
  // Morton order keeps neighboring sampling domains together. A block has
  // up to 512 virtual samples, irrespective of the number of source patches.
  // Only full blocks or page/level tails are emitted. All AABBs cover the
  // entire union of contributing sampling domains, including wind margins later.
  let flush_block=|words:&mut Vec<u32>,blocks:&mut Vec<Block>,segments:&mut Vec<[u32;3]>,n:&mut usize,lo:&mut Vec3,hi:&mut Vec3|{
   if *n==0{return;}
   let start=words.len() as u32;words.push(segments.len() as u32);
   for seg in segments.iter(){words.extend_from_slice(seg);}
   blocks.push(Block{lo:lo.to_array(),hi:hi.to_array(),start,count:*n as u32});
   segments.clear();*n=0;*lo=Vec3::splat(f32::INFINITY);*hi=Vec3::splat(f32::NEG_INFINITY);
  };
  for (ri,(r,&quota)) in rs.iter().zip(&quotas).enumerate(){
   let mut offset=0usize;let mut desc=None;
   while offset<quota{
    let n=(quota-offset).min(512-block_count);
    let needed=if !shared&&desc.is_none(){13+usize::from(textured)*8+r.cells.len().div_ceil(2)}else{0};
    // Reserve room for the pending block header and every segment, including
    // the new one. Limit virtual page size just like the packed renderer.
    if words.len()+needed+1+(segments.len()+1)*3>max_words||blocks.len()>=max_blocks||virtual_count+n>max_words{
     level_segments+=segments.len();flush_block(&mut words,&mut blocks,&mut segments,&mut block_count,&mut lo,&mut hi);
     if !blocks.is_empty(){level_blocks+=blocks.len();level_bytes+=words.len()*4+blocks.len()*32;upload(level,&words,&blocks,&colors)?;}
     words.clear();blocks.clear();virtual_count=0;desc=None;
     continue;
    }
    let d=if shared{shared_offsets[ri]}else{*desc.get_or_insert_with(||descriptor(&mut words,r,&lut,textured))};
    block_count+=n;virtual_count+=n;
    segments.push([d,offset as u32,block_count as u32]);
    lo=lo.min(r.lo);hi=hi.max(r.hi);offset+=n;
    if block_count==512{level_segments+=segments.len();flush_block(&mut words,&mut blocks,&mut segments,&mut block_count,&mut lo,&mut hi);}
   }
  }
  level_segments+=segments.len();flush_block(&mut words,&mut blocks,&mut segments,&mut block_count,&mut lo,&mut hi);
  if !blocks.is_empty(){level_blocks+=blocks.len();level_bytes+=words.len()*4+blocks.len()*32;upload(level,&words,&blocks,&colors)?;}
  println!("procedural model {model} LOD {level}: {total} points / {level_blocks} blocks, {:.1} points/block, {:.1} segments/block, {:.2} MiB",total as f64/level_blocks.max(1) as f64,level_segments as f64/level_blocks.max(1) as f64,level_bytes as f64/1048576.0);
  if total<=256{break;}
  quotas=decimate(&quotas,total.div_ceil(4));level+=1;
 }
 println!("procedural model {model}: {} recipes, estimated area {area:.3}, virtual LOD counts {counts:?}",rs.len());
 Ok((spacing,counts))
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn shared_descriptor_preserves_offsets(){
  let r=Recipe{a:Vec3::ZERO,e1:Vec3::X,e2:Vec3::Y,lo:Vec3::ZERO,hi:Vec3::ONE,seed:17,cells:vec![(3,0),(63,0),(7,0)],area:1.0,material:2,uv:[Vec2::ZERO,Vec2::X,Vec2::Y],light:1.0};
  let lut=vec![42;32768];let mut local=Vec::new();let mut shared=vec![0;256*16];
  let a=descriptor(&mut local,&r,&lut,true) as usize;let b=descriptor(&mut shared,&r,&lut,true) as usize;
  assert_eq!(b,256*16);assert_eq!(&local[a..],&shared[b..]);
 }
 #[test]fn quota_counts(){let a=[100,1,51,900,0];let q=decimate(&a,263);assert_eq!(q.iter().sum::<usize>(),263);assert!(q.iter().zip(a).all(|(&x,y)|x<=y));}
 #[test]fn descriptor_layout(){let r=Recipe{a:Vec3::ZERO,e1:Vec3::X,e2:Vec3::Y,lo:Vec3::ZERO,hi:Vec3::ONE,seed:17,cells:vec![(3,0),(63,0),(7,0)],area:1.0,material:0,uv:[Vec2::ZERO,Vec2::X,Vec2::Y],light:1.0};let mut w=vec![];let lut=vec![42;32768];assert_eq!(descriptor(&mut w,&r,&lut,false),0);assert_eq!(w.len(),15);assert_eq!(w[9],sample_hash(17));assert_eq!(w[12],3);assert_eq!(w[13]&65535,3|(42<<8));assert_eq!(w[13]>>16,63|(42<<8));}
}
