use crate::asset::Asset;
use crate::baseline::{Forest, Reference};
use crate::overlay::Overlay;
use crate::readback::{buffer, Readback, Sample};
use crate::scene::{self, Camera, Settings};
use crate::Result;
use bytemuck::{Pod, Zeroable};
use igor_renderer::PipelineKey;
use std::path::{Path, PathBuf};
use std::time::Instant;
use wgpu::{BufferUsages, TextureFormat, TextureUsages};

pub(crate) const DEPTH: TextureFormat = TextureFormat::Depth32Float;
pub(crate) const COLOR: TextureFormat = TextureFormat::Rgba8UnormSrgb;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GroundFrame {
    view_proj: [[f32; 4]; 4],
    inverse_view_proj: [[f32; 4]; 4],
    eye: [f32; 4],
}

pub(crate) struct Graphics {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub adapter: wgpu::AdapterInfo,
    pub asset: Asset,
    size: [u32; 2],
    key: PipelineKey,
    depth: wgpu::Texture,
    ground_frame: wgpu::Buffer,
    ground_group: wgpu::BindGroup,
    ground: wgpu::RenderPipeline,
    readback: Readback,
    forest: Option<Forest>,
    reference: Reference,
    source: PathBuf,
    pub overlay: Option<Overlay>,
    setup_ms: f64,
    last_settings: Option<Settings>,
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

fn texture(
    device: &wgpu::Device,
    size: [u32; 2],
    format: TextureFormat,
    usage: TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Colibri demo target"),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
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
        size,
        COLOR,
        TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
    )
}

fn depth(device: &wgpu::Device, size: [u32; 2]) -> wgpu::Texture {
    texture(
        device,
        size,
        DEPTH,
        TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
    )
}

fn color_attachment(
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPassColorAttachment<'_> {
    wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations {
            load,
            store: wgpu::StoreOp::Store,
        },
    }
}

