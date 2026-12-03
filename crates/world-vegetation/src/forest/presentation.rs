use std::{collections::HashMap, sync::Arc};

use bevy::{ecs::system::SystemParam, math::DVec3, prelude::*};
use world_core::{SurfaceHeights, planet::RADIUS};

use super::{
    ForestClearing,
    hybrid::ModelLoading,
    placement::{NodeKey, PATCH_METERS},
};

/// An oriented bound around a placed tree's normalized rendering geometry.
pub struct TreeClearance {
    position: DVec3,
    inverse: Quat,
    scale: f32,
    min: Vec3,
    max: Vec3,
    bands: Arc<[(Vec3, Vec3)]>,
}

impl TreeClearance {
    /// Whether a spherical clearance margin touches the conservative tree bounds.
    pub fn intersects(&self, eye: DVec3, margin: f32) -> bool {
        let local = self.inverse * (eye - self.position).as_vec3() / self.scale;
        let radius_squared = (margin / self.scale).powi(2);
        local.distance_squared(local.clamp(self.min, self.max)) <= radius_squared
            && self
                .bands
                .iter()
                .any(|&(min, max)| local.distance_squared(local.clamp(min, max)) <= radius_squared)
    }
}

/// Read-only access to the actual tree template bounds and deterministic placements.
#[derive(SystemParam)]
pub struct PresentationForest<'w> {
    heights: Res<'w, SurfaceHeights>,
    cover: Option<Res<'w, super::ground_cover::GroundCover>>,
    clearing: Option<Res<'w, ForestClearing>>,
    loading: Option<Res<'w, ModelLoading>>,
}

impl PresentationForest<'_> {
    /// Whether nearby ground-cover patches have completed their arrival fade.
    pub fn ground_ready(&self, eye: DVec3) -> bool {
        self.cover
            .as_ref()
            .is_none_or(|cover| cover.planted_near(eye))
    }

    /// Sample canonical tree geometry near a route before playback. Returns
    /// `None` until the runtime's tree templates are available.
    pub fn clearance(&self, center: DVec3, radius: f64) -> Option<Vec<TreeClearance>> {
        let models = self.loading.as_ref()?.models.as_ref()?;
        let up = center.normalize();
        let mut profiles = HashMap::<usize, Arc<[(Vec3, Vec3)]>>::new();
        let trees = NodeKey::around(up, radius + 5.0 * PATCH_METERS)
            .into_iter()
            .flat_map(NodeKey::leaves)
            .filter(|key| key.center().distance(up) * RADIUS <= radius + 1.5 * PATCH_METERS)
            .flat_map(|key| key.sample_sites(&self.heights, self.clearing.as_deref().copied(), 1))
            .filter(|site| (site.position.normalize() - up).length() * RADIUS <= radius)
            .filter_map(|site| {
                let model = models.model(site.species, site.variant)?;
                let (min, max) = model.bounds_from_root();
                let bands = profiles.entry(model.id()).or_insert_with(|| {
                    models
                        .gpu
                        .clearance_profile(model)
                        .into_iter()
                        .map(|(min, max)| (Vec3::from_array(min), Vec3::from_array(max)))
                        .collect()
                });
                Some(TreeClearance {
                    position: site.position,
                    inverse: site.rotation().inverse(),
                    scale: site.scale,
                    min: Vec3::from_array(min),
                    max: Vec3::from_array(max),
                    bands: Arc::clone(bands),
                })
            })
            .collect();
        Some(trees)
    }
}
