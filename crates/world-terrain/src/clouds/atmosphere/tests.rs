use std::time::Duration;

use bevy::{diagnostic::DiagnosticsPlugin, tasks::TaskPoolBuilder, time::TimeUpdateStrategy};
use world_core::runtime::WorldCamera;

use super::*;

#[test]
fn field_crosses_all_cube_edges_corners_and_poles() {
    let pool = TaskPoolBuilder::new().num_threads(2).build();
    let mut model = Model::new(
        20,
        9,
        19,
        Vec3::new(1.0, 0.37, 0.0).normalize(),
        None,
        DAY as f32,
        &pool,
    );
    model.step_regions(Vec3::X, 100.0, 0.5, DAY as f32, &pool);
    let sample = |p: Vec3| {
        let p = p.normalize();
        let (c, ground) = model.sampled_column(p, 0.5);
        c.field(p, 2_500.0, ground)
    };
    let close = |a: Vec3, b: Vec3| {
        let a = sample(a);
        let b = sample(b);
        assert!(a.0.abs_diff_eq(b.0, 0.003), "{:?} {:?}", a.0, b.0);
        assert!(a.1.abs_diff_eq(b.1, 0.003), "{:?} {:?}", a.1, b.1);
    };
    let eps = 2e-6;
    for x in [-1.0, 1.0] {
        for y in [-1.0, 1.0] {
            for z in [-1.0, 1.0] {
                for t in [0.23, 1.0] {
                    let p = Vec3::new(x, y, z * t);
                    close(p + eps * x * Vec3::X, p + eps * y * Vec3::Y);
                    let p = Vec3::new(x, y * t, z);
                    close(p + eps * x * Vec3::X, p + eps * z * Vec3::Z);
                    let p = Vec3::new(x * t, y, z);
                    close(p + eps * y * Vec3::Y, p + eps * z * Vec3::Z);
                }
            }
        }
    }
    for y in [Vec3::Y, Vec3::NEG_Y] {
        close(y + eps * Vec3::X, y - eps * Vec3::Z);
    }
}

#[test]
fn initialization_is_deterministic_across_task_pools() {
    let one = TaskPoolBuilder::new().num_threads(1).build();
    let four = TaskPoolBuilder::new().num_threads(4).build();
    let initialize = |seed, pool| Model::new(24, 9, seed, Vec3::X, None, DAY as f32, pool);
    let a = initialize(19, &one);
    let b = initialize(19, &four);
    let c = initialize(22, &one);
    assert_eq!(a.current, b.current);
    assert_eq!(a.grid.faces, b.grid.faces);
    assert_ne!(a.current, c.current);
}

#[test]
fn adding_and_moving_cameras_does_not_change_weather() {
    let app = || {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, DiagnosticsPlugin))
            .init_resource::<Clock>()
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
                100,
            )));
        install(&mut app);
        app.update();
        app
    };
    let mut a = app();
    let mut b = app();
    let camera = b
        .world_mut()
        .spawn((WorldCamera::Free, Transform::default()))
        .id();
    for frame in 0..30 {
        b.world_mut()
            .entity_mut(camera)
            .get_mut::<Transform>()
            .unwrap()
            .translation = Vec3::new(4.0e6 - frame as f32 * 100_000.0, 8.0e6, 100.0);
        a.update();
        b.update();
    }
    let lhs = a.world().resource::<Snapshot>();
    let rhs = b.world().resource::<Snapshot>();
    assert!(lhs.revision > 0);
    assert_eq!(lhs.revision, rhs.revision);
    assert_eq!(lhs.coefficients, rhs.coefficients);
    assert_eq!(
        a.world().resource::<Atmosphere>().model.current,
        b.world().resource::<Atmosphere>().model.current
    );
}

#[test]
fn shipped_coast_has_condensate_in_the_initial_weather() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let heights = SurfaceHeights::load(&path);
    let pool = TaskPoolBuilder::new().num_threads(4).build();
    let model = Model::new(
        48,
        9,
        19,
        sun_direction_at(0.0).as_vec3(),
        Some(&heights),
        DAY as f32,
        &pool,
    );
    let coast = world_core::coordinates::terrain_aligned_direction(bevy::math::DVec3::new(
        -0.97684968336687,
        0.21339114535822,
        0.01512994344821,
    ))
    .as_vec3();
    let (column, ground) = model.sampled_column(coast, 0.0);
    assert!(column.thermo.w > 1.0, "{column:?}, ground {ground}");
}
