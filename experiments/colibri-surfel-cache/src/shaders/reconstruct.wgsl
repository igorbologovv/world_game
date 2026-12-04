struct Job {
    x: i32, z: i32, base: u32, first_layer: u32,
    end_layer: u32, pad: array<u32, 3>,
}
@group(1) @binding(0) var<storage,read_write> pool: array<Record>;
@group(1) @binding(1) var<storage,read> jobs: array<Job>;
@group(1) @binding(2) var<storage,read_write> counted: atomic<u32>;
var<workgroup> subtotal: atomic<u32>;

const ANCHORS: u32 = 1024u;

struct Root {
    origin: vec3<f32>,
    color: vec3<f32>,
    rotation: vec2<f32>,
    scale: f32,
    variant: u32,
    material: u32,
    seed: u32,
    alive: bool,
}
fn anchor(job: Job, index: u32) -> Root {
    let tile = vec2<f32>(f32(job.x), f32(job.z));
    let key = hash32(bitcast<u32>(job.x)*0x9e3779b1u ^ bitcast<u32>(job.z)*0x85ebca77u ^ g.world.x ^ index*0x3c6ef372u);
    let kind = select(select(select(0u,1u,index>=960u),2u,index>=1008u),3u,index>=1020u);
    let distributed = (index * 613u + 773u) & 1023u;
    let jitter = vec2<f32>(random01(key+41u),random01(key+53u));
    let local = (vec2<f32>(f32(distributed&31u),f32(distributed>>5u)) + jitter) / 32.0;
    let p = tile + select(local, jitter, kind != 0u);
    let carpet = cover(p);
    let colony = noise2(p,9.1,821u);
    var chance = carpet * (0.50 + 0.50*colony + 0.12*noise2(p,22.0,827u));
    var size = (0.64 + 0.77*random01(key+83u))*(0.66+0.38*carpet);
    var variant = hash32(key+25u)%select(12u,10u,kind==1u);
    if kind==0u {
        variant = select(hash32(key+25u)%7u,7u+hash32(key+25u)%5u,random01(key+101u)<0.25+colony*0.34);
    }
    var palette = variant%6u;
    if kind != 0u {
        let pile = 0.70*noise2(p,2.0,503u)+0.30*noise2(p,7.7,509u);
        if kind == 1u {
            chance = (0.12+0.86*pile*pile)*(1.0-0.62*carpet);
            size = 0.23 + 0.75 * random01(key+83u);
            palette = 8u + variant%4u;
        }
        if kind == 2u {
            chance = 0.06 + 0.25*pile*carpet;
            size = 0.41 + 0.62*random01(key+83u);
            palette = 12u + variant%2u;
        }
        if kind == 3u {
            chance = 0.13 + 0.41*pile*pile;
            size = 0.32 + 0.85*random01(key+83u);
            palette = 14u + variant%2u;
        }
    }
    let heading = recipes.samples[hash32(key+17u)&15u].xy;
    let brightness = (0.78+0.23*random01(key+97u))*(0.86+0.20*colony);
    let rgb = recipes.pigment[palette].rgb*brightness;
    let lift = select(-0.0015+0.0035*colony, 0.0028+0.015*carpet, kind!=0u);
    return Root(vec3<f32>(p.x,rendered_bed(p)+lift,p.y),rgb,heading,size,variant,kind,key,random01(key+11u)<chance);
}

struct Sample {
    position: vec3<f32>, normal: vec3<f32>, axis: vec3<f32>,
    radius: f32, ao: f32, tone: f32, roughness: f32,
}

const LITTER_ANCHOR_START: u32 = 960u;
const LITTER_ANCHORS: u32 = 48u;
const LITTER_SAMPLES_PER_LAYER: u32 = 21u;
const BASE_LAYERS: u32 = 16u;

fn leaf_corner(variant: u32, row: u32, column: u32) -> vec3<f32> {
    let center = recipes.leaf_rows[variant][row][0];
    let edge = recipes.leaf_rows[variant][row][1];
    let side = f32(column)-1.0;
    let y = select(select(edge.y, edge.z, column==2u),center.y,column==1u);
    return vec3<f32>(center.x+side*center.w,y,center.z+side*edge.x);
}

struct LeafSurface {
    position: vec3<f32>,
    across: vec3<f32>,
    along: vec3<f32>,
}

