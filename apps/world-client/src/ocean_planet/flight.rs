//! Free-flight inspection camera for the geography planet.
//!
//! The eye is the planet-fixed f64 position of [`OceanPlanetCamera`]; render
//! space stays centered on the camera. Heading and pitch are kept relative
//! to the local vertical, so the horizon stays level while the camera
//! travels around the planet.

use bevy::{
    input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit},
    light::Atmosphere,
    math::{DQuat, DVec2, DVec3},
    prelude::*,
};
use igor_renderer::planet_generation::{Planet, PlanetPoint};
use world_water::OceanPlanetCamera;

use super::{nadir_sun, Pose};

/// Speed per meter of height above the ground, per second, at unit scale.
const SPEED_PER_HEIGHT: f64 = 1.0;
/// Height that sets the slowest speed near the ground.
const MIN_SPEED_HEIGHT_M: f64 = 2.0;
/// Eye height kept above the bed or the sea surface.
const CLEARANCE_M: f64 = 1.7;
/// Highest eye radius in sea-level radii, inside the far plane.
const CEILING_RADII: f64 = 8.0;
/// Sample spacing of the finest streamed terrain, for the ground probe.
const GROUND_FOOTPRINT_M: f64 = 2.6;
const LOOK_RADIANS_PER_PIXEL: f64 = 0.0025;
const LOOK_RADIANS_PER_SECOND: f64 = 1.2;
/// Factor of one speed step, by wheel notch or key press.
const SPEED_STEP: f64 = 1.25;
const SPEED_SCALE_RANGE: [f64; 2] = [1.0 / 256.0, 64.0];
const BOOST: f64 = 5.0;
/// Rate at which the velocity follows the input, per second.
const RESPONSE: f64 = 10.0;

pub(super) const CONTROLS: &str =
    "WASD fly · E/Q up/down · right-drag or arrows look · wheel or +/− speed · Shift boost · R reset · F4 terrain view · F5 flow debug · [ ] inspection light";

/// Free-flight state and the provider that bounds it at the ground.
#[derive(Resource)]
pub(super) struct FreeFlight {
    planet: Planet,
    /// Manual factor on the height-proportional speed.
    pub speed_scale: f64,
    velocity: DVec3,
}

impl FreeFlight {
    pub(super) fn new(planet: Planet) -> Self {
        Self {
            planet,
            speed_scale: 1.0,
            velocity: DVec3::ZERO,
        }
    }

    /// Radius of the bed, or of the sea surface over the ocean, under a direction.
    fn ground_radius(&self, direction: DVec3) -> f64 {
        let radius = self.planet.sea_level_radius_m();
        let Some(point) =
            PlanetPoint::from_cartesian(igor_renderer::glam::DVec3::from_array(direction.to_array()))
        else {
            return radius;
        };
        let surface = self.planet.sample_terrain(point, GROUND_FOOTPRINT_M).surface;
        let height = if surface.marine {
            surface.bed_elevation_m.max(0.0)
        } else {
            surface.bed_elevation_m
        };
        radius + height
    }
}

/// Heading and pitch relative to the local vertical.
#[derive(Clone, Copy, Debug)]
struct Attitude {
    /// Unit vector tangent to the sphere along the horizontal view direction.
    heading: DVec3,
    /// Elevation of the view direction above the horizon, in radians.
    pitch: f64,
}

impl Attitude {
    /// The attitude of an orthonormal camera frame. A camera looking
    /// straight up or down takes its heading from its up vector.
    fn of(radial: DVec3, forward: DVec3, up: DVec3) -> Self {
        let vertical = forward.dot(radial);
        let pitch = vertical.atan2((forward - radial * vertical).length());
        let (sin, cos) = pitch.sin_cos();
        Self {
            heading: tangent(radial, forward * cos - up * sin),
            pitch,
        }
    }

    /// Camera forward and up at a radial direction, with the heading carried
    /// along the shortest path from where it was set.
    fn frame(self, radial: DVec3) -> (DVec3, DVec3) {
        let heading = tangent(radial, self.heading);
        let (sin, cos) = self.pitch.sin_cos();
        (heading * cos + radial * sin, radial * cos - heading * sin)
    }

    fn turned(self, radial: DVec3, yaw: f64, pitch: f64) -> Self {
        Self {
            heading: tangent(radial, DQuat::from_axis_angle(radial, -yaw) * self.heading),
            pitch: (self.pitch + pitch).clamp(-std::f64::consts::FRAC_PI_2, std::f64::consts::FRAC_PI_2),
        }
    }
}

/// The unit tangent at `radial` nearest to `vector`.
fn tangent(radial: DVec3, vector: DVec3) -> DVec3 {
    (vector - radial * vector.dot(radial)).normalize_or(radial.any_orthonormal_vector())
}

