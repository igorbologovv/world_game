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
    let variant = hash32(key+25u)%12u;
    var palette = (variant+u32(colony*3.0))%8u;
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
    let lift = select(0.0014+0.012*carpet, 0.0028+0.015*carpet, kind!=0u);
    return Root(vec3<f32>(p.x,bed(p)+lift,p.y),rgb,heading,size,variant,kind,key,random01(key+11u)<chance);
}

struct Sample {
    position: vec3<f32>, normal: vec3<f32>, axis: vec3<f32>,
    radius: f32, ao: f32, tone: f32, roughness: f32,
}
fn evaluate(root: Root, layer: u32) -> Sample {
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
        case 0u: {
            let shoot = recipes.shoots[root.variant];
            if layer == 0u {
                y = 0.001;
                r = 0.020;
                tone = 0.80;
            } else if layer <= 8u || root.variant>=7u {
                let w = shoot.w*3.1*shape.x;
                xz = s.xy*(0.004+shoot.z*t)+wing*w*rib;
                y = 0.002 + 0.010*t - 0.005*t*t - w*abs(rib)*0.43;
                let twist = sign(rib)*0.33;
                n = normalize(vec3<f32>(wing.x*twist-0.16*s.x,1.0,wing.y*twist-0.16*s.y));
                r = 0.0065 + 0.0063*shape.x;
                ao = 0.68+0.26*t;
                tone *= 0.86+0.24*shape.x;
            } else if layer <= 13u {
                let h = 0.28 + 0.46*s.w;
                xz = vec2<f32>(shoot.y*h*h,0.0) + s.xy*(0.002+0.004*t);
                y = shoot.x*(1.17*h-0.17*h*h) + 0.005*t;
                n = normalize(vec3<f32>(s.x*0.52,0.66,s.y*0.52));
                r = 0.0037 + 0.0017*shape.x;
                ao = 0.80+0.17*t;
            } else {
                let h = (f32(layer)-12.0)/3.2;
                xz = vec2<f32>(shoot.y*h*h,0.0)+s.xy*0.00052;
                y = shoot.x*(1.17*h-0.17*h*h);
                r = 0.00135;
                axis = vec3<f32>(shoot.y,shoot.x,0.0);
                n = normalize(vec3<f32>(s.x,0.22,s.y));
                tone = 0.84;
            }
        }
        case 1u: {
            let u = select(rib,0.0,layer==0u);
            let f = select(t,0.52,layer==0u);
            let sh = recipes.profile[u32(f*31.0)];
            let w = (0.018+f32(root.variant%6u)*0.0031)*sh.x;
            xz = vec2<f32>(u*w+0.002*sh.z,0.10*(f-0.5));
            y = 0.0015+0.014*sh.z-0.0036*abs(u)*sh.x;
            n = normalize(vec3<f32>(u*0.27,1.0,-0.14*sh.w));
            axis = vec3<f32>(0.0,0.14*sh.w,1.0);
            r = select(0.012+0.007*sh.x,0.031,layer==0u);
            let vein = 1.0 - min(1.0,abs(u)*3.0);
            tone *= 0.85 + 0.26*vein;
            roughness = 0.86;
        }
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
    if g.world.w == 1u {
        let size = select(0.0,root.scale,root.alive);
        pool[job.base+id.x] = Record(pack_position(job,root.origin),pack2x16float(vec2<f32>(root.origin.y,size)),
            pack2x16snorm(root.rotation),pack4x8unorm(vec4<f32>(root.color,0.72)));
    } else {
        for (var layer=job.first_layer; layer<job.end_layer; layer++) {
            let address = job.base + layer*ANCHORS + id.x;
            if root.alive {
                let sample = evaluate(root,layer);
                let tangent = tangent_axis(sample.normal);
                let spin = atan2(dot(sample.axis,cross(sample.normal,tangent)),dot(sample.axis,tangent));
                let direction = u32(round(fract(spin*0.15915494+1.0)*64.0)) & 63u;
                let material = oct_encode(sample.normal) | (root.material<<16u) | (direction<<18u) | (u32(sample.ao*255.0)<<24u);
                pool[address] = Record(pack_position(job,sample.position),
                    pack2x16float(vec2<f32>(sample.position.y,sample.radius)),material,
                    pack4x8unorm(vec4<f32>(root.color*sample.tone,sample.roughness)));
            } else {
                pool[address] = Record(0u,0u,0u,0u);
            }
        }
    }
    if root.alive { atomicAdd(&subtotal,job.end_layer-job.first_layer); }
    workgroupBarrier();
    if lane == 0u { atomicAdd(&counted,atomicLoad(&subtotal)); }
}
