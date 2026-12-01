// Standalone port of existing terrain materials. Explicit tangent-plane gradients.
@group(0) @binding(2) var<storage,read> winners:array<u64>;
@group(0) @binding(4) var terrain_albedo:texture_2d_array<f32>;
@group(0) @binding(5) var terrain_normal_roughness:texture_2d_array<f32>;
@group(0) @binding(6) var detail_albedo:texture_2d_array<f32>;
@group(0) @binding(7) var detail_normal_roughness:texture_2d_array<f32>;
@group(0) @binding(3)
var terrain_sampler: sampler;

fn noise_hash(cell: vec3<f32>) -> f32 {
    var h = fract(cell * vec3<f32>(0.1031, 0.1030, 0.0973));
    h += dot(h, h.yxz + 33.33);
    return fract((h.x + h.y) * h.z);
}

fn macro_noise(position: vec3<f32>) -> f32 {
    let cell = floor(position);
    return noise_cell(cell, fract(position));
}

fn noise_cell(cell: vec3<f32>, t: vec3<f32>) -> f32 {
    let w = t * t * (3.0 - 2.0 * t);
    let near = mix(
        mix(noise_hash(cell), noise_hash(cell + vec3<f32>(1.0, 0.0, 0.0)), w.x),
        mix(noise_hash(cell + vec3<f32>(0.0, 1.0, 0.0)), noise_hash(cell + vec3<f32>(1.0, 1.0, 0.0)), w.x),
        w.y,
    );
    let far_cell = cell + vec3<f32>(0.0, 0.0, 1.0);
    let far = mix(
        mix(noise_hash(far_cell), noise_hash(far_cell + vec3<f32>(1.0, 0.0, 0.0)), w.x),
        mix(noise_hash(far_cell + vec3<f32>(0.0, 1.0, 0.0)), noise_hash(far_cell + vec3<f32>(1.0, 1.0, 0.0)), w.x),
        w.y,
    );
    return mix(near, far, w.z) - 0.5;
}

fn filtered_noise(position: vec3<f32>, strength: f32) -> f32 {
    if strength > 0.0 {
        return macro_noise(position) * strength;
    }
    return 0.0;
}

struct Projection {
    uv: vec2<f32>,
    dx: vec2<f32>,
    dy: vec2<f32>,
    tangent: vec3<f32>,
    bitangent: vec3<f32>,
    weight: f32,
}

struct SurfaceSample {
    color: vec3<f32>,
    normal_offset: vec3<f32>,
    roughness: f32,
}

fn triplanar_projections(
    position: vec3<f32>, dx: vec3<f32>, dy: vec3<f32>, normal: vec3<f32>,
) -> array<Projection, 3> {
    let sign = select(vec3<f32>(-1.0), vec3<f32>(1.0), normal >= vec3<f32>(0.0));
    let squared = normal * normal;
    let axis_weights = squared * squared;
    let normalized = axis_weights / dot(axis_weights, vec3<f32>(1.0));
    // Fade negligible projections to zero before sampling. Renormalizing
    // keeps both the color and the normal blend continuous across slopes.
    let contributing = normalized * smoothstep(vec3<f32>(0.005), vec3<f32>(0.02), normalized);
    let weights = contributing / dot(contributing, vec3<f32>(1.0));

    // Flip the V axis on negative faces so each normal map has a right-handed basis.
    let x_uv = vec2<f32>(1.0, sign.x);
    let y_uv = vec2<f32>(1.0, sign.y);
    let z_uv = vec2<f32>(1.0, sign.z);
    return array(
        Projection(position.yz * x_uv, dx.yz * x_uv, dy.yz * x_uv,
            vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, sign.x), weights.x),
        Projection(position.zx * y_uv, dx.zx * y_uv, dy.zx * y_uv,
            vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(sign.y, 0.0, 0.0), weights.y),
        Projection(position.xy * z_uv, dx.xy * z_uv, dy.xy * z_uv,
            vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, sign.z, 0.0), weights.z),
    );
}


@group(0) @binding(8)
var biome_albedo_height: texture_2d_array<f32>;
@group(0) @binding(9)
var biome_normal_roughness: texture_2d_array<f32>;


struct BiomeGround {
    surface: SurfaceSample,
    coverage: f32,
    occlusion: f32,
}

struct GroundTexture {
    surface: SurfaceSample,
    height: f32,
}

struct Candidate {
    layer: i32,
    score: f32,
}

// Reconstruct the lattice cell and in-cell fraction independently. Adding the
// local position to the planet origin first would round away sub-meter detail.
fn material_noise(origin: vec3<f32>, position: vec3<f32>, period: f32, seed: vec3<f32>) -> f32 {
    let local = position / period;
    return noise_cell(origin * (128.0 / period) + floor(local) + seed, fract(local));
}

