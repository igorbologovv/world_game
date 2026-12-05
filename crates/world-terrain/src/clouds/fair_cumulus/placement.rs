//! Deterministic fair-weather cumulus population around the camera.
//!
//! Candidate clouds sit on four planet-fixed jittered lattices, one per size
//! octave, laid out on the gnomonic plane of the camera's cube face. Each
//! lattice cell holds at most one cloud per lifetime cycle. Its occupancy
//! probability realizes a power-law number density whose total sky cover
//! equals the Atmospheric Field's fair-weather cover. A cloud is born at its
//! cell, grows, drifts with the local wind and decays, so the population
//! changes by growth and decay rather than by popping.

use bevy::{
    math::{DVec2, DVec3},
    prelude::*,
    render::render_resource::ShaderType,
};
use world_core::planet::RADIUS;

use super::library::Library;
use crate::clouds::atmosphere::FairColumn;

/// Equivalent-diameter octaves of the four levels (m).
pub(in crate::clouds) const OCTAVES: [(f32, f32); LEVELS] = [
    (100.0, 200.0),
    (200.0, 400.0),
    (400.0, 800.0),
    (800.0, 1600.0),
];
pub(in crate::clouds) const LEVELS: usize = 4;
/// Candidate cell edge per level on the gnomonic plane (m).
const CELL: [f64; LEVELS] = [520.0, 735.0, 1_040.0, 1_470.0];
/// Instances of each level exist up to this distance (m). Farther clouds of
/// the level belong to the statistical horizon band.
pub(in crate::clouds) const REACH: [f32; LEVELS] = [8_000.0, 16_000.0, 28_000.0, 36_000.0];
/// Cloud lifetime per level (weather seconds).
const LIFETIME: [f64; LEVELS] = [900.0, 1_200.0, 1_800.0, 2_400.0];
/// Number density per unit diameter falls as D^-SLOPE.
const SLOPE: f64 = 2.0;
/// Width of the occupancy ramp. Clouds fade in as cover rises past them.
const SOFT: f64 = 0.1;
/// Bins per side of the camera-centered culling grid.
pub(in crate::clouds) const BINS: u32 = 64;
/// Half width of the culling grid (m).
pub(in crate::clouds) const BIN_EXTENT: f32 = 37_000.0;
/// Remnants that float above the condensation level are kept up to this height (m).
const MAX_BASE_OFFSET: f32 = 250.0;

