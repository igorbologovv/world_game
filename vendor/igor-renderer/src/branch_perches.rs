//! Branch contacts for fauna, derived without modifying forest point-cache inputs.

use std::collections::HashMap;

use glam::{Vec2, Vec3};

use crate::trees::TreeGeometry;

pub(crate) fn contacts(tree: &TreeGeometry, top: f32) -> [Option<Vec3>; 4] {
    let mut contacts = [None; 4];
    let mut scores = [0.0; 4];
    let mut foliage = HashMap::new();
    for surface in &tree.patches {
        let normal_y = surface.plane[1];
        if normal_y < 0.62 {
            continue;
        }
        let leaf = *foliage.entry(surface.material).or_insert_with(|| {
            let uv = surface.point_sample_uv(Vec2::splat(1.0 / 3.0));
            tree.sample_mesh_material(surface.material, uv).1
        });
        if leaf {
            continue;
        }
        let (origin, u, v) = surface.point_sample_triangle();
        let point = origin + (u + v) / 3.0;
        let x = point.x - 8.0;
        let z = point.z - 8.0;
        let reach = x.hypot(z);
        if point.y < (top * 0.28).max(1.7) || reach < 0.9 {
            continue;
        }
        let quadrant = usize::from(x >= 0.0) + usize::from(z >= 0.0) * 2;
        let size = u.cross(v).length().sqrt().min(0.7);
        let score = reach * (0.82 + 0.18 * normal_y) + point.y * 0.19 + size * 0.6;
        if score > scores[quadrant] {
            contacts[quadrant] = Some(point);
            scores[quadrant] = score;
        }
    }
    contacts
}
