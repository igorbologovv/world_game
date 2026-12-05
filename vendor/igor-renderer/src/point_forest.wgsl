struct Params { eye_near:vec4<f32>, forward:vec4<f32>, right:vec4<f32>, up:vec4<f32>, screen:vec4<f32>, flags:vec4<u32>, wind:vec4<f32>, sun:vec4<f32>, shadow0:vec4<f32>, shadow1:vec4<f32>, lighting:vec4<f32>, atmosphere:vec4<f32>, viewport:vec4<f32>, }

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
fn dims()->vec2<u32>{return vec2<u32>(p.screen.xy);}
fn padded()->vec2<u32>{return dims()+vec2<u32>(2u*p.flags.z);}
fn count()->u32{return padded().x*padded().y;}
fn index(q:vec2<u32>)->u32{return q.x+q.y*padded().x;}
fn visible(b:Block)->bool{
    let c=(b.lo+b.hi)*0.5;
    let e=(b.hi-b.lo)*0.5+vec3<f32>(0.0001);
    let z=dot(c,p.forward.xyz);
    if z+dot(e,abs(p.forward.xyz))<=p.eye_near.w{return false;}
    let sx=p.screen.x*0.5+f32(p.flags.z)+2.0;
    let sy=p.screen.y*0.5+f32(p.flags.z)+2.0;
    let left=p.right.xyz+p.forward.xyz*((sx+p.atmosphere.z)/p.right.w);
    let right=-p.right.xyz+p.forward.xyz*((sx-p.atmosphere.z)/p.right.w);
    let bottom=p.up.xyz+p.forward.xyz*((sy-p.atmosphere.w)/p.screen.z);
    let top=-p.up.xyz+p.forward.xyz*((sy+p.atmosphere.w)/p.screen.z);
    return dot(c,left)+dot(e,abs(left))>=0.0&&dot(c,right)+dot(e,abs(right))>=0.0
        &&dot(c,bottom)+dot(e,abs(bottom))>=0.0&&dot(c,top)+dot(e,abs(top))>=0.0;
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
fn stable_normals()->bool{return (u32(p.atmosphere.y)&1024u)!=0u;}
fn mixed_clouds()->bool{return (u32(p.atmosphere.y)&2048u)!=0u;}
fn normal_base()->u32{return coarse_base()+coarse_dims().x*coarse_dims().y;}
fn marks_base()->u32{return normal_base()+select(0u,count(),stable_normals());}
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
 let c=(b.lo+b.hi)*0.5;
 let e=(b.hi-b.lo)*0.5;
 return dot(c,p.forward.xyz)-dot(e,abs(p.forward.xyz));
}
fn covered(b:Block)->bool{
 let near=near_depth(b);
 // Fail open at the near plane or if floating point error could change a tie.
 if near<=p.eye_near.w+0.001{return false;}
 let margin=0.0001*max(1.0,abs(near));
 let key=bitcast<u32>(max(p.eye_near.w,near-margin));
 var lo=vec2<f32>(1e30);var hi=vec2<f32>(-1e30);
 for(var k=0u;k<8u;k++){
  let q=vec3<f32>(select(b.lo.x,b.hi.x,(k&1u)!=0u),select(b.lo.y,b.hi.y,(k&2u)!=0u),select(b.lo.z,b.hi.z,(k&4u)!=0u));
  let z=dot(q,p.forward.xyz);
  if z<=p.eye_near.w{return false;}
  let xy=projected_pixel(q,z);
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
   if v>=key{
    // A hole outside the actual block rectangle is not a reason to keep
    // a small, otherwise fully occluded block. Refine only small footprints.
    if p.viewport.z<0.5||(e.x-a.x+1u)*(e.y-a.y+1u)>64u{return false;}
    let tile=vec2<u32>(fx,fy)*4u;
    let pa=max(a,tile);let pe=min(e,tile+3u);
    // A complete failed fine tile cannot be certified by re-reading it.
    if all(pa==tile)&&all(pe==tile+3u){return false;}
    for(var py=pa.y;py<=pe.y;py++){for(var px=pa.x;px<=pe.x;px++){
     if atomicLoad(&pixels[index(vec2<u32>(px,py))])>=key{return false;}
    }}
   }
  }}
 }}
 return true;
}
// One job per visible instance; one group per 512-point block.
// Jobs carry world AABBs and instance transform; points remain model-local.
struct Job { origin_scale:vec4<f32>, lo:vec3<f32>, _pad0:u32, hi:vec3<f32>, n:u32, _pad1:u32, stride:u32, band:u32, pad:u32, wind:vec4<f32>, rotation:vec4<f32>, range_starts:vec4<u32>, range_ends:vec4<u32>, sector_lo:vec4<f32>, sector_hi:vec4<f32> }
@group(0) @binding(6) var<storage,read> jobs:array<Job>;
fn hierarchy_on()->bool{return (u32(p.atmosphere.y)&1u)!=0u;}
fn shared_recipes()->bool{return (u32(p.atmosphere.y)&2u)!=0u;}
@compute @workgroup_size(64)
fn cull_jobs(@builtin(global_invocation_id) id:vec3<u32>){
 if id.x>=u32(p.forward.w){return;}
 let ji=p.flags.x+id.x;let job=jobs[ji];
 let sector=Block(job.sector_lo.xyz,0u,job.sector_hi.xyz,0u);
 let margin=vec3<f32>(abs(job.wind.x)+job.wind.w,job.wind.w*0.28,abs(job.wind.y)+job.wind.w)+vec3<f32>(0.002);
 let tree=Block(job.lo-margin,0u,job.hi+margin,0u);
 var keep=visible(sector)&&visible(tree);
 // Only a hierarchy from an earlier completed depth stage is valid.
 if keep&&p.flags.y!=0u{keep=!covered(sector)&&!covered(tree);}
 atomicStore(&pixels[marks_base()+job._pad1],u32(keep));
}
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
fn projected_pixel(relative:vec3<f32>,z:f32)->vec2<f32>{
 let xy=vec2<f32>(dot(relative,p.right.xyz),-dot(relative,p.up.xyz));
 return p.screen.xy*0.5+xy*vec2<f32>(p.right.w,p.screen.z)/z+p.atmosphere.zw+f32(p.flags.z);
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
  let color=unpack4x8unorm(palette[select(((job.pad>>16u)&127u)*256u,0u,p.lighting.w>3.5||mixed_clouds())+(point_word>>24u)]).rgb;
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
var<workgroup> camera_density:u32;
var<workgroup> depth_winner:atomic<u32>;
// Each workgroup covers a dense block of up to 512 samples. A compact
// segment table maps sample IDs to neighboring surface recipes.
var<workgroup> recipe_segments:array<vec3<u32>,512>;
var<workgroup> recipe_segment_count:u32;
var<workgroup> recipe_headers:array<u32,208>;
fn load_recipe_segments(b:Block,lane:u32){
 let n=points[b.start];
 if lane==0u{recipe_segment_count=n;}
 for(var i=lane;i<n;i+=128u){
  let at=b.start+1u+i*3u;
  recipe_segments[i]=vec3<u32>(points[at],points[at+1u],points[at+2u]);
 }
 // Cooperatively load the geometry headers for up to 16 segments.
 if shared_recipes()||((u32(p.atmosphere.y)&128u)!=0u&&n<=4u){
  for(var i=lane;i<min(n,16u)*13u;i+=128u){
   let descriptor=points[b.start+1u+(i/13u)*3u];
   recipe_headers[i]=recipe_word(descriptor+i%13u);
  }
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
fn header_word(d:u32,segment:u32,word:u32)->u32{
 if (shared_recipes()||((u32(p.atmosphere.y)&128u)!=0u&&recipe_segment_count<=4u))&&segment<16u{return recipe_headers[segment*13u+word];}
 return recipe_word(d+word);
}
fn oct_sign(v:vec2<f32>)->vec2<f32>{return select(vec2<f32>(-1.0),vec2<f32>(1.0),v>=vec2<f32>(0.0));}
fn oct_decode(code:u32)->vec3<f32>{
 let xy=vec2<f32>(f32(code&255u),f32((code>>8u)&255u))*(2.0/255.0)-1.0;
 var n=vec3<f32>(xy,1.0-abs(xy.x)-abs(xy.y));
 if n.z<0.0{n=vec3<f32>((1.0-abs(n.yx))*oct_sign(n.xy),n.z);}
 return normalize(n);
}
fn oct_encode(n:vec3<f32>)->u32{
 let v=n/(abs(n.x)+abs(n.y)+abs(n.z));
 var xy=v.xy;
 if v.z<0.0{xy=(1.0-abs(xy.yx))*oct_sign(xy);}
 let q=vec2<u32>(round(clamp(xy*0.5+0.5,vec2<f32>(0.0),vec2<f32>(1.0))*255.0));
 return q.x|(q.y<<8u);
}
fn recipe_normal(d:u32,job:Job)->u32{
 let base=palette[arrayLength(&palette)-1u];
 let word=palette[base+d/32u];
 let code=(word>>(((d/16u)&1u)*16u))&65535u;
 return oct_encode(rotate_point(oct_decode(code),job.rotation));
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
struct LocalSample{pos:vec3<f32>,word:u32,rgb:vec3<f32>,valid:bool,descriptor:u32,bary:vec2<f32>}
fn local_sample(b:Block,j:u32,check_mask:bool,layer:u32)->LocalSample{
 if p.lighting.w>0.5{
  // The common one-segment case needs no search. Binary search bounds
  // lookup to nine iterations even for a block of tiny sampling domains.
  var lo=0u;var hi=recipe_segment_count;
  if recipe_segment_count>1u{
   loop{
    if lo>=hi{break;}
    let mid=(lo+hi)/2u;
    if j<recipe_segments[mid].z{hi=mid;}else{lo=mid+1u;}
   }
  }
  let seg=recipe_segments[lo];
  var first=0u;if lo>0u{first=recipe_segments[lo-1u].z;}
  // Preserve all original samples in layer zero. Higher layers use disjoint
  // sequence windows for the normal 60M-point model configuration.
  let id=seg.y+j-first+layer*0x10123457u;
  let d=seg.x;
  let a=bitcast<vec3<f32>>(vec3<u32>(header_word(d,lo,0u),header_word(d,lo,1u),header_word(d,lo,2u)));
  let e1=bitcast<vec3<f32>>(vec3<u32>(header_word(d,lo,3u),header_word(d,lo,4u),header_word(d,lo,5u)));
  let e2=bitcast<vec3<f32>>(vec3<u32>(header_word(d,lo,6u),header_word(d,lo,7u),header_word(d,lo,8u)));
  let seq=id*0x9e3779b9u+header_word(d,lo,9u);
  let k=((seq>>16u)*header_word(d,lo,12u))>>16u;
  let word=recipe_word(d+select(13u,21u,p.lighting.w>1.5)+(k>>1u));
  let entry=(word>>((k&1u)*16u))&65535u;
  let cell=entry&255u;
  let u=f32((id*0xab0e9b2du+header_word(d,lo,10u))>>8u)/16777216.0;
  let v=f32((id*0x8cb92ba7u+header_word(d,lo,11u))>>8u)/16777216.0;
  var uv=(vec2<f32>(f32(cell&7u),f32(cell>>3u))+vec2<f32>(u,v))*0.125;
  if uv.x+uv.y>1.0{uv=vec2<f32>(1.0)-uv;}
  let pos=a+e1*uv.x+e2*uv.y;
  if p.lighting.w>2.5{
   var valid=true;
   if check_mask{valid=mask_coverage(d,uv);}
   return LocalSample(pos,(entry>>8u)<<24u,vec3<f32>(0.0),valid,d,uv);
  }
  if p.lighting.w>1.5{
   let color=texel_color(d,uv);
   let valid=color.a>=materials[recipe_word(d+13u)].params.x;
   let rgb=pow(clamp(color.rgb*bitcast<f32>(recipe_word(d+20u)),vec3<f32>(0.0),vec3<f32>(1.0)),vec3<f32>(1.0/2.2));
   return LocalSample(pos,(entry>>8u)<<24u,rgb,valid,d,uv);
  }
  return LocalSample(pos,(entry>>8u)<<24u,vec3<f32>(0.0),true,d,uv);
 }
 let pt=points[b.start+j];
 let q=vec3<f32>(f32(pt&255u),f32((pt>>8u)&255u),f32((pt>>16u)&255u))/255.0;
 return LocalSample(b.lo+q*(b.hi-b.lo),pt,vec3<f32>(0.0),true,0u,vec2<f32>(0.0));
}
fn point_owner(s:LocalSample,b:Block,job:Job)->u32{
 let tree=job.pad&65535u;
 if p.lighting.w>1.5{
  var color=s.rgb;
  if p.lighting.w>2.5{color=detailed_rgb(s.descriptor,s.bary);}
  let c=vec3<u32>(round(color*vec3<f32>(31.0,63.0,31.0)));
  return (tree<<16u)|c.x|(c.y<<5u)|(c.z<<11u);
 }
 let shell=(b.count&0x80000000u)!=0u&&job.band>=1u;
 if mixed_clouds(){return (tree<<16u)|(s.word>>24u)|select(0u,32768u,shell);}
 return (job.pad<<8u)|(s.word>>24u)|select(0u,0x80000000u,shell);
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
 // y in [0, RES) is the near cascade, [RES, 2 RES) the far one. A near-only
 // dispatch keeps a far map retained from an earlier frame.
 if id.x>=SHADOW_RES||id.y>=2u*SHADOW_RES{return;}
 atomicStore(&sun_depth[id.x+id.y*SHADOW_RES],EMPTY);
}
var<workgroup> shadow_r:vec3<f32>;
var<workgroup> shadow_u:vec3<f32>;
var<workgroup> shadow_region:vec4<f32>;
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
  if (u32(p.atmosphere.y)&512u)!=0u{shadow_r=r;shadow_u=u;shadow_region=region;}
  active_block=select(0u,1u,abs(dot(c,r))<=region.w*0.5+dot(e,abs(r))&&abs(dot(c,u))<=region.w*0.5+dot(e,abs(u)));
 }
 workgroupBarrier();
 if active_block==0u{return;}
 if p.lighting.w>0.5{load_recipe_segments(local_block,lane);workgroupBarrier();}
 let n=local_block.count&0x7fffffffu;
 let early_z=p.viewport.w>0.5&&p.lighting.w>2.5;
 for(var j=lane;j<n;j+=128u){
  let sample_point=local_sample(local_block,j,!early_z,0u);if !sample_point.valid{continue;}let pt=sample_point.word;
  let rest=world_point(sample_point.pos,job);
  let world=deform_wind(rest,pt,job);
  var s:vec3<f32>;
  if (u32(p.atmosphere.y)&512u)!=0u{
   let rel=world-shadow_region.xyz;
   s=vec3<f32>(vec2<f32>(dot(rel,shadow_r),dot(rel,shadow_u))/shadow_region.w+0.5,2048.0-dot(rel,p.sun.xyz));
  }else{s=sun_projection(world,job.band);}
  if any(s.xy<vec2<f32>(0.0))||any(s.xy>=vec2<f32>(1.0))||s.z<=0.0{continue;}
  let xy=vec2<u32>(s.xy*f32(SHADOW_RES));
  let at=job.band*SHADOW_AREA+xy.x+xy.y*SHADOW_RES;
  let key=bitcast<u32>(s.z);
  // Only a valid nearer point can change the shadow depth. Concurrent
  // atomicMin can only decrease the buffer, so rejecting is safe.
  if early_z{
   if atomicLoad(&sun_depth[at])<=key{continue;}
   if !mask_coverage(sample_point.descriptor,sample_point.bary){continue;}
  }
  atomicMin(&sun_depth[at],key);
 }
}
// Expand only nearby procedural blocks, and only when their projected
// footprint suggests insufficient samples. Never change the sample radius.
fn near_density(b:Block,job:Job)->u32{
 let cap=max(1u,(u32(p.atmosphere.y)>>2u)&15u);
 if cap<=1u||p.lighting.w<3.5||job.band!=0u||job.stride!=1u||b.count==0u{return 1u;}
 let distance=length(clamp(vec3<f32>(0.0),b.lo,b.hi));
 if distance>=3.0{return 1u;}
 let limit=min(cap,u32(ceil(1.0+f32(cap-1u)*clamp((3.0-distance)/2.0,0.0,1.0))));
 var lo=vec2<f32>(1e30);var hi=vec2<f32>(-1e30);
 for(var k=0u;k<8u;k++){
  let q=vec3<f32>(select(b.lo.x,b.hi.x,(k&1u)!=0u),select(b.lo.y,b.hi.y,(k&2u)!=0u),select(b.lo.z,b.hi.z,(k&4u)!=0u));
  let z=dot(q,p.forward.xyz);
  // A near-plane crossing can cover a large part of the screen.
  if z<=p.eye_near.w{return limit;}
  let xy=projected_pixel(q,z);
  lo=min(lo,xy);hi=max(hi,xy);
 }
 let upper=vec2<f32>(padded());
 let extent=max(vec2<f32>(0.0),clamp(hi,vec2<f32>(0.0),upper)-clamp(lo,vec2<f32>(0.0),upper));
 let wanted=2.0*extent.x*extent.y/f32(b.count);
 return u32(clamp(ceil(wanted),1.0,f32(limit)));
}
fn paint(g:vec3<u32>,lane:u32,color_pass:bool,band:u32){
 let job=jobs[p.flags.x+g.y];
 if job.n==0u||g.x>=job.n{return;}
 let enabled=p.up.w>0.5;
 if enabled&&!color_pass&&job.band!=band{return;}
 let track_owner=p.lighting.z>0.5;
 let mark=marks_base()+job._pad0+g.x;
 // A block that never equaled or lowered any depth cannot own a final pixel.
 if lane==0u{
  if track_owner&&!color_pass{atomicStore(&depth_winner,0u);}
  var b=blocks[job_block_index(job,g.x)];local_block=b;b.count=b.count&0x7fffffffu;
  chosen=world_bounds(b,job);
  // Use swept bounds for visibility only, never for point decoding.
  let margin=vec3<f32>(abs(job.wind.x)+job.wind.w,job.wind.w*0.28,abs(job.wind.y)+job.wind.w);
  let swept=Block(chosen.lo-margin,chosen.start,chosen.hi+margin,chosen.count);
  active_block=select(0u,1u,visible(swept));
  if hierarchy_on()&&atomicLoad(&pixels[marks_base()+job._pad1])==0u{active_block=0u;}
  if color_pass&&track_owner&&atomicLoad(&pixels[mark])==0u{active_block=0u;}
  // Owner runs after the final depth reduction, even for seed batches.
  if active_block!=0u&&enabled&&(color_pass||p.flags.y!=0u)&&covered(swept){
   if !color_pass{atomicAdd(&pixels[count()*2u+2u],1u);atomicAdd(&pixels[count()*2u+3u],(b.count+job.stride-1u)/job.stride);}
   active_block=0u;
  }
  camera_density=1u;
  if active_block!=0u{
   camera_density=near_density(swept,job);
   if !color_pass{
    atomicAdd(&pixels[count()*2u],1u);atomicAdd(&pixels[count()*2u+1u],(b.count+job.stride-1u)/job.stride*camera_density);
   }
  }
 }
 workgroupBarrier();
 if active_block==0u{return;}
 if p.lighting.w>0.5{load_recipe_segments(local_block,lane);workgroupBarrier();}
 let early_z=p.viewport.w>0.5&&p.lighting.w>2.5&&!color_pass&&job.band==3u;
 var won=false;
 for(var i=lane*job.stride;i<chosen.count*camera_density;i+=128u*job.stride){
  var j=i;var layer=0u;
  if i>=chosen.count{j=i%chosen.count;layer=i/chosen.count;}
  let sample_point=local_sample(local_block,j,!color_pass&&!early_z,layer);if !sample_point.valid{continue;}let pt=sample_point.word;
  let local_pos=sample_point.pos;
  let rest=world_point(local_pos,job);
  let relative=deform_wind(rest,pt,job);
  let z=dot(relative,p.forward.xyz);
  if z<=p.eye_near.w{continue;}
  let xy=projected_pixel(relative,z);
  if any(xy<vec2<f32>(0.0))||any(xy>=vec2<f32>(padded())){continue;}
  let at=index(vec2<u32>(xy));
  let key=bitcast<u32>(z);
  if color_pass{if atomicLoad(&pixels[at])==key{
    // Depth is final; only check alpha coverage for depth winners.
    if p.lighting.w>2.5&&!mask_coverage(sample_point.descriptor,sample_point.bary){continue;}
   atomicMin(&pixels[count()+at],point_owner(sample_point,local_block,job));
  }}
  else{
   if early_z{
    let old=atomicLoad(&pixels[at]);
    if old<=key{
     // Equal-depth candidates still need owner tie-breaking; marking even
     // invalid masked candidates here is conservative.
     if track_owner&&old==key{won=true;}
     continue;
    }
    if !mask_coverage(sample_point.descriptor,sample_point.bary){continue;}
   }
   if track_owner{
    if atomicMin(&pixels[at],key)>=key{won=true;}
   }else{atomicMin(&pixels[at],key);}
  }
 }
 if track_owner&&!color_pass{
  if won{atomicOr(&depth_winner,1u);}
  workgroupBarrier();
  if lane==0u&&atomicLoad(&depth_winner)!=0u{atomicStore(&pixels[mark],1u);}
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
fn owner_tree(o:u32)->u32{return select((o>>8u)&65535u,o>>16u,p.lighting.w>1.5||mixed_clouds());}
fn owner_color_info(o:u32)->u32{
 if (u32(p.atmosphere.y)&4096u)==0u||o==EMPTY{return 0u;}
 // Resolve binding 3 holds dense palettes followed by palette IDs and flags.
 return palette[32768u+owner_tree(o)];
}
fn captured_rgb(o:u32)->bool{return (owner_color_info(o)&256u)!=0u;}
fn raw_scan_preview()->bool{return (u32(p.atmosphere.y)&8192u)!=0u;}
fn owner_rgb(o:u32)->vec3<f32>{
 let dense=owner_color_info(o)&255u;
 if dense!=0u{return unpack4x8unorm(palette[(dense-1u)*256u+(o&255u)]).rgb;}
 if p.lighting.w>1.5{return vec3<f32>(f32(o&31u)/31.0,f32((o>>5u)&63u)/63.0,f32((o>>11u)&31u)/31.0);}
 return unpack4x8unorm(palette[((o>>24u)&127u)*256u+(o&255u)]).rgb;
}
struct Sample { d:u32, owner:u32 }
fn sample_at(q:vec2<i32>)->Sample{
 if any(q<vec2<i32>(0))||any(q>=vec2<i32>(padded())){return Sample(EMPTY,EMPTY);}
 let i=index(vec2<u32>(q));return Sample(atomicLoad(&pixels[i]),atomicLoad(&pixels[count()+i]));
}
fn shell_sample(s:Sample)->bool{
 if s.d==EMPTY||s.owner==EMPTY{return false;}
 if mixed_clouds(){return (owner_color_info(s.owner)&255u)!=0u&&(s.owner&32768u)!=0u;}
 return p.lighting.w<1.5&&(s.owner&0x80000000u)!=0u;
}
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
  let za=bitcast<f32>(a.d);let zb=bitcast<f32>(b.d);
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
        if x*x+y*y>r*r{continue;}
        let s=sample_at(center+vec2<i32>(x,y));let d=s.d;
        if d==EMPTY||d>z||s.owner==EMPTY{continue;}
        // Keep baseline footprint; bridges only fill remaining holes.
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
 let strength=clamp(p.sun.w,0.0,1.0);
 if strength<=0.0{return 1.0;}
 let a=sun_projection(world,0u);let wa=shadow_edge(a);
 if wa>=0.999{return mix(1.0,shadow_filtered(a,0u,ndotl),strength);}
 let b=sun_projection(world,1u);let wb=shadow_edge(b);
 var light=1.0;
 if wb>0.0{light=mix(1.0,shadow_filtered(b,1u,ndotl),wb);}
 if wa>0.0{light=mix(light,shadow_filtered(a,0u,ndotl),wa);}
 return mix(1.0,light,strength);
}
fn volume_visibility(world:vec3<f32>)->f32{
 let a=sun_projection(world,0u);let b=sun_projection(world,1u);
 let near=shadow_edge(a)>0.5;let s=select(b,a,near);let cascade=select(1u,0u,near);
 if shadow_edge(s)<=0.0{return 1.0;}
 return sun_tap(vec2<i32>(floor(s.xy*f32(SHADOW_RES))),cascade,s.z,0.04);
}
fn camera_ray(q:vec2<f32>)->vec3<f32>{
 let xy=(q-p.screen.xy*0.5-p.atmosphere.zw)/vec2<f32>(p.right.w,p.screen.z);
 return p.forward.xyz+p.right.xyz*xy.x-p.up.xyz*xy.y;
}
fn point_world(q:vec2<i32>,z:f32)->vec3<f32>{
 return camera_ray(vec2<f32>(q)-f32(p.flags.z)+0.5)*z;
}
fn same_tree(s:Sample,owner_id:u32)->bool{
 return s.d!=EMPTY&&s.owner!=EMPTY&&owner_tree(s.owner)==owner_tree(owner_id);
}
fn surface_tangent(q:vec2<i32>,dir:vec2<i32>,z:f32,owner_id:u32)->vec4<f32>{
 let a=sample_at(q-dir);let b=sample_at(q+dir);
 let za=bitcast<f32>(a.d);let zb=bitcast<f32>(b.d);
 let limit=clamp(0.025+4.0*z/p.screen.z,0.04,0.65);
 let va=same_tree(a,owner_id)&&abs(za-z)<limit;
 let vb=same_tree(b,owner_id)&&abs(zb-z)<limit;
 let origin=point_world(q,z);
 if va&&(!vb||abs(za-z)<abs(zb-z)){return vec4<f32>(origin-point_world(q-dir,za),1.0);}
 if vb{return vec4<f32>(point_world(q+dir,zb)-origin,1.0);}
 return vec4<f32>(0.0);
}
fn surface_normal(q:vec2<i32>,z:f32,owner_id:u32,reach:i32)->vec4<f32>{
 if owner_id==EMPTY{return vec4<f32>(0.0,1.0,0.0,0.0);}
 let x=surface_tangent(q,vec2<i32>(reach,0),z,owner_id);
 let y=surface_tangent(q,vec2<i32>(0,reach),z,owner_id);
 let n=cross(x.xyz,y.xyz);let n2=dot(n,n);
 if x.w*y.w==0.0||n2<1e-14{return vec4<f32>(0.0,1.0,0.0,0.0);}
 var normal=n*inverseSqrt(n2);
 if dot(normal,p.forward.xyz)>0.0{normal=-normal;}
 return vec4<f32>(normal,1.0);
}
fn scan_normal(q:vec2<i32>,z:f32,owner_id:u32)->vec4<f32>{
 let fine=surface_normal(q,z,owner_id,1);
 let wide=surface_normal(q,z,owner_id,2);
 if fine.w==0.0{return vec4<f32>(wide.xyz,0.5*wide.w);}
 if wide.w==0.0{return vec4<f32>(fine.xyz,0.5);}
 let agreement=dot(fine.xyz,wide.xyz);
 if abs(agreement)<0.7{return vec4<f32>(fine.xyz,0.35);}
 let aligned=select(-wide.xyz,wide.xyz,agreement>=0.0);
 return vec4<f32>(normalize(fine.xyz+aligned),abs(agreement));
}
fn ambient_visibility(q:vec2<i32>,z:f32)->f32{
 if p.lighting.y<0.5{return 1.0;}
 let radius=i32(clamp(0.40*p.screen.z/max(z,0.1),2.0,9.0));
 var dirs=array<vec2<i32>,8>(vec2<i32>(1,0),vec2<i32>(-1,0),vec2<i32>(0,1),vec2<i32>(0,-1),vec2<i32>(1,1),vec2<i32>(-1,1),vec2<i32>(1,-1),vec2<i32>(-1,-1));
 var occ=0.0;let bias=0.025+z/p.screen.z;
 for(var i=0u;i<8u;i++){
  let s=sample_at(q+dirs[i]*radius);
  if s.d==EMPTY{continue;}
  let dz=z-bitcast<f32>(s.d);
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
fn srgb_to_linear(c:vec3<f32>)->vec3<f32>{
 return select(c/12.92,pow((c+0.055)/1.055,vec3<f32>(2.4)),c>vec3<f32>(0.04045));
}
fn linear_to_srgb(linear:vec3<f32>)->vec3<f32>{
 let c=clamp(linear,vec3<f32>(0.0),vec3<f32>(1.0));
 return select(c*12.92,1.055*pow(c,vec3<f32>(1.0/2.4))-0.055,c>vec3<f32>(0.0031308));
}
fn shade_scan(rgb:vec3<f32>,world:vec3<f32>,n:vec4<f32>,ao:f32)->vec3<f32>{
 // The scan's photographed RGB already has shadows and ambient light.
 // Add only a bounded, neutral response to the current sun and shadows.
 // Treat measured foliage surfaces as two-sided because screen normals
 // face the camera and do not tell us which side of a leaf is visible.
 let facing=mix(0.55,abs(dot(n.xyz,p.sun.xyz)),n.w);
 let daylight=smoothstep(-0.04,0.15,p.sun.y);
 let vis=shadow_visibility(world,facing);
 let gain=(1.0+0.22*daylight*(facing*vis-0.55))*mix(1.0,ao,0.12);
 return linear_to_srgb(srgb_to_linear(rgb)*gain);
}
fn clipped_highlight(rgb:vec3<f32>)->bool{
 let lo=min(rgb.r,min(rgb.g,rgb.b));
 let hi=max(rgb.r,max(rgb.g,rgb.b));
 return lo>=247.0/255.0&&hi-lo<=8.0/255.0;
}
fn scan_highlight_filter(q:vec2<i32>,z:f32,owner_id:u32,rgb:vec3<f32>)->vec3<f32>{
 if !clipped_highlight(owner_rgb(owner_id)){return rgb;}
 // Require several unclipped, depth-compatible neighbors before
 // recovering a clipped spot. Preserve coherent white areas, silhouettes
 // and real holes, and never sample the background or another tree.
 let offsets=array<vec2<i32>,12>(
  vec2<i32>(1,0),vec2<i32>(-1,0),vec2<i32>(0,1),vec2<i32>(0,-1),
  vec2<i32>(1,1),vec2<i32>(1,-1),vec2<i32>(-1,1),vec2<i32>(-1,-1),
  vec2<i32>(2,0),vec2<i32>(-2,0),vec2<i32>(0,2),vec2<i32>(0,-2));
 let tolerance=clamp(0.012+2.5*z/p.screen.z,0.02,0.12);
 var sum=vec3<f32>(0.0);var weights=0.0;
 var valid=0u;var support=0u;var close_support=0u;
 for(var i=0u;i<12u;i++){
  let s=sample_at(q+offsets[i]);
  if !same_tree(s,owner_id){continue;}
  let dz=abs(bitcast<f32>(s.d)-z);
  if dz>=tolerance{continue;}
  valid+=1u;
  let c=owner_rgb(s.owner);
  if max(c.r,max(c.g,c.b))>=0.90{continue;}
  support+=1u;
  if i<8u{close_support+=1u;}
  let d=vec2<f32>(offsets[i]);
  let w=(1.0-dz/tolerance)/(1.0+dot(d,d));
  sum+=srgb_to_linear(c)*w;weights+=w;
 }
 if support<3u||close_support<2u||support*3u<valid*2u||weights<=0.0{return rgb;}
 return linear_to_srgb(sum/weights);
}
// Distance-weighted bilateral color filter. Only measured samples of the
// same tree contribute, and no new coverage or depth is synthesized.
fn far_filter(q:vec2<i32>,depth:f32,owner_id:u32,rgb:vec3<f32>,scan:bool)->vec3<f32>{
 if (u32(p.atmosphere.y)&64u)==0u||depth<=128.0||owner_id==EMPTY{return rgb;}
 let strength=0.85*smoothstep(128.0,512.0,depth);
 let tolerance=clamp(3.0*depth/p.screen.z,0.25,3.0);
 var sum=rgb*rgb*2.0;var weights=2.0;
 if scan{sum=srgb_to_linear(rgb)*2.0;}
 for(var y=-1;y<=1;y++){for(var x=-1;x<=1;x++){
  if x==0&&y==0{continue;}
  let s=sample_at(q+vec2<i32>(x,y));
  if !same_tree(s,owner_id){continue;}
  let dz=abs(bitcast<f32>(s.d)-depth);
  if dz>=tolerance{continue;}
  let c=owner_rgb(s.owner);let dc=c-rgb;
  let w=(1.0-dz/tolerance)/(1.0+4.0*dot(dc,dc)+0.5*f32(x*x+y*y));
  var linear=c*c;
  if scan{linear=srgb_to_linear(c);}
  sum+=linear*w;weights+=w;
 }}
 if scan{return linear_to_srgb(mix(srgb_to_linear(rgb),sum/weights,strength));}
 return mix(rgb,sqrt(sum/weights),strength);
}
// Output only measured forest coverage. The host owns ground, sky, fog,
// exposure and reverse-Z depth testing against all other scene geometry.
fn finish_pixel(id:vec2<u32>,center:vec2<i32>,depth_key:u32,base_rgb:vec3<f32>,owner_id:u32,winner_q:vec2<i32>){
 var z=depth_key;var rgb=base_rgb;
 if p.flags.w>0u&&z==EMPTY{
  let v=bridge(center);
  if v.valid{z=bitcast<u32>(v.z);rgb=v.rgb;}
 }
 if z==EMPTY{
  textureStore(result,vec2<i32>(id),vec4<f32>(0.0));
  textureStore(depth_out,vec2<i32>(id),vec4<f32>(0.0));
  return;
 }
 let depth=bitcast<f32>(z);
 let scan=captured_rgb(owner_id);
 if scan&&raw_scan_preview(){
  textureStore(result,vec2<i32>(id),vec4<f32>(owner_rgb(owner_id),1.0));
  textureStore(depth_out,vec2<i32>(id),vec4<f32>(min(p.eye_near.w/depth,1.0),0.0,0.0,0.0));
  return;
 }
 rgb=far_filter(winner_q,depth,owner_id,rgb,scan);
 if scan{rgb=scan_highlight_filter(winner_q,depth,owner_id,rgb);}
 let world=point_world(winner_q,depth);
 if p.lighting.x>0.5{
  let ao=ambient_visibility(winner_q,depth);
  if scan{
   rgb=shade_scan(rgb,world,scan_normal(winner_q,depth,owner_id),ao);
  }else{
   var n=vec4<f32>(0.0,1.0,0.0,0.0);
   var have_normal=false;
   if stable_normals()&&owner_id!=EMPTY{
    let code=atomicLoad(&pixels[normal_base()+index(vec2<u32>(winner_q))]);
    if code!=0u{
     // Keep the source orientation of scanned-in recipe normals.
     n=vec4<f32>(oct_decode(code-1u),1.0);have_normal=true;
    }
   }
   if !have_normal{n=surface_normal(winner_q,depth,owner_id,1);}
   rgb=shade_surface(rgb,world,n,ao,false);
  }
 }
 textureStore(result,vec2<i32>(id),vec4<f32>(rgb,1.0));
 textureStore(depth_out,vec2<i32>(id),vec4<f32>(min(p.eye_near.w/depth,1.0),0.0,0.0,0.0));
}

// 8x8 output tile plus the existing radius halo (maximum radius 12).
// Load each center/depth pair once into shared memory; no extra global search.
var<workgroup> resolve_tile:array<vec2<u32>,1024>;
fn tile_sample(q:vec2<i32>,side:u32)->Sample{
 let v=resolve_tile[u32(q.x)+u32(q.y)*side];
 return Sample(v.x,v.y);
}
@compute @workgroup_size(8,8)
fn resolve_smooth(@builtin(workgroup_id) group:vec3<u32>,
                  @builtin(local_invocation_id) local:vec3<u32>,
                  @builtin(local_invocation_index) lane:u32){
 let radius=min(p.flags.z,12u);let r=i32(radius);let side=8u+2u*radius;
 let base=group.xy*8u;
 for(var k=lane;k<side*side;k+=64u){
  let q=base+vec2<u32>(k%side,k/side);
  let v=sample_at(vec2<i32>(q));resolve_tile[k]=vec2<u32>(v.d,v.owner);
 }
 workgroupBarrier();
 let id=base+local.xy;
 if any(id>=dims()){return;}
 let center=vec2<i32>(local.xy)+vec2<i32>(r);
 var z=EMPTY;var owner_id=EMPTY;var winner_q=vec2<i32>(id)+vec2<i32>(r);
 for(var y=-r;y<=r;y++){for(var x=-r;x<=r;x++){
  if x*x+y*y>r*r{continue;}
  let s=tile_sample(center+vec2<i32>(x,y),side);
  if s.d==EMPTY||s.owner==EMPTY{continue;}
  if s.d<z||(s.d==z&&s.owner<owner_id){z=s.d;owner_id=s.owner;winner_q=vec2<i32>(id)+vec2<i32>(r)+vec2<i32>(x,y);}
 }}
 var rgb=vec3<f32>(0.545,0.702,0.831);
 if z!=EMPTY{
  let winner=owner_rgb(owner_id);
  let scan=captured_rgb(owner_id);
  let depth=bitcast<f32>(z);
  let tree=owner_tree(owner_id);
  // Accept only samples on the same instance and close in camera-space depth.
  // Allow a small slope in world units as a function of projected pixel size.
  let tolerance=clamp(0.008+2.0*depth/p.screen.z,0.012,0.35);
  var sum=vec3<f32>(0.0);var weight_sum=0.0;
  for(var y=-r;y<=r;y++){for(var x=-r;x<=r;x++){
   let d2=x*x+y*y;
   if d2>r*r{continue;}
   let s=tile_sample(center+vec2<i32>(x,y),side);
   if s.d==EMPTY||s.owner==EMPTY||owner_tree(s.owner)!=tree{continue;}
   let dz=abs(bitcast<f32>(s.d)-depth);
   if dz>=tolerance{continue;}
   let c=owner_rgb(s.owner);
   let dc=c-winner;
   let range_weight=1.0/(1.0+8.0*dot(dc,dc));
   let depth_weight=1.0-dz/tolerance;
   let weight=depth_weight*range_weight/(1.0+0.5*f32(d2));
   // Recipe colors retain their existing approximate filter. Captured
   // sRGB uses the true transfer function, especially for dark foliage.
   var linear=c*c;
   if scan{linear=srgb_to_linear(c);}
   sum+=linear*weight;weight_sum+=weight;
  }}
  let mean=max(sum/max(weight_sum,0.000001),vec3<f32>(0.0));
  var filtered=sqrt(mean);
  if scan{filtered=linear_to_srgb(mean);}
  rgb=mix(winner,filtered,clamp(p.screen.w,0.0,1.0));
 }
 finish_pixel(id,vec2<i32>(id)+vec2<i32>(r),z,rgb,owner_id,winner_q);
}
