//! Persistent, per-model packed point cache. Prepare before uploading any pages.
use crate::{dense_points::{self,Block},trees::TreeGeometry};
use glam::Vec3;
use bytemuck::Zeroable;
use std::{fs::{self,File},io::{self,Read,Write,BufReader,BufWriter},path::{Path,PathBuf},hash::{Hash,Hasher},collections::hash_map::DefaultHasher,time::{SystemTime,UNIX_EPOCH}};
type Error=Box<dyn std::error::Error>;
/// Legacy packed files or in-memory upload pages, including restored PROC4 files.
pub(crate) enum Source {
    Disk { path: PathBuf, count: usize, max_points: usize, max_blocks: usize, captured_rgb: bool },
    Memory { spacing: f32, counts: Vec<usize>, pages: Vec<Page>, recipes: Vec<u32> },
}
pub(crate) struct Page {
    level: usize,
    points: Vec<u32>,
    blocks: Vec<Block>,
    palette: [u32; 256],
}
impl Source {
    /// Camera RGB carries illumination already present at capture time.
    pub(crate) fn captured_rgb(&self) -> bool {
        matches!(self, Self::Disk { captured_rgb: true, .. })
    }

    pub(crate) fn transient(geo: &TreeGeometry, model: usize, count: usize, lo: Vec3, hi: Vec3) -> Result<Self, Error> {
        Self::from_cloud(dense_points::generate_stratified_from_geometry(geo, model, count, lo, hi)?)
    }
    fn from_cloud(cloud: dense_points::Cloud) -> Result<Self, Error> {
        let spacing = cloud.spacing;
        let mut pages = Vec::new();
        let counts = crate::packed_points::build(cloud, MAX_POINTS, MAX_BLOCKS, |level, points, blocks, palette| {
            pages.push(Page { level, points: points.to_vec(), blocks: blocks.to_vec(), palette: *palette });
            Ok(())
        })?;
        Ok(Self::Memory { spacing, counts, pages, recipes: Vec::new() })
    }
    /// PROC4: one descriptor table per model, shared by every page and LOD.
    /// Build shared recipes and virtual pages without materializing dense points.
    pub(crate) fn procedural(geo: &TreeGeometry, model: usize, count: usize) -> Result<Self, Error> {
        let mut pages = Vec::new();
        let mut recipes = vec![0u32; 256];
        let (spacing, counts) = crate::procedural_points::build(
            geo, model, count, PROC_WORDS, PROC_BLOCKS, true, &mut recipes,
            |level, points, blocks, palette| {
                pages.push(Page { level, points: points.to_vec(), blocks: blocks.to_vec(), palette: *palette });
                Ok(())
            },
        )?;
        let first = pages.first().ok_or("empty procedural pages")?;
        recipes[..256].copy_from_slice(&first.palette);
        Ok(Self::Memory { spacing, counts, pages, recipes })
    }
    /// Reuse a validated per-model PROC4 cache or regenerate just this model.
    pub(crate) fn procedural_cached(geo: &TreeGeometry, model: usize, count: usize) -> Result<Self, Error> {
        let path = match proc_path(geo, model, count) {
            Ok(path) => path,
            Err(err) => {
                eprintln!("Igor PROC4 cache directory unavailable for model {model}: {err}; using memory");
                return Self::procedural(geo, model, count);
            }
        };
        match load_proc(&path, count, geo.materials.len()) {
            Ok(source) => {
                println!("Igor PROC4 cache hit model {model}: {}", path.display());
                return Ok(source);
            }
            Err(err) if path.exists() => eprintln!("Igor PROC4 cache invalid model {model}: {err}; rebuilding"),
            Err(_) => println!("Igor PROC4 cache miss model {model}: {}", path.display()),
        }
        let source = Self::procedural(geo, model, count)?;
        match save_proc(&path, count, &source) {
            Ok(()) => println!("Igor PROC4 cache saved model {model}: {}", path.display()),
            Err(err) => eprintln!("Igor PROC4 cache write failed model {model}: {err}; using memory"),
        }
        Ok(source)
    }
    pub(crate) fn recipes(&self) -> &[u32] {
        match self { Self::Disk { .. } => &[], Self::Memory { recipes, .. } => recipes }
    }
    pub(crate) fn bytes(&self) -> Result<u64, Error> {
        match self {
            Self::Disk { path, .. } => Ok(fs::metadata(path)?.len()),
            Self::Memory { pages, recipes, .. } => Ok(pages.iter().map(|p| p.points.len() as u64 * 4 + p.blocks.len() as u64 * 32 + 1024).sum::<u64>() + recipes.len() as u64 * 4),
        }
    }
    pub(crate) fn upload(&self, mut upload: impl FnMut(usize, &[u32], &[Block], &[u32; 256]) -> Result<(), Error>) -> Result<(f32, Vec<usize>), Error> {
        match self {
            Self::Disk { path, count, max_points, max_blocks, .. } => load(path, *count, *max_points, *max_blocks, upload),
            Self::Memory { spacing, counts, pages, .. } => {
                for p in pages { upload(p.level, &p.points, &p.blocks, &p.palette)?; }
                Ok((*spacing, counts.clone()))
            }
        }
    }
}

