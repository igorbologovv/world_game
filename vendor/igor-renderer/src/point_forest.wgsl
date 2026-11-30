struct Params { origin:vec4<f32>, forward:vec4<f32>, right:vec4<f32>, up:vec4<f32>, screen:vec4<f32>, flags:vec4<u32>, wind:vec4<f32>, sun:vec4<f32>, shadow0:vec4<f32>, shadow1:vec4<f32>, lighting:vec4<f32>, atmosphere:vec4<f32>, clip:mat4x4<f32>, }

struct Block { lo:vec3<f32>,start:u32,hi:vec3<f32>,count:u32 }
@group(0) @binding(0) var<uniform> p:Params;
@group(0) @binding(1) var<storage,read> points:array<u32>;
@group(0) @binding(2) var<storage,read> blocks:array<Block>;
@group(0) @binding(3) var<storage,read> palette:array<u32>;
@group(0) @binding(4) var<storage,read_write> pixels:array<atomic<u32>>;
@group(0) @binding(5) var result:texture_storage_2d<rgba8unorm,write>;
@group(0) @binding(7) var<storage,read_write> sun_depth:array<atomic<u32>>;
@group(0) @binding(8) var depth_out:texture_storage_2d<r32float,write>;
const SHADOW_RES:u32=1024u;
const SHADOW_AREA:u32=SHADOW_RES*SHADOW_RES;
const EMPTY:u32=0xffffffffu;
const SHAPE_BITS:u32=31u;
// Camera depth carries five metadata bits when masks are enabled. The
// positive f32 bit ordering is preserved except within a 32-ULP bucket.
fn camera_depth(key:u32)->f32{
 return bitcast<f32>(select(key,key&~SHAPE_BITS,p.lighting.z>0.5&&key!=EMPTY));
}
fn dims()->vec2<u32>{return vec2<u32>(p.screen.xy);}
fn padded()->vec2<u32>{return dims()+vec2<u32>(2u*p.flags.z);}
fn count()->u32{return padded().x*padded().y;}
fn index(q:vec2<u32>)->u32{return q.x+q.y*padded().x;}
// The footprint is purely a pixel mask derived from average sample
// spacing. For one common spacing, nearer centers have >= radius of
// farther centers. Thus center depth reduction remains exact even
// with dynamic footprints (including ties).
fn footprint(depth:u32)->i32{
    if depth==EMPTY{return -1;}
    if p.flags.w==0u{return i32(p.flags.z);}
    return i32(p.flags.z);
}
fn visible(b:Block)->bool{
    let c=(b.lo+b.hi)*0.5-p.origin.xyz;
    let e=(b.hi-b.lo)*0.5+vec3<f32>(0.0001);
    let z=dot(c,p.forward.xyz);
    if z+dot(e,abs(p.forward.xyz))<=0.05{return false;}
    let sx=(p.screen.x*0.5+f32(p.flags.z)+2.0)/p.screen.z;
    let sy=(p.screen.y*0.5+f32(p.flags.z)+2.0)/p.screen.z;
    let left=p.right.xyz+p.forward.xyz*sx;
    let right=-p.right.xyz+p.forward.xyz*sx;
    let top=p.up.xyz+p.forward.xyz*sy;
    let bottom=-p.up.xyz+p.forward.xyz*sy;
    return dot(c,left)+dot(e,abs(left))>=0.0&&dot(c,right)+dot(e,abs(right))>=0.0
        &&dot(c,top)+dot(e,abs(top))>=0.0&&dot(c,bottom)+dot(e,abs(bottom))>=0.0;
}
@compute @workgroup_size(8,8)
fn clear(@builtin(global_invocation_id) id:vec3<u32>){
    if any(id.xy>=padded()){return;}
    let i=index(id.xy);atomicStore(&pixels[i],EMPTY);atomicStore(&pixels[count()+i],EMPTY);
    if i==0u{atomicStore(&pixels[count()*2u],0u);atomicStore(&pixels[count()*2u+1u],0u);atomicStore(&pixels[count()*2u+2u],0u);atomicStore(&pixels[count()*2u+3u],0u);}
}
// Max-depth hierarchy over the padded center buffer. EMPTY propagates,
// so a hole never becomes an occluder. Strict depth comparisons preserve ties.
fn fine_dims()->vec2<u32>{return (padded()+3u)/4u;}
fn coarse_dims()->vec2<u32>{return (padded()+15u)/16u;}
fn fine_base()->u32{return count()*2u+4u;}
fn coarse_base()->u32{return fine_base()+fine_dims().x*fine_dims().y;}
@compute @workgroup_size(8,8)
fn hiz_fine(@builtin(global_invocation_id) id:vec3<u32>){
 if any(id.xy>=fine_dims()){return;}
 var d=0u;
 for(var y=0u;y<4u;y++){for(var x=0u;x<4u;x++){
  let q=id.xy*4u+vec2<u32>(x,y);
  if all(q<padded()){d=max(d,atomicLoad(&pixels[index(q)]));}
 }}
 atomicStore(&pixels[fine_base()+id.x+id.y*fine_dims().x],d);
}
@compute @workgroup_size(8,8)
fn hiz_coarse(@builtin(global_invocation_id) id:vec3<u32>){
 if any(id.xy>=coarse_dims()){return;}
 var d=0u;
 for(var y=0u;y<4u;y++){for(var x=0u;x<4u;x++){
  let q=id.xy*4u+vec2<u32>(x,y);
  if all(q<fine_dims()){d=max(d,atomicLoad(&pixels[fine_base()+q.x+q.y*fine_dims().x]));}
 }}
 atomicStore(&pixels[coarse_base()+id.x+id.y*coarse_dims().x],d);
}
fn near_depth(b:Block)->f32{
 let c=(b.lo+b.hi)*0.5-p.origin.xyz;
 let e=(b.hi-b.lo)*0.5;
 return dot(c,p.forward.xyz)-dot(e,abs(p.forward.xyz));
}
fn depth_band(b:Block)->u32{
 return u32(clamp(floor((near_depth(b)-p.origin.w)/max(p.forward.w,0.0001)*4.0),0.0,3.0));
}
fn covered(b:Block)->bool{
 let near=near_depth(b);
 // Fail open at the near plane or if floating point error could change a tie.
 if near<=0.051{return false;}
 let margin=0.0001*max(1.0,abs(near));
 let key=bitcast<u32>(max(0.05,near-margin));
 var lo=vec2<f32>(1e30);var hi=vec2<f32>(-1e30);
 for(var k=0u;k<8u;k++){
  let q=vec3<f32>(select(b.lo.x,b.hi.x,(k&1u)!=0u),select(b.lo.y,b.hi.y,(k&2u)!=0u),select(b.lo.z,b.hi.z,(k&4u)!=0u))-p.origin.xyz;
  let z=dot(q,p.forward.xyz);
  if z<=0.05{return false;}
  let xy=projected_pixel(q+p.origin.xyz);
  lo=min(lo,xy);hi=max(hi,xy);
 }
 // Bounding rectangle of projected centers, including the baseline's padding.
 let upper=vec2<f32>(padded()-1u);
 let halo=f32(p.flags.z)+1.0;
 let a=vec2<u32>(clamp(floor(lo-halo),vec2<f32>(0.0),upper));
 let e=vec2<u32>(clamp(ceil(hi+halo),vec2<f32>(0.0),upper));
 let ca=a/16u;let ce=e/16u;
 // Bound cost for large blocks. Failure means render, never discard.
 if (ce.x-ca.x+1u)*(ce.y-ca.y+1u)>64u{return false;}
 for(var y=ca.y;y<=ce.y;y++){for(var x=ca.x;x<=ce.x;x++){
  let d=atomicLoad(&pixels[coarse_base()+x+y*coarse_dims().x]);
  if d<key{continue;}
  let fa=max(a/4u,vec2<u32>(x,y)*4u);
  let fe=min(e/4u,vec2<u32>(x,y)*4u+3u);
  for(var fy=fa.y;fy<=fe.y;fy++){for(var fx=fa.x;fx<=fe.x;fx++){
   let v=atomicLoad(&pixels[fine_base()+fx+fy*fine_dims().x]);
   if v>=key{return false;}
  }}
 }}
 return true;
}
// One job per visible instance; one group per 512-point block.
// Jobs carry world AABBs and instance transform; points remain model-local.
struct Job { origin_scale:vec4<f32>, lo:vec3<f32>, first:u32, hi:vec3<f32>, n:u32, turn:u32, stride:u32, band:u32, pad:u32, wind:vec4<f32>, rotation:vec4<f32>, range_starts:vec4<u32>, range_ends:vec4<u32> }
@group(0) @binding(6) var<storage,read> jobs:array<Job>;
fn job_block_index(job:Job,i:u32)->u32{
 if i<job.range_ends.x{return job.range_starts.x+i;}
 if i<job.range_ends.y{return job.range_starts.y+i-job.range_ends.x;}
 if i<job.range_ends.z{return job.range_starts.z+i-job.range_ends.y;}
 return job.range_starts.w+i-job.range_ends.z;
}
fn rotate_point(q:vec3<f32>,rotation:vec4<f32>)->vec3<f32>{
 let t=2.0*cross(rotation.xyz,q);
 return q+rotation.w*t+cross(rotation.xyz,t);
}
fn world_point(q:vec3<f32>,job:Job)->vec3<f32>{
 return rotate_point(q,job.rotation)*job.origin_scale.w+job.origin_scale.xyz;
}
fn world_bounds(b:Block,job:Job)->Block{
 let c=world_point((b.lo+b.hi)*0.5,job);
 let e=(b.hi-b.lo)*0.5*job.origin_scale.w;
 let extent=abs(rotate_point(vec3<f32>(e.x,0.0,0.0),job.rotation))
           +abs(rotate_point(vec3<f32>(0.0,e.y,0.0),job.rotation))
           +abs(rotate_point(vec3<f32>(0.0,0.0,e.z),job.rotation));
 return Block(c-extent,b.start,c+extent,b.count);
}
fn projected_pixel(world:vec3<f32>)->vec2<f32>{
 let clip=p.clip*vec4<f32>(world,1.0);
 return (clip.xy/clip.w*vec2<f32>(0.5,-0.5)+0.5)*p.screen.xy+f32(p.flags.z);
}
// Cheap continuous periodic wave, with no per-point trig or noise hash.
fn breeze_wave(x:f32)->f32{
 let a=1.0-abs(fract(x)*2.0-1.0);
 return 2.0*a*a*(3.0-2.0*a)-1.0;
}
fn deform_wind(rest:vec3<f32>,point_word:u32,job:Job)->vec3<f32>{
 if all(job.wind.xy==vec2<f32>(0.0))&&job.wind.w==0.0{return rest;}
 let center=(job.lo+job.hi)*0.5;
 let extent=max((job.hi-job.lo)*0.5,vec3<f32>(0.05));
 let h=clamp((rest.y-job.lo.y)/(2.0*extent.y),0.0,1.0);
 let offset=rest-center;
 let q=offset.xz/extent.xz;
 let radial=clamp(max(abs(q.x),abs(q.y)),0.0,1.0);
 let flexible=h*h*radial*radial;
 // Continuous bending field shared by wood and leaves. The trunk axis
 // is nearly rigid; the upper, outer branches bend more.
 let bend=job.wind.xy*(0.025*h*h+0.975*flexible);
 var flutter=0.0;
 var vertical=0.0;
 if job.wind.w>0.0{
  let color=unpack4x8unorm(palette[select(((job.pad>>16u)&127u)*256u,0u,p.lighting.w>3.5)+(point_word>>24u)]).rgb;
  // A color proxy, not semantic material data. Green and cyan foliage
  // receives more flutter; brown/grey wood mostly follows coherent bend.
  let leaf=clamp((min(color.g, max(color.g,color.b)*0.9)-color.r-0.025)*9.0,0.0,1.0);
  let mask=h*radial*(0.12+0.88*leaf);
  let phase=job.wind.z+dot(offset,vec3<f32>(1.8,2.3,1.4));
  let wave=0.70*breeze_wave(phase)+0.30*breeze_wave(phase*1.73+offset.z*0.65);
  flutter=job.wind.w*mask*wave;
  vertical=job.wind.w*mask*0.28*breeze_wave(phase*1.17+0.23);
 }
 let side=vec2<f32>(-p.wind.y,p.wind.x);
 let d=bend+side*flutter;
 return rest+vec3<f32>(d.x,vertical,d.y);
}
var<workgroup> chosen:Block;
var<workgroup> local_block:Block;
var<workgroup> active_block:u32;
// Each workgroup covers a dense block of up to 512 samples. A compact
// segment table maps sample IDs to neighboring surface recipes.
var<workgroup> recipe_segments:array<vec3<u32>,512>;
var<workgroup> recipe_segment_count:u32;
fn load_recipe_segments(b:Block,lane:u32){
 let n=points[b.start];
 if lane==0u{recipe_segment_count=n;}
 for(var i=lane;i<n;i+=128u){
  let at=b.start+1u+i*3u;
  recipe_segments[i]=vec3<u32>(points[at],points[at+1u],points[at+2u]);
 }
}
struct Material{factor:vec4<f32>,base:vec4<u32>,normal:vec4<u32>,params:vec4<f32>}
@group(0) @binding(9) var<storage,read> materials:array<Material>;
@group(0) @binding(10) var atlas:texture_2d_array<f32>;
@group(0) @binding(11) var atlas_sampler:sampler;
@group(0) @binding(12) var<storage,read> alpha_masks:array<u32>;
fn wrap_uv(t:f32,mode:u32)->f32{
 if mode==1u{return clamp(t,0.0,1.0);}
 if mode==2u{return 1.0-abs(fract(t*0.5)*2.0-1.0);}
 return fract(t);
}
// Mode 4 segment offsets address the shared descriptor tail of binding 3.
// Old modes keep their page-local descriptors and unchanged sampling math.
fn recipe_word(i:u32)->u32{
 if p.lighting.w>3.5{return palette[i];}
 return points[i];
}
fn recipe_uv(d:u32,b:vec2<f32>)->vec2<f32>{
 let uv0=bitcast<vec2<f32>>(vec2<u32>(recipe_word(d+14u),recipe_word(d+15u)));
 let uv1=bitcast<vec2<f32>>(vec2<u32>(recipe_word(d+16u),recipe_word(d+17u)));
 let uv2=bitcast<vec2<f32>>(vec2<u32>(recipe_word(d+18u),recipe_word(d+19u)));
 return uv0+uv1*b.x+uv2*b.y;
}
fn texel_color(d:u32,b:vec2<f32>)->vec4<f32>{
 let m=materials[recipe_word(d+13u)];
 if m.base.x==0u{return m.factor;}
 let uv=recipe_uv(d,b);
 let w=vec2<f32>(wrap_uv(uv.x,(m.base.w>>16u)&3u),wrap_uv(uv.y,(m.base.w>>18u)&3u));
 let size=vec2<f32>(f32(m.base.z&65535u),f32(m.base.z>>16u));
 let origin=vec2<f32>(f32(m.base.y&65535u),f32(m.base.y>>16u));
 return m.factor*textureSampleLevel(atlas,atlas_sampler,(origin+w*size)/vec2<f32>(textureDimensions(atlas)),i32(m.base.w&65535u),0.0);
}
fn mask_coverage(d:u32,b:vec2<f32>)->bool{
 let mat_id=recipe_word(d+13u);
 let offset=alpha_masks[1u+mat_id];
 if offset==0xffffffffu{return true;}
 if offset==0xfffffffeu{return false;}
 let m=materials[mat_id];
 let uv=recipe_uv(d,b);
 let w=vec2<f32>(wrap_uv(uv.x,(m.base.w>>16u)&3u),wrap_uv(uv.y,(m.base.w>>18u)&3u));
 let res=alpha_masks[0];
 let xy=min(vec2<u32>(w*f32(res)),vec2<u32>(res-1u));
 let bit=xy.x+xy.y*res;
 return ((alpha_masks[offset+(bit>>5u)]>>(bit&31u))&1u)!=0u;
}
fn detailed_rgb(d:u32,b:vec2<f32>)->vec3<f32>{
 let color=texel_color(d,b);
 return pow(clamp(color.rgb*bitcast<f32>(recipe_word(d+20u)),vec3<f32>(0.0),vec3<f32>(1.0)),vec3<f32>(1.0/2.2));
}
struct LocalSample{pos:vec3<f32>,word:u32,rgb:vec3<f32>,valid:bool,descriptor:u32,bary:vec2<f32>,seed:u32}
fn local_sample(b:Block,j:u32)->LocalSample{
 if p.lighting.w>0.5{
  // The common one-segment case needs no search. Binary search bounds
  // lookup to nine iterations even for a block of tiny sampling domains.
  var lo=0u;var hi=recipe_segment_count;
  loop{
   if lo>=hi{break;}
   let mid=(lo+hi)/2u;
   if j<recipe_segments[mid].z{hi=mid;}else{lo=mid+1u;}
  }
  let seg=recipe_segments[lo];
  var first=0u;if lo>0u{first=recipe_segments[lo-1u].z;}
  let id=seg.y+j-first;
  let d=seg.x;
  let a=bitcast<vec3<f32>>(vec3<u32>(recipe_word(d),recipe_word(d+1u),recipe_word(d+2u)));
  let e1=bitcast<vec3<f32>>(vec3<u32>(recipe_word(d+3u),recipe_word(d+4u),recipe_word(d+5u)));
  let e2=bitcast<vec3<f32>>(vec3<u32>(recipe_word(d+6u),recipe_word(d+7u),recipe_word(d+8u)));
  let seq=id*0x9e3779b9u+recipe_word(d+9u);
  let k=((seq>>16u)*recipe_word(d+12u))>>16u;
  let word=recipe_word(d+select(13u,21u,p.lighting.w>1.5)+(k>>1u));
  let entry=(word>>((k&1u)*16u))&65535u;
  let cell=entry&255u;
  let u=f32((id*0xab0e9b2du+recipe_word(d+10u))>>8u)/16777216.0;
  let v=f32((id*0x8cb92ba7u+recipe_word(d+11u))>>8u)/16777216.0;
  var uv=(vec2<f32>(f32(cell&7u),f32(cell>>3u))+vec2<f32>(u,v))*0.125;
  if uv.x+uv.y>1.0{uv=vec2<f32>(1.0)-uv;}
  let pos=a+e1*uv.x+e2*uv.y;
  if p.lighting.w>2.5{
   return LocalSample(pos,(entry>>8u)<<24u,vec3<f32>(0.0),mask_coverage(d,uv),d,uv,seq);
  }
  if p.lighting.w>1.5{
   let color=texel_color(d,uv);
   let valid=color.a>=materials[recipe_word(d+13u)].params.x;
   let rgb=pow(clamp(color.rgb*bitcast<f32>(recipe_word(d+20u)),vec3<f32>(0.0),vec3<f32>(1.0)),vec3<f32>(1.0/2.2));
   return LocalSample(pos,(entry>>8u)<<24u,rgb,valid,d,uv,seq);
  }
  return LocalSample(pos,(entry>>8u)<<24u,vec3<f32>(0.0),true,d,uv,seq);
 }
 let pt=points[b.start+j];
 let q=vec3<f32>(f32(pt&255u),f32((pt>>8u)&255u),f32((pt>>16u)&255u))/255.0;
 return LocalSample(b.lo+q*(b.hi-b.lo),pt,vec3<f32>(0.0),true,0u,vec2<f32>(0.0),0u);
}
fn sun_right()->vec3<f32>{return normalize(cross(vec3<f32>(0.0,1.0,0.0),p.sun.xyz));}
fn sun_up()->vec3<f32>{return cross(p.sun.xyz,sun_right());}
fn sun_region(cascade:u32)->vec4<f32>{return select(p.shadow0,p.shadow1,cascade==1u);}
fn sun_projection(world:vec3<f32>,cascade:u32)->vec3<f32>{
 let region=sun_region(cascade);let rel=world-region.xyz;
 return vec3<f32>(vec2<f32>(dot(rel,sun_right()),dot(rel,sun_up()))/region.w+0.5,2048.0-dot(rel,p.sun.xyz));
}
@compute @workgroup_size(8,8)
fn shadow_clear(@builtin(global_invocation_id) id:vec3<u32>){
 if any(id.xy>=vec2<u32>(SHADOW_RES)){return;}
 let i=id.x+id.y*SHADOW_RES;
 atomicStore(&sun_depth[i],EMPTY);atomicStore(&sun_depth[i+SHADOW_AREA],EMPTY);
}
@compute @workgroup_size(128)
fn shadow_paint(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_index) lane:u32){
 let job=jobs[p.flags.x+g.y];
 if g.x>=job.n{return;}
 if lane==0u{
  local_block=blocks[job_block_index(job,g.x)];
  let bounds=world_bounds(local_block,job);
  let margin=vec3<f32>(abs(job.wind.x)+job.wind.w,job.wind.w*0.28,abs(job.wind.y)+job.wind.w);
  let lo=bounds.lo-margin;let hi=bounds.hi+margin;
  let region=sun_region(job.band);let c=(lo+hi)*0.5-region.xyz;let e=(hi-lo)*0.5;
  let r=sun_right();let u=sun_up();
  active_block=select(0u,1u,abs(dot(c,r))<=region.w*0.5+dot(e,abs(r))&&abs(dot(c,u))<=region.w*0.5+dot(e,abs(u)));
 }
 workgroupBarrier();
 if active_block==0u{return;}
 if p.lighting.w>0.5{load_recipe_segments(local_block,lane);workgroupBarrier();}
 let n=local_block.count&0x7fffffffu;
 for(var j=lane;j<n;j+=128u){
  let sample_point=local_sample(local_block,j);if !sample_point.valid{continue;}let pt=sample_point.word;
  let rest=world_point(sample_point.pos,job);
  let s=sun_projection(deform_wind(rest,pt,job),job.band);
  if any(s.xy<vec2<f32>(0.0))||any(s.xy>=vec2<f32>(1.0))||s.z<=0.0{continue;}
  let xy=vec2<u32>(s.xy*f32(SHADOW_RES));
  atomicMin(&sun_depth[job.band*SHADOW_AREA+xy.x+xy.y*SHADOW_RES],bitcast<u32>(s.z));
 }
}
fn shape_hash(x:u32)->u32{
 var h=x;
 h=(h^(h>>16u))*0x7feb352du;
 h=(h^(h>>15u))*0x846ca68bu;
 return h^(h>>16u);
}
// 1..16 are four dense organic foliage masks in four rotations.
// 17..28 are three elongated wood kernels in four screen-axis directions.
// Tree yaw and camera orientation determine the trunk axis; branch-like
// slant variations are deterministic, not frame-random.
fn splat_shape(s:LocalSample,job:Job)->u32{
 let h=shape_hash(s.seed^job.turn);
 let m=materials[recipe_word(s.descriptor+13u)];
 let c=unpack4x8unorm(palette[s.word>>24u]).rgb;
 let foliage=m.params.x>=0.0||(c.g>c.r*1.12&&c.g>c.b*0.92);
 if foliage{return 1u+(h&15u);}
 let up=rotate_point(vec3<f32>(0.0,1.0,0.0),job.rotation);
 let screen_axis=vec2<f32>(dot(up,p.right.xyz),-dot(up,p.up.xyz));
 let a=abs(screen_axis);
 var axis=2u;
 if a.x>2.41421356*a.y{axis=0u;}
 else if a.y<=2.41421356*a.x&&dot(a,a)>0.00001{
  axis=select(3u,1u,screen_axis.x*screen_axis.y>=0.0);
 }
 // Wood has a main axis; a minority of strokes are oblique, representing
 // branch-like detail. This is not a semantic branch/trunk classifier.
 let variant=(h>>5u)%3u;
 if variant==2u{axis=(axis+select(3u,1u,(h&16u)!=0u))&3u;}
 return 17u+variant*4u+axis;
}
fn paint(g:vec3<u32>,lane:u32,color_pass:bool,band:u32){
 let job=jobs[p.flags.x+g.y];
 if job.n==0u||g.x>=job.n{return;}
 let enabled=p.up.w>0.5;
 if enabled&&!color_pass&&job.band!=band{return;}
 if lane==0u{
  var b=blocks[job_block_index(job,g.x)];local_block=b;b.count=b.count&0x7fffffffu;
  chosen=world_bounds(b,job);
  // Use swept bounds for visibility only, never for point decoding.
  let margin=vec3<f32>(abs(job.wind.x)+job.wind.w,job.wind.w*0.28,abs(job.wind.y)+job.wind.w);
  let swept=Block(chosen.lo-margin,chosen.start,chosen.hi+margin,chosen.count);
  active_block=select(0u,1u,visible(swept));
  let seed_pass=(p.flags.y&4u)!=0u&&!color_pass;
  if active_block!=0u&&enabled&&!seed_pass&&(color_pass||band>0u||(p.flags.y&2u)!=0u)&&covered(swept){
   if !color_pass{atomicAdd(&pixels[count()*2u+2u],1u);atomicAdd(&pixels[count()*2u+3u],(b.count+job.stride-1u)/job.stride);}
   active_block=0u;
  }
  if active_block!=0u&&!color_pass{
   atomicAdd(&pixels[count()*2u],1u);atomicAdd(&pixels[count()*2u+1u],(b.count+job.stride-1u)/job.stride);
  }
 }
 workgroupBarrier();
 if active_block==0u{return;}
 if p.lighting.w>0.5{load_recipe_segments(local_block,lane);workgroupBarrier();}
 for(var j=lane*job.stride;j<chosen.count;j+=128u*job.stride){
  let sample_point=local_sample(local_block,j);if !sample_point.valid{continue;}let pt=sample_point.word;
  let local_pos=sample_point.pos;
  let rest=world_point(local_pos,job);
  let world=deform_wind(rest,pt,job);
  let rel=world-p.origin.xyz;let z=dot(rel,p.forward.xyz);
  if z<=0.05{continue;}
  let xy=projected_pixel(world);
  if any(xy<vec2<f32>(0.0))||any(xy>=vec2<f32>(padded())){continue;}
  let at=index(vec2<u32>(xy));
  var key=bitcast<u32>(z);
  if p.lighting.z>0.5{key=(key&~SHAPE_BITS)|splat_shape(sample_point,job);}
  if color_pass{if atomicLoad(&pixels[at])==key{
   // job.pad: tree ID in low 16 bits and model ID in next 7.
   let shell=select(0u,0x80000000u,(local_block.count&0x80000000u)!=0u&&job.band>=1u);
   if p.lighting.w>1.5{
    var color=sample_point.rgb;
    // Same mask in all passes: no second alpha rejection after depth wins.
    if p.lighting.w>2.5{color=detailed_rgb(sample_point.descriptor,sample_point.bary);}
    let c=vec3<u32>(round(color*vec3<f32>(31.0,63.0,31.0)));
    let rgb=c.x|(c.y<<5u)|(c.z<<11u);
    atomicMin(&pixels[count()+at],((job.pad&65535u)<<16u)|rgb);
   }else{atomicMin(&pixels[count()+at],(job.pad<<8u)|(pt>>24u)|shell);}
  }}
  else{atomicMin(&pixels[at],key);}
 }
}
@compute @workgroup_size(128)
fn depth(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_index) lane:u32){paint(g,lane,false,0u);}
@compute @workgroup_size(128)
fn depth1(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_index) lane:u32){paint(g,lane,false,1u);}
@compute @workgroup_size(128)
fn depth2(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_index) lane:u32){paint(g,lane,false,2u);}
@compute @workgroup_size(128)
fn depth3(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_index) lane:u32){paint(g,lane,false,3u);}
@compute @workgroup_size(128)
fn owner(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_index) lane:u32){paint(g,lane,true,0u);}
// The owner stores palette index, instance identity, model identity and shell bit.
// All pages bind the same global palette, so resolve can read any owner.
fn owner_tree(o:u32)->u32{return select((o>>8u)&65535u,o>>16u,p.lighting.w>1.5);}
fn owner_rgb(o:u32)->vec3<f32>{
 if p.lighting.w>1.5{return vec3<f32>(f32(o&31u)/31.0,f32((o>>5u)&63u)/63.0,f32((o>>11u)&31u)/31.0);}
 return unpack4x8unorm(palette[((o>>24u)&127u)*256u+(o&255u)]).rgb;
}
struct Sample { d:u32, owner:u32 }
// Per-placement world spacing is uploaded into the existing visibility
// buffer after the Hi-Z arrays. No extra storage binding is needed.
fn sample_radius(s:Sample)->f32{
 if s.d==EMPTY||s.owner==EMPTY{return 0.0;}
 let base=coarse_base()+coarse_dims().x*coarse_dims().y;
 let spacing=bitcast<f32>(atomicLoad(&pixels[base+owner_tree(s.owner)]));
 let projected=spacing*p.screen.z/max(camera_depth(s.d),0.05);
 return clamp(projected*0.85,f32(p.flags.w),f32(p.flags.z));
}
const FOLIAGE_MASKS:array<u32,4>=array<u32,4>(0xc7ffeeu,0xeffdecu,0xcf7de6u,0x6ffde4u);
fn covers_pixel(s:Sample,radius:f32,offset:vec2<i32>)->bool{
 let d2=f32(dot(vec2<f32>(offset),vec2<f32>(offset)));
 // The center is always valid. Keep the original close-up one-pixel
 // footprint; irregular masks act only on enlarged adaptive splats.
 if d2==0.0{return true;}
 if p.lighting.z<0.5||radius<=1.35{return d2<=radius*radius+0.001;}
 let shape=s.d&SHAPE_BITS;
 if shape==0u{return d2<=radius*radius+0.001;}
 let q=vec2<f32>(offset)/max(radius,0.001);
 if shape<=16u{
  let id=shape-1u;
  // A dense asymmetric 5x5 mask, rotated in quarter-turns.
  var uv=q;
  switch (id&3u){
   case 1u:{uv=vec2<f32>(q.y,-q.x);}
   case 2u:{uv=-q;}
   case 3u:{uv=vec2<f32>(-q.y,q.x);}
   default:{}
  }
  if any(abs(uv)>vec2<f32>(1.0)){return false;}
  let cell=vec2<u32>(clamp(floor((uv*0.5+0.5)*5.0),vec2<f32>(0.0),vec2<f32>(4.0)));
  return ((FOLIAGE_MASKS[id>>2u]>>(cell.x+cell.y*5u))&1u)!=0u;
 }
 if shape>28u{return d2<=radius*radius+0.001;}
 let id=shape-17u;let axis=id&3u;let variant=id>>2u;
 // A long, slightly tapered wood stroke. Keep the major extent within
 // the maximum radius and enough minor width to avoid beaded trunks.
 var v=q;
 switch axis{
  case 0u:{v=vec2<f32>(q.y,q.x);}
  case 1u:{v=vec2<f32>(q.x-q.y,q.x+q.y)*0.70710678;}
  case 3u:{v=vec2<f32>(q.x+q.y,q.y-q.x)*0.70710678;}
  default:{}
 }
 let width=select(0.70,0.82,variant==1u)-0.12*abs(v.y);
 return abs(v.y)<=1.0&&abs(v.x)<=width;
}
fn sample_at(q:vec2<i32>)->Sample{
 if any(q<vec2<i32>(0))||any(q>=vec2<i32>(padded())){return Sample(EMPTY,EMPTY);}
 let i=index(vec2<u32>(q));return Sample(atomicLoad(&pixels[i]),atomicLoad(&pixels[count()+i]));
}
fn shell_sample(s:Sample)->bool{return p.lighting.w<1.5&&s.d!=EMPTY&&s.owner!=EMPTY&&(s.owner&0x80000000u)!=0u;}
// Interpolate only between two measured outer-shell points of the same tree.
// A bounded gap, depth agreement and color agreement prevent most false bridges.
// No synthetic samples feed Hi-Z or any subsequent reconstruction.
struct Bridge { z:f32, rgb:vec3<f32>, valid:bool }
fn bridge(q:vec2<i32>)->Bridge{
 var best=Bridge(1e30,vec3<f32>(0.0),false);
 let reach=i32(p.flags.w);
 var axes=array<vec2<i32>,4>(vec2<i32>(1,0),vec2<i32>(0,1),vec2<i32>(1,1),vec2<i32>(1,-1));
 for(var axis=0u;axis<4u;axis++){
  let dir=axes[axis];var a=Sample(EMPTY,EMPTY);var b=Sample(EMPTY,EMPTY);var da=0;var db=0;
  for(var k=1;k<=reach;k++){let v=sample_at(q-dir*k);if v.d!=EMPTY{a=v;da=k;break;}}
  if !shell_sample(a){continue;}
  for(var k=1;k<=reach;k++){let v=sample_at(q+dir*k);if v.d!=EMPTY{b=v;db=k;break;}}
  if !shell_sample(b)||owner_tree(a.owner)!=owner_tree(b.owner){continue;}
  if da+db>reach+1{continue;}
  let za=camera_depth(a.d);let zb=camera_depth(b.d);
  // Limit world-space separation as well as pixel separation.
  let span=f32(da+db)*length(vec2<f32>(dir))*min(za,zb)/p.screen.z;
  if abs(za-zb)>min(1.0,0.15+span*0.5)||span>2.0{continue;}
  let ca=owner_rgb(a.owner);let cb=owner_rgb(b.owner);
  if length(ca-cb)>0.40{continue;}
  let t=f32(da)/f32(da+db);let z=1.0/mix(1.0/za,1.0/zb,t);
  if z<best.z{best=Bridge(z,mix(ca,cb,t),true);}
 }
 return best;
}
@compute @workgroup_size(8,8)
fn resolve(@builtin(global_invocation_id) id:vec3<u32>){
    if any(id.xy>=dims()){return;}
    let r=i32(p.flags.z);let center=vec2<i32>(id.xy)+vec2<i32>(r);
    var z=EMPTY;var color=EMPTY;var winner_q=center;
    for(var y=-r;y<=r;y++){for(var x=-r;x<=r;x++){
        let s=sample_at(center+vec2<i32>(x,y));let d=s.d;
        if d==EMPTY||d>z||s.owner==EMPTY||!covers_pixel(s,sample_radius(s),vec2<i32>(x,y)){continue;}
        // Select nearest measured sample whose adaptive footprint covers pixel.
        if d<z||(d==z&&s.owner<color){z=d;color=s.owner;winner_q=center+vec2<i32>(x,y);}
    }}
    var rgb=vec3<f32>(0.545,0.702,0.831);
    if z!=EMPTY{rgb=owner_rgb(color);}
    finish_pixel(id.xy,center,z,rgb,color,winner_q);
}
// Soft shadows from actual point geometry. Near/far maps overlap and fade.
fn sun_tap(q:vec2<i32>,cascade:u32,z:f32,bias:f32)->f32{
 if any(q<vec2<i32>(0))||any(q>=vec2<i32>(i32(SHADOW_RES))){return 1.0;}
 let v=atomicLoad(&sun_depth[cascade*SHADOW_AREA+u32(q.x)+u32(q.y)*SHADOW_RES]);
 if v==EMPTY{return 1.0;}
 return select(0.0,1.0,z<=bitcast<f32>(v)+bias);
}
fn shadow_edge(s:vec3<f32>)->f32{
 let edge=min(min(s.x,s.y),min(1.0-s.x,1.0-s.y));
 return smoothstep(0.004,0.055,edge);
}
fn shadow_filtered(s:vec3<f32>,cascade:u32,ndotl:f32)->f32{
 let texel=sun_region(cascade).w/f32(SHADOW_RES);
 let bias=0.018+texel*(0.35+0.85*(1.0-clamp(ndotl,0.0,1.0)));
 let q=vec2<i32>(floor(s.xy*f32(SHADOW_RES)));
 var sum=0.0;
 for(var y=-1;y<=1;y++){for(var x=-1;x<=1;x++){
  sum+=sun_tap(q+vec2<i32>(x,y),cascade,s.z,bias);
 }}
 return sum/9.0;
}
fn shadow_visibility(world:vec3<f32>,ndotl:f32)->f32{
 if p.sun.w<0.5{return 1.0;}
 let a=sun_projection(world,0u);let wa=shadow_edge(a);
 if wa>=0.999{return shadow_filtered(a,0u,ndotl);}
 let b=sun_projection(world,1u);let wb=shadow_edge(b);
 var light=1.0;
 if wb>0.0{light=mix(1.0,shadow_filtered(b,1u,ndotl),wb);}
 if wa>0.0{light=mix(light,shadow_filtered(a,0u,ndotl),wa);}
 return light;
}
fn volume_visibility(world:vec3<f32>)->f32{
 let a=sun_projection(world,0u);let b=sun_projection(world,1u);
 let near=shadow_edge(a)>0.5;let s=select(b,a,near);let cascade=select(1u,0u,near);
 if shadow_edge(s)<=0.0{return 1.0;}
 return sun_tap(vec2<i32>(floor(s.xy*f32(SHADOW_RES))),cascade,s.z,0.04);
}
fn camera_ray(q:vec2<f32>)->vec3<f32>{
 let xy=(q-p.screen.xy*0.5-p.atmosphere.zw)/p.screen.z;
 return p.forward.xyz+p.right.xyz*xy.x-p.up.xyz*xy.y;
}
fn point_world(q:vec2<i32>,z:f32)->vec3<f32>{
 return p.origin.xyz+camera_ray(vec2<f32>(q)-f32(p.flags.z)+0.5)*z;
}
fn same_tree(s:Sample,owner_id:u32)->bool{
 return s.d!=EMPTY&&s.owner!=EMPTY&&owner_tree(s.owner)==owner_tree(owner_id);
}
fn surface_tangent(q:vec2<i32>,dir:vec2<i32>,z:f32,owner_id:u32)->vec4<f32>{
 let a=sample_at(q-dir);let b=sample_at(q+dir);
 let za=camera_depth(a.d);let zb=camera_depth(b.d);
 let limit=clamp(0.025+4.0*z/p.screen.z,0.04,0.65);
 let va=same_tree(a,owner_id)&&abs(za-z)<limit;
 let vb=same_tree(b,owner_id)&&abs(zb-z)<limit;
 let origin=point_world(q,z);
 if va&&(!vb||abs(za-z)<abs(zb-z)){return vec4<f32>(origin-point_world(q-dir,za),1.0);}
 if vb{return vec4<f32>(point_world(q+dir,zb)-origin,1.0);}
 return vec4<f32>(0.0);
}
fn surface_normal(q:vec2<i32>,z:f32,owner_id:u32)->vec4<f32>{
 if owner_id==EMPTY{return vec4<f32>(0.0,1.0,0.0,0.0);}
 let x=surface_tangent(q,vec2<i32>(1,0),z,owner_id);
 let y=surface_tangent(q,vec2<i32>(0,1),z,owner_id);
 let n=cross(x.xyz,y.xyz);let n2=dot(n,n);
 if x.w*y.w==0.0||n2<1e-14{return vec4<f32>(0.0,1.0,0.0,0.0);}
 var normal=n*inverseSqrt(n2);
 if dot(normal,p.forward.xyz)>0.0{normal=-normal;}
 return vec4<f32>(normal,1.0);
}
fn ambient_visibility(q:vec2<i32>,z:f32)->f32{
 if p.lighting.y<0.5{return 1.0;}
 let radius=i32(clamp(0.40*p.screen.z/max(z,0.1),2.0,9.0));
 var dirs=array<vec2<i32>,8>(vec2<i32>(1,0),vec2<i32>(-1,0),vec2<i32>(0,1),vec2<i32>(0,-1),vec2<i32>(1,1),vec2<i32>(-1,1),vec2<i32>(1,-1),vec2<i32>(-1,-1));
 var occ=0.0;let bias=0.025+z/p.screen.z;
 for(var i=0u;i<8u;i++){
  let s=sample_at(q+dirs[i]*radius);
  if s.d==EMPTY{continue;}
  let dz=z-camera_depth(s.d);
  let band=smoothstep(bias,bias+0.10,dz)*(1.0-smoothstep(0.65,1.8,dz));
  occ+=band;
 }
 return 1.0-0.50*occ/8.0;
}
// Resolve lighting without per-point normals; infer local orientation only
// from measured neighbors of the same instance. Baked palette is the base.
fn shade_surface(rgb:vec3<f32>,world:vec3<f32>,n:vec4<f32>,ao:f32,ground:bool)->vec3<f32>{
 let leaf=select(clamp((rgb.g-rgb.r-0.015)*7.0,0.0,1.0),0.0,ground);
 let nd=max(dot(n.xyz,p.sun.xyz),0.0);
 let wrapped=mix(nd,0.35+0.65*abs(dot(n.xyz,p.sun.xyz)),0.65*leaf);
 let diffuse=mix(0.58,wrapped,n.w*0.65);
 let vis=shadow_visibility(world,nd);
 let hemi=0.85+0.15*clamp(n.y,0.0,1.0);
 let ambient=vec3<f32>(0.48,0.57,0.69)*hemi*ao;
 let daylight=smoothstep(-0.04,0.15,p.sun.y);
 let direct=vec3<f32>(1.05,0.93,0.73)*(0.80*diffuse*vis*daylight);
 let transmission=vec3<f32>(0.12,0.19,0.045)*leaf*(0.25+0.75*vis);
 return sqrt(clamp(rgb*rgb*(ambient+direct+transmission),vec3<f32>(0.0),vec3<f32>(1.0)));
}
// Output only measured forest coverage. The host owns ground, sky, fog,
// exposure and reverse-Z depth testing against all other scene geometry.
fn finish_pixel(id:vec2<u32>,center:vec2<i32>,depth_key:u32,base_rgb:vec3<f32>,owner_id:u32,winner_q:vec2<i32>){
 if depth_key==EMPTY||owner_id==EMPTY{
  textureStore(result,vec2<i32>(id),vec4<f32>(0.0));
  textureStore(depth_out,vec2<i32>(id),vec4<f32>(0.0));
  return;
 }
 let depth=camera_depth(depth_key);
 let world=point_world(winner_q,depth);
 var rgb=base_rgb;
 if p.lighting.x>0.5{
  rgb=shade_surface(rgb,world,surface_normal(winner_q,depth,owner_id),ambient_visibility(winner_q,depth),false);
 }
 let clip=p.clip*vec4<f32>(world,1.0);
 let reverse_z=clamp(clip.z/clip.w,0.0,1.0);
 textureStore(result,vec2<i32>(id),vec4<f32>(rgb,1.0));
 textureStore(depth_out,vec2<i32>(id),vec4<f32>(reverse_z,0.0,0.0,0.0));
}

