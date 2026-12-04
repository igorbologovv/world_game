//! Game-specific free camera controller: no dependency on the old terrain renderer.
use bevy::{input::mouse::MouseMotion, math::DVec3, prelude::*};
use world_core::runtime::{GridTransform, ReferenceFrames};

// Free camera only: precision inspection through orbital travel.
const SPEEDS: [f64; 9] = [10.0, 30.0, 100.0, 300.0, 1000.0, 3000.0, 10000.0, 30000.0, 100000.0];
const DEFAULT_SPEED: f64 = 300.0;
const BOOST: f64 = 5.0;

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
    if keys.just_pressed(KeyCode::KeyT) {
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
    let delta = mouse.read().map(|m| -m.delta).sum::<Vec2>();
    let dt = time.delta_secs_f64().min(0.1);
    let speed = controller.effective_speed();
    let input = DVec3::new(x, y, z);
    let target = position.transform.rotation.as_dquat() * input.normalize_or_zero() * speed;
    // Keep velocity in m/s (not displacement per frame). The damping is
    // independent of FPS. Release movement to brake immediately, and never
    // coast at rocket speed after reducing a gear or releasing Shift.
    let blend = 1.0 - (-14.0 * dt).exp();
    controller.translation_velocity = if input == DVec3::ZERO {
        DVec3::ZERO
    } else {
        controller.translation_velocity.clamp_length_max(speed).lerp(target, blend)
    };
    controller.rotation_velocity = controller
        .rotation_velocity
        .lerp(delta * (0.1 * dt as f32), 0.20);

    let (cell, local) = grid.translation_to_grid(controller.translation_velocity * dt);
    *position.cell += cell;
    position.transform.translation += local;
    let (yaw, pitch, _) = position.transform.rotation.to_euler(EulerRot::YXZ);
    position.transform.rotation = Quat::from_euler(
        EulerRot::YXZ,
        yaw + controller.rotation_velocity.x,
        (pitch + controller.rotation_velocity.y)
            .clamp(-std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2),
        0.0,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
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
