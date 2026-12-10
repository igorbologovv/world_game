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
const VARIANTS: [(CloudArchetype, u32); 7] = [
    (CloudArchetype::Fragment, 5),
    (CloudArchetype::Cumulus, 6),
    (CloudArchetype::Remnant, 4),
    (CloudArchetype::Mass, 4),
    (CloudArchetype::Towering, 3),
    (CloudArchetype::Cluster, 3),
    (CloudArchetype::Sheet, 3),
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
}

impl Weather {
    pub(crate) fn new(seed: u64, coverage_bias: f64) -> Self {
        Self { seed, coverage_bias }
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
        let meso = fbm(dir * 21.0, 3, s ^ 0x33);
        let local = fbm(dir * 85.0, 2, s ^ 0x44);
        let c = 0.36 + belt + 0.9 * synoptic + 0.55 * meso + 0.3 * local + self.coverage_bias;
        let coverage = smoothstep(0.18, 0.95, c);
        let convective = smoothstep(-0.05, 0.45, fbm(dir * 9.0, 3, s ^ 0x55) + 0.45 * tropical - 0.25 * subtropic);
        let decay = smoothstep(0.0, 0.5, fbm(dir * 13.0, 3, s ^ 0x66) + 0.35 * (0.5 - coverage));
        let base_agl = 1350.0 + 450.0 * fbm(dir * 7.0, 2, s ^ 0x77) + 300.0 * (1.0 - coverage) - 150.0 * convective;
        // Sharp-edged clusters and gaps of 20 to 80 km; dense regions are
        // mostly organized, sparse ones mostly open.
        let organization = smoothstep(-0.22, 0.22, fbm(dir * 140.0, 3, s ^ 0x88) + 0.5 * (coverage - 0.35));
        Climate { coverage, convective, decay, base_agl, organization }
    }
}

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

/// Mean altitude of each wind layer in metres.
const LAYER_ALTITUDE: [f64; 4] = [1_500.0, 2_200.0, 3_000.0, 3_600.0];

fn local_north(up: DVec3) -> DVec3 {
    let pole = if up.y.abs() > 0.999 { DVec3::Z } else { DVec3::Y };
    (pole - up * pole.dot(up)).normalize()
}

impl WindConfig {
    fn layers(&self, reference: DVec3) -> [Layer; 4] {
        let up = reference.normalize();
        let north = local_north(up);
        let east = north.cross(up);
        LAYER_ALTITUDE.map(|h| {
            let km = (h - LAYER_ALTITUDE[0]) / 1000.0;
            let heading = (self.heading + self.veer_per_km * km).to_radians();
            let speed = self.speed * (1.0 + self.shear_per_km * km);
            let toward = north * heading.cos() + east * heading.sin();
            Layer { axis: up.cross(toward).normalize(), omega: speed / (world_core::planet::RADIUS + h) }
        })
    }
}

// ----------------------------------------------------------------- tiers

/// One size tier of the population.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Tier {
    pub name: &'static str,
    /// Cell size along the surface in metres.
    cell: f64,
    /// Largest eye distance at which the tier's clouds are drawn.
    range: f64,
    /// Wind layer.
    layer: usize,
    /// Members per occupied cell.
    members: [u32; 2],
    /// Standard deviation of member offsets in cells.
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
}

use CloudArchetype::*;

