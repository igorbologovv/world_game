use crate::camera::DebugCameraController;
use bevy::{
    input::mouse::{MouseMotion, MouseScrollUnit, MouseWheel},
    math::{DQuat, DVec3},
    prelude::*,
    window::{CursorOptions, PrimaryWindow},
};
use world_core::{
    coordinates::terrain_aligned_direction,
    planet::{ExplorerSpawn, MAX_HEIGHT, RADIUS},
    runtime::{GridTransform, ReferenceFrames, WorldCamera},
    SurfaceHeights, WaterSample,
};

use crate::trip::{TravelSpeed, TripPanelInput};
use crate::startup::{Phase, StartupFlow};

const MIN_SLOPE_PACE: f64 = 0.15;
const CAMERA_DISTANCE: f64 = 30.0;
const CAMERA_HEIGHT: f64 = 55.0;
const CAMERA_FOCUS_AHEAD: f64 = 37.0;
const GLOBE_RADIUS_MULTIPLIER: f64 = 3.2;
const GLOBE_DRAG_ZOOM: f64 = 0.82;
const POV_EYE_HEIGHT: f64 = 2.2;
const POV_FAR_PLANE: f32 = 8_000.0;
const MAX_LOOK_PITCH: f64 = 1.48;
const LOOK_SENSITIVITY: f64 = 0.003;
const WALK_SPEED: f64 = 5.5;
const WADING_LIMIT: f64 = 1.15;
const SWIM_SPEED: f64 = 2.15;
const SPRINT_MULTIPLIER: f64 = 2.2;
const FLIGHT_SPEED: f64 = 32.0;
const FLIGHT_CLIMB_SPEED: f64 = 14.0;
const TAKEOFF_CLEARANCE: f64 = 16.0;
const FLIGHT_GROUND_CLEARANCE: f64 = 2.0;
const FLIGHT_WATER_CLEARANCE: f64 = 10.0;
const FLIGHT_CEILING: f64 = MAX_HEIGHT + 3_000.0;
const THIRD_PERSON_PITCH_MIN: f64 = -1.05;
const THIRD_PERSON_PITCH_MAX: f64 = 0.50;
const POV_FOV: f32 = std::f32::consts::FRAC_PI_3;
const MAP_FOV: f32 = std::f32::consts::FRAC_PI_4;

#[derive(Resource)]
pub(super) struct MapView {
    zoom: f64,
    target_zoom: f64,
    globe_center: Option<DVec3>,
    first_person: Option<FirstPersonView>,
    camera_pitch: f64,
}

impl Default for MapView {
    fn default() -> Self {
        Self {
            zoom: 0.0,
            target_zoom: 0.0,
            globe_center: None,
            first_person: None,
            camera_pitch: -0.27,
        }
    }
}

impl MapView {
    pub(super) fn at_spawn(
        player: &Player,
        first_person: bool,
    ) -> (Self, (DVec3, Quat), WorldCamera) {
        let mut map = Self::default();
        if first_person {
            let mut view = FirstPersonView::new(player.facing);
            let pose = view.pose(player);
            map.first_person = Some(view);
            (map, pose, WorldCamera::FirstPerson)
        } else {
            let pose = player.camera_pose(map.altitude(1.0), &map);
            (map, pose, WorldCamera::Map)
        }
    }

    fn altitude(&self, aspect: f64) -> f64 {
        let half_fov = std::f64::consts::FRAC_PI_8;
        let width = aspect.clamp(0.25, 1.0);
        let narrow_axis = (half_fov.tan() * width).atan();
        let fit_distance = (RADIUS + MAX_HEIGHT) * 1.1 / narrow_axis.sin();
        let max_altitude = fit_distance.max(RADIUS * GLOBE_RADIUS_MULTIPLIER) - RADIUS;
        // Pull back sooner in narrow windows to keep nearby landmarks in view.
        let local_height = CAMERA_HEIGHT * (1.4 / aspect.max(0.25)).max(1.0);
        local_height * (max_altitude / local_height).powf(self.zoom)
    }

    fn globe_blend(&self) -> f64 {
        let t = ((self.zoom - 0.5) / 0.32).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    fn rotate_globe(&mut self, center: DVec3, drag: Vec2) {
        let longitude = center.z.atan2(center.x) - f64::from(drag.x) * 0.005;
        let latitude = (center.y.asin() + f64::from(drag.y) * 0.005).clamp(-1.55, 1.55);
        let (lat_sin, lat_cos) = latitude.sin_cos();
        let (lon_sin, lon_cos) = longitude.sin_cos();
        self.globe_center = Some(DVec3::new(lat_cos * lon_cos, lat_sin, lat_cos * lon_sin));
    }
}

struct FirstPersonView {
    heading: DVec3,
    pitch: f64,
}

impl FirstPersonView {
    fn new(heading: DVec3) -> Self {
        Self {
            heading,
            pitch: -0.10,
        }
    }

    fn look(&mut self, up: DVec3, drag: Vec2) {
        let heading = tangent(self.heading, up);
        self.heading = DQuat::from_axis_angle(up, -f64::from(drag.x) * LOOK_SENSITIVITY) * heading;
        self.pitch = (self.pitch - f64::from(drag.y) * LOOK_SENSITIVITY)
            .clamp(-MAX_LOOK_PITCH, MAX_LOOK_PITCH);
    }

    fn pose(&mut self, player: &Player) -> (DVec3, Quat) {
        self.heading = tangent(self.heading, player.up);
        let (rise, forward) = self.pitch.sin_cos();
        let direction = self.heading * forward + player.up * rise;
        let position = player.up * (RADIUS + player.height + POV_EYE_HEIGHT);
        let rotation = Transform::IDENTITY
            .looking_to(direction.as_vec3(), player.up.as_vec3())
            .rotation;
        (position, rotation)
    }
}

struct Flight {
    can_land: bool,
}

#[derive(Component)]
pub(super) struct Player {
    up: DVec3,
    forward: DVec3,
    facing: DVec3,
    destination: Option<DVec3>,
    route_blocked: bool,
    terrain_pace: f64,
    height: f64,
    grounded: bool,
    water_depth: f64,
    flight: Option<Flight>,
    walk_phase: f32,
    moving: bool,
}

impl Player {
    pub(super) fn new(spawn: ExplorerSpawn) -> Self {
        let up = terrain_aligned_direction(spawn.direction);
        let forward = tangent(terrain_aligned_direction(spawn.look_at), up);
        Self {
            up,
            forward,
            facing: forward,
            destination: None,
            route_blocked: false,
            terrain_pace: 1.0,
            height: spawn.elevation,
            grounded: false,
            water_depth: 0.0,
            flight: None,
            walk_phase: 0.0,
            moving: false,
        }
    }

