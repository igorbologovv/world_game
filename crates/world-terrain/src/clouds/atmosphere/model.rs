//! Low-order climate modes and a conservative, planet-fixed regional solver.

use bevy::{
    prelude::*,
    tasks::{ParallelSliceMut, TaskPool},
};
use world_core::{SurfaceHeights, WaterKind};

use super::grid::{Basis, Grid, MODES, Vertex, circulation};

const MAX_WIND: f32 = 32.0;
const LAPSE: f32 = 0.0062;
const CLOUD_FLOOR: f32 = 1_450.0;
const LIQUID_CEILING: f32 = 4_950.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Column {
    // Temperature at the datum (K), pressure (hPa), vapor and liquid (g/kg).
    pub thermo: Vec4,
    // Tangential air velocity in planet-fixed Cartesian axes (m/s).
    pub wind: Vec3,
    pub lift: f32,
    pub ice: f32,
    // Backward-map displacement for the planet-fixed detail texture (m).
    pub drift: Vec3,
}

impl Column {
    fn blend(self, b: Self, t: f32) -> Self {
        Self {
            thermo: self.thermo.lerp(b.thermo, t),
            wind: self.wind.lerp(b.wind, t),
            lift: self.lift + (b.lift - self.lift) * t,
            ice: self.ice + (b.ice - self.ice) * t,
            drift: self.drift.lerp(b.drift, t),
        }
    }

    fn deck(self, ground: f32) -> (f32, f32) {
        let dryness =
            (1.0 - self.thermo.z / saturation(self.thermo.x, self.thermo.y)).clamp(0.0, 0.75);
        let base = (1_490.0 + 1_450.0 * dryness + 0.72 * ground - 260.0 * self.lift)
            .clamp(CLOUD_FLOOR, LIQUID_CEILING - 850.0);
        let depth = (1_320.0 + self.thermo.w * 440.0 + self.lift * 680.0)
            .clamp(650.0, LIQUID_CEILING - base);
        (base, depth)
    }

    fn render(self, ground: f32, cumulus: bool) -> [Vec4; 2] {
        let (base, depth) = self.deck(ground);
        // Quantization bounds cache invalidation from very small coefficient
        // changes. The two rendered endpoints are still blended continuously.
        let liquid = (self.thermo.w * 1024.0).round() / 1024.0;
        let ice = (self.ice * 1024.0).round() / 1024.0;
        let mut weather = Vec4::new(
            liquid,
            ice,
            0.001 * liquid * base.round(),
            0.001 * liquid * depth.round(),
        );
        // Premultiply the profile and displacement by their relevant mass.
        // Dry nodes remain zero, and mip filtering does not mix dry columns'
        // arbitrary profiles or displacements into nearby cloud.
        if cumulus {
            // Humidity of the air available to entrain, estimated from the
            // environmental column below cloud base. The undiluted core is
            // represented independently by the condensate.
            let humidity = self.relative_humidity(base * 0.55);
            let activity = self.activity(humidity);
            weather.y = liquid * (activity * 256.0).round() / 256.0;
            let drift = (self.drift * 2.0).round() * (0.0005 * liquid);
            return [
                weather,
                drift.extend(liquid * (humidity * 256.0).round() / 256.0),
            ];
        }
        let drift = (self.drift * 2.0).round() * (0.0005 * (liquid + ice));
        [weather, drift.extend(0.0)]
    }

    /// Convective activity from uplift, entrainment humidity and ventilation.
    fn activity(self, humidity: f32) -> f32 {
        let uplift = ((self.lift + 0.12) / 0.55).clamp(0.0, 1.0);
        let ventilation = (self.wind.length() / MAX_WIND).clamp(0.0, 1.0);
        (0.38 * uplift + 0.42 * humidity + 0.20 * ventilation).clamp(0.0, 1.0)
    }

