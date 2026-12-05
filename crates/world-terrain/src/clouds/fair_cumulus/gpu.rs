//! Render-world resources of the fair-weather cumulus field: the shape atlas,
//! its sun-light atlas, the instance list and culling bins.
//!
//! Instances only translate and scale shapes, so every shape sees the same
//! local sun direction. One compute pass stores, for each atlas texel, the
//! optical depth toward the sun and toward the zenith through its own cloud
//! (the light prefix-cache idea). It reruns only when the sun turns.

use bevy::{
    prelude::*,
    render::{
        diagnostic::RecordDiagnostics,
        render_resource::{binding_types::*, *},
        renderer::{RenderContext, RenderDevice, RenderQueue},
    },
};
use world_core::planet::RADIUS;

use super::{
    FairField,
    library::Library,
    placement::{self, BIN_EXTENT, BINS, Instance},
};
use crate::clouds::atmosphere::{FAIR_LIQUID, FAIR_MAX_COVER};

const LIGHT_FORMAT: TextureFormat = TextureFormat::Rgba16Float;
/// Sun rotation (cosine of about 0.4°) that triggers a light rebuild.
const REFRESH_COS: f32 = 0.999_975;
/// Above this rotation (about 3°) the whole atlas is rebuilt in one frame.
const JUMP_COS: f32 = 0.9986;
/// Calibration of the LES liquid to observed fair-weather cumulus. The
/// library's early snapshots carry little liquid: the median vertical optical
/// depth of its 400–1600 m clouds is 1.5–2.5 (90th percentile 7–10), where
/// observed fair-weather cumulus of that size have 10–30. Such thin clouds
/// render translucent and gray with soft outlines. One factor scales the
/// march, the light table and the horizon band alike.
const EXTINCTION_SCALE: f32 = 4.0;
/// Atlas layers rebuilt per frame during a gradual rebuild.
const LAYERS_PER_FRAME: u32 = 8;

#[derive(Clone, Copy, Default, ShaderType)]
struct GpuShape {
    /// Atlas texel origin; w: extinction of an atlas value of 1 (1/m).
    origin: Vec4,
    /// Padded size in texels; w: liquid depth (m).
    size: Vec4,
}

/// Per-frame view of the population, read by `cloud_fair_cumulus.wesl`.
#[derive(Clone, Copy, Default, ShaderType)]
struct FairView {
    /// Population origin on the sphere; w: weather seconds since generation.
    origin: Vec4,
    /// Tangent east; w: bin edge (m).
    east: Vec4,
    /// Tangent north; w: bins per side.
    north: Vec4,
    /// Up at the origin; w: half width of the bin grid (m).
    up: Vec4,
    /// Radii of the instance slab and of the horizon band (m).
    slab: Vec4,
    /// In-cloud extinction, maximum cover, liquid range of the cover ramp.
    band: Vec4,
    /// Instance reach of each level (m).
    reach: Vec4,
    /// Share of the cover carried by each level.
    shares: Vec4,
    /// Voxel edge (m), instance count, largest cloud (m), base offset unused.
    misc: Vec4,
}

#[derive(Clone, Copy, Default, ShaderType)]
struct LightParams {
    /// Sun in shape axes (east, north, up); w: voxel edge (m).
    sun: Vec4,
    /// First and end atlas layer of this dispatch, band count.
    range: UVec4,
    /// First atlas layer of each packing band.
    bands: [UVec4; 2],
}

pub(in crate::clouds) struct Pipelines {
    layout: BindGroupLayoutDescriptor,
    id: CachedComputePipelineId,
}

impl Pipelines {
    pub fn new(assets: &AssetServer, cache: &PipelineCache) -> Self {
        let stage = ShaderStages::COMPUTE;
        let mut entries = BindGroupLayoutEntries::with_indices(
            stage,
            (
                (0, texture_3d(TextureSampleType::Float { filterable: true })),
                (1, sampler(SamplerBindingType::Filtering)),
                (3, storage_buffer_read_only::<Vec<GpuShape>>(false)),
                (4, storage_buffer_read_only::<Vec<u32>>(false)),
                (5, uniform_buffer::<LightParams>(false)),
            ),
        )
        .to_vec();
        entries.push(BindGroupLayoutEntry {
            binding: 2,
            visibility: stage,
            ty: BindingType::StorageTexture {
                access: StorageTextureAccess::WriteOnly,
                format: LIGHT_FORMAT,
                view_dimension: TextureViewDimension::D3,
            },
            count: None,
        });
        entries.sort_by_key(|e| e.binding);
        let layout = BindGroupLayoutDescriptor::new("fair cumulus light build", &entries);
        let id = cache.queue_compute_pipeline(ComputePipelineDescriptor {
            label: Some("fair cumulus light build".into()),
            layout: vec![layout.clone()],
            shader: assets.load("shaders/cloud_fair_light.wesl"),
            entry_point: Some("build_fair_light".into()),
            ..default()
        });
        Self { layout, id }
    }

