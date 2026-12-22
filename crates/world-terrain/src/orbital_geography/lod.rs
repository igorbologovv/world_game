//! Restricted quadtree of geography tiles with crack-free shared boundaries.
//!
//! Leaves cover the sphere exactly once. Edge neighbors differ by at most one
//! level. A boundary vertex takes its value from the coarsest leaf touching
//! it: copied when it is one of that leaf's vertices, otherwise placed on that
//! leaf's straight boundary segment. Every leaf sharing a point therefore
//! rasterizes the same boundary, whatever their levels, and the tiles' own
//! interiors keep their sampled detail.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use bevy::math::{DVec2, DVec3, Vec3};
use igor_renderer::terrain::GroundVertex;

use crate::terrain_surface::{Tile, GRID};

/// Vertex payloads: geology (also the production view), macrorelief and bedrock.
pub(super) const PAYLOADS: usize = 4;
pub(super) const GEOLOGY: usize = 0;
pub(super) const MACRORELIEF: usize = 1;
pub(super) const BEDROCK: usize = 2;
pub(super) const COAST: usize = 3;

pub(super) type Vertices = Arc<[GroundVertex]>;

/// Tile data sampled without reference to its neighbors.
#[derive(Clone)]
pub(super) struct Node {
    /// Planet-fixed origin of the tile-local positions.
    pub anchor: DVec3,
    /// Planet-fixed center of a sphere that contains every vertex.
    pub center: DVec3,
    /// Radius of that sphere.
    pub bound: f64,
    /// Difference between the highest and lowest vertex elevation.
    pub relief: f64,
    /// Whether any vertex is dry. Fully marine tiles are left to the ocean.
    pub land: bool,
    /// Most the drawn terrain departs from an analytical landscape's
    /// terrain under its water, where that is a significant share of the
    /// water's depth (m); 0 where the tile resolves its water.
    pub water_error: f64,
    pub native: [Option<Vertices>; PAYLOADS],
    /// River water ribbon inside the tile.
    pub water: Option<Arc<super::water::WaterMesh>>,
}

struct Leaf {
    node: Node,
    stitched: [Option<Vertices>; PAYLOADS],
}

#[derive(Default)]
pub(super) struct Quadtree {
    leaves: HashMap<Tile, Leaf>,
    parents: HashMap<Tile, Node>,
}

impl Quadtree {
    pub fn is_empty(&self) -> bool {
        self.leaves.is_empty()
    }

    pub fn leaf_count(&self) -> usize {
        self.leaves.len()
    }

    pub fn is_leaf(&self, tile: Tile) -> bool {
        self.leaves.contains_key(&tile)
    }

    /// Leaves with their sampled node and boundary-matched payloads.
    pub fn leaves(&self) -> impl Iterator<Item = (Tile, &Node, &[Option<Vertices>; PAYLOADS])> {
        self.leaves
            .iter()
            .map(|(&tile, leaf)| (tile, &leaf.node, &leaf.stitched))
    }

    /// Internal nodes whose four children are all leaves.
    pub fn mergeable(&self) -> impl Iterator<Item = (Tile, &Node)> {
        self.parents.iter().filter_map(|(&tile, node)| {
            tile.children()
                .iter()
                .all(|child| self.leaves.contains_key(child))
                .then_some((tile, node))
        })
    }

    /// Replace everything with the six cube-face roots.
    pub fn set_roots(&mut self, roots: Vec<(Tile, Node)>) -> Vec<Tile> {
        self.leaves.clear();
        self.parents.clear();
        let tiles = roots.iter().map(|(tile, _)| *tile).collect();
        for (tile, node) in roots {
            self.insert(tile, node);
        }
        tiles
    }

    fn insert(&mut self, tile: Tile, node: Node) {
        let stitched = node.native.clone();
        self.leaves.insert(tile, Leaf { node, stitched });
    }

    /// The leaf containing a cube-face coordinate.
    fn leaf_at(&self, face: usize, uv: DVec2) -> Option<Tile> {
        let mut level = 0;
        loop {
            let tile = Tile::containing(face, uv, level);
            if self.leaves.contains_key(&tile) {
                return Some(tile);
            }
            if !self.parents.contains_key(&tile) {
                return None;
            }
            level += 1;
        }
    }

