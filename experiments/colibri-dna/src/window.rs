use crate::graphics::{self, Graphics};
use crate::readback::Sample;
use crate::scene::{Camera, Mode, Settings, BUDGETS, COUNTS};
use crate::{failure, Options, Result};
use igor_renderer::glam::Vec3;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wgpu::CurrentSurfaceTexture;
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{
    DeviceEvent, DeviceId, ElementState, MouseButton, MouseScrollDelta, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowId};

struct Context {
    surface: wgpu::Surface<'static>,
    window: Arc<Window>,
    config: wgpu::SurfaceConfiguration,
    gpu: Graphics,
}

struct Demo {
    options: Options,
    context: Option<Context>,
    settings: Settings,
    camera: Camera,
    held: HashSet<KeyCode>,
    looking: bool,
    minimized: bool,
    last_frame: Instant,
    last_overlay: Instant,
    average_frame_ms: f64,
    sample: Option<Sample>,
    error: Option<String>,
    notice: Option<String>,
}

impl Context {
    async fn new(event: &ActiveEventLoop, options: &Options) -> Result<Self> {
        let window = Arc::new(
            event.create_window(
                Window::default_attributes()
                    .with_title("Colibri DNA — Parametric Tree Lab")
                    .with_inner_size(PhysicalSize::new(options.size[0], options.size[1])),
            )?,
        );
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
        });
        let surface = instance.create_surface(window.clone())?;
        let adapter = graphics::adapter(&instance, Some(&surface)).await?;
        let size = window.inner_size();
        let size = [size.width.max(1), size.height.max(1)];
        let mut config = surface
            .get_default_config(&adapter, size[0], size[1])
            .ok_or_else(|| failure("no compatible Vulkan surface format"))?;
        let caps = surface.get_capabilities(&adapter);
        let copy_output = caps.usages.contains(wgpu::TextureUsages::COPY_DST);
        config.format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb() && crate::compute::color_format(*f).is_some())
            .or_else(|| {
                caps.formats
                    .iter()
                    .copied()
                    .find(wgpu::TextureFormat::is_srgb)
            })
            .unwrap_or(config.format);
        if copy_output {
            config.usage |= wgpu::TextureUsages::COPY_DST;
        }
        config.present_mode = wgpu::PresentMode::AutoNoVsync;
        let gpu = Graphics::new(
            adapter,
            config.format,
            size,
            &options.tree,
            options.source.clone(),
            &options.bark,
            true,
            copy_output,
        )
        .await?;
        eprintln!(
            "Colibri DNA window on {} ({})",
            gpu.adapter.name, gpu.adapter.driver_info
        );
        surface.configure(&gpu.device, &config);
        Ok(Self {
            surface,
            window,
            config,
            gpu,
        })
    }

    fn resize(&mut self, size: PhysicalSize<u32>) {
        self.config.width = size.width;
        self.config.height = size.height;
        self.surface.configure(&self.gpu.device, &self.config);
        self.gpu.resize([size.width, size.height]);
    }
}

fn on(value: bool) -> &'static str {
    if value {
        "on"
    } else {
        "off"
    }
}
fn mib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

