//! Connect a finer resident edge to the actual polyline drawn by its neighbor.

use bevy::mesh::VertexAttributeValues as Attribute;
use world_core::coordinates::{source_face_uv, surface_uv};

use super::*;

pub(super) const LEN: usize = 4 * GRID;
const SIDES: [DVec2; 4] = [DVec2::NEG_Y, DVec2::X, DVec2::Y, DVec2::NEG_X];
const CORNERS: [DVec2; 4] = [DVec2::ZERO, DVec2::X, DVec2::ONE, DVec2::Y];

fn coordinates(index: usize) -> (usize, usize) {
    let k = index % GRID;
    match index / GRID {
        0 => (k, 0),
        1 => (GRID, k),
        2 => (GRID - k, GRID),
        _ => (0, GRID - k),
    }
}

pub(super) fn grid_index(index: usize) -> usize {
    let (x, y) = coordinates(index);
    x + y * (GRID + 1)
}

pub(super) fn indices() -> impl Iterator<Item = usize> + Clone {
    (0..LEN).map(grid_index)
}

type Neighbor = Option<(Tile, u64)>;

pub(super) struct Border {
    original: Vec<GroundVertex>,
    stitched: Option<Vec<GroundVertex>>,
    neighbors: [Neighbor; 8],
}

impl Border {
    pub(super) fn new(mesh: &Mesh, anchor: DVec3) -> Self {
        Self {
            original: ground_vertices(mesh, anchor, indices()),
            stitched: None,
            neighbors: [None; 8],
        }
    }

    fn vertices(&self) -> &[GroundVertex] {
        self.stitched.as_deref().unwrap_or(&self.original)
    }
}

fn coarser(
    leaves: &HashMap<Tile, Chunk>,
    parents: &HashMap<Tile, TileShape>,
    tile: Tile,
    probe: DVec2,
) -> Neighbor {
    let (face, uv) = surface_uv(tile.direction(probe));
    // At most one coarser leaf can cover this position. A tile at its
    // own level is excluded even when it has resident descendants.
    let mut level = tile.level;
    let max_coord = (1_u32 << level) - 1;
    let coord = (uv * f64::from(max_coord + 1))
        .as_uvec2()
        .min(UVec2::splat(max_coord));
    let counterpart = Tile {
        face,
        level,
        x: coord.x,
        y: coord.y,
    };
    if leaves.contains_key(&counterpart) || parents.contains_key(&counterpart) {
        return None;
    }
    let (mut x, mut y) = (coord.x, coord.y);
    while level > 0 {
        level -= 1;
        x >>= 1;
        y >>= 1;
        let neighbor = Tile { face, level, x, y };
        if let Some(chunk) = leaves.get(&neighbor) {
            return Some((neighbor, chunk.revision));
        }
    }
    None
}

fn sample_edge(
    leaves: &HashMap<Tile, Chunk>,
    tile: Tile,
    up: DVec3,
    anchor: DVec3,
) -> GroundVertex {
    let neighbor = &leaves[&tile];
    let other_anchor = neighbor.shape.anchor;
    let uv = DVec2::from_array(source_face_uv(tile.face, up.to_array()));
    let xy = (uv / tile.unit() - DVec2::new(f64::from(tile.x), f64::from(tile.y)))
        .clamp(DVec2::ZERO, DVec2::ONE);
    let distance = [xy.y, 1.0 - xy.x, 1.0 - xy.y, xy.x];
    let side = (0..4)
        .min_by(|&a, &b| distance[a].total_cmp(&distance[b]))
        .unwrap();
    let t = [xy.x, xy.y, 1.0 - xy.x, 1.0 - xy.y][side] * GRID as f64;
    let i = (side * GRID + t.floor() as usize) % LEN;
    let edge = neighbor.border.vertices();
    let (a, b) = (edge[i], edge[(i + 1) % LEN]);
    let fraction = t.fract();
    let mix = |x, y| Vec4::from_array(x).lerp(Vec4::from_array(y), fraction as f32);
    let point = |vertex: GroundVertex| Vec3::from_slice(&vertex.position_height).as_dvec3();
    let position = (point(a).lerp(point(b), fraction) + (other_anchor - anchor)).as_vec3();
    let elevation = a.position_height[3].lerp(b.position_height[3], fraction as f32);
    let offset = (material_origin(other_anchor) - material_origin(anchor)).as_vec3();
    let local = mix(a.local, b.local) + offset.extend(0.0);
    GroundVertex {
        position_height: position.extend(elevation).to_array(),
        normal_water: mix(a.normal_water, b.normal_water).to_array(),
        local: local.to_array(),
        geology: mix(a.geology, b.geology).to_array(),
    }
}