/// One frame of input.
#[derive(Clone, Copy, Default)]
struct Steering {
    /// Right, up and forward thrust in [-1, 1].
    thrust: DVec3,
    /// Yaw to the right and pitch up, in radians.
    look: DVec2,
    boost: bool,
}

/// Advance the eye, attitude and velocity by one frame. The speed follows
/// the height above the ground, and the eye stays between the ground
/// clearance and the ceiling.
fn advance(
    eye: DVec3,
    attitude: Attitude,
    velocity: DVec3,
    steering: Steering,
    speed_scale: f64,
    ground: f64,
    dt: f64,
) -> (DVec3, Attitude, DVec3) {
    let radial = eye.normalize();
    let attitude = attitude.turned(radial, steering.look.x, steering.look.y);
    let (forward, up) = attitude.frame(radial);
    let right = forward.cross(up);
    let height = (eye.length() - ground).max(MIN_SPEED_HEIGHT_M);
    let speed = SPEED_PER_HEIGHT * height * speed_scale * if steering.boost { BOOST } else { 1.0 };
    let thrust = right * steering.thrust.x + radial * steering.thrust.y + forward * steering.thrust.z;
    let target = thrust.clamp_length_max(1.0) * speed;
    let mut velocity = velocity + (target - velocity) * (1.0 - (-RESPONSE * dt).exp());
    let mut eye = eye + velocity * dt;
    let floor = ground + CLEARANCE_M;
    let ceiling = CEILING_RADII * ground;
    let distance = eye.length();
    if distance < floor || distance > ceiling {
        let radial = eye / distance;
        eye = radial * distance.clamp(floor, ceiling);
        // Stop moving through the bound, keep gliding along it.
        velocity -= radial * velocity.dot(radial);
    }
    (eye, attitude, velocity)
}

fn axis(keys: &ButtonInput<KeyCode>, positive: &[KeyCode], negative: &[KeyCode]) -> f64 {
    f64::from(u8::from(keys.any_pressed(positive.iter().copied())))
        - f64::from(u8::from(keys.any_pressed(negative.iter().copied())))
}

/// Fly the camera from keyboard and mouse input.
pub(super) fn fly(
    keys: Res<ButtonInput<KeyCode>>,
    buttons: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    time: Res<Time>,
    mut flight: ResMut<FreeFlight>,
    camera: Single<(&mut OceanPlanetCamera, &mut Transform)>,
    mut atmosphere: Single<&mut Transform, (With<Atmosphere>, Without<OceanPlanetCamera>)>,
    mut sun: Single<
        &mut Transform,
        (
            With<DirectionalLight>,
            Without<Atmosphere>,
            Without<OceanPlanetCamera>,
        ),
    >,
) {
    let notches = match scroll.unit {
        MouseScrollUnit::Line => f64::from(scroll.delta.y),
        MouseScrollUnit::Pixel => f64::from(scroll.delta.y) / 40.0,
    } + f64::from(u8::from(keys.any_just_pressed([KeyCode::Equal, KeyCode::NumpadAdd])))
        - f64::from(u8::from(keys.any_just_pressed([KeyCode::Minus, KeyCode::NumpadSubtract])));
    if notches != 0.0 {
        flight.speed_scale = (flight.speed_scale * SPEED_STEP.powf(notches))
            .clamp(SPEED_SCALE_RANGE[0], SPEED_SCALE_RANGE[1]);
        info!("Flight speed ×{:.3} of height per second", flight.speed_scale * SPEED_PER_HEIGHT);
    }
    let dt = time.delta_secs_f64();
    let mut look = DVec2::new(
        axis(&keys, &[KeyCode::ArrowRight], &[KeyCode::ArrowLeft]),
        axis(&keys, &[KeyCode::ArrowUp], &[KeyCode::ArrowDown]),
    ) * LOOK_RADIANS_PER_SECOND
        * dt;
    if buttons.pressed(MouseButton::Right) {
        look += DVec2::new(f64::from(motion.delta.x), -f64::from(motion.delta.y)) * LOOK_RADIANS_PER_PIXEL;
    }
    let steering = Steering {
        thrust: DVec3::new(
            axis(&keys, &[KeyCode::KeyD], &[KeyCode::KeyA]),
            axis(&keys, &[KeyCode::KeyE, KeyCode::Space], &[KeyCode::KeyQ, KeyCode::ControlLeft]),
            axis(&keys, &[KeyCode::KeyW], &[KeyCode::KeyS]),
        ),
        look,
        boost: keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]),
    };
    if steering.thrust == DVec3::ZERO && look == DVec2::ZERO && flight.velocity.length_squared() < 1e-6 {
        flight.velocity = DVec3::ZERO;
        return;
    }
    let (mut planet_eye, mut transform) = camera.into_inner();
    let eye = &mut planet_eye.0;
    let radial = eye.normalize();
    let attitude = Attitude::of(
        radial,
        transform.forward().as_vec3().as_dvec3(),
        transform.up().as_vec3().as_dvec3(),
    );
    let ground = flight.ground_radius(radial);
    let (next, attitude, velocity) =
        advance(*eye, attitude, flight.velocity, steering, flight.speed_scale, ground, dt);
    flight.velocity = velocity;
    let (forward, up) = attitude.frame(next.normalize());
    *eye = next;
    *transform = Transform::IDENTITY.looking_to(forward.as_vec3(), up.as_vec3());
    atmosphere.translation = -next.as_vec3();
    **sun = nadir_sun(next);
}

