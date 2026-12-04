mod cache;
mod gpu;
mod hud;
mod recipe;

use std::{
    collections::{HashSet, VecDeque},
    path::PathBuf,
    sync::Arc,
    time::Instant,
};

use cache::{Cache, Camera, Plan};
use clap::{Parser, ValueEnum};
use glam::{Vec2, Vec3};
use serde::Serialize;
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalSize,
    event::{DeviceEvent, DeviceId, ElementState, MouseButton, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{KeyCode, PhysicalKey},
    window::{Window, WindowId},
};

type Error = Box<dyn std::error::Error>;

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum, Serialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Triangles,
    Uncached,
    Cached,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum, Serialize)]
#[serde(rename_all = "snake_case")]
enum Path {
    Stationary,
    Walk,
    Run,
    Rotate,
    Revisit,
    Suite,
}

const SUITE: [Path; 5] = [
    Path::Stationary,
    Path::Walk,
    Path::Run,
    Path::Rotate,
    Path::Revisit,
];
const SUN: Vec3 = Vec3::new(-0.49, 0.64, -0.59);
const NIGHT: Vec3 = Vec3::new(-0.36, -0.44, -0.83);

#[derive(Clone, Debug, Parser, Serialize)]
#[command(about = "Standalone Vulkan benchmark for Colibri's procedural surfel cache")]
struct Settings {
    #[arg(long, default_value = "cached", value_enum)]
    mode: Mode,
    #[arg(long,default_value="20",value_parser=parse_terrain)]
    terrain: u32,
    #[arg(long,default_value="90",value_parser=parse_coverage)]
    coverage: u32,
    #[arg(long,default_value="128",value_parser=parse_capacity)]
    cache_mib: u32,
    #[arg(long,default_value_t=1920,value_parser=clap::value_parser!(u32).range(320..=8192))]
    width: u32,
    #[arg(long,default_value_t=1080,value_parser=clap::value_parser!(u32).range(240..=8192))]
    height: u32,
    #[arg(long,default_value_t=recipe::DEFAULT_SEED)]
    seed: u32,
    #[arg(long,default_value_t=1.08,value_parser=parse_eye_height)]
    eye_height: f32,
    #[arg(long)]
    headless: bool,
    #[arg(long, value_enum, default_value = "walk")]
    path: Path,
    #[arg(long,default_value_t=240,value_parser=clap::value_parser!(u32).range(1..))]
    frames: u32,
    #[arg(long, default_value_t = 100)]
    warmup: u32,
    #[arg(long,default_value_t=12,value_parser=clap::value_parser!(u32).range(1..=64))]
    patch_budget: u32,
    #[arg(long,default_value_t=131072,value_parser=clap::value_parser!(u32).range(16384..=1048576))]
    surfel_budget: u32,
    #[arg(long)]
    json: Option<PathBuf>,
    #[arg(long)]
    capture: Option<PathBuf>,
    #[arg(long)]
    no_overlay: bool,
    #[arg(long)]
    night: bool,
    #[arg(long)]
    vsync: bool,
    #[arg(
        long,
        help = "Cached mode only. Disable predictive requests for a measured A/B"
    )]
    no_prediction: bool,
}

fn allowed(input: &str, choices: &[u32]) -> Result<u32, String> {
    let value = input.parse::<u32>().map_err(|e| e.to_string())?;
    if choices.contains(&value) {
        Ok(value)
    } else {
        Err(format!("expected one of {choices:?}"))
    }
}
fn parse_terrain(s: &str) -> Result<u32, String> {
    allowed(s, &[5, 20, 50, 100, 200])
}
fn parse_coverage(s: &str) -> Result<u32, String> {
    allowed(s, &[30, 60, 90, 98])
}
fn parse_capacity(s: &str) -> Result<u32, String> {
    allowed(s, &[64, 128, 256, 512, 1024])
}
fn parse_eye_height(s: &str) -> Result<f32, String> {
    let value = s.parse::<f32>().map_err(|e| e.to_string())?;
    if (0.12..=2.5).contains(&value) {
        Ok(value)
    } else {
        Err("expected 0.12 to 2.5 metres".into())
    }
}