// 8x8 output tile plus the existing radius halo (maximum radius 12).
// Load each center/depth pair once into shared memory; no extra global search.
var<workgroup> resolve_tile:array<vec3<u32>,1024>;
fn tile_sample(q:vec2<i32>,side:u32)->Sample{
 let v=resolve_tile[u32(q.x)+u32(q.y)*side];
 return Sample(v.x,v.y);
}
fn tile_radius(q:vec2<i32>,side:u32)->f32{return bitcast<f32>(resolve_tile[u32(q.x)+u32(q.y)*side].z);}
// Bounded, edge-aware moving least squares on measured screen-space
// centers. No interpolated point is written back into the visibility buffer.
struct SurfaceAnchor{
 s:Sample,
 q:vec2<i32>,
 depth:f32,
 rgb:vec3<f32>,
}
fn valid_sample(s:Sample)->bool{return s.d!=EMPTY&&s.owner!=EMPTY;}
// Only fill a tiny uncovered gap with measured samples on opposite sides.
// The two points must belong to the same tree and be close in depth/color.
fn reconstruct_gap(center:vec2<i32>,side:u32,r:i32)->SurfaceAnchor{
 var best=SurfaceAnchor(Sample(EMPTY,EMPTY),center,1e30,vec3<f32>(0.0));
 let axes=array<vec2<i32>,4>(vec2<i32>(1,0),vec2<i32>(0,1),vec2<i32>(1,1),vec2<i32>(1,-1));
 let reach=min(r,2);
 for(var axis=0u;axis<4u;axis++){
  let dir=axes[axis];
  var a=Sample(EMPTY,EMPTY);var b=Sample(EMPTY,EMPTY);var da=0;var db=0;
  for(var k=1;k<=reach;k++){
   let sa=tile_sample(center-dir*k,side);
   if valid_sample(sa){a=sa;da=k;break;}
  }
  if !valid_sample(a){continue;}
  for(var k=1;k<=reach;k++){
   let sb=tile_sample(center+dir*k,side);
   if valid_sample(sb){b=sb;db=k;break;}
  }
  if !valid_sample(b)||owner_tree(a.owner)!=owner_tree(b.owner){continue;}
  let gap=f32(da+db)*length(vec2<f32>(dir));
  if gap>4.0{continue;}
  let za=camera_depth(a.d);let zb=camera_depth(b.d);
  let world_gap=gap*min(za,zb)/p.screen.z;
  if world_gap>0.45||abs(za-zb)>clamp(0.012+world_gap*0.8,0.02,0.24){continue;}
  let ca=owner_rgb(a.owner);let cb=owner_rgb(b.owner);
  let dc=ca-cb;
  if dot(dc,dc)>0.09{continue;}
  let t=f32(da)/f32(da+db);
  let zz=1.0/mix(1.0/za,1.0/zb,t);
  if zz<best.depth{
   best=SurfaceAnchor(a,center-dir*da,zz,sqrt(mix(ca*ca,cb*cb,t)));
  }
 }
 return best;
}
fn finish_reconstructed(id:vec2<u32>,out_q:vec2<i32>,anchor_q:vec2<i32>,z:f32,rgb:vec3<f32>,normal:vec4<f32>){
 let world=point_world(out_q,z);
 var color=rgb;
 if p.lighting.x>0.5{
  color=shade_surface(color,world,normal,ambient_visibility(anchor_q,z),false);
 }
 let clip=p.clip*vec4<f32>(world,1.0);
 textureStore(result,vec2<i32>(id),vec4<f32>(color,1.0));
 textureStore(depth_out,vec2<i32>(id),vec4<f32>(clamp(clip.z/clip.w,0.0,1.0),0.0,0.0,0.0));
}
fn reconstruct_surface(id:vec2<u32>,center:vec2<i32>,side:u32,r:i32){
 let out_q=vec2<i32>(id)+vec2<i32>(r);
 // Select a front-surface anchor from actual adaptive coverage. Color is
 // reconstructed below from a distance-weighted neighborhood, not painted
 // as a flat stamp of this winning sample.
 var anchor=SurfaceAnchor(Sample(EMPTY,EMPTY),center,1e30,vec3<f32>(0.0));
 for(var y=-r;y<=r;y++){for(var x=-r;x<=r;x++){
  let off=vec2<i32>(x,y);let q=center+off;
  let s=tile_sample(q,side);
  if !valid_sample(s)||s.d>anchor.s.d{continue;}
  let rr=tile_radius(q,side);
  if f32(x*x+y*y)>rr*rr+0.001{continue;}
  if s.d<anchor.s.d||(s.d==anchor.s.d&&s.owner<anchor.s.owner){
   anchor=SurfaceAnchor(s,q,camera_depth(s.d),owner_rgb(s.owner));
  }
 }}
 // Prefer a true measured center on the same local layer. This removes
 // nearest-depth bias on sloping surfaces without selecting background.
 let measured=tile_sample(center,side);
 if valid_sample(measured)&&valid_sample(anchor.s)&&owner_tree(measured.owner)==owner_tree(anchor.s.owner){
  let mz=camera_depth(measured.d);
  let slack=clamp(0.008+2.0*anchor.depth/p.screen.z,0.012,0.24);
  if abs(mz-anchor.depth)<=slack{
   anchor=SurfaceAnchor(measured,center,mz,owner_rgb(measured.owner));
  }
 }
 var bridged=false;
 if !valid_sample(anchor.s){
  anchor=reconstruct_gap(center,side,r);bridged=valid_sample(anchor.s);
 }
 if !valid_sample(anchor.s){
  finish_pixel(id,out_q,EMPTY,vec3<f32>(0.0),EMPTY,out_q);
  return;
 }
 let tree=owner_tree(anchor.s.owner);
 let zref=anchor.depth;
 let pixel_world=zref/p.screen.z;
 // Fit a local plane in normalized inverse depth, which is affine for a
 // perspective-projected planar surface. Use centered covariance to
 // avoid poorly conditioned sums of large world coordinates.
 var sw=0.0;var sq=vec2<f32>(0.0);var sv=0.0;
 var sqq=vec3<f32>(0.0);var sqv=vec2<f32>(0.0);var svv=0.0;
 var sc=vec3<f32>(0.0);var n=0u;
 var lo_z=zref;var hi_z=zref;
 let anchor_offset=vec2<f32>(anchor.q-center);
 let support_radius=min(f32(r),max(1.5,tile_radius(anchor.q,side)+0.75));
 for(var y=-r;y<=r;y++){for(var x=-r;x<=r;x++){
  let q=vec2<f32>(f32(x),f32(y));let d2=dot(q,q);
  if d2>support_radius*support_radius+0.001{continue;}
  let s=tile_sample(center+vec2<i32>(x,y),side);
  if !valid_sample(s)||owner_tree(s.owner)!=tree{continue;}
  let z=camera_depth(s.d);
  let separation=max(1.0,length(q-anchor_offset));
  // Reject other depth layers even if they belong to the same tree.
  let tolerance=clamp(0.012+pixel_world*separation*1.6,0.018,0.40);
  let dz=abs(z-zref);
  if dz>=tolerance{continue;}
  let color=owner_rgb(s.owner);
  let dc=color-anchor.rgb;
  if dot(dc,dc)>0.24{continue;}
  // Smooth compact spatial support, continuous depth and color weights.
  // In contrast to binary splats these weights don't jump at stamp edges.
  let spatial=max(0.0,1.0-d2/max(support_radius*support_radius,0.01));
  let dw=1.0-dz/tolerance;
  let weight=spatial*spatial*dw*dw/(1.0+2.5*dot(dc,dc));
  if weight<=0.00001{continue;}
  let v=zref/z-1.0;
  sw+=weight;sq+=q*weight;sv+=v*weight;
  sqq+=vec3<f32>(q.x*q.x,q.x*q.y,q.y*q.y)*weight;
  sqv+=q*v*weight;svv+=v*v*weight;
  sc+=color*color*weight;n+=1u;
  lo_z=min(lo_z,z);hi_z=max(hi_z,z);
 }}
 let anchor_world_q=out_q+anchor.q-center;
 if n<2u||sw<0.0001{
  if bridged{
   finish_reconstructed(id,out_q,anchor_world_q,zref,anchor.rgb,vec4<f32>(0.0,1.0,0.0,0.0));
  }else{
   finish_pixel(id,out_q,anchor.s.d,anchor.rgb,anchor.s.owner,anchor_world_q);
  }
  return;
 }
 let strength=clamp(p.screen.w,0.0,1.0);
 let rgb=sqrt(max(mix(anchor.rgb*anchor.rgb,sc/sw,strength),vec3<f32>(0.0)));
 let mq=sq/sw;let mv=sv/sw;
 let cov=sqq/sw-vec3<f32>(mq.x*mq.x,mq.x*mq.y,mq.y*mq.y);
 let cross_v=sqv/sw-mq*mv;
 let det=cov.x*cov.z-cov.y*cov.y;
 var depth=zref;
 var normal=surface_normal(anchor_world_q,camera_depth(anchor.s.d),anchor.s.owner);
 if n>=3u&&det>0.025{
  let slope=vec2<f32>(cov.z*cross_v.x-cov.y*cross_v.y,cov.x*cross_v.y-cov.y*cross_v.x)/det;
  let intercept=mv-dot(slope,mq);
  let residual=max(0.0,svv/sw-mv*mv-dot(slope,cross_v));
  let error=sqrt(residual)*zref;
  let tolerance=clamp(0.006+pixel_world*0.75,0.010,0.16);
  // Fail closed on mixed layers and ill-conditioned neighborhoods.
  if error<tolerance&&1.0+intercept>0.01{
   let predicted=zref/(1.0+intercept);
   let allowance=clamp(pixel_world*0.75,0.005,0.12);
   if predicted>=lo_z-allowance&&predicted<=hi_z+allowance{
    let confidence=(1.0-smoothstep(tolerance*0.35,tolerance,error))*strength;
    depth=mix(zref,clamp(predicted,lo_z,hi_z),confidence);
    let dz=-depth*depth/zref*slope;
    let ray=camera_ray(vec2<f32>(id)+0.5);
    let tx=p.right.xyz*(depth/p.screen.z)+ray*dz.x;
    let ty=-p.up.xyz*(depth/p.screen.z)+ray*dz.y;
    var nn=cross(tx,ty);let nn2=dot(nn,nn);
    if nn2>1e-14{
     nn=nn*inverseSqrt(nn2);
     if dot(nn,p.forward.xyz)>0.0{nn=-nn;}
     // Blend rather than abruptly switching between inferred normals.
     let mixed=mix(normal.xyz,nn,confidence);
     normal=vec4<f32>(normalize(mixed+vec3<f32>(0.0,0.000001,0.0)),mix(normal.w,1.0,confidence));
    }
   }
  }
 }
 finish_reconstructed(id,out_q,anchor_world_q,depth,rgb,normal);
}

