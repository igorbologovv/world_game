//! Sparse GPU reconstruction of the cloud-relevant column coefficients.

use std::sync::{Arc, atomic::Ordering};

use bevy::{
    prelude::*,
    render::{
        diagnostic::RecordDiagnostics,
        render_resource::{binding_types::*, *},
        renderer::{RenderContext, RenderDevice, RenderQueue},
    },
};

use super::{
    Snapshot,
    grid::{Grid, WARP},
};

const TILE: u32 = 8;
const FORMAT: TextureFormat = TextureFormat::Rgba16Float;

struct Tile {
    face: u32,
    start: UVec2,
    dependencies: Vec<usize>,
}

pub(super) struct Layout {
    size: u32,
    side: u32,
    faces: Vec<u32>,
    tiles: Vec<Tile>,
}

impl Layout {
    pub fn new(grid: &Grid, size: u32) -> Self {
        let count = size.div_ceil(TILE);
        let mut tiles = Vec::with_capacity((6 * count * count) as usize);
        for face in 0..6 {
            for y in 0..count {
                for x in 0..count {
                    let start = UVec2::new(x, y) * TILE;
                    // Bound all nodal gathers for this workgroup. Using the
                    // tile edges (instead of texel centers) adds a safety margin.
                    let lattice =
                        |pix: UVec2| grid.lattice(2.0 * pix.as_vec2() / size as f32 - 1.0);
                    let lo = lattice(start).as_uvec2();
                    let hi = lattice((start + TILE).min(UVec2::splat(size)))
                        .ceil()
                        .as_uvec2();
                    let mut dependencies = Vec::new();
                    for j in lo.y..=hi.y {
                        for i in lo.x..=hi.x {
                            dependencies.push(grid.index(face as usize, i as usize, j as usize));
                        }
                    }
                    tiles.push(Tile {
                        face,
                        start,
                        dependencies,
                    });
                }
            }
        }
        Self {
            size,
            side: grid.side as u32,
            faces: grid.faces.clone(),
            tiles,
        }
    }

    fn mip_count(&self) -> u32 {
        self.size.ilog2() + 1
    }
}

pub(in crate::clouds) struct FieldPipelines {
    layouts: [BindGroupLayoutDescriptor; 2],
    ids: [CachedComputePipelineId; 2],
    pub sampler: Sampler,
}

impl FieldPipelines {
    pub fn new(assets: &AssetServer, cache: &PipelineCache, device: &RenderDevice) -> Self {
        let storage = || texture_storage_2d_array(FORMAT, StorageTextureAccess::WriteOnly);
        let sampled = || texture_2d_array(TextureSampleType::Float { filterable: false });
        let buffer = || storage_buffer_read_only_sized(false, None);
        let stage = ShaderStages::COMPUTE;
        let layouts = [
            BindGroupLayoutDescriptor::new(
                "atmospheric field reconstruction",
                &BindGroupLayoutEntries::sequential(
                    stage,
                    (
                        storage(),
                        buffer(),
                        buffer(),
                        buffer(),
                        uniform_buffer::<UVec4>(false),
                    ),
                ),
            ),
            BindGroupLayoutDescriptor::new(
                "atmospheric field downsample",
                &BindGroupLayoutEntries::with_indices(
                    stage,
                    ((0, storage()), (1, buffer()), (5, sampled())),
                ),
            ),
        ];
        let shader = assets.load("shaders/atmospheric_field.wgsl");
        let ids = ["reconstruct_atmosphere", "downsample_atmosphere"].map(|entry| {
            let i = usize::from(entry == "downsample_atmosphere");
            cache.queue_compute_pipeline(ComputePipelineDescriptor {
                label: Some(entry.into()),
                layout: vec![layouts[i].clone()],
                shader: shader.clone(),
                entry_point: Some(entry.into()),
                ..default()
            })
        });
        Self {
            layouts,
            ids,
            sampler: device.create_sampler(&SamplerDescriptor {
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: MipmapFilterMode::Linear,
                ..default()
            }),
        }
    }
}

struct Endpoint {
    weather: TextureView,
    drift: TextureView,
    mips: Vec<TextureView>,
    last: Option<Arc<[[Vec4; 2]]>>,
}

