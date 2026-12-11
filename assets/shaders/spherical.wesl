import super::terrain_coordinates::{macro_noise, filtered_noise, Projection, SurfaceSample, triplanar_projections, terrain_sampler};
import super::terrain_materials::{biome_ground, biome_enabled, blend_surface};
import bevy_pbr::render::forward_io::{Vertex, decompress_vertex};
import bevy_pbr::render::mesh_functions::{get_world_from_local, mesh_position_local_to_world, mesh_normal_local_to_world};
import bevy_pbr::render::view_transformations::position_world_to_clip;
import bevy_pbr::render::mesh_view_bindings::{lights, view};
import bevy_pbr::render::pbr_types::{PbrInput, pbr_input_new, STANDARD_MATERIAL_FLAGS_FOG_ENABLED_BIT};
import bevy_pbr::render::pbr_functions::{calculate_view, apply_pbr_lighting, main_pass_post_lighting_processing};
import super::cloud_sunlight::{cloud_light, cloud_pbr_lighting};
import super::colibri_cloud_light::cloud_light_layout;

@group(constants::MATERIAL_BIND_GROUP) @binding(0)
var terrain_albedo: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(2)
var terrain_normal_roughness: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(3)
var detail_albedo: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(4)
var detail_normal_roughness: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(5)
var<uniform> detail_enabled: u32;
@group(constants::MATERIAL_BIND_GROUP) @binding(6)
var<uniform> terrain_debug_mode: u32;
@group(constants::MATERIAL_BIND_GROUP) @binding(7)
var<uniform> planet_radius: f32;
@group(constants::MATERIAL_BIND_GROUP) @binding(8)
var canopy_atlas: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(9)
var canopy_sampler: sampler;

struct CanopyCascade {
    east: vec4<f32>,
    north: vec4<f32>,
    center: vec4<f32>,
}

const CANOPY_CASCADES = 6u;
struct CanopyLayout {
    cascades: array<CanopyCascade, CANOPY_CASCADES>,
    fade: vec4<f32>,
    clearing: vec4<f32>,
}
@group(constants::MATERIAL_BIND_GROUP) @binding(10)
var<uniform> canopy_layout: CanopyLayout;
@group(constants::MATERIAL_BIND_GROUP) @binding(11)
var crown_detail: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(12)
var crown_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(13)
var globe_canopy: texture_cube<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(14)
var globe_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(18)
var<uniform> point_transition: vec4<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(19)
var distant_crowns: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(20)
var distant_crown_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(21)
var ground_cover_atlas: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(22)
var ground_cover_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(23)
var ground_cover_globe: texture_cube<f32>;

struct GroundCoverLayout {
    layers: array<CanopyCascade, 6>,
    fade: vec4<f32>,
}
@group(constants::MATERIAL_BIND_GROUP) @binding(24)
var<uniform> ground_cover_layout: GroundCoverLayout;
@group(constants::MATERIAL_BIND_GROUP) @binding(25)
var ground_cover_relief: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(26)
var cloud_map: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(27)
var cloud_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(28)
var cloud_irradiance: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(29)
var cloud_layout_texels: texture_2d<f32>;

struct CoverSample {
    value: vec4<f32>,
    weight: f32,
}

fn ground_tile(index: i32, direction: vec3<f32>, footprint: f32) -> CoverSample {
    let layer = ground_cover_layout.layers[index];
    if layer.center.w <= 0.0 || footprint > layer.north.w * 3.5 {
        return CoverSample(vec4<f32>(0.0), 0.0);
    }
    let cosine = dot(layer.center.xyz, direction);
    if cosine <= 0.0 {
        return CoverSample(vec4<f32>(0.0), 0.0);
    }
    let square = vec2<f32>(dot(layer.east.xyz, direction), dot(layer.north.xyz, direction))
        / (cosine * layer.east.w);
    let edge = 1.0 - smoothstep(0.63, 0.98, max(abs(square.x), abs(square.y)));
    let footprint_weight = 1.0 - smoothstep(1.0, 3.5, footprint / layer.north.w);
    let weight = layer.center.w * edge * footprint_weight;
    if weight <= 0.0 {
        return CoverSample(vec4<f32>(0.0), 0.0);
    }
    let lod = log2(max(footprint / layer.north.w, 1.0));
    let value = textureSampleLevel(ground_cover_atlas, ground_cover_sampler, square * 0.5 + 0.5, index, lod);
    return CoverSample(value * weight, weight);
}

fn ground_pair(index: i32, direction: vec3<f32>, footprint: f32) -> CoverSample {
    let a = ground_tile(index, direction, footprint);
    let b = ground_tile(index + 1, direction, footprint);
    return CoverSample(a.value + b.value, a.weight + b.weight);
}

