//! Igor_renderer's hardware hybrid forest, embedded on a caller-owned device.

mod gpu;
mod dense_points;
mod packed_points;
mod packed_cache;
pub mod las_import;
mod procedural_points;
mod directional_index;
mod shadow_receiver;
mod point_gpu;
/// Procedural point ocean for caller-owned color and depth attachments.
pub mod ocean;
/// Experimental native point terrain.
pub mod terrain;
/// GPU-driven terrain projection and visibility with resident heightfield tiles.
pub mod terrain_gpu;
pub mod plant_gpu;
pub use point_gpu::{PointRenderer,PointRegion,PointView,PointWork};
mod scene_canopy;
mod shadow;
mod tree_texture;
mod trees;
mod branch_perches;

/// Math types used by the upstream pipeline.
pub use glam;
pub use gpu::{PipelineKey, RegionDraw, Renderer};

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use scene_canopy::{Canopy, Draw, Geometry, Template};
use std::{error::Error, ops::Range, path::Path};

/// Indexed source geometry for a procedural tree material.
pub struct MeshPart {
    /// Model-space positions in meters.
    pub positions: Vec<[f32; 3]>,
    /// One model-space normal per position.
    pub normals: Vec<[f32; 3]>,
    /// One repeating color texture coordinate per position.
    pub uvs: Vec<[f32; 2]>,
    /// Triangle-list indices into the vertex arrays.
    pub indices: Vec<u32>,
    /// The sRGB base color texture and linear alpha channel.
    pub color: image::RgbaImage,
    /// Linear color and alpha multiplier.
    pub factor: [f32; 4],
    /// Alpha cutoff for foliage. Opaque parts use `None`.
    pub alpha_cutoff: Option<f32>,
}

/// Builds the shared GLB atlas, mesh LODs, and static shadow templates.
pub struct Models {
    geometry: trees::TreeGeometry,
    draws: Vec<Range<u32>>,
    mid: Vec<Draw>,
    proxies: Geometry,
    templates: Vec<Template>,
    model_count: usize,
    vertices: Vec<trees::MeshVertex>,
    indices: Vec<u32>,
    shadow_templates: Vec<Vec<shadow::Point>>,
    point_count:usize,
    point_procedural:bool,
    point_sources:Vec<packed_cache::Source>,
    prebuilt_page_limits: Option<(usize, usize)>,
    branch_perches: Option<Vec<[Option<Vec3>; 4]>>,
}

/// Handle to a model and the normalization applied by Igor's GLB loader.
#[derive(Clone, Copy)]
pub struct Model {
    index: usize,
    scale: f32,
    bounds: Bounds,
    root: Vec3,
}

impl Model {
    /// Stable model index within its owning collection.
    pub fn id(self) -> usize { self.index }

    /// Bounds of the normalized geometry relative to the instance root.
    pub fn bounds_from_root(self) -> ([f32; 3], [f32; 3]) {
        ((self.bounds.lo - self.root).to_array(), (self.bounds.hi - self.root).to_array())
    }

    /// Dimensions after model normalization, before per-instance variation.
    pub fn dimensions(self) -> ModelDimensions {
        ModelDimensions {
            source_scale: self.scale,
            height: self.bounds.hi.y - self.bounds.lo.y,
        }
    }
}

/// Uniform V4 normalization and resulting height for a tree template.
#[derive(Clone, Copy)]
pub struct ModelDimensions {
    /// Multiplier for source-space lengths measured from the root.
    pub source_scale: f32,
    /// Root-to-top height in normalized model space, in meters.
    pub height: f32,
}

impl ModelDimensions {
    fn from_bounds(lo: Vec3, hi: Vec3) -> Result<Self, Box<dyn Error>> {
        if !lo.is_finite() || !hi.is_finite() || lo == hi {
            return Err("empty tree geometry".into());
        }
        let extent = hi - lo;
        let source_scale = (15.52 / extent.max_element()).min(1.0);
        Ok(Self {
            source_scale,
            height: extent.y * source_scale,
        })
    }