impl Endpoint {
    fn new(device: &RenderDevice, layout: &Layout) -> Self {
        let texture = device.create_texture(&TextureDescriptor {
            label: Some("atmospheric column cache"),
            size: Extent3d {
                width: layout.size,
                height: layout.size,
                depth_or_array_layers: 12,
            },
            mip_level_count: layout.mip_count(),
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: FORMAT,
            usage: TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let cube = |base_array_layer| {
            texture.create_view(&TextureViewDescriptor {
                dimension: Some(TextureViewDimension::Cube),
                base_array_layer,
                array_layer_count: Some(6),
                usage: Some(TextureUsages::TEXTURE_BINDING),
                ..default()
            })
        };
        let mips = (0..layout.mip_count())
            .map(|base_mip_level| {
                texture.create_view(&TextureViewDescriptor {
                    dimension: Some(TextureViewDimension::D2Array),
                    base_mip_level,
                    mip_level_count: Some(1),
                    ..default()
                })
            })
            .collect();
        Self {
            weather: cube(0),
            drift: cube(6),
            mips,
            last: None,
        }
    }
}

pub(in crate::clouds) struct FieldCache {
    endpoints: [Endpoint; 2],
    faces: RawBufferVec<u32>,
    coefficients: RawBufferVec<[f32; 4]>,
    tiles: Vec<RawBufferVec<[u32; 4]>>,
    params: UniformBuffer<UVec4>,
    current: usize,
    previous: usize,
    last_change: f64,
    revision: Option<u64>,
}

impl FieldCache {
    pub fn new(device: &RenderDevice, queue: &RenderQueue, snapshot: &Snapshot) -> Self {
        let layout = &snapshot.layout;
        let mut faces = RawBufferVec::new(BufferUsages::STORAGE);
        for &face in &layout.faces {
            faces.push(face);
        }
        faces.write_buffer(device, queue);
        let mut params = UniformBuffer::from(UVec4::new(layout.side, WARP.to_bits(), 0, 0));
        params.write_buffer(device, queue);
        let texels_per_face: u64 = (0..layout.mip_count())
            .map(|i| u64::from((layout.size >> i).pow(2)))
            .sum();
        snapshot
            .stats
            .bytes
            .store(2 * 12 * 8 * texels_per_face, Ordering::Relaxed);
        Self {
            endpoints: std::array::from_fn(|_| Endpoint::new(device, layout)),
            faces,
            params,
            coefficients: RawBufferVec::new(BufferUsages::STORAGE),
            tiles: (0..layout.mip_count())
                .map(|_| RawBufferVec::new(BufferUsages::STORAGE))
                .collect(),
            current: 0,
            previous: 0,
            last_change: 0.0,
            revision: None,
        }
    }

    pub fn update(
        &mut self,
        snapshot: &Snapshot,
        now: f64,
        ctx: &mut RenderContext,
        device: &RenderDevice,
        queue: &RenderQueue,
        cache: &PipelineCache,
        pipelines: &FieldPipelines,
    ) -> bool {
        let layout = &snapshot.layout;
        snapshot
            .stats
            .possible
            .fetch_add(layout.tiles.len() as u64, Ordering::Relaxed);
        if self.revision == Some(snapshot.revision) {
            return true;
        }
        let [Some(reconstruct), Some(downsample)] =
            pipelines.ids.map(|id| cache.get_compute_pipeline(id))
        else {
            return self.revision.is_some();
        };
        // Finish the active blend before reusing its older endpoint.
        if self.revision.is_some() && now - self.last_change + 1e-8 < snapshot.interval {
            return true;
        }
        let target = usize::from(self.revision.is_some()) ^ self.current;
        let endpoint = &mut self.endpoints[target];
        let dirty = dirty_tiles(layout, endpoint.last.as_deref(), &snapshot.coefficients);
        snapshot
            .stats
            .written
            .fetch_add(dirty.len() as u64, Ordering::Relaxed);
        if !dirty.is_empty() {
            self.coefficients.clear();
            for node in snapshot.coefficients.iter() {
                for field in node {
                    self.coefficients.push(field.to_array());
                }
            }
            self.coefficients.write_buffer(device, queue);
            let mut work = dirty;
            for (mip, tiles) in self.tiles.iter_mut().enumerate() {
                tiles.clear();
                for &job in &work {
                    tiles.push(job);
                }
                tiles.write_buffer(device, queue);
                if mip + 1 < endpoint.mips.len() {
                    for [x, y, ..] in &mut work {
                        *x = (*x / (2 * TILE)) * TILE;
                        *y = (*y / (2 * TILE)) * TILE;
                    }
                    work.sort_unstable();
                    work.dedup();
                }
            }
            let diagnostics = ctx.diagnostic_recorder();
            let encoder = ctx.command_encoder();
            let diagnostics = diagnostics.as_deref();
            let span = diagnostics.time_span(encoder, "atmospheric_field_reconstruction");
            {
                let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                    label: Some("atmospheric field reconstruction"),
                    ..default()
                });
                for (mip, (tiles, output)) in self.tiles.iter().zip(&endpoint.mips).enumerate() {
                    let tile_binding = tiles.binding().unwrap();
                    let (program, kind, entries) = if mip == 0 {
                        (
                            reconstruct,
                            0,
                            BindGroupEntries::sequential((
                                output,
                                tile_binding,
                                self.faces.binding().unwrap(),
                                self.coefficients.binding().unwrap(),
                                self.params.binding().unwrap(),
                            ))
                            .to_vec(),
                        )
                    } else {
                        (
                            downsample,
                            1,
                            BindGroupEntries::with_indices((
                                (0, output),
                                (1, tile_binding),
                                (5, &endpoint.mips[mip - 1]),
                            ))
                            .to_vec(),
                        )
                    };
                    let group = device.create_bind_group(
                        "atmospheric field cache bindings",
                        &cache.get_bind_group_layout(&pipelines.layouts[kind]),
                        &entries,
                    );
                    pass.set_pipeline(program);
                    pass.set_bind_group(0, &group, &[]);
                    pass.dispatch_workgroups(tiles.len() as u32, 1, 1);
                }
            }
            span.end(encoder);
        }
        endpoint.last = Some(snapshot.coefficients.clone());
        self.previous = self.current;
        self.current = target;
        self.revision = Some(snapshot.revision);
        self.last_change = now;
        true
    }

