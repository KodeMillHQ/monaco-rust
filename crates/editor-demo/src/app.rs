//! The window: winit events in, wgpu frames out.

use crate::keys::{mods_from, translate};
use crate::session::Session;
use editor_gpu::GpuRenderer;
use editor_view::{InputEvent, Mods, MouseButton};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Ime, MouseButton as WMouse, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::ModifiersState;
use winit::window::{Window, WindowId};

struct Gfx {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: GpuRenderer,
}

pub struct App {
    session: Session,
    gfx: Option<Gfx>,
    mods: ModifiersState,
    cursor: (f32, f32),
    last_title: String,
    error: Option<String>,
}

pub fn run(session: Session) -> Result<(), String> {
    let event_loop = EventLoop::new().map_err(|e| format!("cannot create the event loop: {e}"))?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = App { session, gfx: None, mods: ModifiersState::empty(), cursor: (0.0, 0.0), last_title: String::new(), error: None };
    event_loop.run_app(&mut app).map_err(|e| format!("event loop: {e}"))?;
    app.session.shutdown();
    app.error.map_or(Ok(()), Err)
}

fn init_gfx(el: &ActiveEventLoop) -> Result<Gfx, String> {
    let attrs = Window::default_attributes().with_title("Kodemill Editor").with_inner_size(LogicalSize::new(1200.0, 800.0));
    let window = Arc::new(el.create_window(attrs).map_err(|e| format!("cannot create the window: {e}"))?);
    window.set_ime_allowed(true);
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let surface = instance.create_surface(window.clone()).map_err(|e| format!("cannot create the surface: {e}"))?;
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { compatible_surface: Some(&surface), ..Default::default() }))
        .map_err(|e| format!("no suitable GPU adapter: {e}"))?;
    let info = adapter.get_info();
    eprintln!("editor-demo: GPU adapter {} ({:?}, {:?})", info.name, info.backend, info.device_type);
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).map_err(|e| format!("cannot open the GPU device: {e}"))?;
    let size = window.inner_size();
    let mut config = surface.get_default_config(&adapter, size.width.max(1), size.height.max(1)).ok_or("the surface is not supported by the adapter")?;
    // Prefer a plain (non-sRGB) format: the editor's colors are already display-referred.
    if let Some(f) = surface.get_capabilities(&adapter).formats.into_iter().find(|f| *f == f.remove_srgb_suffix()) {
        config.format = f;
    }
    surface.configure(&device, &config);
    let renderer = GpuRenderer::new(&device, &queue, config.format);
    Ok(Gfx { window, surface, device, queue, config, renderer })
}

impl App {
    fn redraw(&self) {
        if let Some(g) = &self.gfx {
            g.window.request_redraw();
        }
    }

    fn after_input(&mut self) {
        self.redraw();
    }

    fn render(&mut self) {
        let Some(g) = self.gfx.as_mut() else { return };
        let frame = self.session.paint();
        let tex = match g.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) => t,
            wgpu::CurrentSurfaceTexture::Suboptimal(t) => {
                g.surface.configure(&g.device, &g.config);
                t
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                g.surface.configure(&g.device, &g.config);
                g.window.request_redraw();
                return;
            }
            _ => return,
        };
        let view = tex.texture.create_view(&wgpu::TextureViewDescriptor::default());
        g.renderer.render(&g.device, &g.queue, &frame, self.session.glyphs(), &view);
        g.window.pre_present_notify();
        g.queue.present(tex);
        if let Some((x, y, w, h)) = self.session.caret_rect() {
            g.window.set_ime_cursor_area(PhysicalPosition::new(x as f64, y as f64), PhysicalSize::new(w as f64, h as f64));
        }
        let title = self.session.title();
        if title != self.last_title {
            g.window.set_title(&title);
            self.last_title = title;
        }
    }

    fn resize(&mut self, size: PhysicalSize<u32>) {
        let Some(g) = self.gfx.as_mut() else { return };
        g.config.width = size.width.max(1);
        g.config.height = size.height.max(1);
        g.surface.configure(&g.device, &g.config);
        self.session.set_size(g.config.width as f32, g.config.height as f32);
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        match init_gfx(el) {
            Ok(g) => {
                let scale = g.window.scale_factor() as f32;
                let size = g.window.inner_size();
                self.session.set_scale(scale);
                self.session.set_size(size.width as f32, size.height as f32);
                self.gfx = Some(g);
                self.redraw();
            }
            Err(e) => {
                self.error = Some(e);
                el.exit();
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let mods = mods_from(self.mods);
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(size) => {
                self.resize(size);
                self.redraw();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.session.set_scale(scale_factor as f32);
                self.redraw();
            }
            WindowEvent::RedrawRequested => self.render(),
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::Focused(f) => {
                self.session.focus(f);
                self.after_input();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if let Some(ev) = translate(&event, mods) {
                    self.session.input(ev);
                    self.after_input();
                }
            }
            WindowEvent::Ime(Ime::Preedit(text, _)) => {
                self.session.input(InputEvent::Preedit(text));
                self.after_input();
            }
            WindowEvent::Ime(Ime::Commit(text)) => {
                self.session.input(InputEvent::Preedit(String::new()));
                self.session.input(InputEvent::Text(text));
                self.after_input();
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = (position.x as f32, position.y as f32);
                self.session.input(InputEvent::MouseMove { x: self.cursor.0, y: self.cursor.1, mods });
                self.after_input();
            }
            WindowEvent::CursorLeft { .. } => {
                self.session.input(InputEvent::MouseLeave);
                self.after_input();
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let b = match button {
                    WMouse::Left => MouseButton::Left,
                    WMouse::Middle => MouseButton::Middle,
                    WMouse::Right => MouseButton::Right,
                    _ => return,
                };
                let (x, y) = self.cursor;
                self.session.input(match state {
                    ElementState::Pressed => InputEvent::MouseDown { x, y, button: b, mods },
                    ElementState::Released => InputEvent::MouseUp { x, y, button: b },
                });
                self.after_input();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let line = self.session.line_height();
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (-x * line * 3.0, -y * line * 3.0),
                    MouseScrollDelta::PixelDelta(p) => (-p.x as f32, -p.y as f32),
                };
                self.session.input(InputEvent::Wheel { dx, dy, mods: Mods { ctrl: mods.ctrl, shift: mods.shift, alt: mods.alt } });
                self.after_input();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let tick = self.session.tick(Instant::now());
        if tick.redraw {
            self.redraw();
        }
        el.set_control_flow(if tick.wake_soon { ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(50)) } else { ControlFlow::Wait });
    }
}