fn rank(candidates: ptr<function, array<Candidate, 4>>, candidate: Candidate) {
    if candidate.score > (*candidates)[0].score {
        (*candidates)[3] = (*candidates)[2];
        (*candidates)[2] = (*candidates)[1];
        (*candidates)[1] = (*candidates)[0];
        (*candidates)[0] = candidate;
    } else if candidate.score > (*candidates)[1].score {
        (*candidates)[3] = (*candidates)[2];
        (*candidates)[2] = (*candidates)[1];
        (*candidates)[1] = candidate;
    } else if candidate.score > (*candidates)[2].score {
        (*candidates)[3] = (*candidates)[2];
        (*candidates)[2] = candidate;
    } else if candidate.score > (*candidates)[3].score {
        (*candidates)[3] = candidate;
    }
}

fn habitat_scores(
    direction: vec3<f32>, elevation: f32, grade: f32, moisture: f32, temperature: f32,
    water: f32, patch_field: f32, pocket: f32, litter: f32, clearing: f32, radius: f32,
) -> array<f32, 17> {
    // The vegetation stream uses these climate bands, 260 m grove field, and
    // tree-line elevation. The material fields below vary the floor of a grove.
    let grove = clamp(0.82 + macro_noise(direction * (radius / 260.0)
        + vec3<f32>(7.4, -12.8, 3.7)) * 0.90, 0.25, 1.0);
    let tropical = smoothstep(0.655, 0.705, temperature) * smoothstep(0.465, 0.525, moisture);
    let temperate = smoothstep(0.265, 0.315, temperature)
        * (1.0 - smoothstep(0.655, 0.705, temperature)) * smoothstep(0.385, 0.445, moisture);
    let boreal = smoothstep(0.115, 0.155, temperature)
        * (1.0 - smoothstep(0.435, 0.485, temperature)) * smoothstep(0.245, 0.295, moisture);
    let savanna = smoothstep(0.635, 0.695, temperature) * smoothstep(0.165, 0.215, moisture)
        * (1.0 - smoothstep(0.58, 0.64, moisture));
    let forest = saturate(max(max(tropical * 0.98, temperate * 0.94), max(boreal * 0.87, savanna * 0.34))
        * grove * 1.30) * clearing * smoothstep(3.5, 11.0, elevation)
        * (1.0 - smoothstep(2200.0, 2600.0, elevation)) * (1.0 - smoothstep(0.37, 0.65, grade));
    let pine = clamp(max(boreal * 0.95, temperate * 0.29) - tropical * 0.50, 0.0, 1.0);
    let broadleaf = forest * (1.0 - 0.78 * pine);
    let coast = smoothstep(0.04, 0.85, water) * (1.0 - smoothstep(0.37, 0.66, grade));
    let fresh = smoothstep(0.025, 0.76, -water + pocket * 0.16);
    let submerged = smoothstep(1.02, 1.62, -water);
    let bank = fresh * (1.0 - smoothstep(0.25, 0.69, grade));
    let washed = max(submerged * 0.77,
        bank * smoothstep(0.36, 0.78, 0.52 + 0.60 * patch_field - 0.42 * pocket));
    let damp = saturate(moisture + 0.35 * fresh + 0.25 * patch_field + 0.12 * pocket);
    let lowland = (1.0 - smoothstep(120.0, 850.0, elevation))
        * (1.0 - smoothstep(0.08, 0.31, grade));
    let wetland = saturate(max(lowland * smoothstep(0.56, 0.87, damp), fresh * (0.83 - 0.65 * grade)))
        * (1.0 - 0.91 * coast);
    let arid = (1.0 - smoothstep(0.21, 0.49, damp)) * smoothstep(0.33, 0.72, temperature);
    let alpine = smoothstep(1400.0, 3000.0, elevation + (0.47 - temperature) * 1250.0 + patch_field * 290.0);
    let mineral = smoothstep(0.16, 0.74, grade + patch_field * 0.20 + alpine * 0.22);
    let low_cover = (1.0 - 0.81 * forest) * (1.0 - 0.80 * wetland) * (1.0 - 0.84 * coast);
    let organic = (1.0 - 0.82 * mineral) * (1.0 - 0.91 * coast) * (1.0 - 0.61 * submerged);
    let wet_leaf = smoothstep(0.36, 0.78, damp);
    let dry_cover = (1.0 - arid * 0.82) * (1.0 - alpine * 0.81);

    // Values compete locally instead of assigning each biome one texture.
    // Every family is modulated by a different combination of patch_field fields.
    return array(
        // Humus, dry and wet deciduous litter, needles.
        organic * (0.24 + forest * (0.26 + 0.68 * pocket - 0.45 * patch_field) + 0.16 * arid),
        organic * broadleaf * (0.54 + 0.24 * (1.0 - wet_leaf) + 0.88 * patch_field - 0.45 * litter),
        organic * broadleaf * (0.55 + 0.38 * wet_leaf - 0.44 * patch_field + 0.87 * litter),
        organic * forest * pine * (1.12 + 0.75 * patch_field - 0.32 * pocket),
        // Green/dry moss, meadow soil, exposed roots and debris.
        organic * (0.14 + 0.60 * forest + 0.43 * wetland) * smoothstep(0.23, 0.66, damp)
            * (1.0 + 1.33 * pocket + 0.68 * patch_field - 0.44 * litter),
        organic * (0.17 + 0.48 * forest + 0.16 * alpine) * (1.06 - 0.68 * damp)
            * (1.0 - 1.20 * pocket - 0.81 * litter),
        organic * low_cover * dry_cover * (0.77 + 0.29 * damp + 0.52 * patch_field - 0.41 * pocket),
        organic * forest * (0.40 + 0.23 * mineral + 0.72 * pocket - 1.17 * litter),
        // Saturated organic soil, mud, and exposed drying flats.
        organic * wetland * (0.88 + 0.90 * patch_field + 0.42 * litter) * (1.0 - 0.56 * washed),
        organic * wetland * (0.63 + 0.54 * fresh - 0.59 * patch_field - 0.92 * litter),
        organic * (arid * lowland + fresh * (1.0 - wet_leaf)) * (0.51 + 0.74 * pocket + 0.40 * litter),
        // Talus and sorted gravel, sand and clay-rich exposed soil.
        (0.13 + 0.57 * mineral + 0.20 * coast + 1.05 * washed) * (1.0 - 0.62 * forest)
            * (1.0 + 0.82 * patch_field + 0.33 * litter),
        (arid * 0.88 + coast * 0.72 + 0.55 * washed) * (1.0 - 0.80 * mineral)
            * (0.77 + 0.79 * pocket - 0.40 * patch_field),
        (arid * 0.66 + mineral * 0.24 + (1.0 - forest) * (1.0 - damp) * 0.31)
            * (1.0 - coast * 0.85) * (1.0 - 0.73 * pocket - 0.54 * litter),
        // Bedrock, cold stony ground, and shore sediment.
        mineral * (0.42 + 0.85 * mineral + 0.33 * alpine - 0.53 * patch_field),
        alpine * (1.08 - 0.52 * mineral + 0.55 * litter + 0.43 * pocket),
        coast * (1.10 - 0.59 * pocket + 0.53 * patch_field),
    );
}

