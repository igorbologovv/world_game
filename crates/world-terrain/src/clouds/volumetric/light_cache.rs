//! Light-aligned cumulative optical depths for the complete parametric field.

use bevy::{
    prelude::*,
    render::{
        diagnostic::RecordDiagnostics,
        render_resource::{binding_types::*, *},
        renderer::{RenderContext, RenderDevice, RenderQueue},
        texture::GpuImage,
    },
};

use super::parametric;

const FORMAT: TextureFormat = TextureFormat::Rgba16Float;

#[derive(Clone, Copy, ShaderType)]
struct LightFrame {
    origin: Vec4,
    axis_x: Vec4,
    axis_y: Vec4,
    axis_z: Vec4,
}

impl LightFrame {
    fn new(size: Vec3, direction: Vec3, n: u32) -> Self {
        let z = direction.normalize();
        let helper = if z.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
        let x = helper.cross(z).normalize();
        let y = z.cross(x);
        // The support is contained in the tangent box [0,size]. Project its
        // eight corners, then add a full empty lattice interval on each face.
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        for i in 0..8 {
            let p = Vec3::new(
                if i & 1 != 0 { size.x } else { 0.0 },
                if i & 2 != 0 { size.y } else { 0.0 },
                if i & 4 != 0 { size.z } else { 0.0 },
            );
            let q = Vec3::new(p.dot(x), p.dot(y), p.dot(z));
            lo = lo.min(q);
            hi = hi.max(q);
        }
        let pad = (hi - lo) / (n - 3) as f32;
        lo -= pad;
        hi += pad;
        let extent = hi - lo;
        Self {
            origin: (x * lo.x + y * lo.y + z * lo.z).extend(0.0),
            axis_x: (x * extent.x).extend(0.0),
            axis_y: (y * extent.y).extend(0.0),
            axis_z: (z * extent.z).extend(0.0),
        }
    }
}

#[derive(Clone, Copy, ShaderType)]
struct Params {
    frames: [LightFrame; 3],
    box_size: Vec4,
    config: UVec4,
}

pub(super) fn enabled() -> bool {
    std::env::var("IGOR_CLOUD_LIGHT_CACHE").as_deref() == Ok("1")
        && std::env::var("IGOR_CLOUD_PARAM_ANALYTIC")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(0) == 0
}

pub(super) struct Pipelines {
    layout: BindGroupLayoutDescriptor,
    id: CachedComputePipelineId,
    n: u32,
    refresh_cos: f32,
}

impl Pipelines {
    pub(super) fn new(assets: &AssetServer, cache: &PipelineCache) -> Self {
        let n = std::env::var("IGOR_CLOUD_LIGHT_CACHE_SIDE")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(64)
            .clamp(32, 128);
        let angle = std::env::var("IGOR_CLOUD_LIGHT_CACHE_ANGLE")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(1.0)
            .clamp(0.25, 10.0);
        let stage = ShaderStages::COMPUTE;
        let mut entries = BindGroupLayoutEntries::with_indices(
            stage,
            (
                (0, texture_3d(TextureSampleType::Float { filterable: true })),
                (1, sampler(SamplerBindingType::Filtering)),
                (6, storage_buffer_read_only::<parametric::Layout>(false)),
                (8, uniform_buffer::<Params>(false)),
            ),
        ).to_vec();
        entries.push(BindGroupLayoutEntry {
            binding: 7,
            visibility: stage,
            ty: BindingType::StorageTexture {
                access: StorageTextureAccess::WriteOnly,
                format: FORMAT,
                view_dimension: TextureViewDimension::D3,
            },
            count: None,
        });
        entries.sort_by_key(|e| e.binding);
        let layout = BindGroupLayoutDescriptor::new("parametric light prefix build", &entries);
        let id = cache.queue_compute_pipeline(ComputePipelineDescriptor {
            label: Some("parametric light prefix build".into()),
            layout: vec![layout.clone()],
            shader: assets.load("shaders/cloud_light_cache_build.wesl"),
            shader_defs: vec!["CLOUD_LIGHT_CACHE_BUILD".into()],
            entry_point: Some("build_light_cache".into()),
            ..default()
        });
        info!("Colibri light prefix cache: 3 x {n}^3 nodes, {:.2} MiB, refresh {angle} degrees",
            3.0 * (n as f64).powi(3) * 8.0 / 1048576.0);
        Self { layout, id, n, refresh_cos: angle.to_radians().cos() }
    }

