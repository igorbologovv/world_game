//! Deterministic planetary population of Cloud Tree instances.
//!
//! The renderer owns cloud shape, lighting and LOD; this module only decides
//! *where* clouds are. A low-frequency weather field on the unit sphere sets
//! regional coverage (clear regions, scattered fields, clustered fields and
//! belts) and regimes (convective or decaying). Clouds are generated per
//! cell of a cube-sphere grid, separately for each size tier: small tiers use
//! small cells and a short range, large tiers large cells and a long range,
//! so the instance count follows what can be resolved on screen. Each
//! occupied cell holds one cluster whose members are scattered around a
//! jittered centre, which leaves irregular gaps instead of an even spacing.
//!
//! Everything is generated in a *wind frame* per altitude layer: the layer
//! rotates rigidly about an axis through the planet centre, which moves its
//! clouds along great circles at the configured speed and heading. Cells,
//! clusters and clouds are therefore fixed in the wind frame and drift
//! continuously in the world, independent of the camera. Clouds form and
//! dissolve on deterministic life cycles; a dissolved cloud reforms as a new
//! cloud elsewhere in its cluster.

use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, TAU};
use std::sync::Arc;

use bevy::math::{DMat3, DQuat, DVec2, DVec3};
use igor_renderer::cloud_tree::{Aabb, CloudArchetype, CloudField, CloudInstance, CloudPlacement};
use world_core::planet::{RADIUS, WATER_SURFACE_ELEVATION};

/// Number of distinct variants (prototypes) generated per archetype.
const VARIANTS: [(CloudArchetype, u32); 10] = [
    (CloudArchetype::Fragment, 5),
    (CloudArchetype::Cumulus, 6),
    (CloudArchetype::Remnant, 4),
    (CloudArchetype::Mass, 4),
    (CloudArchetype::Towering, 3),
    (CloudArchetype::Cluster, 3),
    (CloudArchetype::Sheet, 3),
    (CloudArchetype::Band, 4),
    (CloudArchetype::Veil, 3),
    (CloudArchetype::Cirrus, 4),
];

// --------------------------------------------------------------- hashing

fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn hash(parts: &[u64]) -> u64 {
    parts.iter().fold(0x51_7c_c1_b7_27_22_0a_95, |h, &p| mix(h ^ p))
}

/// Small deterministic generator for per-cloud choices.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(mix(seed))
    }
    fn unit(&mut self) -> f64 {
        self.0 = mix(self.0);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }
    /// Approximately standard normal (sum of uniforms).
    fn normal(&mut self) -> f64 {
        (self.unit() + self.unit() + self.unit() + self.unit() - 2.0) * 1.732
    }
}

// ----------------------------------------------------------------- noise

/// Smooth value noise in about [-1, 1].
fn value_noise(p: DVec3, seed: u64) -> f64 {
    let i = p.floor();
    let f = p - i;
    let w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let corner = |x: f64, y: f64, z: f64| {
        let h = hash(&[seed, (i.x + x) as i64 as u64, (i.y + y) as i64 as u64, (i.z + z) as i64 as u64]);
        (h >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    };
    let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
    let x00 = lerp(corner(0.0, 0.0, 0.0), corner(1.0, 0.0, 0.0), w.x);
    let x10 = lerp(corner(0.0, 1.0, 0.0), corner(1.0, 1.0, 0.0), w.x);
    let x01 = lerp(corner(0.0, 0.0, 1.0), corner(1.0, 0.0, 1.0), w.x);
    let x11 = lerp(corner(0.0, 1.0, 1.0), corner(1.0, 1.0, 1.0), w.x);
    lerp(lerp(x00, x10, w.y), lerp(x01, x11, w.y), w.z)
}

/// Normalized fractal sum of value noise.
fn fbm(p: DVec3, octaves: u32, seed: u64) -> f64 {
    let (mut sum, mut amplitude, mut norm, mut q) = (0.0, 1.0, 0.0, p);
    for o in 0..octaves {
        sum += amplitude * value_noise(q, seed.wrapping_add(u64::from(o) * 0x632b_e59b));
        norm += amplitude;
        amplitude *= 0.5;
        q = DVec3::new(q.y * 1.6 + q.z * 1.2, q.z * 1.6 - q.x * 1.2, q.x * 1.6 + q.y * 1.2) * 1.02;
    }
    sum / norm
}

fn smoothstep(e0: f64, e1: f64, x: f64) -> f64 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(crate) mod far;

// --------------------------------------------------------------- weather

/// Regional cloud climate at a point of the wind frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Climate {
    /// Cloud coverage in [0, 1]: 0 is clear sky, 1 a dense belt.
    pub coverage: f64,
    /// Strength of convection in [0, 1] (towers and large masses).
    pub convective: f64,
    /// Strength of decay in [0, 1] (fragments and dissolving remnants).
    pub decay: f64,
    /// Regional cloud base above local ground in metres.
    pub base_agl: f64,
    /// Mesoscale organization in [0, 1]: where, inside a region, convection
    /// is currently organized into clustered fields (1) or suppressed into
    /// open clear gaps (0). Scales of tens of kilometres.
    pub organization: f64,
}

/// Large-scale coverage and regime fields on the unit sphere.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Weather {
    seed: u64,
    coverage_bias: f64,
    /// Axis of the lowest wind layer's rotation: cloud fields are
    /// elongated along the circles around it (downwind).
    axis: DVec3,
    /// Two unit vectors completing `axis` to an orthonormal basis.
    across: [DVec3; 2],
}

/// Typical regional wind displacement of a cluster from its rigid layer
/// motion, metres (about 1 m/s of velocity variation).
pub(crate) const FLOW_AMPLITUDE: f64 = 3_000.0;
/// Period of the regional wind variation, seconds.
const FLOW_PERIOD: f64 = 4.0 * 3_600.0;
/// Horizontal scale of the regional wind variation, metres.
const FLOW_SCALE: f64 = 520_000.0;

impl Weather {
    pub(crate) fn new(seed: u64, coverage_bias: f64) -> Self {
        let mut w = Self { seed, coverage_bias, axis: DVec3::Y, across: [DVec3::X, DVec3::Z] };
        w.set_axis(DVec3::Y);
        w
    }

    /// Align the elongation of cloud fields with a wind layer's axis.
    pub(crate) fn set_axis(&mut self, axis: DVec3) {
        self.axis = axis.normalize();
        let a = if self.axis.x.abs() < 0.9 { DVec3::X } else { DVec3::Z };
        let b1 = (a - self.axis * a.dot(self.axis)).normalize();
        self.across = [b1, self.axis.cross(b1)];
    }

    /// Unit downwind direction of the elongation at `dir`.
    pub(crate) fn downwind(&self, dir: DVec3) -> DVec3 {
        self.axis.cross(dir).normalize_or(local_north(dir))
    }

    /// Noise coordinates stretched `along` metres downwind and `across`
    /// metres crosswind: features are that long and that wide.
    fn stretched(&self, dir: DVec3, along: f64, across: f64) -> DVec3 {
        let r = world_core::planet::RADIUS;
        DVec3::new(dir.dot(self.across[0]) * r / along, dir.dot(self.across[1]) * r / along, dir.dot(self.axis).clamp(-1.0, 1.0).asin() * r / across)
    }

    /// Coherent cloudiness in [0, 1], shared by every size tier: 0 in clear
    /// regions, rising through scattered fields and wind-aligned streets to
    /// 1 in the cores of large connected masses. It refines the regional
    /// coverage and mesoscale organization with fields elongated
    /// downwind (hundreds of kilometres long bands, tens of kilometres
    /// long streets), so neighbouring cells of every tier agree.
    pub(crate) fn cloudiness(&self, dir: DVec3, c: &Climate) -> f64 {
        let s = self.seed;
        let band = fbm(self.stretched(dir, 420_000.0, 120_000.0), 3, s ^ 0x99);
        let street = fbm(self.stretched(dir, 70_000.0, 16_000.0), 2, s ^ 0xaa);
        let x = 1.05 * c.coverage - 0.16 + 0.32 * band + 0.3 * street * (0.4 + 0.6 * c.organization) + 0.2 * (c.organization - 0.5);
        smoothstep(0.04, 0.74, x)
    }

    /// Cloudiness of the high cirrus layer in [0, 1]: long streaks
    /// hundreds of kilometres downwind, organized by the synoptic pattern
    /// but independent of the low clouds' fields.
    pub(crate) fn high_cloudiness(&self, dir: DVec3, c: &Climate) -> f64 {
        let s = self.seed;
        let jet = fbm(self.stretched(dir, 900_000.0, 160_000.0), 3, s ^ 0xc1);
        let streaks = fbm(self.stretched(dir, 160_000.0, 18_000.0), 2, s ^ 0xc2);
        smoothstep(0.0, 0.55, 0.45 * jet + 0.25 * streaks + 0.3 * c.coverage - 0.05)
    }

    /// Regional wind displacement basis at a wind-frame direction of
    /// layer `layer`: two tangent vectors (metres) whose combination
    /// `flow_offset` gives a smooth, bounded and divergence-free
    /// departure from the layer's rigid motion.
    pub(crate) fn flow_basis(&self, dir: DVec3, layer: usize) -> [DVec3; 2] {
        let f = world_core::planet::RADIUS / FLOW_SCALE;
        let north = local_north(dir);
        let east = north.cross(dir);
        let h = 0.15 / f;
        [0u64, 1].map(|k| {
            let seed = self.seed ^ 0xf10 ^ (layer as u64) << 8 ^ k << 16;
            // One smooth octave: the flow varies over hundreds of
            // kilometres, never between neighbouring clouds.
            let psi = |d: DVec3| value_noise(d.normalize() * f, seed);
            let gn = (psi(dir + north * h) - psi(dir - north * h)) / (2.0 * h);
            let ge = (psi(dir + east * h) - psi(dir - east * h)) / (2.0 * h);
            // Rotated gradient of the stream function: no convergence.
            // Value noise slopes reach about 3.75 per lattice unit.
            (east * gn - north * ge) * (FLOW_AMPLITUDE / (1.9 * f))
        })
    }

