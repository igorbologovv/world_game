use bytemuck::{Pod, Zeroable};
use igor_renderer::glam::{Mat4, Vec3, Vec4};

pub(crate) const COUNTS: [usize; 5] = [1, 100, 1_000, 7_000, 10_000];
pub(crate) const MAX_TREES: usize = COUNTS[4];
pub(crate) const TIERS: usize = 5;
pub(crate) const NEAR: f32 = 0.10;
pub(crate) const FOV: f32 = 55.0 * std::f32::consts::PI / 180.0;
pub(crate) const SPACING: f32 = 24.0;
pub(crate) const BUDGETS: [u32; 5] = [500_000, 1_000_000, 2_000_000, 4_000_000, 8_000_000];
pub(crate) const SUN: Vec3 = Vec3::new(-0.49, 0.77, -0.405);
pub(crate) const MAX_JOBS: u64 = BUDGETS[4] as u64 / 6;
pub(crate) const MAX_COMPUTE_JOBS: u64 = 1 << 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    Proc4,
    DnaHardware,
    DnaCompute,
}
impl Mode {
    pub const ALL: [Self; 3] = [Self::Proc4, Self::DnaHardware, Self::DnaCompute];

    pub fn label(self) -> &'static str {
        match self {
            Self::Proc4 => "PROC4",
            Self::DnaHardware => "DNA-HW",
            Self::DnaCompute => "DNA-C",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Proc4 => Self::DnaHardware,
            Self::DnaHardware => Self::DnaCompute,
            Self::DnaCompute => Self::Proc4,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Settings {
    pub mode: Mode,
    pub count: usize,
    pub lod: bool,
    pub culling: bool,
    pub textures: bool,
    pub shadows: bool,
    pub roughness: bool,
    pub axis: u32,
    pub radial: u32,
    pub budget: usize,
    pub debug: u32,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: Mode::DnaCompute,
            count: 1,
            lod: true,
            culling: true,
            textures: true,
            shadows: false,
            roughness: true,
            axis: 8,
            radial: 16,
            budget: 2,
            debug: 0,
        }
    }
}
impl Settings {
    pub fn point_budget(self) -> u32 {
        BUDGETS[self.budget]
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Camera {
    pub eye: Vec3,
    yaw: f32,
    pitch: f32,
}

impl Camera {
    fn look_at(eye: Vec3, target: Vec3) -> Self {
        let f = (target - eye).normalize();
        Self {
            eye,
            yaw: f.x.atan2(-f.z),
            pitch: f.y.asin(),
        }
    }

    pub fn overview(count: usize) -> Self {
        if count == 1 {
            return Self::look_at(Vec3::new(22.0, 13.0, 28.0), Vec3::new(0.0, 10.1, 0.0));
        }
        let half = ((count as f32).sqrt().ceil() * SPACING * 0.5).max(SPACING);
        Self::look_at(
            Vec3::new(0.12 * half, 1.68 * half, 2.12 * half),
            Vec3::new(0.0, 7.0, 0.0),
        )
    }

    pub fn detail() -> Self {
        Self::look_at(Vec3::new(2.4, 3.0, 4.2), Vec3::new(0.0, 3.6, 0.0))
    }

    pub fn basis(self) -> [Vec3; 3] {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let forward = Vec3::new(sy * cp, sp, -cy * cp);
        let right = forward.cross(Vec3::Y).normalize();
        [forward, right, right.cross(forward)]
    }

    pub fn rotate(&mut self, yaw: f32, pitch: f32) {
        self.yaw += yaw;
        self.pitch = (self.pitch + pitch).clamp(-1.54, 1.54);
    }

    pub fn move_by(&mut self, local: Vec3) {
        let [forward, right, _] = self.basis();
        self.eye += right * local.x + Vec3::Y * local.y + forward * local.z;
    }

    pub fn projection(width: u32, height: u32) -> Mat4 {
        Mat4::perspective_infinite_reverse_rh(FOV, width as f32 / height as f32, NEAR)
    }

    pub fn matrix(self, width: u32, height: u32) -> Mat4 {
        Self::projection(width, height) * Mat4::look_to_rh(self.eye, self.basis()[0], Vec3::Y)
    }

    pub fn planes(self, width: u32, height: u32) -> [Vec4; 5] {
        let matrix = self.matrix(width, height).transpose();
        [
            matrix.w_axis + matrix.x_axis,
            matrix.w_axis - matrix.x_axis,
            matrix.w_axis + matrix.y_axis,
            matrix.w_axis - matrix.y_axis,
            matrix.w_axis - matrix.z_axis,
        ]
        .map(|p| p / p.truncate().length())
    }

    pub fn light_matrix(self) -> Mat4 {
        let extent = 150.0;
        let ground = Vec3::new(self.eye.x, 0.0, self.eye.z);
        let [forward, _, _] = self.basis();
        let center = ground + forward.with_y(0.0) * 55.0 + Vec3::Y * 9.0;
        Mat4::orthographic_rh(-extent, extent, -extent, extent, 10.0, 550.0)
            * Mat4::look_to_rh(center + SUN.normalize() * 260.0, -SUN.normalize(), Vec3::Y)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Placement {
    pub offset: [f32; 4],
    pub rotation: [f32; 4],
}

impl Placement {
    pub fn scale(self) -> f32 {
        self.offset[3]
    }
    pub fn origin(self) -> Vec3 {
        Vec3::from_slice(&self.offset)
    }
    pub fn rotate(self, p: Vec3) -> Vec3 {
        let [c, s, ..] = self.rotation;
        Vec3::new(c * p.x + s * p.z, p.y, -s * p.x + c * p.z)
    }
    pub fn world(self, p: Vec3) -> Vec3 {
        self.origin() + self.rotate(p) * self.scale()
    }
}

pub(crate) fn placements(count: usize, floor: f32) -> Vec<Placement> {
    if count == 0 {
        return Vec::new();
    }
    let side = (count as f32).sqrt().ceil() as usize;
    let mut spots: Vec<_> = (0..side * side).map(|i| (i % side, i / side)).collect();
    if side * side != count {
        // Remove outer corners first for the non-square presets.
        let mid = (side - 1) as isize;
        spots.sort_by_key(|&(x, z)| {
            let x = 2 * x as isize - mid;
            let z = 2 * z as isize - mid;
            x * x + z * z
        });
        spots.truncate(count);
    }
    let mid = (side - 1) as f32 / 2.0;
    spots
        .into_iter()
        .enumerate()
        .map(|(i, (x, z))| {
            let variation = |salt| {
                let mut h = (i as u32).wrapping_add(salt);
                h ^= h >> 16;
                h = h.wrapping_mul(0x7feb_352d);
                h ^= h >> 15;
                h = h.wrapping_mul(0x846c_a68b);
                h ^= h >> 16;
                (h & 0x00ff_ffff) as f32 / 16_777_216.0
            };
            let (yaw, scale, jitter) = if count == 1 {
                (0.0, 1.0, [0.0; 2])
            } else {
                (
                    variation(11) * std::f32::consts::TAU,
                    0.80 + 0.40 * variation(17),
                    [(variation(93) - 0.5) * 5.0, (variation(109) - 0.5) * 5.0],
                )
            };
            let (sin, cos) = yaw.sin_cos();
            Placement {
                offset: [
                    (x as f32 - mid) * SPACING + jitter[0],
                    -floor * scale,
                    (z as f32 - mid) * SPACING + jitter[1],
                    scale,
                ],
                rotation: [cos, sin, yaw, 0.0],
            }
        })
        .collect()
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Tier {
    pub range: [u32; 4],   // first tree, tree count, segments per tree, first job
    pub density: [u32; 4], // axial, radial, budgeted candidates, first candidate
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Draw {
    pub vertices: u32,
    pub instances: u32,
    pub first_vertex: u32,
    pub first_instance: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct ScheduleOutput {
    pub draws: [Draw; TIERS],
    pub joint_jobs: u32,
}

pub(crate) struct Plan {
    pub trees: Vec<Placement>,
    pub tiers: [Tier; TIERS],
    pub draws: [Draw; TIERS],
    pub frustum_trees: usize,
    pub scheduled_trees: usize,
    pub candidates: u32,
}

impl Plan {
    pub fn base_points(&self) -> u32 {
        self.tiers
            .iter()
            .map(|t| t.density[0] * t.density[1] * t.density[2])
            .sum()
    }

    pub fn near_candidates(&self) -> u32 {
        self.tiers[..3].iter().map(|t| t.density[2]).sum()
    }
}

pub(crate) fn plan(
    placements: &[Placement],
    camera: Camera,
    size: [u32; 2],
    bounds: [Vec3; 2],
    template_count: u32,
    settings: Settings,
) -> Plan {
    let [low, high] = bounds;
    let center = (low + high) * 0.5;
    let radius = (high - center).length();
    let planes = camera.planes(size[0], size[1]);
    let focal = size[1] as f32 / (2.0 * (FOV * 0.5).tan());
    let forward = camera.basis()[0];
    let mut buckets: [Vec<Placement>; TIERS] = std::array::from_fn(|_| Vec::new());
    for tree in placements {
        let p = tree.world(center);
        // Keep a small margin for point splats extending beyond the physical rings.
        if settings.culling
            && planes
                .iter()
                .any(|plane| plane.dot(p.extend(1.0)) < -radius * tree.scale() - 0.2)
        {
            continue;
        }
        let pixels =
            (high.y - low.y) * tree.scale() * focal / ((p - camera.eye).dot(forward).max(NEAR));
        let level = if (!settings.lod && settings.mode != Mode::DnaCompute) || pixels >= 360.0 {
            0
        } else if pixels >= 145.0 {
            1
        } else if pixels >= 67.0 {
            2
        } else if pixels >= 30.0 {
            3
        } else {
            4
        };
        buckets[level].push(*tree);
    }

    let frustum_trees: usize = buckets.iter().map(Vec::len).sum();
    let mut result = Plan {
        trees: Vec::with_capacity(frustum_trees),
        tiers: [Tier::zeroed(); TIERS],
        draws: [Draw::zeroed(); TIERS],
        frustum_trees,
        scheduled_trees: 0,
        candidates: 0,
    };
    let lod = [
        (template_count, settings.axis, settings.radial),
        (
            850,
            (settings.axis / 2).max(2),
            (settings.radial / 2).max(6),
        ),
        (
            320,
            (settings.axis / 3).max(2),
            (settings.radial / 3).max(4),
        ),
        (96, (settings.axis / 4).max(2), (settings.radial / 4).max(3)),
        (32, (settings.axis / 6).max(2), (settings.radial / 6).max(3)),
    ];
    let requested = if settings.lod { lod } else { [lod[0]; TIERS] };

    // Reserve proportional point shares when needed, with a larger share per nearby tree.
    let samples = |(limit, axis, radial): (u32, u32, u32)| {
        let radial = if settings.debug == 1 { 1 } else { radial };
        (limit.min(template_count), axis, radial)
    };
    let desired: [u64; TIERS] = std::array::from_fn(|i| {
        let (segments, axis, radial) = samples(requested[i]);
        buckets[i].len() as u64 * u64::from(segments * axis * radial)
    });
    let total: u64 = desired.iter().sum();
    let budget = u64::from(settings.point_budget());
    let max_jobs = if settings.mode == Mode::DnaCompute {
        MAX_JOBS.min(MAX_COMPUTE_JOBS)
    } else {
        MAX_JOBS
    };
    let mut allocated = 0;
    for (i, bucket) in buckets.iter().enumerate() {
        if bucket.is_empty() {
            continue;
        }
        let count = bucket.len() as u32;
        let (segments, axis, radial) = samples(requested[i]);
        let share = if total > budget {
            desired[i] * budget / total
        } else {
            desired[i]
        };
        let point_cost = u64::from(axis * radial);
        let available_jobs = (share / point_cost).min(max_jobs - allocated) as u32;
        let active_trees = count.min(available_jobs);
        if active_trees == 0 {
            continue;
        }
        let active_segments = segments.min(available_jobs / active_trees);
        let candidates = active_trees * active_segments;
        let first = result.candidates;
        result.tiers[i] = Tier {
            range: [
                result.trees.len() as u32,
                active_trees,
                active_segments,
                first,
            ],
            density: [axis, radial, candidates, first],
        };
        result.draws[i] = Draw {
            vertices: axis * radial * 6,
            instances: 0,
            first_vertex: 0,
            first_instance: first,
        };
        result
            .trees
            .extend_from_slice(&bucket[..active_trees as usize]);
        result.scheduled_trees += active_trees as usize;
        result.candidates += candidates;
        allocated += u64::from(candidates);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_stays_inside_the_point_and_job_budgets() {
        for count in COUNTS {
            let places = placements(count, -0.25);
            for lod in [false, true] {
                for debug in [0, 1, 2] {
                    let settings = Settings {
                        count,
                        lod,
                        debug,
                        ..Default::default()
                    };
                    let plan = plan(
                        &places,
                        Camera::overview(count),
                        [1280, 720],
                        [Vec3::new(-10.0, -0.25, -10.0), Vec3::new(10.0, 20.25, 10.0)],
                        1327,
                        settings,
                    );
                    assert!(plan.frustum_trees > 0);
                    assert!(plan.base_points() <= settings.point_budget());
                    assert!(u64::from(plan.candidates) <= MAX_COMPUTE_JOBS);
                    for pair in plan
                        .tiers
                        .iter()
                        .filter(|t| t.range[1] != 0)
                        .collect::<Vec<_>>()
                        .windows(2)
                    {
                        assert_eq!(pair[0].range[3] + pair[0].density[2], pair[1].range[3]);
                    }
                }
            }
        }
    }
}
