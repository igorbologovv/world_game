// One invocation owns one pixel for the entire frame. No atomic operations.
const MISS:f32=1e30;
const TAU:f32=6.28318530718;
struct Ray{origin:vec3<f32>,dir:vec3<f32>,ex:vec3<f32>,ey:vec3<f32>}
struct Hit{z:f32,descriptor:u32,uv:vec2<f32>,normal:vec3<f32>}
fn empty_hit()->Hit{return Hit(MISS,0u,vec2<f32>(0.0),vec3<f32>(0.0,1.0,0.0));}
fn box_interval(n:Node,r:Ray,limit:f32)->vec2<f32>{
 var lo=p.eye_near.w;var hi=limit;
 for(var i=0u;i<3u;i++){
  if abs(r.dir[i])<1e-12{
   if r.origin[i]<n.lo[i]||r.origin[i]>n.hi[i]{return vec2<f32>(MISS,-MISS);}
  }else{
   let a=(n.lo[i]-r.origin[i])/r.dir[i];let b=(n.hi[i]-r.origin[i])/r.dir[i];
   lo=max(lo,min(a,b));hi=min(hi,max(a,b));
  }
 }
 return vec2<f32>(lo,hi);
}
fn roots(a:f32,b:f32,c:f32)->vec2<f32>{
 // a*z*z + 2*b*z + c
 if abs(a)<1e-12{
  if abs(b)<1e-12{return vec2<f32>(MISS);}
  return vec2<f32>(-c/(2.0*b),MISS);
 }
 let disc=b*b-a*c;if disc<0.0{return vec2<f32>(MISS);}
 let q=-b-select(-sqrt(disc),sqrt(disc),b>=0.0);
 if abs(q)<1e-12{return vec2<f32>(-b/a);}
 let x=q/a;let y=c/q;return vec2<f32>(min(x,y),max(x,y));
}
fn angle(v:vec3<f32>,q:vec4<f32>)->f32{
 let local=rotate_point(v,vec4<f32>(-q.xyz,q.w));
 return fract(atan2(local.y,local.x)/TAU+1.0);
}
struct Surface{sample_result:LocalSample,dt:vec3<f32>,df:vec3<f32>}
// Same baked polynomial and rational frame basis as the native point
// renderer. Compute position and both derivatives in one evaluation.
// The fork correction remains the original validated function.
fn smooth_base(d:u32,c:TubeCurve,t:f32,f:f32)->Surface{
 let poly=native_polynomial(c,d,t);
 let basis=native_basis(c,d,t,true);
 let sn=sin(f*TAU);let cs=cos(f*TAU);
 let radial=basis.ex*cs+basis.ey*sn;
 let tangent=basis.ey*cs-basis.ex*sn;
 let radius=poly.value.w;
 let dt=poly.derivative.xyz+poly.derivative.w*radial+radius*(basis.dx*cs+basis.dy*sn);
 let df=tangent*(radius*TAU);
 let n=cross(tangent,dt);
 var normal=radial;
 if dot(n,n)>1e-14{normal=normalize(n);}
 let pos=poly.value.xyz+radius*radial;
 return Surface(LocalSample(pos,0u,vec3<f32>(0.0),true,d|(oct_encode(normal)<<16u),vec2<f32>(t,f)),dt,df);
}
fn smooth_join(d:u32,c:TubeCurve,t:f32,f:f32)->LocalSample{
 return finish_cylinder(d,smooth_base(d,c,t,f).sample_result);
}
fn surface_eval(d:u32,uv:vec2<f32>)->Surface{
 let t=uv.x;let f=fract(uv.y);
 if palette[recipe_base+d+12u]==4u{
  let c=tube_curve(d);
  var s=smooth_base(d,c,t,f);
  // Only genuinely linked rings need the expensive corrected derivative.
  let poly=native_polynomial(c,d,t);
  if c.margin>0.0&&fork_ring_near(d,poly.value.xyz,poly.value.w,c.margin){
   s.sample_result=finish_cylinder(d,s.sample_result);
   let a_t=max(0.0,t-0.001);let b_t=min(1.0,t+0.001);
   let x=smooth_join(d,c,a_t,f);let y=smooth_join(d,c,b_t,f);
   s.dt=(y.pos-x.pos)/max(b_t-a_t,1e-5);
   let u=smooth_join(d,c,t,fract(f-0.001));let v=smooth_join(d,c,t,fract(f+0.001));
   s.df=(v.pos-u.pos)*500.0;
  }
  return s;
 }
 let a=cylinder_end(d);let b=cylinder_end(d+4u);
 let sn=sin(f*TAU);let cs=cos(f*TAU);
 let ring=vec3<f32>(cs,sn,0.0);let angular=vec3<f32>(-sn,cs,0.0);
 let q0=cylinder_frame(d+8u);let q1=cylinder_frame(d+10u);
 let p0=a.xyz+rotate_point(ring,q0)*a.w;
 let p1=b.xyz+rotate_point(ring,q1)*b.w;
 let dt=p1-p0;let tangent=mix(rotate_point(angular,q0)*a.w,rotate_point(angular,q1)*b.w,t);
 let n=cross(tangent,dt);
 var normal=rotate_point(ring,q0);
 if dot(n,n)>1e-14{normal=normalize(n);}
 let s=LocalSample(mix(p0,p1,t),0u,vec3<f32>(0.0),true,d|(oct_encode(normal)<<16u),vec2<f32>(t,f));
 return Surface(s,dt,tangent*TAU);
}
fn final_sample(d:u32,uv:vec2<f32>)->LocalSample{
 if palette[recipe_base+d+12u]==4u{
  let c=tube_curve(d);
  return smooth_join(d,c,uv.x,fract(uv.y));
 }
 return cylinder_at(d,uv.x,uv.y,false,false);
}
fn smooth_seed(d:u32,c:TubeCurve,t:f32,pos:vec3<f32>)->f32{
 let poly=native_polynomial(c,d,t);let basis=native_basis(c,d,t,true);
 let delta=pos-poly.value.xyz;
 return fract(atan2(dot(delta,basis.ey),dot(delta,basis.ex))/TAU+1.0);
}
fn accept(d:u32,r:Ray,s:LocalSample,limit:f32)->Hit{
 let z=dot(s.pos-r.origin,r.dir)/dot(r.dir,r.dir);
 // z is camera forward depth, even after the uniform local scale.
 if !s.valid||!(z>=p.eye_near.w&&z<limit){return empty_hit();}
 let v=s.pos-r.origin-r.dir*z;
 // Subpixel residual in model space. Do not invent coverage by splatting.
 let tolerance=max(0.000001,0.10*z*length(r.dir)/max(p.right.w,p.screen.z));
 if dot(v,v)>tolerance*tolerance||!mask_coverage(s.descriptor,s.bary){return empty_hit();}
 return Hit(z,d,s.bary,oct_decode(s.descriptor>>16u));
}
fn refine(d:u32,r:Ray,uv0:vec2<f32>,limit:f32)->Hit{
 var uv=uv0;
 for(var i=0u;i<5u;i++){
  let s=surface_eval(d,uv);
  let v=s.sample_result.pos-r.origin;
  let residual=vec2<f32>(dot(v,r.ex),dot(v,r.ey));
  // Return an already converged accepted sample without another decode.
  let z=dot(v,r.dir)/dot(r.dir,r.dir);
  let tol=max(0.000001,0.025*z*length(r.dir)/max(p.right.w,p.screen.z));
  if dot(residual,residual)<=tol*tol{
   let hit=accept(d,r,s.sample_result,limit);
   if hit.z<MISS{return hit;}
  }
  let a=vec2<f32>(dot(s.dt,r.ex),dot(s.dt,r.ey));
  let b=vec2<f32>(dot(s.df,r.ex),dot(s.df,r.ey));
  let det=a.x*b.y-a.y*b.x;
  if abs(det)<1e-14{break;}
  let delta=vec2<f32>(b.y*residual.x-b.x*residual.y,a.x*residual.y-a.y*residual.x)/det;
  if dot(delta,delta)<1e-12{break;}
  uv=vec2<f32>(clamp(uv.x-clamp(delta.x,-0.4,0.4),0.0,1.0),fract(uv.y-clamp(delta.y,-0.20,0.20)));
 }
 return accept(d,r,final_sample(d,uv),limit);
}
// Chord-frustum roots seed the bounded inverse solve on the original
// Hermite surface. Split the chord on curved spans if the coarse seed
// misses. This is a numerical intersection, not a proof of all roots.
fn chord_hits(d:u32,r:Ray,a:vec4<f32>,b:vec4<f32>,t0:f32,t1:f32,limit:f32)->Hit{
 var best=empty_hit();
 let v=b.xyz-a.xyz;let l2=dot(v,v);if l2<1e-14{return best;}
 let o=r.origin-a.xyz;let u=dot(o,v)/l2;let du=dot(r.dir,v)/l2;
 let ro=o-v*u;let rd=r.dir-v*du;let dr=b.w-a.w;
 let radius=a.w+dr*u;let slope=dr*du;
 let zroots=roots(dot(rd,rd)-slope*slope,dot(ro,rd)-radius*slope,dot(ro,ro)-radius*radius);
 for(var i=0u;i<2u;i++){
  let z=zroots[i];let s=u+du*z;
  if !(z>=p.eye_near.w&&z<min(limit,best.z)&&s>=-0.3&&s<=1.3){continue;}
  let t=mix(t0,t1,clamp(s,0.0,1.0));
  let pos=r.origin+r.dir*z;
  var f=0.0;
  if palette[recipe_base+d+12u]==4u{
   f=smooth_seed(d,tube_curve(d),t,pos);
  }else{
   let center=mix(cylinder_end(d).xyz,cylinder_end(d+4u).xyz,t);
   let q=normalize(mix(cylinder_frame(d+8u),cylinder_frame(d+10u),t));
   f=angle(pos-center,q);
  }
  let hit=refine(d,r,vec2<f32>(t,f),min(limit,best.z));
  if hit.z<best.z{best=hit;}
 }
 return best;
}
fn intersect(d:u32,r:Ray,interval:vec2<f32>,limit:f32)->Hit{
 let a=cylinder_end(d);let b=cylinder_end(d+4u);let kind=palette[recipe_base+d+12u];
 var best=empty_hit();
 if kind==3u{
  let o=r.origin-a.xyz;
  let zr=roots(dot(r.dir,r.dir),dot(o,r.dir),dot(o,o)-a.w*a.w);
  for(var i=0u;i<2u;i++){
   let z=zr[i];if !(z>=p.eye_near.w&&z<min(limit,best.z)){continue;}
   let n=normalize(o+r.dir*z);
   let uv=vec2<f32>((n.z+1.0)*0.5,fract(atan2(n.y,n.x)/TAU+1.0));
   let h=accept(d,r,cylinder_at(d,uv.x,uv.y,false,true),min(limit,best.z));
   if h.z<best.z{best=h;}
  }
  return best;
 }
 if kind==1u||kind==2u{
  let start=kind==1u;let e=select(b,a,start);
  let q=cylinder_frame(select(d+10u,d+8u,start));let n=rotate_point(vec3<f32>(0.0,0.0,1.0),q);
  let denom=dot(r.dir,n);if abs(denom)<1e-10{return best;}
  let z=dot(e.xyz-r.origin,n)/denom;if !(z>=p.eye_near.w&&z<limit){return best;}
  let v=r.origin+r.dir*z-e.xyz;let rad=dot(v,v)/max(e.w*e.w,1e-14);
  if rad>1.0{return best;}
  return accept(d,r,cylinder_at(d,rad,angle(v,q),false,true),limit);
 }
 best=chord_hits(d,r,a,b,0.0,1.0,limit);
 if kind==4u&&best.z==MISS{
  let c=tube_curve(d);
  let mid=native_polynomial(c,d,0.5).value;
  best=chord_hits(d,r,a,mid,0.0,0.5,limit);
  let other=chord_hits(d,r,mid,b,0.5,1.0,min(limit,best.z));if other.z<best.z{best=other;}
  // Near tangent/fork bulges can have no chord root. Try a local seed
  // from the middle of the conservative ray interval.
  if best.z==MISS{
   let pos=r.origin+r.dir*((interval.x+interval.y)*0.5);
   let chord=b.xyz-a.xyz;let t=clamp(dot(pos-a.xyz,chord)/max(dot(chord,chord),1e-14),0.0,1.0);
   best=refine(d,r,vec2<f32>(t,smooth_seed(d,c,t,pos)),limit);
  }
 }
 return best;
}
@compute @workgroup_size(8,8,1)
fn screen_render(@builtin(global_invocation_id) id:vec3<u32>,@builtin(workgroup_id) group:vec3<u32>){
 let size=vec2<u32>(p.screen.xy);
 if any(id.xy>=size){return;}
 let xy=(vec2<f32>(id.xy)+0.5-p.screen.xy*0.5-p.atmosphere.zw)/vec2<f32>(p.right.w,p.screen.z);
 let ray=p.forward.xyz+p.right.xyz*xy.x-p.up.xyz*xy.y;
 let ex=normalize(cross(ray,p.up.xyz));let ey=normalize(cross(ray,ex));
 let tile=group.x+group.y*((size.x+7u)/8u);
 let first=lists[2u*tile];let count=lists[2u*tile+1u];
 var best=empty_hit();var winner=0u;
 for(var j=0u;j<count;j++){
  let at=first+j*5u;let lower=bitcast<f32>(lists[at+2u]);
  // Sorted by conservative lower depth, not object center. A filled
  // pixel stops only when no remaining subtree can be nearer.
  if lower>=best.z{break;}
  let lane=(id.x&7u)+8u*(id.y&7u);
  if (lists[at+3u+(lane>>5u)]&(1u<<(lane&31u)))==0u{continue;}
  let instance_id=lists[at];let instance=instances[instance_id];recipe_base=instance.info.x;
  let r=Ray(instance.origin_scale.xyz,rotate_point(ray,instance.inverse)*instance.origin_scale.w,rotate_point(ex,instance.inverse),rotate_point(ey,instance.inverse));
  var i=lists[at+1u];let end=nodes[i].escape;
  while i<end{
   let n=nodes[i];let interval=box_interval(n,r,best.z);
   if interval.x>interval.y||interval.x>=best.z{i=n.escape;continue;}
   if n.descriptor!=0xffffffffu{
    let h=intersect(n.descriptor,r,interval,best.z);
    if h.z<best.z{best=h;winner=instance_id;}
   }
   i+=1u;
  }
 }
 var packed=u64(0u);
 if best.z<MISS{
  let instance=instances[winner];recipe_base=instance.info.x;
  let local_normal=oct_encode(best.normal);
  let rgb=vec3<u32>(round(detailed_rgb(best.descriptor|(local_normal<<16u),best.uv)*vec3<f32>(31.0,63.0,31.0)));
  let normal=oct_encode(rotate_point(best.normal,vec4<f32>(-instance.inverse.xyz,instance.inverse.w)));
  packed=(u64(~bitcast<u32>(best.z))<<32u)|u64((normal<<16u)|rgb.x|(rgb.y<<5u)|(rgb.z<<11u));
 }
 output_keys[id.x+id.y*size.x]=packed;
}

 // Collective packet path: one shared cursor through the reference list
 // AND through each selected subtree. Every lane still owns its output.
 // A hit is not final until the next conservative depth lower bound passes it.