    pub(crate) fn sample(&self, dir: DVec3) -> Climate {
        let s = self.seed;
        // Belts: an equatorial convergence band and mid-latitude storm
        // tracks, meandering with a low-frequency warp.
        let warp = fbm(dir * 2.1, 3, s ^ 0x11) * 0.32;
        let lat = dir.y.clamp(-1.0, 1.0).asin() + warp;
        let tropical = (-(lat / 0.16).powi(2)).exp();
        let storm = (-((lat.abs() - 0.86) / 0.2).powi(2)).exp();
        let subtropic = (-((lat.abs() - 0.45) / 0.14).powi(2)).exp();
        let belt = 0.34 * tropical + 0.3 * storm - 0.18 * subtropic;
        // Synoptic, mesoscale and local variation.
        let synoptic = fbm(dir * 5.0, 4, s ^ 0x22);
        // Mesoscale and local variation is drawn out downwind.
        let meso = fbm(self.stretched(dir, 300_000.0, 120_000.0), 3, s ^ 0x33);
        let local = fbm(self.stretched(dir, 90_000.0, 30_000.0), 2, s ^ 0x44);
        let c = 0.36 + belt + 0.9 * synoptic + 0.55 * meso + 0.3 * local + self.coverage_bias;
        let coverage = smoothstep(0.18, 0.95, c);
        let convective = smoothstep(-0.05, 0.45, fbm(dir * 9.0, 3, s ^ 0x55) + 0.45 * tropical - 0.25 * subtropic);
        let decay = smoothstep(0.0, 0.5, fbm(dir * 13.0, 3, s ^ 0x66) + 0.35 * (0.5 - coverage));
        let base_agl = 1350.0 + 450.0 * fbm(dir * 7.0, 2, s ^ 0x77) + 300.0 * (1.0 - coverage) - 150.0 * convective;
        // Sharp-edged clusters and gaps of 20 to 80 km; dense regions are
        // mostly organized, sparse ones mostly open.
        let organization = smoothstep(-0.22, 0.22, fbm(self.stretched(dir, 60_000.0, 20_000.0), 3, s ^ 0x88) + 0.5 * (coverage - 0.35));
        Climate { coverage, convective, decay, base_agl, organization }
    }
}

/// Displacement (metres, tangent) of the regional flow at time `t` for a
/// cluster with basis `b` in layer `layer`.
pub(crate) fn flow_offset(b: &[DVec3; 2], layer: usize, t: f64) -> DVec3 {
    let phase = TAU * t / FLOW_PERIOD + 1.7 * layer as f64;
    let d = b[0] * phase.sin() + b[1] * phase.cos();
    // Bound pathological gradients of the stream function.
    let l = d.length();
    if l > 1.6 * FLOW_AMPLITUDE { d * (1.6 * FLOW_AMPLITUDE / l) } else { d }
}

/// Largest regional displacement, for culling margins.
const FLOW_BOUND: f64 = 1.6 * FLOW_AMPLITUDE;

// ---------------------------------------------------------------- wind

/// Wind configuration: one heading and speed for the lowest layer, varied
/// with altitude by a speed shear and a directional veer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct WindConfig {
    /// Speed of the lowest layer in metres per second.
    pub speed: f64,
    /// Heading toward which clouds move, degrees clockwise from north, at
    /// the reference point.
    pub heading: f64,
    /// Relative speed increase per kilometre of layer altitude.
    pub shear_per_km: f64,
    /// Clockwise veer of the heading per kilometre, in degrees.
    pub veer_per_km: f64,
}

/// Rigid rotation of one altitude layer's wind frame.
#[derive(Clone, Copy, Debug)]
struct Layer {
    axis: DVec3,
    omega: f64,
}

impl Layer {
    fn rotation(&self, t: f64) -> DQuat {
        DQuat::from_axis_angle(self.axis, self.omega * t)
    }
}

/// Mean altitude of each wind layer in metres: four layers of low and
/// mid-level cumuliform clouds, the veil layer and the cirrus layer.
const LAYER_ALTITUDE: [f64; 6] = [1_500.0, 2_200.0, 3_000.0, 3_600.0, 5_000.0, 11_000.0];
/// The wind keeps veering with height, but by no more than this, degrees.
const MAX_VEER: f64 = 40.0;

fn local_north(up: DVec3) -> DVec3 {
    let pole = if up.y.abs() > 0.999 { DVec3::Z } else { DVec3::Y };
    (pole - up * pole.dot(up)).normalize()
}

impl WindConfig {
    fn layers(&self, reference: DVec3) -> [Layer; 6] {
        let up = reference.normalize();
        let north = local_north(up);
        let east = north.cross(up);
        LAYER_ALTITUDE.map(|h| {
            let km = (h - LAYER_ALTITUDE[0]) / 1000.0;
            let heading = (self.heading + (self.veer_per_km * km).clamp(-MAX_VEER, MAX_VEER)).to_radians();
            let speed = self.speed * (1.0 + self.shear_per_km * km);
            let toward = north * heading.cos() + east * heading.sin();
            Layer { axis: up.cross(toward).normalize(), omega: speed / (world_core::planet::RADIUS + h) }
        })
    }
}

// ----------------------------------------------------------------- tiers

/// One size tier of the population: one level of the placement hierarchy.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Tier {
    pub name: &'static str,
    /// Cell size along the surface in metres.
    cell: f64,
    /// Largest eye distance at which the tier's clouds are drawn as
    /// instances; beyond it the far field carries them.
    range: f64,
    /// Instance range without a far field.
    fallback_range: f64,
    /// Wind layer.
    layer: usize,
    /// Members per occupied cell.
    members: [u32; 2],
    /// Standard deviation of member offsets in cells (geometric mean of
    /// the downwind and crosswind spreads).
    spread: f64,
    /// Archetype weights before regional modulation.
    mix: &'static [(CloudArchetype, f64)],
    /// Instance scale range (log-uniform).
    scale: [f64; 2],
    /// Life cycle length in minutes.
    life: [f64; 2],
    /// The tier fades in between these eye altitudes (orbital tier only).
    eye_altitude: Option<[f64; 2]>,
    /// Upper bound of a cloud's top above its base (metres, after scale).
    top: f64,
    /// Typical diameter in metres. Instances fade out below a few pixels
    /// by this size, the same rule the far field complements.
    pub typical: f64,
    /// Far-field channel that carries the tier beyond its instance range.
    pub far: Option<usize>,
    /// Neighbouring members are joined by translucent veils.
    bridges: bool,
}

use CloudArchetype::*;

pub(crate) const TIERS: [Tier; 9] = [
    Tier {
        name: "scraps",
        cell: 3_000.0,
        range: 30_000.0,
        fallback_range: 42_000.0,
        layer: 0,
        members: [1, 6],
        spread: 0.3,
        mix: &[(Fragment, 0.7), (Remnant, 0.3)],
        scale: [0.7, 1.4],
        life: [6.0, 14.0],
        eye_altitude: None,
        top: 600.0,
        typical: 400.0,
        far: None,
        bridges: false,
    },
    Tier {
        name: "cumulus",
        cell: 7_000.0,
        range: 70_000.0,
        fallback_range: 115_000.0,
        layer: 0,
        members: [1, 6],
        spread: 0.24,
        mix: &[(Cumulus, 0.72), (Fragment, 0.1), (Remnant, 0.18)],
        scale: [0.75, 1.35],
        life: [15.0, 35.0],
        eye_altitude: None,
        top: 1_800.0,
        typical: 1_000.0,
        far: Some(0),
        bridges: false,
    },
    Tier {
        name: "masses",
        cell: 16_000.0,
        range: 150_000.0,
        fallback_range: 270_000.0,
        layer: 1,
        members: [1, 4],
        spread: 0.22,
        mix: &[(Mass, 0.5), (Cumulus, 0.15), (Towering, 0.22), (Remnant, 0.13)],
        scale: [0.8, 1.3],
        life: [25.0, 60.0],
        eye_altitude: None,
        top: 6_500.0,
        typical: 2_400.0,
        far: Some(1),
        bridges: true,
    },
    Tier {
        name: "clusters",
        cell: 40_000.0,
        range: 260_000.0,
        fallback_range: 720_000.0,
        layer: 2,
        members: [1, 3],
        spread: 0.2,
        mix: &[(Cluster, 0.62), (Towering, 0.18), (Mass, 0.2)],
        scale: [0.8, 1.3],
        life: [40.0, 90.0],
        eye_altitude: None,
        top: 6_500.0,
        typical: 5_000.0,
        far: Some(2),
        bridges: true,
    },
    Tier {
        name: "belts",
        cell: 90_000.0,
        range: 360_000.0,
        fallback_range: 2_500_000.0,
        layer: 3,
        members: [1, 5],
        spread: 0.22,
        mix: &[(Sheet, 0.65), (Cluster, 0.35)],
        scale: [0.9, 1.5],
        life: [90.0, 180.0],
        eye_altitude: None,
        top: 6_000.0,
        typical: 9_000.0,
        far: Some(3),
        bridges: false,
    },
    Tier {
        name: "bands",
        cell: 24_000.0,
        range: 150_000.0,
        fallback_range: 270_000.0,
        layer: 1,
        members: [1, 3],
        spread: 0.26,
        mix: &[(Band, 0.75), (Sheet, 0.1), (Remnant, 0.15)],
        scale: [0.8, 1.25],
        life: [40.0, 90.0],
        eye_altitude: None,
        top: 3_500.0,
        typical: 2_400.0,
        far: Some(1),
        bridges: true,
    },
    Tier {
        name: "veils",
        cell: 60_000.0,
        range: 240_000.0,
        fallback_range: 900_000.0,
        layer: 4,
        members: [1, 3],
        spread: 0.25,
        mix: &[(Veil, 0.85), (Sheet, 0.15)],
        scale: [0.9, 1.5],
        life: [60.0, 150.0],
        eye_altitude: None,
        top: 4_000.0,
        typical: 8_000.0,
        far: Some(4),
        bridges: false,
    },
    Tier {
        name: "cirrus",
        cell: 50_000.0,
        range: 240_000.0,
        fallback_range: 900_000.0,
        layer: 5,
        members: [2, 6],
        spread: 0.3,
        mix: &[(Cirrus, 1.0)],
        scale: [0.8, 1.6],
        life: [40.0, 120.0],
        eye_altitude: None,
        top: 4_000.0,
        typical: 8_000.0,
        far: Some(4),
        bridges: false,
    },
    Tier {
        name: "orbital",
        cell: 220_000.0,
        range: 30_000_000.0,
        fallback_range: 30_000_000.0,
        layer: 3,
        members: [2, 7],
        spread: 0.2,
        mix: &[(Sheet, 0.6), (Cluster, 0.4)],
        // Synoptic cloud masses of 40 to 100 km: a few pixels from orbit,
        // where ordinary clouds are far below one pixel. Only without a
        // far field, which represents them continuously.
        scale: [9.0, 15.0],
        life: [120.0, 240.0],
        eye_altitude: Some([110_000.0, 320_000.0]),
        top: 60_000.0,
        typical: 90_000.0,
        far: None,
        bridges: false,
    },
];

