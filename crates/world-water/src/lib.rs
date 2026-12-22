#![warn(missing_docs)]
//! Igor point ocean and independent inland water surfaces.

mod cloud_light;
mod inland_points;
mod ocean;
mod river_points;
mod river_surface;
mod wetlands;

pub use ocean::{OceanPlanetCamera, OceanPlanetHidden, OceanPlanetPlugin};
pub use inland_points::{InlandWaterPoints, InlandWaterPointsPlugin};
pub use river_points::{RiverPointsHidden, RiverPointsPlugin};

use bevy::{
    gizmos::config::{GizmoConfig, GizmoLineConfig},
    pbr::MaterialPlugin,
    prelude::*,
    transform::TransformSystems,
};

/// Installs the point ocean, baked rivers and lakes, and local wetland pools.
pub struct WaterPlugin;

impl Plugin for WaterPlugin {
    fn build(&self, app: &mut App) {
        wetlands::install(app);
        river_surface::install(app);
        ocean::install(app);
        app.add_plugins(MaterialPlugin::<river_surface::RiverMaterial>::default())
            .insert_gizmo_config(
                river_surface::RiverMapLines,
                GizmoConfig {
                    line: GizmoLineConfig {
                        width: 2.25,
                        ..default()
                    },
                    ..default()
                },
            )
            .add_systems(
                PostUpdate,
                river_surface::draw_map.after(TransformSystems::Propagate),
            );
    }
}