@compute @workgroup_size(8,8)
fn resolve_smooth(@builtin(workgroup_id) group:vec3<u32>,
                  @builtin(local_invocation_id) local:vec3<u32>,
                  @builtin(local_invocation_index) lane:u32){
 let radius=min(p.flags.z,12u);let r=i32(radius);let side=8u+2u*radius;
 let base=group.xy*8u;
 for(var k=lane;k<side*side;k+=64u){
  let q=base+vec2<u32>(k%side,k/side);
  let v=sample_at(vec2<i32>(q));resolve_tile[k]=vec3<u32>(v.d,v.owner,bitcast<u32>(sample_radius(v)));
 }
 workgroupBarrier();
 let id=base+local.xy;
 if any(id>=dims()){return;}
 let center=vec2<i32>(local.xy)+vec2<i32>(r);
 if p.atmosphere.y>0.5{
  reconstruct_surface(id,center,side,r);
  return;
 }
 var z=EMPTY;var owner_id=EMPTY;var winner_q=vec2<i32>(id)+vec2<i32>(r);
 for(var y=-r;y<=r;y++){for(var x=-r;x<=r;x++){
  let s=tile_sample(center+vec2<i32>(x,y),side);
  if s.d==EMPTY||s.owner==EMPTY||!covers_pixel(s,tile_radius(center+vec2<i32>(x,y),side),vec2<i32>(x,y)){continue;}
  if s.d<z||(s.d==z&&s.owner<owner_id){z=s.d;owner_id=s.owner;winner_q=vec2<i32>(id)+vec2<i32>(r)+vec2<i32>(x,y);}
 }}
 var rgb=vec3<f32>(0.545,0.702,0.831);
 if z!=EMPTY{
  let winner=owner_rgb(owner_id);
  let depth=camera_depth(z);
  let tree=owner_tree(owner_id);
  // Accept only samples on the same instance and close in camera-space depth.
  // Allow a small slope in world units as a function of projected pixel size.
  let tolerance=clamp(0.008+2.0*depth/p.screen.z,0.012,0.35);
  var sum=vec3<f32>(0.0);var weight_sum=0.0;
  for(var y=-r;y<=r;y++){for(var x=-r;x<=r;x++){
   let d2=x*x+y*y;
   let s=tile_sample(center+vec2<i32>(x,y),side);
   if s.d==EMPTY||s.owner==EMPTY||owner_tree(s.owner)!=tree||!covers_pixel(s,tile_radius(center+vec2<i32>(x,y),side),vec2<i32>(x,y)){continue;}
   let dz=abs(camera_depth(s.d)-depth);
   if dz>=tolerance{continue;}
   let c=owner_rgb(s.owner);
   let dc=c-winner;
   let range_weight=1.0/(1.0+8.0*dot(dc,dc));
   let depth_weight=1.0-dz/tolerance;
   let weight=depth_weight*range_weight/(1.0+0.5*f32(d2));
   // Palette is gamma encoded; square/sqrt is a cheap linear-light approximation.
   sum+=c*c*weight;weight_sum+=weight;
  }}
  let filtered=sqrt(max(sum/max(weight_sum,0.000001),vec3<f32>(0.0)));
  rgb=mix(winner,filtered,clamp(p.screen.w,0.0,1.0));
 }
 finish_pixel(id,vec2<i32>(id)+vec2<i32>(r),z,rgb,owner_id,winner_q);
}