    /// Leaves across the middle of each edge, one per edge.
    fn edge_neighbors(&self, tile: Tile) -> impl Iterator<Item = Tile> + '_ {
        [
            DVec2::new(0.5, -0.25),
            DVec2::new(1.25, 0.5),
            DVec2::new(0.5, 1.25),
            DVec2::new(-0.25, 0.5),
        ]
        .into_iter()
        .filter_map(move |local| {
            let (face, uv) = tile.locate(local);
            self.leaf_at(face, uv)
        })
    }

    /// Leaves across the boundary of a tile region at its children's level,
    /// two per edge.
    fn region_neighbors(&self, tile: Tile) -> impl Iterator<Item = Tile> + '_ {
        [
            (0.25, -0.125),
            (0.75, -0.125),
            (1.125, 0.25),
            (1.125, 0.75),
            (0.25, 1.125),
            (0.75, 1.125),
            (-0.125, 0.25),
            (-0.125, 0.75),
        ]
        .into_iter()
        .filter_map(move |(x, y)| {
            let (face, uv) = tile.locate(DVec2::new(x, y));
            self.leaf_at(face, uv)
        })
    }

    /// Coarser edge neighbors that must split before this leaf can.
    pub fn split_blockers(&self, tile: Tile) -> Vec<Tile> {
        let mut blockers: Vec<_> = self
            .edge_neighbors(tile)
            .filter(|neighbor| neighbor.level() < tile.level())
            .collect();
        blockers.sort_unstable();
        blockers.dedup();
        blockers
    }

    /// Whether merging keeps every edge neighbor within one level, including
    /// neighbors about to split.
    pub fn can_merge(&self, parent: Tile, splitting: impl Fn(Tile) -> bool) -> bool {
        let child_level = parent.level() + 1;
        parent
            .children()
            .iter()
            .all(|child| self.leaves.contains_key(child))
            && self.region_neighbors(parent).all(|neighbor| {
                neighbor.level() < child_level
                    || (neighbor.level() == child_level && !splitting(neighbor))
            })
    }

    /// Replace a leaf with its children if edge balance still holds.
    pub fn split(&mut self, parent: Tile, children: Vec<(Tile, Node)>) -> bool {
        if !self.leaves.contains_key(&parent) || !self.split_blockers(parent).is_empty() {
            return false;
        }
        let leaf = self.leaves.remove(&parent).expect("checked leaf");
        self.parents.insert(parent, leaf.node);
        for (tile, node) in children {
            self.insert(tile, node);
        }
        true
    }

    /// Replace four leaves with their retained parent.
    pub fn merge(&mut self, parent: Tile) -> bool {
        self.merge_retaining(parent).is_some()
    }

    /// [`Self::merge`], returning the four children it removed so that a
    /// later split of the same parent can reuse their samples.
    pub fn merge_retaining(&mut self, parent: Tile) -> Option<Vec<(Tile, Node)>> {
        if !self.can_merge(parent, |_| false) {
            return None;
        }
        let node = self.parents.remove(&parent)?;
        let children = parent
            .children()
            .into_iter()
            .filter_map(|child| self.leaves.remove(&child).map(|leaf| (child, leaf.node)))
            .collect();
        self.insert(parent, node);
        Some(children)
    }

    /// Add a payload sampled later, to a leaf or a retained parent.
    pub fn add_payload(&mut self, tile: Tile, index: usize, vertices: Vertices) -> bool {
        if let Some(leaf) = self.leaves.get_mut(&tile) {
            leaf.node.native[index] = Some(vertices);
            return true;
        }
        if let Some(node) = self.parents.get_mut(&tile) {
            node.native[index] = Some(vertices);
        }
        false
    }

    /// Leaves touching a tile's boundary, and for each boundary vertex the
    /// coarser leaf that owns it.
    fn neighborhood(&self, tile: Tile) -> (HashSet<Tile>, Vec<(usize, Tile)>) {
        let mut touching = HashSet::new();
        let mut owners = Vec::new();
        for (index, x, y) in boundary() {
            let neighbors = self.touching_at(tile, grid_local(x, y));
            let owner = neighbors
                .iter()
                .copied()
                .filter(|neighbor| neighbor.level() < tile.level())
                .min_by_key(|&neighbor| (neighbor.level(), neighbor));
            if let Some(owner) = owner {
                owners.push((index, owner));
            }
            touching.extend(neighbors);
        }
        (touching, owners)
    }

    /// Other leaves that contain a boundary point of a tile.
    fn touching_at(&self, tile: Tile, local: DVec2) -> Vec<Tile> {
        // Far inside any neighbor cell, far above round-off, in tile units.
        let step = 1e-4;
        let mut neighbors = Vec::new();
        for offset in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
            let probe = local + DVec2::from(offset) * step;
            if (0.0..=1.0).contains(&probe.x) && (0.0..=1.0).contains(&probe.y) {
                continue;
            }
            let (face, uv) = tile.locate(probe);
            if let Some(neighbor) = self.leaf_at(face, uv) {
                if neighbor != tile && !neighbors.contains(&neighbor) {
                    neighbors.push(neighbor);
                }
            }
        }
        neighbors
    }

    /// Recompute boundary-matched payloads after the leaves listed changed.
    /// Leaves are processed from coarse to fine so that owners are final
    /// before the finer leaves that copy them.
    pub fn restitch(&mut self, changed: &[Tile]) {
        let mut dirty: BTreeSet<(u8, Tile)> = BTreeSet::new();
        for &tile in changed {
            if self.leaves.contains_key(&tile) {
                dirty.insert((tile.level(), tile));
                for neighbor in self.neighborhood(tile).0 {
                    dirty.insert((neighbor.level(), neighbor));
                }
            }
        }
        let mut forced: HashSet<Tile> = changed.iter().copied().collect();
        while let Some((_, tile)) = dirty.pop_first() {
            let Some(leaf) = self.leaves.get(&tile) else {
                continue;
            };
            let (touching, owners) = self.neighborhood(tile);
            let mut stitched = leaf.node.native.clone();
            if !owners.is_empty() {
                for (index, slot) in stitched.iter_mut().enumerate() {
                    *slot = slot.as_ref().and_then(|native| {
                        self.stitch(tile, &leaf.node, native, index, &owners)
                    });
                }
            }
            let leaf = self.leaves.get_mut(&tile).expect("present leaf");
            let differs = stitched
                .iter()
                .zip(&leaf.stitched)
                .any(|(new, old)| !same(new.as_deref(), old.as_deref()));
            if differs {
                // Keep the previous allocation when the values are equal, so
                // resident GPU tiles are not uploaded again.
                for (new, old) in stitched.into_iter().zip(leaf.stitched.iter_mut()) {
                    if !same(new.as_deref(), old.as_deref()) {
                        *old = new;
                    }
                }
            }
            if differs || forced.remove(&tile) {
                for neighbor in touching {
                    if neighbor.level() > tile.level() {
                        dirty.insert((neighbor.level(), neighbor));
                    }
                }
            }
        }
    }

    /// Copy of a native payload whose boundary follows its owners.
    fn stitch(
        &self,
        tile: Tile,
        node: &Node,
        native: &Vertices,
        payload: usize,
        owners: &[(usize, Tile)],
    ) -> Option<Vertices> {
        let mut vertices = native.to_vec();
        for &(index, owner) in owners {
            let owner_leaf = self.leaves.get(&owner)?;
            let owner_vertices = owner_leaf.stitched[payload].as_ref()?;
            let direction = tile.direction(grid_local(index % (GRID + 1), index / (GRID + 1)));
            let (a, b, t) = owner_segment(owner, direction);
            let (a, b) = (&owner_vertices[a], &owner_vertices[b]);
            let anchor = owner_leaf.node.anchor;
            let planet = |v: &GroundVertex| anchor + Vec3::from_slice(&v.position_height[..3]).as_dvec3();
            let position = planet(a).lerp(planet(b), t);
            let mix = |x: f32, y: f32| x + (y - x) * t as f32;
            let near = if t < 0.5 { a } else { b };
            let normal = Vec3::from_slice(&a.normal_water[..3])
                .lerp(Vec3::from_slice(&b.normal_water[..3]), t as f32)
                .normalize_or(Vec3::from_slice(&near.normal_water[..3]));
            let local = (position - node.anchor).as_vec3();
            let vertex = &mut vertices[index];
            vertex.position_height = [
                local.x,
                local.y,
                local.z,
                mix(a.position_height[3], b.position_height[3]),
            ];
            vertex.normal_water = [normal.x, normal.y, normal.z, near.normal_water[3]];
            // Unused lanes carry the tile-local position. Macrorelief lanes
            // are continuous and interpolate; packed codes copy the nearer owner.
            if payload == MACRORELIEF {
                vertex.normal_water[3] = mix(a.normal_water[3], b.normal_water[3]);
                vertex.local = [
                    mix(a.local[0], b.local[0]),
                    mix(a.local[1], b.local[1]),
                    local.z,
                    mix(a.local[3], b.local[3]),
                ];
            } else if payload == COAST {
                // Coastal distance and band interpolate; codes are copied.
                vertex.local = [
                    mix(a.local[0], b.local[0]),
                    mix(a.local[1], b.local[1]),
                    local.z,
                    near.local[3],
                ];
            } else {
                vertex.local = [local.x, local.y, local.z, near.local[3]];
            }
        }
        Some(vertices.into())
    }
}

