#![warn(missing_docs)]
//! Lightweight on-screen CPU frame pacing readout for development builds.
//! Bevy's FPS/frametime diagnostics are frame-loop measurements, not GPU timings.
use bevy::{
    diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin},
    prelude::*,
};

/// Register Bevy frame-time metrics and the on-screen readout.
///
/// Install with Bevy's diagnostics plugin, which provides the metric store.
pub struct FrameStatsPlugin;

#[derive(Component)]
struct FrameStatsText;

/// Optional short contextual label shown beside the frame diagnostics.
#[derive(Resource, Default)]
pub struct FrameStatsDetail(pub String);

/// Schedule set for refreshing the frame readout after contextual labels are updated.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameStatsUpdate;

impl Plugin for FrameStatsPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(FrameTimeDiagnosticsPlugin::default())
            .init_resource::<FrameStatsDetail>()
            .add_systems(Startup, spawn_stats)
            .add_systems(PostUpdate, update_stats.in_set(FrameStatsUpdate));
    }
}

fn spawn_stats(mut commands: Commands) {
    commands.spawn((
        FrameStatsText,
        Text::new("FPS: ... | Frame: ..."),
        TextFont {
            font_size: FontSize::Px(15.0),
            ..default()
        },
        TextColor(Color::srgb(0.95, 0.95, 0.9)),
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(18.0),
            top: Val::Px(16.0),
            ..default()
        },
    ));
}

fn update_stats(
    time: Res<Time>,
    mut elapsed: Local<f32>,
    store: Res<DiagnosticsStore>,
    detail: Res<FrameStatsDetail>,
    mut readout: Query<&mut Text, With<FrameStatsText>>,
) {
    *elapsed += time.delta_secs();
    if *elapsed < 0.5 && !detail.is_changed() {
        return;
    }
    *elapsed = 0.0;
    let fps = store
        .get(&FrameTimeDiagnosticsPlugin::FPS)
        .and_then(|metric| metric.smoothed())
        .unwrap_or(0.0);
    let ms = store
        .get(&FrameTimeDiagnosticsPlugin::FRAME_TIME)
        .and_then(|metric| metric.smoothed())
        .unwrap_or(0.0);
    if let Ok(mut text) = readout.single_mut() {
        let mut value = format!("FPS: {:.0}   Frame: {:.1} ms", fps, ms);
        if !detail.0.is_empty() {
            value.push_str("   |   ");
            value.push_str(&detail.0);
        }
        if text.0 != value { text.0 = value; }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bevy::{diagnostic::DiagnosticsPlugin, time::TimeUpdateStrategy};

    use super::*;

    #[test]
    fn readout_displays_the_frame_time_and_fps() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, DiagnosticsPlugin, FrameStatsPlugin))
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
                100,
            )));
        for _ in 0..8 {
            app.update();
        }

        let world = app.world_mut();
        let text = world
            .query_filtered::<&Text, With<FrameStatsText>>()
            .single(world)
            .unwrap();
        assert_eq!(text.0, "FPS: 10   Frame: 100.0 ms");
    }

    #[test]
    fn context_change_updates_without_waiting_for_fps_interval() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, DiagnosticsPlugin, FrameStatsPlugin))
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(16)));
        app.update();
        app.world_mut().resource_mut::<FrameStatsDetail>().0 = "Clouds: OFF [F6]".into();
        app.update();
        let world = app.world_mut();
        let text = world.query_filtered::<&Text, With<FrameStatsText>>().single(world).unwrap();
        assert!(text.0.ends_with("Clouds: OFF [F6]"));
    }
}
