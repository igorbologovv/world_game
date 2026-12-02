use crate::{failure, scene, Result, ROOT_PATH};
use igor_renderer::glam::{Vec3, Vec4};
use igor_renderer::{
    Camera, Effects, MeshPart, Model, Models, PipelineKey, PointRegion, PointRenderer, PointView,
    Region, Tree,
};
use std::collections::BTreeMap;
use std::path::Path;

pub(crate) struct Baseline {
    pub renderer: PointRenderer,
    models: Models,
    model: Model,
    source_root: Vec3,
    regions: Vec<Region>,
}

fn read_model(path: &Path, material: u32) -> Result<(Vec<MeshPart>, Vec3)> {
    let source = gltf::Gltf::open(path)?;
    let blob = source
        .blob
        .as_deref()
        .ok_or_else(|| failure("GLB buffer missing"))?;
    let root = source
        .default_scene()
        .ok_or_else(|| failure("GLB scene missing"))?;
    let mut parts = Vec::new();
    for node in root.nodes() {
        read_node(
            path,
            blob,
            node,
            igor_renderer::glam::Mat4::IDENTITY,
            material,
            &mut parts,
        )?;
    }
    if parts.is_empty() {
        return Err(failure(format!(
            "wood material {material} missing from {}",
            path.display()
        )));
    }

    let mut low = Vec3::splat(f32::INFINITY);
    let mut high = Vec3::splat(f32::NEG_INFINITY);
    for p in parts
        .iter()
        .flat_map(|p| &p.positions)
        .copied()
        .map(Vec3::from_array)
    {
        low = low.min(p);
        high = high.max(p);
    }
    Ok((parts, ((low + high) * 0.5).with_y(low.y)))
}

fn read_node(
    path: &Path,
    blob: &[u8],
    node: gltf::Node<'_>,
    parent: igor_renderer::glam::Mat4,
    wood: u32,
    parts: &mut Vec<MeshPart>,
) -> Result<()> {
    use igor_renderer::glam::Mat4;
    let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
    let normals = world.inverse().transpose();
    if let Some(mesh) = node.mesh() {
        for p in mesh.primitives() {
            let material = p.material();
            if material.index() != Some(wood as usize) {
                continue;
            }
            if p.mode() != gltf::mesh::Mode::Triangles {
                return Err(failure(
                    "PROC4 reference requires triangle-list source geometry",
                ));
            }
            let reader = p.reader(|buffer| (buffer.index() == 0).then_some(blob));
            let positions = reader
                .read_positions()
                .ok_or_else(|| failure("wood positions missing"))?
                .map(|v| world.transform_point3(Vec3::from_array(v)).to_array())
                .collect::<Vec<_>>();
            let source_normals = reader
                .read_normals()
                .ok_or_else(|| failure("wood normals missing"))?;
            let normals = source_normals
                .map(|v| {
                    normals
                        .transform_vector3(Vec3::from_array(v))
                        .normalize_or_zero()
                        .to_array()
                })
                .collect();
            let pbr = material.pbr_metallic_roughness();
            let base = pbr.base_color_texture();
            let uvs = reader
                .read_tex_coords(base.as_ref().map_or(0, |t| t.tex_coord()))
                .ok_or_else(|| failure("wood UVs missing"))?
                .into_f32()
                .collect();
            let mut indices = reader.read_indices().map_or_else(
                || (0..positions.len() as u32).collect::<Vec<_>>(),
                |r| r.into_u32().collect(),
            );
            if world.determinant() < 0.0 {
                for triangle in indices.chunks_exact_mut(3) {
                    triangle.swap(1, 2);
                }
            }
            let color = match base.map(|t| t.texture().source().source()) {
                Some(gltf::image::Source::View { view, .. }) => {
                    image::load_from_memory(&blob[view.offset()..view.offset() + view.length()])?
                        .to_rgba8()
                }
                Some(gltf::image::Source::Uri { uri, .. }) => {
                    image::open(path.with_file_name(uri))?.to_rgba8()
                }
                None => image::RgbaImage::from_pixel(1, 1, image::Rgba([255; 4])),
            };
            parts.push(MeshPart {
                positions,
                normals,
                uvs,
                indices,
                color,
                factor: pbr.base_color_factor(),
                alpha_cutoff: None,
            });
        }
    }
    for child in node.children() {
        read_node(path, blob, child, world, wood, parts)?;
    }
    Ok(())
}

