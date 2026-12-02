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

// One compatibility binding, one record per analytic domain. No virtual
// sampling ranges or density-dependent pages and no stored sample positions.
fn native_source(domains: Vec<Domain>, recipes: Vec<u32>, area: f64) -> Source {
    let count = domains.len();
    let mut page = Page::empty(0);
    page.points.push(0); // dummy binding, never read by native sampling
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
    fn native_domain_table_has_no_sample_ranges_or_lod_copies() {
        let d = Domain { offset: 256, area: 1.0, lo: Vec3::ZERO, hi: Vec3::ONE };
        let source = native_source(vec![d], vec![0; 280], 1.0);
        let mut uploads = 0;
        let (_, counts) = source.upload(|level, words, bounds, _| {
            uploads += 1;
            assert_eq!(level, 0);
            assert_eq!(words, &[0]);
            assert_eq!(bounds.len(), 1);
            assert_eq!(bounds[0].start, 256);
            assert_eq!(bounds[0].count, 1);
            Ok(())
        }).unwrap();
        assert_eq!(uploads, 1);
        assert_eq!(counts, vec![1]);
    }
}