impl Demo {
    fn key(&mut self, key: KeyCode) {
        use KeyCode::*;
        let s = &mut self.settings;
        match key {
            Digit1 | Digit2 | Digit3 | Digit4 | Digit5 => {
                let i = [Digit1, Digit2, Digit3, Digit4, Digit5]
                    .iter()
                    .position(|&k| k == key)
                    .unwrap();
                s.count = COUNTS[i];
                self.camera = Camera::overview(s.count);
                self.notice = None;
            }
            Tab => {
                s.mode = s.mode.next();
                self.notice = None;
                if s.mode == Mode::DnaCompute
                    && !self.context.as_ref().unwrap().gpu.compute_available()
                {
                    s.mode = s.mode.next();
                    self.notice = Some("DNA compute unavailable on this adapter/surface.".into());
                }
            }
            KeyL => s.lod = !s.lod,
            KeyC => s.culling = !s.culling,
            KeyT => s.textures = !s.textures,
            KeyH => s.shadows = !s.shadows,
            KeyR => s.roughness = !s.roughness,
            KeyB => s.debug = if s.debug == 1 { 0 } else { 1 },
            KeyP => s.debug = if s.debug == 2 { 0 } else { 2 },
            Minus => s.axis = s.axis.saturating_sub(2).max(2),
            Equal => s.axis = (s.axis + 2).min(32),
            BracketLeft => s.radial = s.radial.saturating_sub(2).max(6),
            BracketRight => s.radial = (s.radial + 2).min(64),
            Comma => s.budget = s.budget.saturating_sub(1),
            Period => s.budget = (s.budget + 1).min(BUDGETS.len() - 1),
            F1 => self.camera = Camera::overview(s.count),
            F2 => self.camera = Camera::detail(),
            _ => return,
        };
        self.last_overlay = Instant::now() - Duration::from_secs(1);
    }

    fn move_camera(&mut self, dt: f32) {
        use KeyCode::*;
        let axis = |positive, negative| {
            i32::from(self.held.contains(&positive)) as f32
                - i32::from(self.held.contains(&negative)) as f32
        };
        let far = (self.camera.eye.y.abs() * 0.18).max(8.0);
        let boost = if self.held.contains(&ShiftLeft) || self.held.contains(&ShiftRight) {
            4.0
        } else {
            1.0
        };
        let direction =
            Vec3::new(axis(KeyD, KeyA), axis(KeyE, KeyQ), axis(KeyW, KeyS)).normalize_or_zero();
        self.camera.move_by(direction * far * dt * boost);
        self.camera.rotate(
            axis(ArrowRight, ArrowLeft) * dt * 1.3,
            axis(ArrowUp, ArrowDown) * dt * 1.3,
        );
    }

    fn lines(&self, gpu: &Graphics) -> Vec<String> {
        let s = self.settings;
        let cpu = self
            .sample
            .filter(|t| t.mode == s.mode && t.count == s.count);
        let times = cpu.and_then(|sample| sample.gpu);
        let name = match (s.mode, s.debug) {
            (Mode::Proc4, _) => "Shared recipes",
            (_, 1) => "Skeleton",
            (_, 2) => "Point debug",
            (Mode::DnaCompute, _) => "Compute splats",
            (Mode::DnaHardware, _) => "Hardware splats",
        };
        let ms = |value: Option<f64>| value.map_or_else(|| "--".into(), |v| format!("{v:.2}"));
        let val = |value: Option<u64>| value.map_or_else(|| "--".into(), |v| v.to_string());
        let points = cpu.map(|t| t.points);
        let info = match s.mode {
            Mode::DnaCompute => format!(
                "GPU plan {}  cast {}  splat {}  resolve {} ms",
                ms(times.map(|t| t.schedule)),
                ms(times.map(|t| t.shadow)),
                ms(times.map(|t| t.raster)),
                ms(times.map(|t| t.resolve))
            ),
            Mode::DnaHardware => format!(
                "GPU cull {}  sun {}  gen+raster {} ms",
                ms(times.map(|t| t.schedule)),
                ms(times.map(|t| t.shadow)),
                ms(times.map(|t| t.raster))
            ),
            Mode::Proc4 => format!(
                "GPU PROC4 compute {}  composite {} ms",
                ms(times.map(|t| t.schedule)),
                ms(times.map(|t| t.raster))
            ),
        };
        let geometry = if s.mode != Mode::Proc4 {
            format!(
                "Visible/queued trees {}/{}   segments {}",
                val(cpu.map(|t| t.frustum_trees as u64)),
                val(cpu.map(|t| t.scheduled_trees as u64)),
                val(cpu.and_then(|t| t.segments))
            )
        } else {
            format!(
                "Visible trees {}   shared recipe LOD",
                val(cpu.map(|t| t.frustum_trees as u64))
            )
        };
        let memory = gpu
            .mode_bytes(s.mode)
            .map_or_else(|| "--".into(), |bytes| format!("{:.1}", mib(bytes)));
        let mem = format!(
            "GPU {} MiB   DNA template {:.1} KiB",
            memory,
            gpu.asset.template_bytes() as f64 / 1024.0
        );
        let mut lines = vec![
            format!(
                "COLIBRI  /  {}  /  {name}  /  {} trees",
                s.mode.label(),
                s.count
            ),
            format!(
                "{:5.1} FPS  {:5.2} ms  CPU prep {} ms",
                1000.0 / self.average_frame_ms,
                self.average_frame_ms,
                ms(cpu.map(|t| t.cpu_ms))
            ),
            if times.is_some() {
                info
            } else {
                "GPU timings unavailable or pending".into()
            },
            geometry,
            format!(
                "{} samples {}   budget {}",
                if s.mode != Mode::Proc4 {
                    "Generated"
                } else {
                    "Selected"
                },
                val(points),
                val(cpu.map(|t| t.budget).or(Some(u64::from(s.point_budget()))))
            ),
            mem,
            if s.mode != Mode::Proc4 {
                format!(
                    "LOD {}  Cull {}  Tex {}  Sun {}  Normal {}",
                    on(s.lod),
                    on(s.culling),
                    on(s.textures),
                    on(s.shadows),
                    on(s.roughness)
                )
            } else {
                format!(
                    "LOD {}  Sun {}   C/T/R and density apply to DNA",
                    on(s.lod),
                    on(s.shadows)
                )
            },
            format!(
                "DNA density {} x {}   scene setup {} ms",
                s.axis,
                s.radial,
                ms(cpu.map(|t| t.setup_ms))
            ),
            "1-5 Trees | Tab Mode | L/C/T/H/R Features | B/P View".into(),
            "-/+ Axis   [/] Around   ,/. Budget   F1/F2 Camera".into(),
            "WASD/QE Fly  RMB/Arrows Look  Shift Boost  Wheel Dolly".into(),
        ];
        if let Some(notice) = &self.notice {
            lines[10] = notice.clone();
        }
        lines
    }

