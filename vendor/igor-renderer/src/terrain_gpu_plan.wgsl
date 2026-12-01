// The host replaces the common cell binding with read_write for this pass.
@group(0) @binding(5) var<storage,read_write> lists:array<u32>;
@group(0) @binding(6) var<storage,read_write> counts:array<atomic<u32>>;
fn project(v:vec3<f32>)->vec4<f32>{
 return p.clip*vec4<f32>(dot(v,p.right.xyz),dot(v,p.up.xyz),-dot(v,p.forward.xyz),1.0);
}
fn plane(q:vec4<f32>,i:u32)->f32{
 switch i {
  case 0u:{return q.x+q.w;} case 1u:{return q.w-q.x;}
  case 2u:{return q.y+q.w;} case 3u:{return q.w-q.y;}
  case 4u:{return q.z;} default:{return q.w-q.z;}
 }
}
fn screen(q:vec4<f32>)->vec2<f32>{
 return (q.xy/q.w*vec2<f32>(0.5,-0.5)+0.5)*vec2<f32>(p.extent.xy);
}
fn bounds_for(a:vec4<f32>,b:vec4<f32>,c:vec4<f32>)->vec4<u32>{
 let extent=vec2<f32>(p.extent.xy);
 var lo=vec2<f32>(1e30);var hi=vec2<f32>(-1e30);
 for(var k=0u;k<6u;k++){
  if plane(a,k)<0.0&&plane(b,k)<0.0&&plane(c,k)<0.0{return vec4<u32>(0u);}
 }
 if min(a.w,min(b.w,c.w))>0.00001 {
  // Perspective maps an edge to a straight segment; positive w makes
  // the projected vertex AABB conservative even across clip planes.
  let x=screen(a);let y=screen(b);let z=screen(c);
  lo=min(x,min(y,z));hi=max(x,max(y,z));
 }else{
  // Only near/eye-plane crossings need full homogeneous clipping.
  var poly:array<vec4<f32>,12>;poly[0]=a;poly[1]=b;poly[2]=c;
  var len=3u;
  for(var k=0u;k<6u;k++){
   if len==0u{return vec4<u32>(0u);}
   var next:array<vec4<f32>,12>;var count=0u;
   var prev=poly[len-1u];var dp=plane(prev,k);
   for(var j=0u;j<len;j++){
    let cur=poly[j];let dc=plane(cur,k);
    if (dp>=0.0)!=(dc>=0.0){next[count]=prev+(cur-prev)*(dp/(dp-dc));count+=1u;}
    if dc>=0.0{next[count]=cur;count+=1u;}
    prev=cur;dp=dc;
   }
   poly=next;len=count;
  }
  if len==0u{return vec4<u32>(0u);}
  for(var j=0u;j<len;j++){
   if poly[j].w<=0.0{return vec4<u32>(0u,0u,p.extent.x,p.extent.y);}
   let xy=screen(poly[j]);lo=min(lo,xy);hi=max(hi,xy);
  }
 }
 let low=vec2<u32>(clamp(floor(lo)-1.0,vec2<f32>(0.0),extent));
 let high=vec2<u32>(clamp(ceil(hi)+1.0,vec2<f32>(0.0),extent));
 if any(high<=low){return vec4<u32>(0u);}
 return vec4<u32>(low,high-low);
}
fn local_homogeneous(q:vec4<f32>,origin:vec2<f32>)->vec3<f32>{
 let half_size=0.5*vec2<f32>(p.extent.xy);
 return vec3<f32>(fma(q.xy,half_size*vec2<f32>(1.0,-1.0),(half_size-origin)*q.w),q.w);
}
@compute @workgroup_size(128)
fn prepare_cells(@builtin(workgroup_id) g:vec3<u32>,@builtin(local_invocation_index) lane:u32){
 let id=(g.x+g.y*p.tasks.y)*128u+lane;
 if id>=p.tasks.x{return;}
 let ti=id/p.tasks.w;
 let desc=tile_info[ti];let grid=desc.data.y;let stride=grid+1u;
 let cell=(id%p.tasks.w)/2u;
 let a=desc.data.x+(cell/grid)*stride+cell%grid;
 let b=a+1u;let c=a+stride;let d=c+1u;
 let ids=select(vec3<u32>(a,b,c),vec3<u32>(d,c,b),(id&1u)!=0u);
 let qa=project(vertices[ids.x].position_height.xyz+desc.offset.xyz);
 let qb=project(vertices[ids.y].position_height.xyz+desc.offset.xyz);
 let qc=project(vertices[ids.z].position_height.xyz+desc.offset.xyz);
 let bounds=bounds_for(qa,qb,qc);
 if bounds.z==0u||bounds.w==0u{return;}
 // Inverse homogeneous map in screen-local coordinates. Cross products
 // form inverse rows directly, with no division by individual clip.w.
 let origin=vec2<f32>(bounds.xy)+0.5;
 let ha=local_homogeneous(qa,origin);let hb=local_homogeneous(qb,origin);let hc=local_homogeneous(qc,origin);
 // Subtract common terms before crossing to avoid cancellation on small
 // projected regions; algebraically these are the inverse's cofactors.
 let db=hb-ha;let dc=hc-ha;
 let r1=cross(dc,ha);let r2=cross(ha,db);
 let r0=cross(db,dc)-r1-r2;
 let det=dot(ha,cross(db,dc));
 if !(abs(det)>1e-18){return;}
 let inv=1.0/det;
 let row0=vec4<f32>(r0*inv,qa.z);
 let row1=vec4<f32>(r1*inv,qb.z);
 let row2=vec4<f32>(r2*inv,qc.z);
 cells[id]=Cell(row0,row1,row2,bounds,vec4<u32>(ids,ti));
 let area=bounds.z*bounds.w;
 var band=0u;if area>64u{band=1u;}if area>2048u{band=2u;}
 let index=atomicAdd(&counts[band],1u);
 lists[band*p.tasks.x+index]=id;
}
