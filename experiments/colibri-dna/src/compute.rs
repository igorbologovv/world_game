use crate::graphics::{buffers, layout, pipeline_layout, shader, storage, uniform};
use crate::readback::buffer;
use crate::{failure, Result};
use bytemuck::{Pod, Zeroable};
use wgpu::{BufferUsages, ShaderStages};

const JOB_BYTES: u64 = 16;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Counts {
    pub segments: u32,
    pub joints: u32,
    pub points: u32,
    pub extra: u32,
}

pub(crate) fn supported(device: &wgpu::Device) -> bool {
    device
        .features()
        .contains(wgpu::Features::SHADER_INT64 | wgpu::Features::SHADER_INT64_ATOMIC_ALL_OPS)
}

pub(crate) fn color_format(format: wgpu::TextureFormat) -> Option<u32> {
    use wgpu::TextureFormat::*;
    match format {
        Rgba8Unorm => Some(0),
        Rgba8UnormSrgb => Some(1),
        Bgra8Unorm => Some(2),
        Bgra8UnormSrgb => Some(3),
        _ => None,
    }
}

pub(crate) fn row_words(width: u32) -> u32 {
    let alignment = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT / 4;
    width.div_ceil(alignment) * alignment
}

pub(crate) fn site_bits(jobs: u32) -> u32 {
    // Give small scenes more owner bits for close-up samples. Retain at
    // least one bit for the job field so the shader never shifts by 32.
    jobs.saturating_sub(1).leading_zeros().min(31)
}

struct Targets {
    size: [u32; 2],
    shadow_dimension: u32,
    job_capacity: u32,
    work: wgpu::Buffer,
    winners: wgpu::Buffer,
    color: wgpu::Buffer,
    shadow: wgpu::Buffer,
    group: wgpu::BindGroup,
}

pub(crate) struct ComputeBackend {
    layout: wgpu::BindGroupLayout,
    prepare: wgpu::ComputePipeline,
    raster: [wgpu::ComputePipeline; 2],
    shadows: [wgpu::ComputePipeline; 2],
    resolve: wgpu::ComputePipeline,
    pub counts: wgpu::Buffer,
    targets: Option<Targets>,
}

impl ComputeBackend {
    pub fn new(device: &wgpu::Device, bark: &wgpu::BindGroupLayout) -> Self {
        let c = ShaderStages::COMPUTE;
        let mut entries = vec![uniform(0, c), storage(1, c, true), storage(2, c, true)];
        entries.extend((3..=7).map(|i| storage(i, c, false)));
        let layout = layout(device, "DNA-C storage and indirect work", &entries);
        let work_layout = pipeline_layout(device, &[&layout]);
        let resolve_layout = pipeline_layout(device, &[&layout, bark]);
        let module = shader(
            device,
            "DNA-C triangle-free renderer",
            &[
                include_str!("common.wgsl"),
                include_str!("visibility.wgsl"),
                include_str!("surface.wgsl"),
                include_str!("bark.wgsl"),
                include_str!("flat_ground.wgsl"),
                include_str!("dna_compute.wgsl"),
            ],
        );
        let make = |entry, layout: &wgpu::PipelineLayout| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        Self {
            prepare: make("prepare_segments", &work_layout),
            raster: [
                make("raster_near", &work_layout),
                make("raster_far", &work_layout),
            ],
            shadows: [
                make("shadow_near", &work_layout),
                make("shadow_far", &work_layout),
            ],
            resolve: make("resolve_color", &resolve_layout),
            counts: buffer(
                device,
                "DNA-C GPU counters",
                size_of::<Counts>() as u64,
                BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
            ),
            layout,
            targets: None,
        }
    }

