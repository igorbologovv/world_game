use crate::{failure, Result, ROOT};
use igor_renderer::glam::{Mat3, Quat, Vec3};
use std::path::Path;

use igor_renderer::PointCylinder as Cylinder;

struct Segment {
    start: Vec3,
    end: Vec3,
    radius: [f32; 2],
    parent: u32,
    material: u32,
}

pub(crate) struct Asset {
    pub cylinders: Vec<Cylinder>,
    pub low: Vec3,
    pub high: Vec3,
    pub file_bytes: u64,
    pub material: u32,
}

fn records<'a>(data: &'a [u8], signature: &[u8; 4], stride: usize) -> Result<&'a [u8]> {
    if data.len() < 12 || &data[..4] != signature {
        return Err(failure("wrong parametric binary signature"));
    }
    let version = u16::from_le_bytes(data[4..6].try_into()?);
    let actual_stride = u16::from_le_bytes(data[6..8].try_into()?) as usize;
    let count = u32::from_le_bytes(data[8..12].try_into()?) as usize;
    if version != 1
        || actual_stride != stride
        || count == 0
        || count.checked_mul(stride) != Some(data.len() - 12)
    {
        return Err(failure("invalid parametric binary version, stride or size"));
    }
    Ok(&data[12..])
}

fn integer(record: &[u8], component: usize) -> u32 {
    u32::from_le_bytes(record[component * 4..component * 4 + 4].try_into().unwrap())
}

fn float(record: &[u8], component: usize) -> f32 {
    f32::from_bits(integer(record, component))
}

fn transport(e: Vec3, n0: Vec3, n1: Vec3) -> Vec3 {
    let v = n0.cross(n1);
    let cosine = n0.dot(n1);
    let e = if cosine > -1.0 + 1e-6 {
        e + v.cross(e) + v.cross(v.cross(e)) / (1.0 + cosine)
    } else {
        e
    };
    (e - e.dot(n1) * n1).normalize()
}

fn packed_frame(e: Vec3, n: Vec3) -> [u32; 2] {
    let quat = Quat::from_mat3(&Mat3::from_cols(e, n.cross(e), n)).normalize();
    let [x, y, z, w] = quat
        .to_array()
        .map(|x| (x * 32767.0).round() as i16 as u16 as u32);
    [x | y << 16, z | w << 16]
}

fn unpack_frame(x:u32,y:u32)->Quat {
    let unpack=|w:u32| [(w as u16 as i16) as f32/32767.0,((w>>16) as u16 as i16) as f32/32767.0];
    let [a,b]=unpack(x);let [c,d]=unpack(y);
    Quat::from_xyzw(a,b,c,d).normalize()
}

// Match the shader's interpolated center and frame, including the shortened
// tangent of an upstream fork arm.
fn attachment(c:&Cylinder,t:f32)->(Vec3,Quat) {
    let a=Vec3::from_slice(&c.start);let b=Vec3::from_slice(&c.end);
    let q0=unpack_frame(c.frames[0],c.frames[1]);
    let mut q1=unpack_frame(c.frames[2],c.frames[3]);
    if q0.dot(q1)<0.0 {q1=-q1;}
    let l=a.distance(b);let s=t*t;let z=s*t;
    let da=q0*Vec3::Z*(l*c.curve[2]);let db=q1*Vec3::Z*l;
    let center=a*(2.0*z-3.0*s+1.0)+da*(z-2.0*s+t)+b*(-2.0*z+3.0*s)+db*(z-s);
    let q=(q0+(q1-q0)*(s*(3.0-2.0*t))).normalize();
    (center,q)
}

// Shape-preserving radius derivative, shared by adjacent spline spans.
fn radius_slope(a: f32, b: f32, la: f32, lb: f32) -> f32 {
    if a * b <= 0.0 { return 0.0; }
    let w1 = 2.0 * lb + la;
    let w2 = lb + 2.0 * la;
    ((w1 + w2) / (w1 / a + w2 / b))
        .clamp(-3.0 * a.abs().min(b.abs()), 3.0 * a.abs().min(b.abs()))
}