fn low_vegetation(direction: vec3<f32>, footprint: f32) -> vec4<f32> {
    let fine = ground_pair(0, direction, footprint);
    if fine.weight > 0.999 {
        return fine.value;
    }
    let middle = ground_pair(2, direction, footprint);
    var value = fine.value + middle.value * (1.0 - fine.weight);
    var remaining = (1.0 - fine.weight) * (1.0 - middle.weight);
    if remaining < 0.001 {
        return value;
    }
    let broad = ground_pair(4, direction, footprint);
    value += broad.value * remaining;
    remaining *= 1.0 - broad.weight;
    if remaining > 0.001 && ground_cover_layout.fade.z > 0.0 {
        let axis = max(abs(direction.x), max(abs(direction.y), abs(direction.z)));
        let meters = 2.0 * planet_radius * axis * axis / f32(textureDimensions(ground_cover_globe).x);
        let lod = log2(max(footprint / meters, 1.0));
        value += textureSampleLevel(ground_cover_globe, ground_cover_sampler, direction, lod)
            * (remaining * ground_cover_layout.fade.z);
    }
    return value;
}

fn grass_relief(position: vec3<f32>, direction: vec3<f32>, dx: vec3<f32>, dy: vec3<f32>) -> vec4<f32> {
    let axis = abs(direction);
    let use_x = axis.x > max(axis.y, axis.z);
    let use_y = !use_x && axis.y >= axis.z;
    let uv = select(select(position.xy, position.xz, use_y), position.zy, use_x);
    let du = select(select(dx.xy, dx.xz, use_y), dx.zy, use_x);
    let dv = select(select(dy.xy, dy.xz, use_y), dy.zy, use_x);
    let tile = textureSampleGrad(ground_cover_relief, distant_crown_sampler, uv / 114.0, du / 114.0, dv / 114.0);
    let gradient = tile.rg * 2.0 - 1.0;
    let offset = select(select(vec3<f32>(gradient, 0.0), vec3<f32>(gradient.x, 0.0, gradient.y), use_y),
        vec3<f32>(0.0, gradient.y, gradient.x), use_x);
    let axes = select(select(axis.zyx, axis.yxz, use_y), axis.xyz, use_x);
    let blend = smoothstep(0.0, 0.12, axes.x - max(axes.y, axes.z));
    return vec4<f32>(offset * blend, 1.0 + (tile.b - 0.5) * 0.56 * blend);
}

// Sand, grass, dirt, rock, snow. Distances are in meters.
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

fn global_canopy(direction: vec3<f32>, footprint: f32, texel_meters: f32) -> vec4<f32> {
    if canopy_layout.fade.w == 0.0 {
        return vec4<f32>(0.0);
    }
    let lod = max(canopy_layout.fade.z, log2(max(footprint / texel_meters, 1.0)));
    let clearing = canopy_layout.clearing;
    var coverage = canopy_layout.fade.w;
    let resolved_texel = texel_meters * exp2(lod);
    if clearing.w > 0.2 * resolved_texel {
        let distance_to_clearing = distance(direction, clearing.xyz) * planet_radius;
        let edge = resolved_texel * 0.5;
        coverage *= smoothstep(clearing.w - edge, clearing.w + edge, distance_to_clearing);
    }
    return textureSampleLevel(globe_canopy, globe_sampler, direction, lod) * coverage;
}

fn forest_canopy(direction: vec3<f32>, footprint: f32) -> vec4<f32> {
    let axis = max(abs(direction.x), max(abs(direction.y), abs(direction.z)));
    // Account for the shrinking solid angle of a cube texel toward the face edges.
    let globe_texel = 2.0 * planet_radius * axis * axis / f32(textureDimensions(globe_canopy).x);
    let resident_texel = globe_texel * exp2(canopy_layout.fade.z);
    var result = vec4<f32>(0.0);
    var remaining = 1.0;
    for (var level = 0u; level < CANOPY_CASCADES; level++) {
        let layer = canopy_layout.cascades[level];
        if layer.center.w == 0.0 || footprint >= 2.7 * layer.north.w {
            continue;
        }
        let cosine = dot(layer.center.xyz, direction);
        if cosine <= 0.0 {
            continue;
        }
        let square = vec2<f32>(dot(layer.east.xyz, direction), dot(layer.north.xyz, direction))
            / (layer.east.w * cosine);
        let edge = max(abs(square.x), abs(square.y));
        let spatial = 1.0 - smoothstep(0.61, 0.995, edge);
        let footprint_blend = 1.0 - smoothstep(0.85, 2.7, footprint / layer.north.w);
        // Keep the coarsest local projections available as a fallback while the
        // global texture streams in. Afterwards prefer whichever resolves more terrain.
        let finer = 1.0 - canopy_layout.fade.w * smoothstep(1.0, 1.9, layer.north.w / resident_texel);
        let weight = spatial * footprint_blend * layer.center.w * finer;
        if weight > 0.0 {
            let uv = square * 0.5 + 0.5;
            let data = textureSampleLevel(canopy_atlas, canopy_sampler, uv, i32(level), 0.0);
            result += data * (remaining * weight);
            remaining *= 1.0 - weight;
            if remaining < 0.001 {
                return result;
            }
        }
    }
    return result + remaining * global_canopy(direction, footprint, globe_texel);
}