fn limits(size: u32) -> (f32, f32) {
    let lo = -((size / 2) as f32);
    (lo + 0.38, lo + size as f32 - 0.38)
}

fn route(path: Path, t: f32, size: u32, seed: u32, eye_height: f32) -> (Vec3, f32, f32) {
    let safe = (size as f32 * 0.30).min(18.0);
    let pose = match path {
        Path::Stationary | Path::Suite => (Vec2::new(0.30, 1.15), 0.20, -0.38),
        Path::Walk | Path::Run => {
            let speed = if path == Path::Run { 4.10 } else { 1.50 };
            let phase = t * speed / safe;
            let x = safe * phase.sin();
            let z = safe * phase.cos();
            let tangent = Vec2::new(phase.cos(), -phase.sin());
            let yaw = tangent.x.atan2(-tangent.y);
            (Vec2::new(x, z), yaw, -0.35 + 0.035 * (t * 1.4).sin())
        }
        Path::Rotate => (Vec2::new(0.13, 0.20), 1.85 * (t * 1.80).sin() + 0.35, -0.38),
        Path::Revisit => {
            let a = t * std::f32::consts::TAU / 4.5;
            (
                Vec2::new(0.68 * a.sin(), 0.71 * a.cos()) * safe.min(4.0),
                (a.sin() * 1.36) + 0.24 * (a * 2.0).sin(),
                -0.40,
            )
        }
    };
    let (lo, hi) = limits(size);
    let p = pose.0.clamp(Vec2::splat(lo), Vec2::splat(hi));
    let eye = Vec3::new(p.x, recipe::bed(p, seed) + eye_height, p.y);
    (eye, pose.1, pose.2)
}

fn scripted(path: Path, time: f32, moving: bool, settings: &Settings) -> Camera {
    let (eye, yaw, pitch) = route(
        path,
        time,
        settings.terrain,
        settings.seed,
        settings.eye_height,
    );
    let dt = 1.0 / 60.0;
    let (velocity, angular) = if moving {
        let (old, old_yaw, old_pitch) = route(
            path,
            time - dt,
            settings.terrain,
            settings.seed,
            settings.eye_height,
        );
        let yaw_delta = (yaw - old_yaw).sin().atan2((yaw - old_yaw).cos());
        (
            (eye - old) / dt,
            Vec2::new(yaw_delta, pitch - old_pitch) / dt,
        )
    } else {
        (Vec3::ZERO, Vec2::ZERO)
    };
    Camera {
        eye,
        yaw,
        pitch,
        velocity,
        angular,
    }
}

#[derive(Clone, Copy, Default, Serialize)]
struct Sample {
    frame_ms: f64,
    gpu_reconstruction_ms: Option<f64>,
    gpu_render_ms: Option<f64>,
    active_reconstructed: u32,
    reconstructed_slots: u32,
    reconstructed_patches: u32,
    prefetched_patches: u32,
    evicted_pages: u32,
    visible_waiting: u32,
    visible_patches: u32,
    selected_bytes: u64,
    resident_geometry_bytes: u64,
    resident_pages: usize,
    hits: u32,
    queries: u32,
}

impl Sample {
    fn new(frame_ms: f64, timing: gpu::GpuTime, plan: &Plan) -> Self {
        Self {
            frame_ms,
            gpu_reconstruction_ms: timing.reconstruction_ms,
            gpu_render_ms: timing.render_ms,
            active_reconstructed: timing.active,
            reconstructed_slots: plan.rebuilt_slots,
            reconstructed_patches: plan.builds.len() as u32,
            prefetched_patches: plan.prefetched,
            evicted_pages: plan.evicted,
            visible_waiting: plan.waiting,
            visible_patches: plan.selected_patches,
            selected_bytes: plan.selected_bytes,
            resident_geometry_bytes: plan.resident_bytes,
            resident_pages: plan.resident_pages,
            hits: plan.hits,
            queries: plan.queries,
        }
    }
}