fn hermite_radius(r: [f32;2], slope: [f32;2], length: f32, t: f32) -> f32 {
    let s=t*t;
    let z=s*t;
    ((2.0*z-3.0*s+1.0)*r[0] + (z-2.0*s+t)*slope[0]*length
        + (-2.0*z+3.0*s)*r[1] + (z-s)*slope[1]*length)
        .clamp(r[0].min(r[1]),r[0].max(r[1]))
}

// Resolve whole continuation chains before their side branches. The graph
// stays identical to the authored asset, including its original UV seams.
fn taper_branches(segments: &mut [Segment], next: &[Option<usize>],
                  lengths: &[f32]) -> Vec<[f32;2]> {
    let mut slopes=vec![[0.0;2];segments.len()];
    let mut done=vec![false;segments.len()];
    for root in 0..segments.len() {
        if done[root] { continue; }
        let parent=segments[root].parent;
        let authored=segments[root].radius[0];
        let base=if parent==ROOT { authored } else {
            let p=parent as usize;
            debug_assert!(done[p]);
            let axis=segments[p].end-segments[p].start;
            let t=((segments[root].start-segments[p].start).dot(axis)/axis.length_squared()).clamp(0.0,1.0);
            hermite_radius(segments[p].radius,slopes[p],lengths[p],t)
        };
        // If an authored side branch is too thick, shrink its original
        // profile proportionally. Never grow the radius beyond its base.
        let scale=if authored>0.0 { (base/authored).min(1.0) } else {1.0};
        let mut chain=Vec::new();
        let mut previous=base;
        let mut i=root;
        loop {
            let tip=(segments[i].radius[1]*scale).min(previous);
            segments[i].radius=[previous,tip];
            done[i]=true;
            chain.push(i);
            previous=tip;
            match next[i] { Some(j)=>i=j, None=>break }
        }
        for &j in &chain {
            let d=(segments[j].radius[1]-segments[j].radius[0])/lengths[j];
            slopes[j]=[d,d];
        }
        for pair in chain.windows(2) {
            let a=pair[0];let b=pair[1];
            let m=radius_slope(slopes[a][0],slopes[b][1],lengths[a],lengths[b]);
            slopes[a][1]=m;slopes[b][0]=m;
        }
    }
    slopes
}

impl Asset {
    pub fn load(directory: &Path) -> Result<Self> {
        let native=std::env::var("IGOR_DNA_NATIVE").as_deref()==Ok("1");
        // Inverse projection must never silently replace the smooth tree.
        // Straight geometry is available only as an explicit experiment.
        let straight=native && std::env::var("IGOR_DNA_STRAIGHT").as_deref()==Ok("1");
        let smooth = !straight && std::env::var("IGOR_DNA_SMOOTH_TUBES")
            .map_or(native, |v| v!="0");
        let forks=smooth && native && std::env::var("IGOR_DNA_FORKS").as_deref()!=Ok("0");
        let mut asset=Self::load_impl(directory, smooth, forks)?;
        if straight { asset.straighten(); }
        Ok(asset)
    }

    // Identical straight-frustum geometry for the forward and inverse
    // experiments. The legacy mitered endpoint rings are not right cones.
    fn straighten(&mut self) {
        for c in &mut self.cylinders {
            if c.options[2]!=0 {continue;}
            let a=Vec3::from_slice(&c.start);let b=Vec3::from_slice(&c.end);
            let n=(b-a).normalize();
            let original=unpack_frame(c.frames[0],c.frames[1])*Vec3::X;
            let mut e=original-n*original.dot(n);
            if e.length_squared()<1e-8 {
                e=n.cross(if n.x.abs()<0.8 {Vec3::X} else {Vec3::Y});
            }
            let [x,y]=packed_frame(e.normalize(),n);
            c.frames=[x,y,x,y];
            self.low=self.low.min(a-Vec3::splat(c.start[3])).min(b-Vec3::splat(c.end[3]));
            self.high=self.high.max(a+Vec3::splat(c.start[3])).max(b+Vec3::splat(c.end[3]));
        }
    }