    /// Measure a GLB using its scene node transforms, without decoding textures.
    pub fn measure_glb(path: &Path) -> Result<Self, Box<dyn Error>> {
        trees::measure_glb(path)
    }

    /// Measure procedural geometry in model space before normalization.
    pub fn measure_positions(positions: impl IntoIterator<Item = [f32; 3]>) -> Result<Self, Box<dyn Error>> {
        let mut bounds = Bounds::empty();
        for position in positions {
            bounds.add(Vec3::from_array(position));
        }
        Self::from_bounds(bounds.lo, bounds.hi)
    }
}

impl Models {
    /// Reserve the standalone per-model share of the mid-canopy geometry budget.
    pub fn new(model_count: usize) -> Self {
        // Only the two supported modes are selectable on the host.
        let point_procedural=env("IGOR_PROCEDURAL_POINTS",4u32)!=0;
        Self {
            geometry: trees::TreeGeometry::default(),
            draws: Vec::new(),
            mid: Vec::new(),
            proxies: Geometry::default(),
            templates: Vec::new(),
            model_count,
            vertices: Vec::new(),
            indices: Vec::new(),
            shadow_templates: Vec::new(),
            point_count:if env("IGOR_POINT_FOREST",1u32)!=0{
                let requested=env("IGOR_DENSE_POINTS",6_000_000usize).clamp(1,100_000_000);
                let budget=env("IGOR_GPU_BUDGET_MIB",4096u64).saturating_mul(1048576);
                // Leave room for the complete geometric LOD series and frame buffers.
                if !point_procedural&&(requested as u64).saturating_mul(model_count as u64).saturating_mul(6)>budget{
                    eprintln!("Igor requested point density may exceed the configured GPU budget for {model_count} models; lower IGOR_DENSE_POINTS if necessary");
                }
                requested
            }else{0},
            point_procedural,
            point_sources:Vec::new(),
            prebuilt_page_limits: None,
            branch_perches: None,
        }
    }

    /// Configure an instance collection backed by existing packed point pages.
    pub fn with_prebuilt_points(
        model_count: usize,
        point_count: usize,
        max_points_per_page: usize,
        max_blocks_per_page: usize,
    ) -> Self {
        let mut models = Self::new(model_count);
        models.point_count = point_count;
        models.point_procedural = false;
        models.prebuilt_page_limits = Some((max_points_per_page, max_blocks_per_page));
        models
    }

    /// Conservative geometry bounds by one-meter height band, relative to the instance root.
    /// A scan without an indexed surface returns its full geometry bounds.
    pub fn clearance_profile(&self, model: Model) -> Vec<([f32; 3], [f32; 3])> {
        let draw = self.draws[model.index].clone();
        if draw.is_empty() {
            return vec![model.bounds_from_root()];
        }
        let floor = model.bounds.lo.y.floor();
        let count = (model.bounds.hi.y.ceil() - floor).max(1.0) as usize;
        let mut bands = vec![Bounds::empty(); count];
        for triangle in self.indices[draw.start as usize..draw.end as usize].chunks_exact(3) {
            let vertex = |i: usize| Vec3::from_array(self.vertices[triangle[i] as usize].position);
            let (a, b, c) = (vertex(0), vertex(1), vertex(2));
            let (lo, hi) = (a.min(b).min(c), a.max(b).max(c));
            let first = ((lo.y - floor) as usize).min(count - 1);
            let last = ((hi.y - floor) as usize).min(count - 1);
            for (offset, band) in bands[first..=last].iter_mut().enumerate() {
                let bottom = floor + (first + offset) as f32;
                band.add(lo.with_y(lo.y.max(bottom)));
                band.add(hi.with_y(hi.y.min(bottom + 1.0)));
            }
        }
        bands.into_iter().filter(|band| band.lo.is_finite())
            .map(|band| ((band.lo - model.root).to_array(), (band.hi - model.root).to_array()))
            .collect()
    }

