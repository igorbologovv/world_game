//! Cylindrical point domains stored in the existing PROC4 page contract.
//! The CPU emits descriptor ranges and conservative bounds only.

use crate::dense_points::Block;
use crate::packed_cache::{Page, Source, PROC_BLOCKS, PROC_WORDS};
use crate::procedural_points::{decimate, sample_hash};
use glam::Vec3;
use std::f32::consts::PI;

type Error = Box<dyn std::error::Error>;

/// Analytic wood surface with transported end frames and an authored UV phase.
#[derive(Clone, Copy)]
pub struct PointCylinder {
    /// Start center and radius in source-space meters.
    pub start: [f32; 4],
    /// End center and radius in source-space meters.
    pub end: [f32; 4],
    /// Two quaternions packed as pairs of snorm16 words at each end.
    pub frames: [u32; 4],
    /// U phase at each end followed by axial V at each end.
    pub uv: [f32; 4],
    /// Signed U repeats, cap mask, surface kind (0 linear, 1 sphere, 2 spline), material ID.
    pub options: [u32; 4],
    /// Radius derivatives per unit length, start tangent factor, junction margin.
    pub curve: [f32; 4],
    /// Parent span index in the supplied slice, or u32::MAX for non-fork spans.
    pub fork_parent:u32,
    pub fork_t:f32,
}

const PALETTE: usize = 256;
const WORDS: usize = 24;
const MAX_DESCRIPTOR_WORDS: usize = 1 << 16;
const BLOCK: usize = 512;

struct Domain {
    offset: u32,
    area: f64,
    lo: Vec3,
    hi: Vec3,
}

fn emit_page(pages: &mut Vec<Page>, page: &mut Page) {
    if !page.blocks.is_empty() {
        let level = page.level;
        pages.push(std::mem::replace(page, Page::empty(level)));
    }
}

#[derive(Default)]
struct PendingBlock {
    ranges: Vec<[u32; 3]>,
    count: usize,
    bounds: Option<[Vec3; 2]>,
}

impl PendingBlock {
    fn push(&mut self, domain: &Domain, offset: usize, count: usize) {
        self.count += count;
        self.ranges
            .push([domain.offset, offset as u32, self.count as u32]);
        let [lo, hi] = self.bounds.unwrap_or([domain.lo, domain.hi]);
        self.bounds = Some([lo.min(domain.lo), hi.max(domain.hi)]);
    }

    fn flush(&mut self, page: &mut Page) {
        let Some([lo, hi]) = self.bounds.take() else {
            return;
        };
        page.blocks.push(Block {
            lo: lo.to_array(),
            hi: hi.to_array(),
            start: page.points.len() as u32,
            count: self.count as u32,
        });
        page.points.push(self.ranges.len() as u32);
        page.points.extend(self.ranges.drain(..).flatten());
        self.count = 0;
    }
}