    fn teleport(&mut self, up: DVec3, ground: f64, water: Option<WaterSample>) {
        let heading = DQuat::from_rotation_arc(self.up, up) * self.forward;
        self.up = up;
        self.forward = tangent(heading, up);
        self.facing = self.forward;
        self.destination = None;
        self.route_blocked = false;
        self.terrain_pace = 1.0;
        self.walk_phase = 0.0;
        self.moving = false;
        self.water_depth = 0.0;
        self.grounded = wadeable(water);
        self.flight = (!self.grounded).then_some(Flight { can_land: false });
        self.height = water
            .filter(|_| !self.grounded)
            .map_or(ground, |water| water.elevation + FLIGHT_WATER_CLEARANCE);
    }

    fn toggle_flight(&mut self, ground: f64, water: Option<WaterSample>) {
        let can_land = wadeable(water);
        if self.flight.is_some() {
            if can_land {
                self.height = ground;
                self.grounded = true;
                self.flight = None;
            }
        } else {
            self.destination = None;
            self.route_blocked = false;
            let surface = water.map_or(ground, |water| water.elevation);
            self.height = self.height.max(surface + TAKEOFF_CLEARANCE);
            self.grounded = false;
            self.water_depth = 0.0;
            self.flight = Some(Flight { can_land });
        }
    }

    fn fly(
        &mut self,
        direction: DVec3,
        distance: f64,
        climb: f64,
        ground_at: impl Fn(DVec3) -> f64,
        water_at: impl Fn(DVec3, f64) -> Option<WaterSample>,
    ) {
        let Some(flight) = &mut self.flight else {
            return;
        };
        if direction != DVec3::ZERO && distance > 0.0 {
            self.up = (self.up + direction * (distance / (RADIUS + self.height))).normalize();
            self.forward = tangent(self.forward, self.up);
            self.facing = tangent(direction, self.up);
        }
        let ground = ground_at(self.up);
        let water = water_at(self.up, ground);
        flight.can_land = wadeable(water);
        let floor = water.map_or(ground + FLIGHT_GROUND_CLEARANCE, |water| {
            water.elevation + FLIGHT_WATER_CLEARANCE
        });
        self.height = (self.height + climb).clamp(floor.min(FLIGHT_CEILING), FLIGHT_CEILING);
    }

    fn settle_on_surface(&mut self, ground: f64, water: Option<WaterSample>, dt: f64) {
        self.water_depth = water.map_or(0.0, |water| water.depth);
        if self.water_depth <= WADING_LIMIT {
            self.height = ground;
            return;
        }
        let water = water.unwrap();
        let bob = 0.035 * self.walk_phase.sin() as f64;
        let target = (water.elevation - 1.82 + bob).max(ground);
        let blend = 1.0 - (-8.0 * dt).exp();
        // Keep the explorer's head above water when entering a steep drop.
        self.height = (self.height + (target - self.height) * blend)
            .max(water.elevation - POV_EYE_HEIGHT + 0.15)
            .max(ground);
    }

    pub(super) fn trip(&self) -> Option<(f64, bool, f64)> {
        self.destination.map(|target| {
            (
                self.distance_to(target),
                self.route_blocked,
                self.terrain_pace,
            )
        })
    }

    /// Move by small tangent steps so narrow shoals and steep banks are sampled.
    fn walk_direction(
        &mut self,
        direction: DVec3,
        distance: f64,
        ground_at: impl Fn(DVec3) -> f64,
        water_at: impl Fn(DVec3, f64) -> Option<WaterSample>,
    ) {
        if !self.grounded || distance <= 0.0 || direction == DVec3::ZERO {
            return;
        }
        self.destination = None;
        self.route_blocked = false;
        let mut remaining = distance;
        let mut ground = ground_at(self.up);
        while remaining > 0.0 {
            let tangent_direction = tangent(direction, self.up);
            let probe = remaining.min(1.5);
            let next_up =
                (self.up + tangent_direction * (probe / (RADIUS + self.height))).normalize();
            let ahead = ground_at(next_up);
            let water = water_at(next_up, ahead);
            let depth = water.map_or(0.0, |water| water.depth);
            let slope = (ahead - ground) / probe;
            let traction = if depth > WADING_LIMIT {
                1.0
            } else {
                slope.hypot(1.0).recip().max(MIN_SLOPE_PACE)
            };
            let pace = traction * wading_pace(depth);
            let step = (probe * pace).min(remaining);
            let next_up =
                (self.up + tangent_direction * (step / (RADIUS + self.height))).normalize();
            let next_height = if step >= probe {
                ahead
            } else {
                ground_at(next_up)
            };
            self.up = next_up;
            self.facing = tangent(tangent_direction, next_up);
            self.walk_phase = (self.walk_phase + step as f32 * 4.0) % std::f32::consts::TAU;
            self.moving = true;
            ground = next_height;
            remaining -= probe;
        }
    }

    fn distance_to(&self, target: DVec3) -> f64 {
        self.up.angle_between(target) * (RADIUS + self.height)
    }