// Diagnostic only: visualize the actual cascade weights, not sampled color.
// This duplicates forest_canopy's weight selection without modifying its
// production sampling, lighting, bindings or texture data.
fn canopy_cascade_debug(direction: vec3<f32>, footprint: f32) -> vec3<f32> {
    let axis = max(abs(direction.x), max(abs(direction.y), abs(direction.z)));
    let globe_texel = 2.0 * planet_radius * axis * axis / f32(textureDimensions(globe_canopy).x);
    let resident_texel = globe_texel * exp2(canopy_layout.fade.z);
    let colors = array(
        vec3<f32>(0.10, 0.24, 1.00), // Cascade 0: blue
        vec3<f32>(0.02, 0.82, 0.97), // Cascade 1: cyan
        vec3<f32>(0.16, 0.90, 0.29), // Cascade 2: green
        vec3<f32>(0.98, 0.87, 0.08), // Cascade 3: yellow
        vec3<f32>(1.00, 0.45, 0.06), // Cascade 4: orange
        vec3<f32>(0.92, 0.13, 0.16), // Cascade 5: red
    );
    var debug = vec3<f32>(0.0);
    var remaining = 1.0;
    for (var level = 0u; level < CANOPY_CASCADES; level++) {
        let layer = canopy_layout.cascades[level];
        if layer.center.w == 0.0 || footprint >= 2.7 * layer.north.w {
            continue;
        }
        let cosine = dot(layer.center.xyz, direction);
        if cosine <= 0.0 {
            continue;
        }
        let square = vec2<f32>(dot(layer.east.xyz, direction), dot(layer.north.xyz, direction))
            / (layer.east.w * cosine);
        let edge = max(abs(square.x), abs(square.y));
        let spatial = 1.0 - smoothstep(0.61, 0.995, edge);
        let footprint_blend = 1.0 - smoothstep(0.85, 2.7, footprint / layer.north.w);
        let finer = 1.0 - canopy_layout.fade.w
            * smoothstep(1.0, 1.9, layer.north.w / resident_texel);
        let weight = spatial * footprint_blend * layer.center.w * finer;
        if weight > 0.0 {
            debug += remaining * weight * colors[level];
            remaining *= 1.0 - weight;
            if remaining < 0.001 {
                return debug;
            }
        }
    }
    // Global cubemap supplies the residual contribution after local cascades.
    return debug + remaining * canopy_layout.fade.w * vec3<f32>(0.78, 0.17, 0.87);
}

struct CrownDetail { shading: vec4<f32>, weight: f32, }
fn crown_shading(direction: vec3<f32>, dx: vec3<f32>, dy: vec3<f32>, sun: vec3<f32>) -> CrownDetail {
    let layer = canopy_layout.cascades[0];
    let cosine = dot(layer.center.xyz, direction);
    if layer.center.w == 0.0 || cosine <= 0.0 {
        return CrownDetail(vec4<f32>(1.0),0.0);
    }
    let square = vec2<f32>(dot(direction, layer.east.xyz), dot(direction, layer.north.xyz))
        / (layer.east.w * cosine);
    let edge = max(abs(square.x), abs(square.y));
    let side = f32(textureDimensions(crown_detail).x);
    let diameter = 2.0 * layer.east.w * planet_radius;
    let meters_per_texel = diameter / side;
    let pixel_dx = length(dx);
    let pixel_dy = length(dy);
    let footprint = max(sqrt(pixel_dx * pixel_dy), max(pixel_dx, pixel_dy) / 6.0);
    let strength = (1.0 - smoothstep(0.61, 0.995, edge))
        * (1.0 - smoothstep(1.2, 4.6, footprint / meters_per_texel)) * layer.center.w;
    if strength <= 0.0 {
        return CrownDetail(vec4<f32>(1.0),0.0);
    }

    let uv = square * 0.5 + 0.5;
    // Retain horizontal crown detail at an oblique angle while prefiltering
    // the longer axis of the pixel through the premultiplied mip chain.
    let scale = 1.0 / (diameter * cosine);
    let chart_offset = square * layer.east.w;
    let uv_dx = (vec2<f32>(dot(dx, layer.east.xyz), dot(dx, layer.north.xyz))
        - chart_offset * dot(dx, layer.center.xyz)) * scale;
    let uv_dy = (vec2<f32>(dot(dy, layer.east.xyz), dot(dy, layer.north.xyz))
        - chart_offset * dot(dy, layer.center.xyz)) * scale;
    let crown = textureSampleGrad(crown_detail, crown_sampler, uv, uv_dx, uv_dy);
    let crown_amount = smoothstep(0.025, 0.76, crown.r);
    let gaps = mix(1.0, mix(0.26, 1.0, crown_amount), strength);
    if crown_amount <= 0.0 {
        return CrownDetail(vec4<f32>(vec3<f32>(1.0), gaps),strength);
    }

    let sun_plane = vec2<f32>(dot(sun, layer.east.xyz), dot(sun, layer.north.xyz));
    let sun_tangent = length(sun_plane);
    let step_texels = 1.45;
    let step_meters = step_texels * meters_per_texel;
    let offset = sun_plane * (step_texels / (max(sun_tangent, 0.001) * side));
    let sunward = textureSampleGrad(crown_detail, crown_sampler, uv + offset, uv_dx, uv_dy);
    let leeward = textureSampleGrad(crown_detail, crown_sampler, uv - offset, uv_dx, uv_dy);
    let height_scale = 40.0;
    let sun_height = dot(sun, direction);
    let direct = smoothstep(0.0, 0.25, sun_height);
    // The signed slope adds contrast around the stand's mean shading.
    // Filtering the height difference removes contrast at coarser footprints.
    let slope = (sunward.g - leeward.g) * height_scale / (2.0 * step_meters);
    let attributes = crown.gba / max(crown.r, 0.03);
    let side_light = clamp(slope * sun_tangent, -0.7, 0.7);
    let light = 1.0 - 0.48 * direct * side_light;
    let shade = light * mix(0.75, 1.25, attributes.y);
    let warmth = attributes.z - 0.5;
    let color = vec3<f32>(1.0 + 0.31 * warmth, 1.0 + 0.09 * warmth, 1.0 - 0.37 * warmth);
    let grove = mix(vec3<f32>(1.0), color * shade, crown_amount);
    return CrownDetail(vec4<f32>(mix(vec3<f32>(1.0), grove, strength), gaps),strength);
}

