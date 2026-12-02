use crate::{asset::Asset, failure, scene, Result, ROOT_PATH};
use igor_renderer::glam::{Vec3, Vec4};
use igor_renderer::{
    Camera, Effects, MeshPart, Model, ModelDimensions, Models, PipelineKey, PointRegion,
    PointRenderer, PointView, Region, Tree,
};
use std::collections::BTreeMap;
use std::path::Path;

pub(crate) struct Forest {
    pub renderer: PointRenderer,
    pub descriptor_bytes: u64,
    pub source_bytes: u64,
    model: Model,
    source_root: Vec3,
    regions: Vec<Region>,
}

pub(crate) struct Reference {
    pub bounds: [Vec3; 2],
    pub root: Vec3,
}

impl Reference {
    pub fn read(path: &Path, material: u32) -> Result<Self> {
        let document = gltf::Gltf::open(path)?;
        let scene = document
            .default_scene()
            .ok_or_else(|| failure("GLB scene missing"))?;
        let mut bounds = [Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)];
        for node in scene.nodes() {
            reference_bounds(
                node,
                igor_renderer::glam::Mat4::IDENTITY,
                material,
                &mut bounds,
            );
        }
        let [lo, hi] = bounds;
        if !lo.is_finite() || !hi.is_finite() || !lo.cmplt(hi).all() {
            return Err(failure(
                "wood position accessor bounds are missing or invalid",
            ));
        }
        Ok(Self {
            bounds,
            root: ((lo + hi) * 0.5).with_y(lo.y),
        })
    }
}

fn reference_bounds(
    node: gltf::Node<'_>,
    parent: igor_renderer::glam::Mat4,
    wood: u32,
    bounds: &mut [Vec3; 2],
) {
    use igor_renderer::glam::Mat4;
    let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
    if let Some(mesh) = node.mesh() {
        for p in mesh
            .primitives()
            .filter(|p| p.material().index() == Some(wood as usize))
        {
            let range = p.bounding_box();
            for bits in 0..8 {
                let p = Vec3::from_array(std::array::from_fn(|i| {
                    if bits & (1 << i) == 0 {
                        range.min[i]
                    } else {
                        range.max[i]
                    }
                }));
                let p = world.transform_point3(p);
                bounds[0] = bounds[0].min(p);
                bounds[1] = bounds[1].max(p);
            }
        }
    }
    for child in node.children() {
        reference_bounds(child, world, wood, bounds);
    }
}

fn bark(
    document: &gltf::Gltf,
    path: &Path,
    material: gltf::Material<'_>,
) -> Result<(image::RgbaImage, [f32; 4])> {
    let blob = document
        .blob
        .as_deref()
        .ok_or_else(|| failure("GLB buffer missing"))?;
    let pbr = material.pbr_metallic_roughness();
    let color = match pbr
        .base_color_texture()
        .map(|t| t.texture().source().source())
    {
        Some(gltf::image::Source::View { view, .. }) => {
            image::load_from_memory(&blob[view.offset()..view.offset() + view.length()])?.to_rgba8()
        }
        Some(gltf::image::Source::Uri { uri, .. }) => {
            image::open(path.with_file_name(uri))?.to_rgba8()
        }
        None => image::RgbaImage::from_pixel(1, 1, image::Rgba([255; 4])),
    };
    Ok((color, pbr.base_color_factor()))
}

fn read_node(
    path: &Path,
    document: &gltf::Gltf,
    node: gltf::Node<'_>,
    parent: igor_renderer::glam::Mat4,
    wood: u32,
    parts: &mut Vec<MeshPart>,
) -> Result<()> {
    use igor_renderer::glam::Mat4;
    let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
    let normals = world.inverse().transpose();
    let blob = document
        .blob
        .as_deref()
        .ok_or_else(|| failure("GLB buffer missing"))?;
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
            let (color, factor) = bark(document, path, material)?;
            parts.push(MeshPart {
                positions,
                normals,
                uvs,
                indices,
                color,
                factor,
                alpha_cutoff: None,
            });
        }
    }
    for child in node.children() {
        read_node(path, document, child, world, wood, parts)?;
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
    ] {
        if std::env::var_os(name).is_none() {
            std::env::set_var(name, value);
        }
    }
    if std::env::var("IGOR_DNA_NATIVE").as_deref()==Ok("1") {
        // Both comparison sources use strict one-pixel rasterization.
        for name in ["IGOR_SPLAT_RADIUS","IGOR_POINT_SMOOTH","IGOR_SHELL_REACH","IGOR_FOREST_FAR_SMOOTH"] {
            std::env::set_var(name,"0");
        }
    }
    // Source-independent placement and visibility setup.
    std::env::set_var("IGOR_FOREST_SPATIAL_LOD", "0");
    std::env::set_var("IGOR_SUPERSORTED_BLOCKS", "0");
}

impl Forest {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        path: &Path,
        asset: &Asset,
        reference: &Reference,
        mode: scene::Mode,
    ) -> Result<Self> {
        let glb = gltf::Gltf::open(path)?;
        let mut models = Models::new(1);
        let source_bounds = reference.bounds.map(|p| p.to_array());
        let mut model = match mode {
            scene::Mode::Proc4 => {
                let mut parts = Vec::new();
                for node in glb
                    .default_scene()
                    .ok_or_else(|| failure("GLB scene missing"))?
                    .nodes()
                {
                    read_node(
                        path,
                        &glb,
                        node,
                        igor_renderer::glam::Mat4::IDENTITY,
                        asset.material,
                        &mut parts,
                    )?;
                }
                models.add_point_mesh(parts)?
            }
            scene::Mode::Dna => {
                let material = glb
                    .materials()
                    .nth(asset.material as usize)
                    .ok_or_else(|| failure("wood material missing"))?;
                let (color, factor) = bark(&glb, path, material)?;
                models.add_point_cylinders(&asset.cylinders, source_bounds, color, factor)?
            }
        };
        let (descriptor_bytes, source_bytes) = models
            .point_source_bytes(model)
            .ok_or_else(|| failure("point source counts unavailable"))?;
        let mut renderer = PointRenderer::new(device, queue, &models)?;
        let scale = ModelDimensions::measure_positions(source_bounds)?.source_scale;
        if renderer.procedural_mode() != 4 || scale != model.dimensions().source_scale {
            return Err(failure("shared PROC4 source normalization differs"));
        }
        let normalized = [
            reference.bounds[0].min(asset.low),
            reference.bounds[1].max(asset.high),
        ]
        .map(|p| ((p - reference.root) * scale + Vec3::new(8.0, 0.0, 8.0)).to_array());
        renderer.set_comparison_profile(&mut model, normalized, asset.area() * scale * scale)?;
        Ok(Self {
            renderer,
            descriptor_bytes,
            source_bytes,
            model,
            source_root: reference.root,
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
                Region::for_points(trees, Effects::default())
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