/// Index of the orbital stand-in tier.
const ORBITAL: usize = 8;
/// Far-field channels: cumulus; masses and bands; clusters; belts; the
/// high veils and cirrus.
pub(crate) const FAR_CHANNELS: usize = 5;
/// Projected-size fade for the legacy population without a far field.
const FALLBACK_DOT_FADE: [f64; 2] = [2.5, 7.0];
/// Instances fade out between this fraction of their range and the range.
pub(crate) const RANGE_FADE: f64 = 0.72;

impl Tier {
    /// Instance range with or without a far field.
    pub(crate) fn instance_range(&self, far: bool) -> f64 {
        if far { self.range } else { self.fallback_range }
    }

    /// Probability that a cell of this tier holds a cluster, from the
    /// shared cloudiness `f`: every tier is dense where the field is and
    /// clear where it is clear, small tiers reaching further out to the
    /// fringes, large tiers only into the cores.
    /// `f` is the high-level cloudiness for the cirrus tier.
    fn occupancy(&self, c: &Climate, f: f64) -> f64 {
        match self.name {
            // Scraps fringe the fields and linger in decaying gaps.
            "scraps" => (0.06 + 0.6 * smoothstep(0.02, 0.3, f) * (1.0 - 0.55 * smoothstep(0.6, 0.95, f))) * (0.35 + 0.65 * c.decay),
            "cumulus" => 0.95 * smoothstep(0.1, 0.5, f),
            "masses" => 0.9 * smoothstep(0.42, 0.8, f),
            "clusters" => 0.8 * smoothstep(0.6, 0.92, f),
            "belts" => 0.75 * smoothstep(0.68, 0.96, f) * smoothstep(0.45, 0.85, c.coverage),
            // Streets and rolls in organized fields, short of the merged
            // cores.
            "bands" => 0.6 * smoothstep(0.3, 0.62, f) * (1.0 - smoothstep(0.8, 1.0, f)) * (0.25 + 0.75 * c.organization),
            // Translucent mid-level veils where coverage is high and old
            // convection is spreading out and decaying.
            "veils" => 0.65 * smoothstep(0.45, 0.85, c.coverage) * (0.3 + 0.7 * c.decay) * (1.0 - 0.6 * c.convective),
            "cirrus" => 0.85 * smoothstep(0.25, 0.75, f),
            _ => smoothstep(0.3, 0.85, c.coverage),
        }
    }

    /// Archetype weight modulated by the regional regime.
    fn weight(a: CloudArchetype, base: f64, c: &Climate) -> f64 {
        base * match a {
            Towering => 0.25 + 2.6 * c.convective,
            Mass => 0.7 + 0.8 * c.convective,
            Fragment | Remnant => 0.4 + 1.8 * c.decay,
            Cumulus => 1.2 - 0.6 * c.decay,
            Cluster => 0.5 + c.coverage,
            Sheet => 0.3 + 1.3 * c.coverage,
            Cirrus | Veil | Band => 1.0,
        }
    }

    /// Instance presence at eye distance `d` with focal length `focal`
    /// pixels (range and dot fades), without life cycles. The far field
    /// carries one minus this.
    pub(crate) fn instance_presence(&self, d: f64, focal: f64, far: bool) -> f64 {
        let range = self.instance_range(far);
        let dots = if self.eye_altitude.is_some() {
            [0.6, 1.6]
        } else if far {
            igor_renderer::cloud_tree::FAR_DOT_FADE.map(f64::from)
        } else {
            FALLBACK_DOT_FADE
        };
        (1.0 - smoothstep(RANGE_FADE * range, range, d)) * smoothstep(dots[0], dots[1], self.typical * focal / d.max(1.0))
    }
}

// ------------------------------------------------------------ cube cells

/// Face bases: normal, u and v axes.
const FACES: [[DVec3; 3]; 6] = [
    [DVec3::X, DVec3::Z, DVec3::Y],
    [DVec3::NEG_X, DVec3::NEG_Z, DVec3::Y],
    [DVec3::Y, DVec3::X, DVec3::Z],
    [DVec3::NEG_Y, DVec3::X, DVec3::NEG_Z],
    [DVec3::Z, DVec3::NEG_X, DVec3::Y],
    [DVec3::NEG_Z, DVec3::X, DVec3::Y],
];

fn face_direction(face: usize, uv: DVec2) -> DVec3 {
    let [n, u, v] = FACES[face];
    (n + u * uv.x + v * uv.y).normalize()
}

fn face_uv(face: usize, dir: DVec3) -> Option<DVec2> {
    let [n, u, v] = FACES[face];
    let z = dir.dot(n);
    (z > 1e-3).then(|| DVec2::new(dir.dot(u), dir.dot(v)) / z)
}

/// Cells per face side for a tier.
fn cells_per_side(tier: &Tier) -> i32 {
    ((FRAC_PI_2 * world_core::planet::RADIUS / tier.cell).ceil() as i32).max(1)
}

/// Inclusive cell index ranges of a face covering a spherical cap (wind
/// frame centre `dir`, angular radius `cap`), or `None` if the face
/// misses it.
fn face_cells(face: usize, dir: DVec3, cap: f64, n: i32) -> Option<[i32; 4]> {
    let size = 2.0 / f64::from(n);
    // Face centre to cap centre exceeds the cap plus the face's
    // half-diagonal (54.7 degrees).
    if dir.dot(FACES[face][0]).clamp(-1.0, 1.0).acos() > cap + 0.96 {
        return None;
    }
    let (mut lo, mut hi) = (DVec2::splat(-1.0), DVec2::splat(1.0));
    if cap < 0.6 {
        // UV box of the cap boundary on this face.
        let a = local_north(dir);
        let b = a.cross(dir);
        let (mut bl, mut bh) = (DVec2::splat(f64::MAX), DVec2::splat(f64::MIN));
        let mut all = true;
        for k in 0..=24 {
            let p = if k == 24 {
                dir
            } else {
                let phi = TAU * f64::from(k) / 24.0;
                dir * cap.cos() + (a * phi.cos() + b * phi.sin()) * cap.sin()
            };
            match face_uv(face, p) {
                Some(uv) => {
                    bl = bl.min(uv);
                    bh = bh.max(uv);
                }
                None => all = false,
            }
        }
        if bl.x > bh.x {
            return None;
        }
        if all {
            lo = (bl - size).max(lo);
            hi = (bh + size).min(hi);
        }
    }
    let index = |x: f64| (((x + 1.0) / size).floor() as i32).clamp(0, n - 1);
    Some([index(lo.x), index(hi.x), index(lo.y), index(hi.y)])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct CellKey {
    tier: u8,
    face: u8,
    i: i32,
    j: i32,
}

impl CellKey {
    fn id(&self) -> u64 {
        hash(&[u64::from(self.tier), u64::from(self.face), self.i as u64, self.j as u64])
    }

    fn center(&self, n: i32) -> DVec2 {
        let size = 2.0 / f64::from(n);
        DVec2::new(-1.0 + (f64::from(self.i) + 0.5) * size, -1.0 + (f64::from(self.j) + 0.5) * size)
    }
}

/// Generation-independent content of a cell, cached.
#[derive(Clone, Copy, Debug)]
struct Cell {
    /// Cluster centre (wind-frame unit direction), or `None` for an empty
    /// cell.
    cluster: Option<DVec3>,
    members: u32,
    climate: Climate,
    /// Shared cloudiness at the cluster centre.
    cloudiness: f64,
    /// Regional wind displacement basis at the cluster centre.
    flow: [DVec3; 2],
    last_used: u64,
}

// -------------------------------------------------------------- hierarchy

/// Camera-independent inputs of placement, shared with the far-field
/// builder thread.
pub(crate) struct Shared {
    seed: u64,
    weather: Weather,
    layers: [Layer; 6],
    first_variant: HashMap<CloudArchetype, (u32, u32)>,
    /// Per prototype: bounds and density moments.
    pub(crate) protos: Vec<ProtoInfo>,
}

/// Density moments of a prototype (local metres).
#[derive(Clone, Copy, Debug)]
pub(crate) struct ProtoInfo {
    pub bounds: Aabb,
    /// Integral of density over the volume.
    pub mass: f64,
    /// Long and short widths of the prototype's horizontal Gaussian.
    pub sigma: DVec2,
    /// Its long axis in the prototype's X/Z plane.
    pub footprint_axis: DVec2,
    /// Extinction multiplier of the prototype.
    pub extinction: f64,
}

impl ProtoInfo {
    fn measure(field: &CloudField) -> Self {
        let bounds = field.bounds();
        let (lo, hi) = (DVec3::from_array(bounds.min.as_dvec3().to_array()), DVec3::from_array(bounds.max.as_dvec3().to_array()));
        const N: usize = 16;
        let step = (hi - lo) / N as f64;
        let cell = step.max_element() as f32;
        let (mut mass, mut mx, mut mz, mut mxx, mut mzz, mut mxz) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        for k in 0..N {
            for j in 0..N {
                for i in 0..N {
                    let p = lo + step * DVec3::new(i as f64 + 0.5, j as f64 + 0.5, k as f64 + 0.5);
                    let rho = f64::from(field.density_lod(igor_renderer::glam::Vec3::from_array(p.as_vec3().to_array()), cell));
                    mass += rho;
                    mx += rho * p.x;
                    mz += rho * p.z;
                    mxx += rho * p.x * p.x;
                    mzz += rho * p.z * p.z;
                    mxz += rho * p.x * p.z;
                }
            }
        }
        let volume = step.x * step.y * step.z;
        let m = mass.max(1e-9);
        let var_x = (mxx / m - (mx / m).powi(2)).max(0.0);
        let var_z = (mzz / m - (mz / m).powi(2)).max(0.0);
        let mean_var = 0.5 * (var_x + var_z);
        let mean = mean_var.sqrt().max(0.1 * (hi - lo).max_element());
        let cov = mxz / m - mx * mz / (m * m);
        let split = (0.5 * (var_x - var_z)).hypot(cov);
        let angle = 0.5 * (2.0 * cov).atan2(var_x - var_z);
        let (sin, cos) = angle.sin_cos();
        // Keep the area used by the optical calibration while transferring
        // the orientation and aspect of the horizontal density moments.
        let stretch = ((mean_var + split).max(1.0) / (mean_var - split).max(1.0)).sqrt().min(3.2).sqrt();
        let sigma = DVec2::new(mean * stretch, mean / stretch);
        Self { bounds, mass: mass * volume, sigma, footprint_axis: DVec2::new(cos, sin), extinction: f64::from(field.params().extinction) }
    }
}

/// A cloud of the hierarchy at one moment, independent of the camera.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Layout {
    pub key: u64,
    pub prototype: u32,
    pub archetype: CloudArchetype,
    /// Wind-frame direction of the cloud (tier's layer), with the regional
    /// flow displacement.
    pub dir: DVec3,
    /// Wind-frame direction without the flow (life-cycle terrain bound).
    base_dir: DVec3,
    /// Wind-frame heading of the cloud's local +X, or `None` for downwind
    /// with a small per-cloud deviation (`yaw`).
    heading: Option<DVec3>,
    yaw: f64,
    pub scale: f64,
    full_scale: f64,
    /// Base above local ground in metres.
    pub agl: f64,
    /// Life-cycle presence times the cloud's opacity share (veils).
    pub life: f64,
    period: f64,
    offset: f64,
    generation: f64,
}