/// Visibility through a lifetime: growth, mature phase, then decay.
pub(in crate::clouds) fn envelope(phase: f64) -> f64 {
    let smooth = |a: f64, b: f64, x: f64| {
        let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    smooth(0.0, 0.2, phase) * (1.0 - smooth(0.65, 1.0, phase))
}

/// Scale of a cloud relative to its mature size at a given envelope value.
/// Must match `cloud_fair_cumulus.wesl`.
fn growth(visibility: f64) -> f64 {
    0.55 + 0.45 * visibility
}

/// Lifetime mean of the projected-area factor visibility × growth².
fn mean_cover_factor() -> f64 {
    static FACTOR: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *FACTOR.get_or_init(integrate_cover_factor)
}

fn integrate_cover_factor() -> f64 {
    let n = 2_000;
    (0..n)
        .map(|i| {
            let g = envelope((i as f64 + 0.5) / n as f64);
            g * growth(g).powi(2)
        })
        .sum::<f64>()
        / n as f64
}

/// Number of clouds per m² of each level, for a target cover and largest
/// cloud diameter. Within the allowed sizes, n(D) ∝ D^-SLOPE, and clouds are
/// placed independently, so cover = 1 - exp(-Σ n·area).
pub(in crate::clouds) fn level_densities(cover: f32, largest: f32) -> [f64; LEVELS] {
    let cover = f64::from(cover.clamp(0.0, 0.95));
    if cover <= 0.0 {
        return [0.0; LEVELS];
    }
    let mut relative = [0.0; LEVELS];
    let mut area = [0.0; LEVELS];
    for (k, &(low, high)) in OCTAVES.iter().enumerate() {
        let (low, high) = (f64::from(low), f64::from(high).min(f64::from(largest)));
        if high <= low * 1.001 {
            continue;
        }
        let octaves = (high / low).log2();
        // Number per octave falls by 2^(1 - SLOPE) per level.
        relative[k] = octaves * 2f64.powf(-(k as f64) * (SLOPE - 1.0));
        // D is log-uniform within [low, high]: <D²> = (high² - low²) / (2 ln(high / low)).
        let mean_square = (high * high - low * low) / (2.0 * (high / low).ln());
        area[k] = std::f64::consts::FRAC_PI_4 * mean_square;
    }
    let total: f64 = relative.iter().zip(area).map(|(r, a)| r * a).sum();
    if total <= 0.0 {
        return [0.0; LEVELS];
    }
    let scale = -(1.0 - cover).ln() / (mean_cover_factor() * total);
    relative.map(|r| r * scale)
}

/// Fraction of the cover carried by each level, for the horizon band.
pub(in crate::clouds) fn level_shares(cover: f32, largest: f32) -> [f32; LEVELS] {
    let densities = level_densities(cover.max(0.1), largest);
    let mut area = [0.0; LEVELS];
    for (k, &(low, high)) in OCTAVES.iter().enumerate() {
        let high = f64::from(high).min(f64::from(largest));
        let low = f64::from(low);
        if high > low {
            area[k] = densities[k] * (high * high - low * low) / (2.0 * (high / low).ln());
        }
    }
    let total: f64 = area.iter().sum();
    area.map(|a| if total > 0.0 { (a / total) as f32 } else { 0.0 })
}

/// One cloud instance, as read by `cloud_fair_cumulus.wesl`.
#[derive(Clone, Copy, Debug, Default, PartialEq, ShaderType)]
pub(in crate::clouds) struct Instance {
    /// Base center relative to the population origin (m); w: mature scale.
    pub center: Vec4,
    /// Wind (m per weather second); w: age at generation (weather s).
    pub motion: Vec4,
    /// Shape index, lifetime (weather s), opacity, bounding sphere radius (m).
    pub meta: Vec4,
}

/// Instances within the culling grid of one camera position.
#[derive(Clone, Debug, Default)]
pub(in crate::clouds) struct Population {
    /// Point on the reference sphere below the camera.
    pub origin: DVec3,
    pub east: DVec3,
    pub north: DVec3,
    pub weather_seconds: f64,
    pub instances: Vec<Instance>,
    /// BINS² + 1 offsets into the index list that follows them.
    pub bins: Vec<u32>,
    /// Bounding sphere of each instance, as from `bounding_sphere`.
    pub spheres: Vec<Vec4>,
    /// Lowest base and highest top of all instances above the sphere (m).
    pub slab: (f32, f32),
    /// Fair-weather column above the camera.
    pub column: FairColumn,
    pub per_level: [u32; LEVELS],
}

/// Shape indices of each level's octave.
pub(in crate::clouds) fn octaves(library: &Library) -> [Vec<u32>; LEVELS] {
    std::array::from_fn(|k| library.octave(OCTAVES[k].0, OCTAVES[k].1))
}

fn hash(mut x: u64) -> u64 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    x ^ (x >> 33)
}

struct Random(u64);