#[derive(Clone, Copy, Default, Serialize)]
struct Percentiles {
    median_ms: f64,
    p95_ms: f64,
    p99_ms: f64,
}
fn percentiles(mut data: Vec<f64>) -> Percentiles {
    if data.is_empty() {
        return Percentiles::default();
    }
    data.sort_unstable_by(f64::total_cmp);
    let at = |p: f64| data[((p * data.len() as f64).ceil() as usize).saturating_sub(1)];
    Percentiles {
        median_ms: at(0.50),
        p95_ms: at(0.95),
        p99_ms: at(0.99),
    }
}

#[derive(Serialize)]
struct Summary {
    path: Path,
    frames: usize,
    fps: f64,
    frame: Percentiles,
    gpu_reconstruction: Option<Percentiles>,
    gpu_render: Option<Percentiles>,
    cache_hit_percent: Option<f64>,
    reconstructed_slots: u64,
    active_reconstructed: u64,
    reconstructed_patches: u64,
    prefetched_patches: u64,
    evicted_pages: u64,
    max_visible_waiting: u32,
    max_resident_geometry_bytes: u64,
    max_selected_bytes: u64,
    samples: Vec<Sample>,
}

impl Summary {
    fn from(path: Path, samples: Vec<Sample>) -> Self {
        let n = samples.len();
        let hits = samples.iter().map(|s| u64::from(s.hits)).sum::<u64>();
        let asks = samples.iter().map(|s| u64::from(s.queries)).sum::<u64>();
        let meter = |f: fn(&Sample) -> Option<f64>| {
            let data: Vec<_> = samples.iter().filter_map(f).collect();
            (!data.is_empty()).then(|| percentiles(data))
        };
        Self {
            path,
            frames: n,
            fps: 1000.0 * n as f64 / samples.iter().map(|s| s.frame_ms).sum::<f64>().max(0.001),
            frame: percentiles(samples.iter().map(|s| s.frame_ms).collect()),
            gpu_reconstruction: meter(|s| s.gpu_reconstruction_ms),
            gpu_render: meter(|s| s.gpu_render_ms),
            cache_hit_percent: (asks > 0).then(|| 100.0 * hits as f64 / asks as f64),
            reconstructed_slots: samples
                .iter()
                .map(|s| u64::from(s.reconstructed_slots))
                .sum(),
            active_reconstructed: samples
                .iter()
                .map(|s| u64::from(s.active_reconstructed))
                .sum(),
            reconstructed_patches: samples
                .iter()
                .map(|s| u64::from(s.reconstructed_patches))
                .sum(),
            prefetched_patches: samples
                .iter()
                .map(|s| u64::from(s.prefetched_patches))
                .sum(),
            evicted_pages: samples.iter().map(|s| u64::from(s.evicted_pages)).sum(),
            max_visible_waiting: samples.iter().map(|s| s.visible_waiting).max().unwrap_or(0),
            max_resident_geometry_bytes: samples
                .iter()
                .map(|s| s.resident_geometry_bytes)
                .max()
                .unwrap_or(0),
            max_selected_bytes: samples.iter().map(|s| s.selected_bytes).max().unwrap_or(0),
            samples,
        }
    }
}

#[derive(Serialize)]
struct Report<'a> {
    hardware: String,
    driver: String,
    backend: &'static str,
    measurement: &'static str,
    settings: &'a Settings,
    physical_and_driver_memory: gpu::Memory,
    allocated_geometry_buffer_bytes: u64,
    allocated_cache_bytes: u64,
    virtual_full_resolution_surfels: u64,
    virtual_full_resolution_bytes: u64,
    description_bytes: u64,
    measured_world_coverage_percent: f32,
    results: Vec<Summary>,
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / 1048576.0
}
fn virtual_bytes(settings: &Settings) -> u64 {
    u64::from(settings.terrain).pow(2) * cache::PAGE_BYTES
}

