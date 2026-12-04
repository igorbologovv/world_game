// Experimental analytic cloud: no regular density march. Each intersected
// compact billow contributes its optical-depth integral to ordered depth slices.
// Lighting is approximated within each slice; overlap extinction is additive.
// A shared turbulent coordinate field bends the ray through the DNA skeleton.
import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
import super::cloud_view::{cloud, view_ray, scene_view_depth, orbital_cloud_weight, NO_OCCLUDER};
@group(1) @binding(0) var shape_field: texture_3d<f32>;
@group(1) @binding(1) var shape_sampler: sampler;
@group(1) @binding(4) var air_field: texture_2d<f32>;
@group(1) @binding(5) var air_sampler: sampler;
const TILES:u32=20u;
const PER_TILE:u32=8u;
const GROUPS:u32=160u;
const CHILDREN:u32=28u;
const FINE:u32=4480u;
const TOTAL:u32=4640u;
const GROUP_OFFSET:u32=TILES;
const META_OFFSET:u32=GROUP_OFFSET+GROUPS;
const CENTER_OFFSET:u32=META_OFFSET+GROUPS;
const PROP_OFFSET:u32=CENTER_OFFSET+TOTAL;
const LO_OFFSET:u32=PROP_OFFSET+TOTAL;
const HI_OFFSET:u32=LO_OFFSET+TOTAL;
const SLICES:u32=24u;
const SUPPORT:f32=1.0;
const CORE2:f32=0.64*0.64;
const CACHE_RADIUS:f32=0.80;
const HORIZONTAL_SCALE:f32=1.0;
const VERTICAL_SCALE:f32=1.0;
const DENSITY_SCALE:f32=1.0;
fn recipe_vector(v:vec3<f32>)->vec3<f32>{
 let vertical=dna.up.xyz*dot(v,dna.up.xyz);
 return (v-vertical)/HORIZONTAL_SCALE+vertical/VERTICAL_SCALE;
}
fn ellipsoid_vector(v:vec3<f32>,ratio:f32)->vec3<f32>{
 return v+dna.up.xyz*dot(v,dna.up.xyz)*(1.0/ratio-1.0);
}
fn physical_vector(v:vec3<f32>)->vec3<f32>{
 let vertical=dna.up.xyz*dot(v,dna.up.xyz);
 return (v-vertical)*HORIZONTAL_SCALE+vertical*VERTICAL_SCALE;
}
// Maximum displacement per component: 52+27+10=89 m.
// Conservative bound for this smaller fair-weather recipe.
const WARP_BOUND:f32=156.0;
struct WarpedSegment {
 origin_gain:vec4<f32>, // relative to the advected eye, w = density multiplier
 direction_length:vec4<f32>, // unit direction, length in warped coordinates
}
fn cloud_noise(p:vec3<f32>,period:f32,footprint:f32)->vec4<f32>{
 let lod=log2(max(1.0,footprint*64.0/period));
 return textureSampleLevel(shape_field,shape_sampler,p/period,lod);
}
fn turbulence(p:vec3<f32>,footprint:f32)->vec4<f32>{
 // Advected planet coordinates, shared across every lobe and every view.
 // The texture has four/eight-cell billows per period, so these periods
 // create features around 180-360 m, 55-110 m and 20-40 m.
 let q=p;
 let broad=cloud_noise(q+vec3<f32>(71.0,193.0,311.0),740.0,footprint);
 let middle=cloud_noise(q+vec3<f32>(413.0,59.0,137.0)+(broad.rga-0.5)*135.0,245.0,footprint);
 let fine=cloud_noise(q+vec3<f32>(29.0,177.0,63.0)+(middle.rga-0.5)*46.0,90.0,footprint);
 let a=1.0-smoothstep(90.0,420.0,footprint);
 let b=1.0-smoothstep(25.0,110.0,footprint);
 let c=1.0-smoothstep(8.0,38.0,footprint);
 let displacement=(broad.rga*2.0-1.0)*(52.0*a)
     +(middle.agr*2.0-1.0)*(27.0*b)+(fine.gar*2.0-1.0)*(10.0*c);
 // Erode in low-density eddies, leaving condensed regions largely intact.
 let erosion=smoothstep(0.31,0.70,0.55*middle.b+0.45*fine.b);
 let gain=clamp(1.0+(broad.a-0.5)*0.65*a
     -(0.08+0.65*erosion)*b+(fine.r-0.5)*0.38*c,0.20,1.28);
 // Dry-air entrainment: coherent voids, not white noise or alpha sprites.
 // A shared broad mask cuts channels through neighbouring lobes; small
 // eddies rip the edges of those channels into thinner wisps.
 let dry=0.58*(1.0-broad.r)+0.30*middle.b+0.12*fine.b;
 // Zero-density channels (not a minimum-opacity multiplier).
 let holes=mix(1.0,1.0-smoothstep(0.48,0.67,dry),a);
 let fringe=mix(1.0,0.24+0.76*smoothstep(0.23,0.57,fine.r),c);
 let broken_gain=gain*holes*mix(fringe,1.0,smoothstep(0.35,0.85,holes));
 // A gently irregular condensation floor. Unlike clipping spheres,
 // this fades density across a common altitude band.
 // Keep the vertical displacement much smaller than the horizontal one:
 // a 40 m vertical perturbation would swallow the shallow condensation bed.
 let warp=displacement-dna.up.xyz*dot(displacement,dna.up.xyz)*0.63;
 return vec4<f32>(warp,broken_gain);
}
struct FieldData{
 root:vec4<f32>,
 base:vec4<f32>,
 up:vec4<f32>,
 records:array<vec4<f32>,18900>,
}
@group(1) @binding(6) var<storage,read> dna:FieldData;
fn tile_bound(i:u32)->vec4<f32>{return dna.records[i];}
fn group_bound(i:u32)->vec4<f32>{return dna.records[GROUP_OFFSET+i];}
fn group_meta(i:u32)->vec4<f32>{return dna.records[META_OFFSET+i];}
fn center(i:u32)->vec4<f32>{return dna.records[CENTER_OFFSET+i];}
fn props(i:u32)->vec4<f32>{return dna.records[PROP_OFFSET+i];}
fn shadow_lo(i:u32)->vec4<f32>{return dna.records[LO_OFFSET+i];}
fn shadow_hi(i:u32)->vec4<f32>{return dna.records[HI_OFFSET+i];}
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