// Separate format from legacy dense IGP files. Raw Pod arrays use native
// byte order; the key includes the target endianness and generator sources.
const PROC_MAGIC:&[u8;8]=b"IGPROC01";
const PROC_WORDS:usize=8_388_608;
const PROC_BLOCKS:usize=16_384;
const MAX_PROC_FILE:u64=1024*1024*1024;
fn proc_path(geo:&TreeGeometry,model:usize,count:usize)->Result<PathBuf,Error>{
 let mut h=DefaultHasher::new();
 PROC_MAGIC.hash(&mut h);
 include_str!("procedural_points.rs").hash(&mut h);
 include_str!("dense_points.rs").hash(&mut h);
 include_str!("trees.rs").hash(&mut h);
 include_str!("tree_texture.rs").hash(&mut h);
 cfg!(target_endian="little").hash(&mut h);
 std::env::consts::ARCH.hash(&mut h);
 (model,count,PROC_WORDS,PROC_BLOCKS).hash(&mut h);
 // Includes normalized patches, material indices, factors and actual texture
 // pixels. Cached descriptors contain global material IDs; never reuse them
 // after atlas/material ordering changes unless those inputs still match.
 geo.hash_point_source(&mut h);
 let base=std::env::var_os("IGOR_POINT_CACHE_DIR").map(PathBuf::from)
  .unwrap_or_else(||PathBuf::from(".igor-cache/planet-proc4"));
 let dir=base.join(format!("proc4-v1-n{count}"));
 fs::create_dir_all(&dir)?;
 Ok(dir.join(format!("model-{model:02}-{:016x}.igp4",h.finish())))
}
// A streaming FNV-1a checksum protects payloads against accidental damage;
// this is a local cache, not an authenticated asset format.
struct Digest<T>{inner:T,hash:u64}
impl<T> Digest<T>{
 fn new(inner:T)->Self{Self{inner,hash:0xcbf29ce484222325}}
 fn add(&mut self,bytes:&[u8]){for &b in bytes{self.hash=(self.hash^u64::from(b)).wrapping_mul(0x100000001b3);}}
}
impl<T:Write> Write for Digest<T>{
 fn write(&mut self,bytes:&[u8])->io::Result<usize>{let n=self.inner.write(bytes)?;self.add(&bytes[..n]);Ok(n)}
 fn flush(&mut self)->io::Result<()>{self.inner.flush()}
}
impl<T:Read> Read for Digest<T>{
 fn read(&mut self,bytes:&mut [u8])->io::Result<usize>{let n=self.inner.read(bytes)?;self.add(&bytes[..n]);Ok(n)}
}
fn save_proc(path:&Path,count:usize,source:&Source)->Result<(),Error>{
 let Source::Memory{spacing,pages,recipes,..}=source else{return Err("not a PROC4 memory source".into());};
 if source.bytes()?>MAX_PROC_FILE{return Err("PROC4 cache exceeds per-file limit".into());}
 let stamp=SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
 let temp=path.with_extension(format!("tmp-{}-{stamp}",std::process::id()));
 let result=(||->Result<(),Error>{
  let mut w=Digest::new(BufWriter::with_capacity(1024*1024,File::create(&temp)?));
  w.write_all(PROC_MAGIC)?;
  put(&mut w,u32::try_from(count)?)?;
  put(&mut w,spacing.to_bits())?;
  put(&mut w,u32::try_from(recipes.len())?)?;
  w.write_all(bytemuck::cast_slice(recipes))?;
  for p in pages{
   // The palette is shared by all pages; no need to store it again.
   put(&mut w,u32::try_from(p.level)?)?;
   put(&mut w,u32::try_from(p.points.len())?)?;
   put(&mut w,u32::try_from(p.blocks.len())?)?;
   w.write_all(bytemuck::cast_slice(&p.points))?;
   w.write_all(bytemuck::cast_slice(&p.blocks))?;
  }
  put(&mut w,u32::MAX)?;
  let checksum=w.hash;
  w.inner.write_all(&checksum.to_le_bytes())?;
  w.inner.flush()?;w.inner.get_ref().sync_all()?;drop(w);
  fs::rename(&temp,path)?;
  Ok(())
 })();
 if result.is_err(){let _=fs::remove_file(&temp);}
 result
}
fn load_proc(path:&Path,count:usize,materials:usize)->Result<Source,Error>{
 let file=File::open(path)?;
 let bytes=file.metadata()?.len();
 if bytes>MAX_PROC_FILE||bytes<32{return Err("invalid PROC4 cache file size".into());}
 let mut r=Digest::new(BufReader::with_capacity(1024*1024,file));
 let mut magic=[0u8;8];r.read_exact(&mut magic)?;
 if &magic!=PROC_MAGIC||get(&mut r)? as usize!=count{return Err("invalid PROC4 cache header".into());}
 let spacing=f32::from_bits(get(&mut r)?);
 if !spacing.is_finite()||spacing<=0.0{return Err("invalid PROC4 spacing".into());}
 let nr=get(&mut r)? as usize;
 let mut remaining=bytes-20;
 let recipe_bytes=nr as u64*4;
 if nr<=256||recipe_bytes>remaining.saturating_sub(12){return Err("invalid PROC4 recipe length".into());}
 let mut recipes=vec![0u32;nr];
 r.read_exact(bytemuck::cast_slice_mut(&mut recipes))?;
 remaining-=recipe_bytes;
 let mut palette=[0u32;256];palette.copy_from_slice(&recipes[..256]);
 // Validate every descriptor and keep its exact start offset. GPU segments
 // reference absolute offsets into the common descriptor buffer.
 let mut starts=Vec::new();let mut offset=256usize;
 while offset<nr{
  if nr-offset<22{return Err("truncated PROC4 descriptor".into());}
  let cells=recipes[offset+12] as usize;
  let n=21+cells.div_ceil(2);
  if !(1..=64).contains(&cells)||n>nr-offset||recipes[offset+13] as usize>=materials
   ||recipes[offset..offset+9].iter().chain(recipes[offset+14..offset+21].iter()).any(|&v|!f32::from_bits(v).is_finite()){
   return Err("invalid PROC4 descriptor".into());
  }
  for j in 0..cells{
   let cell=(recipes[offset+21+j/2]>>((j%2)*16))&255;
   if cell>=64{return Err("invalid PROC4 cell".into());}
  }
  starts.push(offset as u32);offset+=n;
 }
 let mut pages=Vec::new();let mut counts=Vec::<usize>::new();
 loop{
  if remaining<12{return Err("truncated PROC4 pages".into());}
  let level=get(&mut r)?;remaining-=4;
  if level==u32::MAX{break;}
  if remaining<20{return Err("truncated PROC4 page header".into());}
  let level=level as usize;let nw=get(&mut r)? as usize;let nb=get(&mut r)? as usize;remaining-=8;
  let payload=nw as u64*4+nb as u64*32;
  if level>32||level>counts.len()||(!counts.is_empty()&&level+1<counts.len())
   ||nw==0||nw>PROC_WORDS||nb==0||nb>PROC_BLOCKS||payload>remaining.saturating_sub(12){
   return Err("invalid PROC4 page header".into());
  }
  let mut points=vec![0u32;nw];let mut blocks=vec![Block::zeroed();nb];
  r.read_exact(bytemuck::cast_slice_mut(&mut points))?;
  r.read_exact(bytemuck::cast_slice_mut(&mut blocks))?;
  remaining-=payload;
  let mut cursor=0usize;let mut total=0usize;
  for b in &blocks{
   let n=b.count as usize;
   if !(1..=512).contains(&n)||b.start as usize!=cursor||cursor>=nw
    ||b.lo.iter().zip(b.hi.iter()).any(|(a,z)|!a.is_finite()||!z.is_finite()||a>z){
    return Err("invalid PROC4 block".into());
   }
   let segments=points[cursor] as usize;
   if !(1..=512).contains(&segments)||segments>(nw-cursor-1)/3{return Err("invalid PROC4 segment count".into());}
   let end=cursor+1+segments*3;
   let mut prev=0u32;
   for seg in points[cursor+1..end].chunks_exact(3){
    if starts.binary_search(&seg[0]).is_err()||seg[2]<=prev||seg[2] as usize>n
     ||u64::from(seg[1])+u64::from(seg[2]-prev)>count as u64{
     return Err("invalid PROC4 segment".into());
    }
    prev=seg[2];
   }
   if prev as usize!=n{return Err("invalid PROC4 block coverage".into());}
   cursor=end;total+=n;
  }
  if cursor!=nw{return Err("invalid PROC4 page coverage".into());}
  if level==counts.len(){counts.push(0);}
  counts[level]+=total;
  if counts[level]>count{return Err("invalid PROC4 LOD count".into());}
  pages.push(Page{level,points,blocks,palette});
 }
 let mut expected=count;
 if counts.is_empty(){return Err("empty PROC4 cache".into());}
 for (i,&n) in counts.iter().enumerate(){
  if n!=expected||(expected<=256&&i+1!=counts.len()){return Err("invalid PROC4 LOD sequence".into());}
  if expected>256{expected=expected.div_ceil(4);}
 }
 if counts.last().copied().unwrap_or(usize::MAX)>256||remaining!=8{return Err("incomplete PROC4 cache".into());}
 let checksum=r.hash;
 let mut tail=[0u8;8];r.inner.read_exact(&mut tail)?;
 if u64::from_le_bytes(tail)!=checksum{return Err("PROC4 cache checksum mismatch".into());}
 Ok(Source::Memory{spacing,counts,pages,recipes})
}