pub(crate) fn source(
    cylinders: &[PointCylinder],
    root: Vec3,
    scale: f32,
    material: u32,
    count: usize,
) -> Result<Source, Error> {
    let origin = Vec3::new(8.0, 0.0, 8.0);
    let mut recipes = vec![0; PALETTE];
    let mut domains = Vec::new();
    let mut curves = Vec::<[f32;4]>::new();
    let mut addresses=vec![None; cylinders.len()];
    for (ci,cylinder) in cylinders.iter().enumerate() {
        let a = (Vec3::from_slice(&cylinder.start) - root) * scale + origin;
        let b = (Vec3::from_slice(&cylinder.end) - root) * scale + origin;
        let r0 = cylinder.start[3] * scale;
        let r1 = cylinder.end[3] * scale;
        if !a.is_finite()
            || !b.is_finite()
            || !r0.is_finite()
            || !r1.is_finite()
            || r0 < 0.0
            || r1 < 0.0
            || cylinder.uv.iter().chain(cylinder.curve.iter()).any(|v| !v.is_finite())
        {
            return Err("non-finite or negative cylindrical domain".into());
        }
        let [u0, u1, v0, v1] = cylinder.uv;
        let repeats = cylinder.options[0] as i32 as f32;
        let mut add = |kind, area: f32, lo, hi| -> Result<(), Error> {
            if area <= 0.0 {
                return Ok(());
            }
            if !area.is_finite() || recipes.len() + WORDS > MAX_DESCRIPTOR_WORDS {
                return Err(
                    "cylindrical sample descriptors exceed the 16-bit address field".into(),
                );
            }
            let offset = recipes.len() as u32;
            let (uv, delta) = match kind {
                1 => ([u0, v0], [0.0, 0.0]),
                2 => ([u1, v1], [0.0, 0.0]),
                _ => ([u0, v0], [u1 - u0, v1 - v0]),
            };
            recipes.extend(a.extend(r0).to_array().map(f32::to_bits));
            recipes.extend(b.extend(r1).to_array().map(f32::to_bits));
            recipes.extend(cylinder.frames);
            recipes.extend([kind, material]);
            // Same affine UV header as a PROC4 recipe, with axial and angular parameters.
            recipes.extend(
                uv.into_iter()
                    .chain(delta)
                    .chain([repeats, 0.0])
                    .map(f32::to_bits),
            );
            // Word 20 is baked light in PROC4. In a cylindrical sample it is derived from the tagged normal.
            recipes.extend([0, sample_hash(offset), sample_hash(offset ^ 0x87654321), 0]);
            let mut curve=cylinder.curve;
            curve[3]*=scale;
            curves.push(curve);
            if kind==4 {addresses[ci]=Some(offset);}
            domains.push(Domain {
                offset,
                area: f64::from(area),
                lo,
                hi,
            });
            Ok(())
        };

        if cylinder.options[2] == 1 {
            add(3, 4.0 * PI * r0 * r0, a - r0, a + r0)?;
        } else {
            let slant = (a.distance_squared(b) + (r1 - r0).powi(2)).sqrt();
            let smooth = cylinder.options[2] == 2;
            if smooth && r1 > r0 { return Err("smooth branch radius must not increase".into()); }
            let (lo,hi) = if smooth {
                // The center spline's control hull and monotone ring radius.
                let axis = |at: usize| {
                    let x = cylinder.frames[at];
                    let y = cylinder.frames[at+1];
                    let unpack = |word:u32| [(word as u16 as i16) as f32/32767.0,
                                            ((word>>16) as u16 as i16) as f32/32767.0];
                    let [qx,qy]=unpack(x); let [qz,qw]=unpack(y);
                    glam::Quat::from_xyzw(qx,qy,qz,qw).normalize()*Vec3::Z
                };
                let l=a.distance(b);
                let c0=a+axis(0)*(l*cylinder.curve[2]/3.0);
                let c1=b-axis(2)*(l/3.0);
                let r=r0.max(r1)+cylinder.curve[3]*scale+0.0001;
                (a.min(b).min(c0).min(c1)-Vec3::splat(r),
                 a.max(b).max(c0).max(c1)+Vec3::splat(r))
            } else { ((a-r0).min(b-r1),(a+r0).max(b+r1)) };
            add(
                if smooth {4} else {0},
                PI * (r0 + r1) * slant,
                lo, hi,
            )?;
            if cylinder.options[1] & 1 != 0 {
                add(1, PI * r0 * r0, a - r0, a + r0)?;
            }
            if cylinder.options[1] & 2 != 0 {
                add(2, PI * r1 * r1, b - r1, b + r1)?;
            }
        }
    }
    // Keep the 24-word descriptor ABI and normal encoding unchanged.
    // The optional curve tail is indexed by descriptor ordinal, not sample ID.
    // No additional words are allocated for the original linear source.
    if cylinders.iter().any(|c|c.options[2]==2) {
        recipes[255]=recipes.len() as u32;
        recipes.extend(curves.into_iter().flatten().map(f32::to_bits));
        // A compact per-domain adjacency table. Each link stores the other
        // descriptor, the attachment parameters, blend width and local
        // influence sphere. No per-point junction data is allocated.
        let mut links=vec![Vec::<[u32;14]>::new();domains.len()];
        for (i,c) in cylinders.iter().enumerate() {
            if c.fork_parent==u32::MAX {continue;}
            let p=c.fork_parent as usize;
            if p>=i || !c.fork_t.is_finite() || !(0.0..=1.0).contains(&c.fork_t) {
                return Err("invalid DNA fork link".into());
            }
            let (Some(a),Some(b))=(addresses[p],addresses[i]) else {continue;};
            let center=(Vec3::from_slice(&c.start)-root)*scale+origin;
            let r=c.start[3]*scale;
            let k=0.18*r;
            if k<=1e-7 {continue;}
            let span=Vec3::from_slice(&c.start).distance(Vec3::from_slice(&c.end))*scale;
            let reach=(span+r*3.0).max(4.0*r);
            let record=|other:u32,seed:f32,role:u32| {
                let bound=&domains[(other as usize-PALETTE)/WORDS];
                let lo=bound.lo-Vec3::splat(k+0.0001);
                let hi=bound.hi+Vec3::splat(k+0.0001);
                [other,seed.to_bits(),role,k.to_bits(),center.x.to_bits(),
                 center.y.to_bits(),center.z.to_bits(),reach.to_bits(),
                 lo.x.to_bits(),lo.y.to_bits(),lo.z.to_bits(),
                 hi.x.to_bits(),hi.y.to_bits(),hi.z.to_bits()]
            };
            links[((a as usize)-PALETTE)/WORDS].push(record(b,0.0,0));
            links[((b as usize)-PALETTE)/WORDS].push(record(a,c.fork_t,1));
        }
        if links.iter().any(|l|!l.is_empty()) {
            let at=recipes.len();
            recipes[254]=at as u32;
            recipes.resize(at+2*links.len(),0);
            for (i,list) in links.into_iter().enumerate() {
                recipes[at+2*i]=recipes.len() as u32;
                recipes[at+2*i+1]=list.len() as u32;
                recipes.extend(list.into_iter().flatten());
            }
        }
    }
    if crate::env("IGOR_DNA_NATIVE",0u32)!=0
        && crate::env("IGOR_DNA_BAKED_FORKS",0u32)!=0 && recipes[254]!=0 {
        baked_forks::build(&mut recipes,domains.len());
    }
    if crate::env("IGOR_DNA_NATIVE", 0u32) != 0 && crate::env("IGOR_DNA_COMPACT", 0u32) != 0 {
        let surface = crate::env("IGOR_DNA_SURFACE", 0u32) != 0;
        if (surface || crate::env("IGOR_DNA_FAST", 0u32) != 0) && recipes[255] != 0 {
            baked_forks::build_polynomials(&mut recipes, domains.len());
        }
        if surface {
            baked_forks::build_length_bounds(&mut recipes, domains.len());
            if recipes[255] != 0 {
                baked_forks::build_surface_basis(&mut recipes, domains.len());
            }
        }
    }
    let area: f64 = domains.iter().map(|d| d.area).sum();
    if area <= 0.0 || count == 0 {
        return Err("empty cylinder point source".into());
    }
    if crate::env("IGOR_DNA_NATIVE", 0u32) != 0 {
        return Ok(native_source(domains, recipes, area));
    }
    // PROC4 uses Morton ordering so adjacent domains share blocks.
    domains.sort_unstable_by_key(|domain| {
        let q = (((domain.lo + domain.hi) * 0.5) * 4.0)
            .floor()
            .max(Vec3::ZERO)
            .as_uvec3();
        let mut key = 0u64;
        for bit in 0..16 {
            key |= u64::from((q.x >> bit) & 1) << (3 * bit);
            key |= u64::from((q.y >> bit) & 1) << (3 * bit + 1);
            key |= u64::from((q.z >> bit) & 1) << (3 * bit + 2);
        }
        key
    });
    let mut cumulative = 0.0;
    let mut previous = 0;
    let mut quotas: Vec<_> = domains
        .iter()
        .enumerate()
        .map(|(i, domain)| {
            cumulative += domain.area;
            let end = if i + 1 == domains.len() {
                count
            } else {
                ((cumulative / area * count as f64) as usize).clamp(previous, count)
            };
            let quota = end - previous;
            previous = end;
            quota
        })
        .collect();
    let mut pages = Vec::new();
    let mut counts = Vec::new();
    let mut total = count;
    loop {
        let mut page = Page::empty(counts.len());
        counts.push(total);
        let mut pending = PendingBlock::default();
        for (domain, &quota) in domains.iter().zip(&quotas) {
            let mut offset = 0;
            while offset < quota {
                if page.blocks.len() >= PROC_BLOCKS
                    || page.points.len() + 1 + (pending.ranges.len() + 1) * 3 > PROC_WORDS
                {
                    pending.flush(&mut page);
                    emit_page(&mut pages, &mut page);
                }
                let n = (quota - offset).min(BLOCK - pending.count);
                pending.push(domain, offset, n);
                offset += n;
                if pending.count == BLOCK {
                    pending.flush(&mut page);
                }
            }
        }
        pending.flush(&mut page);
        emit_page(&mut pages, &mut page);
        if total <= 256 {
            break;
        }
        total = total.div_ceil(4);
        quotas = decimate(&quotas, total);
    }
    Ok(Source::Memory {
        spacing: (area / count as f64).sqrt() as f32,
        counts,
        pages,
        recipes,
        cylinders: true,
    })
}

