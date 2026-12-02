//! Conservative directional range lookup, adapted from the standalone IDX4 renderer.
use crate::dense_points::Block;
use glam::{Vec3,Quat};
 // Experimental conservative directional range lookup. Not a baked first-hit
 // visibility map: a block AABB is not an opaque surface. Keep Hi-Z and the
 // original per-block GPU tests. Only discard ranges outside the camera frustum.
 // Small pages are intentionally not indexed; scanning them is cheaper.
 pub(super) const MIN_INDEX_BLOCKS:usize=64;
 const INDEX_BINS:usize=64;
 const INDEX_GROUP:usize=64;
 const NO_RANGE:(u32,u32)=(u32::MAX,0);
 const FINE_GROUP:usize=8;
 const MAX_RANGES:usize=4;
 // Sorted, disjoint half-open intervals. If the capacity is exceeded,
 // fill the smallest gap instead of dropping a candidate.
 #[derive(Clone,Copy,Debug,PartialEq,Eq)]
 pub(super) struct RangeSet{items:[(u32,u32);MAX_RANGES],len:usize}
 impl RangeSet{
     pub(super) const EMPTY:Self=Self{items:[(0,0);MAX_RANGES],len:0};
     pub(super) fn single(a:u32,b:u32)->Self{let mut s=Self::EMPTY;s.push(a,b);s}
     // Spatial LOD ranges must never fill a gap belonging to another LOD.
     pub(super) fn exact(items:&[(u32,u32)])->Self{
         assert!(items.len()<=MAX_RANGES);
         let mut s=Self::EMPTY;for &(a,b) in items{s.push(a,b);}s
     }
     pub(super) fn push(&mut self,a:u32,b:u32){
         if a>=b{return;}
         if self.len>0&&a<=self.items[self.len-1].1{
             self.items[self.len-1].1=self.items[self.len-1].1.max(b);return;
         }
         if self.len<MAX_RANGES{self.items[self.len]=(a,b);self.len+=1;return;}
         let mut smallest=a-self.items[MAX_RANGES-1].1;
         let mut merge=MAX_RANGES-1;
         for i in 0..MAX_RANGES-1{
             let gap=self.items[i+1].0-self.items[i].1;
             if gap<smallest{smallest=gap;merge=i;}
         }
         if merge==MAX_RANGES-1{self.items[merge].1=b;return;}
         self.items[merge].1=self.items[merge+1].1;
         for i in merge+1..MAX_RANGES-1{self.items[i]=self.items[i+1];}
         self.items[MAX_RANGES-1]=(a,b);
     }
     fn intersect(self,other:Self)->Self{
         let mut out=Self::EMPTY;let(mut i,mut j)=(0,0);
         while i<self.len&&j<other.len{
             let(a,b)=self.items[i];let(c,d)=other.items[j];
             out.push(a.max(c),b.min(d));
             if b<=d{i+=1;}else{j+=1;}
         }
         out
     }
     // Partition exactly: remove a prefix or suffix of a single interval.
     // A direction lookup proposes seed blocks, never proves invisibility.
     fn seed_split(self,front:Self)->(Self,Self){
         let total=self.items[..self.len].iter().map(|&(a,b)|b-a).sum::<u32>();
         if total<64{return (Self::EMPTY,self);}
         let cap=total/4;
         let mut best=None;let mut best_score=0u32;
         for (i,&(a,b)) in self.items[..self.len].iter().enumerate(){
             let n=cap.min(b-a);
             for (x,y) in [(a,a+n),(b-n,b)]{
                 let score=front.items[..front.len].iter().map(|&(c,d)|y.min(d).saturating_sub(x.max(c))).sum::<u32>();
                 if score>best_score{best_score=score;best=Some((i,x,y));}
             }
         }
         let Some((i,x,y))=best else{return (Self::EMPTY,self);};
         if best_score<8{return (Self::EMPTY,self);}
         let mut rest=Self::EMPTY;
         for (j,&(a,b)) in self.items[..self.len].iter().enumerate(){
             if j==i{rest.push(a,x);rest.push(y,b);}else{rest.push(a,b);}
         }
         (Self::single(x,y),rest)
     }
     pub(super) fn packed(self)->([u32;4],[u32;4],u32){
         let mut starts=[0;4];let mut ends=[0;4];let mut n=0;
         for i in 0..MAX_RANGES{
             if i<self.len{let(a,b)=self.items[i];starts[i]=a;n+=b-a;}
             ends[i]=n;
         }
         (starts,ends,n)
     }
 }
 struct FineLookup{span:f32,ranges:Vec<RangeSet>}

 fn union_range(a:(u32,u32),b:(u32,u32))->(u32,u32){
     (a.0.min(b.0),a.1.max(b.1))
 }
 pub(super) fn directions()->Vec<Vec3>{
     let mut dirs=Vec::with_capacity(26);
     for x in -1i32..=1{for y in -1i32..=1{for z in -1i32..=1{
         if x!=0||y!=0||z!=0{dirs.push(Vec3::new(x as f32,y as f32,z as f32).normalize());}
     }}}
     dirs
 }
 struct DirectionLookup{
     span:f32,
     ranges:[(u32,u32);INDEX_BINS],
 }
 pub(super) struct DirectionalIndex{
     center:Vec3,
     extent:Vec3,
     n:u32,
     tables:Vec<DirectionLookup>,
     fine:Vec<FineLookup>,
 }
 // A lookup bin includes all groups whose maximum projection falls in this
 // bin or above it. Rounding the threshold DOWN can only add candidates.
 fn projection_bin(value:f32,span:f32)->usize{
     if span<=1e-8{return 0;}
     (((value+span)/(2.0*span)*INDEX_BINS as f32).floor() as usize).min(INDEX_BINS-1)
 }
 impl DirectionalIndex{
     fn build(blocks:&[Block],dirs:&[Vec3])->Self{
         let mut lo=Vec3::splat(f32::INFINITY);
         let mut hi=Vec3::splat(f32::NEG_INFINITY);
         let groups:Vec<_>=blocks.chunks(INDEX_GROUP).enumerate().map(|(i,group)|{
             let mut a=Vec3::splat(f32::INFINITY);
             let mut b=Vec3::splat(f32::NEG_INFINITY);
             for block in group{a=a.min(Vec3::from_array(block.lo));b=b.max(Vec3::from_array(block.hi));}
             lo=lo.min(a);hi=hi.max(b);
             (a,b,(i*INDEX_GROUP) as u32,(i*INDEX_GROUP+group.len()) as u32)
         }).collect();
         let center=(lo+hi)*0.5;
         let extent=(hi-lo)*0.5;
         let tables=dirs.iter().map(|&d|{
             let span=extent.dot(d.abs())+0.001;
             let mut ranges=[NO_RANGE;INDEX_BINS];
             for &(a,b,first,end) in &groups{
                 let support=((a+b)*0.5-center).dot(d)+((b-a)*0.5).dot(d.abs());
                 let k=projection_bin(support,span);
                 ranges[k]=union_range(ranges[k],(first,end));
             }
             for k in (0..INDEX_BINS-1).rev(){ranges[k]=union_range(ranges[k],ranges[k+1]);}
             DirectionLookup{span,ranges}
         }).collect();
         Self{center,extent,n:blocks.len() as u32,tables,fine:Vec::new()}
     }
     pub(super) fn build_fine(blocks:&[Block],dirs:&[Vec3])->Self{
         let mut index=Self::build(blocks,dirs);
         let groups:Vec<_>=blocks.chunks(FINE_GROUP).map(|group|{
             let mut lo=Vec3::splat(f32::INFINITY);let mut hi=Vec3::splat(f32::NEG_INFINITY);
             for b in group{lo=lo.min(Vec3::from_array(b.lo));hi=hi.max(Vec3::from_array(b.hi));}
             ((lo+hi)*0.5-index.center,(hi-lo)*0.5)
         }).collect();
         index.fine=dirs.iter().map(|&d|{
             let span=index.extent.dot(d.abs())+0.001;
             let bins:Vec<_>=groups.iter().map(|&(c,e)|projection_bin(c.dot(d)+e.dot(d.abs()),span)).collect();
             let mut ranges=vec![RangeSet::EMPTY;INDEX_BINS];
             // Precompute the conservative union for each quantized threshold.
             // Runtime queries never scan these groups.
             for (k,ranges_k) in ranges.iter_mut().enumerate(){
                 for (i,&b) in bins.iter().enumerate(){
                     if b>=k{ranges_k.push((i*FINE_GROUP) as u32,((i+1)*FINE_GROUP).min(blocks.len()) as u32);}
                 }
             }
             FineLookup{span,ranges}
         }).collect();
         index
     }
     pub(super) fn bytes(&self)->usize{
         std::mem::size_of::<Self>()+self.tables.capacity()*std::mem::size_of::<DirectionLookup>()
         +self.fine.capacity()*std::mem::size_of::<FineLookup>()
         +self.fine.iter().map(|t|t.ranges.capacity()*std::mem::size_of::<RangeSet>()).sum::<usize>()
     }
     pub(super) fn select_ranges(&self,planes:&[LocalPlane],dirs:&[Vec3])->RangeSet{
         let Some((first,n))=self.select(planes,dirs) else{return RangeSet::EMPTY;};
         let mut out=RangeSet::single(first,first+n);
         if self.fine.is_empty(){return out;}
         for plane in planes{
             let d=dirs[plane.direction];let table=&self.fine[plane.direction];
             let threshold=plane.normal.dot(plane.eye-self.center)
                 -plane.margin-self.extent.dot((plane.normal-d).abs())-0.002;
             if !threshold.is_finite(){continue;}
             out=out.intersect(table.ranges[projection_bin(threshold,table.span)]);
             if out.len==0{break;}
         }
         out
     }
     pub(super) fn split_seed(&self,ranges:RangeSet,dir:usize)->(RangeSet,RangeSet){
         if self.fine.is_empty(){return (RangeSet::EMPTY,ranges);}
         let (seed,rest)=ranges.seed_split(self.fine[dir].ranges[48]);
         if seed.len!=0{return (seed,rest);}
         ranges.seed_split(self.fine[dir].ranges[40])
     }
     fn select(&self,planes:&[LocalPlane],dirs:&[Vec3])->Option<(u32,u32)>{
         let mut first=0;
         let mut end=self.n;
         for plane in planes{
             let d=dirs[plane.direction];
             let table=&self.tables[plane.direction];
             // For every point x in the page, |(n-d) dot (x-center)|
             // <= extent dot abs(n-d). Relax the exact plane by this bound.
             let threshold=plane.normal.dot(plane.eye-self.center)
                 -plane.margin-self.extent.dot((plane.normal-d).abs())-0.002;
             if !threshold.is_finite(){continue;}
             let (a,b)=table.ranges[projection_bin(threshold,table.span)];
             first=first.max(a);end=end.min(b);
             if first>=end{return None;}
         }
         Some((first,end-first))
     }
 }
 #[derive(Clone,Copy)]
 pub(super) struct LocalPlane{normal:Vec3,eye:Vec3,margin:f32,direction:usize}
 pub(super) fn local_planes(origin:Vec3, rotation:Quat, scale:f32, eyes:[Vec3;4], planes:[Vec3;4], motion:[f32;4], dirs:&[Vec3])->Option<[LocalPlane;4]>{
     if !scale.is_finite()||scale<=0.000001||dirs.is_empty(){return None;}
     let inv=rotation.conjugate();
     let margin_world=Vec3::new(motion[0].abs()+motion[3].abs(),motion[3].abs()*0.28,motion[1].abs()+motion[3].abs());
     Some(std::array::from_fn(|i|{
         let eye=(inv*(eyes[i]-origin))/scale;
         let world_normal=planes[i].normalize();
         let normal=inv*world_normal;
         let direction=nearest_direction(normal,dirs);
         let margin=(margin_world.dot(world_normal.abs())+0.02)/scale;
         LocalPlane{normal,eye,margin,direction}
     }))
 }
 pub(super) fn nearest_direction(normal:Vec3,dirs:&[Vec3])->usize{
     dirs.iter().enumerate().max_by(|(_,a),(_,b)|normal.dot(**a).total_cmp(&normal.dot(**b))).map(|(i,_)|i).unwrap_or(0)
 }
 #[cfg(test)]
 mod directional_index_tests{
     use super::*;
     #[test]
     fn rotated_planes_preserve_visible_blocks(){
         let dirs=directions();
         let origin=Vec3::new(4.0,2.0,-3.0);
         let rotation=Quat::from_rotation_x(0.7)*Quat::from_rotation_y(1.13);
         let scale=1.7;
         let blocks:Vec<_>=(0..257).map(|i|{
             let p=Vec3::new((i%31) as f32*0.1,((i*17)%19) as f32*0.2,0.2);
             Block{lo:p.to_array(),hi:(p+Vec3::splat(0.12)).to_array(),start:0,count:1}
         }).collect();
         let index=DirectionalIndex::build_fine(&blocks,&dirs);
         let eyes=[origin+Vec3::new(1.0,0.0,0.0);4];
         let normals=[Vec3::X,Vec3::Y,Vec3::Z,Vec3::new(1.,1.,1.).normalize()];
         let planes=local_planes(origin,rotation,scale,eyes,normals,[0.;4],&dirs).unwrap();
         let ranges=index.select_ranges(&planes,&dirs);
         for (i,b) in blocks.iter().enumerate(){
             let center=(Vec3::from_array(b.lo)+Vec3::from_array(b.hi))*0.5;
             let extent=(Vec3::from_array(b.hi)-Vec3::from_array(b.lo))*0.5;
             if planes.iter().all(|p|(center-p.eye).dot(p.normal)+extent.dot(p.normal.abs())+p.margin>=0.0){
                 assert!(ranges.items[..ranges.len].iter().any(|&(a,b)|a<=i as u32&&(i as u32)<b));
             }
         }
     }
     #[test]
     fn ranges_never_drop_aabb_that_intersects_all_planes(){
         let dirs=directions();
         let blocks:Vec<_>=(0..513).map(|i|{
             let p=Vec3::new((i%29) as f32*0.3,((i*17)%31) as f32*0.2,((i*47)%43) as f32*0.1);
             Block{lo:p.to_array(),hi:(p+Vec3::splat(0.12)).to_array(),start:0,count:1}
         }).collect();
         let index=DirectionalIndex::build(&blocks,&dirs);
         for i in 0..256{
             let n=Vec3::new((i as f32*0.37).sin(),(i as f32*0.17).cos(),(i as f32*0.53).sin()).normalize();
             let eye=Vec3::new(i as f32*0.05-3.0,2.0,1.5);
             let direction=dirs.iter().enumerate().max_by(|(_,a),(_,b)|n.dot(**a).total_cmp(&n.dot(**b))).unwrap().0;
             let plane=LocalPlane{normal:n,eye,margin:0.0,direction};
             let range=index.select(&[plane],&dirs);
             for (j,b) in blocks.iter().enumerate(){
                 let a=Vec3::from_array(b.lo);let z=Vec3::from_array(b.hi);
                 let support=((a+z)*0.5-eye).dot(n)+((z-a)*0.5).dot(n.abs());
                 if support>=0.0{
                     let (first,count)=range.expect("nonempty conservative range");
                     assert!((first..first+count).contains(&(j as u32)));
                 }
             }
         }
     }
     #[test]
     fn fine_index_preserves_candidates_and_packs_multiple_ranges(){
         let dirs=directions();
         let blocks:Vec<_>=(0..256).map(|i|{
             let x=if (i/8)%4==1{10.0}else{0.0};
             let p=Vec3::new(x,(i%7) as f32*0.01,0.0);
             Block{lo:p.to_array(),hi:p.to_array(),start:0,count:1}
         }).collect();
         let index=DirectionalIndex::build_fine(&blocks,&dirs);
         let direction=dirs.iter().position(|&d|d==Vec3::X).unwrap();
         let plane=LocalPlane{normal:Vec3::X,eye:Vec3::new(5.0,0.0,0.0),margin:0.0,direction};
         let ranges=index.select_ranges(&[plane],&dirs);
         let (starts,ends,n)=ranges.packed();
         assert!(ranges.len>1&&n<256);
         let mut mapped=Vec::new();
         for j in 0..n{
             let i=ends.iter().position(|&end|j<end).unwrap();
             mapped.push(starts[i]+j-if i==0{0}else{ends[i-1]});
         }
         for i in 0..256u32{if (i/8)%4==1{assert!(mapped.contains(&i));}}
         assert!(mapped.windows(2).all(|pair|pair[0]<pair[1]));
     }
     #[test]
     fn fine_index_is_conservative_for_oblique_planes(){
         let dirs=directions();
         let blocks:Vec<_>=(0..513).map(|i|{
             let p=Vec3::new((i%29) as f32*0.3,((i*17)%31) as f32*0.2,((i*47)%43) as f32*0.1);
             Block{lo:p.to_array(),hi:(p+Vec3::splat(0.12)).to_array(),start:0,count:1}
         }).collect();
         let index=DirectionalIndex::build_fine(&blocks,&dirs);
         for i in 0..256{
             let n=Vec3::new((i as f32*0.37).sin(),(i as f32*0.17).cos(),(i as f32*0.53).sin()).normalize();
             let eye=Vec3::new(i as f32*0.05-3.0,2.0,1.5);
             let direction=dirs.iter().enumerate().max_by(|(_,a),(_,b)|n.dot(**a).total_cmp(&n.dot(**b))).unwrap().0;
             let plane=LocalPlane{normal:n,eye,margin:0.1,direction};
             let ranges=index.select_ranges(&[plane],&dirs);
             for (j,b) in blocks.iter().enumerate(){
                 let a=Vec3::from_array(b.lo);let z=Vec3::from_array(b.hi);
                 let support=((a+z)*0.5-eye).dot(n)+((z-a)*0.5).dot(n.abs())+plane.margin;
                 if support>=0.0{assert!(ranges.items[..ranges.len].iter().any(|&(a,b)|a<=j as u32&&(j as u32)<b));}
             }
         }
     }
     #[test]
     fn seed_partition_is_exact_even_with_four_ranges(){
         let mut ranges=RangeSet::EMPTY;
         for (a,b) in [(0,64),(80,96),(120,220),(300,384)]{ranges.push(a,b);}
         for (a,b) in [(0,5),(20,70),(80,95),(140,180),(360,400),(500,600)]{
             let (seed,rest)=ranges.seed_split(RangeSet::single(a,b));
             for j in 0..600{
                 let has=|s:RangeSet|s.items[..s.len].iter().any(|&(x,y)|x<=j&&j<y);
                 assert_eq!(has(ranges),has(seed)||has(rest));
                 assert!(!(has(seed)&&has(rest)));
             }
         }
         let(seed,_)=ranges.seed_split(RangeSet::single(340,384));
         assert!(seed.len>0);
     }
     #[test]
     fn directly_skips_disjoint_contiguous_groups(){
         let dirs=directions();
         let blocks:Vec<_>=(0..256).map(|i|{
             let p=Vec3::new(i as f32*0.01,0.0,0.0);
             Block{lo:p.to_array(),hi:p.to_array(),start:0,count:1}
         }).collect();
         let index=DirectionalIndex::build(&blocks,&dirs);
         let direction=dirs.iter().position(|&d|d==Vec3::X).unwrap();
         let plane=LocalPlane{normal:Vec3::X,eye:Vec3::new(1.9,0.0,0.0),margin:0.0,direction};
         let (first,count)=index.select(&[plane],&dirs).unwrap();
         assert!(first>=64&&first+count==256);
     }
 }
