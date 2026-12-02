struct SegmentWork {
    tree: u32,
    cylinder: u32,
    base_grid: u32,
    wanted_grid: u32,
}

struct ComputeCounts {
    segments: atomic<u32>,
    joints: atomic<u32>,
    points: atomic<u32>,
    extra: atomic<u32>,
}

@group(0) @binding(1) var<storage, read> cylinders: array<Cylinder>;
@group(0) @binding(2) var<storage, read> placements: array<Placement>;
@group(0) @binding(3) var<storage, read_write> work: array<SegmentWork>;
@group(0) @binding(4) var<storage, read_write> counts: ComputeCounts;
@group(0) @binding(5) var<storage, read_write> winners: array<atomic<u64>>;
@group(0) @binding(6) var<storage, read_write> color_out: array<u32>;
@group(0) @binding(7) var<storage, read_write> shadow_map: array<atomic<u32>>;
@group(1) @binding(3) var hud_image: texture_2d<f32>;

const PITCH: f32 = 1.12;

fn site_bits() -> u32 {
    return frame.detail.z;
}

fn site_limit() -> u32 {
    return 1u << site_bits();
}

fn pack_grid(grid: vec2<u32>) -> u32 {
    return grid.x | (grid.y << 16u);
}

fn unpack_grid(grid: u32) -> vec2<u32> {
    return vec2(grid & 65535u, grid >> 16u);
}

fn grid_count(grid: vec2<u32>) -> u32 {
    return grid.x * grid.y;
}

// Preserve each tier's floor and trim only adaptive increases.
fn fit_grid(base: vec2<u32>, wanted: vec2<u32>, cap: u32) -> vec2<u32> {
    if grid_count(wanted) <= cap {
        return wanted;
    }
    let ratio = sqrt(f32(cap) / f32(grid_count(wanted)));
    let scaled = max(base, vec2<u32>(vec2<f32>(wanted) * ratio));
    let axial = min(scaled.x, cap / base.y);
    let radial = min(scaled.y, cap / axial);
    return vec2(min(wanted.x, cap / radial), radial);
}

fn adaptive_grid(item: Cylinder, plant: Placement, base: vec2<u32>) -> vec2<u32> {
    let a = frame.view_proj * vec4(world(item.start.xyz, plant), 1.);
    let b = frame.view_proj * vec4(world(item.end.xyz, plant), 1.);
    let za = max(a.w, 0.1);
    let zb = max(b.w, 0.1);
    let pixels = (b.xy / zb - a.xy / za) * frame.viewport.xy * 0.5;
    let r0 = item.start.w * plant.offset.w * frame.viewport.w / za;
    let r1 = item.end.w * plant.offset.w * frame.viewport.w / zb;
    let radius = max(r0, r1);
    var axial_pixels = length(pixels);
    if item.options.z != 0u {
        axial_pixels = radius * 3.14159265;
    } else if frame.flags.w != 1u {
        axial_pixels += abs(r1 - r0);
        // Reserve sample rows for the radius of broad exposed end caps.
        if (item.options.y & 1u) != 0u { axial_pixels += r0; }
        if (item.options.y & 2u) != 0u { axial_pixels += r1; }
    }
    let axial = u32(clamp(ceil(axial_pixels / PITCH), 1., 2048.));
    let radial = select(u32(clamp(ceil(radius * TAU / PITCH), 1., 2048.)), 1u, frame.flags.w == 1u);
    return fit_grid(base, max(base, vec2(axial, radial)), site_limit());
}

var<workgroup> tally: array<atomic<u32>, 3>;