// Consecutive sets of 32 domains share a conservative model-space AABB.
pub(crate) const CLUSTER_SIZE: usize = 32;

fn cluster_domains(domains: &mut [Domain], bounds: &mut Vec<u32>) {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for domain in domains.iter() {
        lo = lo.min(domain.lo);
        hi = hi.max(domain.hi);
    }
    if domains.len() <= CLUSTER_SIZE {
        bounds.extend(lo.to_array().map(f32::to_bits));
        bounds.extend(hi.to_array().map(f32::to_bits));
        return;
    }
    let extent = hi-lo;
    let axis = if extent.x >= extent.y && extent.x >= extent.z { 0 }
               else if extent.y >= extent.z { 1 } else { 2 };
    let mid = domains.len().div_ceil(CLUSTER_SIZE)/2 * CLUSTER_SIZE;
    domains.select_nth_unstable_by(mid, |a,b| {
        (a.lo[axis]+a.hi[axis]).total_cmp(&(b.lo[axis]+b.hi[axis]))
            .then_with(|| a.offset.cmp(&b.offset))
    });
    let (left,right) = domains.split_at_mut(mid);
    cluster_domains(left,bounds);
    cluster_domains(right,bounds);
}

fn native_source(mut domains: Vec<Domain>, recipes: Vec<u32>, area: f64) -> Source {
    let count = domains.len();
    let mut page = Page::empty(0);
    cluster_domains(&mut domains, &mut page.points);
    page.blocks = domains.into_iter().map(|d| Block {
        lo: d.lo.to_array(), hi: d.hi.to_array(), start: d.offset, count: 1,
    }).collect();
    Source::Memory {
        spacing: (area / count as f64).sqrt() as f32,
        counts: vec![count], pages: vec![page], recipes, cylinders: true,
    }
}

