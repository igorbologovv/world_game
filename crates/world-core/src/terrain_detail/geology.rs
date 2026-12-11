//! Directional relief and surface properties on the reference sphere.

use bevy_math::DVec3;

use super::{smoothstep, value_noise};

pub(super) const DISTRICT_SEED: u64 = 0x47D9_A3B1;
const THRUST_BLOCK: f64 = 440.0;
const MOUNTAIN_SCARP: f64 = 520.0;
const FRACTURE_SCARP: f64 = 116.0;
const MOUNTAIN_TALUS: f64 = 62.0;
const FRACTURE_TALUS: f64 = 15.0;
const COAST_SCARP: f64 = 184.0;
const COAST_TALUS: f64 = 12.0;
const OUTCROP: f64 = 4.8;
const SCREE: f64 = 0.85;

// Normals of two intersecting joint sets in planet coordinates. Projecting
// their phase gradients onto the sphere produces locally varying strikes.
const BED_NORMAL: DVec3 = DVec3::new(0.784, 0.519, -0.341);
const JOINT_NORMAL: DVec3 = DVec3::new(-0.219, 0.681, 0.699);
const FOLD_AXIS: DVec3 = DVec3::new(0.492, -0.726, 0.480);

/// Geological properties of a sample of the finished terrain.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Geology {
    /// Fraction of exposed competent bedrock, in [0, 1].
    pub rock_exposure: f32,
    /// Fraction covered by loose rock at the foot of a face, in [0, 1].
    pub talus: f32,
    /// Weathering tone of the exposed bedding, in [0, 1].
    pub bedding: f32,
}

impl Geology {
    /// Relative suitability for rooted vegetation. Soil pockets on rock benches
    /// retain some cover. Bare faces and deep scree lose the most cover.
    pub fn rooting(self) -> f32 {
        (1.0 - smoothstep(0.18, 0.82, f64::from(self.rock_exposure)) as f32)
            * (1.0 - 0.72 * self.talus)
    }

    pub(crate) fn masked(self, weight: f64) -> Self {
        Self {
            rock_exposure: self.rock_exposure * weight as f32,
            talus: self.talus * weight as f32,
            bedding: self.bedding,
        }
    }
}

#[derive(Default)]
pub(super) struct Relief {
    pub(super) height: f64,
    pub(super) surface: Geology,
}

pub(super) fn district(noise: f64) -> f64 {
    smoothstep(-0.36, 0.19, noise)
}

fn mountain(base: f64) -> f64 {
    smoothstep(85.0, 760.0, base)
}

fn coast(base: f64) -> f64 {
    smoothstep(6.0, 11.0, base) * (1.0 - smoothstep(65.0, 155.0, base))
}

fn outcrop_land(base: f64) -> f64 {
    smoothstep(10.0, 33.0, base)
}

pub(super) fn district_noise(p: DVec3) -> f64 {
    value_noise(p / 94_000.0, DISTRICT_SEED)
}

pub(super) fn ceiling(base: f64, district_peak: f64) -> f64 {
    mountain(base)
        * district(district_peak)
        * (THRUST_BLOCK + MOUNTAIN_SCARP + FRACTURE_SCARP + MOUNTAIN_TALUS + FRACTURE_TALUS + SCREE)
        + smoothstep(6.0, 11.0, base) * (COAST_SCARP + COAST_TALUS + SCREE)
        + outcrop_land(base) * (OUTCROP + SCREE)
}

fn retain(spacing: f64, period: f64) -> f64 {
    1.0 - smoothstep(period * 0.13, period * 0.36, spacing)
}

fn cycle(phase: f64, start: f64) -> f64 {
    (phase - start).rem_euclid(1.0) + start
}

struct Scarp {
    block: f64,
    face: f64,
    apron: f64,
}

fn scarp(phase: f64, spacing: f64, period: f64, rise: f64) -> Scarp {
    let t = cycle(phase, -0.29);
    let half_width = rise.max((0.52 * spacing / period).min(0.15));
    let block = smoothstep(-half_width, half_width, t) * (1.0 - smoothstep(0.16, 0.70, t));
    let face = smoothstep(-half_width - 0.065, -half_width * 0.4, t)
        * (1.0 - smoothstep(half_width, half_width + 0.18, t));
    let apron = smoothstep(-0.28, -0.082, t) * (1.0 - smoothstep(-0.071, 0.022, t));
    Scarp { block, face, apron }
}

