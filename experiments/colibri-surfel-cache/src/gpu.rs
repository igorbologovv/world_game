use std::{path::Path, sync::mpsc, time::Duration};

use ash::vk;
use bytemuck::{Pod, Zeroable};
use glam::{
    Vec3,
    camera::rh::{proj::directx, view},
};
use serde::Serialize;
use wgpu::{self as w, util::DeviceExt};

use crate::{
    Mode, Settings,
    cache::{
        ANCHORS, Camera, Draw, Job, MAX_JOBS, MAX_VISIBLE, PAGE_BYTES, PAGE_SAMPLES, Plan,
        RECORD_BYTES, VFOV,
    },
    hud::{Item, MAX_ITEMS},
    recipe::{self, FELT_SIDE, KINDS, Recipes, Vertex},
};

pub type Error = Box<dyn std::error::Error>;
const PAIR_BYTES: u64 = 128 * 1024 * 1024;
const DEPTH: w::TextureFormat = w::TextureFormat::Depth32Float;
const COLOR: w::TextureFormat = w::TextureFormat::Rgba8UnormSrgb;
const FIELD: &str = include_str!("shaders/field.wgsl");
const RECONSTRUCT: &str = include_str!("shaders/reconstruct.wgsl");
const DRAW: &str = include_str!("shaders/draw.wgsl");
const TERRAIN: &str = include_str!("shaders/terrain.wgsl");
const HUD: &str = include_str!("shaders/hud.wgsl");

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    clip: [[f32; 4]; 4],
    eye_threshold: [f32; 4],
    sun_strength: [f32; 4],
    dimensions: [f32; 4],
    world: [u32; 4],
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Memory {
    pub physical_bytes: Option<u64>,
    pub driver_local_usage_bytes: Option<u64>,
    pub driver_local_budget_bytes: Option<u64>,
    pub wgpu_buffer_bytes: u64,
    pub wgpu_texture_bytes: u64,
}

fn memory(device: &w::Device) -> Memory {
    let c = device.get_internal_counters().hal;
    let mut result = Memory {
        wgpu_buffer_bytes: c.buffer_memory.read().max(0) as u64,
        wgpu_texture_bytes: c.texture_memory.read().max(0) as u64,
        ..Default::default()
    };
    // This guard borrows wgpu's live Vulkan device. Query only its own physical
    // device and read the properties owned by the driver.
    unsafe {
        let Some(native) = device.as_hal::<w::hal::api::Vulkan>() else {
            return result;
        };
        let has_budget = native
            .enabled_device_extensions()
            .contains(&ash::ext::memory_budget::NAME);
        let mut budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
        let mut props = vk::PhysicalDeviceMemoryProperties2::default();
        if has_budget {
            props = props.push_next(&mut budget);
        }
        native
            .shared_instance()
            .raw_instance()
            .get_physical_device_memory_properties2(native.raw_physical_device(), &mut props);
        let heaps = &props.memory_properties.memory_heaps
            [..props.memory_properties.memory_heap_count as usize];
        let mut physical = 0;
        let mut usage = 0;
        let mut available = 0;
        for (i, heap) in heaps.iter().enumerate() {
            if heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL) {
                physical += heap.size;
                usage += budget.heap_usage[i];
                available += budget.heap_budget[i];
            }
        }
        result.physical_bytes = Some(physical);
        result.driver_local_usage_bytes = has_budget.then_some(usage);
        result.driver_local_budget_bytes = has_budget.then_some(available);
    }
    result
}

#[derive(Clone, Copy, Default)]
pub struct GpuTime {
    pub reconstruction_ms: Option<f64>,
    pub render_ms: Option<f64>,
    pub active: u32,
}

pub struct Target(Option<w::SurfaceTexture>);

struct Bank {
    jobs: w::Buffer,
    draws: w::Buffer,
    rebuild: w::BindGroup,
    read: w::BindGroup,
}

struct Timings {
    stamps: w::QuerySet,
    resolved: w::Buffer,
    period: f64,
}

struct Mesh {
    vertex: w::Buffer,
    index: w::Buffer,
    ranges: [std::ops::Range<u32>; 4],
}