pub(crate) fn configure() {
    // All environment switches are confined to this standalone process.
    if std::env::var_os("IGOR_POINT_CACHE_DIR").is_none() {
        std::env::set_var(
            "IGOR_POINT_CACHE_DIR",
            Path::new(ROOT_PATH).join(".igor-cache/colibri-dna-proc4"),
        );
    }
    for (name, value) in [
        ("IGOR_POINT_FOREST", "1"),
        ("IGOR_PROCEDURAL_POINTS", "4"),
        ("IGOR_DENSE_POINTS", "1000000"),
        ("IGOR_FOREST_FUSED", "1"),
        ("IGOR_FOREST_SPATIAL_LOD", "1"),
        ("IGOR_FOREST_PACK_JOBS", "1"),
        ("IGOR_FOREST_PACK_SEGMENTS", "1"),
        ("IGOR_FOREST_HIERARCHY", "1"),
        ("IGOR_FOREST_SHARED_RECIPES", "1"),
        ("IGOR_FOREST_STABLE_NORMALS", "1"),
        ("IGOR_FOREST_SMALL_HEADERS", "1"),
        ("IGOR_FOREST_HIZ_REFINE", "1"),
        ("IGOR_WIND", "0"),
        ("IGOR_AO", "0"),
        ("IGOR_FOG_DENSITY", "0"),
        ("IGOR_SHADOW_METERS", "4"),
    ] {
        if std::env::var_os(name).is_none() {
            std::env::set_var(name, value);
        }
    }
}

impl Baseline {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        source: &Path,
        material: u32,
    ) -> Result<Self> {
        let (parts, source_root) = read_model(source, material)?;
        let mut models = Models::new(1);
        let model = models.add(parts)?;
        let renderer = PointRenderer::new(device, queue, &models)?;
        if renderer.procedural_mode() != 4 {
            return Err(failure("PROC4 reference requires IGOR_PROCEDURAL_POINTS=4"));
        }
        Ok(Self {
            renderer,
            models,
            model,
            source_root,
            regions: Vec::new(),
        })
    }

    pub fn update_placements(&mut self, placements: &[scene::Placement]) -> Result<()> {
        let mut tiles: BTreeMap<(i32, i32), Vec<Tree>> = BTreeMap::new();
        let tile_size = scene::SPACING * 12.0;
        for placement in placements {
            let root = placement.world(self.source_root);
            tiles
                .entry((
                    (root.x / tile_size).floor() as i32,
                    (root.z / tile_size).floor() as i32,
                ))
                .or_default()
                .push(Tree {
                    model: self.model,
                    root,
                    yaw: placement.rotation[2],
                    scale: placement.scale() / self.model.dimensions().source_scale,
                });
        }
        self.regions = tiles
            .values()
            .map(|trees| {
                // Skip the separate hybrid-canopy shadow bake. The public point path
                // builds its own sun depth map from the camera light at runtime.
                Region::new(trees, &self.models, Effects::default(), -Vec3::Y)
                    .ok_or_else(|| failure("cannot create PROC4 region"))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(())
    }

    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        key: PipelineKey,
        camera: scene::Camera,
        size: [u32; 2],
    ) -> Result<()> {
        let [w, h] = size;
        let [forward, right, up] = camera.basis();
        let projection = scene::Camera::projection(w, h);
        let half_fov = (scene::FOV * 0.5).tan();
        let view = PointView {
            camera: Camera {
                origin: camera.eye,
                forward,
                right,
                up,
                width: w,
                height: h,
                clip_from_local: camera.matrix(w, h),
                tan_half_fov: [half_fov * w as f32 / h as f32, half_fov],
                sun_direction: scene::SUN.normalize(),
                forest_band: [1e6, 2e6],
                exposure_scale: 1.0,
            },
            eye: camera.eye.as_dvec3().to_array(),
            clip_from_view: projection,
            viewport_origin: [0; 2],
        };
        let regions: Vec<_> = self
            .regions
            .iter()
            .map(|region| PointRegion {
                region,
                anchor: [0.0; 3],
                rotation: Vec4::W.as_dvec4().to_array(),
            })
            .collect();
        self.renderer.prepare(
            device,
            queue,
            encoder,
            key,
            &regions,
            view,
            0.0,
            |encoder, _, stage| {
                stage(encoder);
            },
        )?;
        Ok(())
    }
}
