// Cumulus humilis liquid extinction. Both view and light rays sample this field.
struct CumulusParameters {
    periods: vec4<f32>,
    weights: vec4<f32>,
    fine: vec4<f32>,
    profile: vec4<f32>,
    convection: vec4<f32>,
}

@group(1) @binding(0) var billows: texture_3d<f32>;
@group(1) @binding(1) var repeating: sampler;
@group(1) @binding(9) var curls: texture_3d<f32>;
@group(1) @binding(10) var<uniform> cumulus: CumulusParameters;

fn rotate(p: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        dot(p, vec3<f32>(0.36, 0.48, -0.80)),
        dot(p, vec3<f32>(-0.80, 0.60, 0.0)),
        dot(p, vec3<f32>(0.48, 0.64, 0.60)),
    );
}

fn texture_lod(width: f32, tile: f32, size: f32) -> f32 {
    return log2(max(1.0, width * size / tile));
}

fn filtered_billows(p: vec3<f32>, period: f32, width: f32) -> vec4<f32> {
    let tile = period * 8.0;
    return textureSampleLevel(billows, repeating, p / tile, texture_lod(width, tile, 128.0));
}

fn octave_filter(width: f32, period: f32) -> f32 {
    return 1.0 - smoothstep(0.20 * period, 0.79 * period, width);
}

// Each pair uses a volume whose R and G channels have 8 and 16 cells
// per axis. The usual 2:1 periods share one filtered texture lookup.
fn pair(
    p: vec3<f32>, width: f32, periods: vec2<f32>, weights: vec2<f32>, packed: bool,
) -> vec2<f32> {
    var broad = vec4<f32>(0.5);
    if weights.x > 0.0 || (packed && weights.y > 0.0) {
        broad = filtered_billows(p, periods.x, width);
    }
    var fine = broad.g;
    if !packed && weights.y > 0.0 {
        fine = filtered_billows(p, 2.0 * periods.y, width).g;
    }
    return vec2<f32>(dot(weights, vec2<f32>(broad.r, fine) - 0.5), broad.b);
}