    fn redraw(&mut self) -> Result<()> {
        if self.minimized {
            return Ok(());
        }
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame);
        self.last_frame = now;
        let ms = dt.as_secs_f64() * 1000.0;
        self.average_frame_ms = (self.average_frame_ms * 0.92 + ms * 0.08).max(0.01);
        self.move_camera(dt.as_secs_f32().min(0.1));
        let ctx = self.context.as_mut().unwrap();
        if let Some(sample) = ctx.gpu.latest() {
            self.sample = Some(sample);
        }
        if now.duration_since(self.last_overlay) > Duration::from_millis(170) {
            let lines = self.lines(&self.context.as_ref().unwrap().gpu);
            let ctx = self.context.as_mut().unwrap();
            if let Some(overlay) = &mut ctx.gpu.overlay {
                overlay.update(
                    &ctx.gpu.queue,
                    [ctx.config.width, ctx.config.height],
                    &lines,
                );
            }
            self.last_overlay = now;
        }
        let ctx = self.context.as_mut().unwrap();
        let frame = match ctx.surface.get_current_texture() {
            CurrentSurfaceTexture::Success(frame) | CurrentSurfaceTexture::Suboptimal(frame) => {
                frame
            }
            CurrentSurfaceTexture::Timeout | CurrentSurfaceTexture::Occluded => return Ok(()),
            CurrentSurfaceTexture::Outdated | CurrentSurfaceTexture::Lost => {
                ctx.surface.configure(&ctx.gpu.device, &ctx.config);
                return Ok(());
            }
            CurrentSurfaceTexture::Validation => return Err(failure("surface validation failed")),
        };
        if let Err(error) = ctx.gpu.render(&frame.texture, self.camera, self.settings) {
            if self.settings.mode == Mode::DnaHardware {
                return Err(error);
            }
            eprintln!("{}: {error}", self.settings.mode.label());
            self.notice = Some(format!(
                "{} failed. Details in the terminal.",
                self.settings.mode.label()
            ));
            self.settings.mode = Mode::DnaHardware;
            return Ok(());
        }
        ctx.window.pre_present_notify();
        ctx.gpu.queue.present(frame);
        Ok(())
    }

    fn look(&mut self, active: bool) {
        self.looking = active;
        let window = &self.context.as_ref().unwrap().window;
        if active {
            let _ = window
                .set_cursor_grab(CursorGrabMode::Locked)
                .or_else(|_| window.set_cursor_grab(CursorGrabMode::Confined));
        } else {
            let _ = window.set_cursor_grab(CursorGrabMode::None);
        }
        window.set_cursor_visible(!active);
    }
}

