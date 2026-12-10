//! Far-field maps of the population.
//!
//! Beyond the range in which a tier is drawn as instances, the renderer
//! draws a continuous field (`igor_renderer::cloud_tree::CloudFarField`):
//! a multi-level map around the camera's nadir of the column optical depth
//! of each far channel. This module bakes it from the same hierarchy that
//! places the instances:
//!
//! * where a tier's cells span at least [`EXACT_CELL_TEXELS`] texels of a
//!   level, every cloud of every occupied cell is splatted as a Gaussian at
//!   its exact position, so silhouettes, clusters and the clear gaps
//!   between them are those of the instances;
//! * where they are smaller, the tier contributes its statistical
//!   expectation from the shared weather: the occupancy probability of the
//!   cell times the mean opaque area of an occupied cell at that
//!   cloudiness (calibrated from the hierarchy itself), so the large clear
//!   and cloudy regions of the weather stay.
//!
//! Texels hold optical depths that preserve the *transmittance* of what
//! they cover: a cloud covering a texel adds its column depth, a cloud
//! covering a fraction `f` of it adds `-ln(1 - f (1 - exp(-tau)))`. Thick
//! clouds scattered over a texel therefore keep their optical thickness
//! and leave the rest of the texel clear, instead of being averaged into
//! an opaque haze.
//!
//! Coarser levels have coarser texels, so neighbouring clouds merge into
//! one smooth field with distance. The map is baked in the wind frame of
//! the lowest layer and turned with it every frame; rebuilding it every few
//! tens of seconds bounds the drift of the other layers.

use super::*;
use igor_renderer::cloud_tree::{CloudFarField, FarChannel};

/// Arc length of each level's radius, metres, finest first.
pub(crate) const LEVEL_ARC: [f64; 5] = [180_000.0, 450_000.0, 1_100_000.0, 2_700_000.0, 6_000_000.0];
/// Texels per level side.
pub(crate) const MAP_SIZE: u32 = 256;
/// Smallest cell, in texels, whose clouds are splatted exactly.
pub(crate) const EXACT_CELL_TEXELS: f64 = 3.0;
/// Thickness of the high (veil and cirrus) layer in the field, metres.
const HIGH_THICKNESS: f64 = 1_400.0;
/// Cloudiness bins of the calibration.
const BINS: usize = 8;
/// Expectation is evaluated on a grid this many times coarser than the map
/// and interpolated.
const EXPECTATION_STEP: u32 = 2;

/// Far channel of a tier (scraps join the cumulus channel).
fn channel(index: usize) -> Option<usize> {
    if index == 0 { Some(0) } else { TIERS[index].far }
}

/// Channels as the renderer needs them: the instance fades of their tiers.
pub(crate) fn channels() -> [FarChannel; FAR_CHANNELS] {
    let mut out = [FarChannel::default(); FAR_CHANNELS];
    for tier in TIERS.iter() {
        if let Some(c) = tier.far {
            let range = tier.instance_range(true);
            out[c] = FarChannel { range: range as f32, fade_start: (RANGE_FADE * range) as f32, typical: tier.typical as f32 };
        }
    }
    out
}

/// Mean opaque area of an occupied cell per tier and cloudiness bin, and
/// its weighted height above the regional base and thickness.
#[derive(Clone, Debug)]
pub(crate) struct Calibration {
    /// Per tier and bin: opaque area of the cell's clouds (m^2), and that
    /// times their base offset and times their thickness.
    bins: Vec<[[f64; 3]; BINS]>,
    /// Extinction per unit density per metre it was measured with.
    pub extinction: f64,
}

/// What the field needs of one cloud.
struct Optics {
    /// Optical depth integrated over the footprint, m^2.
    tau_area: f64,
    /// Footprint area (of its horizontal Gaussian), m^2.
    area: f64,
    /// Horizontal Gaussian widths along the long and short axes, m.
    sigma: DVec2,
    agl: f64,
    thickness: f64,
}

impl Optics {
    fn of(shared: &Shared, l: &Layout, extinction: f64) -> Self {
        let p = &shared.protos[l.prototype as usize];
        let s = l.scale;
        let sigma = p.sigma * s;
        Self {
            tau_area: p.mass * p.extinction * extinction * s * s * s * l.life,
            area: TAU * sigma.x * sigma.y,
            sigma,
            agl: l.agl,
            thickness: f64::from(p.bounds.max.y - p.bounds.min.y) * s,
        }
    }

