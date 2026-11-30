// The depth is Bevy's reverse-Z opaque depth; zero is the background.
// The same point-caster maps used for tree lighting are sampled here.
struct Params {
 inverse_clip:mat4x4<f32>, sun:vec4<f32>, near:vec4<f32>, far:vec4<f32>,
 viewport:vec4<f32>, settings:vec4<f32>,
}
@group(0) @binding(0) var scene_depth:texture_depth_2d;
@group(0) @binding(1) var<storage,read> sun_depth:array<u32>;
@group(0) @binding(2) var<uniform> p:Params;
const RES:u32=1024u;
const EMPTY:u32=0xffffffffu;
@vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4<f32>{
 let xy=vec2<f32>(select(-1.0,3.0,i==1u),select(-1.0,3.0,i==2u));
 return vec4<f32>(xy,0.0,1.0);
}
fn region(k:u32)->vec4<f32>{return select(p.near,p.far,k==1u);}
fn project(world:vec3<f32>,k:u32)->vec3<f32>{
 let r=normalize(cross(vec3<f32>(0.0,1.0,0.0),p.sun.xyz));let u=cross(p.sun.xyz,r);
 let a=region(k);let delta=world-a.xyz;
 return vec3<f32>(vec2<f32>(dot(delta,r),dot(delta,u))/a.w+0.5,2048.0-dot(delta,p.sun.xyz));
}
fn edge(s:vec3<f32>)->f32{
 return smoothstep(0.004,0.055,min(min(s.x,s.y),min(1.0-s.x,1.0-s.y)));
}
fn blocked(s:vec3<f32>,k:u32)->f32{
 let texel=region(k).w/f32(RES);
 let bias=0.035+texel*0.65;
 let center=vec2<i32>(floor(s.xy*f32(RES)));
 var hits=0.0;var weight=0.0;
 for(var y=-1;y<=1;y++){for(var x=-1;x<=1;x++){
  let q=center+vec2<i32>(x,y);
  let w=select(1.0,2.0,x==0&&y==0);weight+=w;
  if any(q<vec2<i32>(0))||any(q>=vec2<i32>(i32(RES))){continue;}
  let d=sun_depth[k*RES*RES+u32(q.x)+u32(q.y)*RES];
  if d!=EMPTY&&s.z>bitcast<f32>(d)+bias{hits+=w;}
 }}
 return hits/weight;
}
@fragment fn fs(@builtin(position) pos:vec4<f32>)->@location(0) vec4<f32>{
 let viewport_depth=textureLoad(scene_depth,vec2<i32>(pos.xy),0);
 let depth=(viewport_depth-p.settings.y)*p.settings.z;
 if depth<=0.0{discard;}
 let uv=(pos.xy-p.viewport.xy)/p.viewport.zw;
 let ndc=vec4<f32>(uv*vec2<f32>(2.0,-2.0)+vec2<f32>(-1.0,1.0),depth,1.0);
 let local=p.inverse_clip*ndc;
 if abs(local.w)<0.0000001{discard;}
 let world=local.xyz/local.w;
 let a=project(world,0u);let wa=edge(a);
 var shadow=0.0;
 if wa>=0.999{shadow=blocked(a,0u);}
 else{
  let b=project(world,1u);let wb=edge(b);
  if wb>0.0{shadow=blocked(b,1u)*wb;}
  if wa>0.0{shadow=mix(shadow,blocked(a,0u),wa);}
 }
 if shadow<=0.0{discard;}
 return vec4<f32>(0.0,0.0,0.0,shadow*p.settings.x);
}