    /// Fair-weather cumulus parameters of this column (sky plan, Stage 2).
    ///
    /// The cloud base is the lifting condensation level of surface air,
    /// 125 m per kelvin of dew-point depression above the local ground. Cover
    /// grows with column liquid water up to the fair-weather maximum, and the
    /// largest cloud grows with convective activity.
    pub(in crate::clouds) fn fair(self, ground: f32) -> FairColumn {
        let ground = ground.max(0.0);
        let temperature = self.thermo.x - LAPSE * ground;
        let pressure = self.thermo.y * (-ground / 8_350.0).exp();
        let vapor = (self.thermo.z * (-ground / 6_200.0).exp()).max(0.01);
        let dew_point = dew_point(vapor, pressure).min(temperature);
        let lcl = (125.0 * (temperature - dew_point)).clamp(FAIR_MIN_LCL, FAIR_MAX_LCL);
        let base = ground + lcl;
        let activity = self.activity(self.relative_humidity(base * 0.55));
        let liquid = self.thermo.w;
        let ramp = ((liquid - FAIR_LIQUID.0) / (FAIR_LIQUID.1 - FAIR_LIQUID.0)).clamp(0.0, 1.0);
        FairColumn {
            base,
            cover: FAIR_MAX_COVER * ramp * ramp * (3.0 - 2.0 * ramp),
            largest: 500.0 + 1_100.0 * activity,
            wind: self.wind,
            liquid,
            overcast: liquid > FAIR_OVERCAST_LIQUID,
        }
    }

    pub(super) fn relative_humidity(self, height: f32) -> f32 {
        let vapor = self.thermo.z * (-height / 6_200.0).exp();
        let cap = saturation(
            self.thermo.x - LAPSE * height,
            self.thermo.y * (-height / 8_350.0).exp(),
        );
        (vapor / cap).clamp(0.0, 1.0)
    }

    pub fn field(self, up: Vec3, height: f32, ground: f32) -> (Vec4, Vec3) {
        let (base, depth) = self.deck(ground);
        let h = ((height - base) / depth).clamp(0.0, 1.0);
        let ice = ((height - LIQUID_CEILING) / (7_900.0 - LIQUID_CEILING)).clamp(0.0, 1.0);
        let profile = |h: f32| 16.0 * (h * (1.0 - h)).powi(2);
        let thermal = Vec4::new(
            self.thermo.x - LAPSE * height,
            self.thermo.y * (-height / 8_350.0).exp(),
            self.thermo.z * (-height / 6_200.0).exp(),
            self.thermo.w * profile(h) + self.ice * profile(ice),
        );
        let flow = (self.wind - up * up.dot(self.wind))
            * (1.0 + 0.25 * (height / 8_000.0).clamp(0.0, 1.0))
            + up * self.lift * profile(h);
        (thermal, flow)
    }
}

/// Highest cumulus cover of the fair-weather state (sky plan rule 1).
pub(in crate::clouds) const FAIR_MAX_COVER: f32 = 0.30;
/// Column liquid (g/kg) where fair-weather cover starts and reaches its maximum.
pub(in crate::clouds) const FAIR_LIQUID: (f32, f32) = (0.02, 0.45);
/// Column liquid (g/kg) above which the weather state is overcast (Stage 4).
const FAIR_OVERCAST_LIQUID: f32 = 0.9;
// Rule 3 of the sky plan places low cloud bases at 0.5-2 km. The field's
// near-saturated surface air would otherwise put some bases at a few hundred
// meters; see the Stage 2 notes.
const FAIR_MIN_LCL: f32 = 500.0;
const FAIR_MAX_LCL: f32 = 2_200.0;

/// Fair-weather cumulus parameters of one column, from [`Column::fair`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::clouds) struct FairColumn {
    /// Lifting condensation level above the reference sphere (m).
    pub base: f32,
    /// Fraction of the sky covered by cumulus, 0 to [`FAIR_MAX_COVER`].
    pub cover: f32,
    /// Equivalent diameter of the largest clouds (m).
    pub largest: f32,
    /// Tangential wind at cloud level (m per weather second).
    pub wind: Vec3,
    /// Column liquid water (g/kg).
    pub liquid: f32,
    /// The column is wetter than fair weather; a deck renderer would apply.
    pub overcast: bool,
}

impl FairColumn {
    /// Linear blend of two columns. The overcast flag follows the liquid.
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let liquid = self.liquid + (other.liquid - self.liquid) * t;
        Self {
            base: self.base + (other.base - self.base) * t,
            cover: self.cover + (other.cover - self.cover) * t,
            largest: self.largest + (other.largest - self.largest) * t,
            wind: self.wind.lerp(other.wind, t),
            liquid,
            overcast: liquid > FAIR_OVERCAST_LIQUID,
        }
    }
}

