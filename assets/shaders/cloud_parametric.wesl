// Camera-facing wrappers and exact additive kernel transport.
import super::cloud_view::cloud;
import super::cloud_parametric_field::{GRID, morphology, parametric_sample_in_box};

fn parametric_step() -> f32 {
    return clamp(min(morphology.dimensions.x / 148.0, morphology.dimensions.y / 52.0), 7.0, 28.0);
}

fn parametric_analytic_enabled() -> bool {
    return morphology.grid_min.w == 1.0;
}

fn parametric_sample(p: vec3<f32>) -> f32 {
    return parametric_sample_in_box(p, cloud.volume_size.xyz);
}

// Exact integral of w * max(0, 1 - |e + v*t|^2)^2 over [0, distance].
// e and v are in the unit ellipsoid's local coordinates, t is in meters.
// Recenter on the closest approach to avoid cancellation in the quadratic
// discriminant. Integrate the clipped quartic in a centered basis; the
// sum-of-squares expression avoids subtracting two nearly equal primitives.
fn kernel_line_integral(e: vec3<f32>, v: vec3<f32>, distance: f32, weight: f32) -> f32 {
    let speed2 = dot(v, v);
    if speed2 <= 0.0 {
        let k = max(0.0, 1.0 - dot(e, e));
        return weight * k * k * distance;
    }
    let center_t = -dot(e, v) / speed2;
    let perpendicular = e + v * center_t;
    let h = 1.0 - dot(perpendicular, perpendicular);
    if h <= 0.0 {
        return 0.0;
    }
    let half_chord = sqrt(h / speed2);
    let lo = max(0.0, center_t - half_chord);
    let hi = min(distance, center_t + half_chord);
    if hi <= lo {
        return 0.0;
    }
    let u = clamp(((lo - center_t) + (hi - center_t)) / (2.0 * half_chord), -1.0, 1.0);
    let d = (hi - lo) / (2.0 * half_chord);
    let d2 = d * d;
    let k = 1.0 - u * u - d2 / 3.0;
    return weight * h * h * (hi - lo)
        * (k * k + (4.0 / 3.0) * u * u * d2 + (4.0 / 45.0) * d2 * d2);
}

// Exact additive optical depth for a straight ray. The opt-in CPU settings
// remove nonlinear wind shear; the ordinary morphology remains unchanged.
// Traverse the existing conservative grid, integrating each candidate only
// over the portion of the ray in its cell. Repeated index entries therefore
// do not double count. The second return value counts kernel evaluations,
// not density samples.
fn parametric_integral(p: vec3<f32>, direction: vec3<f32>, span: vec2<f32>) -> vec2<f32> {
    let dim = morphology.dimensions;
    let q = vec3<f32>((p.xy - 0.5 * cloud.volume_size.xy) / dim.x, (p.z - dim.z) / dim.y);
    let v = vec3<f32>(direction.xy / dim.x, direction.z / dim.y);
    let grid_lo = morphology.grid_min.xyz;
    let grid_hi = grid_lo + vec3<f32>(f32(GRID)) / morphology.grid_scale.xyz;
    let lower = vec3<f32>(grid_lo.xy, max(0.0, grid_lo.z));
    var near_t = span.x;
    var far_t = span.y;
    for (var axis = 0u; axis < 3u; axis += 1u) {
        if v[axis] == 0.0 {
            if q[axis] < lower[axis] || q[axis] > grid_hi[axis] {
                return vec2<f32>(0.0);
            }
        } else {
            let a = (lower[axis] - q[axis]) / v[axis];
            let b = (grid_hi[axis] - q[axis]) / v[axis];
            near_t = max(near_t, min(a, b));
            far_t = min(far_t, max(a, b));
        }
    }
    let extent = far_t - near_t;
    if extent <= 0.0 {
        return vec2<f32>(0.0);
    }

    let origin = q + v * near_t;
    let g = clamp((origin - grid_lo) * morphology.grid_scale.xyz,
        vec3<f32>(0.0), vec3<f32>(f32(GRID)));
    let dv = v * morphology.grid_scale.xyz;
    var cell = clamp(vec3<i32>(select(floor(g), ceil(g) - vec3<f32>(1.0), dv < vec3<f32>(0.0))),
        vec3<i32>(0), vec3<i32>(i32(GRID) - 1));
    var next = vec3<f32>(1e30);
    var delta = vec3<f32>(1e30);
    var stride = vec3<i32>(0);
    for (var axis = 0u; axis < 3u; axis += 1u) {
        if dv[axis] != 0.0 {
            stride[axis] = select(-1, 1, dv[axis] > 0.0);
            let edge = f32(cell[axis] + select(0, 1, dv[axis] > 0.0));
            next[axis] = max(0.0, (edge - g[axis]) / dv[axis]);
            delta[axis] = abs(1.0 / dv[axis]);
        }
    }
    var start = 0.0;
    var optical = 0.0;
    var evaluations = 0u;
    // A straight line crosses at most 3 * GRID cells, plus a small
    // allowance for coincident faces and floating-point boundary ties.
    for (var visit = 0u; visit < 3u * GRID + 3u; visit += 1u) {
        let edge = min(next.x, min(next.y, next.z));
        let end = clamp(edge, start, extent);
        if end > start {
            let c = vec3<u32>(cell);
            let range = morphology.cells[c.x + GRID * (c.y + GRID * c.z)];
            let at_start = origin + v * start;
            for (var i = range.x; i < range.y; i += 1u) {
                let at = morphology.records[i / 4u][i % 4u];
                let center = bitcast<vec4<f32>>(morphology.records[at]);
                let inverse_radius = bitcast<vec4<f32>>(morphology.records[at + 1u]).xyz;
                let axis = bitcast<vec4<f32>>(morphology.records[at + 2u]).xy;
                let ortho = vec2<f32>(-axis.y, axis.x);
                let d = at_start - center.xyz;
                let e = vec3<f32>(dot(d.xy, axis), dot(d.xy, ortho), d.z) * inverse_radius;
                let speed = vec3<f32>(dot(v.xy, axis), dot(v.xy, ortho), v.z) * inverse_radius;
                optical += kernel_line_integral(e, speed, end - start, center.w);
                evaluations += 1u;
            }
        }
        if end >= extent {
            break;
        }
        for (var axis = 0u; axis < 3u; axis += 1u) {
            if next[axis] <= edge {
                cell[axis] += stride[axis];
                next[axis] += delta[axis];
            }
        }
        if any(cell < vec3<i32>(0)) || any(cell >= vec3<i32>(i32(GRID))) {
            break;
        }
        start = end;
    }
    return vec2<f32>(optical * dim.w * (1.0 - 0.50 * morphology.weather.w), f32(evaluations));
}
