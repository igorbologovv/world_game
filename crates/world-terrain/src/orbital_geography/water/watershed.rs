//! Water surfaces for the watershed, using the same stage and wetted widths
//! as the carved bed. Terrain depth testing exposes the shoreline.

use igor_renderer::planet_generation::rivers::WaterReach;

use super::{bevy_vec, color, DVec2, DVec3, Tile, WaterMesh};

/// Minimum bankfull width as a fraction of the terrain sample spacing.
pub(super) const MIN_BANKFULL_FRACTION: f64 = 0.84;

#[derive(Clone, Copy)]
struct Vertex {
    position: DVec3,
    discharge: f64,
}

pub(super) fn build(
    tile: Tile,
    anchor: DVec3,
    radius: f64,
    footprint: f64,
    reaches: &[WaterReach],
) -> Option<WaterMesh> {
    let corners = [DVec2::ZERO, DVec2::X, DVec2::ONE, DVec2::Y].map(|uv| tile.direction(uv));
    let center = tile.direction(DVec2::splat(0.5));
    let planes: [DVec3; 4] = std::array::from_fn(|i| {
        let plane = corners[i].cross(corners[(i + 1) % 4]).normalize();
        plane * plane.dot(center).signum()
    });
    let mut mesh = WaterMesh {
        positions: Vec::new(),
        normals: Vec::new(),
        colors: Vec::new(),
        indices: Vec::new(),
    };
    for reach in reaches {
        let path = &reach.vertices;
        if path.len() < 2 {
            continue;
        }
        let direction = |i: usize| bevy_vec(path[i].point);
        let section = |i: usize| {
            let v = path[i];
            let p = direction(i);
            let mut incoming = (p - direction(i.saturating_sub(1))).normalize_or_zero();
            let mut outgoing = (direction((i + 1).min(path.len() - 1)) - p).normalize_or_zero();
            if i == 0 {
                incoming = outgoing;
            }
            if i + 1 == path.len() {
                outgoing = incoming;
            }
            let tangent = (incoming + outgoing).normalize_or_zero();
            let across = tangent.cross(p).normalize_or_zero() / incoming.dot(tangent).max(0.5);
            let width = 2.0 * f64::from(v.half_bankfull_m) / footprint;
            let resolved =
                ((width - MIN_BANKFULL_FRACTION) / (1.80 - MIN_BANKFULL_FRACTION)).clamp(0.0, 1.0);
            let resolved = resolved * resolved * (3.0 - 2.0 * resolved);
            // Slightly overlap the bank so the depth test, including the
            // terrain's sub-triangle interpolation, determines the wet edge.
            let half = resolved * 1.08 * f64::from(v.half_wet_m);
            let stage = radius + f64::from(v.water_surface_m);
            let bank = [-half, half].map(|x| Vertex {
                position: (p + across * (x / radius)).normalize() * stage,
                discharge: f64::from(v.discharge_m3_s),
            });
            (bank, half)
        };

        let (mut a, mut half_a) = section(0);
        for i in 1..path.len() {
            let (b, half_b) = section(i);
            if half_a > 0.0 {
                add_triangle(&mut mesh, planes, anchor, [a[0], a[1], b[0]]);
            }
            if half_b > 0.0 {
                add_triangle(&mut mesh, planes, anchor, [b[0], a[1], b[1]]);
            }
            (a, half_a) = (b, half_b);
        }
    }
    (!mesh.indices.is_empty()).then_some(mesh)
}

fn add_triangle(mesh: &mut WaterMesh, planes: [DVec3; 4], anchor: DVec3, triangle: [Vertex; 3]) {
    let distances = planes.map(|plane| triangle.map(|v| plane.dot(v.position)));
    if distances.iter().any(|d| d.iter().all(|&d| d < 0.0)) {
        return;
    }
    if distances.iter().all(|d| d.iter().all(|&d| d >= 0.0)) {
        emit(mesh, anchor, &triangle);
        return;
    }

    // Clip the whole surface, including its banks. Interpolating on the
    // original triangle hits the same boundary plane from an adjacent tile.
    let mut polygon = Vec::from(triangle);
    let mut scratch = Vec::with_capacity(7);
    for plane in planes {
        clip(&polygon, plane, &mut scratch);
        std::mem::swap(&mut polygon, &mut scratch);
        if polygon.len() < 3 {
            return;
        }
    }
    emit(mesh, anchor, &polygon);
}

fn clip(polygon: &[Vertex], plane: DVec3, output: &mut Vec<Vertex>) {
    output.clear();
    let mut a = *polygon.last().unwrap();
    let mut da = plane.dot(a.position);
    for &b in polygon {
        let db = plane.dot(b.position);
        if (da < 0.0) != (db < 0.0) {
            let t = da / (da - db);
            output.push(Vertex {
                position: a.position.lerp(b.position, t),
                discharge: a.discharge + (b.discharge - a.discharge) * t,
            });
        }
        if db >= 0.0 {
            output.push(b);
        }
        (a, da) = (b, db);
    }
}

fn emit(mesh: &mut WaterMesh, anchor: DVec3, polygon: &[Vertex]) {
    let base = mesh.positions.len() as u32;
    for v in polygon {
        mesh.positions
            .push((v.position - anchor).as_vec3().to_array());
        mesh.normals
            .push(v.position.normalize().as_vec3().to_array());
        mesh.colors.push(color(v.discharge));
    }
    for i in 1..polygon.len() as u32 - 1 {
        mesh.indices
            .extend_from_slice(&[base, base + i, base + i + 1]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_tiles_split_the_water_surface_at_identical_positions_and_levels() {
        let triangle = [
            DVec3::new(-3.0, 4.0, 200.0),
            DVec3::new(1.0, 2.0, 190.0),
            DVec3::new(1.0, 6.0, 180.0),
        ]
        .map(|position| Vertex {
            position,
            discharge: 2.0,
        });
        let boundary = |plane| {
            let mut clipped = Vec::new();
            clip(&triangle, plane, &mut clipped);
            assert!(clipped.iter().all(|v| plane.dot(v.position) >= 0.0));
            clipped
                .into_iter()
                .filter(|v| v.position.x == 0.0)
                .map(|v| v.position)
                .collect::<Vec<_>>()
        };
        let boundary_left = boundary(-DVec3::X);
        assert_eq!(boundary_left.len(), 2);
        assert_eq!(boundary_left, boundary(DVec3::X));
        assert_eq!(boundary_left[0].z, 185.0);
        assert_eq!(boundary_left[1].z, 192.5);
    }
}