#[cfg(test)]
mod native_tests {
    use super::*;
    #[test]
    fn spatial_leaves_enclose_every_domain_once() {
        for count in [1usize, 31, 32, 33, 127, 128, 129, 1731] {
            let mut domains: Vec<_> = (0..count).map(|i| {
                let lo = Vec3::new((i*71%113) as f32, (i%17) as f32, -(i as f32));
                Domain { offset:i as u32, area:1.0, lo, hi:lo+Vec3::splat(1.0+(i%7) as f32) }
            }).collect();
            let mut words = Vec::new();
            cluster_domains(&mut domains, &mut words);
            assert_eq!(words.len(), 6 * count.div_ceil(CLUSTER_SIZE));
            let mut seen = vec![false; count];
            for (record, leaf) in words.chunks_exact(6).zip(domains.chunks(CLUSTER_SIZE)) {
                let bounds: [f32;6] = std::array::from_fn(|i| f32::from_bits(record[i]));
                for d in leaf {
                    assert!(Vec3::from_slice(&bounds[..3]).cmple(d.lo).all());
                    assert!(Vec3::from_slice(&bounds[3..]).cmpge(d.hi).all());
                    assert!(!std::mem::replace(&mut seen[d.offset as usize], true));
                }
            }
            assert!(seen.into_iter().all(|v| v));
        }
    }
    #[test]
    fn native_domain_table_has_no_sample_ranges_or_lod_copies() {
        let d = Domain { offset: 256, area: 1.0, lo: Vec3::ZERO, hi: Vec3::ONE };
        let source = native_source(vec![d], vec![0; 280], 1.0);
        let mut uploads = 0;
        let (_, counts) = source.upload(|level, words, bounds, _| {
            uploads += 1;
            assert_eq!(level, 0);
            assert_eq!(words, &[0, 0, 0, 1f32.to_bits(), 1f32.to_bits(), 1f32.to_bits()]);
            assert_eq!(bounds.len(), 1);
            assert_eq!(bounds[0].start, 256);
            assert_eq!(bounds[0].count, 1);
            Ok(())
        }).unwrap();
        assert_eq!(uploads, 1);
        assert_eq!(counts, vec![1]);
    }
}


// Optional bounded, camera-independent compression of the existing fork
// evaluator. Store only local bilinear correction coefficients, not surface
// positions, triangles, or a density-dependent point cloud. Unfit cells
// always retain the original solver, including all sampled trim boundaries.
mod baked_forks {
    use super::{PALETTE, WORDS};
    use glam::{Vec3, Vec4};
    const AXIAL:usize=4;
    const ANGULAR:usize=8;
    const LIMIT_WORDS:usize=64*1024/4;
    const TAU:f32=std::f32::consts::TAU;