    /// Mean vertical optical depth over the footprint.
    fn tau(&self) -> f64 {
        self.tau_area / self.area.max(1.0)
    }

    /// Effective opaque area: what the cloud removes from the
    /// transmittance of a region much larger than itself.
    fn opaque_area(&self) -> f64 {
        self.area * (1.0 - (-self.tau()).exp())
    }

    /// Optical depth the cloud adds to a texel of `texel_area` that holds
    /// the fraction `w` of it: its column depth when it covers the texel,
    /// otherwise the depth of the texel's expected transmittance, in which
    /// the uncovered part is clear (`1 - f (1 - exp(-tau))` for a covered
    /// fraction `f`), so thick clouds scattered over a texel are not
    /// smeared into an opaque haze.
    fn texel_tau(&self, w: f64, texel_area: f64) -> f64 {
        let f = self.area * w / texel_area;
        if f >= 1.0 { self.tau() * f } else { -(1.0 - f * (1.0 - (-self.tau()).exp())).ln() }
    }
}

impl Calibration {
    /// Calibrate from random cells of every tier.
    pub(crate) fn measure(shared: &Shared, extinction: f64) -> Self {
        let bins = std::thread::scope(|scope| {
            let jobs: Vec<_> = (0..TIERS.len())
                .map(|index| {
                    scope.spawn(move || {
                        let tier = &TIERS[index];
                        let n = cells_per_side(tier);
                        let mut r = Rng::new(hash(&[shared.seed, index as u64, 0xca1b]));
                        let mut sums = [[0.0f64; 4]; BINS];
                        let mut clouds = Vec::new();
                        let mut occupied = 0;
                        for _ in 0..4_000 {
                            if occupied >= 600 {
                                break;
                            }
                            let key = CellKey { tier: index as u8, face: (r.unit() * 6.0) as u8 % 6, i: (r.unit() * f64::from(n)) as i32 % n, j: (r.unit() * f64::from(n)) as i32 % n };
                            let cell = shared.make_cell(key, tier, 0);
                            let Some(cluster) = cell.cluster else { continue };
                            occupied += 1;
                            // Average over the life cycles.
                            let t = r.unit() * 86_400.0;
                            clouds.clear();
                            shared.cell_clouds(&key, tier, &cell, cluster, t, &mut clouds);
                            let b = ((cell.cloudiness * BINS as f64) as usize).min(BINS - 1);
                            sums[b][3] += 1.0;
                            for l in &clouds {
                                let o = Optics::of(shared, l, extinction);
                                let a = o.opaque_area();
                                sums[b][0] += a;
                                sums[b][1] += a * (o.agl - cell.climate.base_agl);
                                sums[b][2] += a * o.thickness;
                            }
                        }
                        // Means per occupied cell; empty bins borrow the
                        // nearest filled one.
                        let mut out = [[0.0; 3]; BINS];
                        for b in 0..BINS {
                            let source = (0..BINS).filter(|&k| sums[k][3] > 0.0).min_by_key(|&k| k.abs_diff(b));
                            if let Some(k) = source {
                                let n = sums[k][3];
                                out[b] = [sums[k][0] / n, sums[k][1] / n, sums[k][2] / n];
                            }
                        }
                        out
                    })
                })
                .collect();
            jobs.into_iter().map(|j| j.join().expect("far calibration")).collect()
        });
        Self { bins, extinction }
    }

    /// Interpolated means of a tier at cloudiness `f`.
    fn at(&self, index: usize, f: f64) -> [f64; 3] {
        let x = (f.clamp(0.0, 1.0) * BINS as f64 - 0.5).clamp(0.0, (BINS - 1) as f64);
        let (a, w) = (x.floor() as usize, x.fract());
        let b = (a + 1).min(BINS - 1);
        let (p, q) = (self.bins[index][a], self.bins[index][b]);
        [p[0] + (q[0] - p[0]) * w, p[1] + (q[1] - p[1]) * w, p[2] + (q[2] - p[2]) * w]
    }
}