    pub(super) fn append_render_bindings(entries: &mut Vec<BindGroupLayoutEntry>, stage: ShaderStages) {
        entries.extend([
            texture_3d(TextureSampleType::Float { filterable: true }).build(7, stage),
            uniform_buffer::<Params>(false).build(8, stage),
        ]);
    }
}

pub(super) struct Cache {
    texture: TextureView,
    params: UniformBuffer<Params>,
    last: Option<(Vec3, Vec3)>,
}

impl Cache {
    pub(super) fn new(device: &RenderDevice, pipelines: &Pipelines) -> Self {
        let n = pipelines.n;
        let texture = device.create_texture(&TextureDescriptor {
            label: Some("parametric light prefix volumes"),
            size: Extent3d { width: n, height: n, depth_or_array_layers: n * 3 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D3,
            format: FORMAT,
            usage: TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        }).create_view(&TextureViewDescriptor::default());
        let params = UniformBuffer::from(Params {
            frames: [LightFrame::new(Vec3::ONE, Vec3::Z, n); 3],
            box_size: Vec4::ONE,
            config: UVec4::new(n, 0, 0, 0),
        });
        Self { texture, params, last: None }
    }

    pub(super) fn update(
        &mut self,
        size: Vec3,
        sun: Vec3,
        shape: &GpuImage,
        morphology: BindingResource<'_>,
        ctx: &mut RenderContext,
        device: &RenderDevice,
        queue: &RenderQueue,
        cache: &PipelineCache,
        pipelines: &Pipelines,
    ) -> bool {
        let sun = sun.normalize_or_zero();
        if self.last.is_some_and(|(old_size, old_sun)| {
            old_size == size && old_sun.dot(sun) >= pipelines.refresh_cos
        }) {
            return true;
        }
        let Some(program) = cache.get_compute_pipeline(pipelines.id) else {
            return self.last.is_some();
        };
        let up = Vec3::Z;
        // The upward and broadened transport directions use tangent-box up,
        // rather than the slightly varying spherical up at each sample.
        let diffuse = (sun + 0.75 * up).normalize();
        let n = pipelines.n;
        self.params = UniformBuffer::from(Params {
            frames: [sun, up, diffuse].map(|d| LightFrame::new(size, d, n)),
            box_size: size.extend(0.0),
            config: UVec4::new(n, 0, 0, 0),
        });
        self.params.write_buffer(device, queue);
        let entries = BindGroupEntries::with_indices((
            (0, &shape.texture_view),
            (1, &shape.sampler),
            (6, morphology),
            (7, &self.texture),
            (8, self.params.binding().unwrap()),
        ));
        let group = device.create_bind_group(
            "parametric light prefix build",
            &cache.get_bind_group_layout(&pipelines.layout),
            &entries,
        );
        let diagnostics = ctx.diagnostic_recorder();
        let encoder = ctx.command_encoder();
        let diagnostics = diagnostics.as_deref();
        let span = diagnostics.time_span(encoder, "cloud_light_prefix_build");
        {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                label: Some("cloud light prefix build"),
                ..default()
            });
            pass.set_pipeline(program);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(n.div_ceil(8), n.div_ceil(8), 3);
        }
        span.end(encoder);
        self.last = Some((size, sun));
        true
    }

    pub(super) fn append_render_entries<'a>(&'a self, entries: &mut Vec<BindGroupEntry<'a>>) {
        entries.extend([
            BindGroupEntry { binding: 7, resource: BindingResource::TextureView(&self.texture) },
            BindGroupEntry { binding: 8, resource: self.params.binding().unwrap() },
        ]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oriented_prefix_box_contains_all_cloud_corners() {
        let size = Vec3::new(3400.0, 2800.0, 1900.0);
        for d in [Vec3::Z, -Vec3::Z, Vec3::X, Vec3::new(0.2, -0.5, 0.8)] {
            let frame = LightFrame::new(size, d, 64);
            let axes = [frame.axis_x.truncate(), frame.axis_y.truncate(), frame.axis_z.truncate()];
            assert!(axes[2].normalize().dot(d.normalize()) > 0.99999);
            for i in 0..8 {
                let p = Vec3::new(
                    if i & 1 != 0 { size.x } else { 0.0 },
                    if i & 2 != 0 { size.y } else { 0.0 },
                    if i & 4 != 0 { size.z } else { 0.0 },
                ) - frame.origin.truncate();
                for a in axes {
                    let t = p.dot(a) / a.length_squared();
                    assert!(t > 0.0 && t < 1.0);
                }
            }
        }
    }
}