    /// Import source bounds and attach a model's verified packed page file.
    pub fn load_packed(&mut self, mesh: &Path, path: std::path::PathBuf) -> Result<Model, Box<dyn Error>> {
        let (max_points, max_blocks) = self.prebuilt_page_limits.ok_or("prebuilt point cache mode is required")?;
        let model = self.load(mesh)?;
        self.point_sources.push(packed_cache::Source::Disk {
            path, count: self.point_count, max_points, max_blocks, captured_rgb: false,
        });
        Ok(model)
    }

    /// Register a dense IGP cache alongside the collection's other models.
    /// The root and bounds are in packed coordinates. This model has no mesh
    /// fallback and uses the existing point LOD pages for rendering and shadows.
    /// Its palette is treated as photographed sRGB with baked illumination.
    pub fn load_packed_cloud(
        &mut self,
        path: std::path::PathBuf,
        count: usize,
        max_points: usize,
        max_blocks: usize,
        source_scale: f32,
        root: Vec3,
    ) -> Result<Model, Box<dyn Error>> {
        if self.point_count == 0 || !root.is_finite() || !source_scale.is_finite() || source_scale <= 0.0 {
            return Err("invalid standalone packed point model".into());
        }
        let mut bounds = Bounds::empty();
        packed_cache::load(&path, count, max_points, max_blocks, |level, _, blocks, _| {
            if level == 0 {
                for block in blocks {
                    bounds.add(Vec3::from_array(block.lo));
                    bounds.add(Vec3::from_array(block.hi));
                }
            }
            Ok(())
        })?;
        let model = Model { index: self.draws.len(), scale: source_scale, bounds, root };
        self.point_sources.push(packed_cache::Source::Disk {
            path, count, max_points, max_blocks, captured_rgb: true,
        });
        self.draws.push(0..0);
        self.mid.push(Draw::default());
        self.templates.push(Template::default());
        self.shadow_templates.push(Vec::new());
        if let Some(perches) = &mut self.branch_perches {
            perches.push([None; 4]);
        }
        Ok(model)
    }

    /// Load the original indexed mesh, material factors, and textures from a GLB.
    pub fn load(&mut self, path: &Path) -> Result<Model, Box<dyn Error>> {
        let scale = self.geometry.load_model(path)?;
        self.finish_model(scale, false)
    }

    /// Load exact authored geometry. PROC4 restores or caches shared recipes;
    /// legacy packed mode keeps library pages in memory.
    /// IGOR_LIBRARY_DENSE_POINTS controls library density independently.
    pub fn load_transient_points(&mut self, path: &Path) -> Result<Model, Box<dyn Error>> {
        let scale = self.geometry.load_model(path)?;
        self.finish_model(scale, true)
    }

    /// Import procedural geometry using the same mesh LOD and shadow builders.
    pub fn add(&mut self, parts: Vec<MeshPart>) -> Result<Model, Box<dyn Error>> {
        let scale = self.geometry.add_mesh(parts)?;
        self.finish_model(scale, false)
    }

    /// Whether the packed point assets were successfully prepared.
    pub fn point_enabled(&self)->bool{self.point_count!=0&&!self.point_sources.is_empty()&&self.point_sources.len()==self.draws.len()}

    /// Collect up to four exposed, upward-facing branch contacts when loading each tree.
    /// Call before adding models. Models backed solely by a scan have no branch contacts.
    pub fn enable_branch_perches(&mut self) {
        self.branch_perches = Some(vec![[None; 4]; self.draws.len()]);
    }