/// A baked far field and the frame it was baked in.
pub(crate) struct FarMap {
    pub field: Arc<CloudFarField>,
    /// Columns: the map's x, y (centre) and z axes in the reference wind
    /// frame.
    basis: DMat3,
    /// Weather time of the bake.
    pub time: f64,
    /// Map centre (reference wind frame).
    pub center: DVec3,
    /// CPU time of the bake, milliseconds.
    pub build_ms: f32,
}

impl FarMap {
    /// Rotation of planet-centred world directions into the map frame at
    /// weather time `t`.
    pub(crate) fn map_from_world(&self, shared: &Shared, t: f64) -> DQuat {
        DQuat::from_mat3(&self.basis.transpose()) * shared.layers[0].rotation(t).inverse()
    }
}

/// Per-texel sums of one level.
struct Accum {
    /// Optical depth times texel area per channel (low 0..4, high 4).
    od: Vec<[f64; FAR_CHANNELS]>,
    /// Mass-weighted low base, low thickness and high base.
    low_base: Vec<f64>,
    low_thick: Vec<f64>,
    high_base: Vec<f64>,
}

impl Accum {
    fn new(n: usize) -> Self {
        Self { od: vec![[0.0; FAR_CHANNELS]; n], low_base: vec![0.0; n], low_thick: vec![0.0; n], high_base: vec![0.0; n] }
    }

    fn add(&mut self, i: usize, channel: usize, od: f64, base: f64, thick: f64) {
        self.od[i][channel] += od;
        if channel < 4 {
            self.low_base[i] += od * base;
            self.low_thick[i] += od * thick;
        } else {
            self.high_base[i] += od * base;
        }
    }
}

/// Geometry of one level: map direction to texel coordinates and areas.
struct Level {
    radius: f64,
    size: u32,
}

impl Level {
    /// Continuous texel coordinates (texel centres at integers + 0.5) and
    /// the angle from the centre of a map-frame unit direction.
    fn texel(&self, m: DVec3) -> (DVec2, f64) {
        let theta = m.y.clamp(-1.0, 1.0).acos();
        let l = DVec2::new(m.x, m.z).length();
        let az = if l > 1e-12 { DVec2::new(m.x, m.z) / l } else { DVec2::X };
        let p = (az * (theta / self.radius) * 0.5 + 0.5) * f64::from(self.size);
        (p, theta)
    }

    /// Map-frame direction at continuous texel coordinates.
    fn direction(&self, p: DVec2) -> DVec3 {
        let q = (p / f64::from(self.size) - 0.5) * 2.0 * self.radius;
        let theta = q.length();
        let az = if theta > 1e-12 { q / theta } else { DVec2::X };
        DVec3::new(az.x * theta.sin(), theta.cos(), az.y * theta.sin())
    }

    /// Angular size of a texel side.
    fn texel_angle(&self) -> f64 {
        2.0 * self.radius / f64::from(self.size)
    }

    /// Surface area of a texel at angle `theta` from the centre, m^2
    /// (azimuthal equidistant: tangential stretch theta / sin theta).
    fn texel_area(&self, theta: f64) -> f64 {
        let side = self.texel_angle() * RADIUS;
        let stretch = if theta > 1e-6 { theta.sin() / theta } else { 1.0 };
        side * side * stretch
    }
}