pub(crate) const TIERS: [Tier; 6] = [
    Tier {
        name: "scraps",
        cell: 3_000.0,
        range: 42_000.0,
        layer: 0,
        members: [1, 6],
        spread: 0.3,
        mix: &[(Fragment, 0.7), (Remnant, 0.3)],
        scale: [0.7, 1.4],
        life: [6.0, 14.0],
        eye_altitude: None,
        top: 600.0,
    },
    Tier {
        name: "cumulus",
        cell: 7_000.0,
        range: 115_000.0,
        layer: 0,
        members: [1, 5],
        spread: 0.24,
        mix: &[(Cumulus, 0.72), (Fragment, 0.1), (Remnant, 0.18)],
        scale: [0.75, 1.35],
        life: [15.0, 35.0],
        eye_altitude: None,
        top: 1_800.0,
    },
    Tier {
        name: "masses",
        cell: 16_000.0,
        range: 270_000.0,
        layer: 1,
        members: [1, 3],
        spread: 0.22,
        mix: &[(Mass, 0.5), (Cumulus, 0.15), (Towering, 0.22), (Remnant, 0.13)],
        scale: [0.8, 1.3],
        life: [25.0, 60.0],
        eye_altitude: None,
        top: 6_500.0,
    },
    Tier {
        name: "clusters",
        cell: 40_000.0,
        range: 720_000.0,
        layer: 2,
        members: [1, 2],
        spread: 0.2,
        mix: &[(Cluster, 0.62), (Towering, 0.18), (Mass, 0.2)],
        scale: [0.8, 1.3],
        life: [40.0, 90.0],
        eye_altitude: None,
        top: 6_500.0,
    },
    Tier {
        name: "belts",
        cell: 90_000.0,
        range: 2_500_000.0,
        layer: 3,
        members: [1, 5],
        spread: 0.22,
        mix: &[(Sheet, 0.65), (Cluster, 0.35)],
        scale: [0.9, 1.5],
        life: [90.0, 180.0],
        eye_altitude: None,
        top: 6_000.0,
    },
    Tier {
        name: "orbital",
        cell: 220_000.0,
        range: 30_000_000.0,
        layer: 3,
        members: [2, 7],
        spread: 0.2,
        mix: &[(Sheet, 0.6), (Cluster, 0.4)],
        // Synoptic cloud masses of 40 to 100 km: a few pixels from orbit,
        // where ordinary clouds are far below one pixel.
        scale: [9.0, 15.0],
        life: [120.0, 240.0],
        eye_altitude: Some([110_000.0, 320_000.0]),
        top: 60_000.0,
    },
];

