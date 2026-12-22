//! Selects how the rivers, lakes, rapids, cascades and waterfalls of the
//! planet's analytical landscape are drawn: as a water body of the
//! Colibri water renderer ([`crate::OceanPlanetPlugin`]), which draws them
//! with the sea's point surface, waves, optics, foam and sheets from their
//! baked hydraulic field, or by the terrain's inland water meshes.

use bevy::prelude::*;

/// Draws the analytical landscape's inland water with the Colibri water
/// renderer while `enabled`; the caller then hides the inland water meshes.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InlandWaterPoints {
    /// Draw the inland water with the water renderer.
    pub enabled: bool,
    /// Colour the inland water by flow regime instead of shading it.
    pub regimes: bool,
}