// Piecewise affine evaluation of the original analytic blade control rows.
// The diagonal follows grid_faces()/triangulate_template(); no mesh is
// constructed or read. The final row collapses to a single tip.
fn litter_surface(variant: u32, u: f32, t: f32) -> LeafSurface {
    let segments = select(8u,12u,variant==3u||variant==5u||variant==9u);
    let v = clamp(t,0.0,0.99999)*f32(segments);
    let row = min(u32(v),segments-1u);
    let h = fract(v);
    let across = clamp(u,0.0,0.99999)*2.0;
    let col = min(u32(across),1u);
    let w = fract(across);
    let a = leaf_corner(variant,row,col);
    let b = leaf_corner(variant,row,col+1u);
    let c = leaf_corner(variant,row+1u,col);
    let d = leaf_corner(variant,row+1u,col+1u);
    if row+1u==segments {
        let edge = mix(a,b,w);
        return LeafSurface(mix(edge,c,h),(b-a)*(1.0-h)*2.0,(c-edge)*f32(segments));
    }
    if w>=h {
        return LeafSurface(a+w*(b-a)+h*(d-b),(b-a)*2.0,(d-b)*f32(segments));
    }
    return LeafSurface(a+w*(d-c)+h*(c-a),(d-c)*2.0,(c-a)*f32(segments));
}

fn litter_sample(root: Root, rank: u32) -> Sample {
    let variant = root.variant;
    // The rank stream is nested and world-space stable. No view-dependent
    // reconstruction is necessary when the camera rotates.
    let f = f32(rank);
    let u = select(fract(0.5+f*0.754877666),0.5,rank==0u);
    let t = select(fract(0.5+f*0.569840296),0.52,rank==0u);
    let surface = litter_surface(variant,u,t);
    var p = surface.position;
    var n = normalize(cross(surface.along,surface.across));
    if n.y<0.0 { n = -n; }
    var axis = normalize(surface.along);
    // Radius is derived from the local surface metric and sample budget,
    // rather than a constant world-size disc. Draw adjusts it for prefixes.
    let area = length(cross(surface.along,surface.across));
    var radius = max(0.00045,1.08*sqrt(max(area,0.0000002)/(92.0*3.14159265*0.78)));
    let start = recipes.leaf_stems[variant][0];
    let length_scale = abs(start.z)/0.63;
    let vein = 1.0-smoothstep(0.0,0.055,abs(u-0.5));
    let secondary = (1.0-smoothstep(0.03,0.12,abs(fract(t*8.0-abs(u-0.5)*2.0)-0.5)));
    var tone = (1.0-0.14*t-0.055*abs(2.0*u-1.0))*(0.91+0.13*vein+0.035*secondary);
    var ao = clamp(0.67+0.33*p.y/max(0.008,recipes.leaf_rows[variant][8][0].y),0.55,1.0);
    if rank==0u {
        radius = length_scale*0.47;
    } else if rank%12u==0u {
        // Petiole follows the three original control centers and tapered
        // radii. The sparse surfel tube is an approximation, not the
        // Blender three-sided petiole topology.
        let s = (f32(rank/12u)-0.5)/8.0;
        let v = clamp(s,0.0,0.9999)*2.0;
        let i = min(u32(v),1u);
        let a = recipes.leaf_stems[variant][i];
        let b = recipes.leaf_stems[variant][i+1u];
        let stem = mix(a,b,fract(v));
        axis = normalize(b.xyz-a.xyz);
        n = normalize(vec3<f32>(0.0,1.0,0.0)-axis*axis.y);
        p = stem.xyz+n*stem.w;
        radius = max(stem.w*1.6,length_scale*0.016);
        tone = 0.66;
        ao = 0.78;
    }
    return Sample(root.origin+rotate3(p,root.rotation)*root.scale,
        rotate3(n,root.rotation),rotate3(axis,root.rotation),radius*root.scale,ao,tone,0.86);
}


const LITTER_END: u32 = 20u;