const MAGIC:&[u8;8]=b"IGP00001";
pub(crate) const MAX_POINTS:usize=1_048_576;
pub(crate) const MAX_BLOCKS:usize=8192;

pub(crate) fn model_path(geo:&TreeGeometry,count:usize)->Result<PathBuf,Error>{
 let mut h=DefaultHasher::new();
 MAGIC.hash(&mut h);
 include_str!("dense_points.rs").hash(&mut h);
 include_str!("packed_points.rs").hash(&mut h);
 include_str!("trees.rs").hash(&mut h);
 include_str!("tree_texture.rs").hash(&mut h);
 cfg!(target_endian="little").hash(&mut h);
 geo.hash_point_source(&mut h);
 let base=std::env::var_os("IGOR_POINT_CACHE_DIR").map(PathBuf::from).unwrap_or_else(||PathBuf::from(".igor-cache/planet-packed"));
 let dir=base.join(format!("v1-n{count}-p{MAX_POINTS}-b{MAX_BLOCKS}"));
 fs::create_dir_all(&dir)?;
 Ok(dir.join(format!("model-{:016x}.igp",h.finish())))
}
fn put(w:&mut impl Write,x:u32)->io::Result<()>{w.write_all(&x.to_le_bytes())}
fn get(r:&mut impl Read)->io::Result<u32>{let mut b=[0u8;4];r.read_exact(&mut b)?;Ok(u32::from_le_bytes(b))}
fn page(w:&mut impl Write,level:usize,pts:&[u32],blocks:&[Block],palette:&[u32;256])->io::Result<()>{
 put(w,level as u32)?;put(w,pts.len() as u32)?;put(w,blocks.len() as u32)?;
 w.write_all(bytemuck::cast_slice(palette))?;
 w.write_all(bytemuck::cast_slice(pts))?;
 w.write_all(bytemuck::cast_slice(blocks))?;
 Ok(())
}
pub fn prepare(path:&Path,geo:&TreeGeometry,model:usize,count:usize,max_points:usize,max_blocks:usize,lo:Vec3,hi:Vec3)->Result<(),Error>{
 if path.is_file(){println!("cache hit model {model}: {}",path.display());return Ok(());}
 let cloud=dense_points::generate_stratified_from_geometry(geo,model,count,lo,hi)?;
 let counts=save_cloud(path,cloud,max_points,max_blocks)?;
 println!("cache saved model {model}: {} (LOD counts {counts:?})",path.display());
 Ok(())
}
pub(crate) fn save_cloud(path:&Path,cloud:dense_points::Cloud,max_points:usize,max_blocks:usize)->Result<Vec<usize>,Error>{
 let stamp=SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
 let temp=path.with_extension(format!("tmp-{}-{stamp}",std::process::id()));
 let result=(||->Result<Vec<usize>,Error>{
  let count=cloud.count;
  let mut w=BufWriter::with_capacity(1024*1024,File::create(&temp)?);
  w.write_all(MAGIC)?;put(&mut w,count as u32)?;put(&mut w,cloud.spacing.to_bits())?;
  let counts=crate::packed_points::build(cloud,max_points,max_blocks,|level,pts,bs,pal|{
   page(&mut w,level,pts,bs,pal)?;Ok(())
  })?;
  put(&mut w,u32::MAX)?;
  w.flush()?;w.get_ref().sync_all()?;drop(w);
  fs::rename(&temp,path)?;
  Ok(counts)
 })();
 if result.is_err(){let _=fs::remove_file(&temp);}
 result
}
pub fn load(path:&Path,count:usize,max_points:usize,max_blocks:usize,mut upload:impl FnMut(usize,&[u32],&[Block],&[u32;256])->Result<(),Error>)->Result<(f32,Vec<usize>),Error>{
 let mut r=BufReader::with_capacity(1024*1024,File::open(path)?);
 let mut magic=[0u8;8];r.read_exact(&mut magic)?;
 if &magic!=MAGIC||get(&mut r)? as usize!=count{return Err("invalid packed cache header".into());}
 let spacing=f32::from_bits(get(&mut r)?);
 if !spacing.is_finite()||spacing<=0.0{return Err("invalid packed cache spacing".into());}
 let mut counts=Vec::<usize>::new();
 let mut palette=[0u32;256];let mut pts=Vec::<u32>::new();let mut blocks=Vec::<Block>::new();
 loop{
  let level=get(&mut r)?;
  if level==u32::MAX{break;}
  let level=level as usize;let np=get(&mut r)? as usize;let nb=get(&mut r)? as usize;
  if level>32||level>counts.len()||(!counts.is_empty()&&level+1<counts.len())||np==0||np>max_points||nb==0||nb>max_blocks{return Err("invalid packed cache page".into());}
  r.read_exact(bytemuck::cast_slice_mut(&mut palette))?;
  pts.resize(np,0);blocks.resize(nb,Block::zeroed());
  r.read_exact(bytemuck::cast_slice_mut(&mut pts))?;
  r.read_exact(bytemuck::cast_slice_mut(&mut blocks))?;
  let mut covered=0usize;
  for b in &blocks{
   let n=(b.count&0x7fffffff) as usize;
   if n==0||n>512||b.start as usize!=covered||covered+n>np||b.lo.iter().zip(b.hi.iter()).any(|(a,z)|!a.is_finite()||!z.is_finite()||a>z){return Err("invalid packed cache block".into());}
   covered+=n;
  }
  if covered!=np{return Err("invalid packed cache coverage".into());}
  if level==counts.len(){counts.push(0);}
  counts[level]+=np;
  if counts[level]>count{return Err("invalid packed cache count".into());}
  upload(level,&pts,&blocks,&palette)?;
 }
 let mut tail=[0u8;1];
 if counts.first()!=Some(&count)||r.read(&mut tail)?!=0{return Err("incomplete or invalid packed cache".into());}
 Ok((spacing,counts))
}