    /// Bindings 9 to 15 of the march's density group.
    pub fn append_render_bindings(entries: &mut Vec<BindGroupLayoutEntry>, stage: ShaderStages) {
        let sample = TextureSampleType::Float { filterable: true };
        entries.extend([
            texture_3d(sample).build(9, stage),
            texture_3d(sample).build(10, stage),
            storage_buffer_read_only::<Vec<GpuShape>>(false).build(11, stage),
            storage_buffer_read_only::<Vec<Instance>>(false).build(12, stage),
            storage_buffer_read_only::<Vec<u32>>(false).build(13, stage),
            uniform_buffer::<FairView>(false).build(14, stage),
            storage_buffer_read_only::<Vec<Vec4>>(false).build(15, stage),
        ]);
    }
}

pub(in crate::clouds) struct Resources {
    atlas: TextureView,
    light: TextureView,
    sampler: Sampler,
    shapes: StorageBuffer<Vec<GpuShape>>,
    owners: StorageBuffer<Vec<u32>>,
    instances: StorageBuffer<Vec<Instance>>,
    bins: StorageBuffer<Vec<u32>>,
    spheres: StorageBuffer<Vec<Vec4>>,
    view: UniformBuffer<FairView>,
    params: LightParams,
    layers: u32,
    extent: UVec2,
    revision: Option<u64>,
    /// Sun of the complete light atlas, and of a rebuild in progress.
    built: Option<Vec3>,
    building: Option<(Vec3, u32)>,
    extinction: f32,
}

