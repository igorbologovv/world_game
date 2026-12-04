// Experimental analytic cloud: no regular density march. Each intersected
// Gaussian contributes its optical-depth integral to ordered depth slices.
// Lighting is approximated within each slice; overlap extinction is additive.
import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
import super::cloud_view::{cloud, view_ray, scene_view_depth, orbital_cloud_weight, NO_OCCLUDER};
@group(1) @binding(4) var air_field: texture_2d<f32>;
@group(1) @binding(5) var air_sampler: sampler;
const GROUPS:u32=8u;
const CHILDREN:u32=12u;
const FINE:u32=96u;
const SLICES:u32=12u;
const SUPPORT:f32=3.5;
struct DnaUniform{
 root:vec4<f32>,
 groups:array<vec4<f32>,8>,
 centers:array<vec4<f32>,104>,
 properties:array<vec4<f32>,104>,
 shadows:array<vec4<f32>,104>,
}
@group(1) @binding(6) var<uniform> dna:DnaUniform;
struct Fragment{
 @location(0) radiance:vec4<f32>,
 @location(1) distances:vec2<f32>,
}
struct SphereLine {
    radius: f32,
    axis: f32,
    impact: f32,
}

fn sphere_line(eye: vec3<f32>, radius: f32, direction: vec3<f32>) -> SphereLine {
    // The cross product avoids subtracting orbital-scale squared lengths.
    return SphereLine(radius, dot(eye, direction), length(cross(eye, direction)));
}

fn sphere_span(line: SphereLine, radius: f32) -> vec2<f32> {
    if line.impact >= radius {
        return vec2<f32>(0.0);
    }
    let root = sqrt((radius - line.impact) * (radius + line.impact));
    let far_root = -line.axis - select(-root, root, line.axis >= 0.0);
    if abs(far_root) < 0.001 {
        return vec2<f32>(0.0);
    }
    // Use the factored product for the other root to retain near-hit precision.
    let near_root = (line.radius - radius) * (line.radius + radius) / far_root;
    return vec2<f32>(min(near_root, far_root), max(near_root, far_root));
}

fn shell_spans(outer: vec2<f32>, inner: vec2<f32>, limit: f32) -> vec4<f32> {
    if outer.y <= 0.0 {
        return vec4<f32>(0.0);
    }
    if inner.y <= 0.0 {
        return vec4<f32>(max(outer.x, 0.0), min(outer.y, limit), 0.0, 0.0);
    }
    return vec4<f32>(max(outer.x, 0.0), min(inner.x, limit), inner.y, min(outer.y, limit));
}


fn air_transmission(radius: f32, zenith: f32) -> vec3<f32> {
    let ground = cloud.radii.x;
    let top = cloud.radii.z;
    let r = clamp(radius, ground, top);
    let h = sqrt((top - ground) * (top + ground));
    let rho = sqrt((r - ground) * (r + ground));
    let axis = r * zenith;
    let discriminant = sqrt(max(axis * axis + (top - r) * (top + r), 0.0));
    let distance = select(discriminant - axis, (top - r) * (top + r) / max(discriminant + axis, 1.0), axis > 0.0);
    let uv = vec2<f32>((distance - (top - r)) / (rho + h - (top - r)), rho / h);
    return textureSampleLevel(air_field, air_sampler, uv, 0.0).rgb;
}

fn hg(cosine: f32, g: f32) -> f32 {
    let denominator = 1.0 + g * g - 2.0 * g * cosine;
    return (1.0 - g * g) / (12.566371 * denominator * sqrt(denominator));
}


fn aerial_perspective(line: SphereLine, ray: vec3<f32>, hit: f32, radiance: vec3<f32>) -> vec3<f32> {
    let p = cloud.eye.xyz + ray * hit;
    let radius = length(p);
    let outer = sphere_span(line, cloud.radii.z);
    let entry = max(outer.x, 0.0);
    let origin = cloud.eye.xyz + ray * entry;
    let origin_radius = max(length(origin), cloud.radii.x);
    let distance = max(hit - entry, 0.0);
    let local_air = exp(-max(origin_radius - cloud.radii.x, 0.0) / 8500.0);
    var transmission = exp(-distance * local_air * vec3<f32>(0.000010, 0.000016, 0.000027));
    if distance > 950.0 {
        // For short paths, local extinction avoids cancellation between
        // nearly equal LUT values on either side of the ground tangent.
        let ground = sphere_span(line, cloud.radii.x);
        let backwards = ground.y > 0.0;
        let direction = select(ray, -ray, backwards);
        let a = air_transmission(origin_radius, dot(normalize(origin), direction));
        let b = air_transmission(radius, dot(p / radius, direction));
        let lut = saturate(select(a / max(b, vec3<f32>(1e-4)), b / max(a, vec3<f32>(1e-4)), backwards));
        transmission = mix(transmission, lut, smoothstep(950.0, 2300.0, distance));
    }
    let daylight = smoothstep(-0.13, 0.29, dot(p / radius, cloud.sun.xyz));
    let haze = cloud.sunlight.rgb * mix(vec3<f32>(0.005, 0.009, 0.020), vec3<f32>(0.071, 0.093, 0.138), daylight);
    return radiance * transmission + (1.0 - transmission) * haze;
}