/// Bake the far field around the camera nadir `eye_dir` (planet-centred
/// world direction) at weather time `t`. `ground` gives the terrain
/// elevation (metres above the radius) under a world direction.
pub(crate) fn build(shared: &Shared, calibration: &Calibration, eye_dir: DVec3, t: f64, ground: &(dyn Fn(DVec3) -> f64 + Sync)) -> FarMap {
    let extinction = calibration.extinction;
    let clock = std::time::Instant::now();
    let reference = shared.layers[0].rotation(t);
    let center = (reference.inverse() * eye_dir).normalize();
    let x = local_north(center);
    let basis = DMat3::from_cols(x, center, x.cross(center));
    let map_from_ref = basis.transpose();
    let levels: Vec<Level> = LEVEL_ARC.iter().map(|a| Level { radius: a / RADIUS, size: MAP_SIZE }).collect();
    let texels = (MAP_SIZE * MAP_SIZE) as usize;
    let accums: Vec<Accum> = std::thread::scope(|scope| {
        let jobs: Vec<_> = levels
            .iter()
            .map(|level| {
                scope.spawn(move || {
                    let mut acc = Accum::new(texels);
                    bake_level(shared, calibration, extinction, level, &basis, map_from_ref, reference, t, ground, &mut acc);
                    acc
                })
            })
            .collect();
        jobs.into_iter().map(|j| j.join().expect("far level")).collect()
    });
    let radii = levels.iter().map(|l| l.radius as f32).collect();
    let mut field = CloudFarField::new(MAP_SIZE, radii, channels());
    let (mut lo, mut hi) = (f64::MAX, f64::MIN);
    for (k, (acc, level)) in accums.iter().zip(&levels).enumerate() {
        for y in 0..MAP_SIZE {
            for x in 0..MAP_SIZE {
                let i = (y * MAP_SIZE + x) as usize;
                let p = DVec2::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
                let od = acc.od[i];
                let (_, theta) = level.texel(level.direction(p));
                let area = level.texel_area(theta);
                let low: f64 = od[..4].iter().sum();
                let (low_base, low_thick) = if low > 1e-9 { (acc.low_base[i] / low, acc.low_thick[i] / low) } else { (1_500.0, 1_000.0) };
                let high_base = if od[4] > 1e-9 { acc.high_base[i] / od[4] } else { 7_000.0 };
                if low / area > 1e-4 {
                    lo = lo.min(low_base);
                    hi = hi.max(low_base + low_thick);
                }
                if od[4] / area > 1e-4 {
                    lo = lo.min(high_base);
                    hi = hi.max(high_base + HIGH_THICKNESS);
                }
                let j = field.index(k, x, y);
                field.low[j] = [od[0], od[1], od[2], od[3]].map(|v| (v / area) as f32);
                field.shape[j] = [low_base as f32, low_thick.max(150.0) as f32, (od[4] / area) as f32, high_base as f32];
            }
        }
    }
    field.shell = if lo < hi { [(lo - 200.0) as f32, (hi + 200.0) as f32] } else { [0.0, 1.0] };
    field.high_thickness = HIGH_THICKNESS as f32;
    // Downwind of the reference layer at the centre, on the map plane.
    let downwind = map_from_ref * shared.layers[0].axis.cross(center).normalize_or(x);
    let dw = DVec2::new(downwind.x, downwind.z).normalize_or(DVec2::X);
    field.downwind = [dw.x as f32, dw.y as f32];
    FarMap { field: Arc::new(field), basis, time: t, center, build_ms: clock.elapsed().as_secs_f32() * 1000.0 }
}