fn blend_surface(a: SurfaceSample, b: SurfaceSample, weight: f32) -> SurfaceSample {
    return SurfaceSample(mix(a.color, b.color, weight),
        mix(a.normal_offset, b.normal_offset, weight), mix(a.roughness, b.roughness, weight));
}

fn sample_ground(
    layer: i32, scale: f32, axes: array<Projection, 3>, normal_strength: f32,
) -> GroundTexture {
    var color_height = vec4<f32>(0.0);
    var surface = SurfaceSample(vec3<f32>(0.0), vec3<f32>(0.0), 0.0);
    let turn = layer % 2 != 0;
    for (var i = 0; i < 3; i++) {
        let axis = axes[i];
        if axis.weight <= 0.0 {
            continue;
        }
        // Variant coordinates and their tangent-space normal use the same rotation.
        let uv = select(axis.uv, vec2<f32>(axis.uv.y, -axis.uv.x), turn) * scale;
        let uv_dx = select(axis.dx, vec2<f32>(axis.dx.y, -axis.dx.x), turn) * scale;
        let uv_dy = select(axis.dy, vec2<f32>(axis.dy.y, -axis.dy.x), turn) * scale;
        color_height += textureSampleGrad(biome_albedo_height, terrain_sampler, uv, layer, uv_dx, uv_dy) * axis.weight;
        let finish = textureSampleGrad(biome_normal_roughness, terrain_sampler, uv, layer, uv_dx, uv_dy);
        let mapped = finish.xyz * 2.0 - 1.0;
        let slope = select(vec2<f32>(mapped.x, -mapped.y), mapped.yx, turn);
        surface.normal_offset += (axis.tangent * slope.x + axis.bitangent * slope.y)
            * (axis.weight * normal_strength / max(mapped.z, 0.32));
        surface.roughness += finish.a * axis.weight;
    }
    surface.color = color_height.rgb;
    return GroundTexture(surface, color_height.a);
}

fn material_texture(
    layer: i32, fine_axes: array<Projection, 3>, medium_axes: array<Projection, 3>,
    medium: f32, normal_strength: f32, coarse: f32,
) -> GroundTexture {
    // Tile periods 2 m and 8 m (4 m and 16 m on rock) divide the 128 m origin interval.
    let scale = select(0.5, 0.25, layer / 2 == 14);
    if coarse > 0.0 {
        // Preserve the very same material/variant selection and relief
        // weighting. Only spatial frequency and normal detail disappear.
        let cm = i32(textureNumLevels(biome_albedo_height)) - 1;
        let fm = i32(textureNumLevels(biome_normal_roughness)) - 1;
        let color = textureLoad(biome_albedo_height, vec2<i32>(0), layer, cm);
        let finish = textureLoad(biome_normal_roughness, vec2<i32>(0), layer, fm);
        let average = GroundTexture(SurfaceSample(color.rgb, vec3<f32>(0.0), finish.a), color.a);
        if coarse >= 1.0 { return average; }
        let wide = sample_ground(layer, scale * 0.25, medium_axes, normal_strength);
        return GroundTexture(blend_surface(wide.surface, average.surface, coarse), mix(wide.height, average.height, coarse));
    }
    if medium >= 1.0 {
        return sample_ground(layer, scale * 0.25, medium_axes, normal_strength);
    }
    let fine = sample_ground(layer, scale, fine_axes, normal_strength);
    if medium <= 0.0 {
        return fine;
    }
    let wide = sample_ground(layer, scale * 0.25, medium_axes, normal_strength);
    return GroundTexture(blend_surface(fine.surface, wide.surface, medium), mix(fine.height, wide.height, medium));
}

