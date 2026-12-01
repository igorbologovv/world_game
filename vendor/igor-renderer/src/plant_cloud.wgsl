// Actual independent points. The only geometry primitive is PointList.
struct Params {
 clip:mat4x4<f32>,eye:vec4<f32>,right:vec4<f32>,up:vec4<f32>,forward:vec4<f32>,
 light:vec4<f32>,clearing:vec4<f32>,extent:vec4<u32>,tasks:vec4<u32>,
}
struct TileDesc { offset:vec4<f32>,rotation:vec4<f32>,scale:vec4<f32>,lo:vec4<f32>,extent:vec4<f32>,data:vec4<u32> }
@group(0) @binding(0) var<uniform> p:Params;
@group(0) @binding(1) var<storage,read> points:array<vec4<u32>>;
@group(0) @binding(2) var<storage,read> tiles:array<TileDesc>;
@group(0) @binding(3) var<storage,read> jobs:array<vec2<u32>>;
fn rotate(v:vec3<f32>,q:vec4<f32>)->vec3<f32>{let t=2.0*cross(q.xyz,v);return v+q.w*t+cross(q.xyz,t);}
struct Out {
 @builtin(position) clip:vec4<f32>,
 @location(0) @interpolate(flat) color:vec4<f32>,
 @location(1) @interpolate(flat) normal_fade:vec4<f32>,
 @location(2) @interpolate(flat) relative:vec3<f32>,
}
fn invalid()->Out{return Out(vec4<f32>(2.0,2.0,2.0,1.0),vec4<f32>(0.0),vec4<f32>(0.0),vec3<f32>(0.0));}
@vertex
fn vs(@builtin(vertex_index) i:u32)->Out{
 let job=jobs[i/128u];let tile=tiles[job.x];let local=job.y+i%128u;
 if local>=tile.data.y{return invalid();}
 let pt=points[tile.data.x+local];
 var pos=(vec3<f32>(f32(pt.x&65535u),f32(pt.x>>16u),f32(pt.y&65535u))/65535.0*tile.extent.xyz+tile.lo.xyz)*tile.scale.xyz;
 var w=f32((pt.y>>16u)&255u)*(0.17/255.0);
 var phase=f32(pt.y>>24u)*(6.28318530718/255.0);
 if tile.data.z!=0u{w=clamp(pos.y*0.095,0.0,0.17);phase=tile.scale.w;}
 if w>0.0{
  let t=p.clearing.x;
  let gust=0.64*sin(t*1.3+phase)+0.36*sin(t*2.8+phase*1.6);
  let flutter=sin(t*4.4+phase*2.1);
  pos.x+=w*gust;pos.z+=w*(gust*0.43+flutter*0.27);
 }
 let relative=rotate(pos,tile.rotation)+tile.offset.xyz;
 let clip=p.clip*vec4<f32>(dot(relative,p.right.xyz),dot(relative,p.up.xyz),-dot(relative,p.forward.xyz),1.0);
 if clip.w<=0.0||clip.z<=0.0||clip.z>clip.w{return invalid();}
 let normal=rotate((unpack4x8unorm(pt.z).xyz*2.0-1.0)/max(abs(tile.scale.xyz),vec3<f32>(0.00001)),tile.rotation);
 return Out(clip,unpack4x8unorm(pt.w),vec4<f32>(normal,tile.offset.w),relative);
}
@fragment
fn fs(input:Out)->@location(0) vec4<f32>{
 let threshold=fract(52.9829189*fract(dot(floor(input.clip.xy),vec2<f32>(0.06711056,0.00583715))));
 if threshold>=input.normal_fade.w{discard;}
 if p.tasks.z!=0u{return vec4<f32>(1.0,0.05,0.8,1.0);}
 let normal=input.normal_fade.xyz/max(length(input.normal_fade.xyz),0.00001);
 let radial=normalize(p.eye.xyz+input.relative);
 let sun=p.light.xyz/max(length(p.light.xyz),0.00001);
 let daylight=smoothstep(-0.04,0.15,dot(sun,radial));
 let diffuse=abs(dot(normal,sun));
 let ambient=vec3<f32>(0.48,0.57,0.69)*(0.85+0.15*abs(dot(normal,radial)));
 let direct=vec3<f32>(1.05,0.93,0.73)*0.80*diffuse*daylight;
 return vec4<f32>(max(input.color.rgb*(ambient+direct)*p.light.w,vec3<f32>(0.0)),1.0);
}