fn kernel(r2:f32)->f32{
 let x=clamp((1.0-r2)/(1.0-CORE2),0.0,1.0);
 return x*x*(3.0-2.0*x);
}
fn shell_integral(impact:f32,a:f32,b:f32)->f32{
 if b<=a{return 0.0;}
 let m=(a+b)*0.5;let h=(b-a)*0.5;
 let p=m-h*0.8611363116;let q=m+h*0.8611363116;
 let u=m-h*0.3399810436;let v=m+h*0.3399810436;
 return h*(0.3478548451*(kernel(impact+p*p)+kernel(impact+q*q))
          +0.6521451549*(kernel(impact+u*u)+kernel(impact+v*v)));
}
fn compact_integral(impact:f32,a:f32,b:f32)->f32{
 if b<=a{return 0.0;}
 let inner=sqrt(max(0.0,CORE2-impact));
 return shell_integral(impact,a,min(b,-inner))
   +max(0.0,min(b,inner)-max(a,-inner))
   +shell_integral(impact,max(a,inner),b);
}
// rel is the sphere center in the ray origin's frame.
fn ball_span(rel:vec3<f32>,r:f32,dir:vec3<f32>)->vec2<f32>{
 let mid=dot(rel,dir);let v=rel-dir*mid;let d=r*r-dot(v,v);
 if d<=0.0{return vec2<f32>(0.0);}
 let half=sqrt(d);return vec2<f32>(mid-half,mid+half);
}
fn cloud_span(g:u32,eye:vec3<f32>,dir:vec3<f32>,range:vec2<f32>)->vec2<f32>{
 let b=group_bound(g);
 let span=ball_span(b.xyz-eye,b.w+WARP_BOUND,dir);
 var a=max(range.x,span.x);var z=min(range.y,span.y);
 if z<=a{return vec2<f32>(0.0);}
 let cloud_limits=group_meta(g);let h=dot(eye,dna.up.xyz);let dy=dot(dir,dna.up.xyz);
 if abs(dy)<1e-6{
  if h<cloud_limits.x||h>cloud_limits.y{return vec2<f32>(0.0);}
 }else{
  let p=(cloud_limits.x-h)/dy;let q=(cloud_limits.y-h)/dy;
  a=max(a,min(p,q));z=min(z,max(p,q));
 }
 if z<=a{return vec2<f32>(0.0);}
 return vec2<f32>(a,z);
}
fn compact_depth(rel:vec3<f32>,radius:f32,peak:f32,dir:vec3<f32>,lo:f32,hi:f32)->f32{
 let mid=dot(rel,dir);let v=rel-dir*mid;
 let impact=dot(v,v)/(radius*radius);
 if impact>=1.0{return 0.0;}
 let half=sqrt(max(0.0,1.0-impact));
 let a=max((lo-mid)/radius,-half);let b=min((hi-mid)/radius,half);
 return peak*radius*compact_integral(impact,a,b);
}
fn ellipsoid_depth(index:u32,local:vec3<f32>,sun:vec3<f32>,peak:f32)->f32{
 let ratio=props(index).z;
 let ray=ellipsoid_vector(sun,ratio);
 let speed=max(length(ray),1e-6);
 return compact_depth(-ellipsoid_vector(local,ratio),center(index).w,peak/speed,ray/speed,0.0,1e9);
}
fn cache_plane(v:vec4<f32>,q:vec2<f32>)->f32{
 return mix(mix(v.x,v.y,q.x),mix(v.z,v.w,q.x),q.y);
}
fn lighting(index:u32,local:vec3<f32>,radius:f32,peak:f32,sun:vec3<f32>,direct:vec3<f32>,ambient:vec3<f32>,phase:vec2<f32>)->vec3<f32>{
 let ratio=props(index).z;
 let local_e=ellipsoid_vector(local,ratio);
 let q=clamp(local_e/(radius*CACHE_RADIUS)*0.5+0.5,vec3<f32>(0.0),vec3<f32>(1.0));
 let other=mix(cache_plane(shadow_lo(index),q.xy),cache_plane(shadow_hi(index),q.xy),q.z);
 let self_depth=ellipsoid_depth(index,local,sun,peak);
 // Recover shadows from dominant cores missed by the coarse corner cache.
 var core_shadow=0.0;
 if index<FINE{
  let first=(index/CHILDREN)*CHILDREN;
  let p=center(index).xyz+local;
  for(var j=0u;j<4u;j+=1u){
   let i=first+j;
   if i==index{continue;}
   let c=center(i);
   let ratio_i=props(i).z;
   let rel=ellipsoid_vector(c.xyz-p,ratio_i);
   let sun_e=ellipsoid_vector(sun,ratio_i);
   let speed=max(length(sun_e),1e-6);
   let ray=sun_e/speed;
   let mid=dot(rel,ray);
   let perpendicular=rel-ray*mid;
   let impact=dot(perpendicular,perpendicular)/(c.w*c.w);
   if impact>=1.0{continue;}
   let half=c.w*sqrt(max(0.0,1.0-impact));
   let a=max(0.0,mid-half);let b=mid+half;
   if b<=a{continue;}
   let q=(0.5*(a+b)-mid)/c.w;
   core_shadow+=(b-a)*props(i).x*kernel(impact+q*q)*0.72/speed;
  }
 }
 let tau=max(0.0,max(other,core_shadow)+self_depth);
 let beam=exp(-tau);
 // Approximate successive scattering orders. Retain the directional
 // contrast of the condensed edge and a dim, cool shadowed interior.
 let diffuse=exp(-0.19*tau);
 let multiple=(0.125+phase.y)*diffuse*(1.0-beam);
 let gradient=ellipsoid_vector(local_e,ratio);
 let normal=gradient/max(length(gradient),1e-5);
 let facing=max(0.0,dot(normal,sun));
 let edge_light=0.025*facing*exp(-0.65*self_depth)*exp(-0.4*other);
 let sky_visibility=0.36+0.64*exp(-0.14*tau);
 return ambient*sky_visibility+direct*(beam*phase.x+multiple+edge_light);
}
fn add_lobe(index:u32,fraction:f32,eye:vec3<f32>,dir:vec3<f32>,range:vec2<f32>,step_size:f32,ray_scale:f32,
 direct:vec3<f32>,ambient:vec3<f32>,phase:vec2<f32>,
 segments:ptr<function,array<WarpedSegment,24>>,bins:ptr<function,array<vec4<f32>,24>>){
 if fraction<=0.0{return;}
 let c=center(index);let rel=c.xyz-eye;
 let ratio=props(index).z;
 // Enclose the warped ellipsoid by a slightly enlarged ellipsoid.
 // Minkowski sum with the warp sphere is conservatively enclosed by
 // scaling all axes by 1+WARP_BOUND/min_axis.
 let dir_e=ellipsoid_vector(dir,ratio);
 let speed_e=max(length(dir_e),1e-6);
 let oblate=ball_span(ellipsoid_vector(rel,ratio),c.w+WARP_BOUND/ratio,dir_e/speed_e)/speed_e;
 let sphere=ball_span(rel,c.w+WARP_BOUND,dir);
 let interval=vec2<f32>(max(oblate.x,sphere.x),min(oblate.y,sphere.y));
 let lo=max(interval.x,range.x);let hi=min(interval.y,range.y);
 if hi<=lo{return;}
 let peak=props(index).x;
 let first=min(SLICES-1u,u32(max(0.0,floor((lo-range.x)/step_size))));
 let last=min(SLICES-1u,u32(max(0.0,floor((hi-range.x)/step_size))));
 for(var k=first;k<=last;k+=1u){
  let segment=(*segments)[k];
  if segment.origin_gain.w<0.002{continue;}
  let length_w=segment.direction_length.w;
  let ray_w=segment.direction_length.xyz;
  let local_rel=rel-segment.origin_gain.xyz;
  let rel_e=ellipsoid_vector(local_rel,ratio);
  let ray_e=ellipsoid_vector(ray_w,ratio);
  let speed=max(length(ray_e),1e-6);
  let unit=ray_e/speed;
  let mid=dot(rel_e,unit);
  let off=rel_e-unit*mid;
  let impact=dot(off,off)/(c.w*c.w);
  if impact>=1.0{continue;}
  let half=sqrt(max(0.0,1.0-impact))*c.w;
  let a=max(0.0,mid-half);let b=min(length_w*speed,mid+half);
  if b<=a{continue;}
  // Exact integral for each straight segment of the warped ray. Correct
  // its coordinate-space length back to physical travel in the medium.
  // Each cloud has a separate condensation floor in recipe coordinates.
  let sample_fraction=clamp((a+b)*0.5/max(length_w*speed,1e-4),0.0,1.0);
  let physical_sample=eye+dir*(range.x+(f32(k)+sample_fraction)*step_size);
  let height=dot(physical_sample,dna.up.xyz)-props(index).y;
  let stage=props(index).w;
  let raw=segment.origin_gain.w;
  // Different decay stages: strong cells retain cores, dissipating ones
  // open additional holes. The mask is coherent across overlapping lobes.
  let eroded=max(0.0,(raw-0.24*stage)/max(1.0-0.24*stage,0.01));
  let gain=eroded*smoothstep(-18.0,32.0,height);
  let tau=fraction*peak*DENSITY_SCALE*c.w*gain*step_size/max(length_w*speed*ray_scale,1e-4)
      *compact_integral(impact,(a-mid)/c.w,(b-mid)/c.w);
  if tau<=1e-5{continue;}
  let f=clamp(0.5/(1.0+0.35*tau),0.12,0.5);
  let local=ray_w*(mix(a,b,f)/speed)-local_rel;
  // Approximate solar attenuation in the deformed local coordinates.
  // The shared coarse shadow cache is still valid as a low-frequency
  // approximation; the local kernel now supplies irregular billow shading.
  let light=lighting(index,local,c.w,peak*gain,cloud.sun.xyz,direct,ambient,phase);
  (*bins)[k]+=vec4<f32>(light*tau,tau);
 }
}
struct SpanResult { radiance:vec3<f32>, trans:f32, hit:f32 }
fn integrate_span(eye:vec3<f32>,dir:vec3<f32>,range:vec2<f32>,ray_scale:f32,
 direct:vec3<f32>,ambient:vec3<f32>,phase:vec2<f32>)->SpanResult{
 let step_size=(range.y-range.x)/f32(SLICES);
 var bins:array<vec4<f32>,24>;
 let focal=0.25*max(f32(cloud.viewport.z)/max(cloud.view_from_clip[0].x,1e-5),
                   f32(cloud.viewport.w)/max(cloud.view_from_clip[1].y,1e-5));
 // Sample the continuous deformation once per ray boundary, not once per
 // lobe. Adjacent intervals share their endpoints, so there are no gaps.
 // Filtering depends on projected texel size, never on a frame seed.
 let footprint=max(1.0,(range.x+range.y)*0.5/max(focal,1.0));
 var segments:array<WarpedSegment,24>;
 var previous=turbulence(eye+dir*range.x,footprint);
 for(var k=0u;k<SLICES;k+=1u){
  let a=range.x+f32(k)*step_size;
  let next=turbulence(eye+dir*(a+step_size),footprint);
  let origin=dir*a+previous.xyz;
  let delta=dir*step_size+next.xyz-previous.xyz;
  let len=max(length(delta),1e-4);
  segments[k]=WarpedSegment(vec4<f32>(origin,0.5*(previous.w+next.w)),
     vec4<f32>(delta/len,len));
  previous=next;
 }
 for(var tile=0u;tile<TILES;tile+=1u){
  let tb=tile_bound(tile);
  let ts=ball_span(tb.xyz-eye,tb.w+WARP_BOUND,dir);
  if min(ts.y,range.y)<=max(ts.x,range.x){continue;}
  for(var j=0u;j<PER_TILE;j+=1u){
   let g=tile*PER_TILE+j;
   let interval=cloud_span(g,eye,dir,range);
   if interval.y<=interval.x{continue;}
   let group=group_bound(g);let rel=group.xyz-eye;
   let pixels=group.w*focal/max(length(rel)-group.w,1.0);
   let detail=smoothstep(2.0,10.0,pixels);
   if detail<1.0{add_lobe(FINE+g,1.0-detail,eye,dir,range,step_size,ray_scale,direct,ambient,phase,&segments,&bins);}
   if detail>0.0{
    for(var l=0u;l<CHILDREN;l+=1u){
     add_lobe(g*CHILDREN+l,detail,eye,dir,range,step_size,ray_scale,direct,ambient,phase,&segments,&bins);
    }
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

 return SpanResult(radiance,trans,hit);
}
@fragment
fn march_clouds(input:FullscreenVertexOutput)->Fragment{
 let p_view=view_ray(input.uv);
 let physical_dir=normalize((cloud.planet_from_view*vec4<f32>(p_view,0.0)).xyz);
 let recipe_dir=recipe_vector(physical_dir);
 let ray_scale=max(length(recipe_dir),1e-6);
 let dir=recipe_dir/ray_scale;
 let orbital=orbital_cloud_weight();
 var depth=NO_OCCLUDER;
 if orbital<1.0{depth=scene_view_depth(input.uv);}
 let clear=Fragment(vec4<f32>(0.0),vec2<f32>(0.0,depth));
 let eye=cloud.eye.xyz-cloud.wind_offset.xyz-dna.base.xyz;
 var range=ball_span(dna.root.xyz-eye,dna.root.w+WARP_BOUND,dir);
 range.x=max(range.x,0.0);
 range.y=min(range.y,depth*ray_scale/max(-p_view.z,1e-5));
 let line=sphere_line(cloud.eye.xyz,cloud.eye.w,physical_dir);
 let ground=sphere_span(line,cloud.radii.y);
 if ground.x>0.0{range.y=min(range.y,ground.x*ray_scale);}
 if range.y<=range.x{return clear;}
 let root=dna.base.xyz+dna.root.xyz+cloud.wind_offset.xyz;
 let r=length(root);let zenith=dot(root/r,cloud.sun.xyz);
 let horizon=-sqrt(max((r-cloud.radii.x)*(r+cloud.radii.x),0.0))/r;
 let daylight=smoothstep(horizon-0.0047,horizon+0.0047,zenith);
 let sky=smoothstep(horizon-0.13,0.27,zenith);
 let ambient=cloud.sunlight.rgb*mix(vec3<f32>(0.003,0.004,0.006),vec3<f32>(0.023,0.026,0.032),sky);
 let direct=cloud.sunlight.rgb*air_transmission(r,max(zenith,horizon))*daylight;
 let cosine=dot(physical_dir,cloud.sun.xyz);
 let phase=vec2<f32>(0.47*hg(cosine,0.72)+0.29*hg(cosine,0.88)+0.18*hg(cosine,-0.42)+0.00478,0.34*hg(cosine,0.43));
 // Two-level spatial rejection: only examine eight clouds in hit tiles.
 // A bounded interval list avoids a 160-entry per-fragment scratch array.
 // On overflow merge the entire candidate range conservatively.
 var spans:array<vec2<f32>,24>;
 var count=0u;var overflow=false;
 var union_range=vec2<f32>(range.y,range.x);
 for(var tile=0u;tile<TILES;tile+=1u){
  let tb=tile_bound(tile);
  let ts=ball_span(tb.xyz-eye,tb.w+WARP_BOUND,dir);
  if min(ts.y,range.y)<=max(ts.x,range.x){continue;}
  for(var j=0u;j<PER_TILE;j+=1u){
   let g=tile*PER_TILE+j;
   let h=cloud_span(g,eye,dir,range);
   if h.y<=h.x{continue;}
   union_range=vec2<f32>(min(union_range.x,h.x),max(union_range.y,h.y));
   if count>=24u{overflow=true;continue;}
   var i=count;
   while i>0u{
    if spans[i-1u].x<=h.x{break;}
    spans[i]=spans[i-1u];i-=1u;
   }
   spans[i]=h;count+=1u;
  }
 }
 if count==0u{return clear;}
 if overflow{spans[0]=union_range;count=1u;}
 var trans=1.0;var radiance=vec3<f32>(0.0);var hit=0.0;
 var i=0u;
 while i<count{
  var span=spans[i];i+=1u;
  while i<count{
   if spans[i].x>span.y{break;}
   span.y=max(span.y,spans[i].y);i+=1u;
  }
  let part=integrate_span(eye,dir,span,ray_scale,direct,ambient,phase);
  radiance+=trans*part.radiance;
  hit+=trans*part.hit;
  trans*=part.trans;
  if trans<0.008{break;}
 }
 let alpha=1.0-trans;
 if alpha<0.001{return clear;}
 hit/=alpha*ray_scale;
 let color=aerial_perspective(line,physical_dir,hit,radiance/alpha);
 return Fragment(vec4<f32>(color*alpha,alpha),vec2<f32>(hit*-p_view.z,depth));
}