fn biome_ground(
    position: vec3<f32>, origin: vec3<f32>, dx: vec3<f32>, dy: vec3<f32>,
    direction: vec3<f32>, normal: vec3<f32>, height: f32, grade: f32, water: f32,
    moisture: f32, temperature: f32, clearing: f32, radius: f32, distance: f32, point_mode: bool,
) -> BiomeGround {
    let projected = max(length(dx), length(dy));
    let patch_field = material_noise(origin, position, 32.0, vec3<f32>(7.0, 23.0, -16.0));
    let pocket_field = material_noise(origin, position, 8.0, vec3<f32>(19.0, -3.0, 11.0));
    let litter_field = material_noise(origin, position, 2.0, vec3<f32>(-4.0, 12.0, 5.0));
    let pocket = pocket_field * (1.0 - smoothstep(0.9, 4.0, projected));
    let litter = litter_field * (1.0 - smoothstep(0.25, 1.4, projected));
    let variety = material_noise(origin, position, 16.0, vec3<f32>(-13.0, 6.0, 28.0));
    let scores = habitat_scores(direction, height, grade, moisture, temperature, water,
        patch_field, pocket, litter, clearing, radius);

    var candidates = array(Candidate(0, -1.0), Candidate(0, -1.0), Candidate(0, -1.0), Candidate(0, -1.0));
    for (var family = 0; family < 17; family++) {
        // Fold the variant into the same continuous competition as the families.
        let variant = select(variety + patch_field * 0.32, -variety + pocket * 0.32, family % 3 == 0);
        let first = family * 2 + select(0, 1, variant > 0.0);
        let score = scores[family];
        rank(&candidates, Candidate(first, score));
        let alternate = score - abs(variant) * 2.7;
        if alternate > candidates[3].score {
            rank(&candidates, Candidate(family * 4 + 1 - first, alternate));
        }
    }
    // The fourth-highest score is a continuous cutoff. A surface entering
    // or leaving the three-sample budget has zero weight on that boundary.
    let cutoff = max(candidates[0].score - 0.31, candidates[3].score);
    let span = candidates[0].score - cutoff;
    let leading_scores = vec3<f32>(candidates[0].score, candidates[1].score, candidates[2].score);
    let relative = max((leading_scores - cutoff) / max(span, 0.000001) - 0.23, vec3<f32>(0.0));
    let weights = relative * relative;
    let coverage = smoothstep(0.0, 0.0004, span);

    let coarse = select(0.0, max(smoothstep(280.0, 700.0, distance), smoothstep(1.0, 4.0, projected)), point_mode);
    let medium = max(max(smoothstep(17.0, 63.0, distance), smoothstep(0.075, 0.35, projected)), select(0.0, 1.0, coarse > 0.0));
    let normal_strength = 0.75 * (1.0 - smoothstep(0.55, 3.0, projected));
    let projection_normal = normalize(mix(direction, normal, smoothstep(0.14, 0.62, grade)));
    var fine_axes: array<Projection, 3>;
    if medium < 1.0 {
        let warped = position + vec3<f32>(patch_field + pocket_field * 0.72,
            litter_field * 0.20 + pocket_field, variety - pocket_field * 0.68) * 2.8;
        fine_axes = triplanar_projections(warped, dx, dy, projection_normal);
    }
    var medium_axes: array<Projection, 3>;
    if medium > 0.0 && coarse < 1.0 {
        let warped = position + vec3<f32>(patch_field + variety * 0.48,
            variety * 1.3, patch_field - variety * 0.92) * 8.3;
        medium_axes = triplanar_projections(warped, dx, dy, projection_normal);
    }

    var color = vec3<f32>(0.0);
    var normal_offset = vec3<f32>(0.0);
    var roughness = 0.0;
    var relief = 0.0;
    var total = 0.0;
    for (var i = 0; i < 3; i++) {
        if weights[i] <= 0.0 {
            continue;
        }
        let material = material_texture(candidates[i].layer, fine_axes, medium_axes, medium, normal_strength, coarse);
        // Relief biases existing overlap without creating a new high-frequency edge.
        let weight = weights[i] * mix(0.68, 1.32, material.height);
        color += material.surface.color * weight;
        normal_offset += material.surface.normal_offset * weight;
        roughness += material.surface.roughness * weight;
        relief += material.height * weight;
        total += weight;
    }
    let normalization = 1.0 / max(total, 0.00000001);
    let soaked = smoothstep(0.36, 0.94, abs(water) + 0.10 * pocket + 0.08 * patch_field);
    let wet = soaked * (1.0 - smoothstep(0.46, 0.78, grade));
    let surface = SurfaceSample(color * normalization * mix(vec3<f32>(1.0),
        vec3<f32>(0.69, 0.74, 0.72), wet * 0.68),
        normal_offset * normalization * (1.0 - 0.22 * wet),
        mix(roughness * normalization, 0.44, wet * 0.66));
    let occlusion = mix(0.86, 1.0, smoothstep(0.05, 0.63, relief * normalization));
    return BiomeGround(surface, coverage, occlusion);
}

