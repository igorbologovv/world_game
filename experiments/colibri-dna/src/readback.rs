use crate::scene::Mode;
use std::sync::mpsc::{self, Receiver};

const TIMES: u32 = 3;
const TICKS_BYTES: u64 = TIMES as u64 * 8;
const SLOT_BYTES: u64 = TICKS_BYTES + 8;
const COUNT: usize = 4;

#[derive(Clone, Copy, Default)]
pub(crate) struct GpuTimes {
    pub compute: f64,
    pub composite: f64,
}

#[derive(Clone, Copy)]
pub(crate) struct Sample {
    pub mode: Mode,
    pub native: bool,
    pub count: usize,
    pub cpu_ms: f64,
    pub setup_ms: f64,
    pub gpu: Option<GpuTimes>,
    pub visible_trees: usize,
    pub points: u64,
    pub budget: u64,
    pub radius: u32,
    pub smooth: bool,
    pub blocks: u64,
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
                    SLOT_BYTES,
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

    pub fn encode(&mut self, encoder: &mut wgpu::CommandEncoder, renderer: &igor_renderer::PointRenderer) -> Option<usize> {
        let i = self.next;
        if self.slots[i].result.is_some() {
            return None;
        }
        let output = &self.slots[i].gpu;
        if let Some((queries, storage)) = &self.queries {
            encoder.resolve_query_set(queries, 0..TIMES, storage, 0);
            encoder.copy_buffer_to_buffer(storage, 0, output, 0, TICKS_BYTES);
        }
        if renderer.native_cylinders() {
            renderer.copy_camera_counters(encoder, output, TICKS_BYTES);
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
                        compute: ms(0, 1),
                        composite: ms(1, 2),
                    });
                }
                if sample.native {
                    let at = TICKS_BYTES as usize;
                    sample.blocks = u32::from_ne_bytes(data[at..at+4].try_into().unwrap()) as u64;
                    sample.points = u32::from_ne_bytes(data[at+4..at+8].try_into().unwrap()) as u64;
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
        COUNT as u64 * SLOT_BYTES + u64::from(self.queries.is_some()) * TICKS_BYTES
    }
}