impl ApplicationHandler for Demo {
    fn resumed(&mut self, event: &ActiveEventLoop) {
        if self.context.is_some() {
            return;
        }
        match futures_lite::future::block_on(Context::new(event, &self.options)) {
            Ok(ctx) => {
                if self.settings.mode == Mode::DnaCompute && !ctx.gpu.compute_available() {
                    self.settings.mode = Mode::DnaHardware;
                    self.notice = Some("DNA compute unavailable on this adapter/surface.".into());
                }
                self.context = Some(ctx);
                self.last_frame = Instant::now();
            }
            Err(error) => {
                self.error = Some(error.to_string());
                event.exit();
            }
        }
    }

    fn window_event(&mut self, event: &ActiveEventLoop, id: WindowId, input: WindowEvent) {
        if self
            .context
            .as_ref()
            .is_none_or(|ctx| ctx.window.id() != id)
        {
            return;
        }
        match input {
            WindowEvent::CloseRequested => event.exit(),
            WindowEvent::Resized(size) => {
                self.minimized = size.width == 0 || size.height == 0;
                if !self.minimized {
                    self.context.as_mut().unwrap().resize(size);
                    self.last_overlay = Instant::now() - Duration::from_secs(1);
                }
            }
            WindowEvent::Focused(false) => {
                self.held.clear();
                self.look(false);
            }
            WindowEvent::KeyboardInput { event: input, .. } => {
                if let PhysicalKey::Code(code) = input.physical_key {
                    if input.state.is_pressed() {
                        self.held.insert(code);
                        if code == KeyCode::Escape {
                            event.exit();
                        }
                        if !input.repeat {
                            self.key(code);
                        }
                    } else {
                        self.held.remove(&code);
                    }
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Right,
                ..
            } => self.look(state == ElementState::Pressed),
            WindowEvent::MouseWheel { delta, .. } => {
                let distance = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(point) => point.y as f32 * 0.02,
                };
                self.camera
                    .move_by(Vec3::Z * distance * (self.camera.eye.y.abs() * 0.19).max(1.0));
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.redraw() {
                    self.error = Some(error.to_string());
                    event.exit();
                }
            }
            _ => {}
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta: (x, y) } = event {
            if self.looking {
                self.camera.rotate(x as f32 * 0.003, -y as f32 * 0.003);
            }
        }
    }

    fn about_to_wait(&mut self, _: &ActiveEventLoop) {
        if let Some(ctx) = &self.context {
            if !self.minimized {
                ctx.window.request_redraw();
            }
        }
    }
}

pub(crate) fn run(options: Options) -> Result<()> {
    let events = EventLoop::new()?;
    events.set_control_flow(ControlFlow::Poll);
    let mut settings = options.settings;
    settings.count = options.count.unwrap_or(1);
    settings.mode = options.mode.unwrap_or(Mode::DnaCompute);
    let camera = if options.detail {
        Camera::detail()
    } else {
        Camera::overview(settings.count)
    };
    let now = Instant::now();
    let mut demo = Demo {
        options,
        settings,
        camera,
        context: None,
        held: HashSet::new(),
        looking: false,
        minimized: false,
        last_frame: now,
        last_overlay: now - Duration::from_secs(1),
        average_frame_ms: 16.7,
        sample: None,
        error: None,
        notice: None,
    };
    events.run_app(&mut demo)?;
    demo.error.map_or(Ok(()), |error| Err(failure(error)))
}
