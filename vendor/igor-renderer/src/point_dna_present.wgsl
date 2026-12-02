// Read-only view of the same 64-bit winner buffer after compute finishes.
struct CompactPixel { color:vec4<f32>, depth:f32 }
fn compact_sign(v:vec2<f32>)->vec2<f32>{
 return select(vec2<f32>(-1.0),vec2<f32>(1.0),v>=vec2<f32>(0.0));
}
fn compact_oct(code:u32)->vec3<f32>{
 let xy=vec2<f32>(f32(code&255u),f32((code>>8u)&255u))*(2.0/255.0)-1.0;
 var n=vec3<f32>(xy,1.0-abs(xy.x)-abs(xy.y));
 if n.z<0.0{n=vec3<f32>((1.0-abs(n.yx))*compact_sign(n.xy),n.z);}
 return normalize(n);
}
fn compact_depth(key:u64)->f32{
 let bits=~u32(key>>32u);
 return bitcast<f32>(select(bits,(bits&0xffffff00u)|128u,NATIVE_SUBPIXEL));
}
fn compact_normal(data:u32)->u32{
 if !NATIVE_SUBPIXEL{return data>>16u;}
 let oct=data>>20u;
 return ((oct&63u)*255u/63u)|((((oct>>6u)&63u)*255u/63u)<<8u);
}
fn compact_key(q:vec2<i32>)->u64{
 let guard=i32(p.flags.z);
 let size=vec2<i32>(p.screen.xy)+vec2<i32>(2*guard);
 let at=q+vec2<i32>(guard);
 if any(at<vec2<i32>(0))||any(at>=size){return u64(0u);}
 return winners[u32(at.x)+u32(at.y)*u32(size.x)];
}
fn compact_ambient(q:vec2<i32>,z:f32)->f32{
 if p.lighting.y<0.5{return 1.0;}
 let radius=i32(clamp(0.40*p.screen.z/max(z,0.1),2.0,9.0));
 let dirs=array<vec2<i32>,8>(vec2<i32>(1,0),vec2<i32>(-1,0),vec2<i32>(0,1),vec2<i32>(0,-1),vec2<i32>(1,1),vec2<i32>(-1,1),vec2<i32>(1,-1),vec2<i32>(-1,-1));
 var occ=0.0;let bias=0.025+z/p.screen.z;
 for(var i=0u;i<8u;i++){
  let key=compact_key(q+dirs[i]*radius);
  if key==u64(0u){continue;}
  let dz=z-compact_depth(key);
  occ+=smoothstep(bias,bias+0.10,dz)*(1.0-smoothstep(0.65,1.8,dz));
 }
 return 1.0-0.50*occ/8.0;
}
// Presentation only: bridge a one-pixel crack if opposite samples
// agree on depth and normal. Never feed an interpolated pixel back
// into the next history or use it for the repair/occlusion mask.
fn compact_gap_key(q:vec2<i32>)->u64{
 let original=compact_key(q);
 if original!=u64(0u)||p.flags.w!=1u{return original;}
 let directions=array<vec2<i32>,4>(vec2<i32>(1,0),vec2<i32>(0,1),vec2<i32>(1,1),vec2<i32>(1,-1));
 var best=u64(0u);var error=1e20;
 for(var i=0u;i<4u;i++){
  let a=compact_key(q-directions[i]);let b=compact_key(q+directions[i]);
  if a==u64(0u)||b==u64(0u){continue;}
  let za=compact_depth(a);let zb=compact_depth(b);
  let dz=abs(za-zb);
  if dz>max(0.0005,min(za,zb)*0.012)||dz>=error{continue;}
  let na=compact_oct(compact_normal(u32(a)));
  let nb=compact_oct(compact_normal(u32(b)));
  if dot(na,nb)<0.80{continue;}
  best=select(b,a,za<=zb);error=dz;
 }
 return best;
}
fn compact_pixel(q:vec2<i32>)->CompactPixel{
 let key=compact_gap_key(q);
 if key==u64(0u){return CompactPixel(vec4<f32>(0.0),0.0);}
 let z=compact_depth(key);
 let data=u32(key);
 var rgb=vec3<f32>(f32(data&31u)/31.0,f32((data>>5u)&63u)/63.0,f32((data>>11u)&31u)/31.0);
 if p.lighting.x>0.5{
  let n=compact_oct(compact_normal(data));
  let leaf=clamp((rgb.g-rgb.r-0.015)*7.0,0.0,1.0);
  let nd=max(dot(n,p.sun.xyz),0.0);
  let wrapped=mix(nd,0.35+0.65*abs(dot(n,p.sun.xyz)),0.65*leaf);
  let diffuse=mix(0.58,wrapped,0.65);
  let hemi=0.85+0.15*clamp(n.y,0.0,1.0);
  let ambient=vec3<f32>(0.48,0.57,0.69)*hemi*compact_ambient(q,z);
  let direct=vec3<f32>(1.05,0.93,0.73)*(0.80*diffuse*smoothstep(-0.04,0.15,p.sun.y));
  let transmission=vec3<f32>(0.12,0.19,0.045)*leaf;
  rgb=sqrt(clamp(rgb*rgb*(ambient+direct+transmission),vec3<f32>(0.0),vec3<f32>(1.0)));
 }
 return CompactPixel(vec4<f32>(rgb,1.0),min(p.eye_near.w/z,1.0));
}