/// Dew point (K) of a vapor mixing ratio (g/kg) at a pressure (hPa).
/// Inverts the Magnus form used by [`saturation`].
fn dew_point(vapor: f32, pressure: f32) -> f32 {
    let vapor_pressure = vapor * pressure / (622.0 + vapor);
    let gamma = (vapor_pressure / 6.112).ln();
    273.15 + 243.5 * gamma / (17.67 - gamma)
}

#[derive(Clone, Copy)]
struct Climate {
    coefficients: [Vec4; MODES],
}

impl Climate {
    fn forcing(sun: Vec3) -> Self {
        let Vec3 { x, y, z } = sun;
        // L2 projection of max(0, up · sun) is 1/4 + 1/2 mu + 5/16 P2(mu).
        // Thermal inertia also damps the diurnal term in the forcing.
        let means = Vec4::new(288.0, 1013.0, 11.6, 0.22);
        let solar = Vec4::new(11.0, -3.0, 1.5, 0.10);
        let latitude = Vec4::new(-29.0, 7.0, -7.5, -0.07);
        let mut coefficients = [Vec4::ZERO; MODES];
        coefficients[0] = means;
        coefficients[1] = solar * (0.5 * x);
        coefficients[2] = solar * (0.5 * y);
        coefficients[3] = solar * (0.5 * z);
        coefficients[4] = latitude + solar * (0.234375 * (3.0 * y * y - 1.0));
        coefficients[5] = solar * (0.9375 * x * y);
        coefficients[6] = solar * (0.9375 * y * z);
        coefficients[7] = solar * (0.9375 * z * x);
        coefficients[8] = solar * (0.234375 * (x * x - z * z));
        Self { coefficients }
    }

    fn relax(self, target: Self, dt: f32) -> Self {
        let weight = response(dt, 1_800.0);
        Self {
            coefficients: std::array::from_fn(|i| {
                self.coefficients[i].lerp(target.coefficients[i], weight)
            }),
        }
    }

    fn blend(self, target: Self, alpha: f32) -> Self {
        Self {
            coefficients: std::array::from_fn(|i| {
                self.coefficients[i].lerp(target.coefficients[i], alpha)
            }),
        }
    }

    fn sample(self, basis: &Basis, modes: usize) -> (Vec4, Vec3) {
        let mut state = Vec4::ZERO;
        let mut pressure_gradient = Vec3::ZERO;
        for i in 0..modes {
            state += self.coefficients[i] * basis.values[i];
            pressure_gradient += self.coefficients[i].y * basis.gradient[i];
        }
        (state, pressure_gradient)
    }
}

#[derive(Clone, Copy)]
struct Surface {
    mean_height: f32,
    water: f32,
    slope: Vec3,
}

pub(super) struct Model {
    pub grid: Grid,
    surface: Vec<Surface>,
    old_global: Climate,
    global: Climate,
    pub old: Vec<Column>,
    pub current: Vec<Column>,
    working: Vec<Column>,
    flow: Vec<Vec4>,
    modes: usize,
}