impl Layout {
    /// Local +X in the frame indicated by `from_layer`. The spin axis is
    /// unchanged by drift within a layer and rotated when changing frames.
    fn tangent_x(&self, up: DVec3, spin_axis: DVec3, from_layer: DQuat) -> DVec3 {
        if let Some(heading) = self.heading {
            let heading = from_layer * heading;
            (heading - up * heading.dot(up)).normalize_or(local_north(up))
        } else {
            let downwind = spin_axis.cross(up).normalize_or(local_north(up));
            DQuat::from_axis_angle(up, self.yaw) * downwind
        }
    }
}

fn pick_archetype(r: &mut Rng, tier: &Tier, c: &Climate) -> CloudArchetype {
    let total: f64 = tier.mix.iter().map(|&(a, w)| Tier::weight(a, w, c)).sum();
    let mut pick = r.unit() * total;
    for &(a, w) in tier.mix {
        pick -= Tier::weight(a, w, c);
        if pick <= 0.0 {
            return a;
        }
    }
    tier.mix[0].0
}

fn class_offset(r: &mut Rng, archetype: CloudArchetype) -> f64 {
    match archetype {
        Fragment => r.range(-100.0, 350.0),
        Remnant => r.range(150.0, 900.0),
        Cumulus => r.range(-80.0, 120.0),
        Mass | Towering => r.range(-60.0, 100.0),
        Cluster => r.range(300.0, 900.0),
        Sheet => r.range(900.0, 1_800.0),
        Band => r.range(0.0, 500.0),
        // High clouds: offsets from the regional base to their layers.
        Veil => r.range(2_800.0, 4_500.0),
        Cirrus => r.range(8_600.0, 11_000.0),
    }
}

impl Shared {
    /// Content of a cell (pure; the population caches it).
    fn make_cell(&self, key: CellKey, tier: &Tier, frame: u64) -> Cell {
        let n = cells_per_side(tier);
        let size = 2.0 / f64::from(n);
        let mut r = Rng::new(hash(&[self.seed, key.id(), 0xce11]));
        let jitter = DVec2::new(r.range(-0.38, 0.38), r.range(-0.38, 0.38)) * size;
        let dir = face_direction(usize::from(key.face), key.center(n) + jitter);
        let climate = self.weather.sample(dir);
        let cloudiness = if tier.name == "cirrus" { self.weather.high_cloudiness(dir, &climate) } else { self.weather.cloudiness(dir, &climate) };
        let occupied = r.unit() < tier.occupancy(&climate, cloudiness);
        let [lo, hi] = tier.members;
        // Dense cores hold more, larger and closer members: they merge
        // into connected masses.
        let fill = (0.3 + 0.7 * cloudiness) * r.unit().powf(0.7);
        let members = lo + ((f64::from(hi - lo) + 0.99) * fill) as u32;
        let flow = if occupied { self.weather.flow_basis(dir, tier.layer) } else { [DVec3::ZERO; 2] };
        Cell { cluster: occupied.then_some(dir), members: members.min(hi), climate, cloudiness, flow, last_used: frame }
    }

    /// Member `m` of a cell at time `t`, or `None` while dissolved.
    fn member(&self, key: &CellKey, tier: &Tier, cell: &Cell, cluster: DVec3, m: u32, t: f64) -> Option<Layout> {
        let slot = hash(&[self.seed, key.id(), u64::from(m)]);
        let mut r = Rng::new(slot);
        // Life cycle: form, live, dissolve, and reform as a new cloud.
        let period = r.range(tier.life[0], tier.life[1]) * 60.0;
        let offset = r.unit();
        let age = t / period + offset;
        let generation = age.floor();
        let phase = age - generation;
        let life = smoothstep(0.0, 0.12, phase) * (1.0 - smoothstep(0.85, 1.0, phase));
        if life <= 0.003 {
            return None;
        }
        let mut r = Rng::new(hash(&[slot, generation as i64 as u64]));
        let c = &cell.climate;
        let archetype = pick_archetype(&mut r, tier, c);
        let (first, count) = self.first_variant[&archetype];
        let prototype = first + (r.unit() * f64::from(count)) as u32 % count;
        // Members string out downwind around the cluster centre (streets
        // and elongated clusters); the first sits near it. Dense cores
        // pack them closer so they merge.
        let tight = 1.15 - 0.45 * cell.cloudiness;
        let spread = tier.spread * tight * tier.cell / world_core::planet::RADIUS * if m == 0 { 0.4 } else { 1.0 };
        let along = self.weather.downwind(cluster);
        let across = cluster.cross(along);
        let base_dir = (cluster + (along * (1.7 * r.normal()) + across * (0.6 * r.normal())) * spread).normalize();
        let full_scale = (r.range(tier.scale[0].ln(), tier.scale[1].ln())).exp() * (0.85 + 0.3 * cell.cloudiness);
        let scale = f64::from((full_scale * (0.8 + 0.2 * life)) as f32);
        let agl = c.base_agl + class_offset(&mut r, archetype);
        let agl = if archetype == Cumulus { agl.clamp(1_000.0, 2_000.0) } else { agl };
        let yaw = r.normal() * 0.3;
        // The whole cluster shares one regional displacement: connected
        // members move together.
        let dir = self.displace(base_dir, &cell.flow, tier.layer, t);
        let key = hash(&[slot, generation as i64 as u64, 0xc10d]) | 1;
        Some(Layout { key, prototype, archetype, dir, base_dir, heading: None, yaw, scale, full_scale, agl, life, period, offset, generation })
    }

    /// Wind-frame direction moved by the regional flow at time `t`.
    fn displace(&self, dir: DVec3, flow: &[DVec3; 2], layer: usize, t: f64) -> DVec3 {
        let r = world_core::planet::RADIUS + LAYER_ALTITUDE[layer];
        (dir * r + flow_offset(flow, layer, t)).normalize()
    }