const MATERIAL_PERIODS = array(96.0, 128.0, 112.0, 160.0, 96.0);
// Gravelly sand, rocky terrain, lichen rock, Ice003.
const DETAIL_PERIODS = array(3.6, 5.4, 3.8, 4.6);

// A biome is climate, not simply a height band. Direction is in the planet's
// local frame, so climate stays fixed when the high-precision origin shifts.
struct BiomeSurface {
    weights: array<f32, 5>,
    vegetation_tint: vec3<f32>,
    moisture: f32,
    temperature: f32,
}

fn biome_surface(
    height: f32,
    slope: f32,
    direction: vec3<f32>,
    variation: f32,
) -> BiomeSurface {
    // Y is the planet's north/south axis. Separate broad moisture systems from
    // shorter weather-scale patches; neither depends on terrain tile boundaries.
    let latitude = abs(direction.y);
    let weather = macro_noise(direction * 5.8 + vec3<f32>(17.3, -4.7, 11.8));
    let rainfall_patches = macro_noise(direction * 17.0 + vec3<f32>(-2.1, 9.4, 4.6));
    // Match the CPU select_species() climate exactly. The local terrain
    // variation is only a visual tint, not a different biome map.
    let moisture = clamp(
        0.50 + 0.96 * weather + 0.32 * rainfall_patches,
        0.0, 1.0,
    );
    let temperature = clamp(
        1.07 - 0.78 * latitude - max(height, 0.0) / 16000.0
            + 0.13 * macro_noise(direction * 4.1 + vec3<f32>(3.2, 18.6, -8.4)),
        0.0, 1.0,
    );

    // The old 0.016–0.045 slope interval made almost every slope bare rock.
    // 0.48–0.88 on sin(inclination) restricts rock to genuinely steep cliffs.
    let cliff = smoothstep(0.48, 0.88, slope);
    let mountain_snow = smoothstep(
        2850.0, 4750.0,
        height + (0.52 - temperature) * 1400.0 + variation * 400.0,
    );
    let polar_snow = smoothstep(0.93, 0.994, latitude);
    let snow = clamp(max(mountain_snow, polar_snow) * (1.0 - 0.20 * cliff), 0.0, 1.0);
    let rock = (1.0 - snow) * cliff;
    let soil_available = (1.0 - snow) * (1.0 - cliff);

    // Sand on coastlines and in warm dry interiors, not on all low terrain.
    let beach = 1.0 - smoothstep(20.0, 170.0, height + variation * 80.0);
    let desert = smoothstep(0.65, 0.86, temperature)
        * (1.0 - smoothstep(0.19, 0.43, moisture));
    let sand = soil_available * max(beach, desert);
    let vegetated = max(soil_available - sand, 0.0);
    let exposed_soil = clamp(
        0.12 + 0.32 * (1.0 - moisture)
            + 0.14 * smoothstep(900.0, 3900.0, height) + 0.16 * variation,
        0.07, 0.65,
    );

    // Climate still tints the soil and grass beneath the separately sampled crowns.
    let rainforest = smoothstep(0.655, 0.705, temperature)
        * smoothstep(0.465, 0.525, moisture);
    let temperate_forest = smoothstep(0.265, 0.315, temperature)
        * (1.0 - smoothstep(0.655, 0.705, temperature))
        * smoothstep(0.385, 0.445, moisture);
    let savanna = smoothstep(0.635, 0.695, temperature)
        * smoothstep(0.165, 0.215, moisture)
        * (1.0 - smoothstep(0.58, 0.64, moisture));
    let steppe = (1.0 - smoothstep(0.22, 0.54, moisture))
        * (1.0 - savanna)
        * smoothstep(0.25, 0.51, temperature);
    let tundra = 1.0 - smoothstep(0.18, 0.40, temperature);

    // Tint only the grass/dirt layers. Rock remains mineral-grey and snow
    // remains white. Triplanar PBR albedo/normal/roughness stay in use.
    var foliage = vec3<f32>(0.91, 1.09, 0.83);
    foliage = mix(foliage, vec3<f32>(1.38, 1.12, 0.64), savanna);
    foliage = mix(foliage, vec3<f32>(1.23, 1.12, 0.75), steppe);
    foliage = mix(foliage, vec3<f32>(0.58, 0.92, 0.56), temperate_forest);
    foliage = mix(foliage, vec3<f32>(0.40, 0.85, 0.49), rainforest);
    foliage = mix(foliage, vec3<f32>(0.81, 0.90, 0.77), tundra);

    return BiomeSurface(
        array(
            sand,
            vegetated * (1.0 - exposed_soil),
            vegetated * exposed_soil,
            rock,
            snow,
        ),
        foliage,
        moisture,
        temperature,
    );
}