fn moss_sample(root: Root, rank: u32) -> Sample {
    let info = recipes.moss_meta[root.variant];
    let count = u32(info.x);
    if rank==0u {
        // Coarse canopy proxy only. It fades out when the real fronds resolve.
        return Sample(root.origin+vec3<f32>(0.0,0.0035*root.scale,0.0),
            vec3<f32>(0.0,1.0,0.0),vec3<f32>(1.0,0.0,0.0),
            0.019*root.scale,0.65,0.79,0.83);
    }
    let part = recipes.moss_parts[root.variant][(rank-1u)%count];
    let cycle = (rank-1u)/count;
    let root_pos = part[0].xyz;
    let tip = part[1].xyz;
    let half_width = part[1].w;
    let cross_axis = part[2].xyz;
    let rib = part[2].w;
    let direction = normalize(tip-root_pos);
    var p = vec3<f32>(0.0);
    var n = vec3<f32>(0.0,1.0,0.0);
    var axis = direction;
    var radius = 0.001;
    var tone = part[0].w;
    if rib<0.0 {
        // A tapered-axis segment: sample the actual tube, not a radial crown.
        let s = array<f32,4>(0.5,0.25,0.75,0.58);
        let t = s[cycle%4u];
        let normal = normalize(cross(direction,vec3<f32>(0.0,0.0,1.0)));
        let bitangent = cross(direction,normal);
        let basis = recipes.orientation[(cycle*17u+rank*7u)&63u].xy;
        n = normal*basis.x+bitangent*basis.y;
        p = mix(root_pos,tip,t)+n*half_width;
        radius = max(half_width*2.8,length(tip-root_pos)*0.26);
    } else {
        // Original moss leaf: two half-membranes joined along the raised rib.
        // Their control vertices come root_pos the original Python recipe.
        let middle = mix(root_pos,tip,0.45)+vec3<f32>(0.0,half_width*0.53,0.0);
        let ridge = middle+vec3<f32>(0.0,half_width*0.51*rib,0.0);
        let ts = array<f32,4>(0.39,0.72,0.19,0.57);
        let us = array<f32,4>(-0.12,0.16,0.28,-0.28);
        let t = ts[cycle%4u];
        let u = us[cycle%4u];
        let side = middle+cross_axis*half_width*select(-1.0,0.86,u>=0.0);
        let section = mix(ridge,side,abs(u));
        let lateral = (side-ridge)*select(-1.0,1.0,u>=0.0);
        var du = vec3<f32>(0.0);
        var dt = vec3<f32>(0.0);
        if t<0.45 {
            let h = t/0.45;
            p = mix(root_pos,section,h);
            du = lateral*h;
            dt = (section-root_pos)/0.45;
        } else {
            let h = (t-0.45)/0.55;
            p = mix(section,tip,h);
            du = lateral*(1.0-h);
            dt = (tip-section)/0.55;
        }
        n = normalize(cross(dt,du));
        if n.y<0.0 { n = -n; }
        axis = normalize(dt);
        radius = max(0.00045,max(length(tip-root_pos)*0.43,half_width*2.15));
        tone *= mix(0.64,1.15,t)*(1.0-0.10*abs(u));
    }
    let ao = clamp(0.46+0.56*p.y/max(info.y,0.001),0.4,1.0);
    return Sample(root.origin+rotate3(p,root.rotation)*root.scale,
        rotate3(n,root.rotation),rotate3(axis,root.rotation),
        radius*root.scale,ao,tone,0.82);
}

fn evaluate(root: Root, layer: u32) -> Sample {
    if root.material==0u { return moss_sample(root,layer); }
    if root.material==1u { return litter_sample(root,layer); }
    let s = recipes.samples[layer];
    let detail = u32(s.z * 31.0);
    let t = (f32(detail)+0.5)/32.0;
    let shape = recipes.profile[detail];
    let rib = 2.0*s.w-1.0;
    let wing = vec2<f32>(-s.y,s.x);
    var xz = vec2<f32>(0.0);
    var y = 0.006;
    var n = vec3<f32>(0.0,1.0,0.0);
    var axis = vec3<f32>(s.x,0.18,s.y);
    var r = 0.012;
    var ao = 0.80;
    var tone = 0.84+0.21*t;
    var roughness = 0.74;
    switch root.material {
        case 2u: {
            let blade = layer%4u;
            let h = (f32(layer/4u)+0.32+s.z*0.55)*0.25;
            let dir = recipes.samples[blade*3u].xy;
            let lean = 0.049+0.028*random01(root.seed+blade+201u);
            xz = dir*(0.011*h+lean*h*h);
            y = 0.15*(1.69*h-0.77*h*h-lean*2.8*h*h*h);
            n = normalize(vec3<f32>(dir.x,0.26+0.38*h,dir.y));
            axis = vec3<f32>(dir.x*0.58,0.91-h*0.52,dir.y*0.58);
            r = select(0.014-0.006*h,0.022,layer==0u);
            roughness = 0.54;
        }
        default: {
            let fork = layer >= 11u;
            let f = select((f32(layer)+0.5)/11.0,(f32(layer)-10.5)/5.0,fork);
            let sh = recipes.profile[u32(clamp(f,0.02,0.98)*31.0)];
            let bark = (0.006-0.0035*f)*select(1.0,0.72,fork);
            xz = vec2<f32>(0.013*sh.x+bark*s.x,0.18*(f-0.5));
            if fork { xz += vec2<f32>(0.056*f,0.016-0.125*f); }
            y = 0.0025+0.012*sh.x+bark*s.y;
            n = normalize(vec3<f32>(s.x,max(0.22,s.y),0.11));
            axis = select(vec3<f32>(0.0,0.06,1.0),vec3<f32>(0.55,0.10,0.83),fork);
            r = select(0.014,0.023,layer==0u);
            ao = 0.85;
            roughness = 0.91;
        }
    }
    return Sample(root.origin+rotate3(vec3<f32>(xz.x,y,xz.y),root.rotation)*root.scale,
        rotate3(n,root.rotation),rotate3(axis,root.rotation),r*root.scale,ao,tone,roughness);
}