/// Return to the launch view.
pub(super) fn reset(keys: Res<ButtonInput<KeyCode>>, mut pose: ResMut<Pose>, mut flight: ResMut<FreeFlight>) {
    if keys.just_pressed(KeyCode::KeyR) {
        pose.set_changed();
        flight.velocity = DVec3::ZERO;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RADIUS: f64 = 3_389_500.0;

    fn steady(eye: DVec3, attitude: Attitude, steering: Steering, ground: f64, seconds: f64) -> (DVec3, Attitude) {
        let (mut eye, mut attitude, mut velocity) = (eye, attitude, DVec3::ZERO);
        let dt = 1.0 / 60.0;
        for _ in 0..(seconds / dt) as usize {
            (eye, attitude, velocity) = advance(eye, attitude, velocity, steering, 1.0, ground, dt);
        }
        (eye, attitude)
    }

    #[test]
    fn attitude_round_trips_every_pitch_including_straight_down() {
        let radial = DVec3::new(0.3, 0.8, -0.52).normalize();
        let north = tangent(radial, DVec3::Y);
        for pitch in [-90.0_f64, -89.0, -18.0, 0.0, 45.0, 90.0] {
            let attitude = Attitude { heading: north, pitch: pitch.to_radians() };
            let (forward, up) = attitude.frame(radial);
            assert!((forward.length() - 1.0).abs() < 1e-12 && forward.dot(up).abs() < 1e-12);
            let back = Attitude::of(radial, forward, up);
            assert!((back.pitch - attitude.pitch).abs() < 1e-9, "{pitch}");
            assert!(back.heading.angle_between(north) < 1e-6, "{pitch}");
        }
        // Looking down, yaw turns the picture around the nadir and pitch stops at the vertical.
        let down = Attitude { heading: north, pitch: -std::f64::consts::FRAC_PI_2 };
        let turned = down.turned(radial, 0.5, -1.0);
        assert!((turned.pitch + std::f64::consts::FRAC_PI_2).abs() < 1e-12);
        assert!((turned.heading.angle_between(north) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn speed_follows_height_and_the_ground_and_ceiling_bound_the_eye() {
        let radial = DVec3::Z;
        let level = Attitude { heading: DVec3::X, pitch: 0.0 };
        let forward = Steering { thrust: DVec3::Z, ..default() };
        for height in [10.0, 1_000.0, 100_000.0] {
            let eye = radial * (RADIUS + height);
            let (moved, _) = steady(eye, level, forward, RADIUS, 2.0);
            // About one height per second once the response settles.
            let travelled = moved.angle_between(eye) * RADIUS;
            assert!(travelled > 1.2 * height && travelled < 2.2 * height, "{height}: {travelled}");
        }
        // Descending from orbit reaches the ground clearance, and stops there.
        let down = Steering { thrust: DVec3::NEG_Y, ..default() };
        let (landed, _) = steady(radial * (RADIUS + 6_500_000.0), level, down, RADIUS + 500.0, 25.0);
        assert!((landed.length() - (RADIUS + 500.0 + CLEARANCE_M)).abs() < 1e-6);
        let up = Steering { thrust: DVec3::Y, boost: true, ..default() };
        let (high, _) = steady(landed, level, up, RADIUS, 30.0);
        assert!((high.length() - CEILING_RADII * RADIUS).abs() < 1e-3);
    }

    #[test]
    fn travel_around_the_planet_keeps_the_horizon_level() {
        let eye = DVec3::Z * (RADIUS + 3_000.0);
        let attitude = Attitude { heading: DVec3::Y, pitch: 0.0 };
        let steering = Steering { thrust: DVec3::Z, boost: true, ..default() };
        let mut state = (eye, attitude, DVec3::ZERO);
        let mut travelled = 0.0;
        while travelled < std::f64::consts::PI {
            let previous = state.0;
            state = advance(state.0, state.1, state.2, steering, 64.0, RADIUS, 1.0 / 60.0);
            travelled += previous.angle_between(state.0);
            let radial = state.0.normalize();
            let (forward, up) = state.1.frame(radial);
            // No roll: the camera's right vector stays horizontal.
            assert!(forward.cross(up).dot(radial).abs() < 1e-9);
            assert!(state.0.length() > RADIUS + CLEARANCE_M);
        }
        // Over the far side of the planet, along the starting great circle.
        assert!(state.0.normalize().dot(DVec3::X).abs() < 1e-6);
    }
}