    fn advance(
        &mut self,
        mut budget: f64,
        mut ground: f64,
        ground_at: impl Fn(DVec3) -> f64,
        water_at: impl Fn(DVec3, f64) -> Option<WaterSample>,
    ) {
        let Some(target) = self.destination.filter(|_| !self.route_blocked) else {
            return;
        };
        while budget > 0.0 {
            let distance = self.distance_to(target);
            if distance < 0.35 {
                self.destination = None;
                break;
            }
            let radius = RADIUS + self.height;
            let offset = target - self.up * target.dot(self.up);
            let direction = offset.try_normalize().unwrap_or(self.forward);
            let probe = distance.min(2.0);
            let ahead_up = (self.up + direction * (probe / radius)).normalize();
            let ahead = ground_at(ahead_up);
            let water = water_at(ahead_up, ahead);
            if !wadeable(water) {
                self.route_blocked = true;
                break;
            }
            let slope = (ahead - ground) / probe;
            self.terrain_pace = slope.hypot(1.0).recip().max(MIN_SLOPE_PACE)
                * wading_pace(water.map_or(0.0, |water| water.depth));
            let step = (budget * self.terrain_pace).min(probe);
            let (next_up, next_height) = if step == probe {
                (ahead_up, ahead)
            } else {
                let up = (self.up + direction * (step / radius)).normalize();
                (up, ground_at(up))
            };
            if step != probe && !wadeable(water_at(next_up, next_height)) {
                self.route_blocked = true;
                break;
            }
            self.up = next_up;
            self.height = next_height;
            self.forward = tangent(self.forward, next_up);
            self.facing = tangent(direction, next_up);
            self.walk_phase = (self.walk_phase + step as f32 * 4.0) % std::f32::consts::TAU;
            self.moving = true;
            ground = next_height;
            budget -= step / self.terrain_pace;
        }
    }