fn erf(x:f32)->f32{
 let a=abs(x);let t=1.0/(1.0+0.3275911*a);
 let p=(((((1.061405429*t-1.453152027)*t)+1.421413741)*t-0.284496736)*t+0.254829592)*t;
 return sign(x)*(1.0-p*exp(-a*a));
}
// rel is the sphere center in the ray origin's frame.
fn ball_span(rel:vec3<f32>,r:f32,dir:vec3<f32>)->vec2<f32>{
 let mid=dot(rel,dir);let v=rel-dir*mid;let d=r*r-dot(v,v);
 if d<=0.0{return vec2<f32>(0.0);}
 let half=sqrt(d);return vec2<f32>(mid-half,mid+half);
}
fn gaussian_depth(rel:vec3<f32>,sigma:f32,peak:f32,dir:vec3<f32>,lo:f32,hi:f32)->f32{
 let mid=dot(rel,dir);let v=rel-dir*mid;
 let impact=dot(v,v);let r=SUPPORT*sigma;
 if impact>=r*r{return 0.0;}
 let half=sqrt(max(r*r-impact,0.0));
 let a=max(lo,mid-half);let b=min(hi,mid+half);
 if b<=a{return 0.0;}
 let inv=0.70710678118/sigma;
 return max(0.0,peak*sigma*1.25331413732*exp(-0.5*impact/(sigma*sigma))*(erf((b-mid)*inv)-erf((a-mid)*inv)));
}
fn lighting(index:u32,local:vec3<f32>,sigma:f32,peak:f32,sun:vec3<f32>,direct:vec3<f32>,ambient:vec3<f32>,phase:vec2<f32>)->vec3<f32>{
 let cache=dna.shadows[index];
 let other=max(0.0,cache.x+dot(cache.yzw,local/sigma));
 let self_depth=gaussian_depth(-local,sigma,peak,sun,0.0,1e9);
 let tau=other+self_depth;
 let beam=exp(-tau);
 // Approximate higher scattering orders without flattening the sunlight
 // contrast. The local self integral supplies directional lobe shading.
 let diffuse=exp(-0.23*tau);
 let multiple=(0.105+phase.y)*diffuse*(1.0-beam);
 return ambient*(0.62+0.38*diffuse)+direct*(beam*phase.x+multiple);
}
fn add_lobe(index:u32,fraction:f32,eye:vec3<f32>,dir:vec3<f32>,range:vec2<f32>,step_size:f32,
 direct:vec3<f32>,ambient:vec3<f32>,phase:vec2<f32>,bins:ptr<function,array<vec4<f32>,12>>){
 if fraction<=0.0{return;}
 let c=dna.centers[index];let rel=c.xyz-eye;
 let interval=ball_span(rel,c.w*SUPPORT,dir);
 let lo=max(interval.x,range.x);let hi=min(interval.y,range.y);
 if hi<=lo{return;}
 let mid=dot(rel,dir);let off=rel-dir*mid;
 let peak=dna.properties[index].x;
 let amp=fraction*peak*c.w*1.25331413732*exp(-0.5*dot(off,off)/(c.w*c.w));
 if amp<1e-5{return;}
 let inv=0.70710678118/c.w;
 let first=min(SLICES-1u,u32(max(0.0,floor((lo-range.x)/step_size))));
 let last=min(SLICES-1u,u32(max(0.0,floor((hi-range.x)/step_size))));
 var a=lo;var cdf=erf((a-mid)*inv);
 for(var k=first;k<=last;k+=1u){
  let b=min(hi,range.x+f32(k+1u)*step_size);
  if b<=a{continue;}
  let next=erf((b-mid)*inv);
  let tau=max(0.0,amp*(next-cdf));
  if tau>1e-5{
   // Use a representative point within this analytic interval for the
   // scattering source. Extinction itself is not sampled at this point.
   let t=clamp(mid,a,b)*0.6+(a+b)*0.2;
   let local=dir*t-rel;
   let light=lighting(index,local,c.w,peak,cloud.sun.xyz,direct,ambient,phase);
   (*bins)[k]+=vec4<f32>(light*tau,tau);
  }
  a=b;cdf=next;
 }
}
@fragment
fn march_clouds(input:FullscreenVertexOutput)->Fragment{
 let p_view=view_ray(input.uv);
 let dir=normalize((cloud.planet_from_view*vec4<f32>(p_view,0.0)).xyz);
 let orbital=orbital_cloud_weight();
 var depth=NO_OCCLUDER;
 if orbital<1.0{depth=scene_view_depth(input.uv);}
 let clear=Fragment(vec4<f32>(0.0),vec2<f32>(0.0,depth));
 let eye=cloud.eye.xyz-cloud.wind_offset.xyz;
 var range=ball_span(dna.root.xyz-eye,dna.root.w,dir);
 range.x=max(range.x,0.0);
 range.y=min(range.y,depth/max(-p_view.z,1e-5));
 let line=sphere_line(cloud.eye.xyz,cloud.eye.w,dir);
 let ground=sphere_span(line,cloud.radii.y);
 if ground.x>0.0{range.y=min(range.y,ground.x);}
 if range.y<=range.x{return clear;}
 let root=dna.root.xyz+cloud.wind_offset.xyz;
 let r=length(root);let zenith=dot(root/r,cloud.sun.xyz);
 let horizon=-sqrt(max((r-cloud.radii.x)*(r+cloud.radii.x),0.0))/r;
 let daylight=smoothstep(horizon-0.0047,horizon+0.0047,zenith);
 let sky=smoothstep(horizon-0.13,0.27,zenith);
 let ambient=cloud.sunlight.rgb*mix(vec3<f32>(0.002,0.004,0.008),vec3<f32>(0.032,0.040,0.052),sky);
 let direct=cloud.sunlight.rgb*air_transmission(r,max(zenith,horizon))*daylight;
 let cosine=dot(dir,cloud.sun.xyz);
 let phase=vec2<f32>(0.47*hg(cosine,0.72)+0.29*hg(cosine,0.88)+0.18*hg(cosine,-0.42)+0.00478,0.34*hg(cosine,0.43));
 let step_size=(range.y-range.x)/f32(SLICES);
 var bins:array<vec4<f32>,12>;
 let focal=0.25*max(f32(cloud.viewport.z)/max(cloud.view_from_clip[0].x,1e-5),
                   f32(cloud.viewport.w)/max(cloud.view_from_clip[1].y,1e-5));
 for(var g=0u;g<GROUPS;g+=1u){
  let group=dna.groups[g];let rel=group.xyz-eye;
  let interval=ball_span(rel,group.w,dir);
  if min(interval.y,range.y)<=max(interval.x,range.x){continue;}
  let pixels=group.w*focal/max(length(rel)-group.w,1.0);
  let detail=smoothstep(4.0,14.0,pixels);
  if detail<1.0{add_lobe(FINE+g,1.0-detail,eye,dir,range,step_size,direct,ambient,phase,&bins);}
  if detail>0.0{
   for(var j=0u;j<CHILDREN;j+=1u){
    add_lobe(g*CHILDREN+j,detail,eye,dir,range,step_size,direct,ambient,phase,&bins);
   }
  }
 }
 var trans=1.0;var radiance=vec3<f32>(0.0);var hit=0.0;
 for(var k=0u;k<SLICES;k+=1u){
  let b=bins[k];if b.w<=1e-6{continue;}
  let alpha=1.0-exp(-b.w);
  let weight=trans*alpha;
  radiance+=weight*b.xyz/b.w;
  hit+=weight*(range.x+(f32(k)+0.5)*step_size);
  trans*=1.0-alpha;
  if trans<0.008{break;}
 }
 let alpha=1.0-trans;
 if alpha<0.001{return clear;}
 hit/=alpha;
 let color=aerial_perspective(line,dir,hit,radiance/alpha);
 return Fragment(vec4<f32>(color*alpha,alpha),vec2<f32>(hit*-p_view.z,depth));
}