#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn procedural_pages_share_valid_descriptors(){
  let mut geo=TreeGeometry::default();
  geo.add_mesh(vec![crate::MeshPart{
   positions:vec![[0.,0.,0.],[1.,0.,0.],[0.,1.,0.]],
   normals:vec![[0.,0.,1.];3],uvs:vec![[0.,0.],[1.,0.],[0.,1.]],indices:vec![0,1,2],
   color:image::RgbaImage::from_pixel(1,1,image::Rgba([100,180,60,255])),
   factor:[1.;4],alpha_cutoff:None,
  }]).unwrap();
  let src=Source::procedural(&geo,0,1025).unwrap();
  let descriptors=src.recipes();
  assert!(descriptors.len()>256);
  let mut totals=Vec::<usize>::new();
  let (_,counts)=src.upload(|level,words,blocks,_|{
   while totals.len()<=level{totals.push(0);}
   for b in blocks{
    let start=b.start as usize;let n=words[start] as usize;
    assert!((1..=512).contains(&n));
    let mut end=0;
    for segment in words[start+1..start+1+n*3].chunks_exact(3){
     let offset=segment[0] as usize;
     assert!(offset>=256&&offset+21<descriptors.len());
     assert!(segment[2]>end);end=segment[2];
    }
    assert_eq!(end,b.count);totals[level]+=end as usize;
   }
   Ok(())
  }).unwrap();
  assert_eq!(counts,vec![1025,257,65]);assert_eq!(totals,counts);
 }
 #[test]fn proc_cache_round_trip_and_corruption(){
  let mut geo=TreeGeometry::default();
  geo.add_mesh(vec![crate::MeshPart{
   positions:vec![[0.,0.,0.],[1.,0.,0.],[0.,1.,0.]],
   normals:vec![[0.,0.,1.];3],uvs:vec![[0.,0.],[1.,0.],[0.,1.]],indices:vec![0,1,2],
   color:image::RgbaImage::from_pixel(1,1,image::Rgba([100,180,60,255])),
   factor:[1.;4],alpha_cutoff:None,
  }]).unwrap();
  let src=Source::procedural(&geo,0,1025).unwrap();
  let path=std::env::temp_dir().join(format!("igor-proc4-test-{}-{}.igp4",std::process::id(),SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
  save_proc(&path,1025,&src).unwrap();
  let loaded=load_proc(&path,1025,geo.materials.len()).unwrap();
  assert_eq!(src.recipes(),loaded.recipes());
  let pages=|source:&Source|{
   let mut out=Vec::new();
   let (spacing,counts)=source.upload(|level,words,blocks,palette|{
    out.push((level,words.to_vec(),bytemuck::cast_slice::<Block,u8>(blocks).to_vec(),*palette));Ok(())
   }).unwrap();
   (spacing.to_bits(),counts,out)
  };
  assert_eq!(pages(&src),pages(&loaded));
  assert!(load_proc(&path,1024,geo.materials.len()).is_err());
  let mut bytes=fs::read(&path).unwrap();let last=bytes.len()-1;bytes[last]^=1;fs::write(&path,&bytes).unwrap();
  assert!(load_proc(&path,1025,geo.materials.len()).is_err());
  bytes.truncate(bytes.len()/2);fs::write(&path,&bytes).unwrap();
  assert!(load_proc(&path,1025,geo.materials.len()).is_err());
  fs::remove_file(path).unwrap();
 }
 #[test]fn transient_pages_round_trip(){
  use crate::dense_points::{Cloud, Point};
  let cloud=Cloud{bins:vec![vec![Point{xy:1,z:2,color:0x336633};1025]],count:1025,center:Vec3::ZERO,height:1.0,spacing:0.01};
  let source=Source::from_cloud(cloud).unwrap();
  let mut seen=Vec::new();
  let (spacing,counts)=source.upload(|level,pts,blocks,_|{
   while seen.len()<=level{seen.push(0usize);}
   seen[level]+=pts.len();
   assert_eq!(blocks.iter().map(|b|(b.count&0x7fffffff) as usize).sum::<usize>(),pts.len());
   Ok(())
  }).unwrap();
  assert_eq!(spacing,0.01);
  assert_eq!(counts,vec![1025,257,65]);
  assert_eq!(seen,counts);
  assert!(source.bytes().unwrap()>1025*4);
 }
 #[test]fn page_round_trip(){
  let path=std::env::temp_dir().join(format!("igor-cache-test-{}-{}.igp",std::process::id(),SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
  let mut f=File::create(&path).unwrap();
  f.write_all(MAGIC).unwrap();put(&mut f,2).unwrap();put(&mut f,0.01f32.to_bits()).unwrap();
  let b=Block{lo:[0.;3],hi:[1.;3],start:0,count:2};
  page(&mut f,0,&[0x12345678,0x87654321],&[b],&[7;256]).unwrap();put(&mut f,u32::MAX).unwrap();drop(f);
  let (spacing,counts)=load(&path,2,512,2,|level,p,b,pal|{assert_eq!(level,0);assert_eq!(p,&[0x12345678,0x87654321]);assert_eq!(b[0].count,2);assert_eq!(pal[0],7);Ok(())}).unwrap();
  assert_eq!(spacing,0.01);assert_eq!(counts,vec![2]);
  fs::remove_file(path).unwrap();
 }
}