    pub(super) fn camera_pose(&self, eye_height: f64, map: &MapView) -> (DVec3, Quat) {
        let globe = map.globe_blend();
        let globe_center = map.globe_center.unwrap_or(self.up);
        let orbit = DQuat::IDENTITY.slerp(DQuat::from_rotation_arc(self.up, globe_center), globe);
        let radial = orbit * self.up;
        let pitch = map.camera_pitch * (1.0 - globe);
        let camera_back = self.forward * pitch.cos() + self.up * pitch.sin();
        let position = radial * (RADIUS + self.height * (1.0 - globe) + eye_height)
            - camera_back * (CAMERA_DISTANCE * (1.0 - globe));
        let focus = (self.up * (RADIUS + self.height + 1.5) + self.forward * CAMERA_FOCUS_AHEAD)
            * (1.0 - globe);
        let north = (DVec3::Y - radial * radial.y)
            .try_normalize()
            .unwrap_or(DVec3::Z);
        let up = self.up.lerp(north, globe);
        let rotation = Transform::IDENTITY
            .looking_to((focus - position).as_vec3(), up.as_vec3())
            .rotation;
        (position, rotation)
    }
}

#[derive(Component)]
pub(super) struct Boot(f32);

#[derive(Component)]
pub(super) struct Destination;

pub(super) fn spawn_model(
    children: &mut bevy::ecs::relationship::RelatedSpawnerCommands<'_, ChildOf>,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
) {
    let coat = materials.add(StandardMaterial {
        base_color: Color::srgb(0.92, 0.30, 0.09),
        unlit: true,
        ..default()
    });
    let helmet = materials.add(StandardMaterial {
        base_color: Color::srgb(0.96, 0.86, 0.53),
        unlit: true,
        ..default()
    });
    let gear = materials.add(StandardMaterial {
        base_color: Color::srgb(0.13, 0.18, 0.23),
        unlit: true,
        ..default()
    });
    let body = meshes.add(Capsule3d::new(0.37, 0.65));
    let head = meshes.add(Sphere::new(0.30));
    let boot = meshes.add(Cuboid::new(0.30, 0.60, 0.40));
    let backpack = meshes.add(Cuboid::new(0.51, 0.60, 0.28));
    for (mesh, material, location) in [
        (body, coat, Vec3::new(0.0, 1.11, 0.0)),
        (head, helmet, Vec3::new(0.0, 1.93, -0.04)),
        (backpack, gear.clone(), Vec3::new(0.0, 1.22, 0.35)),
    ] {
        children.spawn((
            Mesh3d(mesh),
            MeshMaterial3d(material),
            Transform::from_translation(location),
        ));
    }
    for side in [-1.0, 1.0] {
        children.spawn((
            Boot(side),
            Mesh3d(boot.clone()),
            MeshMaterial3d(gear.clone()),
            Transform::from_xyz(0.19 * side, 0.30, 0.0),
        ));
    }
}

pub(super) fn walk(
    settlement: Res<world_core::runtime::SettlementMode>,
    (mut startup, startup_panel): (
        ResMut<StartupFlow>,
        Query<&bevy::picking::hover::Hovered, With<crate::startup::StartupPanel>>,
    ),
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut wheel: MessageReader<MouseWheel>,
    mut motion: MessageReader<MouseMotion>,
    mut map: ResMut<MapView>,
    time: Res<Time>,
    frames: ReferenceFrames,
    surface: Res<SurfaceHeights>,
    speed: Res<TravelSpeed>,
    trip_panel: Query<&bevy::picking::hover::Hovered, With<TripPanelInput>>,
    mut windows: Query<(&mut Window, &mut CursorOptions), With<PrimaryWindow>>,
    mut avatars: Query<
        (GridTransform, &mut Player, &mut Visibility),
        (Without<DebugCameraController>, Without<Destination>),
    >,
    mut cameras: Query<
        (
            Entity,
            GridTransform,
            &mut DebugCameraController,
            &Camera,
            &GlobalTransform,
            &mut Projection,
            &mut WorldCamera,
        ),
        (Without<Player>, Without<Destination>),
    >,
    mut markers: Query<
        (GridTransform, &mut Visibility),
        (
            With<Destination>,
            Without<Player>,
            Without<DebugCameraController>,
        ),
    >,
) {
    if settlement.active {
        return;
    }
    let Ok((camera_entity, mut camera, mut debug, view, camera_global, mut projection, mut mode)) =
        cameras.single_mut()
    else {
        return;
    };
    let Ok((mut avatar, mut player, mut visibility)) = avatars.single_mut() else {
        return;
    };
    let Ok((mut marker, mut marker_visibility)) = markers.single_mut() else {
        return;
    };
    let scroll = wheel
        .read()
        .map(|event| match event.unit {
            MouseScrollUnit::Line => f64::from(event.y),
            MouseScrollUnit::Pixel => f64::from(event.y) / 60.0,
        })
        .sum::<f64>();
    let drag: Vec2 = motion.read().map(|event| event.delta).sum();
    let Ok((window, mut cursor_options)) = windows.single_mut() else {
        return;
    };
    if startup.phase != Phase::Playing {
        cursor_options.visible = true;
        *visibility = Visibility::Hidden;
        *marker_visibility = Visibility::Hidden;
        debug.enabled = false;
        if startup.phase == Phase::MainMenu {
            return;
        }
        if keys.just_pressed(KeyCode::Escape) {
            startup.back();
            return;
        }
        let Some(frame) = frames.parent_frame(camera_entity) else {
            return;
        };
        if startup.center.is_none() {
            startup.center = Some(player.up);
            map.first_person = None;
            map.zoom = 1.0;
            map.target_zoom = 1.0;
        }
        let mut center = startup.center.unwrap_or(player.up);
        let aspect = f64::from(window.width()) / f64::from(window.height().max(1.0));
        if mouse.pressed(MouseButton::Right) && drag != Vec2::ZERO {
            map.globe_center = Some(center);
            let sensitivity = (map.altitude(aspect) / RADIUS).clamp(0.00001, 1.0);
            map.rotate_globe(center, drag * sensitivity as f32);
            center = map.globe_center.unwrap_or(center);
        }
        // Only pick against a map camera that has already been positioned.
        if startup.map_ready
            && mouse.just_pressed(MouseButton::Left)
            && startup_panel.iter().all(|hovered| !hovered.get())
        {
            let ray = window.cursor_position()
                .and_then(|cursor| view.viewport_to_world(camera_global, cursor).ok());
            let hit = ray.and_then(|ray| {
                let origin = frame.grid_position_double(&camera.cell, &camera.transform)
                    + (ray.origin - camera_global.translation()).as_dvec3();
                pick_surface(origin, ray.direction.as_dvec3(), |up| {
                    let ground = surface.sample(up).unwrap_or(0.0);
                    surface.water_at(up, ground).map_or(ground, |water| water.elevation)
                })
            });
            startup.selected = hit.and_then(|(up, _)| {
                center = up;
                let ground = surface.sample(up)?;
                suitable_spawn(ground, surface.water_at(up, ground)).then_some((up, ground))
            });
            startup.status = if startup.selected.is_some() {
                "Location selected. Confirm to enter the world.".into()
            } else {
                "Choose dry land on the planet.".into()
            };
        }
        startup.center = Some(center);
        if startup.confirm || keys.just_pressed(KeyCode::Enter) {
            startup.confirm = false;
            if let Some((up, ground)) = startup.selected {
                player.teleport(up, ground, None);
                let (cell, translation) = frame.translation_to_grid(up * (RADIUS + ground + 0.38));
                *avatar.cell = cell;
                avatar.transform.translation = translation;
                avatar.transform.look_to(player.facing.as_vec3(), up.as_vec3());
                *map = MapView::default();
                map.first_person = Some(FirstPersonView::new(player.facing));
                let (position, rotation) = map.first_person.as_mut().unwrap().pose(&player);
                let (cell, translation) = frame.translation_to_grid(position);
                *camera.cell = cell;
                camera.transform.translation = translation;
                camera.transform.rotation = rotation;
                mode.set_if_neq(WorldCamera::FirstPerson);
                set_fov(&mut projection, POV_FOV);
                set_clip_planes(&mut projection, 0.05, POV_FAR_PLANE);
                startup.phase = Phase::Playing;
                return;
            }
        }
        map.target_zoom = (map.target_zoom - scroll * 0.10).clamp(0.0, 1.0);
        let ease = 1.0 - (-18.0 * time.delta_secs_f64()).exp();
        map.zoom += (map.target_zoom - map.zoom) * ease;
        let altitude = map.altitude(aspect);
        let ground = surface.sample(center).unwrap_or(0.0);
        let top = surface.water_at(center, ground).map_or(ground, |water| water.elevation);
        let position = center * (RADIUS + top + altitude);
        let north = (DVec3::Y - center * center.y).try_normalize().unwrap_or(DVec3::Z);
        let rotation = Transform::IDENTITY
            .looking_to(-center.as_vec3(), north.as_vec3()).rotation;
        let (cell, translation) = frame.translation_to_grid(position);
        *camera.cell = cell;
        camera.transform.translation = translation;
        camera.transform.rotation = rotation;
        mode.set_if_neq(WorldCamera::Map);
        set_fov(&mut projection, MAP_FOV);
        set_clip_planes(&mut projection, map_near_plane(altitude), (RADIUS * 20.0) as f32);
        if let Some((up, ground)) = startup.selected {
            let scale = (altitude / 100.0).max(1.0);
            let (cell, translation) = frame.translation_to_grid(
                up * (RADIUS + ground + scale * 0.75),
            );
            *marker.cell = cell;
            marker.transform.translation = translation;
            marker.transform.rotation = Quat::from_rotation_arc(Vec3::Y, up.as_vec3());
            marker.transform.scale = Vec3::splat(scale as f32);
            *marker_visibility = Visibility::Inherited;
        }
        startup.map_ready = true;
        return;
    }
    let toggle_free_camera = keys.just_pressed(KeyCode::KeyT);
    let toggle_flight = keys.just_pressed(KeyCode::KeyF);
    let recenter = keys.just_pressed(KeyCode::KeyR);
    if !toggle_free_camera && (toggle_flight || recenter) {
        if debug.enabled {
            debug.enabled = false;
            debug.translation_velocity = DVec3::ZERO;
            debug.rotation_velocity = Vec2::ZERO;
        }
        if recenter {
            *map = MapView::default();
        }
    }
    cursor_options.visible = !(debug.enabled || toggle_free_camera);
    player.moving = false;
    if debug.enabled || toggle_free_camera {
        if player.grounded || player.flight.is_some() {
            *visibility = Visibility::Inherited;
        }
        *marker_visibility = Visibility::Hidden;
        set_fov(&mut projection, MAP_FOV);
        if let Some(frame) = frames.parent_frame(camera_entity) {
            let eye = frame.grid_position_double(&camera.cell, &camera.transform);
            let ground = surface.sample(eye.normalize_or_zero()).unwrap_or(0.0);
            mode.set_if_neq(WorldCamera::Free);
            set_clip_planes(
                &mut projection,
                map_near_plane(eye.length() - RADIUS - ground),
                (RADIUS * 20.0) as f32,
            );
        }
        return;
    }

    let Some(frame) = frames.parent_frame(camera_entity) else {
        return;
    };
    let ground_at = |up: DVec3| surface.sample(up).unwrap_or(0.0);
    let water_at = |up, ground| surface.water_at(up, ground);
    let mut ground = ground_at(player.up);
    let mut water = water_at(player.up, ground);
    if toggle_flight {
        let taking_off = player.flight.is_none();
        player.toggle_flight(ground, water);
        if taking_off && map.first_person.is_none() {
            *map = MapView::default();
        }
    }

    let escape = keys.just_pressed(KeyCode::Escape);
    let switched_view = keys.just_pressed(KeyCode::KeyV) || (escape && map.first_person.is_some());
    if switched_view {
        map.first_person = if map.first_person.is_none() {
            Some(FirstPersonView::new(player.facing))
        } else {
            None
        };
    } else if escape {
        player.destination = None;
    }

    let aspect = f64::from(window.width()) / f64::from(window.height().max(1.0));
    let first_person = map.first_person.is_some();
    let rotation_drag = mouse.pressed(MouseButton::Right) && drag != Vec2::ZERO;
    if let Some(pov) = &mut map.first_person {
        if rotation_drag {
            pov.look(player.up, drag);
            player.forward = tangent(pov.heading, player.up);
        }
    } else {
        map.target_zoom = (map.target_zoom - scroll * 0.10).clamp(0.0, 1.0);
        let zoom_ease = 1.0 - (-18.0 * time.delta_secs_f64()).exp();
        map.zoom += (map.target_zoom - map.zoom) * zoom_ease;
        if (map.target_zoom - map.zoom).abs() < 0.0001 {
            map.zoom = map.target_zoom;
        }
        if map.zoom <= 0.5 {
            map.globe_center = None;
            if rotation_drag {
                player.forward = tangent(
                    DQuat::from_axis_angle(player.up, -f64::from(drag.x) * LOOK_SENSITIVITY)
                        * player.forward,
                    player.up,
                );
                map.camera_pitch = (map.camera_pitch + f64::from(drag.y) * LOOK_SENSITIVITY)
                    .clamp(THIRD_PERSON_PITCH_MIN, THIRD_PERSON_PITCH_MAX);
            }
        } else if map.zoom >= GLOBE_DRAG_ZOOM && rotation_drag {
            let center = map.globe_center.unwrap_or(player.up);
            map.rotate_globe(center, drag);
        }
    }

    if player.flight.is_none() && !player.grounded {
        player.height = ground;
        player.grounded = true;
    }
    let debug_teleport =
        !first_person && keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
    let mut teleported = false;
    if (debug_teleport || player.flight.is_none())
        && !switched_view
        && !toggle_flight
        && !recenter
        && mouse.just_pressed(MouseButton::Left)
        && trip_panel.iter().all(|hovered| !hovered.get())
    {
        let ray = window
            .cursor_position()
            .and_then(|cursor| view.viewport_to_world(camera_global, cursor).ok());
        if let Some(ray) = ray {
            let origin = frame.grid_position_double(&camera.cell, &camera.transform)
                + (ray.origin - camera_global.translation()).as_dvec3();
            if let Some((target, _)) = pick_surface(origin, ray.direction.as_dvec3(), |up| {
                let ground = ground_at(up);
                water_at(up, ground).map_or(ground, |water| water.elevation)
            }) {
                let elevation = ground_at(target);
                let target_water = water_at(target, elevation);
                if debug_teleport {
                    player.teleport(target, elevation, target_water);
                    *map = MapView::default();
                    ground = elevation;
                    water = target_water;
                    teleported = true;
                } else if wadeable(target_water) {
                    player.destination = Some(target);
                    player.route_blocked = false;
                    player.terrain_pace = 1.0;
                }
            }
        }
    }
    *visibility = if (player.grounded || player.flight.is_some()) && !first_person {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };

    // Conventional camera-relative WASD movement. Keyboard input overrides
    // click-to-move immediately, and diagonals are normalized.
    let axis_forward =
        (keys.pressed(KeyCode::KeyW) as i32 - keys.pressed(KeyCode::KeyS) as i32) as f64;
    let axis_right =
        (keys.pressed(KeyCode::KeyD) as i32 - keys.pressed(KeyCode::KeyA) as i32) as f64;
    let forward = tangent(
        map.first_person
            .as_ref()
            .map_or(player.forward, |pov| pov.heading),
        player.up,
    );
    let right = forward.cross(player.up);
    let movement = (forward * axis_forward + right * axis_right).normalize_or_zero();
    let sprint = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    let speed_multiplier = if sprint { SPRINT_MULTIPLIER } else { 1.0 };
    let dt = if teleported {
        0.0
    } else {
        time.delta_secs_f64().min(0.05)
    };
    if player.flight.is_some() {
        let rise = (keys.pressed(KeyCode::Space) as i32
            - keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]) as i32)
            as f64;
        player.fly(
            movement,
            FLIGHT_SPEED * speed_multiplier * dt,
            rise * FLIGHT_CLIMB_SPEED * dt,
            ground_at,
            water_at,
        );
        ground = ground_at(player.up);
    } else {
        let depth = water.map_or(0.0, |water| water.depth);
        if movement != DVec3::ZERO || depth > WADING_LIMIT {
            // Current takes hold as the explorer loses contact with the bed.
            let drift = water.map_or(DVec3::ZERO, |water| {
                water.current * (water.depth / WADING_LIMIT).clamp(0.0, 1.0) * 0.66
            });
            let speed = if depth > WADING_LIMIT {
                SWIM_SPEED
            } else {
                WALK_SPEED * speed_multiplier
            };
            let velocity = movement * speed + drift;
            let drift_adjusted = velocity.length() / wading_pace(depth);
            player.walk_direction(
                velocity.normalize_or_zero(),
                drift_adjusted * dt,
                ground_at,
                water_at,
            );
        } else {
            player.advance(
                speed.meters_per_second() * time.delta_secs_f64(),
                ground,
                ground_at,
                water_at,
            );
        }
        ground = ground_at(player.up);
        let water = water_at(player.up, ground);
        player.settle_on_surface(ground, water, dt);
    }

    let position = player.up * (RADIUS + player.height + 0.38);
    let (cell, translation) = frame.translation_to_grid(position);
    *avatar.cell = cell;
    avatar.transform.translation = translation;
    avatar
        .transform
        .look_to(player.facing.as_vec3(), player.up.as_vec3());

    let (position, rotation) = if let Some(pov) = &mut map.first_person {
        mode.set_if_neq(WorldCamera::FirstPerson);
        set_fov(&mut projection, POV_FOV);
        let far = POV_FAR_PLANE.max(((player.height - ground) * 3.0) as f32);
        set_clip_planes(&mut projection, 0.05, far);
        pov.pose(&player)
    } else {
        mode.set_if_neq(WorldCamera::Map);
        set_fov(&mut projection, MAP_FOV);
        let camera_up =
            (player.up * (RADIUS + player.height) - player.forward * CAMERA_DISTANCE).normalize();
        let eye_height = map
            .altitude(aspect)
            .max(ground_at(camera_up) - player.height + 5.0);
        set_clip_planes(
            &mut projection,
            map_near_plane(eye_height),
            (RADIUS * 20.0) as f32,
        );
        player.camera_pose(eye_height, &map)
    };
    *marker_visibility = Visibility::Hidden;
    if let Some(target) = player.destination {
        let marker_ground = target * (RADIUS + ground_at(target));
        let scale = (position.distance(marker_ground) / 70.0).max(1.0);
        let marker_position = marker_ground + target * (0.75 * scale);
        let (cell, translation) = frame.translation_to_grid(marker_position);
        *marker.cell = cell;
        marker.transform.translation = translation;
        marker.transform.rotation =
            Quat::from_rotation_arc(Vec3::Y, (position - marker_position).normalize().as_vec3());
        marker.transform.scale = Vec3::splat(scale as f32);
        *marker_visibility = Visibility::Inherited;
    }

    let (cell, translation) = frame.translation_to_grid(position);
    *camera.cell = cell;
    camera.transform.translation = translation;
    camera.transform.rotation = rotation;
}