pub struct Gpu {
    pub device: w::Device,
    queue: w::Queue,
    surface: Option<w::Surface<'static>>,
    config: Option<w::SurfaceConfiguration>,
    output: w::Texture,
    depth: w::Texture,
    format: w::TextureFormat,
    pub width: u32,
    pub height: u32,
    pub adapter: w::AdapterInfo,
    pub capacity: u64,
    pub page_count: usize,
    pub description_bytes: u64,
    pub memory: Memory,
    pub completed: u64,
    mode: Mode,
    pages_per_bank: usize,
    page_samples: u32,
    banks: Vec<Bank>,
    globals: w::Buffer,
    scene_bind: w::BindGroup,
    active: w::Buffer,
    result: w::Buffer,
    timings: Option<Timings>,
    points: w::RenderPipeline,
    bed: w::RenderPipeline,
    sky: w::RenderPipeline,
    compute: w::ComputePipeline,
    hud: w::RenderPipeline,
    hud_bind: w::BindGroup,
    hud_buffer: w::Buffer,
    mesh: Option<Mesh>,
}

impl Gpu {
    pub fn new(
        settings: &Settings,
        window: Option<std::sync::Arc<winit::window::Window>>,
    ) -> Result<Self, Error> {
        futures_lite::future::block_on(Self::initialize(settings, window))
    }