var<workgroup> packet_header:vec2<u32>;
var<workgroup> packet_ref:vec4<u32>;
var<workgroup> packet_mask:vec2<u32>;
var<workgroup> packet_instance:Instance;
var<workgroup> packet_node:Node;
var<workgroup> packet_state:vec4<u32>;
var<workgroup> packet_meta:vec2<u32>;
var<workgroup> packet_next:u32;
var<workgroup> packet_done:array<atomic<u32>,2>;
var<workgroup> packet_vote:array<atomic<u32>,8>;

// Use the identical analytic evaluator in both modes. Common bounds,
// descriptor IDs, instance transform and traversal cursor are loaded once
// by lane zero. Surface roots, UV and color remain pixel-specific.
@compute @workgroup_size(8,8,1)
fn screen_packet(@builtin(global_invocation_id) id:vec3<u32>,
 @builtin(workgroup_id) group:vec3<u32>,@builtin(local_invocation_index) lane:u32){
 let size=vec2<u32>(p.screen.xy);
 let inside=all(id.xy<size);
 let bit=1u<<(lane&31u);let word=lane>>5u;
 let tile=group.x+group.y*((size.x+7u)/8u);
 if lane==0u{
  packet_header=vec2<u32>(lists[2u*tile],lists[2u*tile+1u]);
  atomicStore(&packet_done[0],0u);atomicStore(&packet_done[1],0u);
 }
 let header=workgroupUniformLoad(&packet_header);
 var finished=!inside;
 if finished{atomicOr(&packet_done[word],bit);}
 let xy=(vec2<f32>(id.xy)+0.5-p.screen.xy*0.5-p.atmosphere.zw)/vec2<f32>(p.right.w,p.screen.z);
 let ray=p.forward.xyz+p.right.xyz*xy.x-p.up.xyz*xy.y;
 let ex=normalize(cross(ray,p.up.xyz));let ey=normalize(cross(ray,ex));
 var best=empty_hit();var winner=0u;
 // Even off-screen lanes participate in synchronization. No early returns.
 workgroupBarrier();
 for(var j=0u;j<header.y;j++){
  if lane==0u{
   let at=header.x+5u*j;
   packet_ref=vec4<u32>(lists[at],lists[at+1u],lists[at+2u],0u);
   packet_mask=vec2<u32>(lists[at+3u],lists[at+4u]);
  }
  let reference=workgroupUniformLoad(&packet_ref);
  let mask=packet_mask;
  let lower=bitcast<f32>(reference.z);
  // First cube: no preceding occluder. Subsequent cubes: mark final
  // pixels only when the ordered lower bound proves they cannot change.
  if j!=0u&&!finished&&best.z<=lower{
   finished=true;atomicOr(&packet_done[word],bit);
  }
  workgroupBarrier();
  if lane==0u{
   let done=vec2<u32>(atomicLoad(&packet_done[0]),atomicLoad(&packet_done[1]));
   if all(done==vec2<u32>(0xffffffffu)){
    packet_state=vec4<u32>(0u);
   }else if all((mask&~done)==vec2<u32>(0u)){
    packet_state=vec4<u32>(1u,0u,0u,0u);
   }else{
    packet_instance=instances[reference.x];
    packet_node=nodes[reference.y];
    packet_state=vec4<u32>(2u,packet_node.escape,packet_node.descriptor,0u);
   }
  }
  let state=workgroupUniformLoad(&packet_state);
  if state.x==0u{break;}
  if state.x==1u{continue;}
  let active_lane=!finished&&((mask[word]&bit)!=0u);
  let instance=packet_instance;
  recipe_base=instance.info.x;
  var r=Ray(vec3<f32>(0.0),vec3<f32>(0.0,0.0,1.0),vec3<f32>(1.0,0.0,0.0),vec3<f32>(0.0,1.0,0.0));
  if active_lane{
   r=Ray(instance.origin_scale.xyz,rotate_point(ray,instance.inverse)*instance.origin_scale.w,rotate_point(ex,instance.inverse),rotate_point(ey,instance.inverse));
  }
  var i=reference.y;
  let end=state.y;
  // Single preorder cursor; a whole subtree is skipped if no active ray
  // can intersect its box before the best depth. Vote only on internals.
  loop{
   if i>=end{break;}
   if i!=reference.y{
    if lane==0u{
     packet_node=nodes[i];
     packet_meta=vec2<u32>(packet_node.escape,packet_node.descriptor);
    }
   }else if lane==0u{packet_meta=state.yz;}
   let node_info=workgroupUniformLoad(&packet_meta);
   let n=packet_node;
   var interval=vec2<f32>(MISS,-MISS);
   if active_lane{interval=box_interval(n,r,best.z);}
   let relevant=active_lane&&interval.x<=interval.y&&interval.x<best.z;
   if node_info.y==0xffffffffu{
    // Eight row-local vote words rather than contending on one word.
    if lane<8u{atomicStore(&packet_vote[lane],0u);}
    workgroupBarrier();
    if relevant{atomicOr(&packet_vote[lane>>3u],1u<<(lane&7u));}
    workgroupBarrier();
    if lane==0u{
     var any_hit=0u;
     for(var row=0u;row<8u;row++){any_hit|=atomicLoad(&packet_vote[row]);}
     packet_next=select(node_info.x,i+1u,any_hit!=0u);
    }
    i=workgroupUniformLoad(&packet_next);
   }else{
    if relevant{
     let h=intersect(node_info.y,r,interval,best.z);
     if h.z<best.z{best=h;winner=reference.x;}
    }
    // Complete all reads before lane zero replaces the shared node.
    workgroupBarrier();
    i+=1u;
   }
  }
  workgroupBarrier();
 }
 if inside{
  var packed=u64(0u);
  if best.z<MISS{
   let instance=instances[winner];recipe_base=instance.info.x;
   let local_normal=oct_encode(best.normal);
   let rgb=vec3<u32>(round(detailed_rgb(best.descriptor|(local_normal<<16u),best.uv)*vec3<f32>(31.0,63.0,31.0)));
   let normal=oct_encode(rotate_point(best.normal,vec4<f32>(-instance.inverse.xyz,instance.inverse.w)));
   packed=(u64(~bitcast<u32>(best.z))<<32u)|u64((normal<<16u)|rgb.x|(rgb.y<<5u)|(rgb.z<<11u));
  }
  output_keys[id.x+id.y*size.x]=packed;
 }
}
