use std::{rc::Rc, sync::Arc, time::Instant};

use gpui::{
    App, AppContext, Application, Bounds, Context, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, Point, Render, RenderImage, StatefulInteractiveElement, Styled, Window,
    WindowBounds, WindowOptions, canvas, div, px, rgb, size,
};
use gpui_macos::MacPlatform;
use ibis_wgpu_viewport::{
    renderer::Offscreen,
    scene::{FIXTURE, MAX_GLB_BYTES, Scene, View, read_glb},
};

const TITLE: &str = "wgpu in GPUI";
const WARMUP: usize = 30;
const SAMPLES: usize = 120;

#[derive(Default)]
struct Benchmark {
    frame: usize,
    previous: Option<Instant>,
    samples: Vec<[f64; 3]>,
}

impl Benchmark {
    fn frame(
        &mut self,
        started: Instant,
        pixels_ready: Instant,
        queued: Instant,
        size: (u32, u32),
    ) {
        let previous = self.previous.replace(started);
        self.frame += 1;
        if self.frame <= WARMUP {
            return;
        }
        self.samples.push([
            (started - previous.expect("warmup includes earlier frames")).as_secs_f64() * 1000.0,
            (pixels_ready - started).as_secs_f64() * 1000.0,
            (queued - pixels_ready).as_secs_f64() * 1000.0,
        ]);
        if self.samples.len() == SAMPLES {
            println!(
                "GPUI {}x{} physical pixels, {SAMPLES} frames",
                size.0, size.1
            );
            for (column, label) in [
                "frame interval",
                "render + readback",
                "image + atlas enqueue",
            ]
            .iter()
            .enumerate()
            {
                let mut values: Vec<_> = self.samples.iter().map(|sample| sample[column]).collect();
                values.sort_by(f64::total_cmp);
                println!(
                    "{label}: p50={:.2} ms p95={:.2} ms",
                    values[59], values[113]
                );
            }
        }
    }
}

struct Preview {
    scene: Scene,
    gpu: Offscreen,
    view: View,
    bounds: Bounds<Pixels>,
    image: Option<Arc<RenderImage>>,
    image_size: (u32, u32),
    changed: bool,
    popup: bool,
    drag: Option<(Point<Pixels>, bool)>,
    benchmark: Option<Benchmark>,
}