@compute @workgroup_size(64)
fn prepare_segments(@builtin(global_invocation_id) id: vec3<u32>,
                    @builtin(local_invocation_index) lane: u32) {
    if lane < 3u { atomicStore(&tally[lane], 0u); }
    workgroupBarrier();
    if id.x < frame.compute.x {
        var tier = frame.tiers[0];
        for (var level = 0u; level < 5u; level++) {
            let item = frame.tiers[level];
            if id.x >= item.density.w && id.x < item.density.w + item.density.z {
                tier = item;
                break;
            }
        }
        let local = id.x - tier.density.w;
        let tree = tier.range.x + local / tier.range.z;
        let cylinder = local % tier.range.z;
        let item = cylinders[cylinder];
        let plant = placements[tree];
        work[id.x] = SegmentWork(tree, cylinder, 0u, 0u);
        if segment_visible(item, plant) {
            let base = tier.density.xy;
            let grid = adaptive_grid(item, plant, base);
            work[id.x] = SegmentWork(tree, cylinder, pack_grid(base), pack_grid(grid));
            let extra = grid_count(grid) - grid_count(base);
            if extra != 0u { atomicAdd(&tally[2], extra); }
            atomicAdd(&tally[u32(item.options.z != 0u)], 1u);
        }
    }
    workgroupBarrier();
    if lane == 0u {
        let segments = atomicLoad(&tally[0]);
        let joints = atomicLoad(&tally[1]);
        let extra = atomicLoad(&tally[2]);
        if segments != 0u { atomicAdd(&counts.segments, segments); }
        if joints != 0u { atomicAdd(&counts.joints, joints); }
        if extra != 0u { atomicAdd(&counts.extra, extra); }
    }
}

fn effective_grid(job: SegmentWork) -> vec2<u32> {
    let wanted = unpack_grid(job.wanted_grid);
    if job.wanted_grid == job.base_grid { return wanted; }
    let total_extra = atomicLoad(&counts.extra);
    let spare = frame.compute.z;
    if total_extra <= spare {
        return wanted;
    }
    let base = unpack_grid(job.base_grid);
    let extra = grid_count(wanted) - grid_count(base);
    let share = u32(u64(extra) * u64(spare) / u64(total_extra));
    return fit_grid(base, wanted, grid_count(base) + share);
}

fn compute_site(item: Cylinder, index: u32, grid: vec2<u32>) -> Sample {
    let skeleton = frame.flags.w == 1u;
    if skeleton || item.options.z != 0u {
        return site(item, index, grid.x, grid.y, skeleton);
    }
    let row = index / grid.y;
    let rings = select(0u, max(1u, grid.x / 4u), grid.x >= 4u);
    let start_rows = select(0u, rings, (item.options.y & 1u) != 0u);
    let end_rows = select(0u, rings, (item.options.y & 2u) != 0u);
    if row < start_rows || row >= grid.x - end_rows {
        let start = row < start_rows;
        let end = select(item.end, item.start, start);
        let q = decode(select(item.frames.zw, item.frames.xy, start));
        let f = (f32(index % grid.y) + 0.5) / f32(grid.y);
        let count = select(end_rows, start_rows, start);
        let at = select(row - (grid.x - end_rows), row, start);
        let r = end.w * (f32(at) + 0.5) / f32(count);
        let theta = f * TAU;
        let circle = vec3(cos(theta), sin(theta), 0.);
        let repeat = f32(bitcast<i32>(item.options.x));
        let uv = vec2(select(item.uv.y, item.uv.x, start) + repeat * f,
                      select(item.uv.w, item.uv.z, start));
        return Sample(end.xyz + r * qrot(q, circle),
                      qrot(q, circle) * (end.w * 0.85 / f32(count)),
                      qrot(q, vec3(-circle.y, circle.x, 0.)) * (r * TAU * 0.81 / f32(grid.y)),
                      qrot(q, vec3(0., 0., select(1., -1., start))), uv, vec3(0.));
    }
    var body = item;
    body.options.y = 0u;
    return site(body, index - start_rows * grid.y, grid.x - start_rows - end_rows, grid.y, false);
}

