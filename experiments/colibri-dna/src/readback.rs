use crate::compute::Counts;
use crate::scene::{Mode, ScheduleOutput};
use std::sync::mpsc::{self, Receiver};

const TIMES: u32 = 5;
const TICKS_BYTES: u64 = TIMES as u64 * 8;
const ARGS_BYTES: u64 = std::mem::size_of::<ScheduleOutput>() as u64;
const COUNT: usize = 4;

#[derive(Clone, Copy, Default)]
pub(crate) struct GpuTimes {
    pub schedule: f64,
    pub shadow: f64,
    pub raster: f64,
    pub resolve: f64,
}

#[derive(Clone, Copy)]
pub(crate) struct Sample {
    pub mode: Mode,
    pub count: usize,
    pub cpu_ms: f64,
    pub setup_ms: f64,
    pub gpu: Option<GpuTimes>,
    pub frustum_trees: usize,
    pub scheduled_trees: usize,
    pub segments: Option<u64>,
    pub joint_jobs: u32,
    pub points: u64,
    pub budget: u64,
}

pub(crate) fn buffer(
    device: &wgpu::Device,
    label: &'static str,
    size: u64,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage,
        mapped_at_creation: false,
    })
}

struct Slot {
    gpu: wgpu::Buffer,
    result: Option<(Sample, Receiver<Result<(), wgpu::BufferAsyncError>>)>,
}

pub(crate) struct Readback {
    queries: Option<(wgpu::QuerySet, wgpu::Buffer)>,
    slots: [Slot; COUNT],
    timestamp_period: f64,
    next: usize,
}

impl Readback {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let queries = device
            .features()
            .contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS)
            .then(|| {
                let query = device.create_query_set(&wgpu::QuerySetDescriptor {
                    label: Some("Colibri stage boundaries"),
                    ty: wgpu::QueryType::Timestamp,
                    count: TIMES,
                });
                let store = buffer(
                    device,
                    "Timestamp resolve",
                    TICKS_BYTES,
                    wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                );
                (query, store)
            });
        Self {
            queries,
            timestamp_period: f64::from(queue.get_timestamp_period()),
            next: 0,
            slots: std::array::from_fn(|_| Slot {
                gpu: buffer(
                    device,
                    "Asynchronous stats",
                    TICKS_BYTES + ARGS_BYTES,
                    wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                ),
                result: None,
            }),
        }
    }

    pub fn timestamp(&self, encoder: &mut wgpu::CommandEncoder, i: u32) {
        if let Some((queries, _)) = &self.queries {
            encoder.write_timestamp(queries, i);
        }
    }

    pub fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        args: Option<(&wgpu::Buffer, u64)>,
    ) -> Option<usize> {
        let i = self.next;
        if self.slots[i].result.is_some() {
            return None;
        }
        let output = &self.slots[i].gpu;
        if let Some((queries, storage)) = &self.queries {
            encoder.resolve_query_set(queries, 0..TIMES, storage, 0);
            encoder.copy_buffer_to_buffer(storage, 0, output, 0, TICKS_BYTES);
        }
        if let Some((args, bytes)) = args {
            encoder.copy_buffer_to_buffer(args, 0, output, TICKS_BYTES, bytes);
        }
        self.next = (self.next + 1) % COUNT;
        Some(i)
    }

    pub fn map(&mut self, i: usize, sample: Sample) {
        let slot = &mut self.slots[i];
        let (tx, rx) = mpsc::channel();
        slot.gpu
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
        slot.result = Some((sample, rx));
    }

    pub fn latest(&mut self) -> Option<Sample> {
        let mut latest = None;
        for offset in 0..COUNT {
            let slot = &mut self.slots[(self.next + offset) % COUNT];
            let Some((sample, result)) = &mut slot.result else {
                continue;
            };
            let Ok(result) = result.try_recv() else {
                continue;
            };
            if let Some(data) = result
                .ok()
                .and_then(|_| slot.gpu.slice(..).get_mapped_range().ok())
            {
                if self.queries.is_some() {
                    let t = |index: usize| {
                        u64::from_ne_bytes(data[index * 8..index * 8 + 8].try_into().unwrap())
                    };
                    let ms = |first, last| {
                        t(last).saturating_sub(t(first)) as f64 * self.timestamp_period * 1e-6
                    };
                    sample.gpu = Some(GpuTimes {
                        schedule: ms(0, 1),
                        shadow: ms(1, 2),
                        raster: ms(2, 3),
                        resolve: ms(3, 4),
                    });
                }
                if sample.mode == Mode::DnaHardware {
                    let output: &ScheduleOutput =
                        bytemuck::from_bytes(&data[TICKS_BYTES as usize..]);
                    let jobs: u64 = output.draws.iter().map(|d| u64::from(d.instances)).sum();
                    sample.joint_jobs = output.joint_jobs;
                    sample.segments = Some(jobs.saturating_sub(u64::from(output.joint_jobs)));
                    sample.points = output
                        .draws
                        .iter()
                        .map(|d| u64::from(d.instances) * u64::from(d.vertices / 6))
                        .sum();
                } else if sample.mode == Mode::DnaCompute {
                    let start = TICKS_BYTES as usize;
                    let counts: &Counts =
                        bytemuck::from_bytes(&data[start..start + size_of::<Counts>()]);
                    sample.segments = Some(counts.segments.into());
                    sample.joint_jobs = counts.joints;
                    sample.points = counts.points.into();
                }
                latest = Some(*sample);
                drop(data);
            }
            slot.gpu.unmap();
            slot.result = None;
        }
        latest
    }

    pub fn bytes(&self) -> u64 {
        COUNT as u64 * (TICKS_BYTES + ARGS_BYTES) + u64::from(self.queries.is_some()) * TICKS_BYTES
    }
}