// A single filtered texture lookup replaces the four hashed crown
// candidates per projection. The tile is baked once at startup.
struct CrownProfile { gradient: vec2<f32>, tone: f32, }
fn distant_crown_profile(uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> CrownProfile {
    let sample=textureSampleGrad(distant_crowns,distant_crown_sampler,uv/32.0,dx/32.0,dy/32.0);
    return CrownProfile(sample.rg*2.0-1.0,sample.b*2.0);
}
struct DistantCanopy { gradient: vec3<f32>, shade: f32, }
fn distant_canopy_band(projections: array<Projection,3>, period: f32, strength: f32) -> DistantCanopy {
    if strength<=0.0 { return DistantCanopy(vec3<f32>(0.0),1.0); }
    var gradient=vec3<f32>(0.0);
    var shade=0.0;
    var total=0.0;
    for (var i=0u;i<3u;i++) {
        let p=projections[i];
        if p.weight<=0.015 { continue; }
        let crown=distant_crown_profile(p.uv/period,p.dx/period,p.dy/period);
        gradient+=(p.tangent*crown.gradient.x+p.bitangent*crown.gradient.y)*p.weight;
        shade+=crown.tone*p.weight;
        total+=p.weight;
    }
    return DistantCanopy(gradient*(strength/max(total,0.001)),mix(1.0,shade/max(total,0.001),strength));
}
fn distant_canopy_relief(direction: vec3<f32>, dx: vec3<f32>, dy: vec3<f32>, footprint: f32, weight: f32) -> DistantCanopy {
    if weight<=0.001 || footprint>=72.0 { return DistantCanopy(vec3<f32>(0.0),1.0); }
    // Planet-space coordinates, independent of floating origin and terrain LOD.
    let axes=triplanar_projections(direction*planet_radius,dx,dy,direction);
    let fine_weight=1.0-smoothstep(3.0,10.0,footprint);
    let group_weight=smoothstep(3.0,10.0,footprint)*(1.0-smoothstep(24.0,72.0,footprint));
    let fine=distant_canopy_band(axes,14.0,weight*fine_weight);
    let groups=distant_canopy_band(axes,58.0,weight*group_weight);
    return DistantCanopy(fine.gradient+groups.gradient*0.55,fine.shade*groups.shade);
}

fn grove_shading(point: vec3<f32>, footprint: f32, sun: vec3<f32>) -> vec3<f32> {
    // These bands modulate the canonical crown color only. Feeding them into
    // canopy alpha would create trees in a clearing or cut holes in a stand.
    let crowns = filtered_noise(point / 52.0, 1.0 - smoothstep(14.0, 45.0, footprint));
    let grove_point = point / 235.0 + vec3<f32>(5.4, -1.2, 9.3);
    let grove_weight = 1.0 - smoothstep(64.0, 210.0, footprint);
    let groves = filtered_noise(grove_point, grove_weight);
    let slope = filtered_noise(grove_point + sun * 0.28, grove_weight) - groves;
    let stands = filtered_noise(point / 1260.0, 1.0 - smoothstep(380.0, 1160.0, footprint));
    let shade = 1.0 + 0.54 * crowns + 0.60 * groves - 0.26 * slope + 0.49 * stands;
    let warmth = 0.23 * groves + 0.31 * stands;
    return max(vec3<f32>(0.37), vec3<f32>(shade + warmth, shade, shade - warmth * 0.68));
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
struct TerrainVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) world_position: vec4<f32>,
    @location(1) world_normal: vec3<f32>,
    @if(VERTEX_UVS_B)
    @location(2) uv: vec2<f32>,
    @if(VERTEX_UVS_B)
    @location(3) uv_b: vec2<f32>,
    @location(5) color: vec4<f32>,
    @location(8) geology: vec3<f32>,
}