fn make_overlay(
    settings: &Settings,
    gpu: &gpu::Gpu,
    current: Sample,
    history: &VecDeque<f64>,
    path: Path,
) -> Vec<hud::Item> {
    if settings.no_overlay {
        return Vec::new();
    }
    let ms = history.iter().sum::<f64>() / (history.len().max(1) as f64);
    let stats = percentiles(history.iter().copied().collect());
    let time = |v: Option<f64>| v.map_or("--".into(), |x| format!("{x:.2}"));
    let vram = |v: Option<u64>| v.map_or("--".into(), |x| format!("{:.0}", mib(x)));
    let cache = if settings.mode == Mode::Cached {
        gpu.capacity
    } else {
        0
    };
    let label = if settings.mode == Mode::Triangles {
        "INSTANCE"
    } else {
        "SURFEL"
    };
    let hit = if current.queries == 0 {
        "--".into()
    } else {
        format!(
            "{:.1}%",
            100.0 * f64::from(current.hits) / f64::from(current.queries)
        )
    };
    hud::panel(
        &[
            "COLIBRI SURFEL CACHE V1".into(),
            format!(
                "{:?} / {:?}   {} X {} M   {}% MOSS",
                settings.mode, path, settings.terrain, settings.terrain, settings.coverage
            ),
            format!(
                "{:.1} FPS   {:.2} MS   P95 {:.2}   P99 {:.2}",
                1000.0 / ms.max(0.001),
                current.frame_ms,
                stats.p95_ms,
                stats.p99_ms
            ),
            format!(
                "GPU REBUILD {} MS   DRAW {} MS",
                time(current.gpu_reconstruction_ms),
                time(current.gpu_render_ms)
            ),
            format!(
                "VIRTUAL FULL SURFELS {:.1} MIB",
                mib(virtual_bytes(settings))
            ),
            format!(
                "VISIBLE {label} SLOTS {:.2} MIB   PATCHES {}",
                mib(current.selected_bytes),
                current.visible_patches
            ),
            format!(
                "RESIDENT {label} SLOTS {:.2} MIB",
                mib(current.resident_geometry_bytes)
            ),
            format!(
                "DESCRIPTION {:.1} KIB",
                gpu.description_bytes as f64 / 1024.0
            ),
            format!(
                "ALLOCATED CACHE {:.0} MIB   POOL {:.0} MIB",
                mib(cache),
                mib(gpu.capacity)
            ),
            format!(
                "VRAM DRIVER {} / {} MIB",
                vram(gpu.memory.driver_local_usage_bytes),
                vram(gpu.memory.physical_bytes)
            ),
            format!(
                "WGPU BUFFERS + TEXTURES {:.0} MIB",
                mib(gpu.memory.wgpu_buffer_bytes + gpu.memory.wgpu_texture_bytes)
            ),
            format!(
                "VISIBLE HIT {hit}   RESIDENT PAGES {}",
                current.resident_pages
            ),
            format!(
                "REBUILT {}   PATCHES {}   PREFETCH {}",
                current.active_reconstructed,
                current.reconstructed_patches,
                current.prefetched_patches
            ),
            format!(
                "EVICTED {}   VISIBLE WAITING {}",
                current.evicted_pages, current.visible_waiting
            ),
            "WASD MOVE   SHIFT RUN   DRAG LOOK   C CROUCH".into(),
            "1-5 CAMERA PATH   T DAY/NIGHT   ESC EXIT".into(),
        ],
        gpu.width,
        gpu.height,
    )
}

fn plan(
    settings: &Settings,
    gpu: &gpu::Gpu,
    cache: &mut Cache,
    frame: u64,
    camera: Camera,
) -> Plan {
    let predicted = !settings.no_prediction && settings.mode == Mode::Cached;
    let demand = cache::demand(
        camera,
        settings.terrain as i32,
        gpu.width,
        gpu.height,
        predicted,
    );
    match settings.mode {
        Mode::Uncached => cache::uncached(&demand),
        Mode::Cached => cache.plan(
            &demand,
            frame,
            gpu.completed,
            settings.patch_budget as usize,
            settings.surfel_budget,
        ),
        Mode::Triangles => cache.plan(&demand, frame, gpu.completed, cache::MAX_VISIBLE, u32::MAX),
    }
}

fn output_parent(path: &std::path::Path) -> Result<(), Error> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    Ok(())
}