fn splat(job_id: u32, point_id: u32, sample: Sample, plant: Placement, light: bool) {
    var projection = frame.view_proj;
    var dims = frame.viewport.xy;
    if light {
        projection = frame.light_proj;
        dims = vec2(frame.viewport.z);
    }
    let c = projection * vec4(world(sample.p, plant), 1.);
    if c.w <= 0.001 || c.z <= 0. || c.z > c.w { return; }
    let inv_w = 1. / c.w;
    let center = (c.xy * inv_w * vec2(0.5, -0.5) + 0.5) * dims;
    // Use bounded round footprints. Coverage increases through more sites on
    // long surfaces, without retaining their full tangent-plane footprint.
    let du = projection * vec4(rotate(sample.axial, plant) * plant.offset.w, 0.);
    let dv = projection * vec4(rotate(sample.angular, plant) * plant.offset.w, 0.);
    let ax = (du.xy - c.xy * du.w * inv_w) * dims * (0.5 * inv_w);
    let ay = (dv.xy - c.xy * dv.w * inv_w) * dims * (0.5 * inv_w);
    let radius = select(clamp(max(length(ax), length(ay)), 0.86, 1.55), 0.775, frame.flags.w == 2u && !light);
    if any(center < vec2(-radius)) || any(center > dims + radius) { return; }
    let lo = vec2<u32>(max(ceil(center - radius - 0.5), vec2(0.)));
    let hi = vec2<u32>(max(min(floor(center + radius - 0.5), dims - 1.) + 1., vec2(0.)));
    let key = bitcast<u32>(c.z * inv_w);
    // Fused depth/owner reduction follows Colibri's 64-bit pixel winner.
    // Reverse-Z provides the most significant bits; lower site IDs win ties.
    let owner = (job_id << site_bits()) | point_id;
    let winner = (u64(key) << 32u) | u64(~owner);
    let light_depth = bitcast<u32>(1. - c.z * inv_w);
    for (var y = lo.y; y < hi.y; y++) {
        for (var x = lo.x; x < hi.x; x++) {
            let d = vec2<f32>(vec2(x, y)) + 0.5 - center;
            if dot(d, d) <= radius * radius {
                let at = y * u32(dims.x) + x;
                if light {
                    atomicMax(&shadow_map[at], light_depth);
                } else {
                    atomicMax(&winners[at], winner);
                }
            }
        }
    }
}

fn raster(group: u32, lane: u32, coarse: bool, light: bool) {
    let lanes = select(64u, 8u, coarse);
    let first = select(0u, frame.compute.y, coarse);
    let end = select(frame.compute.y, frame.compute.x, coarse);
    let job_id = first + group * (64u / lanes) + lane / lanes;
    let local = lane % lanes;
    if lane == 0u { atomicStore(&tally[0], 0u); }
    workgroupBarrier();
    if job_id < end {
        let job = work[job_id];
        if job.base_grid != 0u {
            let grid = effective_grid(job);
            let count = grid_count(grid);
            if local == 0u && !light { atomicAdd(&tally[0], count); }
            let item = cylinders[job.cylinder];
            let plant = placements[job.tree];
            for (var i = local; i < count; i += lanes) {
                splat(job_id, i, compute_site(item, i, grid), plant, light);
            }
        }
    }
    workgroupBarrier();
    if lane == 0u && !light {
        let points = atomicLoad(&tally[0]);
        if points != 0u { atomicAdd(&counts.points, points); }
    }
}