impl Random {
    fn unit(&mut self) -> f64 {
        self.0 = hash(self.0.wrapping_add(0x9e37_79b9_7f4a_7c15));
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn cell_key(face: usize, level: usize, i: i64, j: i64) -> u64 {
    hash((i as u64).wrapping_mul(0x9e37_79b9) ^ (j as u64).wrapping_mul(0x85eb_ca6b) << 1)
        ^ hash((face * LEVELS + level) as u64 + 0x5151)
}

/// The gnomonic plane of a cube face, scaled to the reference radius.
#[derive(Clone, Copy)]
struct Face {
    index: usize,
    normal: DVec3,
    u: DVec3,
    v: DVec3,
}

impl Face {
    fn of(direction: DVec3) -> Self {
        let a = direction.abs();
        let (axis, index) = if a.x >= a.y && a.x >= a.z {
            (
                DVec3::X * direction.x.signum(),
                usize::from(direction.x < 0.0),
            )
        } else if a.y >= a.z {
            (
                DVec3::Y * direction.y.signum(),
                2 + usize::from(direction.y < 0.0),
            )
        } else {
            (
                DVec3::Z * direction.z.signum(),
                4 + usize::from(direction.z < 0.0),
            )
        };
        let u = if axis.x != 0.0 { DVec3::Z } else { DVec3::X };
        let v = axis.cross(u);
        Self {
            index,
            normal: axis,
            u,
            v,
        }
    }

    fn plane(&self, direction: DVec3) -> DVec2 {
        let q = direction * (RADIUS / direction.dot(self.normal));
        DVec2::new(q.dot(self.u), q.dot(self.v))
    }

    fn direction(&self, plane: DVec2) -> DVec3 {
        (self.normal * RADIUS + self.u * plane.x + self.v * plane.y).normalize()
    }

    /// Sphere area per plane area: cos³ of the angle from the face center.
    fn area_factor(&self, plane: DVec2) -> f64 {
        (RADIUS / (RADIUS * RADIUS + plane.length_squared()).sqrt()).powi(3)
    }
}

/// Bilinear samples of the fair-weather field on a coarse plane grid.
/// The Atmospheric Field varies over its ~100 km regions, so 8 km nodes
/// resolve it and keep CPU cost independent of the candidate count.
struct FieldGrid {
    origin: DVec2,
    spacing: f64,
    side: usize,
    nodes: Vec<FairColumn>,
}

impl FieldGrid {
    fn new(face: Face, center: DVec2, half: f64, field: &dyn Fn(Vec3) -> FairColumn) -> Self {
        let spacing = 8_000.0;
        let side = (2.0 * half / spacing).ceil() as usize + 2;
        let origin = center - DVec2::splat(spacing * (side - 1) as f64 * 0.5);
        let nodes = (0..side * side)
            .map(|n| {
                let p = origin + DVec2::new((n % side) as f64, (n / side) as f64) * spacing;
                field(face.direction(p).as_vec3())
            })
            .collect();
        Self {
            origin,
            spacing,
            side,
            nodes,
        }
    }

    fn sample(&self, plane: DVec2) -> FairColumn {
        let g = ((plane - self.origin) / self.spacing)
            .clamp(DVec2::ZERO, DVec2::splat((self.side - 1) as f64 - 1e-9));
        let (i, j) = (g.x as usize, g.y as usize);
        let f = (g - DVec2::new(i as f64, j as f64)).as_vec2();
        let at = |x: usize, y: usize| self.nodes[(y * self.side + x).min(self.nodes.len() - 1)];
        let i1 = (i + 1).min(self.side - 1);
        let j1 = (j + 1).min(self.side - 1);
        at(i, j)
            .lerp(at(i1, j), f.x)
            .lerp(at(i, j1).lerp(at(i1, j1), f.x), f.y)
    }
}

/// Generates the population around `camera` (planet-centered, m) at a weather time.
pub(in crate::clouds) fn populate(
    camera: DVec3,
    weather_seconds: f64,
    library: &Library,
    octaves: &[Vec<u32>; LEVELS],
    field: &dyn Fn(Vec3) -> FairColumn,
) -> Population {
    let up = camera.normalize();
    let face = Face::of(up);
    let center = face.plane(up);
    let east = face.u.reject_from_normalized(up).normalize();
    let north = up.cross(east);
    let origin = up * RADIUS;
    let column_here = field(up.as_vec3());
    // Clouds born upwind drift into view during their lifetime.
    let wind_speed = f64::from(column_here.wind.length()) * 1.1;
    let margin = wind_speed * LIFETIME[LEVELS - 1];
    let cos_center = face.area_factor(center).cbrt();
    let grid = FieldGrid::new(
        face,
        center,
        (f64::from(REACH[LEVELS - 1]) + margin) / (cos_center * cos_center) + 10_000.0,
        field,
    );

    let mut instances = Vec::new();
    let mut per_level = [0; LEVELS];
    for level in 0..LEVELS {
        if octaves[level].is_empty() {
            continue;
        }
        let cell = CELL[level];
        let lifetime = LIFETIME[level];
        let reach = f64::from(REACH[level]);
        let plane_reach = (reach + wind_speed * lifetime) / (cos_center * cos_center) + cell;
        let lo = ((center - DVec2::splat(plane_reach)) / cell).floor();
        let hi = ((center + DVec2::splat(plane_reach)) / cell).ceil();
        for j in lo.y as i64..hi.y as i64 {
            for i in lo.x as i64..hi.x as i64 {
                let key = cell_key(face.index, level, i, j);
                let offset = (key >> 11) as f64 / (1u64 << 53) as f64;
                let cycle_position = weather_seconds / lifetime + offset;
                let cycle = cycle_position.floor();
                let phase = cycle_position - cycle;
                let mut random =
                    Random(hash(key ^ (cycle as i64 as u64).wrapping_mul(0x2545_f491)));
                let occupancy = random.unit();
                let jitter = DVec2::new(random.unit(), random.unit());
                let size = random.unit();
                let pick = random.unit();

                let birth_plane = (DVec2::new(i as f64, j as f64) + jitter) * cell;
                let birth = grid.sample(birth_plane);
                let density = level_densities(birth.cover, birth.largest)[level];
                if density <= 0.0 {
                    continue;
                }
                let probability =
                    density * cell * cell * face.area_factor(birth_plane) + 0.5 * SOFT;
                let weight = ((probability - occupancy) / SOFT).clamp(0.0, 1.0);
                if weight <= 0.0 {
                    continue;
                }
                let age = phase * lifetime;
                let born = face.direction(birth_plane);
                let wind = birth.wind.as_dvec3().reject_from_normalized(born);
                let now = (born * RADIUS + wind * age).normalize();
                let distance = (now - up).length() * RADIUS;
                let fade = 1.0 - smoothstep(0.8 * reach, reach, distance);
                if fade <= 0.0 {
                    continue;
                }
                let local = grid.sample(face.plane(now));
                let (low, high) = OCTAVES[level];
                let largest = f64::from(local.largest.max(low));
                let diameter = (f64::from(low) * 2f64.powf(size)).min(largest.min(f64::from(high)));
                let list = &octaves[level];
                let shape_index = list[((pick * list.len() as f64) as usize).min(list.len() - 1)];
                let shape = library.shapes[shape_index as usize];
                let scale = (diameter / f64::from(shape.diameter)).clamp(0.5, 2.0);
                let altitude = f64::from(local.base + shape.base.min(MAX_BASE_OFFSET));
                let position = now * (RADIUS + altitude);
                instances.push(Instance {
                    center: (position - origin).as_vec3().extend(scale as f32),
                    motion: wind.as_vec3().extend(age as f32),
                    meta: Vec4::new(
                        shape_index as f32,
                        lifetime as f32,
                        (weight * fade) as f32,
                        bounding_radius(&shape, library.voxel, scale as f32),
                    ),
                });
                per_level[level] += 1;
            }
        }
    }
    let mut population = Population {
        origin,
        east,
        north,
        weather_seconds,
        instances,
        bins: Vec::new(),
        spheres: Vec::new(),
        slab: (column_here.base, column_here.base + column_here.largest),
        column: column_here,
        per_level,
    };
    bin(&mut population, library);
    population
}

fn smoothstep(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Radius (m) of a sphere around the mature box, centered half the box
/// height above its lowest texel plane. A growing cloud scales about its base
/// center, which lies inside the box, so the sphere also bounds it.
fn bounding_radius(shape: &super::library::Shape, voxel: f32, scale: f32) -> f32 {
    0.5 * shape.size.as_vec3().length() * voxel * scale + 20.0
}

/// Wind drift (m) allowed between two regenerations before a cloud may leave
/// its bounding sphere and bins.
pub(in crate::clouds) const DRIFT_MARGIN: f32 = 60.0;

/// Bounding sphere of an instance relative to the population origin: center
/// half a mature box above the lowest texel plane, radius with drift margin.
fn bounding_sphere(population: &Population, instance: &Instance, library: &Library) -> Vec4 {
    let shape = library.shapes[instance.meta.x as usize];
    let c = instance.center.truncate();
    let up = (population.origin + c.as_dvec3()).normalize().as_vec3();
    let rise = (0.5 * shape.size.z as f32 - 1.0) * library.voxel * instance.center.w;
    (c + up * rise).extend(instance.meta.w + DRIFT_MARGIN)
}

/// Sorts instance indices into the camera-tangent bins they overlap and
/// records the vertical slab that contains all of them.
fn bin(population: &mut Population, library: &Library) {
    let side = BINS as usize;
    let size = 2.0 * BIN_EXTENT / BINS as f32;
    let east = population.east.as_vec3();
    let north = population.north.as_vec3();
    let mut lists = vec![Vec::new(); side * side];
    let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
    let mut spheres = Vec::with_capacity(population.instances.len());
    let origin_radius = RADIUS as f32;
    for (index, instance) in population.instances.iter().enumerate() {
        let c = instance.center.truncate();
        let shape = library.shapes[instance.meta.x as usize];
        let base = (population.origin + c.as_dvec3()).length() as f32 - origin_radius;
        low = low.min(base);
        high = high.max(base + shape.size.z as f32 * library.voxel * instance.center.w);
        let sphere = bounding_sphere(population, instance, library);
        spheres.push(sphere);
        let h = Vec2::new(sphere.truncate().dot(east), sphere.truncate().dot(north));
        let r = sphere.w;
        let a = ((h - r + BIN_EXTENT) / size).floor().max(Vec2::ZERO);
        let b = ((h + r + BIN_EXTENT) / size)
            .floor()
            .min(Vec2::splat((side - 1) as f32));
        if b.x < a.x || b.y < a.y {
            continue;
        }
        for y in a.y as usize..=b.y as usize {
            for x in a.x as usize..=b.x as usize {
                lists[y * side + x].push(index as u32);
            }
        }
    }
    let mut bins = Vec::with_capacity(side * side + 1 + population.instances.len() * 2);
    let mut offset = (side * side + 1) as u32;
    for list in &lists {
        bins.push(offset);
        offset += list.len() as u32;
    }
    bins.push(offset);
    for list in lists {
        bins.extend(list);
    }
    population.bins = bins;
    population.spheres = spheres;
    if low.is_finite() {
        population.slab = (low - 50.0, high + 50.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clouds::fair_cumulus::library::Library;

    fn library() -> Library {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/clouds/les_cumulus_library.bin"
        );
        Library::parse(&std::fs::read(path).unwrap()).unwrap()
    }

    fn fair(cover: f32) -> FairColumn {
        FairColumn {
            base: 650.0,
            cover,
            largest: 1_600.0,
            wind: Vec3::ZERO,
            liquid: 0.2,
            overcast: false,
        }
    }

    #[test]
    fn densities_follow_the_power_law_and_reach_the_cover() {
        let n = level_densities(0.2, 1_600.0);
        for k in 1..LEVELS {
            assert!((n[k] / n[k - 1] - 0.5).abs() < 1e-9, "{n:?}");
        }
        assert_eq!(level_densities(0.0, 1_600.0), [0.0; LEVELS]);
        // Small largest clouds remove whole levels but keep the cover.
        let small = level_densities(0.2, 380.0);
        assert_eq!(small[2], 0.0);
        assert_eq!(small[3], 0.0);
        assert!(small[0] > n[0]);
        let shares = level_shares(0.2, 1_600.0);
        assert!((shares.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        assert!(
            shares[3] > shares[0],
            "large clouds dominate the cover: {shares:?}"
        );
    }

    #[test]
    fn population_is_deterministic_and_matches_the_cover() {
        let library = library();
        let octaves = octaves(&library);
        let camera = DVec3::new(0.3, 0.8, -0.5).normalize() * (RADIUS + 10.0);
        let field = |_: Vec3| fair(0.2);
        let a = populate(camera, 500.0, &library, &octaves, &field);
        let b = populate(camera, 500.0, &library, &octaves, &field);
        assert_eq!(a.instances, b.instances);
        assert_eq!(a.bins, b.bins);
        // Many small and few large clouds: number per area halves per octave.
        let density: Vec<f64> = (0..LEVELS)
            .map(|k| f64::from(a.per_level[k]) / f64::from(REACH[k]).powi(2))
            .collect();
        for k in 1..LEVELS {
            let ratio = density[k] / density[k - 1];
            assert!(
                (0.35..0.7).contains(&ratio),
                "{:?} {density:?}",
                a.per_level
            );
        }

        // Monte Carlo estimate of the projected cover within 10 km, using
        // circles of each instance's equivalent diameter at its current size.
        let east = a.east;
        let north = a.north;
        let mut random = Random(11);
        let (mut covered, samples) = (0, 20_000);
        let discs: Vec<(DVec2, f64)> = a
            .instances
            .iter()
            .map(|i| {
                let shape = library.shapes[i.meta.x as usize];
                let g = envelope(f64::from(i.motion.w / i.meta.y));
                let c = i.center.truncate().as_dvec3();
                let r = 0.5 * f64::from(shape.diameter) * f64::from(i.center.w) * growth(g);
                (
                    DVec2::new(c.dot(east), c.dot(north)),
                    r * r * g * f64::from(i.meta.z),
                )
            })
            .collect();
        for _ in 0..samples {
            let p = DVec2::new(random.unit() - 0.5, random.unit() - 0.5) * 20_000.0;
            // Each disc covers with probability equal to its opacity-weighted area share.
            if discs.iter().any(|&(c, r2)| (p - c).length_squared() < r2) {
                covered += 1;
            }
        }
        let cover = f64::from(covered) / f64::from(samples);
        assert!((0.12..0.30).contains(&cover), "cover {cover}");
    }

    #[test]
    fn clear_columns_have_no_clouds_and_bins_index_every_instance() {
        let library = library();
        let octaves = octaves(&library);
        let camera = DVec3::new(-0.2, 0.1, 0.95).normalize() * RADIUS;
        let clear = populate(camera, 0.0, &library, &octaves, &|_| fair(0.0));
        assert!(clear.instances.is_empty());

        let p = populate(camera, 0.0, &library, &octaves, &|_| fair(0.25));
        let cells = (BINS * BINS) as usize;
        let mut seen = vec![false; p.instances.len()];
        for b in 0..cells {
            for &i in &p.bins[p.bins[b] as usize..p.bins[b + 1] as usize] {
                seen[i as usize] = true;
            }
        }
        assert!(seen.iter().all(|&s| s));
        // Each bounding sphere contains its mature box.
        for (i, sphere) in p.instances.iter().zip(&p.spheres) {
            let shape = library.shapes[i.meta.x as usize];
            let unit = library.voxel * i.center.w;
            let up = (p.origin + i.center.truncate().as_dvec3()).normalize().as_vec3();
            let x = p.east.as_vec3().reject_from_normalized(up).normalize();
            let y = up.cross(x);
            for corner in 0..8 {
                let pick = |bit: u32, n: u32| if corner & bit != 0 { n as f32 } else { 0.0 };
                let q = Vec3::new(
                    pick(1, shape.size.x) - 0.5 * shape.size.x as f32,
                    pick(2, shape.size.y) - 0.5 * shape.size.y as f32,
                    pick(4, shape.size.z) - 1.0,
                ) * unit;
                let world = i.center.truncate() + x * q.x + y * q.y + up * q.z;
                assert!(world.distance(sphere.truncate()) <= sphere.w - DRIFT_MARGIN + 1.0);
            }
        }
        // A shared flat base: every instance sits at the column's base,
        // plus the bounded remnant offset.
        for i in &p.instances {
            let altitude = (p.origin + i.center.truncate().as_dvec3()).length() - RADIUS;
            assert!(
                (650.0 - 1.0..=650.0 + 251.0).contains(&altitude),
                "{altitude}"
            );
        }
    }

    #[test]
    fn lattice_cells_are_not_saturated_at_the_highest_cover() {
        let n = level_densities(0.3, 1_600.0);
        for k in 0..LEVELS {
            let probability = n[k] * CELL[k] * CELL[k] + 0.5 * SOFT;
            assert!(probability < 0.95, "level {k}: {probability}");
        }
    }

    #[test]
    fn clouds_grow_and_decay_instead_of_popping() {
        assert_eq!(envelope(0.0), 0.0);
        assert_eq!(envelope(1.0), 0.0);
        assert_eq!(envelope(0.5), 1.0);
        let factor = mean_cover_factor();
        assert!((0.3..0.9).contains(&factor), "{factor}");
    }
}
