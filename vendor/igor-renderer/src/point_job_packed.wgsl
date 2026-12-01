// Physical storage layout: eight 16-byte rows. Keep floats bit-exact.
struct PackedJob {
 origin_scale:vec4<f32>,
 lo:vec3<f32>, mark_offset:u32,
 hi:vec3<f32>, control:u32,
 wind:vec4<f32>,
 rotation:vec4<f32>,
 ranges:vec4<u32>,
 sector_lo:vec3<f32>, hierarchy_offset:u32,
 sector_hi:vec3<f32>, owner:u32,
}
@group(0) @binding(6) var<storage,read> jobs:array<PackedJob>;
fn load_job(i:u32)->Job{
 let j=jobs[i];
 return Job(j.origin_scale,j.lo,j.mark_offset,j.hi,j.control&65535u,j.hierarchy_offset,
            (j.control>>16u)&63u,(j.control>>22u)&3u,j.owner,j.wind,j.rotation,
            j.ranges&vec4<u32>(65535u),j.ranges>>vec4<u32>(16u),
            vec4<f32>(j.sector_lo,0.0),vec4<f32>(j.sector_hi,0.0));
}