fn sample_layer(
    albedo: texture_2d_array<f32>, normal_roughness: texture_2d_array<f32>,
    layer: i32, scale: f32, projections: array<Projection, 3>,
    albedo_detail: f32, normal_detail: f32, normal_y_sign: f32,
) -> SurfaceSample {
    var color = vec3<f32>(0.0);
    var roughness = 0.0;
    var offset = vec3<f32>(0.0);

    if albedo_detail > 0.0 {
        var axes = projections;
        for (var axis = 0; axis < 3; axis++) {
            let projection = axes[axis];
            if projection.weight > 0.0 {
                let uv = projection.uv * scale;
                let dx = projection.dx * scale;
                let dy = projection.dy * scale;
                color += textureSampleGrad(albedo, terrain_sampler, uv, layer, dx, dy).rgb
                    * projection.weight;
                if normal_detail > 0.0 {
                    let mapped = textureSampleGrad(normal_roughness, terrain_sampler, uv, layer, dx, dy);
                    let normal = mapped.xyz * 2.0 - 1.0;
                    // Flat detail normals preserve the height-derived normal.
                    offset += (projection.tangent * normal.x + projection.bitangent * (normal.y * normal_y_sign))
                        * (projection.weight / max(normal.z, 0.25));
                    roughness += mapped.a * projection.weight;
                }
            }
        }
    }
    // The final mip of each array is a 1×1 average for every material.
    if albedo_detail < 1.0 {
        let mip = i32(textureNumLevels(albedo)) - 1;
        let average = textureLoad(albedo, vec2<i32>(0), layer, mip).rgb;
        color = mix(average, color, albedo_detail);
    }
    if normal_detail < 1.0 {
        let mip = i32(textureNumLevels(normal_roughness)) - 1;
        let average = textureLoad(normal_roughness, vec2<i32>(0), layer, mip).a;
        roughness = mix(average, roughness, normal_detail);
    }

    return SurfaceSample(color, offset * normal_detail, roughness);
}

fn surface_detail(
    base: SurfaceSample, biome: array<f32, 5>, projections: array<Projection, 3>,
    position: vec3<f32>, slope: f32, strength: f32,
) -> SurfaceSample {
    let variation = macro_noise(position / 19.0 + vec3<f32>(3.2, -8.4, 12.7));
    let outcrop = smoothstep(0.13, 0.49, slope + 0.28 * variation);
    let meadow = smoothstep(-0.16, 0.24, variation + 0.30 * slope);
    let glaze = smoothstep(0.02, 0.28, variation + 0.31 * slope);
    let soil = biome[2];
    var coverage = array(
        biome[0] + soil * 0.29 * (1.0 - outcrop),
        (biome[1] * 0.36 + soil * 0.68) * meadow * (1.0 - outcrop * 0.75),
        biome[3] * 0.83 + soil * 0.78 * outcrop,
        biome[4] * 0.66 * glaze,
    );
    var periods = DETAIL_PERIODS;
    var result = base;
    let last_mip = i32(textureNumLevels(detail_albedo)) - 1;
    for (var layer = 0; layer < 4; layer++) {
        let weight = coverage[layer] * smoothstep(0.012, 0.065, coverage[layer]) * strength;
        if weight > 0.0 {
            // The OpenGL maps point +Y up the image. Projection.bitangent
            // follows increasing texture V, which runs down the image.
            let finish = sample_layer(detail_albedo, detail_normal_roughness,
                layer, 1.0 / periods[layer], projections, 1.0, 1.0, -1.0);
            let average = textureLoad(detail_albedo, vec2<i32>(0), layer, last_mip).rgb;
            // Apply the photo's local contrast around the biome color so the
            // detail fade keeps the same ground palette at different distances.
            let contrast = clamp(finish.color / max(average, vec3<f32>(0.02)),
                vec3<f32>(0.42), vec3<f32>(1.85));
            var color = base.color * mix(vec3<f32>(1.0), contrast, 0.86);
            if layer == 3 {
                color *= vec3<f32>(0.88, 0.96, 1.0);
            }
            result.color += (color - base.color) * weight;
            result.normal_offset += (finish.normal_offset * 0.62 - base.normal_offset) * weight;
            result.roughness += (finish.roughness - base.roughness) * weight;
        }
    }
    return result;
}