#[allow(clippy::too_many_arguments)]
fn bake_level(
    shared: &Shared,
    calibration: &Calibration,
    extinction: f64,
    level: &Level,
    basis: &DMat3,
    map_from_ref: DMat3,
    reference: DQuat,
    t: f64,
    ground: &(dyn Fn(DVec3) -> f64 + Sync),
    acc: &mut Accum,
) {
    let center = basis.col(1);
    let texel = level.texel_angle();
    let mut clouds = Vec::new();
    // Tiers sub-texel at this level, with their wind-frame rotations.
    let mut expected = Vec::new();
    for (index, tier) in TIERS.iter().enumerate() {
        let Some(ch) = channel(index) else { continue };
        let layer = shared.layers[tier.layer];
        let rotation = layer.rotation(t);
        // Reference wind frame from this layer's wind frame.
        let ref_from_layer = reference.inverse() * rotation;
        let cell_angle = tier.cell / RADIUS;
        if cell_angle < EXACT_CELL_TEXELS * texel {
            expected.push((index, ch, ref_from_layer));
            continue;
        }
        // Exact: every cloud of the cells under the level.
        let n = cells_per_side(tier);
        let layer_center = ref_from_layer.inverse() * center;
        let cap = level.radius * std::f64::consts::SQRT_2 + cell_angle * (1.0 + 5.0 * tier.spread);
        for face in 0..6 {
            let Some([i0, i1, j0, j1]) = face_cells(face, layer_center, cap.min(std::f64::consts::PI), n) else { continue };
            for j in j0..=j1 {
                for i in i0..=i1 {
                    let key = CellKey { tier: index as u8, face: face as u8, i, j };
                    let dir = face_direction(face, key.center(n));
                    if dir.dot(layer_center).clamp(-1.0, 1.0).acos() > cap {
                        continue;
                    }
                    let cell = shared.make_cell(key, tier, 0);
                    let Some(cluster) = cell.cluster else { continue };
                    clouds.clear();
                    shared.cell_clouds(&key, tier, &cell, cluster, t, &mut clouds);
                    for l in &clouds {
                        let o = Optics::of(shared, l, extinction);
                        if o.tau_area <= 0.0 {
                            continue;
                        }
                        let ref_dir = ref_from_layer * l.dir;
                        let m = map_from_ref * ref_dir;
                        let (p, theta) = level.texel(m);
                        let x = l.tangent_x(ref_dir, ref_from_layer * layer.axis, ref_from_layer);
                        let local_axis = shared.protos[l.prototype as usize].footprint_axis;
                        let tangent = x * local_axis.x + x.cross(ref_dir) * local_axis.y;
                        let axis = (level.texel((m + map_from_ref * tangent * texel).normalize()).0 - p).normalize_or(DVec2::X);
                        let sigma = o.sigma / (RADIUS * texel);
                        // Keep at least a texel of mean support while
                        // preserving the projected footprint's aspect.
                        let mean = (sigma.x * sigma.y).sqrt();
                        let sigma = sigma * (mean.max(1.0) / mean.max(1e-6));
                        let base = ground(reference * ref_dir) + o.agl;
                        splat(acc, level, p, sigma, axis, level.texel_area(theta), ch, &o, base);
                    }
                }
            }
        }
    }
    if expected.is_empty() {
        return;
    }
    // Expectation on a coarser grid, interpolated to the texels.
    let step = EXPECTATION_STEP;
    let g = level.size / step + 1;
    let mut grid = vec![[[0.0f64; 3]; FAR_CHANNELS]; (g * g) as usize];
    for gy in 0..g {
        for gx in 0..g {
            let p = DVec2::new(f64::from(gx * step), f64::from(gy * step));
            let m = level.direction(p);
            let ref_dir = basis.mul_vec3(m);
            let ground_m = ground(reference * ref_dir);
            let out = &mut grid[(gy * g + gx) as usize];
            for &(index, ch, ref_from_layer) in &expected {
                let tier = &TIERS[index];
                let dir = ref_from_layer.inverse() * ref_dir;
                let c = shared.weather.sample(dir);
                let f = if tier.name == "cirrus" { shared.weather.high_cloudiness(dir, &c) } else { shared.weather.cloudiness(dir, &c) };
                let p_occ = tier.occupancy(&c, f);
                if p_occ <= 0.0 {
                    continue;
                }
                let [opaque, dagl, thick] = calibration.at(index, f);
                if opaque <= 0.0 {
                    continue;
                }
                // Expected optical depth of many independent clouds: the
                // opaque area per unit area.
                let cell_area = (FRAC_PI_2 * RADIUS / f64::from(cells_per_side(tier))).powi(2);
                let od = p_occ * opaque / cell_area;
                let base = ground_m + c.base_agl + dagl / opaque;
                out[ch][0] += od;
                out[ch][1] += od * base;
                out[ch][2] += od * thick / opaque;
            }
        }
    }
    for y in 0..level.size {
        for x in 0..level.size {
            let fx = f64::from(x) / f64::from(step);
            let fy = f64::from(y) / f64::from(step);
            let (x0, y0) = (fx.floor() as u32, fy.floor() as u32);
            let (wx, wy) = (fx.fract(), fy.fract());
            let (x1, y1) = ((x0 + 1).min(g - 1), (y0 + 1).min(g - 1));
            let at = |gx: u32, gy: u32| &grid[(gy * g + gx) as usize];
            let (_, theta) = level.texel(level.direction(DVec2::new(f64::from(x) + 0.5, f64::from(y) + 0.5)));
            let area = level.texel_area(theta);
            let i = (y * level.size + x) as usize;
            for ch in 0..FAR_CHANNELS {
                let v = |k: usize| {
                    let top = at(x0, y0)[ch][k] * (1.0 - wx) + at(x1, y0)[ch][k] * wx;
                    let bottom = at(x0, y1)[ch][k] * (1.0 - wx) + at(x1, y1)[ch][k] * wx;
                    top * (1.0 - wy) + bottom * wy
                };
                let od = v(0);
                if od <= 0.0 {
                    continue;
                }
                acc.add(i, ch, od * area, v(1) / od, v(2) / od);
            }
        }
    }
}