pub(super) fn stitch(
    terrain: &mut TerrainSurface,
    meshes: &mut Assets<Mesh>,
    commands: &mut Commands,
) {
    let mut tiles: Vec<_> = terrain.leaves.keys().copied().collect();
    // Fine seams may depend on already-stitched coarse corners.
    tiles.sort_unstable_by_key(|tile| (tile.level, *tile));
    for tile in tiles {
        let leaves = &terrain.leaves;
        let sides = SIDES.map(|axis| {
            coarser(
                leaves,
                &terrain.parents,
                tile,
                DVec2::splat(0.5) + axis * 0.501,
            )
        });
        let corners = std::array::from_fn::<_, 4, _>(|i| {
            // Claim a corner from the coarsest incident tile, including the
            // diagonal. A cube corner has only three incident faces.
            let corner = CORNERS[i];
            let diagonal = corner + (corner - 0.5) * 0.002;
            [
                sides[i],
                sides[(i + 3) % 4],
                coarser(leaves, &terrain.parents, tile, diagonal),
            ]
            .into_iter()
            .flatten()
            .min_by_key(|(tile, _)| (tile.level, *tile))
        });
        let neighbors = std::array::from_fn(|i| if i < 4 { sides[i] } else { corners[i - 4] });
        let chunk = &leaves[&tile];
        if chunk.border.neighbors == neighbors {
            continue;
        }
        let anchor = chunk.shape.anchor;
        let stitched = neighbors.iter().any(Option::is_some).then(|| {
            (0..LEN)
                .map(|i| {
                    let (x, y) = coordinates(i);
                    let owner = if i % GRID == 0 {
                        corners[i / GRID]
                    } else {
                        sides[i / GRID]
                    };
                    let Some((owner, _)) = owner else {
                        return chunk.border.original[i];
                    };
                    let up = tile.direction(DVec2::new(x as f64, y as f64) / GRID as f64);
                    sample_edge(leaves, owner, up, anchor)
                })
                .collect()
        });
        let chunk = terrain.leaves.get_mut(&tile).expect("resident tile");
        chunk.border.stitched = stitched;
        chunk.border.neighbors = neighbors;
        terrain.revision += 1;
        chunk.revision = terrain.revision;
        let mut mesh = meshes.get_mut(&chunk.mesh).expect("resident terrain mesh");
        apply(&mut mesh, tile, anchor, chunk.border.vertices());
        commands
            .entity(chunk.entity)
            .insert(mesh.get_aabb().expect("terrain mesh bounds"));
        if chunk.points.is_some() {
            chunk.points = Some(point_grid(&mesh, anchor));
        }
    }
}

