mod benchmark;
mod renderer;
mod scene;

use std::sync::Arc;

use benchmark::Benchmark;
use renderer::{FrameStatus, Viewport};
use scene::{FIXTURE, Scene, View, read_glb};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

const TITLE: &str = "ibisOffice wgpu viewport";

struct Gpu {
    surface: wgpu::Surface<'static>,
    viewport: Viewport,
    backend: wgpu::Backend,
}

type InitResult = Result<Box<Gpu>, String>;

#[derive(Default)]
struct App {
    window: Option<Arc<Window>>,
    gpu: Option<Box<Gpu>>,
    view: View,
    cursor: Option<PhysicalPosition<f64>>,
    pressed: Option<PhysicalPosition<f64>>,
    dragging: bool,
    scene: Arc<Scene>,
    triangles: usize,
    benchmark: Option<Benchmark>,
    #[cfg(target_arch = "wasm32")]
    proxy: Option<winit::event_loop::EventLoopProxy<InitResult>>,
}

#[cfg(target_arch = "wasm32")]
fn canvas() -> web_sys::HtmlCanvasElement {
    use wasm_bindgen::JsCast;
    web_sys::window()
        .unwrap()
        .document()
        .unwrap()
        .get_element_by_id("viewport")
        .unwrap()
        .dyn_into()
        .unwrap()
}

fn set_status(window: &Window, status: &str) {
    window.set_title(&format!("{TITLE} | {status}"));
    #[cfg(target_arch = "wasm32")]
    web_sys::window()
        .unwrap()
        .document()
        .unwrap()
        .get_element_by_id("status")
        .unwrap()
        .set_text_content(Some(status));
}

impl App {
    fn new(scene: Scene, benchmark: bool) -> Self {
        Self {
            triangles: scene.vertices.len() / 3,
            scene: Arc::new(scene),
            benchmark: benchmark.then(Benchmark::default),
            ..Self::default()
        }
    }

    fn update_status(&self) {
        if let (Some(window), Some(gpu)) = (&self.window, &self.gpu) {
            let section = match self.view.section {
                Some(x) => format!("Section X = {x:.2}"),
                None => "Section off".to_string(),
            };
            set_status(
                window,
                &format!(
                    "{:?} | {} triangles | {section}",
                    gpu.backend, self.triangles
                ),
            );
        }
    }

