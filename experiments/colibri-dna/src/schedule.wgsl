struct Draw {
    vertices: u32,
    count: atomic<u32>,
    first_vertex: u32,
    first_instance: u32,
}

struct ScheduleOutput {
    draws: array<Draw, 5>,
    joint_jobs: atomic<u32>,
}

@group(0) @binding(1) var<storage, read> cylinders: array<Cylinder>;
@group(0) @binding(2) var<storage, read> placements: array<Placement>;
@group(0) @binding(3) var<storage, read_write> jobs: array<Job>;
@group(0) @binding(4) var<storage, read_write> output: ScheduleOutput;

@compute @workgroup_size(64)
fn schedule(@builtin(global_invocation_id) id: vec3<u32>) {
    for (var level = 0u; level < 5u; level++) {
        let tier = frame.tiers[level];
        let first = tier.density.w;
        let count = tier.density.z;
        if id.x < first || id.x >= first + count {
            continue;
        }
        let local = id.x - first;
        let tree = tier.range.x + local / tier.range.z;
        let cylinder = local % tier.range.z;
        let item = cylinders[cylinder];
        if !segment_visible(item, placements[tree]) {
            return;
        }
        let slot = atomicAdd(&output.draws[level].count, 1u);
        if item.options.z != 0u {
            atomicAdd(&output.joint_jobs, 1u);
        }
        jobs[tier.range.w + slot] = Job(tree, cylinder);
        return;
    }
}