fn headless(settings: &Settings) -> Result<(), Error> {
    let mut gpu = gpu::Gpu::new(settings, None)?;
    let threshold = recipe::threshold(settings.seed, settings.coverage);
    let measured = recipe::measured_coverage(settings.seed, threshold, settings.terrain);
    let paths: &[Path] = if settings.path == Path::Suite {
        &SUITE
    } else {
        std::slice::from_ref(&settings.path)
    };
    println!(
        "{} | {} | Vulkan {}x{} | {:?} | {} m nominal {}%, sampled {:.2}%",
        gpu.adapter.name,
        gpu.adapter.driver_info,
        gpu.width,
        gpu.height,
        settings.mode,
        settings.terrain,
        settings.coverage,
        measured
    );
    let mut results = Vec::new();
    let mut frame = 0u64;
    let sun = if settings.night { NIGHT } else { SUN }.normalize();
    for &path in paths {
        let mut cache = Cache::new(gpu.page_count, settings.mode == Mode::Triangles);
        let mut previous = Sample::default();
        let mut overlay = Vec::new();
        let mut history = VecDeque::with_capacity(180);
        let mut samples = Vec::with_capacity(settings.frames as usize);
        for i in 0..settings.warmup + settings.frames {
            let capture =
                i + 1 == settings.warmup + settings.frames && path == *paths.last().unwrap();
            let start = Instant::now();
            let moving = i >= settings.warmup;
            let t = i.saturating_sub(settings.warmup) as f32 / 60.0;
            let camera = scripted(path, t, moving, settings);
            frame += 1;
            let target = gpu.acquire()?.expect("headless target");
            let plan = plan(settings, &gpu, &mut cache, frame, camera);
            if i % 12 == 0 || capture {
                overlay = make_overlay(settings, &gpu, previous, &history, path);
            }
            let timing = gpu.frame(
                target, frame, settings, threshold, camera, &plan, &overlay, sun,
            )?;
            previous = Sample::new(start.elapsed().as_secs_f64() * 1000.0, timing, &plan);
            if history.len() == 180 {
                history.pop_front();
            }
            history.push_back(previous.frame_ms);
            if moving {
                samples.push(previous);
            }
        }
        let summary = Summary::from(path, samples);
        println!(
            "{path:?}: {:5.1} FPS | median {:6.2} ms p95 {:6.2} ms p99 {:6.2} ms | hit {} | rebuilt patches {} | max waiting {}",
            summary.fps,
            summary.frame.median_ms,
            summary.frame.p95_ms,
            summary.frame.p99_ms,
            summary
                .cache_hit_percent
                .map_or("n/a".into(), |v| format!("{v:.1}%")),
            summary.reconstructed_patches,
            summary.max_visible_waiting
        );
        results.push(summary);
    }
    if let Some(path) = &settings.capture {
        output_parent(path)?;
        gpu.capture(path)?;
    }
    if let Some(path) = &settings.json {
        output_parent(path)?;
        gpu.refresh_memory();
        let report = Report {
            hardware: gpu.adapter.name.clone(),
            driver: gpu.adapter.driver_info.clone(),
            backend: "Vulkan",
            measurement: "Serial submit-to-completion latency including CPU planning and GPU work. Script inputs step at 60 Hz. Display presentation excluded.",
            settings,
            physical_and_driver_memory: gpu.memory,
            allocated_geometry_buffer_bytes: gpu.capacity,
            allocated_cache_bytes: if settings.mode == Mode::Cached {
                gpu.capacity
            } else {
                0
            },
            virtual_full_resolution_surfels: u64::from(settings.terrain).pow(2)
                * u64::from(cache::PAGE_SAMPLES),
            virtual_full_resolution_bytes: virtual_bytes(settings),
            description_bytes: gpu.description_bytes,
            measured_world_coverage_percent: measured,
            results,
        };
        serde_json::to_writer_pretty(
            std::io::BufWriter::new(std::fs::File::create(path)?),
            &report,
        )?;
    }
    Ok(())
}

struct Interactive {
    settings: Settings,
    window: Option<Arc<Window>>,
    state: Option<Live>,
    failure: Option<String>,
}