impl Tier {
    /// Probability that a cell of this tier holds a cluster.
    fn occupancy(&self, index: usize, c: &Climate) -> f64 {
        // Small clouds follow the mesoscale organization closely (fields
        // and gaps); scraps also linger in the gaps as decaying remnants.
        let organized = c.organization;
        match index {
            0 => (0.1 + 0.6 * smoothstep(0.08, 0.65, c.coverage)) * (0.35 + 0.65 * c.decay) * (0.3 + 0.7 * organized),
            1 => 0.95 * smoothstep(0.12, 0.55, c.coverage) * (0.08 + 0.92 * organized),
            2 => 0.85 * smoothstep(0.3, 0.8, c.coverage) * (0.15 + 0.85 * organized),
            3 => 0.75 * smoothstep(0.45, 0.9, c.coverage) * (0.3 + 0.7 * organized),
            4 => 0.75 * smoothstep(0.5, 0.92, c.coverage),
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
        }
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
}

/// Generation-independent content of a cell, cached.
#[derive(Clone, Copy, Debug)]
struct Cell {
    /// Cluster centre in face coordinates, or `None` for an empty cell.
    cluster: Option<DVec2>,
    members: u32,
    climate: Climate,
    last_used: u64,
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
    layers: Option<[Layer; 4]>,
    prototypes: Arc<Vec<Arc<CloudField>>>,
    first_variant: HashMap<CloudArchetype, (u32, u32)>,
    cells: HashMap<CellKey, Cell>,
    terrain: HashMap<u64, (f64, f64)>,
    frame: u64,
    /// Upper bound on instances handed to the renderer.
    pub budget: usize,
    pub stats: PopulationStats,
}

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
        let prototypes = std::thread::scope(|scope| {
            let jobs: Vec<_> = prototypes.chunks(prototypes.len().div_ceil(threads).max(1))
                .map(|chunk| scope.spawn(move || chunk.iter().map(|p| Arc::new(CloudField::new(*p))).collect::<Vec<_>>()))
                .collect();
            Arc::new(jobs.into_iter().flat_map(|job| job.join().expect("cloud prototype generation")).collect())
        });
        Self {
            seed,
            weather: Weather::new(seed, coverage_bias),
            wind,
            layers: None,
            prototypes,
            first_variant,
            cells: HashMap::new(),
            terrain: HashMap::new(),
            frame: 0,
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

    /// Fix the wind frames. The heading is measured at `reference`
    /// (otherwise at the first eye position).
    #[cfg(test)]
    pub(crate) fn set_wind_reference(&mut self, reference: DVec3) {
        self.layers = Some(self.wind.layers(reference));
    }

    /// Regional climate at a world point at time `t` (for diagnostics).
    #[allow(dead_code)]
    pub(crate) fn climate(&self, world: DVec3, t: f64) -> Climate {
        let q = self.layers.map_or(DQuat::IDENTITY, |l| l[0].rotation(t));
        self.weather.sample((q.inverse() * world).normalize())
    }

    fn cell(&mut self, key: CellKey, tier: &Tier) -> Cell {
        let frame = self.frame;
        let weather = self.weather;
        let seed = self.seed;
        let cell = self.cells.entry(key).or_insert_with(|| {
            let n = cells_per_side(tier);
            let size = 2.0 / f64::from(n);
            let mut r = Rng::new(hash(&[seed, key.id(), 0xce11]));
            let center = DVec2::new(-1.0 + (f64::from(key.i) + 0.5) * size, -1.0 + (f64::from(key.j) + 0.5) * size);
            let jitter = DVec2::new(r.range(-0.38, 0.38), r.range(-0.38, 0.38)) * size;
            let cluster = center + jitter;
            let climate = weather.sample(face_direction(usize::from(key.face), cluster));
            let occupied = r.unit() < tier.occupancy(usize::from(key.tier), &climate);
            let [lo, hi] = tier.members;
            let fill = (0.35 + 0.65 * climate.coverage) * r.unit().powf(0.7);
            let members = lo + ((f64::from(hi - lo) + 0.99) * fill) as u32;
            Cell { cluster: occupied.then_some(cluster), members: members.min(hi), climate, last_used: frame }
        });
        cell.last_used = frame;
        *cell
    }

    /// Instances for the current view at time `t` seconds.
    pub(crate) fn update(&mut self, eye: &Eye, t: f64, terrain: &dyn Fn(DVec3, f64) -> (f64, f64)) -> Vec<CloudInstance> {
        let clock = std::time::Instant::now();
        self.frame += 1;
        let layers = *self.layers.get_or_insert_with(|| self.wind.layers(eye.position));
        let mut stats = PopulationStats::default();
        let radius = world_core::planet::RADIUS;
        let eye_r = eye.position.length();
        let eye_altitude = eye_r - radius;
        let reach = |r: f64| (r * r - radius * radius).max(0.0).sqrt();
        let mut out: Vec<PlacedCloud> = Vec::new();
        for (index, tier) in TIERS.iter().enumerate() {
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
            let range = tier.range.min(reach(eye_r) + reach(layer_r + top) + top);
            let cos_cap = (eye_r * eye_r + layer_r * layer_r - range * range) / (2.0 * eye_r * layer_r);
            if cos_cap >= 1.0 {
                continue;
            }
            let cap = cos_cap.clamp(-1.0, 1.0).acos();
            let n = cells_per_side(tier);
            let size = 2.0 / f64::from(n);
            let cell_angle = tier.cell / radius;
            // Margin for cluster spread and cloud size.
            let margin = tier.cell * (0.9 + 3.0 * tier.spread) + top;
            for face in 0..6 {
                let normal = FACES[face][0];
                // Face centre to cap centre exceeds the cap plus the face's
                // half-diagonal (54.7 degrees).
                if eye_dir.dot(normal).clamp(-1.0, 1.0).acos() > cap + 0.96 {
                    continue;
                }
                let (mut lo, mut hi) = (DVec2::splat(-1.0), DVec2::splat(1.0));
                if cap < 0.6 {
                    // UV box of the cap boundary on this face.
                    let a = local_north(eye_dir);
                    let b = a.cross(eye_dir);
                    let (mut bl, mut bh) = (DVec2::splat(f64::MAX), DVec2::splat(f64::MIN));
                    let mut all = true;
                    for k in 0..=24 {
                        let p = if k == 24 {
                            eye_dir
                        } else {
                            let phi = TAU * f64::from(k) / 24.0;
                            eye_dir * cap.cos() + (a * phi.cos() + b * phi.sin()) * cap.sin()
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
                        continue;
                    }
                    if all {
                        lo = (bl - size).max(lo);
                        hi = (bh + size).min(hi);
                    }
                }
                let i0 = (((lo.x + 1.0) / size).floor() as i32).clamp(0, n - 1);
                let i1 = (((hi.x + 1.0) / size).floor() as i32).clamp(0, n - 1);
                let j0 = (((lo.y + 1.0) / size).floor() as i32).clamp(0, n - 1);
                let j1 = (((hi.y + 1.0) / size).floor() as i32).clamp(0, n - 1);
                for j in j0..=j1 {
                    for i in i0..=i1 {
                        let center = DVec2::new(-1.0 + (f64::from(i) + 0.5) * size, -1.0 + (f64::from(j) + 0.5) * size);
                        let dir = face_direction(face, center);
                        if dir.dot(eye_dir).clamp(-1.0, 1.0).acos() > cap + 1.5 * cell_angle {
                            continue;
                        }
                        // Cell visibility: frustum and horizon of a bounding sphere.
                        let world = rotation * (dir * layer_r);
                        let rel = world - eye.position;
                        if !eye.sees(rel, margin) {
                            continue;
                        }
                        let top = layer_r + margin;
                        if rel.length() - margin > reach(eye_r) + reach(top) {
                            continue;
                        }
                        stats.cells_visited += 1;
                        let key = CellKey { tier: index as u8, face: face as u8, i, j };
                        let cell = self.cell(key, tier);
                        let Some(cluster) = cell.cluster else { continue };
                        stats.cells_occupied += 1;
                        for m in 0..cell.members {
                            if let Some(inst) = self.member(eye, &key, tier, &cell, cluster, size, m, t, rotation, &layer, tier_presence, terrain) {
                                stats.per_tier[index] += 1;
                                out.push(inst);
                            }
                        }
                    }
                }
            }
        }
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

    /// One cluster member at time `t`, with its projected size for budget
    /// ranking, or `None` when it is absent, out of range or out of view.
    #[allow(clippy::too_many_arguments)]
    fn member(
        &mut self,
        eye: &Eye,
        key: &CellKey,
        tier: &Tier,
        cell: &Cell,
        cluster: DVec2,
        size: f64,
        m: u32,
        t: f64,
        rotation: DQuat,
        layer: &Layer,
        tier_presence: f64,
        terrain: &dyn Fn(DVec3, f64) -> (f64, f64),
    ) -> Option<PlacedCloud> {
        let slot = hash(&[self.seed, key.id(), u64::from(m)]);
        let mut r = Rng::new(slot);
        // Life cycle: form, live, dissolve, and reform as a new cloud.
        let period = r.range(tier.life[0], tier.life[1]) * 60.0;
        let offset = r.unit();
        let age = t / period + offset;
        let generation = age.floor();
        let phase = age - generation;
        let life = smoothstep(0.0, 0.12, phase) * (1.0 - smoothstep(0.85, 1.0, phase));
        let mut r = Rng::new(hash(&[slot, generation as i64 as u64]));
        let c = &cell.climate;
        // Archetype from the tier mix, modulated by the regional regime.
        let total: f64 = tier.mix.iter().map(|&(a, w)| Tier::weight(a, w, c)).sum();
        let mut pick = r.unit() * total;
        let mut archetype = tier.mix[0].0;
        for &(a, w) in tier.mix {
            pick -= Tier::weight(a, w, c);
            if pick <= 0.0 {
                archetype = a;
                break;
            }
        }
        let (first, count) = self.first_variant[&archetype];
        let prototype = first + (r.unit() * f64::from(count)) as u32 % count;
        // Members scatter around the cluster centre; the first sits near it.
        let spread = tier.spread * size * if m == 0 { 0.4 } else { 1.0 };
        let uv = cluster + DVec2::new(r.normal(), r.normal()) * spread;
        let dir = face_direction(usize::from(key.face), uv);
        let world_dir = rotation * dir;
        let full_scale = (r.range(tier.scale[0].ln(), tier.scale[1].ln())).exp();
        let scale = f64::from((full_scale * (0.8 + 0.2 * life)) as f32);
        let bounds = self.prototypes[prototype as usize].bounds();
        let typical = f64::from(archetype.typical_radius()) * scale * 2.6;
        // Altitude: regional base, per-class offsets, terrain clearance.
        let class_offset = match archetype {
            Fragment => r.range(-100.0, 350.0),
            Remnant => r.range(150.0, 900.0),
            Cumulus => r.range(-80.0, 120.0),
            Mass | Towering => r.range(-60.0, 100.0),
            Cluster => r.range(300.0, 900.0),
            Sheet => r.range(900.0, 1_800.0),
        };
        let agl = c.base_agl + class_offset;
        let agl = if archetype == Cumulus { agl.clamp(1_000.0, 2_000.0) } else { agl };
        if life * tier_presence <= 0.003 {
            return None;
        }
        let radius = bounds.size().as_dvec3().length() * (0.5 * scale);
        let nominal = world_dir * (RADIUS + agl) - eye.position;
        if nominal.length() > tier.range + HIGH_GROUND_MARGIN + radius
            || !eye.sees(nominal, HIGH_GROUND_MARGIN + radius * 2.0) {
            return None;
        }
        // Local +Y up, local +X downwind (the archetypes' wind axis), with
        // a small per-cloud deviation.
        let downwind = layer.axis.cross(world_dir).normalize_or(local_north(world_dir));
        let yaw = r.normal() * 0.3;
        let x = DQuat::from_axis_angle(world_dir, yaw) * downwind;
        let basis = DMat3::from_cols(x, world_dir, x.cross(world_dir));
        let id = hash(&[slot, generation as i64 as u64, 0xc10d]) | 1;
        let (ground, ceiling) = *self.terrain.entry(id).or_insert_with(|| {
            // Bound the entire terrain under the drifting cloud. Caching
            // per life cycle avoids height jumps at terrain cache borders.
            let midpoint = layer.rotation((generation + 0.5 - offset) * period) * dir;
            let drift = (layer.omega * period * 0.5).abs();
            let (ground, ceiling) = terrain(midpoint, drift + footprint_angle(bounds, f64::from(full_scale as f32)));
            (ground.max(WATER_SURFACE_ELEVATION), ceiling.max(WATER_SURFACE_ELEVATION))
        });
        let base = (ground + agl).max(ceiling + TERRAIN_CLEARANCE);
        let (anchor_radius, radial_base) = anchor_for_base(bounds, scale, base);
        let anchor = world_dir * anchor_radius;
        let center = DVec3::from_array(bounds.center().as_dvec3().to_array());
        let rel = anchor + basis * (center * scale) - eye.position;
        if !eye.sees(rel, radius) {
            return None;
        }
        // Clouds only a few pixels across would draw as dots: fade them out
        // (the orbital tier stands in for them from far away).
        let projected = typical * eye.focal / rel.length().max(1.0);
        let dots = if tier.eye_altitude.is_some() { [0.6, 1.6] } else { [2.5, 7.0] };
        let distance_fade = 1.0 - smoothstep(0.72 * tier.range, tier.range, rel.length());
        let presence = life * tier_presence * distance_fade * smoothstep(dots[0], dots[1], projected);
        if presence <= 0.003 {
            return None;
        }
        let instance = CloudInstance {
            prototype,
            placement: CloudPlacement { anchor: anchor.to_array(), rotation: igor_renderer::glam::DQuat::from_array(DQuat::from_mat3(&basis).to_array()) },
            scale: scale as f32,
            presence: presence as f32,
            key: id,
        };
        Some(PlacedCloud {
            projected,
            instance,
            ground_clearance: radial_base - ceiling,
            flat_cumulus_agl: (archetype == Cumulus && ceiling - ground < 100.0).then_some(radial_base - ground),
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
                // Between 10 m/s and the fastest layer, and nothing jumps.
                assert!(d > 5.0 && d < 25.0, "moved {d} m in one second");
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

    #[test]
    fn orbit_sees_the_orbital_tier_only() {
        let up = DVec3::new(0.1, 0.2, 0.97).normalize();
        let mut p = Population::new(5, 0.0, wind(), 20_000);
        p.set_wind_reference(up);
        let mut e = eye_at(up, 11_000_000.0, DVec3::X);
        e.forward = -up;
        e.right = local_north(up);
        e.up = e.right.cross(e.forward);
        let clouds = p.update(&e, 0.0, &flat);
        assert!(clouds.len() > 100, "{} clouds from orbit", clouds.len());
        assert_eq!(p.stats.per_tier[..5].iter().sum::<usize>(), 0, "{:?}", p.stats.per_tier);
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