@vertex
fn vertex(input: Vertex, @location(8) geology: vec3<f32>) -> TerrainVertex {
    let mesh = decompress_vertex(input, input.instance_index);
    let world = get_world_from_local(mesh.instance_index);
    var out: TerrainVertex;
    out.world_position = mesh_position_local_to_world(world, vec4<f32>(mesh.position, 1.0));
    out.position = position_world_to_clip(out.world_position.xyz);
    out.world_normal = mesh_normal_local_to_world(mesh.normal, mesh.instance_index);
    out.color = mesh.color;
    out.geology = geology;
    @if(VERTEX_UVS_B)
    {
        out.uv = mesh.uv;
        out.uv_b = mesh.uv_b;
    }
    return out;
}

struct TerrainFragmentOutput {
    @location(0) color: vec4<f32>,
    @if(ANALYTIC_OCEAN_TERRAIN)
    @builtin(frag_depth) depth: f32,
}

@if(ANALYTIC_OCEAN_TERRAIN)
fn spherical_land_depth(input: TerrainVertex, height: f32) -> f32 {
    let to_ground = input.world_position.xyz - view.world_position.xyz;
    let eye = input.color.xyz - to_ground;
    let range = length(to_ground);
    let radius = planet_radius + height;
    let altitude = (length(eye) - radius) / radius;
    let b = dot(eye / radius, to_ground / max(range, 1.0));
    let c = altitude * (2.0 + altitude);
    let discriminant = fma(b, b, -c);
    if discriminant <= 0.0 || b >= 0.0 || altitude <= 0.0 {
        return input.position.z;
    }
    let root = sqrt(discriminant);
    let far = root - b;
    // Keep the original fragment on its side of the ray's tangent point.
    // Back-facing skirts can otherwise be moved to the visible hemisphere.
    let near = c / max(far, 1e-8);
    let distance = radius * select(near, far, range >= -b * radius);
    return min(input.position.z * range / max(distance, 1.0), 1.0);
}

