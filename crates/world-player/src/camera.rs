//! Game-specific free camera controller: no dependency on the old terrain renderer.
use bevy::{input::mouse::MouseMotion, math::DVec3, prelude::*};
use world_core::runtime::{GridTransform, ReferenceFrames};

// Free camera only: precision inspection through orbital travel.
const SPEEDS: [f64; 9] = [10.0, 30.0, 100.0, 300.0, 1000.0, 3000.0, 10000.0, 30000.0, 100000.0];
const DEFAULT_SPEED: f64 = 300.0;
const BOOST: f64 = 5.0;
const LOOK_SENSITIVITY: f32 = 0.0025;
const MAX_PITCH: f32 = std::f32::consts::FRAC_PI_2 - 0.005;

// Express the view in the local tangent frame of the planet, never in
// global Euler angles. The fallback retains heading when looking straight down.
fn view_heading(rotation: Quat, up: Vec3) -> (Vec3, f32) {
    let forward = rotation * Vec3::NEG_Z;
    let pitch = forward.dot(up).clamp(-1.0, 1.0).asin().clamp(-MAX_PITCH, MAX_PITCH);
    let tangent = forward - up * forward.dot(up);
    let heading = if tangent.length_squared() > 1e-8 {
        tangent.normalize()
    } else {
        let right = rotation * Vec3::X;
        up.cross(right).try_normalize().unwrap_or_else(|| {
            let axis = if up.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
            up.cross(axis).normalize()
        })
    };
    (heading, pitch)
}

fn level_view(up: Vec3, heading: Vec3, pitch: f32) -> Quat {
    let forward = heading * pitch.cos() + up * pitch.sin();
    Transform::IDENTITY.looking_to(forward, up).rotation
}

fn adjust_speed(speed: f64, step: isize) -> f64 {
    let index = SPEEDS.iter().position(|&s| s >= speed).unwrap_or(SPEEDS.len()-1);
    SPEEDS[(index as isize + step).clamp(0, SPEEDS.len() as isize - 1) as usize]
}

#[derive(Component)]
pub(super) struct DebugCameraController {
    pub enabled: bool,
    pub translation_speed: f64,
    pub translation_velocity: DVec3,
    pub rotation_velocity: Vec2,
    pub boost: bool,
}

impl Default for DebugCameraController {
    fn default() -> Self {
        Self {
            enabled: false,
            translation_speed: DEFAULT_SPEED,
            translation_velocity: DVec3::ZERO,
            rotation_velocity: Vec2::ZERO,
            boost: false,
        }
    }
}

impl DebugCameraController {
    pub(super) fn effective_speed(&self) -> f64 {
        self.translation_speed * if self.boost { BOOST } else { 1.0 }
    }
}