@compute @workgroup_size(64)
fn raster_near(@builtin(workgroup_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>,
               @builtin(local_invocation_index) lane: u32) {
    raster(g.x + g.y * n.x, lane, false, false);
}

@compute @workgroup_size(64)
fn raster_far(@builtin(workgroup_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>,
              @builtin(local_invocation_index) lane: u32) {
    raster(g.x + g.y * n.x, lane, true, false);
}

@compute @workgroup_size(64)
fn shadow_near(@builtin(workgroup_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>,
               @builtin(local_invocation_index) lane: u32) {
    raster(g.x + g.y * n.x, lane, false, true);
}

@compute @workgroup_size(64)
fn shadow_far(@builtin(workgroup_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>,
              @builtin(local_invocation_index) lane: u32) {
    raster(g.x + g.y * n.x, lane, true, true);
}

fn shadow_visibility(p: vec3<f32>) -> f32 {
    if frame.flags.z == 0u { return 1.; }
    let light = frame.light_proj * vec4(p, 1.);
    let uv = light.xy * vec2(0.5, -0.5) + 0.5;
    if any(uv <= vec2(0.001)) || any(uv >= vec2(0.999)) || light.z <= 0. || light.z >= 1. {
        return 1.;
    }
    let dim = u32(frame.viewport.z);
    let sample = uv * f32(dim) - 0.5;
    let pixel = vec2<u32>(floor(sample));
    let z = bitcast<u32>(1. - light.z + 0.00052);
    var visible = 0.;
    let f = fract(sample);
    for (var y = 0u; y < 2u; y++) {
        for (var x = 0u; x < 2u; x++) {
            let weight = select(1. - f.x, f.x, x != 0u) * select(1. - f.y, f.y, y != 0u);
            let at = (pixel.y + y) * dim + pixel.x + x;
            visible += select(0., weight, atomicLoad(&shadow_map[at]) <= z);
        }
    }
    return 0.34 + 0.66 * visible;
}

fn srgb(linear: vec3<f32>) -> vec3<f32> {
    let x = max(linear, vec3(0.));
    return select(1.055 * pow(x, vec3(1. / 2.4)) - 0.055, x * 12.92, x <= vec3(0.0031308));
}

@compute @workgroup_size(8, 8)
fn resolve_color(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = vec2<u32>(frame.viewport.xy);
    if any(id.xy >= dims) { return; }
    let ndc = (vec2<f32>(id.xy) + 0.5) / frame.viewport.xy * vec2(2., -2.) + vec2(-1., 1.);
    let ground = ground_site(ndc);
    let winner = atomicLoad(&winners[id.y * dims.x + id.x]);
    var color: vec3<f32>;
    if bitcast<f32>(u32(winner >> 32u)) > ground.depth {
        if frame.flags.w == 1u {
            color = vec3(0.24, 0.82, 0.9);
        } else {
            let owner = ~u32(winner);
            let job = work[owner >> site_bits()];
            let index = owner & (site_limit() - 1u);
            let item = cylinders[job.cylinder];
            let plant = placements[job.tree];
            let sample = compute_site(item, index, effective_grid(job));
            let p = world(sample.p, plant);
            let u = select(1., -1., bitcast<i32>(item.options.x) < 0);
            let v = select(1., -1., item.uv.w < item.uv.z);
            let direction = rotate(sample.angular, plant) * u;
            let tangent = direction * inverseSqrt(max(dot(direction, direction), 1e-12));
            let material = bark_material(rotate(sample.normal, plant), tangent, sample.uv,
                                         distance(p, frame.eye.xyz), u * v);
            color = shade_bark(material, shadow_visibility(p + material.normal * 0.035));
        }
    } else {
        color = ground_color(ground, shadow_visibility(ground.world));
    }
    if frame.detail.w != 0u && all(id.xy >= vec2(12u)) {
        let at = id.xy - vec2(12u);
        if all(at < textureDimensions(hud_image)) {
            let hud = textureLoad(hud_image, vec2<i32>(at), 0);
            color = mix(color, hud.rgb, hud.a);
        }
    }
    if (frame.detail.y & 1u) != 0u { color = srgb(color); }
    if (frame.detail.y & 2u) != 0u { color = color.bgr; }
    color_out[id.y * frame.compute.w + id.x] = pack4x8unorm(vec4(color, 1.));
}