impl Resources {
    pub fn new(device: &RenderDevice, queue: &RenderQueue, library: &Library) -> Self {
        let size = Extent3d {
            width: library.atlas.x,
            height: library.atlas.y,
            depth_or_array_layers: library.atlas.z,
        };
        let atlas = device.create_texture(&TextureDescriptor {
            label: Some("fair cumulus shape atlas"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D3,
            format: TextureFormat::R8Unorm,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            atlas.as_image_copy(),
            &library.texels,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(library.atlas.x),
                rows_per_image: Some(library.atlas.y),
            },
            size,
        );
        let light = device.create_texture(&TextureDescriptor {
            label: Some("fair cumulus light atlas"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D3,
            format: LIGHT_FORMAT,
            usage: TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });

        // Shapes of one packing band share its first layer and are disjoint
        // in x and y, so a 2D owner map per band identifies each texel's shape.
        let mut bands: Vec<u32> = library.shapes.iter().map(|s| s.origin.z).collect();
        bands.sort_unstable();
        bands.dedup();
        assert!(
            bands.len() <= 8,
            "the light pass supports eight packing bands"
        );
        let (w, h) = (library.atlas.x as usize, library.atlas.y as usize);
        let mut owners = vec![0u32; bands.len() * w * h];
        for (index, s) in library.shapes.iter().enumerate() {
            let band = bands.binary_search(&s.origin.z).unwrap();
            for y in s.origin.y..s.origin.y + s.size.y {
                for x in s.origin.x..s.origin.x + s.size.x {
                    owners[(band * h + y as usize) * w + x as usize] = index as u32 + 1;
                }
            }
        }
        let mut starts = [0u32; 8];
        starts[..bands.len()].copy_from_slice(&bands);
        let params = LightParams {
            sun: Vec3::Z.extend(library.voxel),
            range: UVec4::new(0, library.atlas.z, bands.len() as u32, 0),
            bands: [
                UVec4::from_slice(&starts[..4]),
                UVec4::from_slice(&starts[4..]),
            ],
        };
        let shapes: Vec<GpuShape> = library
            .shapes
            .iter()
            .map(|s| GpuShape {
                origin: s.origin.as_vec3().extend(s.peak * EXTINCTION_SCALE),
                size: s.size.as_vec3().extend(s.depth),
            })
            .collect();
        let mut shapes = StorageBuffer::from(shapes);
        shapes.write_buffer(device, queue);
        let mut owners = StorageBuffer::from(owners);
        owners.write_buffer(device, queue);
        Self {
            atlas: atlas.create_view(&TextureViewDescriptor::default()),
            light: light.create_view(&TextureViewDescriptor::default()),
            sampler: device.create_sampler(&SamplerDescriptor {
                label: Some("fair cumulus atlas sampler"),
                min_filter: FilterMode::Linear,
                mag_filter: FilterMode::Linear,
                ..default()
            }),
            shapes,
            owners,
            instances: StorageBuffer::from(vec![Instance::default()]),
            bins: StorageBuffer::from(vec![0u32]),
            spheres: StorageBuffer::from(vec![Vec4::ZERO]),
            view: UniformBuffer::default(),
            params,
            layers: library.atlas.z,
            extent: library.atlas.truncate(),
            revision: None,
            built: None,
            building: None,
            extinction: library.mean_extinction() * EXTINCTION_SCALE,
        }
    }

    /// Uploads a new population, writes this frame's view and advances the
    /// light atlas. Returns false until the light atlas is first complete.
    pub fn update(
        &mut self,
        field: &FairField,
        sun: Vec3,
        ctx: &mut RenderContext,
        device: &RenderDevice,
        queue: &RenderQueue,
        cache: &PipelineCache,
        pipelines: &Pipelines,
    ) -> bool {
        let population = &field.population;
        if self.revision != Some(field.revision) {
            let mut instances = population.instances.clone();
            if instances.is_empty() {
                instances.push(Instance::default());
            }
            *self.instances.get_mut() = instances;
            self.instances.write_buffer(device, queue);
            *self.bins.get_mut() = population.bins.clone();
            self.bins.write_buffer(device, queue);
            let mut spheres = population.spheres.clone();
            if spheres.is_empty() {
                spheres.push(Vec4::ZERO);
            }
            *self.spheres.get_mut() = spheres;
            self.spheres.write_buffer(device, queue);
            self.revision = Some(field.revision);
        }
        let column = population.column;
        let radius = RADIUS as f32;
        let shares = placement::level_shares(column.cover, column.largest);
        // The band top is where the largest clouds of this column end.
        let band_top = column.base + 0.8 * column.largest.min(1_400.0) + 150.0;
        self.view.set(FairView {
            origin: population
                .origin
                .as_vec3()
                .extend((field.weather_seconds - population.weather_seconds) as f32),
            east: population
                .east
                .as_vec3()
                .extend(2.0 * BIN_EXTENT / BINS as f32),
            north: population.north.as_vec3().extend(BINS as f32),
            up: population.origin.normalize().as_vec3().extend(BIN_EXTENT),
            slab: Vec4::new(
                radius + population.slab.0,
                radius + population.slab.1,
                radius + column.base,
                radius + band_top,
            ),
            band: Vec4::new(
                self.extinction,
                FAIR_MAX_COVER,
                FAIR_LIQUID.0,
                FAIR_LIQUID.1,
            ),
            reach: Vec4::from_array(placement::REACH),
            shares: Vec4::from_array(shares),
            misc: Vec4::new(25.0, population.instances.len() as f32, column.largest, 0.0),
        });
        self.view.write_buffer(device, queue);

        // Shape axes are the population's tangent axes.
        let local = Vec3::new(
            sun.dot(population.east.as_vec3()),
            sun.dot(population.north.as_vec3()),
            sun.dot(population.origin.normalize().as_vec3()),
        )
        .normalize_or_zero();
        let target = match self.building {
            Some((building, _)) if building.dot(local) >= REFRESH_COS => Some(building),
            _ if self.built.is_some_and(|b| b.dot(local) >= REFRESH_COS) => None,
            _ => Some(local),
        };
        let Some(target) = target else {
            return true;
        };
        let Some(program) = cache.get_compute_pipeline(pipelines.id) else {
            return self.built.is_some();
        };
        let jump = self.built.is_none_or(|b| b.dot(target) < JUMP_COS);
        let first = match self.building {
            Some((building, next)) if building == target && !jump => next,
            _ => 0,
        };
        let last = if jump {
            self.layers
        } else {
            (first + LAYERS_PER_FRAME).min(self.layers)
        };
        self.params.sun = target.extend(self.params.sun.w);
        self.params.range.x = first;
        self.params.range.y = last;
        let mut params = UniformBuffer::from(self.params);
        params.write_buffer(device, queue);
        let group = device.create_bind_group(
            "fair cumulus light build",
            &cache.get_bind_group_layout(&pipelines.layout),
            &BindGroupEntries::with_indices((
                (0, &self.atlas),
                (1, &self.sampler),
                (2, &self.light),
                (3, self.shapes.binding().unwrap()),
                (4, self.owners.binding().unwrap()),
                (5, params.binding().unwrap()),
            )),
        );
        let diagnostics = ctx.diagnostic_recorder();
        let encoder = ctx.command_encoder();
        let diagnostics = diagnostics.as_deref();
        let span = diagnostics.time_span(encoder, "fair_cumulus_light_build");
        {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                label: Some("fair cumulus light build"),
                ..default()
            });
            pass.set_pipeline(program);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(
                self.extent.x.div_ceil(8),
                self.extent.y.div_ceil(8),
                last - first,
            );
        }
        span.end(encoder);
        if last >= self.layers {
            self.built = Some(target);
            self.building = None;
        } else {
            self.building = Some((target, last));
        }
        self.built.is_some()
    }

    pub fn append_render_entries<'a>(&'a self, entries: &mut Vec<BindGroupEntry<'a>>) {
        entries.extend([
            BindGroupEntry {
                binding: 9,
                resource: BindingResource::TextureView(&self.atlas),
            },
            BindGroupEntry {
                binding: 10,
                resource: BindingResource::TextureView(&self.light),
            },
            BindGroupEntry {
                binding: 11,
                resource: self.shapes.binding().unwrap(),
            },
            BindGroupEntry {
                binding: 12,
                resource: self.instances.binding().unwrap(),
            },
            BindGroupEntry {
                binding: 13,
                resource: self.bins.binding().unwrap(),
            },
            BindGroupEntry {
                binding: 14,
                resource: self.view.binding().unwrap(),
            },
            BindGroupEntry {
                binding: 15,
                resource: self.spheres.binding().unwrap(),
            },
        ]);
    }
}