    #[derive(Clone,Copy)]
    struct Tube {
        a:Vec3,b:Vec3,r0:f32,r1:f32,q0:Vec4,q1:Vec4,
        slope:[f32;2],span:f32,margin:f32,
        c1:Vec3,c2:Vec3,c3:Vec3,
    }
    fn vec3(w:&[u32],i:usize)->Vec3 {
        Vec3::new(f32::from_bits(w[i]),f32::from_bits(w[i+1]),f32::from_bits(w[i+2]))
    }
    fn frame(w:&[u32],i:usize)->Vec4 {
        let s=|x:u32| (x as u16 as i16 as f32/32767.0).max(-1.0);
        Vec4::new(s(w[i]),s(w[i]>>16),s(w[i+1]),s(w[i+1]>>16)).normalize()
    }
    fn rotate(q:Vec4,v:Vec3)->Vec3 {
        let x=2.0*q.truncate().cross(v);
        v+q.w*x+q.truncate().cross(x)
    }
    fn smooth(t:f32)->f32 {let t=t.clamp(0.0,1.0);t*t*(3.0-2.0*t)}
    fn sign(x:f32)->f32 {if x>=0.0 {1.0}else{-1.0}}
    fn oct(n:Vec3)->u32 {
        let v=n/(n.x.abs()+n.y.abs()+n.z.abs()).max(1e-20);
        let (x,y)=if v.z<0.0{((1.0-v.y.abs())*sign(v.x),(1.0-v.x.abs())*sign(v.y))}else{(v.x,v.y)};
        let q=|x:f32| ((x*0.5+0.5).clamp(0.0,1.0)*255.0).round() as u32;
        q(x)|(q(y)<<8)
    }
    fn unoct(code:u32)->Vec3 {
        let x=(code&255) as f32*(2.0/255.0)-1.0;
        let y=((code>>8)&255) as f32*(2.0/255.0)-1.0;
        let z=1.0-x.abs()-y.abs();
        if z<0.0 {Vec3::new((1.0-y.abs())*sign(x),(1.0-x.abs())*sign(y),z).normalize()}
        else {Vec3::new(x,y,z).normalize()}
    }
    impl Tube {
        fn read(w:&[u32],d:usize)->Self {
            let a=vec3(w,d);let b=vec3(w,d+4);
            let r0=f32::from_bits(w[d+3]);let r1=f32::from_bits(w[d+7]);
            let q0=frame(w,d+8);let mut q1=frame(w,d+10);
            if q0.dot(q1)<0.0 {q1=-q1;}
            let i=w[255] as usize+4*((d-PALETTE)/WORDS);
            let e=|j| f32::from_bits(w[i+j]);
            let span=a.distance(b);
            let da=rotate(q0,Vec3::Z)*(span*e(2));
            let db=rotate(q1,Vec3::Z)*span;
            Self{a,b,r0,r1,q0,q1,slope:[e(0),e(1)],span,margin:e(3),
                c1:da,c2:3.0*(b-a)-2.0*da-db,c3:2.0*(a-b)+da+db}
        }
        fn center(self,t:f32)->Vec3 {((self.c3*t+self.c2)*t+self.c1)*t+self.a}
        fn velocity(self,t:f32)->Vec3 {(3.0*self.c3*t+2.0*self.c2)*t+self.c1}
        fn radius(self,t:f32)->(f32,f32) {
            let da=self.slope[0]*self.span;let db=self.slope[1]*self.span;
            let c=3.0*(self.r1-self.r0)-2.0*da-db;
            let d=2.0*(self.r0-self.r1)+da+db;
            ((((d*t+c)*t+da)*t+self.r0).clamp(self.r0.min(self.r1),self.r0.max(self.r1)),
             (3.0*d*t+2.0*c)*t+da)
        }
        fn frame(self,t:f32)->(Vec4,Vec3) {
            let delta=self.q1-self.q0;
            let x=self.q0+delta*smooth(t);
            let inv=1.0/x.length();
            let q=x*inv;
            let dq=(delta-q*q.dot(delta))*(inv*6.0*t*(1.0-t));
            (q,2.0*(q.w*dq.truncate()-dq.w*q.truncate()+q.truncate().cross(dq.truncate())))
        }
        fn base(self,t:f32,f:f32)->(Vec3,Vec3) {
            let (q,w)=self.frame(t);let (r,dr)=self.radius(t);
            let (s,c)=(f*TAU).sin_cos();
            let radial=rotate(q,Vec3::new(c,s,0.0));
            let angular=rotate(q,Vec3::new(-s,c,0.0));
            let dt=self.velocity(t)+dr*radial+r*w.cross(radial);
            let n=angular.cross(dt);
            let n=if n.length_squared()>1e-14{n.normalize()}else{radial};
            (self.center(t)+r*radial,unoct(oct(n)))
        }
    }
    struct Distance {value:f32,normal:Vec3,t:f32,cap:bool}
    // Bracket the local ring plane from the authored attachment seed.
    // Illinois interpolation halves the retained endpoint weight on stalls.
    fn fork_parameter(seed: f32, span: f32, plane: impl Fn(f32) -> f32) -> f32 {
        let tolerance = 1e-6 * span.max(1e-4);
        let mut a = seed;
        let mut fa = plane(a);
        if fa.abs() <= tolerance { return a; }
        let mut b = if fa > 0.0 { 1.0 } else { 0.0 };
        let mut fb = plane(b);
        if (fa > 0.0) == (fb > 0.0) || fb.abs() <= tolerance { return b; }
        for _ in 0..12 {
            let t = a + (b-a) * (fa / (fa-fb));
            let h = plane(t);
            if h.abs() <= tolerance || (b-a).abs() <= 1e-6 { return t; }
            if (h > 0.0) != (fb > 0.0) { a = b; fa = fb; } else { fa *= 0.5; }
            b = t;
            fb = h;
        }
        a + (b-a) * (fa / (fa-fb))
    }
    fn distance(c:Tube,p:Vec3,seed:f32)->Distance {
        let chord=c.b-c.a;
        let guess=((p-c.a).dot(chord)/chord.length_squared().max(1e-12)).clamp(0.0,1.0);
        let t = fork_parameter(seed + (guess - seed) * 0.75, c.span, |t| {
            let q = c.q0 + (c.q1 - c.q0) * smooth(t);
            // Numerator of the rotated Z axis. Its positive denominator
            // has no effect on the roots of the ring-plane equation.
            let axis = Vec3::new(2.0 * (q.x*q.z + q.w*q.y), 2.0 * (q.y*q.z - q.w*q.x),
                                 q.dot(q) - 2.0 * (q.x*q.x + q.y*q.y));
            (p - c.center(t)).dot(axis)
        });
        let (q,w)=c.frame(t);let axis=rotate(q,Vec3::Z);
        let delta=p-c.center(t);let h=delta.dot(axis);
        let radial=delta-axis*h;let l=radial.length();let (r,dr)=c.radius(t);
        let mut n=if l>1e-7{radial/l}else{rotate(q,Vec3::X)};
        let dt=c.velocity(t)+dr*n+r*w.cross(n);
        let sn=axis.cross(n).cross(dt);
        if sn.length_squared()>1e-12{n=sn.normalize();}
        let side=l-r;
        if t<0.00001 && -h>side {return Distance{value:-h,normal:-axis,t,cap:true};}
        if t>0.99999 && h>side {return Distance{value:h,normal:axis,t,cap:true};}
        Distance{value:side,normal:n,t,cap:false}
    }
    struct Link {other:Tube,seed:f32,child:bool,k:f32,center:Vec3,reach:f32,lo:Vec3,hi:Vec3}
    #[derive(Clone,Copy)]
    struct Eval {delta:Vec3,normal:Vec3,base_normal:Vec3,valid:bool}
    fn evaluate(own:Tube,links:&[Link],t:f32,f:f32)->Eval {
        let (p,base_normal)=own.base(t,f);
        let mut n=base_normal;let mut x=p;
        for link in links {
            if x.distance_squared(link.center)>link.reach*link.reach ||
                x.cmplt(link.lo).any() || x.cmpgt(link.hi).any() {continue;}
            let hit=distance(link.other,x,link.seed);
            let (ct,span)=if link.child {(t,own.span)}else{(hit.t,link.other.span)};
            let k=link.k*smooth(ct*span/(2.0*link.k))*smooth((1.0-ct)*span/(2.0*link.k));
            if hit.value< -(k*0.12).max(0.000001) {
                return Eval{delta:Vec3::ZERO,normal:n,base_normal,valid:false};
            }
            if hit.cap||k<1e-7||hit.value>=k {continue;}
            let h = (0.5 + 0.5 * hit.value / k).clamp(0.0, 1.0);
            let grad = hit.normal.lerp(n, h);
            if grad.length_squared() < 0.04 { continue; }
            // Along the bisector both plane distances grow equally. The
            // blend weight is constant, so a single displacement zeros it.
            let bisector = n + hit.normal;
            let rise = k * (1.0-h) * (1.0-h);
            let norm2 = bisector.length_squared().max(1e-12);
            x += bisector * (2.0 * rise / norm2).min(k / norm2.sqrt());
            n = grad.normalize();
        }
        let mut delta=x-p;let l=delta.length();
        if l>own.margin{delta*=own.margin/l;}
        Eval{delta,normal:n,base_normal,valid:true}
    }
    fn encode(e:Eval,margin:f32)->[u32;2] {
        let q=|x:f32| ((x/margin).clamp(-1.0,1.0)*32767.0).round() as i16 as u16 as u32;
        [q(e.delta.x)|(q(e.delta.y)<<16),q(e.delta.z)|(oct(e.normal)<<16)]
    }
    fn decode(w:[u32;2],margin:f32)->(Vec3,Vec3) {
        let q=|x:u32| (x as u16 as i16 as f32/32767.0).max(-1.0)*margin;
        (Vec3::new(q(w[0]),q(w[0]>>16),q(w[1])),unoct(w[1]>>16))
    }
    fn interp(a:[(Vec3,Vec3);4],u:f32,v:f32)->(Vec3,Vec3) {
        let d=a[0].0.lerp(a[1].0,u).lerp(a[2].0.lerp(a[3].0,u),v);
        let n=a[0].1.lerp(a[1].1,u).lerp(a[2].1.lerp(a[3].1,u),v).normalize_or_zero();
        (d,n)
    }
    // A cell is accepted only if all 49 validation samples are exposed
    // and satisfy the error thresholds after coefficient quantization.
    // Trim contours remain evaluated by the reference solver.
    enum Cell {Unfit,Identity,Fit([u32;8])}
    fn fit(own:Tube,links:&[Link],a:usize,b:usize)->Cell {
        let eval=|u:f32,v:f32|evaluate(own,links,(a as f32+u)/AXIAL as f32,(b as f32+v)/ANGULAR as f32);
        let corners=[eval(0.0,0.0),eval(1.0,0.0),eval(0.0,1.0),eval(1.0,1.0)];
        if corners.iter().any(|e|!e.valid||!e.delta.is_finite()||!e.normal.is_finite()){return Cell::Unfit;}
        let packed=corners.map(|e|encode(e,own.margin));
        let coeff=packed.map(|w|decode(w,own.margin));
        let tolerance=(own.r0.max(own.r1)*0.001).max(1e-6);
        let mut identity=true;let mut accurate=true;
        for y in 0..=6 {for x in 0..=6 {
            let u=x as f32/6.0;let v=y as f32/6.0;let e=eval(u,v);
            if !e.valid||!e.normal.is_finite()||!e.delta.is_finite(){return Cell::Unfit;}
            identity &= e.delta.length_squared()<=1e-16 && e.normal.dot(e.base_normal)>0.999999;
            let (d,n)=interp(coeff,u,v);
            accurate &= d.distance(e.delta)<=tolerance && n.dot(e.normal)>=0.999;
        }}
        if identity{return Cell::Identity;}
        if !accurate{return Cell::Unfit;}
        Cell::Fit(std::array::from_fn(|i|packed[i/2][i%2]))
    }
    // Change Hermite basis to power basis; fourth lane stores radius.
    pub(super) fn build_polynomials(words:&mut Vec<u32>,domains:usize) {
        let start=words.len();
        let mut data=Vec::with_capacity(domains*12);
        for i in 0..domains {
            let at=PALETTE+i*WORDS;
            if words[at+12]!=4 {continue;}
            // Cylinder lighting is derived from the normal. Its descriptor slot
            // can address the dense power table without extending the header.
            words[at+20]=(start+data.len()) as u32;
            let c=Tube::read(words,at);
            let da=c.slope[0]*c.span;let db=c.slope[1]*c.span;
            let r2=3.0*(c.r1-c.r0)-2.0*da-db;
            let r3=2.0*(c.r0-c.r1)+da+db;
            for x in [c.c1.extend(da),c.c2.extend(r2),c.c3.extend(r3)]{
                data.extend(x.to_array().map(f32::to_bits));
            }
        }
        eprintln!("Igor DNA power basis: {} bytes",data.len()*4);
        words.extend(data);
    }
    // Exact rational form of the normalized quaternion interpolation.
    // If q(s)=q0+d*s, then R(q/|q|)e=N_e(s)/D(s), D=dot(q,q).
    // Both N and D are quadratic in s=smooth(t). No sampled points.
    // The X padding holds D. The Y padding holds the constant numerator
    // of angular velocity, which evaluates to omega * D / ds_dt.
    pub(super) fn build_surface_basis(words:&mut Vec<u32>,domains:usize) {
        let start=words.len();
        let mut data=Vec::with_capacity(domains*24);
        let mut accepted=0usize;
        let mut rejected=0usize;
        for i in 0..domains {
            let at=PALETTE+i*WORDS;
            if words[at+12]!=4 {continue;}
            let c=Tube::read(words,at);
            let q=c.q0;let d=c.q1-q;
            let a=q.truncate();let b=d.truncate();
            let den=[q.dot(q),2.0*q.dot(d),d.dot(d)];
            let omega_numerator = 2.0 * (q.w * b - d.w * a + a.cross(b));
            let coefficients=|e:Vec3| {
                let x=a.cross(e);let y=b.cross(e);
                [den[0]*e+2.0*(q.w*x+a.cross(x)),
                 den[1]*e+2.0*(q.w*y+d.w*x+a.cross(y)+b.cross(x)),
                 den[2]*e+2.0*(d.w*y+b.cross(y))]
            };
            let x=coefficients(Vec3::X);let y=coefficients(Vec3::Y);
            // Check the algebra and f32 conditioning against the original
            // reference, including its angular differential.
            let mut ok=true;
            for k in 0..=16 {
                let t=k as f32/16.0;let s=smooth(t);let ds=6.0*t*(1.0-t);
                let h=(den[2]*s+den[1])*s+den[0];
                if !h.is_finite()||h<0.24 {ok=false;break;}
                let dh=2.0*den[2]*s+den[1];
                let eval=|v:[Vec3;3]|{
                    let value=((v[2]*s+v[1])*s+v[0])/h;
                    let derivative=((2.0*v[2]*s+v[1])-value*dh)*(ds/h);
                    (value,derivative)
                };
                let (ex,dx)=eval(x);let (ey,dy)=eval(y);
                let (reference,omega)=c.frame(t);
                let baked_omega = omega_numerator * (ds / h);
                let rx=rotate(reference,Vec3::X);let ry=rotate(reference,Vec3::Y);
                if !ex.is_finite()||!ey.is_finite()||!dx.is_finite()||!dy.is_finite()
                    || !baked_omega.is_finite() || baked_omega.distance(omega) > 0.0001
                    ||ex.distance(rx)>0.00002||ey.distance(ry)>0.00002
                    ||dx.distance(omega.cross(rx))>0.0001||dy.distance(omega.cross(ry))>0.0001 {
                    ok=false;break;
                }
            }
            if !ok{rejected+=1;continue;}
            words[at+23]=(start+data.len()) as u32;
            for k in 0..3{data.extend(x[k].extend(den[k]).to_array().map(f32::to_bits));}
            for k in 0..3{data.extend(y[k].extend(omega_numerator[k]).to_array().map(f32::to_bits));}
            accepted+=1;
        }
        eprintln!("Igor DNA surface basis: {accepted} exact rational spans, {rejected} reference fallbacks, {} bytes",data.len()*4);
        words.extend(data);
    }