    pub fn views(&self, snapshot: &Snapshot, now: f64) -> ([&TextureView; 4], f32) {
        let previous = &self.endpoints[self.previous];
        let current = &self.endpoints[self.current];
        let alpha = if self.previous == self.current {
            1.0
        } else {
            ((now - self.last_change) / snapshot.interval).clamp(0.0, 1.0) as f32
        };
        (
            [
                &previous.weather,
                &current.weather,
                &previous.drift,
                &current.drift,
            ],
            alpha,
        )
    }
}

fn dirty_tiles(
    layout: &Layout,
    previous: Option<&[[Vec4; 2]]>,
    current: &[[Vec4; 2]],
) -> Vec<[u32; 4]> {
    let changed = previous.map(|old| {
        old.iter()
            .zip(current)
            .map(|(a, b)| a != b)
            .collect::<Vec<_>>()
    });
    layout
        .tiles
        .iter()
        .filter(|tile| {
            changed
                .as_ref()
                .is_none_or(|mask| tile.dependencies.iter().any(|&i| mask[i]))
        })
        .map(|tile| [tile.start.x, tile.start.y, tile.face, 0])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_dependent_tiles_are_reconstructed() {
        let grid = Grid::new(16);
        let layout = Layout::new(&grid, 64);
        let old = vec![[Vec4::ZERO; 2]; grid.vertices.len()];
        let mut new = old.clone();
        assert!(dirty_tiles(&layout, Some(&old), &new).is_empty());
        new[grid.index(0, 0, 0)][0].x = 0.5;
        let jobs = dirty_tiles(&layout, Some(&old), &new);
        assert!(jobs.len() < layout.tiles.len());
        let mut faces: Vec<_> = jobs.into_iter().map(|job| job[2]).collect();
        faces.sort_unstable();
        faces.dedup();
        assert_eq!(faces, vec![0, 2, 4]);
    }
}
