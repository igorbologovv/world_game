@group(0) @binding(2) var<storage,read_write> winners:array<atomic<u64>>;
@group(0) @binding(5) var<storage,read> lists:array<u32>;
@group(0) @binding(6) var<storage,read> counts:array<u32>;
fn candidate(c:Cell,id:u32,i:u32){
 let pixel=c.bounds.xy+vec2<u32>(i%c.bounds.z,i/c.bounds.z);
 let b=weights(c,pixel);let total=dot(b,vec3<f32>(1.0));
 if total<=0.0||any(b<vec3<f32>(-1e-5*total)){return;}
 let coverage=tile_info[c.ids.w].offset.w;
 let threshold=fract(52.9829189*fract(dot(vec2<f32>(pixel),vec2<f32>(0.06711056,0.00583715))));
 if threshold>=coverage{return;}
 let depth=dot(b,vec3<f32>(c.row0.w,c.row1.w,c.row2.w));
 if !(depth>0.0&&depth<=1.0){return;}
 atomicMax(&winners[pixel.x+pixel.y*p.extent.x],(u64(bitcast<u32>(depth))<<32u)|u64(~id));
}
@compute @workgroup_size(128)
fn paint_small(@builtin(workgroup_id) g:vec3<u32>,@builtin(num_workgroups) dims:vec3<u32>,@builtin(local_invocation_index) lane:u32){
 let index=(g.x+g.y*dims.x)*8u+lane/16u;
 if index>=counts[0]{return;}
 let id=lists[index];let c=cells[id];let n=c.bounds.z*c.bounds.w;
 for(var i=lane%16u;i<n;i+=16u){candidate(c,id,i);}
}
@compute @workgroup_size(128)
fn paint_medium(@builtin(workgroup_id) g:vec3<u32>,@builtin(num_workgroups) dims:vec3<u32>,@builtin(local_invocation_index) lane:u32){
 let index=g.x+g.y*dims.x;
 if index>=counts[1]{return;}
 let id=lists[p.tasks.x+index];let c=cells[id];let n=c.bounds.z*c.bounds.w;
 for(var i=lane;i<n;i+=128u){candidate(c,id,i);}
}
@compute @workgroup_size(128)
fn paint_large(@builtin(workgroup_id) g:vec3<u32>,@builtin(num_workgroups) dims:vec3<u32>,@builtin(local_invocation_index) lane:u32){
 let group=g.x+g.y*dims.x;let index=group/16u;
 if index>=counts[2]{return;}
 let id=lists[2u*p.tasks.x+index];let c=cells[id];let n=c.bounds.z*c.bounds.w;
 for(var i=(group%16u)*128u+lane;i<n;i+=2048u){candidate(c,id,i);}
}