struct PointOutput {
 @builtin(position) clip:vec4<f32>,
 @location(0) @interpolate(flat) position_height:vec4<f32>,
 @location(1) @interpolate(flat) normal_water:vec4<f32>,
 @location(2) @interpolate(flat) local:vec4<f32>,
}
@vertex
fn vs(@builtin(vertex_index) i:u32)->PointOutput{
 let key=winners[i];
 if key==u64(0u){return PointOutput(vec4<f32>(2.0,2.0,2.0,1.0),vec4<f32>(0.0),vec4<f32>(0.0),vec4<f32>(0.0));}
 let id=~u32(key);let v=ground_sample(id,vec2<u32>(i%p.extent.x,i/p.extent.x));
 let xy=vec2<f32>(f32(i%p.extent.x)+0.5,f32(i/p.extent.x)+0.5)/vec2<f32>(p.extent.xy);
 let ndc=xy*vec2<f32>(2.0,-2.0)+vec2<f32>(-1.0,1.0);
 return PointOutput(vec4<f32>(ndc,bitcast<f32>(u32(key>>32u)),1.0),v.position_height,v.normal_water,v.local);
}
fn bounded_gradient(v:vec3<f32>)->vec3<f32>{return v*min(1.0,256.0/max(length(v),0.00001));}
fn colibri_ground_lighting(color:vec3<f32>,normal:vec3<f32>,direction:vec3<f32>,toward_eye:vec3<f32>,sun:vec3<f32>,roughness:f32,occlusion:f32,exposure:f32)->vec3<f32>{
 let daylight=smoothstep(-0.04,0.15,dot(sun,direction));
 let diffuse=max(dot(normal,sun),0.0);
 let ambient=vec3<f32>(0.48,0.57,0.69)*(0.85+0.15*max(dot(normal,direction),0.0))*occlusion;
 let direct=vec3<f32>(1.05,0.93,0.73)*0.80*diffuse*daylight;
 let h=sun+toward_eye;
 let r=clamp(roughness,0.0,1.0);
 let shine=pow(max(dot(normal,h/max(length(h),0.0001)),0.0),mix(64.0,4.0,r));
 let spec=vec3<f32>(0.025)*shine*daylight*diffuse*(1.0-r);
 return max((color*(ambient+direct)+spec)*exposure,vec3<f32>(0.0));
}
@fragment
fn fs(input:PointOutput)->@location(0) vec4<f32>{
 if p.tasks.z!=0u{return vec4<f32>(0.85,0.03,0.65,1.0);}
    let relative=input.position_height.xyz;
    let position=p.eye.xyz+relative;
    let height=input.position_height.w;
    let forest_distance=length(relative);
    let direction=normalize(position);
    let surface_normal=normalize(input.normal_water.xyz);
    let slope=length(cross(direction,surface_normal));
    let z=max(dot(relative,p.forward.xyz),0.001);
    let ray=relative/z;
    let cos_ray=dot(surface_normal,ray);
    let denom=select(min(cos_ray,-0.025),max(cos_ray,0.025),cos_ray>=0.0);
    let dx=bounded_gradient((p.right.xyz-ray*dot(surface_normal,p.right.xyz)/denom)*z/(0.5*f32(p.extent.x)*abs(p.clip[0].x)));
    let dy=bounded_gradient((-p.up.xyz+ray*dot(surface_normal,p.up.xyz)/denom)*z/(0.5*f32(p.extent.y)*abs(p.clip[1].y)));
    let pixel_dx = length(dx);
    let pixel_dy = length(dy);
    let footprint = max(pixel_dx, pixel_dy);
    // Fade normal detail first to reduce shimmer at grazing angles. Keep
    // albedo detail while it still spans pixels along either screen axis.
    let normal_detail = 1.0 - smoothstep(1.5, 9.0, footprint);
    let albedo_detail = 1.0 - smoothstep(28.0, 90.0, min(pixel_dx, pixel_dy));
    let ground_detail = 1.0 - smoothstep(0.07, 0.42, footprint);
    let ground_cover = 1.0 - smoothstep(0.95, 3.4, footprint);

    let regional = macro_noise(position / 85000.0);
    let patches = filtered_noise(position / 2300.0, 1.0 - smoothstep(500.0, 2300.0, footprint));
    let detail = filtered_noise(position / 190.0, 1.0 - smoothstep(45.0, 190.0, footprint));
    let variation = regional * 0.6 + patches * 0.4;
    let tint = 1.0 + 0.32 * regional + 0.32 * patches + 0.26 * detail;

    let biome = biome_surface(height, slope, direction, variation);
    // F9 diagnostics are composited after terrain PBR lighting, and
    // never replace the actual grass/soil/rock directly under the camera.
    var weights = biome.weights;
    var surface = SurfaceSample(vec3<f32>(0.0), vec3<f32>(0.0), 0.0);
    var occlusion = 1.0;
    var biome_blend = 0.0;
    {
        let local = input.local.xyz;
        let local_dx = dx;
        let local_dy = dy;
        let surface_footprint = max(length(local_dx), length(local_dy));
        let snow = weights[4];
        // Keep the biome palette across the entire local point terrain.
        // Fine material frequency is faded inside biome_ground instead.
        let detail_range = (1.0 - smoothstep(8000.0, 16000.0, forest_distance))
            * smoothstep(-9.0, 1.0, height) * (1.0 - smoothstep(0.93, 1.0, snow));
        if p.extent.z != 0u && detail_range > 0.0 {
            let origin = round((position - local) / 128.0);
            let clearing = p.clearing;
            let clearing_edge = smoothstep(clearing.w * 0.78, clearing.w + 1.0,
                distance(direction, clearing.xyz) * p.eye.w);
            let ground = biome_ground(local, origin, local_dx, local_dy, direction, surface_normal,
                height, slope, input.normal_water.w, biome.moisture, biome.temperature, clearing_edge,
                p.eye.w, forest_distance, true);
            surface = ground.surface;
            occlusion = ground.occlusion;
            if snow > 0.0 {
                let axes = triplanar_projections(position, dx, dy, surface_normal);
                let snow_surface = sample_layer(terrain_albedo, terrain_normal_roughness,
                    4, 1.0 / MATERIAL_PERIODS[4], axes, albedo_detail, normal_detail, 1.0);
                surface = blend_surface(surface, snow_surface, snow);
                occlusion = mix(occlusion, 1.0, snow);
            }
            biome_blend = detail_range * ground.coverage;
        }
    }

    if biome_blend < 1.0 {
        if ground_cover > 0.0 && weights[1] > 0.0 {
            // Soil shows between stands of grass. The plant streamer uses this
            // same field to concentrate clumps in the greener areas.
            let cover = macro_noise(position * 0.21 + vec3<f32>(4.1, 11.8, -7.3));
            let soil = weights[1] * ground_cover * 0.64 * (1.0 - smoothstep(-0.19, 0.12, cover));
            weights[1] -= soil;
            weights[2] += soil;
        }
        var legacy_occlusion = 1.0;
        var projections: array<Projection, 3>;
        if albedo_detail > 0.0 {
            projections = triplanar_projections(position, dx, dy, surface_normal);
        }
        var periods = MATERIAL_PERIODS;

        var legacy = SurfaceSample(vec3<f32>(0.0), vec3<f32>(0.0), 0.0);
        var dominant_layer = 0;
        for (var layer = 0; layer < 5; layer++) {
            let weight = weights[layer];
            if weight > weights[dominant_layer] {
                dominant_layer = layer;
            }
            if weight > 0.0 {
                let sample = sample_layer(terrain_albedo, terrain_normal_roughness,
                    layer, 1.0 / periods[layer], projections, albedo_detail, normal_detail, 1.0);
                var albedo = sample.color;
                if layer == 1 || layer == 2 {
                    albedo *= biome.vegetation_tint;
                }
                legacy.color += albedo * weight;
                legacy.normal_offset += sample.normal_offset * weight;
                legacy.roughness += sample.roughness * weight;
            }
        }

        if ground_detail > 0.0 {
            // A second, tighter sample gives dirt, stones and grass their own
            // visible grain at walking distance. The broad texture supplies color.
            var dominant = projections[0];
            if projections[1].weight > dominant.weight {
                dominant = projections[1];
            }
            if projections[2].weight > dominant.weight {
                dominant = projections[2];
            }
            let scale = 0.38;
            let uv = (dominant.uv * scale) + vec2<f32>(0.17, 0.36);
            let close_dx = dominant.dx * scale;
            let close_dy = dominant.dy * scale;
            let grain = textureSampleGrad(terrain_albedo, terrain_sampler, uv, dominant_layer, close_dx, close_dy).rgb;
            let finish = textureSampleGrad(terrain_normal_roughness, terrain_sampler, uv, dominant_layer, close_dx, close_dy);
            let mip = i32(textureNumLevels(terrain_albedo)) - 1;
            let average = textureLoad(terrain_albedo, vec2<i32>(0), dominant_layer, mip).rgb;
            let grain_tint = clamp(grain / max(average, vec3<f32>(0.03)), vec3<f32>(0.48), vec3<f32>(1.65));
            let strength = ground_detail * smoothstep(0.36, 0.69, dominant.weight);
            legacy.color *= mix(vec3<f32>(1.0), grain_tint, strength * 0.43);
            legacy.roughness = mix(legacy.roughness, finish.a, strength * 0.66);
            let bump = finish.xyz * 2.0 - 1.0;
            legacy.normal_offset += (dominant.tangent * bump.x + dominant.bitangent * bump.y)
                * (strength * 0.26 / max(bump.z, 0.35));
            legacy_occlusion = mix(1.0, 0.79, strength * (1.0 - smoothstep(0.5, 1.02, dot(grain_tint, vec3<f32>(0.21, 0.72, 0.07)))));
        }

        let fine_detail = 1.0 - smoothstep(0.15, 0.95, footprint);
        if p.extent.w != 0u && fine_detail > 0.0 {
            legacy = surface_detail(legacy, weights, projections, position, slope, fine_detail);
        }

        surface = blend_surface(legacy, surface, biome_blend);
        occlusion = mix(legacy_occlusion, occlusion, biome_blend);
    }


 let tangent_offset=(surface.normal_offset-surface_normal*dot(surface_normal,surface.normal_offset))*0.70;
 let n=normalize(surface_normal+tangent_offset);
 let sun=normalize(p.light.xyz);
 return vec4<f32>(colibri_ground_lighting(surface.color*tint,n,direction,-normalize(relative),sun,surface.roughness,occlusion,p.light.w),1.0);
}