struct Live {
    gpu: gpu::Gpu,
    cache: Cache,
    camera: Camera,
    keys: HashSet<KeyCode>,
    motion: Vec2,
    drag: bool,
    crouched: bool,
    path: Option<Path>,
    script_time: f32,
    night: bool,
    threshold: f32,
    last: Instant,
    frame: u64,
    history: VecDeque<f64>,
    previous: Sample,
    overlay: Vec<hud::Item>,
}

impl Live {
    fn new(settings: &Settings, window: Arc<Window>) -> Result<Self, Error> {
        let mut gpu = gpu::Gpu::new(settings, Some(window.clone()))?;
        let size = window.inner_size();
        gpu.resize(size.width, size.height);
        let cache = Cache::new(gpu.page_count, settings.mode == Mode::Triangles);
        Ok(Self {
            gpu,
            cache,
            camera: scripted(Path::Stationary, 0.0, false, settings),
            keys: HashSet::new(),
            motion: Vec2::ZERO,
            drag: false,
            crouched: false,
            path: None,
            script_time: 0.0,
            night: settings.night,
            threshold: recipe::threshold(settings.seed, settings.coverage),
            last: Instant::now(),
            frame: 0,
            history: VecDeque::with_capacity(160),
            previous: Sample::default(),
            overlay: Vec::new(),
        })
    }

    fn key(&mut self, code: KeyCode, pressed: bool, repeat: bool) {
        if pressed {
            self.keys.insert(code);
            if !repeat {
                let path = match code {
                    KeyCode::Digit1 => Some(Path::Stationary),
                    KeyCode::Digit2 => Some(Path::Walk),
                    KeyCode::Digit3 => Some(Path::Run),
                    KeyCode::Digit4 => Some(Path::Rotate),
                    KeyCode::Digit5 => Some(Path::Revisit),
                    _ => None,
                };
                if path.is_some() {
                    self.path = path;
                    self.script_time = 0.0;
                }
                if code == KeyCode::KeyC {
                    self.crouched = !self.crouched;
                    self.path = None;
                }
                if code == KeyCode::KeyT {
                    self.night = !self.night;
                }
                if matches!(
                    code,
                    KeyCode::KeyW
                        | KeyCode::KeyA
                        | KeyCode::KeyS
                        | KeyCode::KeyD
                        | KeyCode::ArrowLeft
                        | KeyCode::ArrowRight
                        | KeyCode::ArrowUp
                        | KeyCode::ArrowDown
                ) {
                    self.path = None;
                }
            }
        } else {
            self.keys.remove(&code);
        }
    }

    fn update_camera(&mut self, settings: &Settings, dt: f32) {
        if let Some(path) = self.path {
            self.script_time += dt;
            self.camera = scripted(path, self.script_time, true, settings);
            return;
        }
        let yes = |k| if self.keys.contains(&k) { 1.0 } else { 0.0 };
        let turn = (yes(KeyCode::ArrowRight) - yes(KeyCode::ArrowLeft)) * 1.6 * dt
            + self.motion.x * 0.0032;
        let tilt =
            (yes(KeyCode::ArrowUp) - yes(KeyCode::ArrowDown)) * 1.3 * dt - self.motion.y * 0.0032;
        self.motion = Vec2::ZERO;
        self.camera.yaw += turn;
        self.camera.pitch = (self.camera.pitch + tilt).clamp(-1.39, 1.39);
        self.camera.angular = Vec2::new(turn, tilt) / dt;
        let dir = Vec2::new(self.camera.yaw.sin(), -self.camera.yaw.cos());
        let right = Vec2::new(-dir.y, dir.x);
        let motion = dir * (yes(KeyCode::KeyW) - yes(KeyCode::KeyS))
            + right * (yes(KeyCode::KeyD) - yes(KeyCode::KeyA));
        let speed = if self.keys.contains(&KeyCode::ShiftLeft)
            || self.keys.contains(&KeyCode::ShiftRight)
        {
            4.1
        } else {
            1.5
        };
        let (lo, hi) = limits(settings.terrain);
        let p = (Vec2::new(self.camera.eye.x, self.camera.eye.z)
            + motion.normalize_or_zero() * speed * dt)
            .clamp(Vec2::splat(lo), Vec2::splat(hi));
        let eye = Vec3::new(
            p.x,
            recipe::bed(p, settings.seed)
                + if self.crouched {
                    0.34
                } else {
                    settings.eye_height
                },
            p.y,
        );
        self.camera.velocity = (eye - self.camera.eye) / dt;
        self.camera.eye = eye;
    }