    // Model-space axial and angular lengths for the existing LOD estimator.
    pub(super) fn build_length_bounds(words: &mut Vec<u32>, domains: usize) {
        words[250] = words.len() as u32;
        for i in 0..domains {
            let at = PALETTE + i * WORDS;
            let a = vec3(words, at);
            let b = vec3(words, at + 4);
            let r0 = f32::from_bits(words[at + 3]);
            let r1 = f32::from_bits(words[at + 7]);
            let turn = |q0: Vec4, q1: Vec4| {
                let cosine = q0.dot(q1).clamp(-1.0, 1.0);
                2.0 * (1.0 - cosine * cosine).max(0.0).sqrt()
            };
            let (axial, angular_radius) = match words[at + 12] {
                1 => (r0, r0),
                2 => (r1, r1),
                3 => (std::f32::consts::PI * r0, r0),
                4 => {
                    let c = Tube::read(words, at);
                    let db = rotate(c.q1, Vec3::Z) * c.span;
                    let center_speed = c.c1.length().max(db.length())
                        .max((3.0 * (b - a) - c.c1 - db).length());
                    let da = c.slope[0] * c.span;
                    let db = c.slope[1] * c.span;
                    let r = r0.max(r1);
                    let radius_speed = da.abs().max(db.abs())
                        .max((3.0 * (r1 - r0) - da - db).abs());
                    (center_speed + (radius_speed + 3.0 * r * turn(c.q0, c.q1)), r)
                }
                _ => (
                    a.distance(b) + (r1 - r0).abs()
                        + r0.min(r1) * turn(frame(words, at + 8), frame(words, at + 10)),
                    r0.max(r1),
                ),
            };
            words.extend([axial.to_bits(), (TAU * angular_radius).to_bits()]);
        }
    }
    pub(super) fn build(words:&mut Vec<u32>,domains:usize) {
        let table_words=domains*3;
        if table_words>=LIMIT_WORDS{return;}
        let links_base=words[254] as usize;
        let mut table=vec![0u32;table_words];let mut payload=Vec::<u32>::new();
        let mut fit_count=0;let mut identity_count=0;let mut unfit=0;
        for i in 0..domains {
            let d=PALETTE+i*WORDS;
            if words[d+12]!=4{continue;}
            let own=Tube::read(words,d);
            if own.margin<=1e-7{continue;}
            let row=links_base+2*i;
            let first=words[row] as usize;let count=words[row+1] as usize;
            if count==0{continue;}
            let links:Vec<_>=(0..count).map(|j|{
                let a=first+14*j;
                Link{other:Tube::read(words,words[a] as usize),
                     seed:f32::from_bits(words[a+1]),child:words[a+2]==1,
                     k:f32::from_bits(words[a+3]),center:vec3(words,a+4),
                     reach:f32::from_bits(words[a+7]),lo:vec3(words,a+8),hi:vec3(words,a+11)}
            }).collect();
            table[3*i]=payload.len() as u32;
            for b in 0..ANGULAR {for a in 0..AXIAL {
                let bit=1u32<<(b*AXIAL+a);
                match fit(own,&links,a,b) {
                    Cell::Identity=>{table[3*i+2]|=bit;identity_count+=1;}
                    Cell::Fit(data) if table_words+payload.len()+8<=LIMIT_WORDS=>{
                        table[3*i+1]|=bit;payload.extend(data);fit_count+=1;
                    }
                    _=>{unfit+=1;}
                }
            }}
        }
        if fit_count+identity_count==0{return;}
        let start=words.len();let data_base=start+table_words;
        for i in 0..domains {table[3*i]+=data_base as u32;}
        words[253]=start as u32;
        let extra_bytes=(table_words+payload.len())*4;
        words.extend(table);words.extend(payload);
        eprintln!("Igor baked DNA forks: {} polynomial cells, {} identity cells, {} reference cells, {} bytes",
                  fit_count,identity_count,unfit,extra_bytes);
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn fork_plane_parameter_handles_caps_and_curvature() {
            for seed in [0.0, 0.3, 0.9, 1.0] {
                assert_eq!(fork_parameter(seed, 1.0, |t| -0.3-t), 0.0);
                assert_eq!(fork_parameter(seed, 1.0, |t| 1.3-t), 1.0);
                for root in [0.001, 0.4, 0.999] {
                    let t = fork_parameter(seed, 1.0, |t| (root-t)*(1.0+t*t));
                    assert!((t-root).abs() <= 2e-6);
                }
            }
        }
        #[test]
        fn fork_displacement_reaches_the_blended_tangent_planes() {
            let own = Tube { a:Vec3::ZERO, b:Vec3::Z, r0:1.0, r1:1.0, q0:Vec4::W, q1:Vec4::W,
                slope:[0.0;2], span:1.0, margin:0.1, c1:Vec3::Z, c2:Vec3::ZERO, c3:Vec3::ZERO };
            let offset = Vec3::new(1.0, 1.0, 0.0);
            let other = Tube { a:offset, b:offset+Vec3::Z, ..own };
            let k = own.margin;
            let link = Link { other, seed:0.0, child:true, k, center:offset, reach:3.0,
                lo:Vec3::splat(-3.0), hi:Vec3::splat(3.0) };
            let (p, normal) = own.base(0.5, 0.0);
            let hit = distance(other, p, link.seed);
            let result = evaluate(own, &[link], 0.5, 0.0);
            let a = result.delta.dot(normal);
            let b = hit.value + result.delta.dot(hit.normal);
            let h = (0.5 + 0.5*(b-a)/k).clamp(0.0, 1.0);
            assert!(result.valid && result.delta.length() <= k);
            assert!((b + (a-b)*h - k*h*(1.0-h)).abs() < 1e-6);
            assert!(result.normal.dot(hit.normal.lerp(normal,h).normalize()) > 0.99999);
        }
        #[test]
        fn packed_coefficients_roundtrip() {
            let n=Vec3::new(0.4,-0.5,0.7).normalize();
            let e=Eval{delta:Vec3::new(-0.12,0.03,0.18),normal:n,base_normal:n,valid:true};
            let (d,q)=decode(encode(e,0.2),0.2);
            assert!(d.distance(e.delta)<0.00002);
            assert!(q.dot(n)>0.999);
        }
        #[test]
        fn identity_without_links() {
            let c=Tube{a:Vec3::ZERO,b:Vec3::Z,r0:1.0,r1:0.5,q0:Vec4::W,q1:Vec4::W,
                slope:[-0.5,-0.5],span:1.0,margin:0.1,c1:Vec3::Z,c2:Vec3::ZERO,c3:Vec3::ZERO};
            assert!(matches!(fit(c,&[],0,0),Cell::Identity));
        }
    }
}