    /// Branch contacts in normalized tree coordinates relative to the tree's ground anchor.
    pub fn branch_perches(&self, model: Model) -> impl Iterator<Item = Vec3> + '_ {
        self.branch_perches.iter().flat_map(move |perches| {
            perches[model.index].into_iter().flatten().map(move |point| point - model.root)
        })
    }

    fn finish_model(&mut self, scale: f32, transient: bool) -> Result<Model, Box<dyn Error>> {
        let geometry = &mut self.geometry;
        let mesh = geometry.mesh_models.pop().expect("the pending model");
        let point_source = if self.point_count != 0 && self.prebuilt_page_limits.is_none() {
            let result = (|| -> Result<packed_cache::Source, Box<dyn Error>> {
                if self.point_procedural {
                    let count = if transient {
                        env("IGOR_LIBRARY_DENSE_POINTS", self.point_count).clamp(1, 100_000_000)
                    } else { self.point_count };
                    packed_cache::Source::procedural_cached(geometry, self.draws.len(), count)
                } else if transient {
                    let count = env("IGOR_LIBRARY_DENSE_POINTS", self.point_count.min(1_000_000usize))
                        .clamp(1, 100_000_000);
                    packed_cache::Source::transient(geometry, self.draws.len(), count, mesh.lo, mesh.hi)
                } else {
                    let path = packed_cache::model_path(geometry, self.point_count)?;
                    packed_cache::prepare(&path, geometry, self.draws.len(), self.point_count,
                        packed_cache::MAX_POINTS, packed_cache::MAX_BLOCKS, mesh.lo, mesh.hi)?;
                    Ok(packed_cache::Source::Disk {
                        path, count: self.point_count, max_points: packed_cache::MAX_POINTS, max_blocks: packed_cache::MAX_BLOCKS, captured_rgb: false,
                    })
                }
            })();
            match result {
                Ok(source) => Some(source),
                Err(err) => {
                    eprintln!("Igor point model unavailable: {err}");
                    self.point_count = 0;
                    self.point_sources.clear();
                    None
                }
            }
        } else { None };
        let baked =
            scene_canopy::build_template(geometry, &mesh, self.model_count, &mut self.proxies)
                .map(|(mid, template)| (mid, template, shadow::template(geometry)));
        let branch_perches = self.branch_perches.as_ref()
            .map_or([None; 4], |_| branch_perches::contacts(geometry, mesh.hi.y));
        geometry.surfels.clear();
        geometry.patches.clear();

        let (mid, template, shadow) = baked?;
        if let Some(perches) = &mut self.branch_perches {
            perches.push(branch_perches);
        }
        let vertex_offset = u32::try_from(self.vertices.len())?;
        let start = u32::try_from(self.indices.len())?;
        let end = u32::try_from(self.indices.len() + mesh.indices.len())?;
        self.vertices.extend_from_slice(&mesh.vertices);
        self.indices
            .extend(mesh.indices.into_iter().map(|i| i + vertex_offset));
        let model = Model {
            index: self.draws.len(),
            scale,
            bounds: Bounds {
                lo: mesh.lo,
                hi: mesh.hi,
            },
            root: Vec3::new(8.0, 0.0, 8.0),
        };
        if let Some(source)=point_source{self.point_sources.push(source);}
        self.draws.push(start..end);
        self.mid.push(mid);
        self.templates.push(template);
        self.shadow_templates.push(shadow);
        Ok(model)
    }
}

/// Canonical tree placement supplied by the host, in a stable local metric frame.
pub struct Tree {
    /// Template from the same model collection as the region.
    pub model: Model,
    /// Root of the source mesh in the region frame.
    pub root: Vec3,
    /// Rotation around the local up axis in radians.
    pub yaw: f32,
    /// Uniform instance variation applied to the normalized model.
    pub scale: f32,
}

/// Igor wind, shadow, and coverage settings read from the environment.
#[derive(Clone, Copy)]
pub struct Effects {
    flags: u32,
    wind_strength: f32,
    shadow_strength: f32,
    coverage: f32,
    grain: f32,
}

