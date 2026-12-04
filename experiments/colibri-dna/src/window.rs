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
        config.format = surface
            .get_capabilities(&adapter)
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
            .unwrap_or(config.format);
        config.present_mode = wgpu::PresentMode::AutoNoVsync;
        let gpu = Graphics::new(
            adapter,
            config.format,
            size,
            &options.tree,
            options.source.clone(),
            true,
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
                let requested=COUNTS[i];
                let native=s.mode==Mode::Dna && std::env::var("IGOR_DNA_NATIVE").as_deref()==Ok("1");
                let limit=std::env::var("IGOR_DNA_MAX_TREES").ok()
                    .and_then(|v|v.parse::<usize>().ok()).unwrap_or(100);
                if native && limit!=0 && requested>limit {
                    eprintln!("DNA test safety guard: requested {requested} trees, limit {limit}; scene unchanged");
                    return;
                }
                s.count = requested;
                self.camera = Camera::overview(s.count);
            }
            Tab => {
                let next=s.mode.next();
                let limit=std::env::var("IGOR_DNA_MAX_TREES").ok()
                    .and_then(|v|v.parse::<usize>().ok()).unwrap_or(100);
                if next==Mode::Dna && std::env::var("IGOR_DNA_NATIVE").as_deref()==Ok("1")
                    && limit!=0 && s.count>limit {
                    eprintln!("DNA test safety guard: reduce tree count before switching source");
                    return;
                }
                s.mode=next;
            }
            KeyL => s.lod = !s.lod,
            KeyH => s.shadows = !s.shadows,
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
        let native = cpu.is_some_and(|sample| sample.native);
        let times = cpu.and_then(|sample| sample.gpu);
        let ms = |value: Option<f64>| value.map_or_else(|| "--".into(), |v| format!("{v:.2}"));
        let val = |value: Option<u64>| value.map_or_else(|| "--".into(), |v| v.to_string());
        let memory = gpu
            .mode_bytes()
            .map_or_else(|| "--".into(), |bytes| format!("{:.1}", mib(bytes)));
        vec![
            format!("COLIBRI / {} source / {} trees", if native { "DNA native" } else { s.mode.label() }, s.count),
            format!(
                "{:5.1} FPS  {:5.2} ms  CPU prep {} ms",
                1000.0 / self.average_frame_ms,
                self.average_frame_ms,
                ms(cpu.map(|t| t.cpu_ms))
            ),
            format!(
                "GPU PROC4 compute {}  composite {} ms",
                ms(times.map(|t| t.compute)),
                ms(times.map(|t| t.composite))
            ),
            format!(
                "Visible trees {}   {} {}",
                val(cpu.map(|t| t.visible_trees as u64)),
                if native { "visible domains" } else { "selected blocks" },
                val(cpu.map(|t| t.blocks))
            ),
            format!(
                "{} {}   {}",
                if native && std::env::var("IGOR_DNA_INVERSE").as_deref()==Ok("1") && std::env::var("IGOR_DNA_STRAIGHT").as_deref()==Ok("1") { "GPU pixel tests" } else if native { "GPU generated sites" } else { "Selected samples" },
                val(cpu.map(|t| t.points)),
                if native { format!("hard cap {}", if s.point_budget()==0 {4_000_000} else {s.point_budget().min(16_000_000)}) } else { format!("budget {}",s.point_budget()) }
            ),
            format!(
                "GPU {} MiB   descriptors {} KiB",
                memory,
                val(gpu.source_bytes().map(|(n, _)| n / 1024))
            ),
            format!(
                "LOD {}  Sun {}  Radius {} px  Smooth {}",
                on(s.lod),
                on(s.shadows),
                val(cpu.map(|t| t.radius as u64)),
                cpu.map_or("--", |t| on(t.smooth))
            ),
            format!("Source setup {} ms", ms(cpu.map(|t| t.setup_ms))),
            "1-5 Trees | Tab Point source | L LOD | H Shadows".into(),
            ",/. Budget    F1 Overview    F2 Bark".into(),
            "WASD/QE Fly  RMB/Arrows Look  Shift Boost  Wheel Dolly".into(),
        ]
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
        ctx.gpu.render(&frame.texture, self.camera, self.settings)?;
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
    settings.mode = options.mode.unwrap_or(Mode::Dna);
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
    };
    events.run_app(&mut demo)?;
    demo.error.map_or(Ok(()), |error| Err(failure(error)))
}
