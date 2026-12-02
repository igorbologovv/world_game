use igor_renderer::glam::{Mat4, Vec3};

pub(crate) const COUNTS: [usize; 5] = [1, 100, 1_000, 7_000, 10_000];
pub(crate) const NEAR: f32 = 0.10;
pub(crate) const FOV: f32 = 55.0 * std::f32::consts::PI / 180.0;
pub(crate) const SPACING: f32 = 24.0;
pub(crate) const BUDGETS: [u32; 5] = [500_000, 1_000_000, 2_000_000, 4_000_000, 8_000_000];
pub(crate) const SUN: Vec3 = Vec3::new(-0.49, 0.77, -0.405);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    Proc4,
    Dna,
}
impl Mode {
    pub const ALL: [Self; 2] = [Self::Proc4, Self::Dna];
    pub fn label(self) -> &'static str {
        match self {
            Self::Proc4 => "PROC4",
            Self::Dna => "DNA",
        }
    }
    pub fn next(self) -> Self {
        match self {
            Self::Proc4 => Self::Dna,
            Self::Dna => Self::Proc4,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Settings {
    pub mode: Mode,
    pub count: usize,
    pub lod: bool,
    pub shadows: bool,
    pub budget: usize,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: Mode::Dna,
            count: 1,
            lod: true,
            shadows: false,
            budget: 3,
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
}
#[derive(Clone, Copy)]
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