fn pack_position(job: Job, at: vec3<f32>) -> u32 {
    return pack2x16unorm((at.xz-vec2<f32>(f32(job.x),f32(job.z)))*0.5+0.25);
}

@compute @workgroup_size(64)
fn reconstruct(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    if lane == 0u { atomicStore(&subtotal,0u); }
    workgroupBarrier();
    let job = jobs[id.y];
    let root = anchor(job,id.x);
    var active_count = 0u;
    if g.world.w == 1u {
        let size = select(0.0,root.scale,root.alive);
        pool[job.base+id.x] = Record(pack_position(job,root.origin),pack2x16float(vec2<f32>(root.origin.y,size)),
            pack2x16snorm(root.rotation),pack4x8unorm(vec4<f32>(root.color,0.72)));
        active_count = select(0u,1u,root.alive);
    } else {
        var extra_root = root;
        if job.end_layer>BASE_LAYERS && job.first_layer<LITTER_END && id.x<LITTER_ANCHORS*LITTER_SAMPLES_PER_LAYER {
            extra_root = anchor(job,LITTER_ANCHOR_START+id.x/LITTER_SAMPLES_PER_LAYER);
        }
        for (var layer=job.first_layer; layer<job.end_layer; layer++) {
            let address = job.base + layer*ANCHORS + id.x;
            var selected = root;
            var rank = layer;
            if layer>=LITTER_END {
                if id.x>=LITTER_ANCHOR_START {
                    pool[address] = Record(0u,0u,0u,0u);
                    continue;
                }
                // The four intervening layers belong to litter. Moss ranks
                // remain contiguous across every cache prefix.
                rank = layer-(LITTER_END-BASE_LAYERS);
            } else if layer>=BASE_LAYERS {
                if id.x>=LITTER_ANCHORS*LITTER_SAMPLES_PER_LAYER {
                    pool[address] = Record(0u,0u,0u,0u);
                    continue;
                }
                selected = extra_root;
                rank = BASE_LAYERS+(layer-BASE_LAYERS)*LITTER_SAMPLES_PER_LAYER+id.x%LITTER_SAMPLES_PER_LAYER;
            }
            if selected.alive {
                let sample = evaluate(selected,rank);
                active_count += 1u;
                let tangent = tangent_axis(sample.normal);
                let spin = atan2(dot(sample.axis,cross(sample.normal,tangent)),dot(sample.axis,tangent));
                let direction = u32(round(fract(spin*0.15915494+1.0)*64.0)) & 63u;
                let material = oct_encode(sample.normal) | (selected.material<<16u) | (direction<<18u) | (u32(sample.ao*255.0)<<24u);
                pool[address] = Record(pack_position(job,sample.position),
                    pack2x16float(vec2<f32>(sample.position.y,sample.radius)),material,
                    pack4x8unorm(vec4<f32>(selected.color*sample.tone,sample.roughness)));
            } else {
                pool[address] = Record(0u,0u,0u,0u);
            }
        }
    }
    if active_count>0u { atomicAdd(&subtotal,active_count); }
    workgroupBarrier();
    if lane == 0u { atomicAdd(&counted,atomicLoad(&subtotal)); }
}