pub(super) const WALK_CONTROLS: &str = "F: fly     R: center on explorer     WASD: move     Shift: sprint\nRight-drag: look     Scroll: zoom     V: switch view     Click: travel     T: free camera\nCtrl+Click: debug map teleport";
const SWIM_CONTROLS: &str = "Swimming     WASD: swim     F: fly     R: center on explorer     V: switch view\nRight-drag: look     Scroll: zoom     T: free camera";
const FLIGHT_CONTROLS: &str = "Flying     WASD: steer     Space: rise     Ctrl: descend     Shift: boost\nF: land     R: center on explorer     Right-drag: look     Scroll: zoom     V: switch view\nCtrl+Click: debug map teleport";
const WET_FLIGHT_CONTROLS: &str = "Flying     WASD: steer     Space: rise     Ctrl: descend     Shift: boost\nFind dry ground to land     R: center on explorer     Right-drag: look     Scroll: zoom     V: switch view\nCtrl+Click: debug map teleport";
const FREE_CONTROLS: &str = "Free camera     Arrow keys: move     Page Up / Down: rise / descend     Mouse: look\nR: return to explorer     F: toggle explorer flight     T: exit free camera";

#[derive(Component)]
pub(super) struct Controls;

pub(super) fn update_controls(
    player: Query<&Player>,
    camera: Query<&WorldCamera>,
    mut label: Query<&mut Text, With<Controls>>,
) {
    let (Ok(player), Ok(camera), Ok(mut label)) =
        (player.single(), camera.single(), label.single_mut())
    else {
        return;
    };
    let text = if *camera == WorldCamera::Free {
        FREE_CONTROLS
    } else {
        match &player.flight {
            Some(Flight { can_land: true }) => FLIGHT_CONTROLS,
            Some(_) => WET_FLIGHT_CONTROLS,
            None if player.water_depth > WADING_LIMIT => SWIM_CONTROLS,
            None => WALK_CONTROLS,
        }
    };
    if label.0 != text {
        label.0 = text.into();
    }
}