impl Model {
    pub fn new(
        side: usize,
        modes: usize,
        seed: u32,
        sun: Vec3,
        heights: Option<&SurfaceHeights>,
        spin_period: f32,
        pool: &TaskPool,
    ) -> Self {
        let grid = Grid::new(side);
        let global = Climate::forcing(sun);
        let mut surface = vec![
            Surface {
                mean_height: 0.0,
                water: 0.35,
                slope: Vec3::ZERO
            };
            grid.vertices.len()
        ];
        if let Some(heights) = heights {
            surface.par_chunk_map_mut(pool, 256, |chunk, cells| {
                for (vertex, cell) in grid.vertices[chunk * 256..].iter().zip(cells) {
                    let up = vertex.up;
                    let u = up.any_orthonormal_vector() * 0.0025;
                    let v = up.cross(u);
                    let offsets = [Vec3::ZERO, u, v, -u, -v];
                    let mut elevation = 0.0;
                    let mut wet = 0.0;
                    let mut count = 0.0;
                    for offset in offsets {
                        let p = (up + offset).normalize().as_dvec3();
                        if let Some(ground) = heights.sample_base(p) {
                            let water = heights.open_water_at(p, ground);
                            let influence = match water.map(|sample| sample.kind) {
                                Some(WaterKind::Ocean) => 1.0,
                                Some(_) => 0.9,
                                None => heights.freshwater_influence(p, ground),
                            };
                            elevation +=
                                water.map_or(ground, |sample| sample.elevation).max(0.0) as f32;
                            wet += influence as f32;
                            count += 1.0;
                        }
                    }
                    if count > 0.0 {
                        cell.mean_height = elevation / count;
                        cell.water = wet / count;
                    }
                }
            });
        }
        let terrain: Vec<_> = surface.iter().map(|s| s.mean_height).collect();
        for (i, vertex) in grid.vertices.iter().enumerate() {
            surface[i].slope = gradient(vertex, terrain[i], |j| terrain[j]);
        }
        let mut current = vec![Column::default(); surface.len()];
        current.par_chunk_map_mut(pool, 256, |chunk, columns| {
            let start = chunk * 256;
            for (i, column) in (start..).zip(columns) {
                let v = &grid.vertices[i];
                let s = surface[i];
                let (background, grad) = global.sample(&v.basis, modes);
                let wind = circulation(v.up, spin_period) - grad * 0.47;
                let weather = initial_variation(v.up, seed);
                let temp = background.x - 0.0012 * s.mean_height + weather * 2.0;
                let lift = (s.slope.dot(wind) * 2.8 + weather * 0.23).clamp(-0.2, 1.5);
                let cap = lifted_saturation(temp, background.y, lift, s.mean_height);
                // Initialize from relative saturation. A fixed mixing-ratio
                // anomaly would tend to leave warm oceans clear and blanket
                // cold latitudes regardless of the initial fronts.
                let climate_moisture = (background.z / cap - 0.7).clamp(-0.4, 0.5);
                let relative = 0.91 + 0.13 * s.water + 0.30 * weather - 0.07 * v.up.y.powi(2)
                    + 0.03 * climate_moisture;
                let total = (cap * relative).max(0.3);
                let liquid = (total - cap).max(0.0) * (0.36 + 0.20 * s.water + 0.25 * background.w);
                let ice = liquid * (0.045 + 0.14 * lift.max(0.0));
                *column = Column {
                    thermo: Vec4::new(
                        temp,
                        background.y + 2.0 * weather,
                        total - liquid - ice,
                        liquid,
                    ),
                    wind,
                    lift,
                    ice,
                    drift: Vec3::ZERO,
                };
            }
        });
        Self {
            old_global: global,
            global,
            old: current.clone(),
            working: current.clone(),
            flow: vec![Vec4::ZERO; grid.edges.len()],
            current,
            surface,
            grid,
            modes,
        }
    }

    pub fn step_global(&mut self, sun: Vec3, dt: f32) {
        self.old_global = self.global;
        self.global = self.global.relax(Climate::forcing(sun), dt);
    }