fn apply(mesh: &mut Mesh, tile: Tile, anchor: DVec3, seam: &[GroundVertex]) {
    let upper = (GRID + 1).pow(2);
    let pairs = || {
        seam.iter()
            .enumerate()
            .map(|(i, v)| (grid_index(i), upper + i, v))
    };
    let depth = skirt_depth(tile);
    let lowered = |v: &GroundVertex| {
        let relative = Vec3::from_slice(&v.position_height).as_dvec3();
        let world = anchor + relative;
        relative - world.normalize() * depth
    };
    if let Some(Attribute::Float32x3(values)) = mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION) {
        for (i, j, v) in pairs() {
            values[i] = Vec3::from_slice(&v.position_height).to_array();
            values[j] = lowered(v).as_vec3().to_array();
        }
    }
    if let Some(Attribute::Float32x3(values)) = mesh.attribute_mut(Mesh::ATTRIBUTE_NORMAL) {
        for (i, j, v) in pairs() {
            values[i] = Vec3::from_slice(&v.normal_water).to_array();
            values[j] = values[i];
        }
    }
    if let Some(Attribute::Float32x4(values)) = mesh.attribute_mut(Mesh::ATTRIBUTE_COLOR) {
        for (i, j, v) in pairs() {
            let world = anchor + Vec3::from_slice(&v.position_height).as_dvec3();
            values[i] = world.as_vec3().extend(v.position_height[3]).to_array();
            values[j] = (anchor + lowered(v))
                .as_vec3()
                .extend(v.position_height[3] - depth as f32)
                .to_array();
        }
    }
    if let Some(Attribute::Float32x3(values)) = mesh.attribute_mut(GEOLOGY_ATTRIBUTE) {
        for (i, j, v) in pairs() {
            values[i] = Vec3::from_slice(&v.geology).to_array();
            values[j] = values[i];
        }
    }
    if let Some(Attribute::Float32x2(values)) = mesh.attribute_mut(Mesh::ATTRIBUTE_UV_0) {
        for (i, j, v) in pairs() {
            values[i] = [v.local[0], v.local[1]];
            values[j] = values[i];
        }
    }
    if let Some(Attribute::Float32x2(values)) = mesh.attribute_mut(Mesh::ATTRIBUTE_UV_1) {
        for (i, j, v) in pairs() {
            values[i] = [v.local[2], v.normal_water[3]];
            values[j] = values[i];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_lod_stitches_to_the_neighbor_polyline_on_and_across_faces() {
        let heights = SurfaceHeights::load(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets"),
        );
        for fine in [
            Tile {
                face: 1,
                level: 8,
                x: 128,
                y: 130,
            },
            Tile {
                face: 1,
                level: 8,
                x: 0,
                y: 130,
            },
        ] {
            let (face, uv) = surface_uv(fine.direction(DVec2::new(-0.001, 0.5)));
            let cell = (uv * 64.0).as_uvec2().min(UVec2::splat(63));
            let coarse = Tile {
                face,
                level: 6,
                x: cell.x,
                y: cell.y,
            };
            let prepared = PreparedTile::build(coarse, &heights, true);
            let coarse_anchor = prepared.shape.anchor;
            let fine_anchor = fine.anchor(&heights);
            let leaves = HashMap::from([(
                coarse,
                Chunk {
                    entity: Entity::PLACEHOLDER,
                    shape: prepared.shape,
                    border: prepared.border,
                    revision: 1,
                    mesh: Handle::default(),
                    points: None,
                },
            )]);
            assert_eq!(
                coarser(&leaves, &HashMap::new(), fine, DVec2::new(-0.001, 0.5)),
                Some((coarse, 1))
            );
            let edge = leaves[&coarse].border.vertices();
            for y in 0..=GRID {
                let up = fine.direction(DVec2::new(0.0, y as f64 / GRID as f64));
                let stitched = sample_edge(&leaves, coarse, up, fine_anchor);
                let world = fine_anchor + Vec3::from_slice(&stitched.position_height).as_dvec3();
                assert!((0..LEN).any(|i| {
                    let a = coarse_anchor + Vec3::from_slice(&edge[i].position_height).as_dvec3();
                    let b = coarse_anchor
                        + Vec3::from_slice(&edge[(i + 1) % LEN].position_height).as_dvec3();
                    let t = ((world - a).dot(b - a) / b.distance_squared(a)).clamp(0.0, 1.0);
                    world.distance(a.lerp(b, t)) < 0.003
                }));
            }
        }
    }
}