fn channel(phase: f64, width: f64, pixel: f64) -> (f64, f64) {
    let distance = cycle(phase, -0.5).abs();
    let valley = 1.0 - smoothstep(0.015, 0.34, distance);
    let bank = width.max((0.6 * pixel).min(0.15));
    let gorge = 1.0 - smoothstep(bank * 0.3, bank * 1.7, distance);
    let walls = smoothstep(bank * 0.12, bank * 0.60, distance)
        * (1.0 - smoothstep(bank * 1.15, bank * 2.45, distance));
    (0.32 * valley + 0.68 * gorge, walls)
}

pub(super) fn evaluate(
    up: DVec3,
    p: DVec3,
    base: f64,
    ocean: f64,
    land: f64,
    lithology: f64,
    spacing: f64,
) -> Relief {
    let upland = mountain(base) * district(lithology);
    let headland = coast(base) * ocean;
    let outcrops = outcrop_land(base) * smoothstep(-0.14, 0.43, lithology);
    let thrust = retain(spacing, 27_000.0);
    let major = retain(spacing, 4_600.0);
    let joints = retain(spacing, 960.0);
    let small = retain(spacing, 48.0);
    let coast_detail = retain(spacing, 2_500.0);
    if land == 0.0
        || (upland * thrust == 0.0 && headland * coast_detail == 0.0 && outcrops * small == 0.0)
    {
        return Relief::default();
    }

    let across_bed = p.dot(BED_NORMAL);
    let across_joint = p.dot(JOINT_NORMAL);
    let along = p.dot(FOLD_AXIS);
    let fold = value_noise(p / 27_000.0, 0x7094_FBE1);
    let resistant = 0.20 + 0.80 * smoothstep(-0.52, 0.55, lithology + 0.46 * fold);
    // Let each joint set die out smoothly where it is tangent to the sphere.
    let bed = 1.0 - smoothstep(0.76, 0.995, up.dot(BED_NORMAL).abs());
    let joint = 1.0 - smoothstep(0.76, 0.995, up.dot(JOINT_NORMAL).abs());
    let mut height = 0.0;
    let mut rock: f64 = 0.0;
    let mut talus: f64 = 0.0;

    if upland * thrust > 0.0 {
        let front = scarp(
            across_bed / 27_000.0 + 0.76 * fold,
            spacing,
            27_000.0,
            0.029,
        );
        let trough = channel(
            across_joint / 34_000.0 + 0.87 * fold,
            0.061,
            spacing / 34_000.0,
        )
        .0;
        let weight = upland * thrust;
        height += weight * (THRUST_BLOCK * bed * front.block - 284.0 * joint * trough);
        rock = 0.48 * weight * bed * front.face * resistant;
    }

    if upland * major > 0.0 {
        let along_strike = along / 8_100.0;
        let segment = value_noise(
            DVec3::new(across_bed / 3_900.0, along_strike, p.y / 15_000.0),
            0xBB80_27F3,
        );
        let bench_phase = across_bed / 4_600.0 + 1.24 * fold + 0.24 * segment;
        let bench = scarp(bench_phase, spacing, 4_600.0, 0.021);
        let bench_weight = upland * major * bed * (0.34 + 0.66 * resistant);

        let runoff = value_noise(p / 13_400.0, 0xFF31_EC79);
        let drainage = (0.24 + 0.76 * smoothstep(-0.46, 0.37, runoff)) * (1.0 - 0.37 * resistant);
        let phase = across_joint / 5_800.0 + 1.32 * fold + 0.29 * runoff;
        let gorge_width = 0.048 + 0.048 * (1.0 - resistant);
        let (main_cut, main_walls) = channel(phase, gorge_width, spacing / 5_800.0);
        // A fractured tributary migrates away from the main cut along strike.
        // Overlap combines the two cuts without doubling depth at confluences.
        let branch = 0.28 * smoothstep(-0.62, 0.55, segment);
        let (side_cut, side_walls) = channel(phase - branch, gorge_width * 0.66, spacing / 5_800.0);
        let side = 0.64 * smoothstep(0.03, 0.17, branch);
        let incision = main_cut + (1.0 - main_cut) * side * side_cut;
        let erosion = upland * major * joint * drainage;
        height += bench_weight * (MOUNTAIN_SCARP * bench.block + MOUNTAIN_TALUS * bench.apron)
            - 690.0 * erosion * incision;
        rock = rock.max(
            (bench_weight * (0.94 * bench.face + 0.26 * bench.block) * (1.0 - 0.74 * incision))
                .max(upland * major * joint * drainage.sqrt() * main_walls.max(side * side_walls)),
        );
        talus = bench_weight * bench.apron * (1.0 - 0.73 * incision);

        if joints > 0.0 {
            let strand = value_noise(p / 2_200.0, 0x8B44_22F7);
            let broken = scarp(
                across_joint / 960.0 + 1.7 * fold + 0.29 * strand,
                spacing,
                960.0,
                0.023,
            );
            let weight = upland
                * joints
                * joint
                * (0.28 + 0.72 * resistant)
                * (0.20 + 0.80 * bench.block.max(main_walls))
                * smoothstep(-0.49, 0.22, segment + 0.48 * strand);
            height += weight
                * (FRACTURE_SCARP * broken.block + FRACTURE_TALUS * broken.apron
                    - 47.0 * broken.face);
            rock = rock.max(weight * broken.face);
            talus = talus.max(weight * broken.apron);
        }
    }

    if headland * coast_detail > 0.0 {
        let head = value_noise(p / 6_700.0, 0xABD9_FA72);
        let edge = 14.0 + 6.0 * head + 4.0 * fold;
        // The coastal riser follows an elevation contour of the baked
        // shoreline. Cross-cut joints break it into irregular headlands.
        let width = 8.0 + ((spacing - 8.0).max(0.0) * 0.13).min(42.0);
        let riser = smoothstep(edge, edge + width, base);
        let joint_scarp = scarp(across_joint / 2_500.0 + 1.6 * fold, spacing, 2_500.0, 0.028);
        let weight = headland * coast_detail * smoothstep(-0.51, 0.28, head + 0.5 * lithology);
        let face = smoothstep(edge - 3.0, edge + 0.5, base)
            * (1.0 - smoothstep(edge + width, edge + width + 15.0, base));
        let apron = smoothstep(edge - 9.0, edge - 4.0, base)
            * (1.0 - smoothstep(edge - 2.0, edge + 4.0, base));
        height += weight
            * (COAST_SCARP * riser * (0.58 + 0.42 * joint_scarp.block) + COAST_TALUS * apron);
        rock = rock.max(weight * (face * 0.90 + riser * joint_scarp.face * 0.52));
        talus = talus.max(weight * apron);
    }

    if outcrops * small > 0.0 {
        let blocks = value_noise(
            DVec3::new(across_bed / 61.0, along / 135.0, across_joint / 87.0),
            0xE56C_F381,
        );
        let slab = scarp(
            across_bed / 48.0 + 1.8 * fold + 0.22 * blocks,
            spacing,
            48.0,
            0.045,
        );
        let weight = outcrops * small * bed * smoothstep(0.05, 0.63, blocks);
        height += OUTCROP * weight * slab.block;
        rock = rock.max(weight * (0.50 * slab.block + 0.50 * slab.face));
        talus = talus.max(weight * 0.35 * slab.apron);
    }

    let rubble = retain(spacing, 8.0);
    if talus * rubble > 0.0 {
        let sorting = value_noise(
            DVec3::new(across_bed / 4.7, along / 14.0, across_joint / 9.0),
            0x9CC8_27F3,
        );
        let stone = scarp(across_bed / 8.0 + 0.33 * sorting, spacing, 8.0, 0.083);
        height += SCREE * talus * rubble * smoothstep(-0.15, 0.55, sorting) * stone.block;
    }

    // The eroded face and its deposit share a trace at each scale. Weathering
    // uses two broad strata tied to the same folded bedding coordinates.
    let bedding = 0.5
        + 0.30
            * (std::f64::consts::TAU * (across_bed / 630.0 + 4.2 * fold)).sin()
            * retain(spacing, 630.0)
        + 0.20 * fold;
    let surface = Geology {
        rock_exposure: (rock * 1.65).clamp(0.0, 1.0) as f32,
        talus: (talus * 1.50 * (1.0 - 0.54 * rock)).clamp(0.0, 1.0) as f32,
        bedding: bedding as f32,
    }
    .masked(land);
    Relief {
        height: height * land,
        surface,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planet::RADIUS;

    #[test]
    fn scarp_has_a_steep_face_and_deposits_below_it() {
        let below = scarp(-0.09, 0.0, 4_600.0, 0.021);
        let face = scarp(0.0, 0.0, 4_600.0, 0.021);
        let crest = scarp(0.10, 0.0, 4_600.0, 0.021);
        assert!(below.apron > 0.9 && below.block == 0.0);
        assert!(face.face > 0.9 && crest.block == 1.0);
        let rise = |t| MOUNTAIN_SCARP * scarp(t, 0.0, 4_600.0, 0.021).block;
        let grade = (rise(0.01) - rise(-0.01)) / (4_600.0 * 0.02);
        let backslope = (rise(0.43) - rise(0.41)).abs() / (4_600.0 * 0.02);
        assert!(grade > 3.0 && backslope < 0.4);
    }

    #[test]
    fn gorges_are_incised_with_exposed_walls_and_a_quieter_floor() {
        let (floor, floor_rock) = channel(0.0, 0.052, 0.0);
        let (wall, wall_rock) = channel(0.052, 0.052, 0.0);
        let (shoulder, shoulder_rock) = channel(0.20, 0.052, 0.0);
        assert!(floor > wall && wall > shoulder);
        assert!(wall_rock > 0.95 && floor_rock == 0.0 && shoulder_rock == 0.0);
        assert!(channel(0.10, 0.052, 0.17).0 > channel(0.10, 0.052, 0.0).0);
    }

    #[test]
    fn relief_varies_by_region_and_respects_the_ceiling_at_all_spacings() {
        let center = DVec3::new(0.21, 0.83, -0.51).normalize();
        let east = center.any_orthonormal_vector();
        let north = center.cross(east);
        let mut cut: f64 = 0.0;
        let mut uplift: f64 = 0.0;
        let mut exposed: f32 = 0.0;
        let mut debris: f32 = 0.0;
        let mut coastal: f64 = 0.0;
        for x in -18..=18 {
            for y in -18..=18 {
                let up = (center + (east * f64::from(x) + north * f64::from(y)) * (635.0 / RADIUS))
                    .normalize();
                let p = up * RADIUS;
                for spacing in [0.0, 6.0, 85.0, 700.0, 4_000.0, 11_000.0] {
                    let sample = evaluate(up, p, 1_200.0, 0.0, 1.0, 0.43, spacing);
                    assert!(sample.height <= ceiling(1_200.0, 0.43));
                    cut = cut.min(sample.height);
                    uplift = uplift.max(sample.height);
                    exposed = exposed.max(sample.surface.rock_exposure);
                    debris = debris.max(sample.surface.talus);
                }
                let shore = evaluate(up, p, 27.0, 1.0, 1.0, 0.43, 0.0);
                assert!(shore.height <= ceiling(27.0, 0.43));
                coastal = coastal.max(shore.height);
                assert!(evaluate(up, p, 27.0, 0.0, 1.0, 0.43, 0.0).height <= OUTCROP);
                assert_eq!(evaluate(up, p, 20.0, 1.0, 0.0, 0.43, 0.0).height, 0.0);
                assert_eq!(evaluate(up, p, 550.0, 0.0, 1.0, -0.7, 0.0).height, 0.0);
            }
        }
        assert!(cut < -170.0 && uplift > 320.0, "relief {cut}..{uplift}");
        assert!(
            exposed > 0.75 && debris > 0.5,
            "exposure {exposed}, talus {debris}"
        );
        assert!(coastal > 85.0, "coastal relief {coastal}");
    }
}