    async fn initialize(
        settings: &Settings,
        window: Option<std::sync::Arc<winit::window::Window>>,
    ) -> Result<Self, Error> {
        let mut desc = w::InstanceDescriptor::new_without_display_handle();
        desc.backends = w::Backends::VULKAN;
        let instance = w::Instance::new(desc);
        let surface = window.map(|w| instance.create_surface(w)).transpose()?;
        let adapter = instance
            .request_adapter(&w::RequestAdapterOptions {
                power_preference: w::PowerPreference::HighPerformance,
                compatible_surface: surface.as_ref(),
                ..Default::default()
            })
            .await?;
        let info = adapter.get_info();
        let cached = settings.mode == Mode::Cached;
        let mesh_mode = settings.mode == Mode::Triangles;
        let page_samples = if mesh_mode { ANCHORS } else { PAGE_SAMPLES };
        let stride = u64::from(page_samples) * RECORD_BYTES;
        let page_count = if cached {
            (u64::from(settings.cache_mib) * 1024 * 1024 / PAGE_BYTES) as usize
        } else if mesh_mode {
            MAX_JOBS
        } else {
            MAX_VISIBLE
        };
        let adapter_limits = adapter.limits();
        let max_bank = PAIR_BYTES
            .min(adapter_limits.max_buffer_size)
            .min(adapter_limits.max_storage_buffer_binding_size);
        let pages_per_bank = (max_bank / stride) as usize;
        if pages_per_bank == 0 {
            return Err("adapter storage binding cannot fit a cache page".into());
        }
        let bound = pages_per_bank.min(page_count) as u64 * stride;
        let mut limits = w::Limits::default().using_resolution(adapter_limits);
        limits.max_storage_buffer_binding_size = bound.max(1024 * 1024);
        limits.max_buffer_size = limits.max_buffer_size.max(bound);
        let features = adapter.features() & w::Features::TIMESTAMP_QUERY;
        let (device, queue) = adapter
            .request_device(&w::DeviceDescriptor {
                label: Some("Colibri surfel benchmark"),
                required_features: features,
                required_limits: limits,
                ..Default::default()
            })
            .await?;
        let mut config = surface
            .as_ref()
            .and_then(|s| s.get_default_config(&adapter, settings.width, settings.height));
        if surface.is_some() && config.is_none() {
            return Err("surface does not support a Vulkan presentation format".into());
        }
        if let (Some(surface), Some(config)) = (&surface, &mut config) {
            let caps = surface.get_capabilities(&adapter);
            config.format = caps
                .formats
                .iter()
                .copied()
                .find(w::TextureFormat::is_srgb)
                .unwrap_or(config.format);
            config.present_mode = if settings.vsync {
                w::PresentMode::AutoVsync
            } else {
                w::PresentMode::AutoNoVsync
            };
            surface.configure(&device, config);
        }
        let format = config.as_ref().map_or(COLOR, |config| config.format);
        let width = settings.width;
        let height = settings.height;
        let (output, depth) = targets(&device, width, height, format);

        let globals = buffer(
            &device,
            "frame uniform",
            size_of::<Globals>() as u64,
            w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
        );
        let data = uploaded(
            &device,
            "surface profile and pigment coefficients",
            bytemuck::bytes_of(&recipe::precompute(settings.seed)),
            w::BufferUsages::STORAGE,
        );
        let felt = recipe::felt(settings.seed);
        let tile = texture(
            &device,
            "periodic moss pigment and cavity",
            FELT_SIDE,
            FELT_SIDE,
            w::TextureFormat::Rgba8Unorm,
            w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
        );
        queue.write_texture(
            tile.as_image_copy(),
            &felt,
            w::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(FELT_SIDE * 4),
                rows_per_image: Some(FELT_SIDE),
            },
            tile.size(),
        );
        let felt_view = tile.create_view(&Default::default());
        let sampler = device.create_sampler(&w::SamplerDescriptor {
            address_mode_u: w::AddressMode::Repeat,
            address_mode_v: w::AddressMode::Repeat,
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            ..Default::default()
        });
        let global_layout = device.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
            label: Some("lighting and procedural inputs"),
            entries: &[
                slot(
                    0,
                    w::ShaderStages::all(),
                    w::BindingType::Buffer {
                        ty: w::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                storage(1, w::ShaderStages::COMPUTE | w::ShaderStages::VERTEX, true),
                slot(
                    2,
                    w::ShaderStages::FRAGMENT,
                    w::BindingType::Texture {
                        sample_type: w::TextureSampleType::Float { filterable: true },
                        view_dimension: w::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                slot(
                    3,
                    w::ShaderStages::FRAGMENT,
                    w::BindingType::Sampler(w::SamplerBindingType::Filtering),
                ),
            ],
        });
        let scene_bind = bind(
            &device,
            "shared math",
            &global_layout,
            &[
                entry(0, &globals),
                entry(1, &data),
                w::BindGroupEntry {
                    binding: 2,
                    resource: w::BindingResource::TextureView(&felt_view),
                },
                w::BindGroupEntry {
                    binding: 3,
                    resource: w::BindingResource::Sampler(&sampler),
                },
            ],
        );
        let build_layout = layout(
            &device,
            "reconstruct pages",
            &[
                storage(0, w::ShaderStages::COMPUTE, false),
                storage(1, w::ShaderStages::COMPUTE, true),
                storage(2, w::ShaderStages::COMPUTE, false),
            ],
        );
        let read_layout = layout(
            &device,
            "resident pages",
            &[
                storage(0, w::ShaderStages::VERTEX, true),
                storage(1, w::ShaderStages::VERTEX, true),
            ],
        );
        let hud_layout = layout(
            &device,
            "diagnostic glyphs",
            &[storage(0, w::ShaderStages::VERTEX, true)],
        );
        let active = buffer(
            &device,
            "GPU reconstructed live records",
            4,
            w::BufferUsages::STORAGE | w::BufferUsages::COPY_SRC | w::BufferUsages::COPY_DST,
        );
        let result = buffer(
            &device,
            "per-frame diagnostic readback",
            40,
            w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ,
        );
        let hud_buffer = buffer(
            &device,
            "overlay glyph stream",
            (size_of::<Item>() * MAX_ITEMS) as u64,
            w::BufferUsages::STORAGE | w::BufferUsages::COPY_DST,
        );
        let hud_bind = bind(
            &device,
            "overlay glyph stream",
            &hud_layout,
            &[entry(0, &hud_buffer)],
        );
        let mut banks = Vec::new();
        for first in (0..page_count).step_by(pages_per_bank) {
            let slots = pages_per_bank.min(page_count - first);
            let name = match settings.mode {
                Mode::Cached => "Persistent surfel bank",
                Mode::Uncached => "Transient visible surfels",
                Mode::Triangles => "Triangle instance placements",
            };
            let pool = buffer(
                &device,
                name,
                slots as u64 * stride,
                w::BufferUsages::STORAGE | w::BufferUsages::COPY_SRC,
            );
            let jobs = buffer(
                &device,
                "fixed reconstruction job stream",
                (MAX_JOBS * size_of::<Job>()) as u64,
                w::BufferUsages::STORAGE | w::BufferUsages::COPY_DST,
            );
            let draws = buffer(
                &device,
                "fixed visible page stream",
                (MAX_VISIBLE * size_of::<Draw>()) as u64,
                w::BufferUsages::STORAGE | w::BufferUsages::COPY_DST,
            );
            let rebuild = bind(
                &device,
                name,
                &build_layout,
                &[entry(0, &pool), entry(1, &jobs), entry(2, &active)],
            );
            let read = bind(
                &device,
                name,
                &read_layout,
                &[entry(0, &pool), entry(1, &draws)],
            );
            banks.push(Bank {
                jobs,
                draws,
                rebuild,
                read,
            });
        }
        let compute_layout = pipelines(&device, &[&global_layout, &build_layout]);
        let render_layout = pipelines(&device, &[&global_layout, &read_layout]);
        let ground_layout = pipelines(&device, &[&global_layout]);
        let overlay_layout = pipelines(&device, &[&global_layout, &hud_layout]);
        let compute_source = shader(&device, "procedural reconstruction", RECONSTRUCT);
        let compute = device.create_compute_pipeline(&w::ComputePipelineDescriptor {
            label: Some("mathematical surface reconstruction"),
            layout: Some(&compute_layout),
            module: &compute_source,
            entry_point: Some("reconstruct"),
            compilation_options: Default::default(),
            cache: None,
        });
        let point_source = shader(&device, "surfel and triangle shading", DRAW);
        let ground_source = shader(&device, "opaque terrain fallback", TERRAIN);
        let hud_source = shader(&device, "diagnostic glyphs", HUD);
        let triangle_layout = [Some(w::VertexBufferLayout {
            array_stride: size_of::<Vertex>() as u64,
            step_mode: w::VertexStepMode::Vertex,
            attributes: &w::vertex_attr_array![0=>Float32x3,1=>Float32x3],
        })];
        let points = render(
            &device,
            &point_source,
            &render_layout,
            format,
            if mesh_mode {
                ("triangle_vs", "triangle_fs")
            } else {
                ("point_vs", "point_fs")
            },
            if mesh_mode { &triangle_layout } else { &[] },
            if mesh_mode {
                w::PrimitiveTopology::TriangleList
            } else {
                w::PrimitiveTopology::TriangleStrip
            },
            true,
            w::CompareFunction::Less,
            None,
        );
        let bed = render(
            &device,
            &ground_source,
            &ground_layout,
            format,
            ("ground_vs", "ground_fs"),
            &[],
            w::PrimitiveTopology::TriangleList,
            true,
            w::CompareFunction::Less,
            None,
        );
        let sky = render(
            &device,
            &ground_source,
            &ground_layout,
            format,
            ("sky_vs", "sky_fs"),
            &[],
            w::PrimitiveTopology::TriangleList,
            false,
            w::CompareFunction::Equal,
            None,
        );
        let hud = render(
            &device,
            &hud_source,
            &overlay_layout,
            format,
            ("hud_vs", "hud_fs"),
            &[],
            w::PrimitiveTopology::TriangleStrip,
            false,
            w::CompareFunction::Always,
            Some(w::BlendState::ALPHA_BLENDING),
        );
        let mesh = mesh_mode.then(|| {
            let source = recipe::triangle_library();
            Mesh {
                vertex: uploaded(
                    &device,
                    "conventional instanced template vertices",
                    bytemuck::cast_slice(&source.vertices),
                    w::BufferUsages::VERTEX,
                ),
                index: uploaded(
                    &device,
                    "conventional instanced template indices",
                    bytemuck::cast_slice(&source.indices),
                    w::BufferUsages::INDEX,
                ),
                ranges: source.ranges,
            }
        });
        let timings = features
            .contains(w::Features::TIMESTAMP_QUERY)
            .then(|| Timings {
                stamps: device.create_query_set(&w::QuerySetDescriptor {
                    label: Some("reconstruction and drawing"),
                    ty: w::QueryType::Timestamp,
                    count: 4,
                }),
                resolved: buffer(
                    &device,
                    "resolved GPU timestamps",
                    256,
                    w::BufferUsages::QUERY_RESOLVE | w::BufferUsages::COPY_SRC,
                ),
                period: f64::from(queue.get_timestamp_period()),
            });
        let initial_memory = memory(&device);
        Ok(Self {
            device,
            queue,
            surface,
            config,
            output,
            depth,
            format,
            width,
            height,
            adapter: info,
            capacity: page_count as u64 * stride,
            description_bytes: (size_of::<Recipes>() + felt.len()) as u64,
            page_count,
            memory: initial_memory,
            completed: 0,
            mode: settings.mode,
            pages_per_bank,
            page_samples,
            banks,
            globals,
            scene_bind,
            active,
            result,
            timings,
            points,
            bed,
            sky,
            compute,
            hud,
            hud_bind,
            hud_buffer,
            mesh,
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 || (width, height) == (self.width, self.height) {
            return;
        }
        self.width = width;
        self.height = height;
        (self.output, self.depth) = targets(&self.device, width, height, self.format);
        self.reconfigure();
    }

    fn reconfigure(&mut self) {
        if let (Some(surface), Some(config)) = (&self.surface, &mut self.config) {
            config.width = self.width;
            config.height = self.height;
            surface.configure(&self.device, config);
        }
    }

    pub fn refresh_memory(&mut self) {
        self.memory = memory(&self.device);
    }

    pub fn acquire(&mut self) -> Result<Option<Target>, Error> {
        let acquired = if let Some(surface) = &self.surface {
            match surface.get_current_texture() {
                w::CurrentSurfaceTexture::Success(frame)
                | w::CurrentSurfaceTexture::Suboptimal(frame) => Some(frame),
                w::CurrentSurfaceTexture::Timeout | w::CurrentSurfaceTexture::Occluded => {
                    return Ok(None);
                }
                w::CurrentSurfaceTexture::Outdated | w::CurrentSurfaceTexture::Lost => {
                    self.reconfigure();
                    return Ok(None);
                }
                w::CurrentSurfaceTexture::Validation => {
                    return Err("present surface validation failed".into());
                }
            }
        } else {
            None
        };
        Ok(Some(Target(acquired)))
    }

    /// The reference runner submits one frame at a time for directly measured
    /// CPU-to-GPU latency. A page is reusable only after the actual queue fence.
    pub fn frame(
        &mut self,
        target: Target,
        frame: u64,
        settings: &Settings,
        threshold: f32,
        camera: Camera,
        plan: &Plan,
        overlay: &[Item],
        sun: Vec3,
    ) -> Result<GpuTime, Error> {
        let acquired = target.0;
        let output = acquired
            .as_ref()
            .map_or(&self.output, |f| &f.texture)
            .create_view(&Default::default());
        let depth = self.depth.create_view(&Default::default());
        let focal = self.height as f32 * 0.5 / (VFOV * 0.5).tan();
        let view = view::look_to_mat4(camera.eye, camera.forward(), Vec3::Y);
        let project =
            directx::perspective(VFOV, self.width as f32 / self.height as f32, 0.026, 520.0);
        let subdivisions = (settings.terrain * 2).clamp(20, 250);
        let world = Globals {
            clip: (project * view).to_cols_array_2d(),
            eye_threshold: camera.eye.extend(threshold).to_array(),
            sun_strength: sun.extend(1.0).to_array(),
            dimensions: [self.width as f32, self.height as f32, focal, 0.0],
            world: [
                settings.seed,
                settings.terrain,
                subdivisions,
                u32::from(self.mode == Mode::Triangles),
            ],
        };
        self.queue
            .write_buffer(&self.globals, 0, bytemuck::bytes_of(&world));
        if !overlay.is_empty() {
            self.queue
                .write_buffer(&self.hud_buffer, 0, bytemuck::cast_slice(overlay));
        }
        let mut jobs: Vec<Vec<Job>> = vec![Vec::new(); self.banks.len()];
        let mut draws: Vec<Vec<(Draw, u32)>> = vec![Vec::new(); self.banks.len()];
        for page in &plan.builds {
            let mut item = page.job;
            item.base = (page.slot % self.pages_per_bank) as u32 * self.page_samples;
            jobs[page.slot / self.pages_per_bank].push(item);
        }
        for page in &plan.draws {
            let mut item = page.data;
            item.base = (page.slot % self.pages_per_bank) as u32 * self.page_samples;
            draws[page.slot / self.pages_per_bank].push((item, page.layers));
        }
        for (i, bank) in self.banks.iter().enumerate() {
            if !jobs[i].is_empty() {
                self.queue
                    .write_buffer(&bank.jobs, 0, bytemuck::cast_slice(&jobs[i]));
            }
            if !draws[i].is_empty() {
                let items: Vec<_> = draws[i].iter().map(|(draw, _)| *draw).collect();
                self.queue
                    .write_buffer(&bank.draws, 0, bytemuck::cast_slice(&items));
            }
        }
        let mut encoder = self
            .device
            .create_command_encoder(&w::CommandEncoderDescriptor {
                label: Some("bounded surfel frame"),
            });
        encoder.clear_buffer(&self.active, 0, None);
        {
            let mut pass = encoder.begin_compute_pass(&w::ComputePassDescriptor {
                label: Some("cache misses only"),
                timestamp_writes: self
                    .timings
                    .as_ref()
                    .map(|t| w::ComputePassTimestampWrites {
                        query_set: &t.stamps,
                        beginning_of_pass_write_index: Some(0),
                        end_of_pass_write_index: Some(1),
                    }),
            });
            if !plan.builds.is_empty() {
                pass.set_pipeline(&self.compute);
                pass.set_bind_group(0, &self.scene_bind, &[]);
                for (i, bank) in self.banks.iter().enumerate() {
                    if jobs[i].is_empty() {
                        continue;
                    }
                    pass.set_bind_group(1, &bank.rebuild, &[]);
                    pass.dispatch_workgroups(ANCHORS / 64, jobs[i].len() as u32, 1);
                }
            }
        }
        {
            let mut pass = encoder.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("moss and terrain"),
                color_attachments: &[Some(w::RenderPassColorAttachment {
                    view: &output,
                    depth_slice: None,
                    resolve_target: None,
                    ops: w::Operations {
                        load: w::LoadOp::Clear(w::Color::BLACK),
                        store: w::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(w::Operations {
                        load: w::LoadOp::Clear(1.0),
                        store: w::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: self.timings.as_ref().map(|t| w::RenderPassTimestampWrites {
                    query_set: &t.stamps,
                    beginning_of_pass_write_index: Some(2),
                    end_of_pass_write_index: Some(3),
                }),
                ..Default::default()
            });
            pass.set_pipeline(&self.points);
            pass.set_bind_group(0, &self.scene_bind, &[]);
            if let Some(mesh) = &self.mesh {
                pass.set_vertex_buffer(0, mesh.vertex.slice(..));
                pass.set_index_buffer(mesh.index.slice(..), w::IndexFormat::Uint16);
            }
            for (i, bank) in self.banks.iter().enumerate() {
                if draws[i].is_empty() {
                    continue;
                }
                pass.set_bind_group(1, &bank.read, &[]);
                for (j, (_, layers)) in draws[i].iter().enumerate() {
                    if let Some(mesh) = &self.mesh {
                        let base = j as u32 * ANCHORS;
                        for ((start, count), range) in KINDS.iter().zip(&mesh.ranges) {
                            pass.draw_indexed(range.clone(), 0, base + start..base + start + count);
                        }
                    } else {
                        let base = j as u32 * PAGE_SAMPLES;
                        pass.draw(0..4, base..base + layers * ANCHORS);
                    }
                }
            }
            // Opaque foreground establishes depth before material shading of the
            // fallback bed. It remains available under all stochastic gaps.
            pass.set_pipeline(&self.bed);
            pass.set_bind_group(0, &self.scene_bind, &[]);
            pass.draw(0..subdivisions * subdivisions * 6, 0..1);
            pass.set_pipeline(&self.sky);
            pass.draw(0..3, 0..1);
            if !overlay.is_empty() {
                pass.set_pipeline(&self.hud);
                pass.set_bind_group(1, &self.hud_bind, &[]);
                pass.draw(0..4, 0..overlay.len() as u32);
            }
        }
        if let Some(t) = &self.timings {
            encoder.resolve_query_set(&t.stamps, 0..4, &t.resolved, 0);
            encoder.copy_buffer_to_buffer(&t.resolved, 0, &self.result, 0, 32);
        }
        encoder.copy_buffer_to_buffer(&self.active, 0, &self.result, 32, 4);
        let ticket = self.queue.submit([encoder.finish()]);
        let slice = self.result.slice(..);
        let (tx, rx) = mpsc::sync_channel(1);
        slice.map_async(w::MapMode::Read, move |status| {
            let _ = tx.send(status);
        });
        self.device.poll(w::PollType::Wait {
            submission_index: Some(ticket),
            timeout: Some(Duration::from_secs(30)),
        })?;
        rx.recv_timeout(Duration::from_secs(3))??;
        self.completed = frame;
        let timings = {
            let data = slice.get_mapped_range()?;
            let read64 = |i: usize| u64::from_le_bytes(data[i..i + 8].try_into().unwrap());
            GpuTime {
                reconstruction_ms: self.timings.as_ref().map(|t| {
                    if plan.builds.is_empty() {
                        0.0
                    } else {
                        read64(8).saturating_sub(read64(0)) as f64 * t.period / 1e6
                    }
                }),
                render_ms: self
                    .timings
                    .as_ref()
                    .map(|t| read64(24).saturating_sub(read64(16)) as f64 * t.period / 1e6),
                active: u32::from_le_bytes(data[32..36].try_into().unwrap()),
            }
        };
        self.result.unmap();
        if let Some(acquired) = acquired {
            self.queue.present(acquired);
        }
        Ok(timings)
    }

    pub fn capture(&self, path: &Path) -> Result<(), Error> {
        if self.surface.is_some() {
            return Err("PNG readback is supported in headless mode".into());
        }
        let raw_stride = self.width * 4;
        let stride =
            raw_stride.div_ceil(w::COPY_BYTES_PER_ROW_ALIGNMENT) * w::COPY_BYTES_PER_ROW_ALIGNMENT;
        let staging = buffer(
            &self.device,
            "PNG screenshot readback",
            u64::from(stride) * u64::from(self.height),
            w::BufferUsages::MAP_READ | w::BufferUsages::COPY_DST,
        );
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            self.output.as_image_copy(),
            w::TexelCopyBufferInfo {
                buffer: &staging,
                layout: w::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(self.height),
                },
            },
            self.output.size(),
        );
        let ticket = self.queue.submit([encoder.finish()]);
        let slice = staging.slice(..);
        let (tx, rx) = mpsc::sync_channel(1);
        slice.map_async(w::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        self.device.poll(w::PollType::Wait {
            submission_index: Some(ticket),
            timeout: Some(Duration::from_secs(30)),
        })?;
        rx.recv_timeout(Duration::from_secs(3))??;
        let rows = slice.get_mapped_range()?;
        let mut pixels = Vec::with_capacity((raw_stride * self.height) as usize);
        for row in rows.chunks_exact(stride as usize) {
            pixels.extend_from_slice(&row[..raw_stride as usize]);
        }
        let mut output = png::Encoder::new(
            std::io::BufWriter::new(std::fs::File::create(path)?),
            self.width,
            self.height,
        );
        output.set_color(png::ColorType::Rgba);
        output.set_depth(png::BitDepth::Eight);
        output.write_header()?.write_image_data(&pixels)?;
        Ok(())
    }
}

fn shader(device: &w::Device, label: &str, body: &str) -> w::ShaderModule {
    device.create_shader_module(w::ShaderModuleDescriptor {
        label: Some(label),
        source: w::ShaderSource::Wgsl(format!("{FIELD}\n{body}").into()),
    })
}
fn buffer(device: &w::Device, label: &str, size: u64, usage: w::BufferUsages) -> w::Buffer {
    device.create_buffer(&w::BufferDescriptor {
        label: Some(label),
        size,
        usage,
        mapped_at_creation: false,
    })
}
fn uploaded(device: &w::Device, label: &str, bytes: &[u8], usage: w::BufferUsages) -> w::Buffer {
    device.create_buffer_init(&w::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytes,
        usage,
    })
}
fn texture(
    device: &w::Device,
    label: &str,
    width: u32,
    height: u32,
    format: w::TextureFormat,
    usage: w::TextureUsages,
) -> w::Texture {
    device.create_texture(&w::TextureDescriptor {
        label: Some(label),
        size: w::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}
fn targets(
    device: &w::Device,
    width: u32,
    height: u32,
    format: w::TextureFormat,
) -> (w::Texture, w::Texture) {
    (
        texture(
            device,
            "headless render target",
            width,
            height,
            format,
            w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
        ),
        texture(
            device,
            "terrain and vegetation depth",
            width,
            height,
            DEPTH,
            w::TextureUsages::RENDER_ATTACHMENT,
        ),
    )
}
fn slot(binding: u32, visibility: w::ShaderStages, ty: w::BindingType) -> w::BindGroupLayoutEntry {
    w::BindGroupLayoutEntry {
        binding,
        visibility,
        ty,
        count: None,
    }
}
fn storage(binding: u32, visibility: w::ShaderStages, read_only: bool) -> w::BindGroupLayoutEntry {
    slot(
        binding,
        visibility,
        w::BindingType::Buffer {
            ty: w::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
    )
}
fn entry(binding: u32, buffer: &w::Buffer) -> w::BindGroupEntry<'_> {
    w::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}
fn layout(
    device: &w::Device,
    label: &str,
    entries: &[w::BindGroupLayoutEntry],
) -> w::BindGroupLayout {
    device.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
        label: Some(label),
        entries,
    })
}
fn bind(
    device: &w::Device,
    label: &str,
    layout: &w::BindGroupLayout,
    entries: &[w::BindGroupEntry],
) -> w::BindGroup {
    device.create_bind_group(&w::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries,
    })
}
fn pipelines(device: &w::Device, bind_group_layouts: &[&w::BindGroupLayout]) -> w::PipelineLayout {
    let layouts: Vec<_> = bind_group_layouts.iter().map(|l| Some(*l)).collect();
    device.create_pipeline_layout(&w::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &layouts,
        immediate_size: 0,
    })
}
fn render(
    device: &w::Device,
    module: &w::ShaderModule,
    layout: &w::PipelineLayout,
    format: w::TextureFormat,
    names: (&str, &str),
    buffers: &[Option<w::VertexBufferLayout>],
    topology: w::PrimitiveTopology,
    depth: bool,
    compare: w::CompareFunction,
    blend: Option<w::BlendState>,
) -> w::RenderPipeline {
    let vertex = w::VertexState {
        module,
        entry_point: Some(names.0),
        buffers,
        compilation_options: Default::default(),
    };
    let targets = [Some(w::ColorTargetState {
        format,
        blend,
        write_mask: w::ColorWrites::ALL,
    })];
    let fragment = w::FragmentState {
        module,
        entry_point: Some(names.1),
        targets: &targets,
        compilation_options: Default::default(),
    };
    device.create_render_pipeline(&w::RenderPipelineDescriptor {
        label: Some(names.0),
        layout: Some(layout),
        vertex,
        fragment: Some(fragment),
        primitive: w::PrimitiveState {
            topology,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(w::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(depth),
            depth_compare: Some(compare),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn benchmark_wgsl_validates_without_a_vulkan_device() {
        for body in [RECONSTRUCT, DRAW, TERRAIN, HUD] {
            let code = format!("{FIELD}\n{body}");
            let module = naga::front::wgsl::parse_str(&code)
                .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&code)));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&module)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&code)));
        }
    }
}