    /// Translucent veil joining two neighbouring members of a cluster, or
    /// `None` when they are too far apart, already merged or dissolved.
    fn bridge(&self, a: &Layout, b: &Layout) -> Option<Layout> {
        let ra = f64::from(a.archetype.typical_radius()) * a.scale;
        let rb = f64::from(b.archetype.typical_radius()) * b.scale;
        let chord = a.dir.distance(b.dir) * world_core::planet::RADIUS;
        let gap = chord - 0.9 * (ra + rb);
        if gap <= 0.15 * (ra + rb) || chord > 3.2 * (ra + rb) {
            return None;
        }
        let life = a.life.min(b.life);
        let mut r = Rng::new(hash(&[a.key, b.key, 0xb41d]));
        let (first, count) = self.first_variant[&Remnant];
        let prototype = first + (r.unit() * f64::from(count)) as u32 % count;
        // Weighted by the time-independent sizes: the veil stays rigidly
        // between the two masses as they grow and shrink.
        let (fa, fb) = (f64::from(a.archetype.typical_radius()) * a.full_scale, f64::from(b.archetype.typical_radius()) * b.full_scale);
        let mid = (a.dir * fa + b.dir * fb).normalize();
        let heading = (b.dir - a.dir).normalize();
        // A remnant stretched across the gap, slightly overlapping both.
        let scale = ((chord * 0.55) / f64::from(Remnant.typical_radius())).clamp(0.6, 6.0);
        // Thinner where the gap is wide; never as opaque as the masses.
        let opacity = 0.55 * (1.0 - smoothstep(1.2, 3.2, chord / (ra + rb))) + 0.12;
        Some(Layout {
            key: hash(&[a.key, b.key, 0xb41d]) | 1,
            prototype,
            archetype: Remnant,
            dir: mid,
            base_dir: (a.base_dir + b.base_dir).normalize(),
            heading: Some(heading),
            yaw: 0.0,
            scale,
            full_scale: scale,
            agl: 0.5 * (a.agl + b.agl) + r.range(0.0, 250.0),
            life: life * opacity,
            period: a.period,
            offset: a.offset,
            generation: a.generation,
        })
    }

    /// Clouds of an occupied cell at time `t`: members, then veils
    /// between consecutive close members.
    fn cell_clouds(&self, key: &CellKey, tier: &Tier, cell: &Cell, cluster: DVec3, t: f64, out: &mut Vec<Layout>) {
        let start = out.len();
        let mut previous: Option<Layout> = None;
        for m in 0..cell.members {
            let Some(l) = self.member(key, tier, cell, cluster, m, t) else {
                continue;
            };
            out.push(l);
            if tier.bridges {
                if let Some(p) = previous {
                    if let Some(v) = self.bridge(&p, &l) {
                        out.push(v);
                    }
                }
                previous = Some(l);
            }
        }
        let _ = start;
    }
}

// ------------------------------------------------------------ population

/// Camera inputs of one population update, in planet-centred metres.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Eye {
    pub position: DVec3,
    pub right: DVec3,
    pub up: DVec3,
    pub forward: DVec3,
    /// Tangents of half the horizontal and vertical field of view.
    pub tan: [f64; 2],
    /// Pixels per unit tangent, vertically.
    pub focal: f64,
}

impl Eye {
    /// Conservative sphere-in-frustum test (relative position).
    fn sees(&self, rel: DVec3, radius: f64) -> bool {
        let f = self.forward;
        let plane = |n: DVec3| rel.dot(n.normalize()) >= -radius;
        plane(f)
            && plane(self.right + f * self.tan[0])
            && plane(-self.right + f * self.tan[0])
            && plane(self.up + f * self.tan[1])
            && plane(-self.up + f * self.tan[1])
    }
}

/// Counters of one update.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PopulationStats {
    pub cells_visited: usize,
    pub cells_occupied: usize,
    pub cells_cached: usize,
    pub per_tier: [usize; TIERS.len()],
    pub bridges: usize,
    pub budget_dropped: usize,
    pub cpu_ms: f32,
    pub min_ground_clearance: Option<f64>,
    pub flat_cumulus_agl: Option<[f64; 2]>,
}

/// The planetary cloud population: prototypes, the weather and wind, and
/// the cached cells.
pub(crate) struct Population {
    seed: u64,
    weather: Weather,
    wind: WindConfig,
    shared: Option<Arc<Shared>>,
    prototypes: Arc<Vec<Arc<CloudField>>>,
    first_variant: HashMap<CloudArchetype, (u32, u32)>,
    protos: Vec<ProtoInfo>,
    cells: HashMap<CellKey, Cell>,
    terrain: HashMap<u64, (f64, f64)>,
    frame: u64,
    /// Distant clouds are carried by a far field instead of the orbital
    /// stand-in tier.
    pub far_field: bool,
    /// The renderer's extinction per unit density per metre
    /// (`CloudSettings::extinction`): the far field holds optical depths.
    pub far_extinction: f64,
    far: FarState,
    /// Upper bound on instances handed to the renderer.
    pub budget: usize,
    pub stats: PopulationStats,
}

/// Background baking of the far field.
#[derive(Default)]
struct FarState {
    calibration: Option<Arc<far::Calibration>>,
    current: Option<Arc<far::FarMap>>,
    job: Option<std::thread::JoinHandle<far::FarMap>>,
}

/// Terrain elevation under a planet-centred direction, for far-field bakes.
pub(crate) type GroundFn = Arc<dyn Fn(DVec3) -> f64 + Send + Sync>;

/// The far field is rebuilt when the eye's nadir has moved this fraction
/// of the finest level's radius from the map centre...
const FAR_REBUILD_MOVE: f64 = 0.1;
/// ... or after this much weather time (drift between wind layers).
const FAR_REBUILD_SECONDS: f64 = 30.0;

/// Minimum clearance above terrain along the swept footprint.
pub(crate) const TERRAIN_CLEARANCE: f64 = 350.0;
/// Allow for high ground in the coarse planet-cell culling before the
/// individual clouds' terrain elevations have been calculated.
const HIGH_GROUND_MARGIN: f64 = 18_000.0;

struct PlacedCloud {
    instance: CloudInstance,
    projected: f64,
    ground_clearance: f64,
    flat_cumulus_agl: Option<f64>,
}

fn footprint_angle(bounds: Aabb, scale: f64) -> f64 {
    let outer = bounds.min.abs().max(bounds.max.abs()).as_dvec3();
    let far = outer.x.hypot(outer.z) * scale;
    // The radial distance is at least the water datum, so this bounds the
    // angle of every point with this much tangential displacement.
    (far / (RADIUS + WATER_SURFACE_ELEVATION)).min(1.0).asin()
}

fn anchor_for_base(bounds: Aabb, scale: f64, base: f64) -> (f64, f64) {
    let nearest = bounds.min.max(-bounds.max).max(igor_renderer::glam::Vec3::ZERO).as_dvec3();
    let horizontal = nearest.x.hypot(nearest.z) * scale;
    let radius = RADIUS + base;
    let bottom = (radius * radius - horizontal * horizontal).max(0.0).sqrt();
    let anchor = bottom - f64::from(bounds.min.y) * scale;
    (anchor, bottom.hypot(horizontal) - RADIUS)
}