fn same(a: Option<&[GroundVertex]>, b: Option<&[GroundVertex]>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            let bits = |v: &GroundVertex| {
                [v.position_height, v.normal_water, v.local].map(|lane| lane.map(f32::to_bits))
            };
            std::ptr::eq(a, b) || (a.len() == b.len() && a.iter().zip(b).all(|(a, b)| bits(a) == bits(b)))
        }
        _ => false,
    }
}

fn grid_local(x: usize, y: usize) -> DVec2 {
    DVec2::new(x as f64, y as f64) / GRID as f64
}

/// Boundary vertices as (index, x, y).
fn boundary() -> impl Iterator<Item = (usize, usize, usize)> {
    (0..=GRID).flat_map(|y| {
        (0..=GRID).filter_map(move |x| {
            (x == 0 || y == 0 || x == GRID || y == GRID).then_some((y * (GRID + 1) + x, x, y))
        })
    })
}

/// The owner's boundary vertices on either side of a point on its
/// boundary, and the point's parameter between them. Face coordinates map
/// exactly between tiles, so every leaf at the point finds the same chord.
fn owner_segment(owner: Tile, direction: DVec3) -> (usize, usize, f64) {
    let grid = GRID as f64;
    let local = (owner.local_of(direction) * grid).clamp(DVec2::ZERO, DVec2::splat(grid));
    // The coordinate across the nearest edge is fixed; the other runs along it.
    let vertical = local.x.min(grid - local.x) <= local.y.min(grid - local.y);
    let (across, along) = if vertical {
        (local.x, local.y)
    } else {
        (local.y, local.x)
    };
    let across = if across < 0.5 * grid { 0 } else { GRID };
    let step = (along.floor() as usize).min(GRID - 1);
    let index = |s: usize| {
        if vertical {
            s * (GRID + 1) + across
        } else {
            across * (GRID + 1) + s
        }
    };
    (index(step), index(step + 1), along - step as f64)
}