    pub fn step_regions(
        &mut self,
        sun: Vec3,
        dt: f32,
        global_alpha: f32,
        spin_period: f32,
        pool: &TaskPool,
    ) {
        self.old.copy_from_slice(&self.current);
        let climate = self.old_global.blend(self.global, global_alpha);
        let steps = (dt * MAX_WIND / (0.18 * self.grid.min_spacing))
            .ceil()
            .max(1.0) as u32;
        let dt = dt / steps as f32;
        for _ in 0..steps {
            self.transport_fluxes(dt, pool);
            let Model {
                grid,
                surface,
                current,
                working,
                flow,
                modes,
                ..
            } = self;
            working.par_chunk_map_mut(pool, 256, |chunk, columns| {
                let start = chunk * 256;
                for (i, next) in (start..).zip(columns) {
                    let vertex = &grid.vertices[i];
                    let s = surface[i];
                    let c = current[i];
                    let (background, pressure_gradient) = climate.sample(&vertex.basis, *modes);
                    let q = transported(vertex, c, flow);
                    let mut temp = c.thermo.x;
                    let mut drift = c.drift;
                    let mut pressure = c.thermo.y;
                    for link in &vertex.links {
                        let incoming = (-link.sign * flow[link.edge].w / vertex.area).max(0.0);
                        let donor = current[link.other];
                        temp += incoming * (donor.thermo.x - c.thermo.x);
                        pressure += incoming * (donor.thermo.y - c.thermo.y);
                        drift += incoming * (donor.drift - c.drift);
                    }

                    let up = vertex.up;
                    let illumination = up.dot(sun).max(0.0);
                    let surface_temp = background.x - LAPSE * s.mean_height
                        + (illumination - 0.32) * (12.0 - 8.0 * s.water);
                    temp += (surface_temp + 0.0048 * s.mean_height - temp)
                        * response(dt, 2_400.0 + s.water * 3_600.0);
                    let target_pressure =
                        background.y - (temp - background.x) * 0.33 - c.lift * 0.8;
                    pressure += (target_pressure - pressure) * response(dt, 4_000.0);
                    let anomalous_gradient = gradient(vertex, c.thermo.y, |j| current[j].thermo.y);
                    let omega = std::f32::consts::TAU / spin_period;
                    let coriolis = -2.0 * omega * up.y * up.cross(c.wind);
                    let steering = circulation(up, spin_period)
                        - pressure_gradient * 0.47
                        - anomalous_gradient * 28_000.0;
                    let w = c.wind + dt * coriolis + (steering - c.wind) * response(dt, 2_200.0);
                    let wind = (w - up * w.dot(up)).clamp_length_max(MAX_WIND);
                    let divergence = vertex
                        .links
                        .iter()
                        .map(|link| link.sign * flow[link.edge].w)
                        .sum::<f32>()
                        / (vertex.area * dt.max(0.0001));
                    let lift_target = (s.slope.dot(wind) * 5.8 - divergence * 11_000.0
                        + (surface_temp - (temp - LAPSE * s.mean_height)) * 0.045)
                        .clamp(-0.4, 1.7);
                    let lift = c.lift + (lift_target - c.lift) * response(dt, 540.0);

                    let mut vapor = q.x;
                    let mut liquid = q.y;
                    let mut ice = q.z;
                    let surface_saturation =
                        saturation(surface_temp, pressure).max(background.z * 0.55);
                    let moisture_supply = (0.51 + 0.36 * s.water) * surface_saturation;
                    let exchange =
                        (moisture_supply - vapor) * response(dt, 10_000.0 - 6_300.0 * s.water);
                    vapor += exchange
                        * if exchange > 0.0 {
                            0.18 + 0.82 * s.water
                        } else {
                            0.18
                        };

                    let cap = lifted_saturation(temp, pressure, lift, s.mean_height);
                    let change =
                        (vapor - cap) * response(dt, if vapor >= cap { 680.0 } else { 940.0 });
                    let phase = change.max(-liquid);
                    vapor -= phase;
                    liquid += phase;
                    let freeze = liquid * (0.022 + 0.16 * lift.max(0.0)) * response(dt, 970.0);
                    liquid -= freeze;
                    ice += freeze;
                    let sublimation =
                        ice * (1.0 - (vapor / cap).clamp(0.3, 0.98)) * response(dt, 1_460.0);
                    ice -= sublimation;
                    vapor += sublimation;
                    // Moisture leaves the atmosphere here as precipitation.
                    liquid *= (-dt * (0.00022 - 0.00018 * background.w + 0.00006 * liquid)).exp();
                    ice *= (-dt / 5_600.0).exp();
                    *next = Column {
                        thermo: Vec4::new(temp, pressure, vapor, liquid),
                        wind,
                        lift,
                        ice,
                        drift: drift + dt * wind,
                    };
                }
            });
            std::mem::swap(&mut self.current, &mut self.working);
        }
    }

    fn transport_fluxes(&mut self, dt: f32, pool: &TaskPool) {
        let Self {
            grid,
            current,
            flow,
            ..
        } = self;
        flow.par_chunk_map_mut(pool, 512, |chunk, fluxes| {
            for (edge, flux) in grid.edges[chunk * 512..].iter().zip(fluxes) {
                let [a, b] = edge.ends;
                let a = current[a];
                let b = current[b];
                let area = (0.5 * (a.wind + b.wind)).dot(edge.tangent) * edge.dual_width * dt;
                let donor = if area >= 0.0 { a } else { b };
                *flux = Vec4::new(donor.thermo.z, donor.thermo.w, donor.ice, 1.0) * area;
            }
        });
    }

    pub fn sampled_column(&self, up: Vec3, alpha: f32) -> (Column, f32) {
        let (nodes, f) = self.grid.stencil(up);
        let [a, b, c, d] = nodes.map(|i| self.old[i].blend(self.current[i], alpha));
        let [ga, gb, gc, gd] = nodes.map(|i| self.surface[i].mean_height);
        let h0 = ga + (gb - ga) * f.x;
        let h1 = gc + (gd - gc) * f.x;
        (
            a.blend(b, f.x).blend(c.blend(d, f.x), f.y),
            h0 + (h1 - h0) * f.y,
        )
    }

