use crate::graphics::{self, Graphics, COLOR};
use crate::readback::{buffer, Sample};
use crate::scene::{Camera, Mode, COUNTS};
use crate::{failure, Options, Result};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::time::Instant;

fn median(values: impl Iterator<Item = f64>) -> f64 {
    let mut values: Vec<_> = values.collect();
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

fn percentile(values: impl Iterator<Item = f64>, p: f64) -> f64 {
    let mut values: Vec<_> = values.collect();
    values.sort_by(f64::total_cmp);
    let at = (p * (values.len() - 1) as f64).ceil() as usize;
    values[at]
}

fn capture(graphics: &Graphics, target: &wgpu::Texture, size: [u32; 2], path: &Path) -> Result<()> {
    let [width, height] = size;
    let row = (width * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
        * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let staging = buffer(
        &graphics.device,
        "PNG capture",
        u64::from(row) * u64::from(height),
        wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
    );
    let mut encoder = graphics.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    graphics.queue.submit([encoder.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    staging
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
    graphics.device.poll(wgpu::PollType::wait_indefinitely())?;
    rx.recv()??;
    let bytes = staging.slice(..).get_mapped_range()?;
    let data: Vec<_> = bytes
        .chunks_exact(row as usize)
        .flat_map(|line| line[..(width * 4) as usize].iter().copied())
        .collect();
    image::save_buffer(path, &data, width, height, image::ColorType::Rgba8)?;
    Ok(())
}

pub(crate) fn run(options: Options) -> Result<()> {
    if std::env::var("IGOR_DNA_NATIVE").as_deref()==Ok("1") {
        return Err(failure("native DNA uses adaptive counts; use interactive mode, or unset IGOR_DNA_NATIVE for matched-count benchmarks"));
    }
    let descriptor = wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    };
    let instance = wgpu::Instance::new(descriptor);
    let adapter = futures_lite::future::block_on(graphics::adapter(&instance, None))?;
    let size = options.size;
    let mut graphics = futures_lite::future::block_on(Graphics::new(
        adapter,
        COLOR,
        size,
        &options.tree,
        options.source,
        false,
    ))?;
    let target = graphics::offscreen(&graphics.device, size);
    let modes = options
        .mode
        .map_or_else(|| Mode::ALL.to_vec(), |mode| vec![mode]);
    let counts = options
        .count
        .map(|n| vec![n])
        .unwrap_or_else(|| COUNTS.to_vec());
    eprintln!(
        "{} / {} / {}x{} / {} warmup + {} measured frames",
        graphics.adapter.name,
        graphics.adapter.driver_info,
        size[0],
        size[1],
        options.warmup,
        options.frames
    );
    eprintln!(
        "DNA {} segments, source files {} B",
        graphics.asset.segment_count(),
        graphics.asset.file_bytes
    );
    if let Some(path) = &options.capture {
        std::fs::create_dir_all(path)?;
    }
    let output: Box<dyn Write> = match options.csv {
        Some(path) => Box::new(std::fs::File::create(path)?),
        None => Box::new(std::io::stdout()),
    };
    let mut csv = BufWriter::new(output);
    writeln!(csv,"mode,trees,visible_trees,blocks,selected_samples,budget,radius,smooth,setup_ms,cpu_p50_ms,gpu_compute_ms,gpu_composite_ms,gpu_total_ms,wall_p50_ms,wall_p95_ms,descriptor_bytes,cpu_source_bytes,gpu_mode_bytes")?;
    let mut matched = std::collections::BTreeMap::new();
    for mode in modes {
        for &count in &counts {
            let mut settings = options.settings;
            settings.count = count;
            settings.mode = mode;
            let camera = if options.detail {
                Camera::detail()
            } else {
                Camera::overview(count)
            };
            let mut results = Vec::new();
            for frame in 0..options.frames + options.warmup {
                let now = Instant::now();
                graphics.render(&target, camera, settings)?;
                graphics.device.poll(wgpu::PollType::wait_indefinitely())?;
                let wall = now.elapsed().as_secs_f64() * 1000.0;
                let stats = graphics
                    .latest()
                    .ok_or_else(|| failure("missing benchmark readback"))?;
                if frame >= options.warmup {
                    results.push((stats, wall));
                }
            }
            let stats = results[results.len() - 1].0;
            let gpu = |field: fn(Sample) -> f64| {
                if stats.gpu.is_none() {
                    "-".to_owned()
                } else {
                    format!("{:.3}", median(results.iter().map(|(s, _)| field(*s))))
                }
            };
            let (descriptors, source) = graphics
                .source_bytes()
                .ok_or_else(|| failure("missing source accounting"))?;
            let work = (
                stats.visible_trees,
                stats.points,
                stats.budget,
                stats.radius,
                stats.smooth,
            );
            if let Some(reference) = matched.insert(count, work) {
                if reference != work {
                    return Err(failure(format!("unequal source render settings or selected samples at {count} trees: {reference:?} vs {work:?}")));
                }
            }
            writeln!(
                csv,
                "{},{},{},{},{},{},{},{},{:.3},{:.3},{},{},{},{:.3},{:.3},{},{},{}",
                mode.label(),
                count,
                stats.visible_trees,
                stats.blocks,
                stats.points,
                stats.budget,
                stats.radius,
                stats.smooth,
                stats.setup_ms,
                median(results.iter().map(|(s, _)| s.cpu_ms)),
                gpu(|s| s.gpu.unwrap().compute),
                gpu(|s| s.gpu.unwrap().composite),
                gpu(|s| {
                    let t = s.gpu.unwrap();
                    t.compute + t.composite
                }),
                median(results.iter().map(|(_, f)| *f)),
                percentile(results.iter().map(|(_, f)| *f), 0.95),
                descriptors,
                source,
                graphics
                    .mode_bytes()
                    .map_or_else(|| "-".into(), |bytes| bytes.to_string())
            )?;
            csv.flush()?;
            if let Some(path) = &options.capture {
                capture(
                    &graphics,
                    &target,
                    size,
                    &path.join(format!("{}-{count}.png", mode.label().to_lowercase())),
                )?;
            }
        }
    }
    Ok(())
}
