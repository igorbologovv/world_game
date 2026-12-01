@group(0) @binding(2) var<storage,read> winners:array<u64>;
struct PointOutput{
 @builtin(position) clip:vec4<f32>,
 @location(0) @interpolate(flat) color:vec4<f32>,
 @location(1) @interpolate(flat) normal:vec3<f32>,
 @location(2) @interpolate(flat) relative:vec3<f32>,
}
@vertex
fn vs(@builtin(vertex_index) i:u32)->PointOutput{
 let key=winners[i];
 if key==u64(0u){return PointOutput(vec4<f32>(2.0,2.0,2.0,1.0),vec4<f32>(0.0),vec3<f32>(0.0),vec3<f32>(0.0));}
 let pixel=vec2<u32>(i%p.extent.x,i/p.extent.x);
 let c=cells[~u32(key)];let b=max(weights(c,pixel),vec3<f32>(0.0));let n=b/max(dot(b,vec3<f32>(1.0)),1e-30);
 let a=vertices[c.ids.x];let d=vertices[c.ids.y];let e=vertices[c.ids.z];let tile=tile_info[c.ids.w];
 let relative=plant_position(a,tile)*n.x+plant_position(d,tile)*n.y+plant_position(e,tile)*n.z;
 let normal=rotate(a.normal_phase.xyz*n.x+d.normal_phase.xyz*n.y+e.normal_phase.xyz*n.z,tile.rotation);
 let color=a.color*n.x+d.color*n.y+e.color*n.z;
 let ndc=(vec2<f32>(pixel)+0.5)/vec2<f32>(p.extent.xy)*vec2<f32>(2.0,-2.0)+vec2<f32>(-1.0,1.0);
 return PointOutput(vec4<f32>(ndc,bitcast<f32>(u32(key>>32u)),1.0),color,normal,relative);
}
@fragment
fn fs(input:PointOutput)->@location(0) vec4<f32>{
 if p.tasks.z!=0u{return vec4<f32>(1.0,0.05,0.8,1.0);}
 let normal=input.normal/max(length(input.normal),0.00001);
 let radial=normalize(p.eye.xyz+input.relative);
 let sun=p.light.xyz/max(length(p.light.xyz),0.00001);
 let daylight=smoothstep(-0.04,0.15,dot(sun,radial));
 let diffuse=abs(dot(normal,sun));
 let ambient=vec3<f32>(0.48,0.57,0.69)*(0.85+0.15*abs(dot(normal,radial)));
 let direct=vec3<f32>(1.05,0.93,0.73)*0.80*diffuse*daylight;
 return vec4<f32>(max(input.color.rgb*(ambient+direct)*p.light.w,vec3<f32>(0.0)),1.0);
}