    fn load_impl(directory: &Path, smooth: bool, forks: bool) -> Result<Self> {
        let data = std::fs::read(directory.join("tree.bin"))?;
        let uv_data = std::fs::read(directory.join("tree.uv.bin"))?;
        let segment_data = records(&data, b"PTRE", 40)?;
        let uv_records = records(&uv_data, b"PTUV", 20)?;
        if segment_data.len() / 40 != uv_records.len() / 20 {
            return Err(failure("geometry and UV counts differ"));
        }
        let mut segments = Vec::new();
        let mut low = Vec3::splat(f32::INFINITY);
        let mut high = Vec3::splat(f32::NEG_INFINITY);
        for (i, s) in segment_data.chunks_exact(40).enumerate() {
            let start = Vec3::from_array(std::array::from_fn(|j| float(s, j)));
            let end = Vec3::from_array(std::array::from_fn(|j| float(s, j + 3)));
            let radius = [float(s, 6), float(s, 7)];
            let parent = integer(s, 8);
            if !start.is_finite()
                || !end.is_finite()
                || (end - start).length_squared() <= 1e-12
                || radius.iter().any(|r| !r.is_finite() || *r < 0.0)
                || (parent != ROOT && parent as usize >= i)
            {
                return Err(failure(format!("invalid segment {i}")));
            }
            segments.push(Segment {
                start,
                end,
                radius,
                parent,
                material: integer(s, 9),
            });
        }

        let material = segments[0].material;
        if segments.iter().any(|s| s.material != material) {
            return Err(failure("the demo expects a single wood material"));
        }
        let axes: Vec<_> = segments
            .iter()
            .map(|s| (s.end - s.start).normalize())
            .collect();
        let mut next = vec![None; segments.len()];
        for (i, segment) in segments.iter().enumerate() {
            if segment.parent == ROOT {
                continue;
            }
            let p = segment.parent as usize;
            let a = axes[p].dot(axes[i]);
            if segments[p].end == segment.start
                && segments[p].radius[1] == segment.radius[0]
                && a > -0.95
                && next[p].is_none_or(|old: usize| a > axes[p].dot(axes[old]))
            {
                next[p] = Some(i);
            }
        }
        let mut normals: Vec<_> = axes.iter().map(|axis| [*axis; 2]).collect();
        for (i, child) in next.iter().enumerate() {
            if let Some(j) = child {
                let bisector = (axes[i] + axes[*j]).normalize();
                normals[i][1] = bisector;
                normals[*j][0] = bisector;
            }
        }

        let lengths: Vec<_> = segments.iter().map(|s| s.start.distance(s.end)).collect();
        let slopes = if smooth {
            taper_branches(&mut segments,&next,&lengths)
        } else {
            vec![[0.0;2];segments.len()]
        };

        let mut cylinders: Vec<Cylinder> = Vec::new();
        let mut ends = Vec::new();
        let mut overlap_balls = Vec::new();
        for (i, (s, uv)) in segments.iter().zip(uv_records.chunks_exact(20)).enumerate() {
            let [n0, n1] = normals[i];
            for (p, r, n) in [(s.start, s.radius[0], n0), (s.end, s.radius[1], n1)] {
                let extent = (Vec3::ONE - n * n).max(Vec3::ZERO).powf(0.5) * r;
                low = low.min(p - extent);
                high = high.max(p + extent);
            }
            let continuation = s.parent != ROOT && next[s.parent as usize] == Some(i);
            let e0 = if s.parent == ROOT {
                let axis = [Vec3::X, Vec3::Y, Vec3::Z]
                    .into_iter()
                    .min_by(|a, b| a.dot(n0).abs().total_cmp(&b.dot(n0).abs()))
                    .unwrap();
                n0.cross(axis).normalize()
            } else if continuation {
                ends[s.parent as usize]
            } else {
                transport(ends[s.parent as usize], normals[s.parent as usize][1], n0)
            };
            let e1 = transport(e0, n0, n1);
            let [mut x, mut y] = packed_frame(e0, n0);
            let [z, w] = packed_frame(e1, n1);
            let axial_uv: [f32; 4] = std::array::from_fn(|j| float(uv, j));
            let repeats = integer(uv, 4);
            if axial_uv.iter().any(|v| !v.is_finite()) || (repeats as i32).unsigned_abs() > 64 {
                return Err(failure(format!("invalid UV record {i}")));
            }
            let mut curve = [slopes[i][0], slopes[i][1], 1.0, 0.0];
            let mut start=s.start;
            let mut start_normal=n0;
            let mut fork_parent=u32::MAX;
            let mut fork_t=0.0;
            let mut radii=s.radius;
            if forks && s.parent!=ROOT && !continuation {
                let p=s.parent as usize;
                let axis=segments[p].end-segments[p].start;
                let t=((s.start-segments[p].start).dot(axis)/axis.length_squared()).clamp(0.0,1.0);
                let (center,frame)=attachment(&cylinders[p],t);
                let span=center.distance(s.end);
                if span>1e-5 && span>lengths[i]*0.1 {
                    let forward=frame*Vec3::Z;
                    // Downward roots inherit the same ring plane but take
                    // the opposite tangent, avoiding a forced U-turn.
                    start_normal=if forward.dot(s.end-center)>=0.0 {forward} else {-forward};
                    [x,y]=packed_frame(frame*Vec3::X,start_normal);
                    start=center;
                    curve[2]=0.35;
                    // Radius at the exact same parameter of the modified parent.
                    let parent=&cylinders[p];
                    radii[0]=hermite_radius([parent.start[3],parent.end[3]],
                        [parent.curve[0],parent.curve[1]],
                        Vec3::from_slice(&parent.start).distance(Vec3::from_slice(&parent.end)),t);
                    // The preceding taper pass uses the same parameter and
                    // radius profile; do not change the shared terminal knot.
                    if radii[0]+1e-6<radii[1] {
                        start=s.start;start_normal=n0;[x,y]=packed_frame(e0,n0);
                        radii=s.radius;curve[2]=1.0;
                    } else {
                        radii[0]=radii[0].max(radii[1]);
                        // Keep the new first span monotone while retaining
                        // the shared derivative at its far end where possible.
                        let sec=(radii[1]-radii[0])/span;
                        curve[0]=curve[0].clamp(3.0*sec,0.0);
                        curve[1]=curve[1].clamp(3.0*sec,0.0);
                        fork_parent=p as u32;fork_t=t;
                        let k=0.18*radii[0];
                        curve[3]=k;
                        cylinders[p].curve[3]=cylinders[p].curve[3].max(k);
                    }
                }
            }
            // Only a genuinely exposed root or a terminal tip gets a disk.
            // Side attachments are open and start at the local parent radius.
            let start_cap = if smooth { s.parent == ROOT } else { !continuation };
            let caps = u32::from(start_cap && s.radius[0] > 0.0)
                | (u32::from(next[i].is_none() && s.radius[1] > 0.0) << 1);
            if smooth {
                // Bezier control hull of the centerline, expanded by the
                // largest ring. Used also by the demo's shared tree bounds.
                let l=start.distance(s.end);
                let a = start + start_normal * (l*curve[2]/3.0);
                let b = s.end - n1 * (l/3.0);
                let r = radii[0].max(radii[1])+curve[3];
                low=low.min(start.min(s.end).min(a).min(b)-Vec3::splat(r));
                high=high.max(start.max(s.end).max(a).max(b)+Vec3::splat(r));
            }
            cylinders.push(Cylinder {
                start: start.extend(radii[0]).to_array(),
                end: s.end.extend(radii[1]).to_array(),
                frames: [x, y, z, w],
                uv: axial_uv,
                options: [repeats, caps, if smooth {2} else {0}, s.material],
                curve,
                fork_parent,
                fork_t,
            });
            ends.push(e1);

            if !forks && s.parent != ROOT && !continuation {
                let p = s.parent as usize;
                let parent = &segments[p];
                let parent_continuation =
                    parent.parent != ROOT && next[parent.parent as usize] == Some(p);
                let radius = if next[p].is_none() && s.start == parent.end {
                    parent.radius[1]
                } else if !parent_continuation && s.start == parent.start {
                    parent.radius[0]
                } else {
                    0.0
                };
                let radius = radius.min(s.radius[0]).min(s.start.distance(s.end) * 0.5);
                if radius > 0.0 {
                    low = low.min(s.start - radius);
                    high = high.max(s.start + radius);
                    overlap_balls.push(Cylinder {
                        start: s.start.extend(radius).to_array(),
                        end: s.start.extend(radius).to_array(),
                        frames: [x, y, x, y],
                        uv: [
                            axial_uv[0],
                            axial_uv[0],
                            axial_uv[2] - radius / 3.0,
                            axial_uv[2] + radius / 3.0,
                        ],
                        options: [repeats, 0, 1, s.material],
                        curve: [0.0,0.0,1.0,0.0],
                        fork_parent:u32::MAX,
                        fork_t:0.0,
                    });
                }
            }
        }

        // Prefix LODs keep broad, long surfaces first. Include the root in every prefix.
        let mut ranks: Vec<_> = (0..segments.len()).collect();
        let score = |i: usize| {
            let s = &segments[i];
            if s.parent == ROOT {
                f32::INFINITY
            } else {
                s.start.distance(s.end) * (s.radius[0] + s.radius[1])
            }
        };
        ranks.sort_by(|&a, &b| score(b).total_cmp(&score(a)));
        // Fork references are authored segment indices. Keep that ordering
        // in native mode, where prefix LODs are not used.
        let mut ranked:Vec<_> = if forks {cylinders} else {
            ranks.into_iter().map(|i|cylinders[i]).collect()
        };
        if forks {
            // Include late-added parent blend margins in asset bounds.
            for c in &ranked {
                let a=Vec3::from_slice(&c.start);let b=Vec3::from_slice(&c.end);
                let l=a.distance(b);let r=c.start[3].max(c.end[3])+c.curve[3];
                let p=a+unpack_frame(c.frames[0],c.frames[1])*Vec3::Z*(l*c.curve[2]/3.0);
                let q=b-unpack_frame(c.frames[2],c.frames[3])*Vec3::Z*(l/3.0);
                low=low.min(a.min(b).min(p).min(q)-Vec3::splat(r));
                high=high.max(a.max(b).max(p).max(q)+Vec3::splat(r));
            }
        }
        ranked.extend(overlap_balls);
        Ok(Self {
            cylinders: ranked,
            low,
            high,
            file_bytes: (data.len() + uv_data.len()) as u64,
            material,
        })
    }

