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

impl Plugin for FrameStatsPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(FrameTimeDiagnosticsPlugin::default())
            .add_systems(Startup, spawn_stats)
            .add_systems(Update, update_stats);
        if std::env::var("IGOR_FRAME_PACING").as_deref() == Ok("1") {
            app.add_systems(Update, log_frame_pacing);
        }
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
    mut readout: Query<&mut Text, With<FrameStatsText>>,
) {
    *elapsed += time.delta_secs();
    if *elapsed < 0.5 {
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
        text.0 = format!("FPS: {:.0}   Frame: {:.1} ms", fps, ms);
    }
}

// Opt-in unsmoothed frame-loop statistics. Real time is not affected by
// virtual time scaling or clamping. This is not GPU/presentation telemetry.
fn log_frame_pacing(
    time: Res<Time<bevy::time::Real>>,
    mut samples: Local<Vec<f32>>,
    mut elapsed: Local<f32>,
) {
    let ms = time.delta_secs() * 1000.0;
    if ms <= 0.0 || !ms.is_finite() { return; }
    samples.push(ms);
    *elapsed += ms;
    if *elapsed < 5000.0 { return; }
    samples.sort_unstable_by(f32::total_cmp);
    let n = samples.len();
    let percentile = |p: f32| samples[((n - 1) as f32 * p).ceil() as usize];
    let median = percentile(0.50);
    let p95 = percentile(0.95);
    let p99 = percentile(0.99);
    let worst = samples[n - 1];
    let spikes = samples.iter().filter(|&&v| v > median * 1.5).count();
    info!(
        "Colibri pacing: frames={} median={:.2}ms p95={:.2}ms p99={:.2}ms max={:.2}ms spikes_1.5x={}",
        n, median, p95, p99, worst, spikes
    );
    samples.clear();
    *elapsed = 0.0;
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
}