    pub fn render_coefficients(
        &self,
        alpha: f32,
        mut output: &mut [[Vec4; 2]],
        cumulus: bool,
        pool: &TaskPool,
    ) {
        output.par_chunk_map_mut(pool, 512, |chunk, coefficients| {
            for (i, coeff) in (chunk * 512..).zip(coefficients) {
                *coeff = self.old[i]
                    .blend(self.current[i], alpha)
                    .render(self.surface[i].mean_height, cumulus);
            }
        });
    }

    pub fn coefficient_bytes(&self) -> usize {
        (self.old.capacity() + self.current.capacity() + self.working.capacity())
            * size_of::<Column>()
            + 2 * size_of::<Climate>()
    }
}

fn transported(vertex: &Vertex, c: Column, fluxes: &[Vec4]) -> Vec3 {
    let exported: Vec4 = vertex
        .links
        .iter()
        .map(|link| link.sign * fluxes[link.edge])
        .sum();
    (Vec3::new(c.thermo.z, c.thermo.w, c.ice) - exported.xyz() / vertex.area).max(Vec3::ZERO)
}

fn gradient(vertex: &Vertex, center: f32, value: impl Fn(usize) -> f32) -> Vec3 {
    vertex
        .links
        .iter()
        .map(|link| 0.5 * (value(link.other) - center) * link.inverse_distance * link.tangent)
        .sum()
}

fn saturation(temp: f32, pressure: f32) -> f32 {
    let c = temp.clamp(210.0, 320.0) - 273.15;
    let vapor_pressure = 6.112 * (17.67 * c / (c + 243.5)).exp();
    622.0 * vapor_pressure / (pressure - vapor_pressure).max(100.0)
}

fn lifted_saturation(temp: f32, p: f32, lift: f32, ground: f32) -> f32 {
    let height = 1_650.0 + 0.42 * ground + 510.0 * lift;
    saturation(temp - LAPSE * height, p * (-height / 8_350.0).exp()) * (height / 6_200.0).exp()
}

fn response(dt: f32, relaxation: f32) -> f32 {
    -(-dt / relaxation).exp_m1()
}