fn map_near_plane(eye_height: f64) -> f32 {
    // Keep terrain and water depths distinguishable when the view spans the planet.
    (eye_height * 0.025).clamp(0.05, 12_000.0) as f32
}

fn set_clip_planes(projection: &mut Mut<Projection>, near: f32, far: f32) {
    if let Projection::Perspective(perspective) = &mut **projection {
        if (perspective.far - far).abs() > f32::EPSILON
            || (perspective.near - near).abs() > f32::EPSILON
        {
            perspective.near = near;
            perspective.far = far;
        }
    }
}

fn set_fov(projection: &mut Mut<Projection>, fov: f32) {
    if let Projection::Perspective(perspective) = &**projection {
        if perspective.fov == fov {
            return;
        }
    }
    if let Projection::Perspective(perspective) = &mut **projection {
        perspective.fov = fov;
    }
}

pub(super) fn animate(player: Query<&Player>, mut boots: Query<(&Boot, &mut Transform)>) {
    let Ok(player) = player.single() else {
        return;
    };
    for (boot, mut transform) in &mut boots {
        let swing = if player.moving && player.water_depth <= WADING_LIMIT {
            player.walk_phase.sin() * boot.0
        } else {
            0.0
        };
        transform.translation.z = swing * 0.24;
        transform.translation.y = 0.30 + swing.max(0.0) * 0.16;
    }
}