impl Default for Effects {
    fn default() -> Self {
        let wind = env("IGOR_WIND", 1u32) != 0;
        let shadows = env("IGOR_SHADOWS", 1u32) != 0;
        Self {
            flags: ((wind as u32) << 4) | ((shadows as u32) << 5),
            wind_strength: env("IGOR_WIND_STRENGTH", 1.0f32).clamp(0.0, 3.0),
            shadow_strength: env("IGOR_SHADOW_STRENGTH", 0.85f32).clamp(0.0, 1.0),
            coverage: env("IGOR_CANOPY_COVERAGE", 1.0f32).clamp(0.0, 2.0),
            grain: env("IGOR_CANOPY_GRAIN", 1.0f32).clamp(0.25, 4.0),
        }
    }
}

/// Immutable scene data for a resident streaming region.
pub struct Region {
    placed: Vec<Placed>,
    models: Vec<usize>,
    shadow: shadow::ShadowField,
    canopy: Canopy,
    mid: Vec<Draw>,
    effects: Effects,
    bounds: Bounds,
}

impl Region {
    /// Build the far canopy cells and bake canopy shadows along the region-local direction to the sun.
    pub fn new(
        trees: &[Tree],
        models: &Models,
        effects: Effects,
        sun_direction: Vec3,
    ) -> Option<Self> {
        if trees.is_empty() {
            return None;
        }
        let mut ids: Vec<_> = trees.iter().map(|tree| tree.model.index).collect();
        ids.sort_unstable();
        ids.dedup();
        let mut placed = Vec::with_capacity(trees.len());
        let mut bounds = Bounds::empty();
        for tree in trees {
            let scale = tree.scale;
            let (s, c) = tree.yaw.sin_cos();
            let mut instance = Instance {
                translation: Vec3::ZERO.extend(scale).to_array(),
                rotation: [c, s, 0.0, 1.0],
            };
            instance.translation = (tree.root - instance.world(tree.model.root))
                .extend(scale)
                .to_array();
            let mut tree_bounds = Bounds::empty();
            for point in tree.model.bounds.corners() {
                tree_bounds.add(instance.world(point));
            }
            bounds.merge(tree_bounds);
            placed.push(Placed {
                instance,
                model: tree.model.index,
                bounds: tree_bounds,
            });
        }
        let shadow = shadow::field(&placed, &models.shadow_templates, bounds, sun_direction);
        let canopy = Canopy::build(&placed, &models.templates, models.proxies.bytes())
            .expect("bounded streamed canopy geometry");
        for tree in &mut placed {
            tree.model = ids.binary_search(&tree.model).unwrap();
        }
        let mid = ids.iter().map(|&id| models.mid[id]).collect();
        Some(Self {
            placed,
            models: ids,
            shadow,
            canopy,
            mid,
            effects,
            bounds,
        })
    }

    /// Test whether the region intersects the view and its streaming distance.
    pub fn visible(&self, view: Camera, range: f32) -> bool {
        let view = View::new(view);
        let padding = Vec3::splat(self.canopy.padding);
        let bounds = Bounds {
            lo: self.bounds.lo - padding,
            hi: self.bounds.hi + padding,
        };
        view.origin
            .distance_squared(view.origin.clamp(bounds.lo, bounds.hi))
            <= range * range
            && view.visible(bounds)
    }
}

/// Host camera expressed in the region's local coordinate system.
#[derive(Clone, Copy)]
pub struct Camera {
    /// Eye position in the same frame as the tree instances.
    pub origin: Vec3,
    /// Direction the camera looks in the region's coordinates.
    pub forward: Vec3,
    /// Camera right axis in the region's coordinates.
    pub right: Vec3,
    /// Camera up axis in the region's coordinates.
    pub up: Vec3,
    /// Drawable viewport width in physical pixels.
    pub width: u32,
    /// Drawable viewport height in physical pixels.
    pub height: u32,
    /// The host's reverse-Z projection, including any view jitter.
    pub clip_from_local: Mat4,
    /// Tangents of half the horizontal and vertical field of view.
    pub tan_half_fov: [f32; 2],
    /// Unit direction to the host's dominant directional light, in region coordinates.
    pub sun_direction: Vec3,
    /// Start and end distances for the transition from 3D trees to terrain canopy, in meters.
    pub forest_band: [f32; 2],
    /// Linear exposure multiplier relative to the authored forest brightness.
    pub exposure_scale: f32,
}