impl Preview {
    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window) {
        self.bounds = bounds;
        let scale = window.scale_factor();
        let dimensions = (
            (f32::from(bounds.size.width) * scale).round() as u32,
            (f32::from(bounds.size.height) * scale).round() as u32,
        );
        if dimensions.0 == 0 || dimensions.1 == 0 {
            return;
        }
        let benchmarking = self
            .benchmark
            .as_ref()
            .is_some_and(|benchmark| benchmark.samples.len() < SAMPLES);
        if benchmarking {
            let frame = self.benchmark.as_ref().unwrap().frame;
            self.view.orbit(5.0, 0.0);
            self.view.section =
                (frame >= WARMUP + SAMPLES / 2).then(|| (frame as f32 * 0.1).sin() * 0.5);
        }
        let started = Instant::now();
        let mut pixels_ready = started;
        if self.changed || benchmarking || self.image_size != dimensions {
            match self.gpu.read_bgra(dimensions.0, dimensions.1, &self.view) {
                Ok(pixels) => {
                    pixels_ready = Instant::now();
                    let buffer = image::RgbaImage::from_raw(dimensions.0, dimensions.1, pixels)
                        .expect("offscreen BGRA dimensions");
                    let frames = smallvec::smallvec![image::Frame::new(buffer)];
                    if let Some(old) = self.image.replace(Arc::new(RenderImage::new(frames))) {
                        window
                            .drop_image(old)
                            .expect("remove previous GPUI atlas entry");
                    }
                    if self.image_size != dimensions {
                        println!("viewport {}x{}, scale {scale}", dimensions.0, dimensions.1);
                    }
                    self.image_size = dimensions;
                    self.changed = false;
                }
                Err(error) => {
                    eprintln!("Offscreen render: {error}");
                    self.benchmark = None;
                }
            }
        }
        if let Some(image) = &self.image {
            window
                .paint_image(bounds, bounds, Default::default(), image.clone(), 0, false)
                .expect("paint GPUI image");
        }
        if let Some(benchmark) = &mut self.benchmark
            && benchmarking
        {
            benchmark.frame(started, pixels_ready, Instant::now(), dimensions);
            if benchmark.samples.len() < SAMPLES {
                window.on_next_frame(|window, _| window.refresh());
            }
        }
    }

    fn select(&mut self, position: Point<Pixels>) {
        let width: f32 = self.bounds.size.width.into();
        let height: f32 = self.bounds.size.height.into();
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let relative = position - self.bounds.origin;
        let x = f32::from(relative.x) / width * 2.0 - 1.0;
        let y = 1.0 - f32::from(relative.y) / height * 2.0;
        self.view.selected = self.scene.pick(&self.view, x, y, width / height);
        println!("Selection: {:?}", self.view.selected);
    }
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let preview = cx.entity();
        let viewport = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                preview.update(cx, |this, _| this.paint(bounds, window));
            },
        )
        .size_full();
        let label = if self.view.section.is_some() {
            "Section on"
        } else {
            "Section off"
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .text_color(rgb(0xffffff))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .px_3()
                    .h(px(40.0))
                    .flex_shrink_0()
                    .bg(rgb(0x242a35))
                    .child(
                        div()
                            .id("section")
                            .cursor_pointer()
                            .child(label)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.view.section = this.view.section.is_none().then_some(0.0);
                                this.changed = true;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("overlay")
                            .cursor_pointer()
                            .child("Toggle overlay")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.popup = !this.popup;
                                println!("Overlay: {}", this.popup);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .relative()
                    .id("viewport")
                    .flex_1()
                    .overflow_hidden()
                    .child(viewport)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui::MouseDownEvent, _, _| {
                            this.drag = Some((event.position, false));
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                        if let Some((previous, moved)) = &mut this.drag
                            && event.pressed_button == Some(MouseButton::Left)
                        {
                            let delta = event.position - *previous;
                            this.view
                                .orbit(f32::from(delta.x).into(), f32::from(delta.y).into());
                            *previous = event.position;
                            *moved = true;
                            this.changed = true;
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui::MouseUpEvent, _, cx| {
                            if let Some((_, false)) = this.drag.take() {
                                this.select(event.position);
                                this.changed = true;
                                cx.notify();
                            }
                        }),
                    )
                    .children(self.popup.then(|| {
                        div()
                            .absolute()
                            .left_4()
                            .top_4()
                            .w(px(176.0))
                            .p_3()
                            .bg(rgb(0x433657))
                            .id("popup")
                            .occlude()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child("GPUI overlay")
                    })),
            )
    }
}

fn main() -> Result<(), String> {
    use std::io::Read as _;
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    let benchmark = first.as_deref() == Some("--benchmark".as_ref());
    let path = if benchmark { args.next() } else { first };
    let bytes = path
        .map(|path| {
            let file = std::fs::File::open(path)?;
            let mut bytes = Vec::new();
            file.take(MAX_GLB_BYTES as u64 + 1)
                .read_to_end(&mut bytes)?;
            Ok::<_, std::io::Error>(bytes)
        })
        .transpose()
        .map_err(|error| error.to_string())?;
    let scene = read_glb(bytes.as_deref().unwrap_or(FIXTURE))?;
    let gpu = pollster::block_on(Offscreen::new(&scene.vertices))?;
    println!("{} triangles", scene.vertices.len() / 3);

    Application::with_platform(Rc::new(MacPlatform::new(false))).run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(800.0), px(560.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| {
                window.set_window_title(TITLE);
                cx.new(|_| Preview {
                    scene,
                    gpu,
                    view: View::default(),
                    bounds: Bounds::default(),
                    image: None,
                    image_size: (0, 0),
                    changed: true,
                    popup: false,
                    drag: None,
                    benchmark: benchmark.then(Benchmark::default),
                })
            },
        )
        .expect("open GPUI window");
        cx.activate(true);
    });
    Ok(())
}
