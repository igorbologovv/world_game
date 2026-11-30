//! Opt-in vegetation HUD. Counts describe residency and active coverage before render culling.
use bevy::prelude::*;

use super::{
    fern::FernWorld, hybrid::ForestRenderStats, lod::VegetationSettings, streaming::ForestStream,
};

#[derive(Component)]
pub(super) struct Overlay;

pub(super) fn spawn(mut commands: Commands) {
    commands.spawn((
        Overlay,
        Text::new(""),
        TextFont {
            font_size: FontSize::Px(15.0),
            ..default()
        },
        TextColor(Color::srgb(0.88, 1.0, 0.85)),
        BackgroundColor(Color::srgba(0.022, 0.054, 0.032, 0.88)),
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(18.0),
            top: Val::Px(100.0),
            padding: UiRect::all(Val::Px(6.0)),
            display: Display::None,
            ..default()
        },
    ));
}

pub(super) fn update(
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time>,
    mut elapsed: Local<f32>,
    forest: Res<ForestStream>,
    fern: Res<FernWorld>,
    render: Res<ForestRenderStats>,
    settings: Res<VegetationSettings>,
    mut text: Query<(&mut Node, &mut Text), With<Overlay>>,
) {
    let Ok((mut style, mut text)) = text.single_mut() else {
        return;
    };
    let toggled = keys.just_pressed(KeyCode::F8);
    if toggled {
        style.display = if style.display == Display::None {
            Display::Flex
        } else {
            Display::None
        };
    }
    if style.display == Display::None {
        return;
    }
    *elapsed += time.delta_secs();
    if !toggled && *elapsed < 0.25 {
        return;
    }
    *elapsed = 0.0;
    let data = &forest.stats;
    let points = render.point_summary();
    let render = render.snapshot();
    let fern = &fern.metrics;
    text.0 = format!(
        "Vegetation  [F8]   {}\nSubmitted stock {} ({} / 13 models)  library {} ({} / 60 models)\nLOD 0 / 1 / 2   {} / {} / {}    Blends {}\nSubmitted tree triangles {}    Nodes {}\nIDX{}  blocks {}/{}   shadow {}/{}\nSeed {}   scheduled {}   dispatches {}\nCamera samples {} / {}   demand {}\nMin coverage {}   coarser {}   omitted {}\nLOD changed {}   held {}   max splat {} px ({})\nShadow samples {}   CPU plan {:.2} ms\nBevy pool {} threads   Cull {:.2}  IDX/jobs {:.2}  Merge {:.2} ms\nLOD counts {}\nPlacement queue {}    Placement jobs {}    Forest {:.0} m\nWoodland fern ({})  LOD 0 / 1 / 2 / 3   {} / {} / {} / {}\nFern blends {}    Chunks {}    Card batches {}    Waiting {}",
        points.mode, points.stock, points.stock_models, points.library, points.library_models,
        render.levels[0], render.levels[1], render.levels[2], render.transitions.iter().sum::<usize>(),
        render.triangles, data.nodes,
        points.work.index_mode,points.work.kept,points.work.baseline,points.work.shadow_kept,points.work.shadow_baseline,
        points.work.seed_blocks,points.work.scheduled,points.work.dispatches,
        points.work.selected,if points.work.sample_budget==0{"unlimited".to_owned()}else{points.work.sample_budget.to_string()},points.work.requested,
        points.work.minimum,points.work.degraded,points.work.omitted,
        points.work.lod_changes,points.work.lod_held,points.work.max_radius,if points.work.reconstruct_surface{"surface"}else if points.work.masked_splats{"masked"}else{"circle"},points.work.shadow_samples,points.work.plan_ms,
        points.work.workers,points.work.cull_ms,points.work.index_ms,points.work.merge_ms,
        points.work.lods.iter().enumerate().filter(|(_,n)|**n!=0).map(|(i,n)|format!("{i}:{n}")).collect::<Vec<_>>().join(" "),
        data.unsampled, data.jobs, settings.forest_range,
        fern.status, fern.levels[0], fern.levels[1], fern.levels[2], fern.levels[3],
        fern.blends, fern.chunks, fern.batches, fern.waiting,
    );
}
