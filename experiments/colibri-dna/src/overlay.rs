use crate::{failure, Result};
use ab_glyph::{point, Font, FontArc, ScaleFont};
use std::path::PathBuf;
use wgpu::util::DeviceExt;

const WIDTH: u32 = 490;
const HEIGHT: u32 = 214;

pub(crate) struct Overlay {
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
    image: wgpu::Texture,
    screen: wgpu::Buffer,
    pixels: Vec<u8>,
    font: FontArc,
}

impl Overlay {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Result<Self> {
        let local = std::env::var_os("COLIBRI_FONT").map(PathBuf::from);
        let candidates = [
            PathBuf::from("/usr/share/fonts/TTF/DejaVuSansMono.ttf"),
            PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"),
            PathBuf::from("/usr/share/fonts/liberation/LiberationMono-Regular.ttf"),
        ];
        let bytes = local
            .into_iter()
            .chain(candidates)
            .find_map(|p| std::fs::read(p).ok())
            .ok_or_else(|| failure("install DejaVu Sans Mono or set COLIBRI_FONT to a TTF file"))?;
        let font = FontArc::try_from_vec(bytes)?;
        let image = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Live statistics text"),
            size: wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let screen = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Overlay viewport"),
            contents: bytemuck::bytes_of(&[1.0f32; 4]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Blended statistics panel"),
            source: wgpu::ShaderSource::Wgsl(include_str!("overlay.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Live overlay"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Overlay inputs"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: screen.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        &image.create_view(&Default::default()),
                    ),
                },
            ],
        });
        Ok(Self {
            pipeline,
            group,
            image,
            screen,
            pixels: vec![0; (WIDTH * HEIGHT * 4) as usize],
            font,
        })
    }

    pub fn update(&mut self, queue: &wgpu::Queue, size: [u32; 2], lines: &[String]) {
        queue.write_buffer(
            &self.screen,
            0,
            bytemuck::bytes_of(&[size[0] as f32, size[1] as f32, WIDTH as f32, HEIGHT as f32]),
        );
        for (i, pixel) in self.pixels.chunks_exact_mut(4).enumerate() {
            let y = i as u32 / WIDTH;
            let bgcolor = if y < 28 {
                [22, 43, 42, 244]
            } else {
                [13, 23, 24, 232]
            };
            pixel.copy_from_slice(&bgcolor);
        }
        let font = self.font.as_scaled(15.0);
        for (i, line) in lines.iter().enumerate() {
            let y = if i == 0 { 20.0 } else { 23.0 + i as f32 * 17.0 };
            let mut x = 12.0;
            let color: [u8; 3] = match i {
                0 => [176, 236, 218],
                1..=6 => [240, 244, 241],
                _ => [171, 199, 193],
            };
            for ch in line.chars() {
                let id = font.glyph_id(ch);
                let mut glyph = id.with_scale(font.scale());
                glyph.position = point(x, y);
                if let Some(outline) = self.font.outline_glyph(glyph) {
                    let bounds = outline.px_bounds();
                    outline.draw(|gx, gy, coverage| {
                        let px = gx as i32 + bounds.min.x as i32;
                        let py = gy as i32 + bounds.min.y as i32;
                        if px >= 0 && py >= 0 && px < WIDTH as i32 && py < HEIGHT as i32 {
                            let index = 4 * (px as usize + py as usize * WIDTH as usize);
                            for (c, &ink) in color.iter().enumerate() {
                                let bg = f32::from(self.pixels[index + c]);
                                self.pixels[index + c] =
                                    (bg + (f32::from(ink) - bg) * coverage) as u8;
                            }
                        }
                    });
                }
                x += font.h_advance(id);
            }
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.image,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &self.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(WIDTH * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
        );
    }

    pub fn image_view(&self) -> wgpu::TextureView {
        self.image.create_view(&Default::default())
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.draw(0..6, 0..1);
    }
}