impl Graphics {
    pub async fn new(
        adapter: wgpu::Adapter,
        color: TextureFormat,
        size: [u32; 2],
        tree: &Path,
        source: PathBuf,
        overlay: bool,
    ) -> Result<Self> {
        let info = adapter.get_info();
        let wanted = wgpu::Features::TIMESTAMP_QUERY
            | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS
            | wgpu::Features::SHADER_INT64
            | wgpu::Features::SHADER_INT64_ATOMIC_ALL_OPS;
        let mut limits = wgpu::Limits::default().using_resolution(adapter.limits());
        limits.max_storage_buffers_per_shader_stage = adapter
            .limits()
            .max_storage_buffers_per_shader_stage
            .min(12);
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Colibri source comparison"),
                required_features: adapter.features().intersection(wanted),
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
        let reference = Reference::read(&source, asset.material)?;
        let ground_frame = buffer(
            &device,
            "Ground frame",
            size_of::<GroundFrame>() as u64,
            BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Demo ground"),
            source: wgpu::ShaderSource::Wgsl(
                format!(
                    "{}\n{}\n{}",
                    include_str!("ground_frame.wgsl"),
                    include_str!("flat_ground.wgsl"),
                    include_str!("ground.wgsl")
                )
                .into(),
            ),
        });
        let ground = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Shared ground and sky"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_ground"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_ground"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let ground_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Shared ground camera"),
            layout: &ground.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: ground_frame.as_entire_binding(),
            }],
        });
        let overlay = overlay.then(|| Overlay::new(&device, color)).transpose()?;
        let readback = Readback::new(&device, &queue);
        let depth = depth(&device, size);
        Ok(Self {
            device,
            queue,
            adapter: info,
            asset,
            size,
            key,
            depth,
            ground_frame,
            ground_group,
            ground,
            readback,
            forest: None,
            reference,
            source,
            overlay,
            setup_ms: 0.0,
            last_settings: None,
        })
    }

    pub fn resize(&mut self, size: [u32; 2]) {
        self.size = size;
        self.depth = depth(&self.device, size);
    }

    pub fn source_bytes(&self) -> Option<(u64, u64)> {
        self.forest
            .as_ref()
            .map(|f| (f.descriptor_bytes, f.source_bytes))
    }

    pub fn mode_bytes(&self) -> Option<u64> {
        let report = self.device.generate_allocator_report()?;
        let bytes: u64 = report
            .allocations
            .iter()
            .filter(|a| a.name.starts_with("Igor"))
            .map(|a| a.size)
            .sum();
        (bytes != 0).then_some(
            bytes + u64::from(self.size[0]) * u64::from(self.size[1]) * 4 + self.readback.bytes(),
        )
    }

    pub fn latest(&mut self) -> Option<Sample> {
        let _ = self.device.poll(wgpu::PollType::Poll);
        self.readback.latest()
    }

    pub fn render(
        &mut self,
        output: &wgpu::Texture,
        camera: Camera,
        settings: Settings,
    ) -> Result<()> {
        let old = self.last_settings;
        for (env, current, previous) in [
            ("IGOR_FOREST_LOD", settings.lod, old.map(|s| s.lod)),
            ("IGOR_SHADOWS", settings.shadows, old.map(|s| s.shadows)),
        ] {
            if previous != Some(current) {
                std::env::set_var(env, if current { "1" } else { "0" });
            }
        }
        if old.is_none_or(|old| old.budget != settings.budget) {
            std::env::set_var("IGOR_POINT_BUDGET", settings.point_budget().to_string());
        }
        let source_changed = old.is_none_or(|old| old.mode != settings.mode);
        if source_changed || old.is_none_or(|old| old.count != settings.count) {
            let start = Instant::now();
            if source_changed {
                self.forest = Some(Forest::new(
                    &self.device,
                    &self.queue,
                    &self.source,
                    &self.asset,
                    &self.reference,
                    settings.mode,
                )?);
            }
            let placements = scene::placements(settings.count, self.reference.bounds[0].y);
            self.forest
                .as_mut()
                .unwrap()
                .update_placements(&placements)?;
            self.setup_ms = start.elapsed().as_secs_f64() * 1000.0;
        }
        self.last_settings = Some(settings);
        let started = Instant::now();
        let vp = camera.matrix(self.size[0], self.size[1]);
        self.queue.write_buffer(
            &self.ground_frame,
            0,
            bytemuck::bytes_of(&GroundFrame {
                view_proj: vp.to_cols_array_2d(),
                inverse_view_proj: vp.inverse().to_cols_array_2d(),
                eye: camera.eye.extend(1.0).to_array(),
            }),
        );
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Shared PROC4 frame"),
            });
        self.readback.timestamp(&mut encoder, 0);
        let forest = self.forest.as_mut().unwrap();
        forest.prepare(
            &self.device,
            &self.queue,
            &mut encoder,
            self.key,
            camera,
            self.size,
        )?;
        self.readback.timestamp(&mut encoder, 1);
        let work = forest.renderer.work();
        let sample = Sample {
            mode: settings.mode,
            native: forest.renderer.native_cylinders(),
            count: settings.count,
            cpu_ms: started.elapsed().as_secs_f64() * 1000.0,
            setup_ms: self.setup_ms,
            gpu: None,
            visible_trees: forest.renderer.submitted_models()[0],
            points: work.selected,
            budget: work.sample_budget,
            radius: work.radius,
            smooth: work.smooth,
            blocks: work.kept,
        };
        let output = output.create_view(&Default::default());
        let depth = self.depth.create_view(&Default::default());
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
                label: Some("Shared test ground"),
                color_attachments: &[Some(color_attachment(
                    &output,
                    wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                ))],
                depth_stencil_attachment: depth_target(wgpu::LoadOp::Clear(0.0)),
                ..Default::default()
            });
            pass.set_pipeline(&self.ground);
            pass.set_bind_group(0, &self.ground_group, &[]);
            pass.draw(0..3, 0..1);
        }
        let load = [Some(color_attachment(&output, wgpu::LoadOp::Load))];
        if settings.shadows
            && forest.renderer.prepare_shadow_receiver(
                &self.device,
                &self.queue,
                self.key,
                &self.depth,
                [0.0; 2],
                [0.0, 1.0],
            )
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Shared PROC4 sun receiver"),
                color_attachments: &load,
                ..Default::default()
            });
            forest.renderer.draw_shadow_receiver(&mut pass, self.key);
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Shared PROC4 pixel composite"),
                color_attachments: &load,
                depth_stencil_attachment: depth_target(wgpu::LoadOp::Load),
                ..Default::default()
            });
            forest.renderer.draw(&mut pass, self.key);
        }
        self.readback.timestamp(&mut encoder, 2);
        if let Some(overlay) = &self.overlay {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Live point statistics"),
                color_attachments: &load,
                ..Default::default()
            });
            overlay.draw(&mut pass);
        }
        let slot = self.readback.encode(&mut encoder, &forest.renderer);
        self.queue.submit([encoder.finish()]);
        if let Some(i) = slot {
            self.readback.map(i, sample);
        }
        Ok(())
    }
}