@fragment
fn fragment(input: TerrainVertex) -> TerrainFragmentOutput {
    let position = input.color.xyz;
    let height = input.color.w;
    @if(ANALYTIC_OCEAN_TERRAIN)
    if height <= point_transition.w { discard; }
    let direction = normalize(position);
    @if(ANALYTIC_OCEAN_TERRAIN)
    {
        // Skirts span radial planes and exist only to hide mesh LOD gaps.
        // Exclude them from the spherical land surface beside the analytic sea.
        let mesh_plane = cross(dpdx(input.world_position.xyz), dpdy(input.world_position.xyz));
        if abs(dot(mesh_plane, direction)) <= 0.02 * length(mesh_plane) { discard; }
    }
    let surface_normal = normalize(input.world_normal);
    let slope = length(cross(direction, surface_normal));
    let dx = dpdx(position);
    let dy = dpdy(position);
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
    let geology = saturate(input.geology);
    var weights = biome.weights;
    // Keep bedrock and scree visible when the local material arrays fade out.
    let mineral_cover = max(geology.x, 0.86 * geology.y);
    let replacement = mineral_cover * (weights[0] + weights[1] + weights[2]);
    weights[0] *= 1.0 - mineral_cover;
    weights[1] *= 1.0 - mineral_cover;
    weights[2] *= 1.0 - mineral_cover;
    weights[3] += replacement;
    let forest_distance = distance(input.world_position.xyz, view.world_position.xyz);
    var surface = SurfaceSample(vec3<f32>(0.0), vec3<f32>(0.0), 0.0);
    var occlusion = 1.0;
    var biome_blend = 0.0;
    @if(VERTEX_UVS_B)
    {
        let local = vec3<f32>(input.uv, input.uv_b.x);
        let local_dx = dpdx(local);
        let local_dy = dpdy(local);
        let surface_footprint = max(length(local_dx), length(local_dy));
        let snow = weights[4];
        let legacy_range = (1.0 - smoothstep(310.0, 850.0, forest_distance))
            * (1.0 - smoothstep(1.25, 4.6, surface_footprint));
        let local_range = 1.0 - smoothstep(8000.0, 16000.0, forest_distance);
        let detail_range = select(legacy_range, local_range, point_transition.z > 0.5)
            * smoothstep(-9.0, 1.0, height) * (1.0 - smoothstep(0.93, 1.0, snow));
        if biome_enabled != 0u && detail_range > 0.0 {
            let origin = round((position - local) / 128.0);
            let clearing = canopy_layout.clearing;
            let clearing_edge = smoothstep(clearing.w * 0.78, clearing.w + 1.0,
                distance(direction, clearing.xyz) * planet_radius);
            let ground = biome_ground(local, origin, local_dx, local_dy, direction, surface_normal,
                height, slope, input.uv_b.y, geology, biome.moisture, biome.temperature, clearing_edge,
                planet_radius, forest_distance, point_transition.z > 0.5);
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
        if detail_enabled != 0u && fine_detail > 0.0 {
            legacy = surface_detail(legacy, weights, projections, position, slope, fine_detail);
        }

        surface = blend_surface(legacy, surface, biome_blend);
        occlusion = mix(legacy_occlusion, occlusion, biome_blend);
    }

    if ground_cover_layout.fade.y > 0.0 && forest_distance > ground_cover_layout.fade.x
        && height > 1.1 && height < 3400.0 && slope < 0.81 {
        let native_surface = select(1.0,
            smoothstep(point_transition.x, point_transition.x * 1.35, forest_distance), point_transition.z > 0.5);
        var transition = smoothstep(ground_cover_layout.fade.x, ground_cover_layout.fade.y, forest_distance);
        if ground_cover_layout.fade.w > 0.5 {
            let focal = max(abs(view.clip_from_view[0].x) * view.viewport.z,
                abs(view.clip_from_view[1].y) * view.viewport.w) * 0.5;
            let view_depth = -(view.view_from_world * vec4<f32>(input.world_position.xyz, 1.0)).z;
            // Ground derivatives stretch with grazing angles. Camera depth tracks the scale
            // of the upright plants whose points are still visible above that ground.
            let meters_per_pixel = view_depth / max(focal, 1.0);
            transition = smoothstep(0.76, 1.62, meters_per_pixel);
        }
        let pixel = max(sqrt(pixel_dx * pixel_dy), footprint * 0.33);
        var low = vec4<f32>(0.0);
        if transition > 0.0 {
            low = low_vegetation(direction, pixel);
        }
        let exposed = smoothstep(1.1, 2.2, height) * (1.0 - smoothstep(0.50, 0.81, slope))
            * (1.0 - smoothstep(3000.0, 3400.0, height)) * (1.0 - weights[4]) * (1.0 - geology.x);
        let cover = low.a * transition * native_surface * exposed;
        if cover > 0.001 {
            let relief_weight = 1.0 - smoothstep(0.7, 5.2, pixel);
            var shade = 1.0;
            if relief_weight > 0.0 {
                let relief = grass_relief(position, direction, dx, dy);
                shade = mix(1.0, relief.w, relief_weight);
                surface.normal_offset -= relief.xyz * (cover * relief_weight * 0.22);
            }
            let foliage = low.rgb / max(low.a, 0.001) * vec3<f32>(0.96, 1.08, 0.83) * shade;
            surface.color = mix(surface.color, foliage, cover);
            surface.roughness = mix(surface.roughness, 0.87, cover);
            occlusion *= 1.0 - 0.14 * cover;
        }
    }

    var canopy = vec4<f32>(0.0);
    var canopy_coverage = 0.0;
    var handoff = 0.0;
    var grazing = 0.0;
    if canopy_layout.fade.y > 0.0 && (forest_distance > canopy_layout.fade.x || terrain_debug_mode != 0u) {
        // Limit anisotropy near the horizon so distant stands remain stable in motion.
        canopy = forest_canopy(direction, max(sqrt(pixel_dx * pixel_dy), footprint * 0.35));
        handoff = smoothstep(canopy_layout.fade.x, canopy_layout.fade.y, forest_distance);
        let soil = 1.0 - clamp(weights[3] + weights[4], 0.0, 1.0);
        let exposed_land = smoothstep(1.1, 3.5, height);
        let toward_eye = (view.world_position.xyz - input.world_position.xyz) / max(forest_distance, 1.0);
        // Near-vertical views reveal clearings. Oblique rays cross more crowns.
        grazing = 1.0 - saturate(abs(dot(direction, toward_eye)));
        let distant=smoothstep(canopy_layout.fade.y,canopy_layout.fade.y+2200.0,forest_distance);
        let dense_stand=smoothstep(0.12,0.55,canopy.a);
        let crown_depth=mix(2.0,12.0,grazing*grazing)*(1.0+0.45*distant*dense_stand);
        let crown_influence = 1.0 - pow(1.0 - canopy.a, crown_depth);
        canopy_coverage = soil * exposed_land * crown_influence;
    }

    let weathering = mix(vec3<f32>(0.71, 0.74, 0.79), vec3<f32>(1.23, 1.15, 1.06), geology.z);
    surface.color *= mix(vec3<f32>(1.0), weathering, geology.x * (1.0 - weights[4]));
    surface.roughness = mix(surface.roughness, 0.88, 0.62 * geology.y * (1.0 - weights[4]));

    var shaded_normal = surface_normal;
    if normal_detail > 0.0 {
        let tangent_offset = (surface.normal_offset - surface_normal * dot(surface_normal, surface.normal_offset)) * 0.70;
        shaded_normal = normalize(surface_normal + tangent_offset);
    }
    let base_color = vec4<f32>(surface.color * tint, 1.0);

    var pbr_input: PbrInput = pbr_input_new();
    pbr_input.material.flags |= STANDARD_MATERIAL_FLAGS_FOG_ENABLED_BIT;
    pbr_input.material.base_color = base_color;
    pbr_input.material.perceptual_roughness = surface.roughness;
    pbr_input.diffuse_occlusion = vec3<f32>(occlusion);
    pbr_input.frag_coord = input.position;
    pbr_input.world_position = input.world_position;
    pbr_input.world_normal = surface_normal;
    pbr_input.N = shaded_normal;
    pbr_input.V = calculate_view(input.world_position, pbr_input.is_orthographic);
    if handoff > 0.0 && canopy_coverage > 0.0 {
        // The atlas stores premultiplied linear foliage color. Use the same
        // sun, sky and exposure as the 3D forest by blending before lighting.
        let canopy_color = canopy.rgb / max(canopy.a, 0.001);
        var sun = vec3<f32>(-0.57735, 0.57735, -0.57735);
        if lights.n_directional_lights > 0u {
            sun = lights.directional_lights[0].direction_to_light;
        }
        let groves = grove_shading(direction * planet_radius, footprint, sun);
        let crown_detail_sample=crown_shading(direction,dx,dy,sun);
        let crowns=crown_detail_sample.shading;
        let crown_footprint=max(sqrt(pixel_dx*pixel_dy),max(pixel_dx,pixel_dy)/4.0);
        let relief=distant_canopy_relief(direction,dx,dy,crown_footprint,(1.0-crown_detail_sample.weight)*smoothstep(0.0,0.22,canopy.a));
        let stand_cover = canopy_coverage * mix(crowns.a, 1.0, grazing);
        // Geometry has first claim on the pixel. Apply the canopy's share
        // to the remaining terrain so ground does not leak through both fades.
        let geometry_cover = (1.0 - handoff) * stand_cover;
        let cover = handoff * stand_cover / max(1.0 - geometry_cover, 0.001);
        // The coarse normal represents many crown faces. Retain their mean
        // self-shadowing at every resolution, including the orbital cubemap.
        let forest_color=canopy_color*groves*crowns.rgb*relief.shade*0.24;
        let mean_normal=normalize(mix(direction,surface_normal,0.5));
        let tangent_relief=relief.gradient-mean_normal*dot(mean_normal,relief.gradient);
        let forest_normal=normalize(mean_normal-tangent_relief);
        occlusion=mix(occlusion,occlusion*clamp(relief.shade+0.26,0.50,1.0),cover);
        pbr_input.diffuse_occlusion=vec3<f32>(occlusion);
        pbr_input.material.base_color = vec4<f32>(mix(base_color.rgb, forest_color, cover), 1.0);
        pbr_input.material.perceptual_roughness = mix(surface.roughness, 0.85, cover);
        pbr_input.material.reflectance = mix(pbr_input.material.reflectance, vec3<f32>(0.16), cover);
        pbr_input.N = normalize(mix(shaded_normal, forest_normal, cover));
    }
    // Shared cloud sunlight: direct sun through the clouds toward it, skylight
    // through the clouds overhead, and the sunlight they scatter down.
    let cloud_layout = cloud_light_layout(cloud_layout_texels);
    var cloud = cloud_light(cloud_map, cloud_irradiance, cloud_sampler, cloud_layout, input.world_position.xyz);
    if cloud_layout.axis_x.w > 1.5 {
        // IGOR_CLOUD_LIGHT_DEBUG=2: no direct sun anywhere.
        cloud.direct = 0.0;
    }
    let lit = cloud_pbr_lighting(pbr_input, cloud, cloud_layout);
    var final_color = main_pass_post_lighting_processing(pbr_input, lit);
    if point_transition.z > 0.5 {
        // The distant mesh never underlays point tiles. Match its illumination
        // at the seam, then return smoothly to the original orbital PBR.
        let reach = point_transition.x;
        let weight = 1.0 - smoothstep(reach * 1.7, reach * 3.0, forest_distance);
        if weight > 0.0 {
            var sun = vec3<f32>(-0.57735, 0.57735, -0.57735);
            if lights.n_directional_lights > 0u {
                sun = normalize(lights.directional_lights[0].direction_to_light);
            }
            let toward_eye = normalize(view.world_position.xyz - input.world_position.xyz);
            let colibri = colibri_ground_lighting(pbr_input.material.base_color.rgb, pbr_input.N,
                direction, toward_eye, sun, pbr_input.material.perceptual_roughness, occlusion, point_transition.y);
            final_color = mix(final_color, vec4<f32>(colibri, 1.0), weight);
        }
    }

    // Orbital water is part of the continuous terrain material: the same
    // interpolated elevation that defines land also defines every wet pixel.
    // No separate sphere depth test, atlas-mask disagreement or point gaps.
    // Reconstruct the camera in planet coordinates (floating-origin
    // translation cancels between the two render-space positions).
    let eye = position + (view.world_position.xyz - input.world_position.xyz);
    let sea_level = point_transition.w;
    let orbit_altitude = length(eye) - planet_radius - sea_level;
    // Keep an orbital-color underlay throughout the overlap. At its upper
    // boundary the point ocean is already the same color as this material.
    let orbit_blend = smoothstep(2000.0, 12000.0, orbit_altitude);
    @if(!ANALYTIC_OCEAN_TERRAIN)
    if sea_level > -10000.0 && orbit_blend > 0.0 && height <= sea_level {
        let water_depth = max(sea_level - height, 0.0);
        let shallow = exp(-water_depth / 85.0);
        // Match ocean.wgsl::orbital_water_color, including dielectric Fresnel.
        let body = mix(vec3<f32>(0.012, 0.073, 0.105),
                       vec3<f32>(0.032, 0.20, 0.19), shallow);
        let toward_eye = normalize(eye - direction * (planet_radius + sea_level));
        let ci = clamp(dot(direction, toward_eye), 0.0, 1.0);
        let ct = sqrt(max(1.0 - (1.0 - ci*ci)/(1.333*1.333), 0.0));
        let rs = (ci - 1.333*ct) / max(ci + 1.333*ct, 0.0001);
        let rp = (1.333*ci - ct) / max(1.333*ci + ct, 0.0001);
        let fresnel = 0.5 * (rs*rs + rp*rp);
        var sun = vec3<f32>(-0.57735, 0.57735, -0.57735);
        if lights.n_directional_lights > 0u {
            sun = normalize(lights.directional_lights[0].direction_to_light);
        }
        let ndl = max(dot(direction, sun), 0.0);
        let daylight = smoothstep(-0.09, 0.13, dot(direction, sun));
        let reflected = reflect(-toward_eye, direction);
        let h = clamp(dot(reflected, direction), 0.0, 1.0);
        let sun_glow = pow(max(dot(reflected, sun), 0.0), 12.0);
        let sky = mix(vec3<f32>(0.35, 0.43, 0.48),
                      vec3<f32>(0.12, 0.20, 0.30), sqrt(h))
            + vec3<f32>(0.78, 0.57, 0.34) * sun_glow * 0.32;
        let half_vector = (sun + toward_eye) / max(length(sun + toward_eye), 0.000001);
        let glint = pow(max(dot(direction, half_vector), 0.0), 96.0) * 0.32;
        // Clouds hide the sun from the water body and its glint.
        let water = (mix(body * (0.50 + 0.50 * ndl * cloud.direct), sky, fresnel)
            + vec3<f32>(1.0, 0.86, 0.70) * glint * cloud.direct)
            * point_transition.y * mix(0.055, 1.0, daylight);
        final_color = mix(final_color, vec4<f32>(water, 1.0), orbit_blend);
    }

    if terrain_debug_mode != 0u {
        // Preserve detailed terrain within 650 m even while inspecting
        // the planet-wide map. Fade the diagnostic in gradually rather
        // than painting the nearby soil a flat green or gray.
        var debug_color = canopy.rgb;
        if terrain_debug_mode == 1u {
            debug_color = vec3<f32>(canopy.a);
        } else if terrain_debug_mode == 3u {
            debug_color = canopy_cascade_debug(
                direction, max(sqrt(pixel_dx * pixel_dy), footprint * 0.35));
        }
        let diagnostic_blend = smoothstep(650.0, 1450.0, forest_distance);
        final_color = mix(final_color, vec4<f32>(debug_color, 1.0), diagnostic_blend);
    }
    if cloud_layout.axis_x.w > 0.5 && cloud_layout.axis_x.w < 1.5 {
        // IGOR_CLOUD_LIGHT_DEBUG=1: the field itself.
        final_color = vec4<f32>(cloud.direct, cloud.sky, 4.0 * cloud.scattered, 1.0);
    }
    var output: TerrainFragmentOutput;
    output.color = final_color;
    @if(ANALYTIC_OCEAN_TERRAIN)
    output.depth = spherical_land_depth(input, height);
    return output;
}
