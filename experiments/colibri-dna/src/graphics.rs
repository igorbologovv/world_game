use crate::asset::Asset;
use crate::baseline::Baseline;
use crate::overlay::Overlay;
use crate::readback::{buffer, Readback, Sample};
use crate::scene::{
    self, Camera, Draw, Mode, Placement, ScheduleOutput, Settings, Tier, MAX_JOBS, MAX_TREES, SUN,
    TIERS,
};
use crate::{failure, Result, ROOT_PATH};
use bytemuck::{Pod, Zeroable};
use igor_renderer::PipelineKey;
use std::path::{Path, PathBuf};
use std::time::Instant;
use wgpu::util::DeviceExt;
use wgpu::{BindingType, BufferUsages, ShaderStages, TextureFormat, TextureUsages};

pub(crate) const DEPTH: TextureFormat = TextureFormat::Depth32Float;
pub(crate) const COLOR: TextureFormat = TextureFormat::Rgba8UnormSrgb;
const SHADOW: u32 = 2048;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Frame {
    view_proj: [[f32; 4]; 4],
    inverse_view_proj: [[f32; 4]; 4],
    light_proj: [[f32; 4]; 4],
    eye: [f32; 4],
    sun: [f32; 4],
    viewport: [f32; 4],
    flags: [u32; 4],
    detail: [u32; 4],
    planes: [[f32; 4]; 5],
    tiers: [Tier; TIERS],
}

pub(crate) struct Graphics {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub adapter: wgpu::AdapterInfo,
    pub asset: Asset,
    size: [u32; 2],
    key: PipelineKey,
    depth: wgpu::Texture,
    shadow: wgpu::TextureView,
    frame: wgpu::Buffer,
    places: wgpu::Buffer,
    jobs: wgpu::Buffer,
    args: wgpu::Buffer,
    schedule: wgpu::ComputePipeline,
    compute: wgpu::BindGroup,
    geometry: wgpu::BindGroup,
    lights: wgpu::BindGroup,
    ground_group: wgpu::BindGroup,
    ground: wgpu::RenderPipeline,
    splats: wgpu::RenderPipeline,
    caster: wgpu::RenderPipeline,
    readback: Readback,
    placements: Vec<Placement>,
    reference: Option<Baseline>,
    reference_count: usize,
    source: PathBuf,
    pub overlay: Option<Overlay>,
    setup_ms: f64,
    pub last_settings: Option<Settings>,
}

pub(crate) async fn adapter(
    instance: &wgpu::Instance,
    surface: Option<&wgpu::Surface<'_>>,
) -> Result<wgpu::Adapter> {
    Ok(instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: surface,
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        })
        .await?)
}

fn init(
    device: &wgpu::Device,
    label: &'static str,
    contents: &[u8],
    usage: BufferUsages,
) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents,
        usage,
    })
}

fn texture(
    device: &wgpu::Device,
    label: &'static str,
    size: [u32; 2],
    levels: u32,
    format: TextureFormat,
    usage: TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

pub(crate) fn offscreen(device: &wgpu::Device, size: [u32; 2]) -> wgpu::Texture {
    texture(
        device,
        "Offscreen output",
        size,
        1,
        COLOR,
        TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
    )
}

fn depth(device: &wgpu::Device, size: [u32; 2], label: &'static str) -> wgpu::Texture {
    texture(
        device,
        label,
        size,
        1,
        DEPTH,
        TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
    )
}

fn input(binding: u32, visibility: ShaderStages, ty: BindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty,
        count: None,
    }
}

fn uniform(binding: u32, visibility: ShaderStages) -> wgpu::BindGroupLayoutEntry {
    input(
        binding,
        visibility,
        BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
    )
}

fn storage(binding: u32, visibility: ShaderStages, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    input(
        binding,
        visibility,
        BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
    )
}

fn layout(
    device: &wgpu::Device,
    label: &'static str,
    entries: &[wgpu::BindGroupLayoutEntry],
) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries,
    })
}

fn buffers(
    device: &wgpu::Device,
    label: &'static str,
    layout: &wgpu::BindGroupLayout,
    buffers: &[&wgpu::Buffer],
) -> wgpu::BindGroup {
    let entries: Vec<_> = buffers
        .iter()
        .enumerate()
        .map(|(i, b)| wgpu::BindGroupEntry {
            binding: i as u32,
            resource: b.as_entire_binding(),
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &entries,
    })
}