impl Population {
    pub(crate) fn new(seed: u64, coverage_bias: f64, wind: WindConfig, budget: usize) -> Self {
        let mut prototypes = Vec::new();
        let mut first_variant = HashMap::new();
        for (archetype, count) in VARIANTS {
            first_variant.insert(archetype, (prototypes.len() as u32, count));
            for v in 0..count {
                prototypes.push(archetype.params(hash(&[seed, archetype as u64, u64::from(v)])));
            }
        }
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
        let (prototypes, protos): (Vec<_>, Vec<_>) = std::thread::scope(|scope| {
            let jobs: Vec<_> = prototypes
                .chunks(prototypes.len().div_ceil(threads).max(1))
                .map(|chunk| {
                    scope.spawn(move || {
                        chunk
                            .iter()
                            .map(|p| {
                                let field = CloudField::new(*p);
                                let info = ProtoInfo::measure(&field);
                                (Arc::new(field), info)
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            jobs.into_iter().flat_map(|job| job.join().expect("cloud prototype generation")).unzip()
        });
        Self {
            seed,
            weather: Weather::new(seed, coverage_bias),
            wind,
            shared: None,
            prototypes: Arc::new(prototypes),
            first_variant,
            protos,
            cells: HashMap::new(),
            terrain: HashMap::new(),
            frame: 0,
            far_field: true,
            far_extinction: 0.06,
            far: FarState::default(),
            budget,
            stats: PopulationStats::default(),
        }
    }

    /// Every prototype, in the order instances refer to them.
    pub(crate) fn prototypes(&self) -> &Arc<Vec<Arc<CloudField>>> {
        &self.prototypes
    }

    pub(crate) fn invalidate_terrain(&mut self) {
        self.terrain.clear();
    }

    /// Camera-independent placement inputs (available after the first
    /// update or `set_wind_reference`).
    #[cfg(test)]
    pub(crate) fn shared(&self) -> Option<&Arc<Shared>> {
        self.shared.as_ref()
    }

    fn establish(&mut self, reference: DVec3) -> Arc<Shared> {
        if let Some(s) = &self.shared {
            return Arc::clone(s);
        }
        let layers = self.wind.layers(reference);
        self.weather.set_axis(layers[0].axis);
        let shared = Arc::new(Shared { seed: self.seed, weather: self.weather, layers, first_variant: self.first_variant.clone(), protos: self.protos.clone() });
        self.shared = Some(Arc::clone(&shared));
        shared
    }

    /// The far field for an eye at planet-centred `eye` and weather time
    /// `t`, or `None` without one. Rebuilds run in the background, so the
    /// map can be a few frames old; the first one is built at once.
    pub(crate) fn far_map(&mut self, eye: DVec3, t: f64, ground: &GroundFn) -> Option<Arc<far::FarMap>> {
        if !self.far_field {
            return None;
        }
        let shared = self.establish(eye);
        if self.far.job.as_ref().is_some_and(|j| j.is_finished()) {
            let map = self.far.job.take().expect("far job").join().expect("far field bake");
            self.far.current = Some(Arc::new(map));
        }
        let nadir = (shared.layers[0].rotation(t).inverse() * eye).normalize();
        let stale = self.far.current.as_ref().is_none_or(|m| {
            m.center.dot(nadir).clamp(-1.0, 1.0).acos() > FAR_REBUILD_MOVE * far::LEVEL_ARC[0] / RADIUS || (t - m.time).abs() > FAR_REBUILD_SECONDS
        });
        if stale && self.far.job.is_none() {
            if self.far.calibration.as_ref().is_some_and(|c| c.extinction != self.far_extinction) {
                self.far.calibration = None;
            }
            let extinction = self.far_extinction;
            let calibration = Arc::clone(self.far.calibration.get_or_insert_with(|| Arc::new(far::Calibration::measure(&shared, extinction))));
            let ground = Arc::clone(ground);
            let shared = Arc::clone(&shared);
            let eye_dir = eye.normalize();
            let job = std::thread::Builder::new()
                .name("cloud far field".into())
                .spawn(move || far::build(&shared, &calibration, eye_dir, t, &*ground))
                .expect("far field thread");
            self.far.job = Some(job);
        }
        if self.far.current.is_none() {
            if let Some(job) = self.far.job.take() {
                self.far.current = Some(Arc::new(job.join().expect("far field bake")));
            }
        }
        self.far.current.clone()
    }

    /// Rotation of planet-centred world directions into the map frame of
    /// `map` at weather time `t`.
    pub(crate) fn far_orientation(&self, map: &far::FarMap, t: f64) -> DQuat {
        self.shared.as_ref().map_or(DQuat::IDENTITY, |s| map.map_from_world(s, t))
    }

    /// Fix the wind frames. The heading is measured at `reference`
    /// (otherwise at the first eye position).
    #[cfg(test)]
    pub(crate) fn set_wind_reference(&mut self, reference: DVec3) {
        self.establish(reference);
    }

    /// Regional climate at a world point at time `t` (for diagnostics).
    #[allow(dead_code)]
    pub(crate) fn climate(&self, world: DVec3, t: f64) -> Climate {
        let q = self.shared.as_ref().map_or(DQuat::IDENTITY, |s| s.layers[0].rotation(t));
        self.weather.sample((q.inverse() * world).normalize())
    }

    fn cell(&mut self, shared: &Shared, key: CellKey, tier: &Tier) -> Cell {
        let frame = self.frame;
        let cell = self.cells.entry(key).or_insert_with(|| shared.make_cell(key, tier, frame));
        cell.last_used = frame;
        *cell
    }

    /// Instances for the current view at time `t` seconds.
    pub(crate) fn update(&mut self, eye: &Eye, t: f64, terrain: &dyn Fn(DVec3, f64) -> (f64, f64)) -> Vec<CloudInstance> {
        let clock = std::time::Instant::now();
        self.frame += 1;
        let (mut out, mut stats) = self.collect(eye, t, terrain, true);
        // Keep the clouds that are largest on screen within the budget.
        if out.len() > self.budget {
            stats.budget_dropped = out.len() - self.budget;
            out.select_nth_unstable_by(self.budget, |a, b| b.projected.total_cmp(&a.projected));
            out.truncate(self.budget);
        }
        // Bound the caches: drop cells unused for a while.
        if self.cells.len() > 60_000 {
            let frame = self.frame;
            self.cells.retain(|_, c| c.last_used + 120 > frame);
        }
        if self.terrain.len() > 200_000 {
            self.terrain.clear();
        }
        stats.cells_cached = self.cells.len();
        stats.min_ground_clearance = out.iter().map(|c| c.ground_clearance).min_by(f64::total_cmp);
        for agl in out.iter().filter_map(|c| c.flat_cumulus_agl) {
            let range = stats.flat_cumulus_agl.get_or_insert([agl, agl]);
            *range = [range[0].min(agl), range[1].max(agl)];
        }
        stats.cpu_ms = clock.elapsed().as_secs_f32() * 1000.0;
        self.stats = stats;
        out.into_iter().map(|c| c.instance).collect()
    }

    /// Every instance that can shade the ground around the camera this
    /// frame, inside or outside the view: the same clouds, placement and
    /// presence as [`update`](Self::update) (presence depends only on the
    /// eye distance), without frustum culling or the budget. Shadows of
    /// clouds behind the camera then fall on visible ground, and clouds
    /// keep their shadows while the camera turns. Returns the instances and
    /// the CPU time in milliseconds. Call after `update` in the same frame.
    pub(crate) fn casters(&mut self, eye: &Eye, t: f64, terrain: &dyn Fn(DVec3, f64) -> (f64, f64)) -> (Vec<CloudInstance>, f32) {
        let clock = std::time::Instant::now();
        let (out, _) = self.collect(eye, t, terrain, false);
        (out.into_iter().map(|c| c.instance).collect(), clock.elapsed().as_secs_f32() * 1000.0)
    }

    /// Clouds of every tier in range of the eye; `cull` restricts them to
    /// the view frustum.
    fn collect(&mut self, eye: &Eye, t: f64, terrain: &dyn Fn(DVec3, f64) -> (f64, f64), cull: bool) -> (Vec<PlacedCloud>, PopulationStats) {
        let shared = self.establish(eye.position);
        let layers = shared.layers;
        let mut stats = PopulationStats::default();
        let radius = world_core::planet::RADIUS;
        let eye_r = eye.position.length();
        let eye_altitude = eye_r - radius;
        let reach = |r: f64| (r * r - radius * radius).max(0.0).sqrt();
        let mut out: Vec<PlacedCloud> = Vec::new();
        let mut layouts = Vec::new();
        for (index, tier) in TIERS.iter().enumerate() {
            if index == ORBITAL && self.far_field {
                continue;
            }
            let tier_presence = tier.eye_altitude.map_or(1.0, |[a, b]| smoothstep(a, b, eye_altitude));
            if tier_presence <= 0.0 {
                continue;
            }
            let layer = layers[tier.layer];
            let rotation = layer.rotation(t);
            let inverse = rotation.inverse();
            let eye_wind = inverse * eye.position;
            let eye_dir = eye_wind / eye_r;
            let layer_r = radius + LAYER_ALTITUDE[tier.layer];
            // Range limited by the horizon of the cloud tops.
            let top = tier.top + HIGH_GROUND_MARGIN;
            let tier_range = tier.instance_range(self.far_field);
            let range = tier_range.min(reach(eye_r) + reach(layer_r + top) + top);
            let cos_cap = (eye_r * eye_r + layer_r * layer_r - range * range) / (2.0 * eye_r * layer_r);
            if cos_cap >= 1.0 {
                continue;
            }
            let cap = cos_cap.clamp(-1.0, 1.0).acos();
            let n = cells_per_side(tier);
            let cell_angle = tier.cell / radius;
            // Margin for the elongated cluster spread, cloud size and the
            // regional flow.
            let margin = tier.cell * (0.9 + 5.0 * tier.spread) + top + FLOW_BOUND;
            for face in 0..6 {
                let Some([i0, i1, j0, j1]) = face_cells(face, eye_dir, cap, n) else {
                    continue;
                };
                for j in j0..=j1 {
                    for i in i0..=i1 {
                        let key = CellKey { tier: index as u8, face: face as u8, i, j };
                        let dir = face_direction(face, key.center(n));
                        if dir.dot(eye_dir).clamp(-1.0, 1.0).acos() > cap + 1.5 * cell_angle {
                            continue;
                        }
                        // Cell visibility: frustum and horizon of a bounding sphere.
                        let world = rotation * (dir * layer_r);
                        let rel = world - eye.position;
                        if cull && !eye.sees(rel, margin) {
                            continue;
                        }
                        let top = layer_r + margin;
                        if rel.length() - margin > reach(eye_r) + reach(top) {
                            continue;
                        }
                        stats.cells_visited += 1;
                        let cell = self.cell(&shared, key, tier);
                        let Some(cluster) = cell.cluster else { continue };
                        stats.cells_occupied += 1;
                        layouts.clear();
                        shared.cell_clouds(&key, tier, &cell, cluster, t, &mut layouts);
                        for l in &layouts {
                            if let Some(inst) = self.place(eye, tier, l, rotation, &layer, tier_presence, terrain, cull) {
                                stats.per_tier[index] += 1;
                                if l.heading.is_some() {
                                    stats.bridges += 1;
                                }
                                out.push(inst);
                            }
                        }
                    }
                }
            }
        }
        (out, stats)
    }

    /// Place a cloud of the hierarchy for the camera at time `t`, with its
    /// projected size for budget ranking, or `None` when it is out of
    /// range or out of view.
    #[allow(clippy::too_many_arguments)]
    fn place(
        &mut self,
        eye: &Eye,
        tier: &Tier,
        l: &Layout,
        rotation: DQuat,
        layer: &Layer,
        tier_presence: f64,
        terrain: &dyn Fn(DVec3, f64) -> (f64, f64),
        cull: bool,
    ) -> Option<PlacedCloud> {
        if l.life * tier_presence <= 0.003 {
            return None;
        }
        let world_dir = rotation * l.dir;
        let bounds = self.protos[l.prototype as usize].bounds;
        let typical = f64::from(l.archetype.typical_radius()) * l.scale * 2.6;
        let radius = bounds.size().as_dvec3().length() * (0.5 * l.scale);
        let nominal = world_dir * (RADIUS + l.agl) - eye.position;
        let tier_range = tier.instance_range(self.far_field);
        if nominal.length() > tier_range + HIGH_GROUND_MARGIN + radius || (cull && !eye.sees(nominal, HIGH_GROUND_MARGIN + radius * 2.0)) {
            return None;
        }
        // Local +Y up, local +X downwind (the archetypes' wind axis) with a
        // small per-cloud deviation, or along a veil's heading.
        let x = l.tangent_x(world_dir, layer.axis, rotation);
        let basis = DMat3::from_cols(x, world_dir, x.cross(world_dir));
        let (ground, ceiling) = *self.terrain.entry(l.key).or_insert_with(|| {
            // Bound the entire terrain under the drifting cloud. Caching
            // per life cycle avoids height jumps at terrain cache borders.
            let midpoint = layer.rotation((l.generation + 0.5 - l.offset) * l.period) * l.base_dir;
            let drift = (layer.omega * l.period * 0.5).abs() + FLOW_BOUND / RADIUS;
            let (ground, ceiling) = terrain(midpoint, drift + footprint_angle(bounds, f64::from(l.full_scale as f32)));
            (ground.max(WATER_SURFACE_ELEVATION), ceiling.max(WATER_SURFACE_ELEVATION))
        });
        let base = (ground + l.agl).max(ceiling + TERRAIN_CLEARANCE);
        let (anchor_radius, radial_base) = anchor_for_base(bounds, l.scale, base);
        let anchor = world_dir * anchor_radius;
        let center = DVec3::from_array(bounds.center().as_dvec3().to_array());
        let rel = anchor + basis * (center * l.scale) - eye.position;
        if cull && !eye.sees(rel, radius) {
            return None;
        }
        // Clouds only a few pixels across would draw as dots: fade them out
        // by the tier's typical size, beyond which the far field (or the
        // orbital tier) stands in for them.
        let projected = typical * eye.focal / rel.length().max(1.0);
        let presence = l.life * tier_presence * tier.instance_presence(rel.length(), eye.focal, self.far_field);
        if presence <= 0.003 {
            return None;
        }
        let instance = CloudInstance {
            prototype: l.prototype,
            placement: CloudPlacement { anchor: anchor.to_array(), rotation: igor_renderer::glam::DQuat::from_array(DQuat::from_mat3(&basis).to_array()) },
            scale: l.scale as f32,
            presence: presence as f32,
            key: l.key,
        };
        Some(PlacedCloud {
            projected,
            instance,
            ground_clearance: radial_base - ceiling,
            flat_cumulus_agl: (l.archetype == Cumulus && ceiling - ground < 100.0).then_some(radial_base - ground),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wind() -> WindConfig {
        WindConfig { speed: 10.0, heading: 60.0, shear_per_km: 0.2, veer_per_km: 8.0 }
    }

    fn eye_at(dir: DVec3, altitude: f64, forward: DVec3) -> Eye {
        let up = dir.normalize();
        let forward = forward.normalize();
        let right = forward.cross(up).normalize();
        let up = right.cross(forward);
        Eye { position: dir.normalize() * (world_core::planet::RADIUS + altitude), right, up, forward, tan: [0.9, 0.55], focal: 900.0 }
    }

    fn flat(_: DVec3, _: f64) -> (f64, f64) {
        (0.0, 0.0)
    }

    #[test]
    fn weather_has_clear_scattered_and_dense_regions() {
        let w = Weather::new(1, 0.0);
        let mut r = Rng::new(3);
        let (mut clear, mut dense, mut mid) = (0, 0, 0);
        for _ in 0..20_000 {
            let d = DVec3::new(r.normal(), r.normal(), r.normal()).normalize();
            let c = w.sample(d).coverage;
            clear += usize::from(c < 0.1);
            dense += usize::from(c > 0.75);
            mid += usize::from((0.25..0.6).contains(&c));
        }
        for (name, n) in [("clear", clear), ("dense", dense), ("scattered", mid)] {
            assert!(n > 1_500, "{name}: {n} of 20000 ({clear} clear, {mid} scattered, {dense} dense)");
        }
    }

    #[test]
    fn population_is_deterministic_and_camera_independent() {
        let up = DVec3::new(0.3, 0.5, 0.8).normalize();
        let forward = (DVec3::Y - up * up.y).normalize();
        let mut a = Population::new(4, 0.15, wind(), 10_000);
        a.set_wind_reference(up);
        let mut b = Population::new(4, 0.15, wind(), 10_000);
        b.set_wind_reference(up);
        let ea = eye_at(up, 2.0, forward);
        let first = a.update(&ea, 100.0, &flat);
        assert!(first.len() > 20, "{} clouds", first.len());
        // A camera that moved and looks elsewhere first must not change the
        // clouds seen afterwards from the original pose.
        let _ = b.update(&eye_at(up + forward * 0.01, 900.0, -forward), 100.0, &flat);
        let second = b.update(&ea, 100.0, &flat);
        let index: HashMap<u64, &CloudInstance> = second.iter().map(|i| (i.key, i)).collect();
        for i in &first {
            let j = index.get(&i.key).expect("same cloud");
            assert_eq!(i.prototype, j.prototype);
            assert_eq!(i.placement.anchor, j.placement.anchor);
        }
    }

    #[test]
    fn clouds_drift_continuously_with_the_wind() {
        let up = DVec3::new(-0.2, 0.1, 0.97).normalize();
        let forward = (DVec3::Y - up * up.y).normalize();
        let mut p = Population::new(9, 0.2, wind(), 10_000);
        p.set_wind_reference(up);
        let e = eye_at(up, 1_000.0, forward);
        let a = p.update(&e, 1000.0, &flat);
        let b = p.update(&e, 1001.0, &flat);
        let index: HashMap<u64, &CloudInstance> = b.iter().map(|i| (i.key, i)).collect();
        let mut matched = 0;
        for i in &a {
            if let Some(j) = index.get(&i.key) {
                let d = DVec3::from_array(i.placement.anchor).distance(DVec3::from_array(j.placement.anchor));
                // Between 10 m/s and the fastest (cirrus) layer plus the
                // regional flow, and nothing jumps.
                assert!(d > 5.0 && d < 30.0, "moved {d} m in one second");
                matched += 1;
            }
        }
        assert!(matched * 10 > a.len() * 9, "{matched} of {}", a.len());
    }

    #[test]
    fn sizes_and_spacing_are_varied() {
        let up = DVec3::new(0.6, 0.05, -0.8).normalize();
        let forward = (DVec3::Y - up * up.y).normalize();
        let mut p = Population::new(2, 0.25, wind(), 20_000);
        p.set_wind_reference(up);
        let e = eye_at(up, 3_000.0, forward * 0.9 - up * 0.1);
        let clouds = p.update(&e, 0.0, &flat);
        let protos = p.prototypes();
        let mut kinds = std::collections::HashSet::new();
        let mut radii: Vec<f64> = clouds.iter().map(|c| f64::from(protos[c.prototype as usize].params().radius * c.scale)).collect();
        for c in &clouds {
            kinds.insert(c.prototype);
        }
        radii.sort_by(f64::total_cmp);
        assert!(kinds.len() >= 12, "{} prototypes in view", kinds.len());
        let (small, large) = (radii[radii.len() / 10], radii[radii.len() * 9 / 10]);
        assert!(large > 5.0 * small, "radius p10 {small} p90 {large}");
        // Nearest-neighbour distances vary strongly: clusters and gaps.
        let pos: Vec<DVec3> = clouds.iter().filter(|c| protos[c.prototype as usize].params().radius < 500.0).map(|c| DVec3::from_array(c.placement.anchor)).collect();
        let mut nn: Vec<f64> = pos.iter().enumerate().map(|(i, a)| pos.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, b)| a.distance(*b)).fold(f64::MAX, f64::min)).collect();
        nn.sort_by(f64::total_cmp);
        let cv = {
            let mean = nn.iter().sum::<f64>() / nn.len() as f64;
            (nn.iter().map(|d| (d - mean).powi(2)).sum::<f64>() / nn.len() as f64).sqrt() / mean
        };
        assert!(cv > 0.6, "nearest-neighbour coefficient of variation {cv} over {} clouds", nn.len());
    }

    fn orbit_eye(up: DVec3) -> Eye {
        let mut e = eye_at(up, 11_000_000.0, DVec3::X);
        e.forward = -up;
        e.right = local_north(up);
        e.up = e.right.cross(e.forward);
        e
    }

    #[test]
    fn orbit_sees_the_orbital_tier_only_without_a_far_field() {
        let up = DVec3::new(0.1, 0.2, 0.97).normalize();
        let mut p = Population::new(5, 0.0, wind(), 20_000);
        p.far_field = false;
        p.set_wind_reference(up);
        let clouds = p.update(&orbit_eye(up), 0.0, &flat);
        assert!(clouds.len() > 100, "{} clouds from orbit", clouds.len());
        assert_eq!(p.stats.per_tier[..ORBITAL].iter().sum::<usize>(), 0, "{:?}", p.stats.per_tier);
    }

    /// With a far field, orbit draws no cloud objects at all: the field
    /// carries every tier.
    #[test]
    fn orbit_draws_no_instances_with_a_far_field() {
        let up = DVec3::new(0.1, 0.2, 0.97).normalize();
        let mut p = Population::new(5, 0.0, wind(), 20_000);
        p.set_wind_reference(up);
        let clouds = p.update(&orbit_eye(up), 0.0, &flat);
        assert!(clouds.is_empty(), "{} instances, {:?}", clouds.len(), p.stats.per_tier);
    }

    /// Occupancy follows one spatially coherent field: a cell next to an
    /// occupied cell is far more likely to be occupied than an average
    /// cell, and large tiers sit inside the fields of small ones.
    #[test]
    fn occupancy_forms_coherent_fields_and_clear_regions() {
        let mut p = Population::new(3, 0.0, wind(), 10_000);
        p.set_wind_reference(DVec3::new(0.2, 0.3, 0.93).normalize());
        let shared = Arc::clone(p.shared().unwrap());
        let tier = &TIERS[1];
        let occupied = |i: i32, j: i32| shared.make_cell(CellKey { tier: 1, face: 4, i, j }, tier, 0).cluster.is_some();
        let n = 260usize;
        let grid: Vec<Vec<bool>> = (0..n as i32).map(|j| (0..n as i32).map(|i| occupied(i + 300, j + 300)).collect()).collect();
        let total = grid.iter().flatten().filter(|o| **o).count() as f64 / (n * n) as f64;
        let (mut pairs, mut both) = (0.0, 0.0);
        for j in 0..n {
            for i in 0..n - 1 {
                if grid[j][i] {
                    pairs += 1.0;
                    both += f64::from(u8::from(grid[j][i + 1]));
                }
            }
        }
        let conditional = both / pairs;
        assert!((0.15..0.7).contains(&total), "occupied fraction {total}");
        assert!(conditional > total + 0.15, "P(occupied | neighbour) {conditional} vs P(occupied) {total}");
        // Clear regions: whole blocks of 6 x 6 cells (42 km) without a cloud.
        let mut clear = 0;
        for bj in 0..n / 6 {
            for bi in 0..n / 6 {
                clear += usize::from((0..6).all(|y| (0..6).all(|x| !grid[bj * 6 + y][bi * 6 + x])));
            }
        }
        let blocks = (n / 6) * (n / 6);
        assert!(clear * 10 > blocks, "{clear} of {blocks} blocks clear");
    }

    /// The shared field is elongated downwind: it decorrelates more
    /// slowly along the wind than across it.
    #[test]
    fn cloud_fields_are_elongated_downwind() {
        let mut p = Population::new(7, 0.0, wind(), 10_000);
        p.set_wind_reference(DVec3::new(-0.3, 0.2, 0.93).normalize());
        let w = p.shared().unwrap().weather;
        let mut r = Rng::new(5);
        let (mut along, mut across) = (0.0, 0.0);
        let step = 12_000.0 / RADIUS;
        for _ in 0..3_000 {
            let d = DVec3::new(r.normal(), r.normal(), r.normal()).normalize();
            let f = |x: DVec3| {
                let x = x.normalize();
                w.cloudiness(x, &w.sample(x))
            };
            let down = w.downwind(d);
            let side = d.cross(down);
            let f0 = f(d);
            along += (f(d + down * step) - f0).powi(2);
            across += (f(d + side * step) - f0).powi(2);
        }
        assert!(across > 1.6 * along, "variogram across {across} along {along}");
    }

    /// Velocities: neighbouring clouds in a layer move almost identically,
    /// the whole cluster rigidly; the regional flow still varies across
    /// hundreds of kilometres and between layers.
    #[test]
    fn wind_is_coherent_locally_and_varies_regionally() {
        let mut p = Population::new(11, 0.2, wind(), 10_000);
        let up = DVec3::new(0.25, 0.15, 0.95).normalize();
        p.set_wind_reference(up);
        let shared = Arc::clone(p.shared().unwrap());
        let tier = &TIERS[2];
        let n = cells_per_side(tier);
        let (t0, dt) = (5_000.0, 10.0);
        let mut samples = Vec::new();
        for j in n / 2 - 30..n / 2 + 30 {
            for i in n / 2 - 30..n / 2 + 30 {
                let key = CellKey { tier: 2, face: 4, i, j };
                let cell = shared.make_cell(key, tier, 0);
                let Some(cluster) = cell.cluster else { continue };
                let mut a = Vec::new();
                let mut b = Vec::new();
                shared.cell_clouds(&key, tier, &cell, cluster, t0, &mut a);
                shared.cell_clouds(&key, tier, &cell, cluster, t0 + dt, &mut b);
                let r = RADIUS + LAYER_ALTITUDE[tier.layer];
                let velocities: Vec<(DVec3, DVec3)> = a
                    .iter()
                    .filter_map(|x| b.iter().find(|y| y.key == x.key).map(|y| (x.dir, (y.dir - x.dir) * r / dt)))
                    .collect();
                // Rigid clusters: every member and veil has one velocity.
                for w in velocities.windows(2) {
                    assert!((w[0].1 - w[1].1).length() < 0.02, "cluster members move apart: {:?}", w);
                }
                samples.extend(velocities.first().copied());
            }
        }
        assert!(samples.len() > 100, "{} clusters", samples.len());
        let (mut local, mut regional) = (0.0f64, 0.0f64);
        for a in &samples {
            for b in &samples {
                let d = a.0.distance(b.0) * RADIUS;
                let dv = (a.1 - b.1).length();
                if d < 40_000.0 {
                    local = local.max(dv);
                }
                regional = regional.max(dv);
            }
        }
        println!("regional flow: neighbours within 40 km {local:.3} m/s, anywhere {regional:.3} m/s");
        // The rigid layer motion is zero in the wind frame: these are the
        // regional departures only.
        assert!(local < 0.5, "neighbours within 40 km differ by {local} m/s");
        assert!(regional > 0.6 && regional < 2.0 * FLOW_BOUND * TAU / FLOW_PERIOD, "regional variation {regional} m/s");
    }

    /// Several structures coexist at their own altitudes: low cumuliform
    /// fields with veils between masses, mid-level veils and high cirrus
    /// streaks.
    #[test]
    fn morphologies_coexist_in_their_layers() {
        let up = DVec3::new(0.55, 0.2, 0.81).normalize();
        let forward = (DVec3::Y - up * up.y).normalize();
        let mut p = Population::new(2, 0.25, wind(), 40_000);
        // Exercise the archetypes and their altitudes before the far
        // field merges their distant instances into a shared channel.
        p.far_field = false;
        p.set_wind_reference(up);
        let e = eye_at(up, 12_000.0, forward * 0.85 - up * 0.15);
        let mut kinds = HashMap::<CloudArchetype, Vec<f64>>::new();
        let mut bridges = 0;
        for t in [0.0, 4_000.0, 9_000.0] {
            let clouds = p.update(&e, t, &flat);
            bridges += p.stats.bridges;
            let protos = p.prototypes();
            for c in &clouds {
                let a = VARIANTS.iter().scan(0u32, |first, (a, n)| {
                    let r = (*first, *a, *n);
                    *first += n;
                    Some(r)
                });
                let archetype = a.into_iter().find(|(first, _, n)| (*first..first + n).contains(&c.prototype)).unwrap().1;
                let bottom = DVec3::from_array(c.placement.anchor).length() - RADIUS + f64::from(protos[c.prototype as usize].bounds().min.y * c.scale);
                kinds.entry(archetype).or_default().push(bottom);
            }
        }
        let median = |a: CloudArchetype| {
            let mut v = kinds.get(&a).cloned().unwrap_or_default();
            assert!(v.len() >= 3, "{} {}: {:?}", a.name(), v.len(), kinds.keys().collect::<Vec<_>>());
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        };
        let (cumulus, veil, cirrus) = (median(Cumulus), median(Veil), median(Cirrus));
        assert!(cumulus < 2_500.0 && veil > 3_500.0 && cirrus > 9_000.0, "bases: cumulus {cumulus}, veil {veil}, cirrus {cirrus}");
        assert!(median(Band) < 3_500.0);
        assert!(bridges > 0, "no veils between neighbouring masses");
    }

    #[test]
    fn flat_cumulus_follows_elevated_terrain_and_clears_footprint_peaks() {
        let up = DVec3::Z;
        let mut p = Population::new(4, 0.3, wind(), 4_000);
        p.set_wind_reference(up);
        let eye = eye_at(up, 2_500.0, DVec3::Y);
        let clouds = p.update(&eye, 100.0, &|_, _| (2_200.0, 2_200.0));
        let [lo, hi] = p.stats.flat_cumulus_agl.unwrap();
        assert!(lo >= 999.99 && hi <= 2_000.01, "{lo}–{hi} m AGL");
        assert!(clouds.iter().all(|c| DVec3::from_array(c.placement.anchor).length() > RADIUS + 2_200.0));

        p.invalidate_terrain();
        // A peak under the drifting footprint can exceed centre elevation
        // and must still raise the lowest scaled support above the ground.
        let mountain = p.update(&eye, 100.0, &|_, angle| {
            assert!(angle > 0.0);
            (2_200.0, 4_900.0)
        });
        assert!(!mountain.is_empty());
        assert!(p.stats.min_ground_clearance.unwrap() >= TERRAIN_CLEARANCE - 1e-6);
    }

    #[test]
    fn tangent_box_clearance_uses_curved_radial_distance() {
        let bounds = Aabb {
            min: igor_renderer::glam::Vec3::new(2_000.0, -180.0, -2_000.0),
            max: igor_renderer::glam::Vec3::new(8_000.0, 600.0, 3_000.0),
        };
        let (anchor, base) = anchor_for_base(bounds, 12.0, 440.0);
        let p = DVec3::new(24_000.0, anchor - 2_160.0, 0.0);
        assert!((base - 440.0).abs() < 1e-6);
        assert!(p.normalize().dot(DVec3::Y).acos() <= footprint_angle(bounds, 12.0));
        assert!((p.length() - RADIUS - base).abs() < 1e-6);
    }
}

#[cfg(test)]
mod report {
    use super::*;

    /// `cargo test -p world-terrain --release population_report -- --ignored --nocapture`
    #[test]
    #[ignore = "prints counts for calibration"]
    fn population_report() {
        let wind = WindConfig { speed: 9.0, heading: 65.0, shear_per_km: 0.18, veer_per_km: 9.0 };
        let up = DVec3::new(0.3, 0.2, 0.93).normalize();
        let north = local_north(up);
        for (name, altitude, tilt) in [("ground", 2.0, 0.1), ("altitude", 34_000.0, -0.5), ("high", 300_000.0, -0.8), ("orbit", 11_000_000.0, -1.0)] {
            let forward: DVec3 = if tilt <= -1.0 { -up } else { (north * (1.0f64 - tilt * tilt).sqrt() + up * tilt).normalize() };
            let right = forward.cross(if tilt <= -1.0 { north } else { up }).normalize();
            let e = Eye { position: up * (world_core::planet::RADIUS + altitude), right, up: right.cross(forward), forward, tan: [1.0, 0.5625], focal: 512.0 };
            let mut p = Population::new(1, 0.0, wind, 100_000);
            let _ = p.update(&e, 0.0, &|_, _| (0.0, 0.0));
            let clouds = p.update(&e, 0.5, &|_, _| (0.0, 0.0));
            println!("{name:9} {:5} clouds tiers {:?} visited {} occupied {} cpu {:.2} ms (cold cache {} cells)", clouds.len(), p.stats.per_tier, p.stats.cells_visited, p.stats.cells_occupied, p.stats.cpu_ms, p.stats.cells_cached);
        }
        let w = Weather::new(1, 0.0);
        let c = w.sample(up);
        println!("climate at reference: {c:?}");
    }
}