    pub fn area(&self) -> f32 {
        use std::f32::consts::PI;
        self.cylinders
            .iter()
            .map(|s| {
                let r0 = s.start[3];
                let r1 = s.end[3];
                if s.options[2] == 1 {
                    return 4.0 * PI * r0 * r0;
                }
                let length = Vec3::from_slice(&s.start).distance_squared(Vec3::from_slice(&s.end));
                let lateral = PI * (r0 + r1) * (length + (r1 - r0).powi(2)).sqrt();
                lateral
                    + PI * (r0 * r0 * f32::from(s.options[1] & 1 != 0)
                        + r1 * r1 * f32::from(s.options[1] & 2 != 0))
            })
            .sum()
    }

    pub fn segment_count(&self) -> u32 {
        self.cylinders.iter().filter(|s| s.options[2] != 1).count() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_baked_oak_and_prepares_its_joint() {
        let asset = Asset::load_impl(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/parametric-trees/hero-oak"), false, false,
        )
        .unwrap();
        assert_eq!(asset.file_bytes, 79_584);
        assert_eq!(asset.segment_count(), 1326);
        assert_eq!(asset.cylinders.len(), 1327);
        assert!(asset.area() > 0.0);
    }

    #[test]
    fn smooth_oak_has_no_side_root_caps_and_finite_curves() {
        let asset = Asset::load_impl(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/parametric-trees/hero-oak"), true, false,
        ).unwrap();
        let tubes: Vec<_> = asset.cylinders.iter().filter(|s|s.options[2]==2).collect();
        assert_eq!(tubes.len(),1326);
        assert_eq!(tubes.iter().filter(|s|s.options[1]&1!=0).count(),1);
        assert!(tubes.iter().all(|s|s.curve.iter().all(|x|x.is_finite())));
        assert!(tubes.iter().all(|s|s.start[3]>=s.end[3] && s.curve[2]==1.0 && s.curve[3]==0.0));
        for s in tubes {
            let length=Vec3::from_slice(&s.start).distance(Vec3::from_slice(&s.end));
            let mut last=s.start[3];
            for i in 1..=128 {
                let r=hermite_radius([s.start[3],s.end[3]],[s.curve[0],s.curve[1]],length,i as f32/128.0);
                assert!(r<=last+1e-6);
                last=r;
            }
        }
        assert!(asset.area()>0.0);
    }

    #[test]
    fn radius_derivative_is_shared_and_monotone() {
        assert_eq!(radius_slope(-1.0,1.0,1.0,1.0),0.0);
        assert_eq!(radius_slope(-2.0,-2.0,1.0,2.0),-2.0);
        let s=radius_slope(-0.1,-3.0,0.1,10.0);
        assert!(s<=0.0 && s>=-0.300001);
    }

    #[test]
    fn side_branch_matches_parent_and_never_expands() {
        let seg=|start:Vec3,end:Vec3,radius:[f32;2],parent:u32| Segment {
            start,end,radius,parent,material:0
        };
        let mut segments=vec![
            seg(Vec3::ZERO,Vec3::Y,[1.0,0.6],ROOT),
            seg(Vec3::Y,Vec3::Y*2.0,[0.6,0.2],0),
            seg(Vec3::Y*0.5,Vec3::Y*0.5+Vec3::X,[1.2,0.9],0),
            seg(Vec3::Y*0.5+Vec3::X,Vec3::Y*0.5+Vec3::X*2.0,[0.9,1.0],2),
            seg(Vec3::Y*0.5+Vec3::X*0.5,Vec3::Y*0.5+Vec3::X*0.5+Vec3::Z,[0.1,0.05],2),
        ];
        let slopes=taper_branches(&mut segments,&[Some(1),None,Some(3),None,None],&[1.0;5]);
        assert!((segments[2].radius[0]-0.8).abs()<1e-6);
        assert_eq!(segments[2].radius[1],segments[3].radius[0]);
        assert_eq!(slopes[2][1],slopes[3][0]);
        let parent_r=hermite_radius(segments[2].radius,slopes[2],1.0,0.5);
        assert!((segments[4].radius[0]-parent_r).abs()<1e-6);
        assert!(segments.iter().all(|s|s.radius[0]>=s.radius[1]));
    }

    #[test]
    fn fork_arms_inherit_parent_center_and_ring_plane() {
        let asset=Asset::load_impl(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/parametric-trees/hero-oak"),true,true
        ).unwrap();
        let mut count=0;
        for (i,c) in asset.cylinders.iter().enumerate() {
            if c.fork_parent==u32::MAX {continue;}
            count+=1;
            assert!((c.fork_parent as usize)<i);
            let p=&asset.cylinders[c.fork_parent as usize];
            let (center,q)=attachment(p,c.fork_t);
            assert!(center.distance(Vec3::from_slice(&c.start))<1e-5);
            let q0=unpack_frame(c.frames[0],c.frames[1]);
            assert!((q*Vec3::Z).dot(q0*Vec3::Z).abs()>0.999);
            assert!(c.start[3]>=c.end[3]);
            assert!(c.curve[3]>0.0);
            assert_eq!(c.options[1]&1,0);
        }
        assert!(count>300);
    }

    #[test]
    fn rejects_bad_binary_headers() {
        assert!(records(b"PTRE", b"PTRE", 40).is_err());
        assert!(records(b"PTRE\x01\0\x28\0\xff\xff\xff\xff", b"PTRE", 40).is_err());
    }
}