    pub fn ensure(
        &mut self,
        device: &wgpu::Device,
        inputs: [&wgpu::Buffer; 3],
        size: [u32; 2],
        jobs: u32,
        shadow_dimension: u32,
    ) -> Result<()> {
        if self.targets.as_ref().is_some_and(|t| {
            t.size == size && t.shadow_dimension == shadow_dimension && t.job_capacity >= jobs
        }) {
            return Ok(());
        }
        let job_capacity = self
            .targets
            .as_ref()
            .map_or(1, |t| t.job_capacity)
            .max(jobs.max(1).next_power_of_two());
        let [w, h] = size.map(u64::from);
        let shadow_dim = u64::from(shadow_dimension);
        let allocations = [
            (u64::from(job_capacity) * JOB_BYTES, "DNA-C segment work"),
            (w * h * 8, "DNA-C fused depth and owner"),
            (u64::from(row_words(size[0])) * h * 4, "DNA-C color output"),
            ((shadow_dim * shadow_dim * 4).max(4), "DNA-C sun depth"),
        ];
        let limit = u64::from(device.limits().max_storage_buffer_binding_size);
        if allocations.iter().any(|(bytes, _)| *bytes > limit) {
            return Err(failure(
                "DNA compute buffers exceed the adapter limit at this resolution",
            ));
        }
        let [work, winners, color, shadow] = allocations.map(|(bytes, name)| {
            buffer(
                device,
                name,
                bytes,
                BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
            )
        });
        let [frame, cylinders, places] = inputs;
        let group = buffers(
            device,
            "DNA-C compute frame",
            &self.layout,
            &[
                frame,
                cylinders,
                places,
                &work,
                &self.counts,
                &winners,
                &color,
                &shadow,
            ],
        );
        self.targets = Some(Targets {
            size,
            shadow_dimension,
            job_capacity,
            work,
            winners,
            color,
            shadow,
            group,
        });
        Ok(())
    }

    pub fn bytes(&self) -> u64 {
        self.counts.size()
            + self.targets.as_ref().map_or(0, |t| {
                t.work.size() + t.winners.size() + t.color.size() + t.shadow.size()
            })
    }

    pub fn schedule(&self, encoder: &mut wgpu::CommandEncoder, jobs: u32) {
        let target = self.targets.as_ref().unwrap();
        encoder.clear_buffer(&self.counts, 0, None);
        encoder.clear_buffer(&target.winners, 0, None);
        if jobs != 0 {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("DNA-C visibility and adaptive sample counts"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.prepare);
            pass.set_bind_group(0, &target.group, &[]);
            pass.dispatch_workgroups(jobs.div_ceil(64), 1, 1);
        }
    }

    pub fn raster(&self, encoder: &mut wgpu::CommandEncoder, near: u32, far: u32, shadow: bool) {
        let target = self.targets.as_ref().unwrap();
        if shadow {
            encoder.clear_buffer(&target.shadow, 0, None);
        }
        if near + far == 0 {
            return;
        }
        let label = if shadow {
            "DNA-C sun splats"
        } else {
            "DNA-C procedural samples and fused pixel winners"
        };
        let pipes = if shadow { &self.shadows } else { &self.raster };
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some(label),
            timestamp_writes: None,
        });
        pass.set_bind_group(0, &target.group, &[]);
        for (pipeline, groups) in pipes.iter().zip([near, far.div_ceil(8)]) {
            if groups != 0 {
                let x = groups.min(256);
                pass.set_pipeline(pipeline);
                pass.dispatch_workgroups(x, groups.div_ceil(x), 1);
            }
        }
    }

    pub fn resolve(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        bark: &wgpu::BindGroup,
        output: &wgpu::Texture,
    ) {
        let target = self.targets.as_ref().unwrap();
        let [w, h] = target.size;
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("DNA-C recompute winning samples and shade color"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.resolve);
            pass.set_bind_group(0, &target.group, &[]);
            pass.set_bind_group(1, bark, &[]);
            pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
        }
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: &target.color,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row_words(w) * 4),
                    rows_per_image: Some(h),
                },
            },
            output.as_image_copy(),
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::MAX_COMPUTE_JOBS;

    #[test]
    fn packed_owner_round_trips_at_both_ends_of_the_scene_range() {
        assert!(
            site_bits(1327) >= 20,
            "close trunks need more than a 12-bit grid"
        );
        for jobs in [1, 2, 1327, 320_000, MAX_COMPUTE_JOBS as u32] {
            let bits = site_bits(jobs);
            let last_point = (1u32 << bits) - 1;
            let last_job = jobs - 1;
            let owner = (last_job << bits) | last_point;
            assert_eq!(owner >> bits, last_job);
            assert_eq!(owner & last_point, last_point);
        }
    }

    #[test]
    fn color_copy_rows_cover_non_aligned_window_widths() {
        for width in [65, 1280, 1360] {
            let row = row_words(width);
            assert!(row >= width);
            assert_eq!((row * 4) % wgpu::COPY_BYTES_PER_ROW_ALIGNMENT, 0);
        }
    }
}