    fn update_selection(&self, window: &Window) {
        let part = self.view.selected.and_then(|id| self.scene.parts.get(&id));
        let text = match part {
            Some(part) => {
                let mut text = format!(
                    "{} #{}
GlobalId: {}",
                    part.kind, part.express_id, part.global_id
                );
                for (label, value) in [
                    ("Name", &part.name),
                    ("Tag", &part.tag),
                    ("Description", &part.description),
                    ("Object type", &part.object_type),
                ] {
                    if !value.is_empty() {
                        text.push_str(&format!(
                            "
{label}: {value}"
                        ));
                    }
                }
                text
            }
            None if self.scene.parts.is_empty() => String::new(),
            None => "No IFC part selected.".into(),
        };
        #[cfg(target_arch = "wasm32")]
        {
            let _ = window;
            web_sys::window()
                .unwrap()
                .document()
                .unwrap()
                .get_element_by_id("selection")
                .unwrap()
                .set_text_content(Some(&text));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(part) = part {
            window.set_title(&format!(
                "{TITLE} | {} #{} | {}",
                part.kind, part.express_id, part.global_id
            ));
            eprintln!("{text}");
        }
    }
}

impl ApplicationHandler<InitResult> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = Window::default_attributes().with_title(TITLE);
        #[cfg(not(target_arch = "wasm32"))]
        let attributes = attributes.with_inner_size(winit::dpi::LogicalSize::new(800, 520));
        #[cfg(target_arch = "wasm32")]
        let attributes = {
            use winit::platform::web::WindowAttributesExtWebSys;
            attributes.with_canvas(Some(canvas()))
        };
        let window = Arc::new(
            event_loop
                .create_window(attributes)
                .expect("create viewport"),
        );
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle_from_env(
                Box::new(event_loop.owned_display_handle()),
            ));
        let surface_target = window.clone();
        self.window = Some(window);
        let scene = self.scene.clone();
        let init = async move {
            let surface = instance
                .create_surface(surface_target)
                .map_err(|error| error.to_string())?;
            let (viewport, backend) = Viewport::new(&instance, &surface, &scene.vertices).await?;
            Ok(Box::new(Gpu {
                surface,
                viewport,
                backend,
            }))
        };
        #[cfg(not(target_arch = "wasm32"))]
        self.user_event(event_loop, pollster::block_on(init));
        #[cfg(target_arch = "wasm32")]
        {
            let proxy = self.proxy.as_ref().expect("Web event loop proxy").clone();
            wasm_bindgen_futures::spawn_local(async move {
                let _ = proxy.send_event(init.await);
            });
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, result: InitResult) {
        let window = self.window.as_ref().expect("viewport window");
        match result {
            Ok(gpu) => {
                #[cfg(not(target_arch = "wasm32"))]
                eprintln!("{TITLE} | {:?} | {} triangles", gpu.backend, self.triangles);
                self.gpu = Some(gpu);
                self.update_status();
                self.update_selection(window);
                window.request_redraw();
            }
            Err(error) => {
                set_status(window, &error);
                eprintln!("{error}");
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(window) = self.window.as_ref().filter(|window| window.id() == id) else {
            return;
        };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(_) | WindowEvent::Occluded(false) => window.request_redraw(),
            WindowEvent::RedrawRequested => {
                if let Some(gpu) = &mut self.gpu {
                    let size = window.inner_size();
                    let started = self.benchmark.as_ref().map(|benchmark| {
                        benchmark.advance(&mut self.view);
                        benchmark::now()
                    });
                    match gpu
                        .viewport
                        .draw(&gpu.surface, size.width, size.height, &self.view)
                    {
                        Ok(FrameStatus::Presented) => {
                            if let Some((benchmark, started)) = self.benchmark.as_mut().zip(started)
                            {
                                if let Some(result) = benchmark.presented(started) {
                                    let result = format!(
                                        "{:?} | {} triangles | {}x{} | {result}",
                                        gpu.backend, self.triangles, size.width, size.height
                                    );
                                    set_status(window, &result);
                                    self.benchmark = None;
                                    #[cfg(not(target_arch = "wasm32"))]
                                    {
                                        eprintln!("{result}");
                                        event_loop.exit();
                                    }
                                } else {
                                    window.request_redraw();
                                }
                            }
                        }
                        Ok(FrameStatus::Retry) => window.request_redraw(),
                        Ok(FrameStatus::Skipped) => {
                            if self.benchmark.is_some() && size.width > 0 && size.height > 0 {
                                window.request_redraw();
                            }
                        }
                        Err(error) => set_status(window, error),
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let previous = self.cursor.replace(position);
                if let Some(start) = self.pressed {
                    let scale = window.scale_factor();
                    if self.dragging {
                        let previous = previous.unwrap_or(start);
                        self.view.orbit(
                            (position.x - previous.x) / scale,
                            (position.y - previous.y) / scale,
                        );
                        window.request_redraw();
                    } else if (position.x - start.x).hypot(position.y - start.y) > 4.0 * scale {
                        self.dragging = true;
                        self.view.orbit(
                            (position.x - start.x) / scale,
                            (position.y - start.y) / scale,
                        );
                        window.request_redraw();
                    }
                }
            }
            WindowEvent::Focused(false) | WindowEvent::CursorLeft { .. } => {
                self.cursor = None;
                self.pressed = None;
                self.dragging = false;
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                if state.is_pressed() {
                    self.pressed = self.cursor;
                } else {
                    if let Some(position) = self.cursor
                        && self.pressed.take().is_some()
                        && !self.dragging
                        && self.benchmark.is_none()
                    {
                        let size = window.inner_size();
                        if size.width > 0 && size.height > 0 {
                            let x = 2.0 * (position.x / f64::from(size.width)) as f32 - 1.0;
                            let y = 1.0 - 2.0 * (position.y / f64::from(size.height)) as f32;
                            self.view.selected = self.scene.pick(
                                &self.view,
                                x,
                                y,
                                size.width as f32 / size.height as f32,
                            );
                            self.update_status();
                            self.update_selection(window);
                            window.request_redraw();
                        }
                    }
                    self.pressed = None;
                    self.dragging = false;
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let steps = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(pixels) => {
                        (pixels.y / window.scale_factor() / 45.0) as f32
                    }
                };
                self.view.zoom(steps);
                window.request_redraw();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let section = self.view.section.unwrap_or_default();
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::KeyC) if !event.repeat => {
                        self.view.section = self.view.section.is_none().then_some(0.0);
                    }
                    PhysicalKey::Code(KeyCode::BracketLeft) => {
                        self.view.section = Some((section - 0.1).max(-1.2))
                    }
                    PhysicalKey::Code(KeyCode::BracketRight) => {
                        self.view.section = Some((section + 0.1).min(1.2))
                    }
                    PhysicalKey::Code(KeyCode::KeyR) => self.view = View::default(),
                    _ => return,
                }
                self.update_status();
                self.update_selection(window);
                window.request_redraw();
            }
            _ => {}
        }
    }
}

fn event_loop() -> EventLoop<InitResult> {
    EventLoop::<InitResult>::with_user_event()
        .build()
        .expect("create event loop")
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), String> {
    use std::io::Read;
    let mut model = None;
    let mut benchmark = false;
    for argument in std::env::args_os().skip(1) {
        if argument == "--benchmark" {
            benchmark = true;
        } else if model.is_none() {
            model = Some(argument);
        } else {
            return Err("Usage: ibis-wgpu-viewport [--benchmark] [model.glb]".into());
        }
    }
    let scene = match model {
        Some(path) => {
            let file = std::fs::File::open(&path).map_err(|error| format!("{path:?}: {error}"))?;
            let mut bytes = Vec::new();
            file.take(scene::MAX_GLB_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|error| error.to_string())?;
            read_glb(&bytes)?
        }
        None => read_glb(FIXTURE)?,
    };
    event_loop()
        .run_app(&mut App::new(scene, benchmark))
        .map_err(|error| error.to_string())
}

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn start(model: Option<Vec<u8>>, benchmark: bool) -> Result<(), wasm_bindgen::JsValue> {
    use winit::platform::web::EventLoopExtWebSys;
    let scene = read_glb(model.as_deref().unwrap_or(FIXTURE))
        .map_err(|error| wasm_bindgen::JsValue::from_str(&error))?;
    let event_loop = event_loop();
    let proxy = Some(event_loop.create_proxy());
    event_loop.spawn_app(App {
        proxy,
        ..App::new(scene, benchmark)
    });
    Ok(())
}