/// The boundary as a closed ring of (index, x, y), counterclockwise in face coordinates.
#[cfg(test)]
fn ring() -> impl Iterator<Item = (usize, usize, usize)> {
    let bottom = (0..GRID).map(|x| (x, 0));
    let right = (0..GRID).map(|y| (GRID, y));
    let top = (0..GRID).map(|x| (GRID - x, GRID));
    let left = (0..GRID).map(|y| (0, GRID - y));
    bottom
        .chain(right)
        .chain(top)
        .chain(left)
        .map(|(x, y)| (y * (GRID + 1) + x, x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A synthetic tile whose geometry is a smooth function of direction, so
    /// that only the stitching can make shared boundaries agree.
    fn node(tile: Tile) -> Node {
        let radius = 1_000_000.0;
        let anchor = tile.direction(DVec2::splat(0.5)) * radius;
        // Coarser tiles sample a smoother surface, as filtered terrain does.
        let amplitude = 2_000.0 * (1.0 - 0.05 * f64::from(tile.level()));
        let vertices: Vec<_> = (0..=GRID)
            .flat_map(|y| (0..=GRID).map(move |x| (x, y)))
            .map(|(x, y)| {
                let direction = tile.direction(grid_local(x, y));
                let height = amplitude * (7.0 * direction.x).sin() * (5.0 * direction.y).cos();
                let position = direction * (radius + height);
                let local = (position - anchor).as_vec3();
                GroundVertex {
                    position_height: [local.x, local.y, local.z, height as f32],
                    normal_water: [direction.x as f32, direction.y as f32, direction.z as f32, 7.0],
                    local: [local.x, local.y, local.z, 3.0],
                }
            })
            .collect();
        let vertices: Vertices = vertices.into();
        Node {
            anchor,
            center: anchor,
            bound: 0.0,
            relief: 2.0 * amplitude,
            land: true,
            water_error: 0.0,
            native: [Some(vertices.clone()), Some(vertices), None, None],
            water: None,
        }
    }

    fn split(tree: &mut Quadtree, tile: Tile) -> bool {
        let children = tile.children().map(|child| (child, node(child))).into();
        let done = tree.split(tile, children);
        if done {
            tree.restitch(&tile.children());
        }
        done
    }

    /// Planet position of every boundary vertex of every leaf, by tile-local position.
    fn boundary_positions(tree: &Quadtree) -> Vec<(Tile, DVec2, DVec3)> {
        let mut out = Vec::new();
        for (tile, node, stitched) in tree.leaves() {
            let vertices = stitched[0].as_ref().unwrap();
            for (index, x, y) in boundary() {
                let v = &vertices[index];
                let position = node.anchor + Vec3::from_slice(&v.position_height[..3]).as_dvec3();
                out.push((tile, grid_local(x, y), position));
            }
        }
        out
    }

    /// Every boundary vertex lies on the rasterized boundary of every other
    /// leaf that touches it: on one of its boundary segments.
    fn assert_watertight(tree: &Quadtree) {
        let segments: HashMap<Tile, Vec<(DVec3, DVec3)>> = tree
            .leaves()
            .map(|(tile, node, stitched)| {
                let vertices = stitched[0].as_ref().unwrap();
                let ids: Vec<_> = ring().map(|(index, _, _)| index).collect();
                let points: Vec<_> = ids
                    .iter()
                    .map(|&i| {
                        node.anchor + Vec3::from_slice(&vertices[i].position_height[..3]).as_dvec3()
                    })
                    .collect();
                let segments = (0..points.len())
                    .map(|i| (points[i], points[(i + 1) % points.len()]))
                    .collect();
                (tile, segments)
            })
            .collect();
        let mut checked = 0;
        for (tile, local, position) in boundary_positions(tree) {
            for neighbor in tree.touching_at(tile, local) {
                let distance = segments[&neighbor]
                    .iter()
                    .map(|&(a, b)| {
                        let span = b - a;
                        let t = ((position - a).dot(span) / span.length_squared()).clamp(0.0, 1.0);
                        position.distance(a + span * t)
                    })
                    .fold(f64::INFINITY, f64::min);
                // f32 tile-local storage at this radius rounds to centimeters.
                assert!(distance < 0.05, "{tile:?} vs {neighbor:?}: gap {distance} m");
                checked += 1;
            }
        }
        assert!(checked > 0);
    }

    fn roots() -> Quadtree {
        let mut tree = Quadtree::default();
        let tiles = tree.set_roots((0..6).map(|face| (Tile::root(face), node(Tile::root(face)))).collect());
        tree.restitch(&tiles);
        tree
    }

    #[test]
    fn mixed_levels_share_identical_boundaries_across_faces() {
        let mut tree = roots();
        // Refine toward a cube corner so that levels mix on three faces.
        let corner = DVec3::new(1.0, 1.0, 1.0).normalize();
        for _ in 0..5 {
            let leaves: Vec<_> = tree.leaves().map(|(tile, _, _)| tile).collect();
            for tile in leaves {
                let center = tile.direction(DVec2::splat(0.5));
                if center.angle_between(corner) < 1.6 * tile.unit() && tree.is_leaf(tile) {
                    for blocker in tree.split_blockers(tile) {
                        split(&mut tree, blocker);
                    }
                    split(&mut tree, tile);
                }
            }
        }
        let levels: HashSet<_> = tree.leaves().map(|(tile, _, _)| tile.level()).collect();
        assert!(levels.len() >= 4, "{levels:?}");
        assert_watertight(&tree);
        // Edge balance holds everywhere.
        for (tile, _, _) in tree.leaves() {
            for neighbor in tree.edge_neighbors(tile) {
                assert!(tile.level().abs_diff(neighbor.level()) <= 1);
            }
        }
    }

    #[test]
    fn deep_refinement_on_a_face_edge_stays_watertight() {
        let mut tree = roots();
        // A point on the edge between faces 1 and 2, refined to level 17.
        let target = DVec3::new(0.3, 1.0, 1.0).normalize();
        for _ in 0..17 {
            let leaves: Vec<_> = tree.leaves().map(|(tile, _, _)| tile).collect();
            for tile in leaves {
                let (face, uv) = world_core::coordinates::surface_uv(target);
                let near = Tile::containing(face, uv, tile.level()) == tile
                    || tile.direction(DVec2::splat(0.5)).angle_between(target) < 1.5 * tile.unit();
                if near && tree.is_leaf(tile) {
                    let mut stack = vec![tile];
                    while let Some(next) = stack.last().copied() {
                        let blockers = tree.split_blockers(next);
                        if blockers.is_empty() {
                            stack.pop();
                            if tree.is_leaf(next) {
                                split(&mut tree, next);
                            }
                        } else {
                            stack.extend(blockers);
                        }
                    }
                }
            }
        }
        let finest = tree.leaves().map(|(tile, _, _)| tile.level()).max().unwrap();
        assert!(finest >= 17, "{finest}");
        assert_watertight(&tree);
    }

    #[test]
    fn balance_blocks_splits_and_merges_and_merging_restores_boundaries() {
        let mut tree = roots();
        let root = Tile::root(1);
        assert!(split(&mut tree, root));
        let child = root.children()[0];
        // A child on the face edge needs the coarser neighbor faces split first.
        assert!(!split(&mut tree, child));
        for blocker in tree.split_blockers(child) {
            assert!(split(&mut tree, blocker));
        }
        assert!(split(&mut tree, child));
        let grandchild = child.children()[0];
        // A grandchild on the face edge needs the coarser neighbor face split first.
        let blockers = tree.split_blockers(grandchild);
        assert!(!blockers.is_empty());
        assert!(!split(&mut tree, grandchild));
        for blocker in blockers {
            assert!(split(&mut tree, blocker));
        }
        assert!(split(&mut tree, grandchild));
        // The root cannot merge while a grandchild is subdivided.
        assert!(!tree.can_merge(root, |_| false));
        assert_watertight(&tree);
        assert!(tree.merge(grandchild));
        tree.restitch(&[grandchild]);
        assert_watertight(&tree);
        // A neighbor about to split also blocks a merge.
        assert!(!tree.can_merge(child, |tile| tile.level() == 2));
        assert!(tree.merge(child));
        tree.restitch(&[child]);
        assert_watertight(&tree);
    }

    #[test]
    fn unchanged_boundaries_keep_their_allocation() {
        let mut tree = roots();
        split(&mut tree, Tile::root(2));
        let before: HashMap<_, _> = tree
            .leaves()
            .map(|(tile, _, stitched)| (tile, stitched[0].clone().unwrap()))
            .collect();
        tree.restitch(&[Tile::root(2).children()[1]]);
        for (tile, _, stitched) in tree.leaves() {
            assert!(Arc::ptr_eq(&before[&tile], stitched[0].as_ref().unwrap()));
        }
        // Without coarser owners a leaf shares its native allocation.
        let child = Tile::root(2).children()[3];
        let (_, node, stitched) = tree.leaves().find(|(tile, _, _)| *tile == child).unwrap();
        let (_, owners) = tree.neighborhood(child);
        assert_eq!(
            owners.is_empty(),
            Arc::ptr_eq(node.native[0].as_ref().unwrap(), stitched[0].as_ref().unwrap())
        );
    }
}
