// SPDX-License-Identifier: AGPL-3.0-only

use std::{
    io::Read as _,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use gpui_kit::component::{ActiveTheme as _, button::Button, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ibis_wgpu_viewport::Offscreen;

use crate::editor::BaseEditor;
use crate::mobile_ifc_scene::{Camera, open_scene};

pub(crate) struct MobileIfc {
    path: PathBuf,
    editor: WeakEntity<BaseEditor>,
    renderer: Option<Arc<Mutex<Offscreen>>>,
    image: Option<Arc<RenderImage>>,
    status: SharedString,
    camera: Camera,
    drag: Option<Point<Pixels>>,
    requested: Option<(u32, u32, Camera)>,
    pending: bool,
    summary_allowed: bool,
}

impl BaseEditor {
    pub(crate) fn dismiss_mobile_ifc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(previous) = self.mobile_ifc.take() {
            previous.update(cx, |view, _| view.release_frame(window));
        }
    }

    pub(crate) fn open_mobile_ifc(
        &mut self,
        path: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ifc"))
        {
            return false;
        }
        self.dismiss_mobile_ifc(window, cx);
        let owner = cx.entity().downgrade();
        let summary_allowed = self.replaceable_by_open();
        self.mobile_ifc =
            Some(cx.new(|cx| MobileIfc::new(path.to_owned(), owner, summary_allowed, cx, window)));
        cx.notify();
        true
    }
}

impl MobileIfc {
    fn new(
        path: PathBuf,
        editor: WeakEntity<BaseEditor>,
        summary_allowed: bool,
        cx: &mut Context<Self>,
        window: &mut Window,
    ) -> Self {
        let source = path.clone();
        let work = cx.background_executor().spawn(async move {
            let mut bytes = Vec::new();
            std::fs::File::open(source)
                .and_then(|file| file.take(16 * 1024 * 1024 + 1).read_to_end(&mut bytes))
                .map_err(|err| err.to_string())?;
            open_scene(&bytes)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, _, cx| {
                match result {
                    Ok((renderer, parts, omitted)) => {
                        this.renderer = Some(Arc::new(Mutex::new(renderer)));
                        this.status = if omitted == 0 {
                            format!("押し出し形状 · {parts} 部材")
                        } else {
                            format!("押し出し形状 · {parts} 部材 · 未対応 {omitted}")
                        }
                        .into();
                    }
                    Err(err) => this.status = format!("3D プレビューを開けません · {err}").into(),
                }
                cx.notify();
            });
        })
        .detach();
        Self {
            path,
            editor,
            renderer: None,
            image: None,
            status: "IFC を読み込み中…".into(),
            camera: Camera::default(),
            drag: None,
            requested: None,
            pending: false,
            summary_allowed,
        }
    }

    fn request_frame(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(renderer) = self.renderer.clone() else {
            return;
        };
        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        if self.pending || w <= 0.0 || h <= 0.0 {
            return;
        }
        let scale = (1024.0 / w.max(h)).min(window.scale_factor());
        let (width, height) = (
            (w * scale).round().max(1.0) as u32,
            (h * scale).round().max(1.0) as u32,
        );
        let request = (width, height, self.camera);
        if self.requested == Some(request) {
            return;
        }
        self.requested = Some(request);
        self.pending = true;
        let matrix = self.camera.matrix(width as f32 / height as f32);
        let work = cx.background_executor().spawn(async move {
            renderer
                .lock()
                .map_err(|err| err.to_string())?
                .draw(width, height, matrix)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.pending = false;
                match result {
                    Ok(pixels) => {
                        let buffer = image::RgbaImage::from_raw(width, height, pixels)
                            .expect("BGRA viewport frame");
                        if let Some(old) = this
                            .image
                            .replace(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
                        {
                            let _ = window.drop_image(old);
                        }
                    }
                    Err(error) => {
                        this.renderer = None;
                        this.status = format!("描画できません · {error}").into();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn release_frame(&mut self, window: &mut Window) {
        if let Some(frame) = self.image.take() {
            let _ = window.drop_image(frame);
        }
    }

    fn close(&mut self, summary: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.release_frame(window);
        let path = self.path.clone();
        let _ = self.editor.update(cx, |editor, cx| {
            editor.mobile_ifc = None;
            if summary && editor.replaceable_by_open() {
                let source = path.clone();
                editor.open_read(
                    path,
                    move || crate::read_file::read_file(&source),
                    None,
                    window,
                    cx,
                );
            }
            cx.notify();
        });
    }

    fn move_camera(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(previous) = self.drag.replace(position) {
            let delta = position - previous;
            self.camera.orbit(f32::from(delta.x), f32::from(delta.y));
            cx.notify();
        }
    }
}

impl Render for MobileIfc {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let this = cx.entity().downgrade();
        let frame = self.image.clone();
        let paint = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                if let Some(frame) = frame {
                    let _ = window.paint_image(bounds, bounds, Default::default(), frame, 0, false);
                }
                let _ = this.update(cx, |view, cx| view.request_frame(bounds, window, cx));
                let drag = this.clone();
                window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || !bounds.contains(&event.start_position) {
                        return;
                    }
                    let _ = drag.update(cx, |view, cx| match event.phase {
                        TouchPhase::Started => {
                            view.drag = Some(event.start_position);
                            window.prevent_default();
                        }
                        TouchPhase::Moved => view.move_camera(event.position, cx),
                        _ => view.drag = None,
                    });
                });
                window.on_mouse_event(move |event: &PinchEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture
                        || !bounds.contains(&event.position)
                        || !event.delta.is_finite()
                    {
                        return;
                    }
                    let _ = this.update(cx, |view, cx| {
                        view.camera.distance =
                            (view.camera.distance * (-event.delta).exp()).clamp(1.7, 12.0);
                        cx.notify();
                    });
                });
            },
        )
        .size_full();
        let safe = crate::safe_area::current();
        v_flex()
            .size_full()
            .pl(px(safe[0]))
            .pt(px(safe[1]))
            .pr(px(safe[2]))
            .pb(px(safe[3]))
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                h_flex()
                    .h(px(48.))
                    .gap_2()
                    .px_2()
                    .items_center()
                    .child(
                        Button::new("ifc-back").label("戻る").on_click(
                            cx.listener(|view, _, window, cx| view.close(false, window, cx)),
                        ),
                    )
                    .child(
                        div().flex_1().min_w_0().truncate().child(
                            self.path
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned(),
                        ),
                    )
                    .when(self.summary_allowed, |bar| {
                        bar.child(Button::new("ifc-summary").label("概要").on_click(
                            cx.listener(|view, _, window, cx| view.close(true, window, cx)),
                        ))
                    })
                    .child(
                        Button::new("ifc-reset")
                            .label("視点を戻す")
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.camera.reset();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .id("ifc-viewport")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .bg(rgb(0x2c3649))
                    .child(paint)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, event: &MouseDownEvent, _, _| {
                            view.drag = Some(event.position)
                        }),
                    )
                    .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
                        if event.pressed_button == Some(MouseButton::Left) {
                            view.move_camera(event.position, cx);
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, _, _, _| view.drag = None),
                    ),
            )
            .child(div().px_3().py_2().child(self.status.clone()))
    }
}