/// Triangle and instance counts from the three forest LODs.
#[derive(Clone, Copy, Default)]
pub struct Stats {
    /// Selected trees in the full, middle, and far groups.
    pub levels: [usize; 3],
    /// Trees blending between full and middle LODs and cells blending to far LOD.
    pub transitions: [usize; 2],
    /// Triangles submitted across all levels.
    pub triangles: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Instance {
    translation: [f32; 4],
    rotation: [f32; 4],
}

impl Instance {
    fn world(self, p: Vec3) -> Vec3 {
        let (c, s) = (self.rotation[0], self.rotation[1]);
        Vec3::new(c * p.x + s * p.z, p.y, -s * p.x + c * p.z) * self.translation[3]
            + Vec3::from_slice(&self.translation)
    }
}
#[derive(Clone, Copy)]
struct Bounds {
    lo: Vec3,
    hi: Vec3,
}
impl Bounds {
    fn empty() -> Self {
        Self {
            lo: Vec3::splat(f32::INFINITY),
            hi: Vec3::splat(f32::NEG_INFINITY),
        }
    }
    fn add(&mut self, p: Vec3) {
        self.lo = self.lo.min(p);
        self.hi = self.hi.max(p);
    }
    fn merge(&mut self, b: Self) {
        self.add(b.lo);
        self.add(b.hi);
    }
    fn corners(self) -> [Vec3; 8] {
        std::array::from_fn(|i| {
            Vec3::new(
                if i & 1 == 0 { self.lo.x } else { self.hi.x },
                if i & 2 == 0 { self.lo.y } else { self.hi.y },
                if i & 4 == 0 { self.lo.z } else { self.hi.z },
            )
        })
    }
}
struct Placed {
    instance: Instance,
    model: usize,
    bounds: Bounds,
}
#[derive(Clone, Copy)]
struct View {
    origin: Vec3,
    forward: Vec3,
    right: Vec3,
    up: Vec3,
    focal: f32,
    sx: f32,
    sy: f32,
}

impl View {
    fn new(camera: Camera) -> Self {
        Self {
            origin: camera.origin,
            forward: camera.forward,
            right: camera.right,
            up: camera.up,
            focal: camera.height as f32 * 0.5 / camera.tan_half_fov[1],
            sx: camera.tan_half_fov[0],
            sy: camera.tan_half_fov[1],
        }
    }

    fn visible(self, b: Bounds) -> bool {
        let center = (b.lo + b.hi) * 0.5;
        let radius = (b.hi - b.lo).length() * 0.5 + 1.0;
        let d = center - self.origin;
        let z = d.dot(self.forward);
        z + radius > 0.05
            && d.dot(self.right).abs() <= z * self.sx + radius * (1.0 + self.sx * self.sx).sqrt()
            && d.dot(self.up).abs() <= z * self.sy + radius * (1.0 + self.sy * self.sy).sqrt()
    }

    fn span(self, b: Bounds) -> f32 {
        let mut lo = glam::Vec2::splat(f32::INFINITY);
        let mut hi = glam::Vec2::splat(f32::NEG_INFINITY);
        for p in b.corners() {
            let d = p - self.origin;
            let z = d.dot(self.forward);
            if z <= 0.05 {
                return f32::INFINITY;
            }
            let xy = glam::Vec2::new(d.dot(self.right), d.dot(self.up)) * self.focal / z;
            lo = lo.min(xy);
            hi = hi.max(xy);
        }
        (hi - lo).length()
    }
}

fn env<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}