pub(super) fn camera_controller(
    frames: ReferenceFrames,
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mut mouse: MessageReader<MouseMotion>,
    mut cameras: Query<(Entity, GridTransform, &mut DebugCameraController)>,
) {
    let Ok((entity, mut position, mut controller)) = cameras.single_mut() else {
        return;
    };
    // Drain mouse events even outside free mode; don't inherit old movement
    // or an accumulated drag when entering the camera.
    let mut delta = mouse.read().map(|m| -m.delta).sum::<Vec2>();
    if keys.just_pressed(KeyCode::KeyT) {
        delta = Vec2::ZERO;
        controller.enabled = !controller.enabled;
        controller.translation_velocity = DVec3::ZERO;
        controller.rotation_velocity = Vec2::ZERO;
    }
    if !controller.enabled {
        controller.translation_velocity = DVec3::ZERO;
        controller.rotation_velocity = Vec2::ZERO;
        controller.boost = false;
        return;
    }
    let Some(grid) = frames.parent_frame(entity) else {
        return;
    };
    let step = keys.just_pressed(KeyCode::BracketRight) as isize
        - keys.just_pressed(KeyCode::BracketLeft) as isize;
    if step != 0 {
        controller.translation_speed = adjust_speed(controller.translation_speed, step);
    }
    if keys.just_pressed(KeyCode::Home) {
        controller.translation_speed = DEFAULT_SPEED;
    }
    controller.boost = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    let x = (keys.any_pressed([KeyCode::ArrowRight, KeyCode::KeyD]) as i32
        - keys.any_pressed([KeyCode::ArrowLeft, KeyCode::KeyA]) as i32) as f64;
    let y = (keys.any_pressed([KeyCode::PageUp, KeyCode::Space]) as i32
        - keys.any_pressed([KeyCode::PageDown, KeyCode::ControlLeft, KeyCode::ControlRight]) as i32) as f64;
    let z = (keys.any_pressed([KeyCode::ArrowDown, KeyCode::KeyS]) as i32
        - keys.any_pressed([KeyCode::ArrowUp, KeyCode::KeyW]) as i32) as f64;
    let dt = time.delta_secs_f64().min(0.1);
    let speed = controller.effective_speed();
    let eye = grid.grid_position_double(&position.cell, &position.transform);
    let Some(radial) = eye.try_normalize() else { return; };
    let up = radial.as_vec3();
    let (heading, pitch) = view_heading(position.transform.rotation, up);
    // Mouse deltas already represent motion since the previous frame.
    // No dt multiplier: the sensitivity is independent of frame rate.
    let heading = Quat::from_axis_angle(up, delta.x * LOOK_SENSITIVITY) * heading;
    let pitch = (pitch + delta.y * LOOK_SENSITIVITY).clamp(-MAX_PITCH, MAX_PITCH);
    let rotation = level_view(up, heading, pitch);
    let input = DVec3::new(x, y, z);
    // WASD follows the view; Space/Ctrl always moves radially, even when
    // looking straight down at the planet. No roll-dependent movement.
    let target = ((rotation * Vec3::X).as_dvec3() * x
        + radial * y + (rotation * Vec3::Z).as_dvec3() * z)
        .normalize_or_zero() * speed;
    // Keep velocity in m/s (not displacement per frame). The damping is
    // independent of FPS. Release movement to brake immediately, and never
    // coast at rocket speed after reducing a gear or releasing Shift.
    let blend = 1.0 - (-14.0 * dt).exp();
    controller.translation_velocity = if input == DVec3::ZERO {
        DVec3::ZERO
    } else {
        controller.translation_velocity.clamp_length_max(speed).lerp(target, blend)
    };
    controller.rotation_velocity = Vec2::ZERO;

    let next = eye + controller.translation_velocity * dt;
    let Some(next_radial) = next.try_normalize() else { return; };
    let next_up = next_radial.as_vec3();
    // Parallel-transport the heading as we fly across the sphere, retaining
    // the same local pitch without discontinuities at the poles.
    let transport = Quat::from_rotation_arc(up, next_up);
    let next_heading = transport * heading;
    let (cell, local) = grid.translation_to_grid(next);
    *position.cell = cell;
    position.transform.translation = local;
    position.transform.rotation = level_view(next_up, next_heading, pitch);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn horizon_is_level_for_arbitrary_planet_latitudes() {
        for up in [Vec3::X, Vec3::Y, Vec3::Z, Vec3::new(0.3, -0.8, 0.5).normalize()] {
            let axis = if up.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
            let heading = up.cross(axis).normalize();
            for pitch in [-MAX_PITCH, -0.7, 0.0, 0.8, MAX_PITCH] {
                let q = level_view(up, heading, pitch);
                assert!((q * Vec3::X).dot(up).abs() < 1e-4);
                let (h, p) = view_heading(q, up);
                assert!(h.dot(heading) > 0.999);
                assert!((p - pitch).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn rocket_speed_gears_are_bounded() {
        assert_eq!(adjust_speed(DEFAULT_SPEED, 1), 1000.0);
        assert_eq!(adjust_speed(DEFAULT_SPEED, -1), 100.0);
        assert_eq!(adjust_speed(DEFAULT_SPEED, 100), 100000.0);
        assert_eq!(adjust_speed(DEFAULT_SPEED, -100), 10.0);
        let mut c = DebugCameraController::default();
        c.boost = true;
        assert_eq!(c.effective_speed(), 1500.0);
    }
}