    fn tick(&mut self, settings: &Settings) -> Result<(), Error> {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32().clamp(0.001, 0.12);
        self.last = now;
        self.frame += 1;
        self.update_camera(settings, dt);
        if self.frame % 60 == 0 {
            self.gpu.refresh_memory();
        }
        if self.frame % 7 == 1 {
            self.overlay = make_overlay(
                settings,
                &self.gpu,
                self.previous,
                &self.history,
                self.path.unwrap_or(Path::Stationary),
            );
        }
        let Some(target) = self.gpu.acquire()? else {
            return Ok(());
        };
        let plan = plan(
            settings,
            &self.gpu,
            &mut self.cache,
            self.frame,
            self.camera,
        );
        let sun = if self.night { NIGHT } else { SUN }.normalize();
        let timing = self.gpu.frame(
            target,
            self.frame,
            settings,
            self.threshold,
            self.camera,
            &plan,
            &self.overlay,
            sun,
        )?;
        self.previous = Sample::new(now.elapsed().as_secs_f64() * 1000.0, timing, &plan);
        if self.history.len() == 160 {
            self.history.pop_front();
        }
        self.history.push_back(self.previous.frame_ms);
        Ok(())
    }
}

impl ApplicationHandler for Interactive {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("Colibri Procedural Surfel Cache")
            .with_inner_size(PhysicalSize::new(self.settings.width, self.settings.height));
        let result = events
            .create_window(attributes)
            .map_err(|e| Box::new(e) as Error)
            .and_then(|window| {
                let window = Arc::new(window);
                let live = Live::new(&self.settings, window.clone())?;
                self.window = Some(window);
                self.state = Some(live);
                Ok(())
            });
        if let Err(e) = result {
            self.failure = Some(e.to_string());
            events.exit();
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(state) = self.state.as_mut() else {
            return;
        };
        match event {
            WindowEvent::CloseRequested => events.exit(),
            WindowEvent::Resized(size) => state.gpu.resize(size.width, size.height),
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    if code == KeyCode::Escape {
                        events.exit();
                    }
                    state.key(code, event.state == ElementState::Pressed, event.repeat);
                }
            }
            WindowEvent::MouseInput {
                state: pressed,
                button: MouseButton::Left,
                ..
            } => {
                state.drag = pressed == ElementState::Pressed;
                if state.drag {
                    state.path = None;
                }
            }
            WindowEvent::Focused(false) => {
                state.keys.clear();
                state.drag = false;
            }
            WindowEvent::RedrawRequested => {
                if let Err(e) = state.tick(&self.settings) {
                    self.failure = Some(e.to_string());
                    events.exit();
                }
            }
            _ => {}
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        if let Some(state) = self.state.as_mut()
            && state.drag
            && let DeviceEvent::MouseMotion { delta } = event
        {
            state.motion += Vec2::new(delta.0 as f32, delta.1 as f32);
        }
    }

    fn about_to_wait(&mut self, _: &ActiveEventLoop) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }
}

fn main() -> Result<(), Error> {
    let settings = Settings::parse();
    if settings.headless {
        return headless(&settings);
    }
    if settings.json.is_some() || settings.capture.is_some() {
        return Err("--json and --capture require --headless".into());
    }
    let events = EventLoop::new()?;
    events.set_control_flow(ControlFlow::Poll);
    let mut interactive = Interactive {
        settings,
        window: None,
        state: None,
        failure: None,
    };
    events.run_app(&mut interactive)?;
    if let Some(e) = interactive.failure {
        return Err(e.into());
    }
    Ok(())
}
