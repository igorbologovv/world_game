struct Params { eye_near:vec4<f32>,forward:vec4<f32>,right:vec4<f32>,up:vec4<f32>,screen:vec4<f32>,flags:vec4<u32>,wind:vec4<f32>,sun:vec4<f32>,shadow0:vec4<f32>,shadow1:vec4<f32>,lighting:vec4<f32>,atmosphere:vec4<f32>,viewport:vec4<f32> }
struct Node{lo:vec3<f32>,escape:u32,hi:vec3<f32>,descriptor:u32}
struct Instance{origin_scale:vec4<f32>,inverse:vec4<f32>,info:vec4<u32>}
@group(0) @binding(0) var<uniform> p:Params;
@group(0) @binding(1) var<storage,read> nodes:array<Node>;
@group(0) @binding(2) var<storage,read> instances:array<Instance>;
@group(0) @binding(3) var<storage,read> lists:array<u32>;
@group(0) @binding(4) var<storage,read> palette:array<u32>;
@group(0) @binding(5) var<storage,read_write> output_keys:array<u64>;
var<private> recipe_base:u32;
const NATIVE_CYLINDERS:bool=true;
const NATIVE_FAST:bool=true;
const NATIVE_SURFACE:bool=true;
fn rotate_point(q:vec3<f32>,rotation:vec4<f32>)->vec3<f32>{
 let t=2.0*cross(rotation.xyz,q);return q+rotation.w*t+cross(rotation.xyz,t);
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
fn recipe_word(i:u32)->u32{return cylinder_word(i);}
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