fn cumulus_extinction(
    p: vec3<f32>, up: vec3<f32>, altitude: f32, displacement: vec3<f32>,
    h: f32, condensate: f32, activity: f32, humidity: f32, footprint: f32, details: bool,
) -> f32 {
    // Sample convection in planet-fixed Cartesian coordinates on the sphere.
    // This restricts a continuous 3D field to a horizontal manifold with no
    // cubemap, latitude singularity, or dependency on the floating origin.
    let cell = cumulus.convection.x;
    let surface = p - up * altitude - displacement;
    let column = rotate(surface);
    // Independent rotations, lengths and a slow domain warp break the common
    // repeat of the volumes and distribute the convection in irregular groups.
    let mesoscale = filtered_billows(rotate(column) + vec3<f32>(6841.0, 17239.0, 921.0),
        cell * 19.37, footprint);
    let cell_tile = 8.0 * cell;
    let cells = textureSampleLevel(curls, repeating,
        (column + (mesoscale.rgb - 0.5) * (4.0 * cell)) / cell_tile,
        texture_lod(footprint, cell_tile, 64.0)).a;
    let convective = 0.485 + 0.16 * (activity - 0.45)
        + 0.11 * smoothstep(0.015, 0.75, condensate)
        + 1.06 * (cells - 0.5) + 0.57 * (mesoscale.a - 0.5);
    // Columns widen just above the condensation floor. Only the stronger
    // cores reach the crown as the threshold rises toward the inversion.
    let threshold = cumulus.convection.y - 0.041 * smoothstep(0.0, 0.19, h)
        + mix(0.34, 0.24, activity) * smoothstep(0.12, 0.81, h);
    var phi = convective - threshold;
    let gain = cumulus.convection.w * mix(0.42, 1.0, smoothstep(0.0, 0.47, h));
    let epsilon = 0.050;
    let periods = cumulus.periods;
    let band_visibility = vec4<f32>(
        octave_filter(footprint, periods.x), octave_filter(footprint, periods.y),
        octave_filter(footprint, periods.z), octave_filter(footprint, periods.w),
    );
    let detail_mask = select(0.0, 1.0, details);
    let weights = cumulus.weights * band_visibility * vec4<f32>(1.0, 1.0, detail_mask, detail_mask);
    let fine_weight = detail_mask * cumulus.fine.y * octave_filter(footprint, cumulus.fine.x);
    let high_bound = 0.5 * gain * (weights.z + weights.w + fine_weight);
    // Once the individual convective cores are smaller than the footprint,
    // approximate their fractional occupancy with a wider threshold ramp.
    let unresolved = smoothstep(0.36 * cell, 1.6 * cell, footprint);
    let edge_width = mix(epsilon, 0.15, unresolved);
    let range = 0.5 * gain * (weights.x + weights.y) + high_bound;
    if phi + range <= -edge_width {
        return 0.0;
    }
    let vertical = smoothstep(0.0, cumulus.profile.y, h)
        * (1.0 - smoothstep(cumulus.profile.z, 1.0, h));
    // Limit extinction in very wet weather columns without changing their
    // extent. This maps column mixing ratio to an in-cloud extinction proxy.
    let optical_mass = cumulus.profile.x * (condensate / (1.0 + 0.65 * condensate)) * vertical;
    if phi - range >= edge_width {
        return optical_mass;
    }

    // Height-dependent radial compression and tilt produce overlapping,
    // irregular cauliflower lobes. The same eddy bends higher layers more.
    var q = column + rotate(up) * (altitude + (h * h) * 295.0)
        + (mesoscale.rgb - 0.5) * (altitude * h * 0.52);
    let curl_tile = 8.0 * 965.0;
    if (weights.x + weights.y + weights.z + weights.w + fine_weight) > 0.0 {
        // Eddies move with the column at a lower speed than the condensate
        // pattern, so wind shear changes the deformation within a cloud.
        let eddy = textureSampleLevel(curls, repeating,
            (rotate(q + 0.30 * rotate(displacement)) + vec3<f32>(372.0, 1241.0, 5147.0)) / curl_tile,
            texture_lod(footprint, curl_tile, 64.0));
        q += (2.0 * eddy.xyz - 1.0) * cumulus.convection.z * (0.25 + 0.75 * h);
    }
    let coarse = pair(q, footprint, periods.xy, weights.xy, cumulus.fine.z > 0.5);
    phi += gain * coarse.x;
    if phi + high_bound <= -edge_width {
        return 0.0;
    }
    let coarse_fade = max(band_visibility.x, band_visibility.y);
    var entrainment = mix(0.55, coarse.y, coarse_fade * saturate(16.0 * (weights.x + weights.y)));
    if details && high_bound > 0.0 && abs(phi) < edge_width + high_bound {
        let secondary = rotate(q) + vec3<f32>(7651.0, 293.0, 4597.0);
        let fine = pair(secondary, footprint, periods.zw, weights.zw, cumulus.fine.w > 0.5);
        phi += gain * fine.x;
        entrainment = mix(entrainment, fine.y, 0.6 * octave_filter(footprint, periods.w));
        if fine_weight > 0.0 {
            let last = filtered_billows(secondary.yzx + vec3<f32>(748.0, 193.0, 509.0),
                cumulus.fine.x, footprint);
            phi += gain * fine_weight * (last.r - 0.5);
        }
    }
    let occupancy = smoothstep(-edge_width, edge_width, phi);
    let boundary = 1.0 - occupancy;
    let erosion = saturate(1.0 - cumulus.profile.w * (1.0 - humidity)
        * entrainment * boundary * boundary);
    // Effective extinction of an unresolved broken deck is below the
    // homogeneous slab value because a fraction of each ray stays in air.
    let porosity = mix(1.0, 0.23 + 0.38 * occupancy, unresolved);
    return optical_mass * occupancy * erosion * porosity;
}
