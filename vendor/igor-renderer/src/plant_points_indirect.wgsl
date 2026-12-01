// Plant-specific indirect layout. Width is bounded by the actual device.
// The consumer uses builtin num_workgroups, so padding cannot alias jobs.
@group(0) @binding(6) var<storage,read> counts:array<u32>;
@group(0) @binding(7) var<storage,read_write> args:array<u32>;
@compute @workgroup_size(1)
fn finish(){
 let groups=vec3<u32>((counts[0]+7u)/8u,counts[1],counts[2]*16u);
 for(var i=0u;i<3u;i++){
  args[3u*i]=min(groups[i],PAINT_WIDTH);
  args[3u*i+1u]=max(1u,groups[i]/PAINT_WIDTH+select(0u,1u,groups[i]%PAINT_WIDTH!=0u));
  args[3u*i+2u]=1u;
 }
}