fn pipeline_layout(
    device: &wgpu::Device,
    layouts: &[&wgpu::BindGroupLayout],
) -> wgpu::PipelineLayout {
    let groups: Vec<_> = layouts.iter().map(|l| Some(*l)).collect();
    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &groups,
        immediate_size: 0,
    })
}

fn shader(device: &wgpu::Device, name: &'static str, sections: &[&str]) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(name),
        source: wgpu::ShaderSource::Wgsl(sections.join("\n").into()),
    })
}

fn render_pipeline(
    d: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    name: &'static str,
    entry: [&'static str; 2],
    format: Option<TextureFormat>,
    compare: wgpu::CompareFunction,
) -> wgpu::RenderPipeline {
    let target = [format.map(|format| wgpu::ColorTargetState {
        format,
        blend: None,
        write_mask: wgpu::ColorWrites::ALL,
    })];
    d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(name),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(entry[0]),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry[1]),
            compilation_options: Default::default(),
            targets: if format.is_some() { &target } else { &[] },
        }),
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(true),
            depth_compare: Some(compare),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn bark_map(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    path: &Path,
    format: TextureFormat,
) -> Result<wgpu::TextureView> {
    let mut image = image::open(path)?.to_rgba8();
    let size = [image.width(), image.height()];
    let levels = size[0].max(size[1]).ilog2() + 1;
    let tex = texture(
        device,
        "Bark texture",
        size,
        levels,
        format,
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
    );
    for mip in 0..levels {
        if mip != 0 {
            image = image::imageops::resize(
                &image,
                (size[0] >> mip).max(1),
                (size[1] >> mip).max(1),
                image::imageops::FilterType::Triangle,
            );
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: mip,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            image.as_raw(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(image.width() * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: image.width(),
                height: image.height(),
                depth_or_array_layers: 1,
            },
        );
    }
    Ok(tex.create_view(&Default::default()))
}

impl Graphics {
    pub async fn new(
        adapter: wgpu::Adapter,
        color: TextureFormat,
        size: [u32; 2],
        tree: &Path,
        source: PathBuf,
        bark: &Path,
        overlay: bool,
    ) -> Result<Self> {
        let info = adapter.get_info();
        let wanted = wgpu::Features::TIMESTAMP_QUERY
            | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS
            | wgpu::Features::SHADER_INT64
            | wgpu::Features::SHADER_INT64_ATOMIC_ALL_OPS;
        let required = wgpu::Features::INDIRECT_FIRST_INSTANCE;
        if !adapter.features().contains(required) {
            return Err(failure(
                "Vulkan adapter lacks indirect first-instance support",
            ));
        }
        let features = required | adapter.features().intersection(wanted);
        let mut limits = wgpu::Limits::default().using_resolution(adapter.limits());
        // PROC4 uses a read-only atlas and up to this many storage buffers per compute pass.
        limits.max_storage_buffers_per_shader_stage = adapter
            .limits()
            .max_storage_buffers_per_shader_stage
            .min(12);
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Colibri DNA demo"),
                required_features: features,
                required_limits: limits,
                ..Default::default()
            })
            .await?;
        let key = PipelineKey {
            color,
            depth: DEPTH,
            samples: 1,
        };
        let asset = Asset::load(tree)?;
        let frame = buffer(
            &device,
            "Scene uniform",
            size_of::<Frame>() as u64,
            BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        );
        let cylinders = init(
            &device,
            "Shared cylindrical DNA",
            bytemuck::cast_slice(&asset.cylinders),
            BufferUsages::STORAGE,
        );
        let places = buffer(
            &device,
            "Visible tree placements",
            (MAX_TREES * size_of::<Placement>()) as u64,
            BufferUsages::STORAGE | BufferUsages::COPY_DST,
        );
        let jobs = buffer(
            &device,
            "Temporary segment jobs",
            MAX_JOBS * 8,
            BufferUsages::STORAGE,
        );
        let args = buffer(
            &device,
            "Indirect draw records",
            size_of::<ScheduleOutput>() as u64,
            BufferUsages::STORAGE
                | BufferUsages::INDIRECT
                | BufferUsages::COPY_SRC
                | BufferUsages::COPY_DST,
        );
        let all_render = ShaderStages::VERTEX_FRAGMENT;
        let compute_layout = layout(
            &device,
            "Segment scheduling",
            &[
                uniform(0, ShaderStages::COMPUTE),
                storage(1, ShaderStages::COMPUTE, true),
                storage(2, ShaderStages::COMPUTE, true),
                storage(3, ShaderStages::COMPUTE, false),
                storage(4, ShaderStages::COMPUTE, false),
            ],
        );
        let geometry_layout = layout(
            &device,
            "Procedural geometry",
            &[
                uniform(0, all_render),
                storage(1, ShaderStages::VERTEX, true),
                storage(2, ShaderStages::VERTEX, true),
                storage(3, ShaderStages::VERTEX, true),
            ],
        );
        let flat_layout = layout(&device, "Ground view", &[uniform(0, all_render)]);
        let light_layout = layout(
            &device,
            "Bark and sun",
            &[
                input(
                    0,
                    ShaderStages::FRAGMENT,
                    BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                input(
                    1,
                    ShaderStages::FRAGMENT,
                    BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                input(
                    2,
                    ShaderStages::FRAGMENT,
                    BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
                input(
                    3,
                    ShaderStages::FRAGMENT,
                    BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                input(
                    4,
                    ShaderStages::FRAGMENT,
                    BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                ),
            ],
        );
        let compute = buffers(
            &device,
            "Scheduling inputs and outputs",
            &compute_layout,
            &[&frame, &cylinders, &places, &jobs, &args],
        );
        let geometry = buffers(
            &device,
            "Rendering inputs",
            &geometry_layout,
            &[&frame, &cylinders, &places, &jobs],
        );
        let ground_group = buffers(&device, "Flat ground camera", &flat_layout, &[&frame]);
        let shadow =
            depth(&device, [SHADOW; 2], "Local DNA sun map").create_view(&Default::default());
        let albedo = bark_map(
            &device,
            &queue,
            &bark.join("albedo.png"),
            TextureFormat::Rgba8UnormSrgb,
        )?;
        let normal = bark_map(
            &device,
            &queue,
            &bark.join("normal.png"),
            TextureFormat::Rgba8Unorm,
        )?;
        let wrap = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let compare = device.create_sampler(&wgpu::SamplerDescriptor {
            compare: Some(wgpu::CompareFunction::LessEqual),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        use wgpu::BindingResource::{Sampler, TextureView};
        let light_entries = [
            TextureView(&albedo),
            TextureView(&normal),
            Sampler(&wrap),
            TextureView(&shadow),
            Sampler(&compare),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, resource)| wgpu::BindGroupEntry {
            binding: i as u32,
            resource,
        })
        .collect::<Vec<_>>();
        let lights = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Bark and sun inputs"),
            layout: &light_layout,
            entries: &light_entries,
        });
        let common = include_str!("common.wgsl");
        let lighting = include_str!("lighting.wgsl");
        let compute_shader = shader(
            &device,
            "Segment selection",
            &[common, include_str!("schedule.wgsl")],
        );
        let schedule = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Segment culling and work compaction"),
            layout: Some(&pipeline_layout(&device, &[&compute_layout])),
            module: &compute_shader,
            entry_point: Some("schedule"),
            compilation_options: Default::default(),
            cache: None,
        });
        let dna_shader = shader(
            &device,
            "Procedural point rasterization",
            &[common, lighting, include_str!("dna.wgsl")],
        );
        let ground_shader = shader(
            &device,
            "Analytic flat ground",
            &[common, lighting, include_str!("ground.wgsl")],
        );
        let splats = render_pipeline(
            &device,
            &pipeline_layout(&device, &[&geometry_layout, &light_layout]),
            &dna_shader,
            "DNA depth-tested splats",
            ["vs_splat", "fs_splat"],
            Some(color),
            wgpu::CompareFunction::Greater,
        );
        let caster = render_pipeline(
            &device,
            &pipeline_layout(&device, &[&geometry_layout]),
            &dna_shader,
            "DNA sun-map splats",
            ["vs_shadow", "fs_shadow"],
            None,
            wgpu::CompareFunction::Less,
        );
        let ground = render_pipeline(
            &device,
            &pipeline_layout(&device, &[&flat_layout, &light_layout]),
            &ground_shader,
            "Flat ground and sky",
            ["vs_ground", "fs_ground"],
            Some(color),
            wgpu::CompareFunction::Always,
        );
        let overlay = overlay.then(|| Overlay::new(&device, color)).transpose()?;
        let readback = Readback::new(&device, &queue);
        let depth = depth(&device, size, "Scene reverse depth");
        Ok(Self {
            device,
            queue,
            adapter: info,
            asset,
            depth,
            shadow,
            key,
            size,
            frame,
            places,
            jobs,
            args,
            schedule,
            compute,
            geometry,
            lights,
            ground_group,
            ground,
            splats,
            caster,
            readback,
            overlay,
            source,
            placements: Vec::new(),
            reference: None,
            reference_count: 0,
            setup_ms: 0.0,
            last_settings: None,
        })
    }

    pub fn resize(&mut self, size: [u32; 2]) {
        self.size = size;
        self.depth = depth(&self.device, size, "Scene reverse depth");
    }

    pub fn temp_bytes(&self) -> u64 {
        self.frame.size()
            + self.places.size()
            + self.jobs.size()
            + self.args.size()
            + self.readback.bytes()
    }

    pub fn depth_bytes(&self) -> u64 {
        (u64::from(self.size[0]) * u64::from(self.size[1]) + u64::from(SHADOW) * u64::from(SHADOW))
            * 4
    }

    pub fn set_scene(&mut self, settings: Settings) -> Result<()> {
        let start = Instant::now();
        if self.placements.len() != settings.count {
            self.placements = scene::placements(settings.count, self.asset.low.y);
        }
        if settings.mode == Mode::Proc4 {
            if self.reference.is_none() {
                self.reference = Some(Baseline::new(
                    &self.device,
                    &self.queue,
                    &self.source,
                    self.asset.material,
                )?);
            }
            let reference = self.reference.as_mut().unwrap();
            if self.reference_count != settings.count {
                reference.update_placements(&self.placements)?;
                self.reference_count = settings.count;
            }
        }
        self.setup_ms = start.elapsed().as_secs_f64() * 1000.0;
        Ok(())
    }

    pub fn latest(&mut self) -> Option<Sample> {
        let _ = self.device.poll(wgpu::PollType::Poll);
        self.readback.latest()
    }

    pub fn render(
        &mut self,
        output: &wgpu::TextureView,
        camera: Camera,
        settings: Settings,
    ) -> Result<()> {
        let old = self.last_settings;
        if old.is_none_or(|old| old.count != settings.count || old.mode != settings.mode) {
            self.set_scene(settings)?;
        }
        if settings.mode == Mode::Proc4 {
            if old.is_none_or(|old| old.mode != settings.mode || old.budget != settings.budget) {
                std::env::set_var("IGOR_POINT_BUDGET", settings.point_budget().to_string());
            }
            for (env, current, previous) in [
                ("IGOR_FOREST_LOD", settings.lod, old.map(|s| s.lod)),
                ("IGOR_SHADOWS", settings.shadows, old.map(|s| s.shadows)),
            ] {
                if previous != Some(current) || old.is_none_or(|s| s.mode != settings.mode) {
                    std::env::set_var(env, if current { "1" } else { "0" });
                }
            }
        }
        self.last_settings = Some(settings);
        let started = Instant::now();
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Colibri DNA frame"),
            });
        let dna = settings.mode == Mode::Dna;
        let shadow = dna && settings.shadows;
        let [w, h] = self.size;
        let vp = camera.matrix(w, h);
        let mut uniform = Frame {
            view_proj: vp.to_cols_array_2d(),
            inverse_view_proj: vp.inverse().to_cols_array_2d(),
            light_proj: camera.light_matrix().to_cols_array_2d(),
            eye: camera.eye.extend(1.0).to_array(),
            sun: SUN.normalize().extend(1.0).to_array(),
            viewport: [w as f32, h as f32, SHADOW as f32, 0.0],
            flags: [
                settings.culling.into(),
                settings.textures.into(),
                shadow.into(),
                settings.debug,
            ],
            detail: [settings.roughness.into(), 0, 0, 0],
            planes: camera.planes(w, h).map(|p| p.to_array()),
            tiers: [Tier::zeroed(); TIERS],
        };
        let mut sample = Sample {
            mode: settings.mode,
            count: settings.count,
            cpu_ms: 0.0,
            setup_ms: self.setup_ms,
            gpu: None,
            frustum_trees: 0,
            scheduled_trees: 0,
            segments: None,
            joint_jobs: 0,
            points: 0,
            budget: settings.point_budget().into(),
        };
        self.readback.timestamp(&mut encoder, 0);
        if dna {
            let plan = scene::plan(
                &self.placements,
                camera,
                self.size,
                [self.asset.low, self.asset.high],
                self.asset.cylinders.len() as u32,
                settings,
            );
            sample.frustum_trees = plan.frustum_trees;
            sample.scheduled_trees = plan.scheduled_trees;
            uniform.tiers = plan.tiers;
            self.queue
                .write_buffer(&self.frame, 0, bytemuck::bytes_of(&uniform));
            if !plan.trees.is_empty() {
                self.queue
                    .write_buffer(&self.places, 0, bytemuck::cast_slice(&plan.trees));
            }
            let output = ScheduleOutput {
                draws: plan.draws,
                joint_jobs: 0,
            };
            self.queue
                .write_buffer(&self.args, 0, bytemuck::bytes_of(&output));
            if plan.candidates != 0 {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("Cull and compact DNA segments"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.schedule);
                pass.set_bind_group(0, &self.compute, &[]);
                pass.dispatch_workgroups(plan.candidates.div_ceil(64), 1, 1);
            }
        } else {
            self.queue
                .write_buffer(&self.frame, 0, bytemuck::bytes_of(&uniform));
            let reference = self.reference.as_mut().unwrap();
            reference.prepare(
                &self.device,
                &self.queue,
                &mut encoder,
                self.key,
                camera,
                self.size,
            )?;
            sample.frustum_trees = reference.renderer.submitted_models()[0];
            sample.scheduled_trees = sample.frustum_trees;
            sample.points = reference.renderer.work().selected;
        }
        sample.cpu_ms = started.elapsed().as_secs_f64() * 1000.0;
        self.readback.timestamp(&mut encoder, 1);
        if shadow {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("DNA directional shadows"),
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadow,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&self.caster);
            pass.set_bind_group(0, &self.geometry, &[]);
            for i in 0..TIERS {
                pass.draw_indirect(&self.args, (i * size_of::<Draw>()) as u64);
            }
        }
        self.readback.timestamp(&mut encoder, 2);
        let depth = self.depth.create_view(&Default::default());
        let colors = [Some(wgpu::RenderPassColorAttachment {
            view: output,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })];
        let depth_target = |load| {
            Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth,
                depth_ops: Some(wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            })
        };
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Flat ground and trees"),
                color_attachments: &colors,
                depth_stencil_attachment: depth_target(wgpu::LoadOp::Clear(0.0)),
                ..Default::default()
            });
            pass.set_pipeline(&self.ground);
            pass.set_bind_group(0, &self.ground_group, &[]);
            pass.set_bind_group(1, &self.lights, &[]);
            pass.draw(0..3, 0..1);
            if dna {
                pass.set_pipeline(&self.splats);
                pass.set_bind_group(0, &self.geometry, &[]);
                pass.set_bind_group(1, &self.lights, &[]);
                for i in 0..TIERS {
                    pass.draw_indirect(&self.args, (i * size_of::<Draw>()) as u64);
                }
            }
        }
        let load = [colors[0].clone().map(|mut c| {
            c.ops.load = wgpu::LoadOp::Load;
            c
        })];
        if !dna {
            let reference = &mut self.reference.as_mut().unwrap().renderer;
            if settings.shadows
                && reference.prepare_shadow_receiver(
                    &self.device,
                    &self.queue,
                    self.key,
                    &self.depth,
                    [0.0; 2],
                    [0.0, 1.0],
                )
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("PROC4 sun receiver"),
                    color_attachments: &load,
                    ..Default::default()
                });
                reference.draw_shadow_receiver(&mut pass, self.key);
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("PROC4 point resolve composite"),
                color_attachments: &load,
                depth_stencil_attachment: depth_target(wgpu::LoadOp::Load),
                ..Default::default()
            });
            reference.draw(&mut pass, self.key);
        }
        self.readback.timestamp(&mut encoder, 3);
        if let Some(overlay) = &self.overlay {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Live point statistics"),
                color_attachments: &load,
                ..Default::default()
            });
            overlay.draw(&mut pass);
        }
        let slot = self
            .readback
            .encode(&mut encoder, dna.then_some(&self.args));
        self.queue.submit([encoder.finish()]);
        if let Some(i) = slot {
            self.readback.map(i, sample);
        }
        Ok(())
    }
}

pub(crate) fn default_bark() -> PathBuf {
    Path::new(ROOT_PATH).join("assets/models/hero_oak/igor/bark")
}