/// Add the cloud's anisotropic footprint, preserving its optical weight
/// over the full map footprint, including any texels outside this level.
#[allow(clippy::too_many_arguments)]
fn splat(acc: &mut Accum, level: &Level, p: DVec2, sigma: DVec2, axis: DVec2, texel_area: f64, channel: usize, o: &Optics, base: f64) {
    let cross = axis.perp();
    let along = axis * sigma.x;
    let across = cross * sigma.y;
    let extent = 3.0 * DVec2::new(along.x.hypot(across.x), along.y.hypot(across.y));
    let center = p - 0.5;
    let lo = (center - extent).floor().as_ivec2();
    let hi = (center + extent).ceil().as_ivec2();
    let size = level.size as i32;
    let x_range = lo.x.max(0)..=hi.x.min(size - 1);
    let y_range = lo.y.max(0)..=hi.y.min(size - 1);
    if x_range.is_empty() || y_range.is_empty() {
        return;
    }
    let long = axis / sigma.x;
    let short = cross / sigma.y;
    let weight = |x: i32, y: i32| {
        let d = DVec2::new(f64::from(x), f64::from(y)) - center;
        (-0.5 * (d.dot(long).powi(2) + d.dot(short).powi(2))).exp()
    };
    let mut total = 0.0;
    for y in lo.y..=hi.y {
        for x in lo.x..=hi.x {
            total += weight(x, y);
        }
    }
    if total <= 0.0 {
        return;
    }
    for y in y_range {
        for x in x_range.clone() {
            let w = weight(x, y) / total;
            if w > 1e-6 {
                acc.add((y * size + x) as usize, channel, o.texel_tau(w, texel_area) * texel_area, base, o.thickness);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wind() -> WindConfig {
        WindConfig { speed: 10.0, heading: 60.0, shear_per_km: 0.2, veer_per_km: 8.0 }
    }

    fn baked(seed: u64, coverage: f64) -> (Arc<Shared>, FarMap, Calibration) {
        let mut p = Population::new(seed, coverage, wind(), 10_000);
        let up = DVec3::new(0.3, 0.25, 0.92).normalize();
        p.set_wind_reference(up);
        let shared = Arc::clone(p.shared().unwrap());
        let calibration = Calibration::measure(&shared, 0.06);
        let map = build(&shared, &calibration, up, 1_000.0, &|_| 0.0);
        (shared, map, calibration)
    }

    /// Levels agree where they overlap: the finest level and the next,
    /// where cumulus is exact in both, and the coarser level where it is
    /// expected, carry similar optical depths.
    #[test]
    fn oriented_footprint_keeps_optical_weight() {
        let level = Level { radius: 0.1, size: 33 };
        let center = DVec2::splat(16.5);
        let sigma = DVec2::new(4.0, 1.5);
        let axis = DVec2::ONE.normalize();
        let cloud = Optics { tau_area: 0.1, area: TAU * sigma.x * sigma.y, sigma, agl: 1500.0, thickness: 1000.0 };
        let mut acc = Accum::new((level.size * level.size) as usize);
        splat(&mut acc, &level, center, sigma, axis, 1.0, 0, &cloud, cloud.agl);
        let mut total = 0.0;
        let mut along = 0.0;
        let mut across = 0.0;
        for (i, od) in acc.od.iter().enumerate() {
            let at = DVec2::new((i as u32 % level.size) as f64, (i as u32 / level.size) as f64) + 0.5;
            let d = at - center;
            total += od[0];
            along += od[0] * d.dot(axis).powi(2);
            across += od[0] * d.dot(axis.perp()).powi(2);
        }
        assert!((total / cloud.tau_area - 1.0).abs() < 0.01, "optical weight {total}");
        assert!(along > 6.0 * across, "longitudinal moment {along}, transverse {across}");
    }

    #[test]
    fn far_field_levels_agree() {
        let (_, map, _) = baked(4, 0.2);
        let f = &map.field;
        println!("far bake {:.0} ms, shell {:?}", map.build_ms, f.shell);
        assert!(f.is_valid());
        // Mean channel depth over the inner disc of a level, by direction.
        let mean = |k: usize, c: usize, inner: f64| {
            let level = Level { radius: f64::from(f.radii[k]), size: f.size };
            let (mut sum, mut n) = (0.0f64, 0.0f64);
            for y in 0..f.size {
                for x in 0..f.size {
                    let p = DVec2::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
                    let (_, theta) = level.texel(level.direction(p));
                    if theta < inner {
                        let i = f.index(k, x, y);
                        sum += f64::from(if c < 4 { f.low[i][c] } else { f.shape[i][2] });
                        n += 1.0;
                    }
                }
            }
            sum / n.max(1.0)
        };
        let inner = f64::from(f.radii[0]) * 0.9;
        for c in 0..FAR_CHANNELS {
            let (a, b) = (mean(0, c, inner), mean(1, c, inner));
            println!("channel {c}: level 0 {a:.4e}, level 1 {b:.4e}");
            if a > 1e-6 || b > 1e-6 {
                assert!((a / b).max(b / a) < 1.6, "channel {c}: {a} vs {b}");
            }
        }
        // Coarse levels expect the same statistics as the exact splats.
        let (x, y) = (mean(2, 0, f64::from(f.radii[2]) * 0.4), mean(1, 0, f64::from(f.radii[1]) * 0.9));
        println!("cumulus: level 2 (expected) {x:.4e}, level 1 (exact) {y:.4e}");
        assert!(x > 0.0 && (x / y).max(y / x) < 2.5, "{x} vs {y}");
    }

    /// The field has clear regions and dense regions at every level: it
    /// follows the weather instead of a uniform haze.
    #[test]
    fn far_field_keeps_clear_gaps() {
        let (_, map, _) = baked(9, 0.1);
        let f = &map.field;
        for k in 0..f.radii.len() {
            let mut column: Vec<f32> = (0..f.size * f.size)
                .map(|i| {
                    let j = k * (f.size * f.size) as usize + i as usize;
                    f.low[j].iter().sum::<f32>() + f.shape[j][2]
                })
                .collect();
            column.sort_by(f32::total_cmp);
            let (p20, p90) = (column[column.len() / 5], column[column.len() * 9 / 10]);
            println!("level {k}: 20th percentile {p20:.3e}, 90th {p90:.3e}");
            assert!(p90 > 4.0 * p20.max(1e-7), "level {k}: {p20} vs {p90}");
        }
    }

    /// The field draws each channel with exactly one minus the presence
    /// of the instances of every tier it stands in for, so instances and
    /// field never double up or leave a gap as the camera moves.
    #[test]
    fn channels_complement_instance_presence() {
        let channels = channels();
        for tier in TIERS.iter() {
            let Some(c) = tier.far else { continue };
            for focal in [500.0, 1_100.0, 2_400.0] {
                for d in (0..400).map(|i| 1_000.0 * 1.02f64.powi(i)) {
                    let field = 1.0 - f64::from(channels[c].instance_presence(d as f32, focal as f32));
                    let instances = tier.instance_presence(d, focal, true);
                    assert!((field + instances - 1.0).abs() < 1e-4, "{} at {d} m, focal {focal}: field {field} + instances {instances}", tier.name);
                }
            }
        }
    }

    /// The map turns with the reference wind frame: a cloud of the lowest
    /// layer keeps its map position while it drifts in the world.
    #[test]
    fn far_map_follows_the_wind() {
        let (shared, map, _) = baked(4, 0.2);
        let w = DVec3::new(0.31, 0.2, 0.93).normalize();
        let at = |t: f64| map.map_from_world(&shared, t) * (shared.layers[0].rotation(t) * w);
        assert!(at(0.0).distance(at(5_000.0)) < 1e-9);
        // And the map centre is the eye's nadir at the bake.
        let up = DVec3::new(0.3, 0.25, 0.92).normalize();
        assert!((map.map_from_world(&shared, 1_000.0) * up).distance(DVec3::Y) < 1e-9);
    }
}
