//! Optional octahedral recipe normals. Keep original descriptor offsets and cache.
use glam::Vec3;
fn oct16(n:Vec3)->u16{
 let n=n.try_normalize().unwrap_or(Vec3::Y);
 let v=n/(n.x.abs()+n.y.abs()+n.z.abs());
 let (mut x,mut y)=(v.x,v.y);
 if v.z<0.0{
  (x,y)=((1.0-y.abs())*if x<0.0{-1.0}else{1.0},(1.0-x.abs())*if y<0.0{-1.0}else{1.0});
 }
 let q=|x:f32|((x*0.5+0.5).clamp(0.0,1.0)*255.0).round() as u16;
 q(x)|(q(y)<<8)
}
/// Descriptor starts are at least 22 words apart; d/16 is collision-free.
/// Append a sparse packed lookup and its base offset, without moving recipes.
pub(super) fn append(words:&[u32])->Result<Vec<u32>,&'static str>{
 let base=u32::try_from(words.len()).map_err(|_|"normal lookup offset overflow")?;
 let mut out=words.to_vec();
 out.resize(words.len()+words.len().div_ceil(32),0);
 let mut d=256;
 while d<words.len(){
  if words.len()-d<22{return Err("truncated normal recipe");}
  let cells=words[d+12] as usize;
  let len=21+cells.div_ceil(2);
  if !(1..=64).contains(&cells)||len>words.len()-d{return Err("invalid normal recipe");}
  let read=|o:usize|Vec3::new(f32::from_bits(words[d+o]),f32::from_bits(words[d+o+1]),f32::from_bits(words[d+o+2]));
  let n=oct16(read(3).cross(read(6)));
  out[words.len()+d/32]|=u32::from(n)<<((d/16%2)*16);
  d+=len;
 }
 out.push(base);
 Ok(out)
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn table_preserves_recipe_words(){
  let mut w=vec![0u32;256+22+53];
  w[256+3]=1.0f32.to_bits();w[256+7]=1.0f32.to_bits();w[256+12]=1;
  let d=278;w[d+4]=1.0f32.to_bits();w[d+8]=1.0f32.to_bits();w[d+12]=64;
  let p=append(&w).unwrap();
  assert_eq!(&p[..w.len()],&w);assert_eq!(*p.last().unwrap() as usize,w.len());
  let get=|d:usize|((p[w.len()+d/32]>>((d/16%2)*16))&65535) as u16;
  assert_eq!(get(256),oct16(Vec3::Z));assert_eq!(get(d),oct16(Vec3::X));
 }
}
