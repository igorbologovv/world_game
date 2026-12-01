mod palm_guide;
mod settlement;

use std::path::Path;

use bevy::{asset::AssetPlugin, prelude::*};
use world_core::{
    coordinates::terrain_aligned_direction,
    runtime::{WorldAssets, WorldSpacePlugin},
    planet::{saved_spawn_path, ExplorerSpawn, RegionId},
};
use world_diagnostics::{FrameStatsDetail, FrameStatsPlugin, FrameStatsUpdate};
use world_player::PlayerPlugin;
use world_regions::{Region, PALM_COAST_REGION, STARTER_REGION};
use world_terrain::{CloudMode, TerrainPlugin};
use world_vegetation::{ForestClearing, ProceduralForestPlugin};
use world_water::WaterPlugin;

const PALM_MESH: &str = "models/vegetation/coconut_palm/tree_lod0.glb";
const WORKSPACE_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

fn main() {
    let Some(region) = spawn_region(std::env::args().skip(1)) else {
        eprintln!("Expected --spawn palm-coast, --spawn starter-river or --spawn saved (save a location with F9 first).");
        std::process::exit(2);
    };
    let location = if region.id == PALM_COAST_REGION.id {
        "Palm Coast"
    } else if region.id.0 == "saved" {
        "Saved Island"
    } else {
        "Starter River"
    };
    let workspace = Path::new(WORKSPACE_ROOT);
    let executable = std::env::current_exe().ok();
    let override_root = std::env::var_os("BEVY_ASSET_ROOT");
    let assets = client_assets(
        workspace,
        executable.as_deref(),
        override_root.as_deref().map(Path::new),
    );
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .build()
            .disable::<TransformPlugin>()
            .set(asset_plugin(&assets))
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: format!("Planetary World | {location}"),
                    ..default()
                }),
                ..default()
            }),
    );
    if std::env::var("IGOR_GPU_PROFILE").as_deref()==Ok("1") {
        app.add_plugins((bevy::render::diagnostic::RenderDiagnosticsPlugin, bevy::diagnostic::LogDiagnosticsPlugin::default()));
    }
    info!("Loading world assets from {}", assets.directory().display());
    if region.id == PALM_COAST_REGION.id && !assets.directory().join(PALM_MESH).is_file() {
        warn!(
            "Coconut palm model missing from {}",
            assets.directory().display()
        );
    }
    install_world(&mut app, assets, region);
    app.run();
}

fn spawn_region(mut args: impl Iterator<Item = String>) -> Option<Region> {
    match (args.next().as_deref(), args.next().as_deref(), args.next()) {
        (None, None, None) => Some(PALM_COAST_REGION),
        (Some("--spawn"), Some("saved"), None) => {
            let path = saved_spawn_path();
            let data = std::fs::read_to_string(&path)
                .map_err(|error| eprintln!("Cannot read {}: {error}", path.display()))
                .ok()?;
            parse_saved_spawn(&data)
        }
        (Some("--spawn"), Some(id), None) => [PALM_COAST_REGION, STARTER_REGION]
            .into_iter()
            .find(|region| region.id.0 == id),
        _ => None,
    }
}

fn parse_saved_spawn(data: &str) -> Option<Region> {
    let v = data.split_whitespace().map(str::parse::<f64>)
        .collect::<Result<Vec<_>, _>>().ok()?;
    if v.len() != 7 || v.iter().any(|x| !x.is_finite()) { return None; }
    let direction = bevy::math::DVec3::new(v[0], v[1], v[2]).try_normalize()?;
    let look_at = bevy::math::DVec3::new(v[3], v[4], v[5]).try_normalize()?;
    if direction.cross(look_at).length_squared() < 1e-18 { return None; }
    Some(Region {
        id: RegionId("saved"),
        spawn: ExplorerSpawn { direction, look_at, elevation: v[6] },
    })
}

fn client_assets(
    workspace: &Path,
    executable: Option<&Path>,
    override_root: Option<&Path>,
) -> WorldAssets {
    if let Some(root) = override_root {
        return WorldAssets::new(root.join("assets"));
    }
    let packaged = executable
        .and_then(Path::parent)
        .map(|parent| parent.join("assets"));
    let checkout = workspace.join("assets");
    // Keep the Rust materials and their shader bindings in the same build.
    // The working directory can belong to a different checkout.
    for directory in packaged.into_iter().chain(std::iter::once(checkout)) {
        if directory.join("world").is_dir() {
            return WorldAssets::new(directory);
        }
    }
    WorldAssets::resolve(workspace)
}

fn asset_plugin(assets: &WorldAssets) -> AssetPlugin {
    AssetPlugin {
        file_path: assets.directory().to_string_lossy().into_owned(),
        ..default()
    }
}

fn install_world(app: &mut App, assets: WorldAssets, region: Region) {
    if region.id == PALM_COAST_REGION.id {
        app.insert_resource(ForestClearing {
            direction: terrain_aligned_direction(region.spawn.direction),
            radius: 55.0,
        });
    }
    let mut player = PlayerPlugin::new(region.spawn);
    if region.id == PALM_COAST_REGION.id || region.id.0 == "saved" {
        player = player.with_first_person_view();
        palm_guide::install(app);
        app.add_plugins(settlement::SettlementPlugin);
    }
    app.add_plugins((
        WorldSpacePlugin::new(assets),
        player,
        TerrainPlugin,
        WaterPlugin,
        ProceduralForestPlugin,
        FrameStatsPlugin,
    ));
    app.add_systems(PostUpdate, sync_cloud_readout.before(FrameStatsUpdate));
}

fn sync_cloud_readout(mode: Res<CloudMode>, mut detail: ResMut<FrameStatsDetail>) {
    if mode.is_changed() || detail.0.is_empty() {
        let label = format!("Clouds: {} [F6]", mode.label());
        if detail.0 != label { detail.0 = label; }
    }
}

#[cfg(test)]
mod tests;