fn initial_variation(up: Vec3, seed: u32) -> f32 {
    let phase = (seed % 65_521) as f32 * 0.013_579;
    let warp = (up.dot(Vec3::new(4.0, 9.0, -3.0)) + phase).sin();
    0.53 * (up.dot(Vec3::new(13.0, 21.0, -11.0)) + 2.9 * warp + phase).sin()
        + 0.31 * (up.dot(Vec3::new(-28.0, 13.0, 17.0)) - 1.6 * warp + phase * 1.7).sin()
        + 0.16 * (up.dot(Vec3::new(37.0, -42.0, 21.0)) + phase * 0.8).sin()
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::tasks::{TaskPool, TaskPoolBuilder};

    #[test]
    fn cumulus_cache_weights_state_and_excludes_dry_columns() {
        let mut column = Column {
            thermo: Vec4::new(290.0, 1013.0, 10.0, 0.5),
            wind: Vec3::X * 15.0,
            lift: 0.25,
            ice: 0.125,
            drift: Vec3::new(100.0, -50.0, 25.0),
        };
        let [weather, flow] = column.render(0.0, true);
        let [old_weather, old_flow] = column.render(0.0, false);
        assert_eq!(weather.xzw(), old_weather.xzw());
        assert_eq!(old_weather.y, column.ice);
        assert_eq!(old_flow.w, 0.0);
        assert!(weather.y > 0.0 && weather.y <= weather.x);
        assert!(flow.w > 0.0 && flow.w <= weather.x);
        assert!((flow.xyz() * (1000.0 / weather.x)).abs_diff_eq(column.drift, 1e-4));

        column.thermo.w = 0.0;
        assert_eq!(column.render(0.0, true), [Vec4::ZERO; 2]);
        assert_eq!(column.render(0.0, false)[0].y, column.ice);
    }
    #[test]
    fn fair_column_base_is_the_condensation_level() {
        // Saturated surface air condenses at the lowest allowed base.
        let temp = 298.0;
        let saturated = saturation(temp, 1013.0);
        let mut column = Column {
            thermo: Vec4::new(temp, 1013.0, saturated, 0.0),
            ..default()
        };
        assert!((dew_point(saturated, 1013.0) - temp).abs() < 0.01);
        assert_eq!(column.fair(0.0).base, FAIR_MIN_LCL);
        // About 70 % relative humidity: dew-point depression near 5.7 K.
        column.thermo.z = 0.70 * saturated;
        let fair = column.fair(0.0);
        assert!((600.0..800.0).contains(&fair.base), "{}", fair.base);
        // The base follows raised ground. Cooler, drier air aloft lowers
        // the condensation level above that ground a little.
        let raised = column.fair(300.0).base;
        assert!(
            raised > fair.base + 100.0 && raised < fair.base + 300.0,
            "{raised}"
        );
        // Dry column: no cover. Wet column: maximum fair-weather cover.
        assert_eq!(fair.cover, 0.0);
        column.thermo.w = FAIR_LIQUID.1;
        assert!((column.fair(0.0).cover - FAIR_MAX_COVER).abs() < 1e-6);
        assert!(!column.fair(0.0).overcast);
        column.thermo.w = 2.0;
        assert!(column.fair(0.0).overcast);
    }

    #[test]
    fn moisture_flux_crosses_faces_and_preserves_every_phase() {
        let pool = TaskPoolBuilder::new().num_threads(2).build();
        let mut model = Model::new(12, 9, 19, Vec3::X, None, 86_400.0, &pool);
        // Place a moist column just inside +X and direct it across the welded
        // +X/+Z edge. All other columns start dry.
        for c in &mut model.current {
            c.thermo.z = 0.0;
            c.thermo.w = 0.0;
            c.ice = 0.0;
            c.wind = Vec3::Z * 16.0;
        }
        let edge_node = model.grid.index(0, 0, 6);
        let source = model.grid.index(0, 1, 6);
        model.current[source].thermo.z = 10.0;
        model.current[source].thermo.w = 2.0;
        model.current[source].ice = 0.75;
        let total = |g: &Grid, columns: &[Column]| {
            g.vertices
                .iter()
                .zip(columns)
                .map(|(v, c)| {
                    Vec3::new(c.thermo.z, c.thermo.w, c.ice).as_dvec3() * f64::from(v.area)
                })
                .sum::<bevy::math::DVec3>()
        };
        let initial = total(&model.grid, &model.current);
        for _ in 0..4 {
            model.transport_fluxes(1200.0, &pool);
            for (i, c) in model.current.iter_mut().enumerate() {
                let moisture = transported(&model.grid.vertices[i], *c, &model.flow);
                c.thermo.z = moisture.x;
                c.thermo.w = moisture.y;
                c.ice = moisture.z;
            }
        }
        let across = model.grid.index(4, 11, 6);
        assert!(model.current[edge_node].thermo.z > 0.0);
        assert!(model.current[across].thermo.z > 0.0);
        let ratio = total(&model.grid, &model.current) / initial;
        assert!(ratio.abs_diff_eq(bevy::math::DVec3::ONE, 2e-6), "{ratio}");
    }

    #[test]
    fn weather_develops_and_remains_bounded() {
        let pool = TaskPool::new();
        let mut model = Model::new(12, 9, 19, Vec3::X, None, 86_400.0, &pool);
        let initial = model.current.clone();
        let mut cloud_fraction = 0.0;
        for i in 0..180 {
            let sun =
                Vec3::new((i as f32 * 0.003).cos(), 0.37, (i as f32 * 0.003).sin()).normalize();
            model.step_global(sun, 90.0);
            model.step_regions(sun, 90.0, 0.9, 86_400.0, &pool);
            cloud_fraction = model.current.iter().filter(|c| c.thermo.w > 0.4).count() as f32
                / model.current.len() as f32;
            assert!(
                cloud_fraction > 0.01 && cloud_fraction < 0.99,
                "{i} {cloud_fraction}"
            );
            assert!(model.current.iter().all(|c| c.thermo.is_finite()
                && c.thermo.z >= 0.0
                && c.thermo.w >= 0.0
                && c.ice >= 0.0
                && c.wind.length() <= MAX_WIND + 0.001));
        }
        assert!(
            model
                .current
                .iter()
                .zip(initial)
                .any(|(after, before)| after.thermo.w > before.thermo.w + 0.4)
        );
        assert!(cloud_fraction > 0.01);
    }
}