fn pick_surface(
    origin: DVec3,
    direction: DVec3,
    height: impl Fn(DVec3) -> f64,
) -> Option<(DVec3, f64)> {
    let direction = direction.normalize();
    let closest = -origin.dot(direction);
    let impact = (origin + direction * closest).length_squared();
    let outer = RADIUS + MAX_HEIGHT;
    if impact >= outer * outer {
        return None;
    }
    let outer_crossing = (outer * outer - impact).sqrt();
    let start = (closest - outer_crossing).max(0.0);
    let floor = RADIUS + world_core::planet::MIN_HEIGHT;
    let end = if impact <= floor * floor {
        closest - (floor * floor - impact).sqrt()
    } else {
        closest.max(start)
    };
    if end < start {
        return None;
    }

    let steps = (((end - start) / 100.0).ceil() as usize).clamp(32, 512);
    let mut previous = start;
    for index in 1..=steps {
        let distance = start + (end - start) * index as f64 / steps as f64;
        let point = origin + direction * distance;
        if point.length() <= RADIUS + height(point.normalize()) + 0.001 {
            let mut low = previous;
            let mut high = distance;
            for _ in 0..14 {
                let mid = (low + high) * 0.5;
                let sample = origin + direction * mid;
                if sample.length() > RADIUS + height(sample.normalize()) {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            let hit = (origin + direction * high).normalize();
            return Some((hit, height(hit)));
        }
        previous = distance;
    }
    None
}

fn suitable_spawn(ground: f64, water: Option<WaterSample>) -> bool {
    ground.is_finite() && ground > world_core::planet::WATER_SURFACE_ELEVATION && water.is_none()
}

fn wadeable(water: Option<WaterSample>) -> bool {
    water.is_none_or(|water| water.depth <= WADING_LIMIT)
}

fn wading_pace(depth: f64) -> f64 {
    1.0 - 0.65 * (depth / WADING_LIMIT).clamp(0.0, 1.0)
}

fn tangent(direction: DVec3, up: DVec3) -> DVec3 {
    (direction - up * direction.dot(up)).normalize()
}

#[cfg(test)]
mod tests {
    const SPAWN_ELEVATION: f64 = world_regions::STARTER_REGION.spawn.elevation;
    use super::*;
    use world_core::{planet::WATER_SURFACE_ELEVATION, WaterKind};

    fn water(elevation: f64, ground: f64) -> Option<WaterSample> {
        (elevation > ground).then_some(WaterSample {
            elevation,
            depth: elevation - ground,
            current: DVec3::ZERO,
            kind: WaterKind::River,
        })
    }

    #[test]
    fn starting_location_requires_dry_land() {
        assert!(suitable_spawn(100.0, None));
        assert!(!suitable_spawn(WATER_SURFACE_ELEVATION, None));
        assert!(!suitable_spawn(f64::NAN, None));
        assert!(!suitable_spawn(100.0, water(101.0, 100.0)));
    }

    #[test]
    fn map_near_plane_scales_with_altitude_to_preserve_depth_precision() {
        assert_eq!(map_near_plane(0.0), 0.05);
        assert!(map_near_plane(55.0) < 2.0);
        assert!(map_near_plane(220_000.0) > 5_000.0);
    }

    #[test]
    fn first_person_look_rotates_and_keeps_the_eye_above_ground() {
        let player = Player::new(world_regions::STARTER_REGION.spawn);
        let mut pov = FirstPersonView {
            heading: player.facing,
            pitch: 0.0,
        };
        let (_, before) = pov.pose(&player);
        pov.look(player.up, Vec2::new(140.0, -5_000.0));
        let (eye, after) = pov.pose(&player);
        assert!((eye.length() - RADIUS - player.height - POV_EYE_HEIGHT).abs() < 1e-8);
        assert_eq!(pov.pitch, MAX_LOOK_PITCH);
        assert!((before * Vec3::NEG_Z).dot(after * Vec3::NEG_Z) < 0.5);
        assert!((after * Vec3::NEG_Z).dot(player.up.as_vec3()) > 0.9);
        assert!(after.is_finite());
    }

    #[test]
    fn picks_the_visible_hemisphere_from_globe_view() {
        let origin = DVec3::X * (RADIUS * GLOBE_RADIUS_MULTIPLIER);
        let (target, ground) = pick_surface(origin, -DVec3::X, |_| 1_000.0).unwrap();
        assert!(target.abs_diff_eq(DVec3::X, 1e-9));
        assert_eq!(ground, 1_000.0);
    }

    #[test]
    fn steep_land_can_be_climbed_at_a_slower_pace() {
        let mut player = Player::new(world_regions::STARTER_REGION.spawn);
        let start = player.up;
        player.destination = Some((start + player.forward * (40.0 / RADIUS)).normalize());
        let slope = |up| SPAWN_ELEVATION + 4.0 * start.angle_between(up) * RADIUS;

        player.advance(20.0, SPAWN_ELEVATION, slope, |_, _| None);
        let climbed = start.angle_between(player.up) * RADIUS;
        assert!(climbed > 4.0 && climbed < 7.0);
        assert!(player.terrain_pace < 0.3);
        assert!(!player.route_blocked);

        player.advance(300.0, slope(player.up), slope, |_, _| None);
        assert!(player.destination.is_none());
        assert!(player.height > SPAWN_ELEVATION + 150.0);
    }

    #[test]
    fn wasd_motion_slows_in_shallows_and_floats_in_deep_water() {
        let mut player = Player::new(world_regions::STARTER_REGION.spawn);
        player.grounded = true;
        let original = player.up;
        let direction = player.forward;
        player.walk_direction(direction, 5.0, |_| SPAWN_ELEVATION, |_, _| None);
        let travelled = original.angle_between(player.up) * RADIUS;
        assert!(travelled > 4.0 && travelled < 5.1);
        assert!(player.moving);
        assert!(player.destination.is_none());

        let blocked_at = player.up;
        player.moving = false;
        player.walk_direction(
            direction,
            3.0,
            |_| SPAWN_ELEVATION,
            |_, ground| water(ground + 0.8, ground),
        );
        let waded = blocked_at.angle_between(player.up) * RADIUS;
        assert!((1.0..2.2).contains(&waded));
        assert!(player.moving);

        let level = SPAWN_ELEVATION + 3.0;
        for _ in 0..60 {
            player.settle_on_surface(SPAWN_ELEVATION, water(level, SPAWN_ELEVATION), 1.0 / 60.0);
        }
        assert!((player.height - (level - 1.82)).abs() < 0.05);
    }

    #[test]
    fn explorer_can_cross_a_river_in_flight_and_land_on_the_far_bank() {
        let mut player = Player::new(world_regions::STARTER_REGION.spawn);
        let direction = player.forward;
        let ground_at = |_| SPAWN_ELEVATION;
        let river_at = |up: DVec3, ground| {
            (5.0..25.0)
                .contains(&(up.dot(direction) * RADIUS))
                .then(|| water(ground + 2.0, ground))
                .flatten()
        };
        player.grounded = true;

        player.toggle_flight(SPAWN_ELEVATION, None);
        assert_eq!(player.height, SPAWN_ELEVATION + TAKEOFF_CLEARANCE);

        player.fly(direction, 12.0, 0.0, ground_at, river_at);
        assert!(river_at(player.up, SPAWN_ELEVATION).is_some());
        assert!(!player.flight.as_ref().unwrap().can_land);
        let airborne = player.height;
        player.toggle_flight(
            SPAWN_ELEVATION,
            water(SPAWN_ELEVATION + 2.0, SPAWN_ELEVATION),
        );
        assert_eq!(player.height, airborne);
        assert!(player.flight.is_some());

        player.fly(direction, 25.0, 0.0, ground_at, river_at);
        assert!(player.up.dot(direction) * RADIUS > 25.0);
        assert!(player.flight.as_ref().unwrap().can_land);
        player.toggle_flight(SPAWN_ELEVATION, None);
        assert_eq!(player.height, SPAWN_ELEVATION);
        assert!(player.grounded);
        assert!(player.flight.is_none());
    }

    #[test]
    fn flight_descent_respects_water_and_terrain_clearance() {
        let mut player = Player::new(world_regions::STARTER_REGION.spawn);
        let start = player.up;
        player.toggle_flight(SPAWN_ELEVATION, None);
        player.fly(DVec3::ZERO, 0.0, 15.0, |_| SPAWN_ELEVATION, |_, _| None);
        assert_eq!(player.height, SPAWN_ELEVATION + TAKEOFF_CLEARANCE + 15.0);
        player.fly(
            DVec3::ZERO,
            0.0,
            -600.0,
            |_| -10.0,
            |_, ground| water(WATER_SURFACE_ELEVATION, ground),
        );
        assert_eq!(
            player.height,
            WATER_SURFACE_ELEVATION + FLIGHT_WATER_CLEARANCE
        );
        player.fly(DVec3::ZERO, 0.0, -3.0, |_| SPAWN_ELEVATION, |_, _| None);
        assert_eq!(player.height, SPAWN_ELEVATION + FLIGHT_GROUND_CLEARANCE);
        assert_eq!(player.up, start);
    }

    #[test]
    fn high_speed_does_not_skip_a_water_obstacle() {
        let mut player = Player::new(world_regions::STARTER_REGION.spawn);
        let start = player.up;
        player.destination = Some((start + player.forward * (50.0 / RADIUS)).normalize());
        let ground_at = |up| {
            let distance = start.angle_between(up) * RADIUS;
            if (10.0..14.0).contains(&distance) {
                -1.0
            } else {
                SPAWN_ELEVATION
            }
        };
        player.advance(100.0, SPAWN_ELEVATION, ground_at, |_, ground| {
            water(WATER_SURFACE_ELEVATION, ground)
        });
        assert!(player.route_blocked);
        assert!(start.angle_between(player.up) * RADIUS < 10.0);
        assert!(player.destination.is_some());
    }

    #[test]
    fn river_blocks_a_trip_even_above_sea_level() {
        let mut player = Player::new(world_regions::STARTER_REGION.spawn);
        let start = player.up;
        player.destination = Some((start + player.forward * (50.0 / RADIUS)).normalize());
        let river_at = |up, ground| {
            (10.0..14.0)
                .contains(&(start.angle_between(up) * RADIUS))
                .then(|| water(ground + 2.0, ground))
                .flatten()
        };
        player.advance(100.0, SPAWN_ELEVATION, |_| SPAWN_ELEVATION, river_at);
        assert!(player.route_blocked);
        assert!(start.angle_between(player.up) * RADIUS < 10.0);
    }

    #[test]
    fn picks_visible_water_before_hidden_land_and_rejects_misses() {
        let origin = DVec3::X * (RADIUS * GLOBE_RADIUS_MULTIPLIER);
        let (up, waterbed) =
            pick_surface(
                origin,
                -DVec3::X,
                |up| {
                    if up.x > 0.0 {
                        -100.0
                    } else {
                        2_000.0
                    }
                },
            )
            .unwrap();
        assert_eq!(up, DVec3::X);
        assert_eq!(waterbed, -100.0);
        assert!(pick_surface(origin, DVec3::Y, |_| 1_000.0).is_none());
    }

    #[test]
    fn debug_teleport_clears_travel_and_switches_between_flight_and_ground() {
        let mut player = Player::new(world_regions::STARTER_REGION.spawn);
        let opposite = -player.up;
        player.destination = Some(DVec3::Y);
        player.route_blocked = true;
        player.teleport(opposite, -50.0, water(WATER_SURFACE_ELEVATION, -50.0));
        assert_eq!(player.up, opposite);
        assert!(player.forward.is_finite());
        assert!(player.forward.dot(opposite).abs() < 1e-10);
        assert_eq!(
            player.height,
            WATER_SURFACE_ELEVATION + FLIGHT_WATER_CLEARANCE
        );
        assert!(!player.grounded);
        assert!(!player.flight.as_ref().unwrap().can_land);
        assert!(player.trip().is_none());
        assert!(!player.route_blocked);

        player.teleport(DVec3::Z, 30.0, water(36.0, 30.0));
        assert_eq!(player.height, 36.0 + FLIGHT_WATER_CLEARANCE);
        assert!(!player.grounded);

        player.teleport(DVec3::Y, 14.0, None);
        assert_eq!(player.up, DVec3::Y);
        assert_eq!(player.height, 14.0);
        assert!(player.grounded);
        assert!(player.flight.is_none());
    }
}
