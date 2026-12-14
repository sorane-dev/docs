// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use gpui_kit::component::input::TextareaState;
use gpui_kit::*;
use ibis_doc_model::{
    Command, EmuRect, MediaFormat, MediaId, Picture, ShapeId, ShapeKind, SlideId,
};

use crate::ext::*;
use crate::shell::{
    chrome,
    editor::BaseEditor,
    mermaid_dialog::{
        MERMAID_MARKER, mermaid_source_dialog, new_mermaid_textarea, render_mermaid_svg,
    },
};

pub(crate) struct MermaidEdit {
    slide: SlideId,
    shape: ShapeId,
    media: MediaId,
    original: String,
    pub(crate) input: Entity<TextareaState>,
    error: Option<&'static str>,
}

#[ibis_office_macros::editor_ext(MermaidPanel)]
impl BaseEditor {
    fn mermaid_picture(&self, slide: SlideId, shape: ShapeId) -> Option<(&Picture, EmuRect, &str)> {
        let slide = self.presentation().slide(slide)?;
        let object = slide.shape(shape)?;
        let ShapeKind::Picture(picture) = &object.kind else {
            return None;
        };
        let alt = slide
            .shape_alt_texts
            .get(&shape)
            .unwrap_or(&picture.alt_text);
        if alt.title != MERMAID_MARKER
            || self.presentation().media(picture.media)?.format != MediaFormat::Svg
        {
            return None;
        }
        Some((picture, object.frame, &alt.description))
    }

    pub(crate) fn selected_mermaid_picture(&self) -> Option<(SlideId, ShapeId)> {
        let shapes = self.selected_shapes();
        let [shape] = shapes.as_slice() else {
            return None;
        };
        let slide = self.slide().id;
        self.mermaid_picture(slide, shape.id)?;
        Some((slide, shape.id))
    }

    pub(crate) fn open_pptx_mermaid_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_pptx_mark_as_final() || self.is_pptx_read_only_blocked() {
            return;
        }
        let Some((slide, shape)) = self.selected_mermaid_picture() else {
            return;
        };
        let Some((picture, _, source)) = self.mermaid_picture(slide, shape) else {
            return;
        };
        let media = picture.media;
        let original = source.to_string();
        let input = new_mermaid_textarea(&original, window, cx);
        if let Some(state) = self.pptx_mut() {
            state.mermaid_edit = Some(MermaidEdit {
                slide,
                shape,
                media,
                original,
                input,
                error: None,
            });
            self.sidebar_open = true;
        }
        cx.notify();
    }

    pub(crate) fn apply_pptx_mermaid_source(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_pptx_mermaid_source_ready(window, cx);
    }

    fn apply_pptx_mermaid_source_ready(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.pptx().and_then(|state| state.mermaid_edit.as_ref()) else {
            return;
        };
        let (slide, shape) = (edit.slide, edit.shape);
        let source = edit.input.read(cx).value().to_string();
        let current = self
            .mermaid_picture(slide, shape)
            .filter(|(picture, _, original)| {
                picture.media == edit.media && *original == edit.original
            });
        let error = if current.is_none() {
            "docx.picture.mermaid-source.stale"
        } else {
            match self.replace_pptx_mermaid_picture(slide, shape, source, cx) {
                Ok(()) => {
                    self.close_dialog(window, cx);
                    return;
                }
                Err(error) => error,
            }
        };
        if let Some(edit) = self
            .pptx_mut()
            .and_then(|state| state.mermaid_edit.as_mut())
        {
            edit.error = Some(error);
        }
        cx.notify();
    }

    pub(crate) fn ai_selected_mermaid_source(&self) -> Option<(SlideId, ShapeId, MediaId, String)> {
        let (slide, shape) = self.selected_mermaid_picture()?;
        let (picture, _, source) = self.mermaid_picture(slide, shape)?;
        Some((slide, shape, picture.media, source.to_owned()))
    }

    pub(crate) fn replace_pptx_mermaid_picture(&mut self, slide: SlideId, shape: ShapeId, source: String, cx: &mut Context<Self>) -> Result<(), &'static str> {
        let (picture, frame, original) = self.mermaid_picture(slide, shape).ok_or("docx.picture.mermaid-source.stale")?;
        if source == original {
            return Ok(());
        }
        let (bytes, width_px, height_px) = render_mermaid_svg(&source)?;
        if frame.width <= 0 || frame.height <= 0 {
            return Err("docx.picture.mermaid-source.invalid");
        }
        let mut picture = picture.clone();
        // Keep the diagram inside its current frame and keep the rotation center.
        let scale = (frame.width as f64 / f64::from(width_px)).min(frame.height as f64 / f64::from(height_px));
        let width = (f64::from(width_px) * scale).round().max(1.) as i64;
        let height = (f64::from(height_px) * scale).round().max(1.) as i64;
        let updated = EmuRect::new(frame.x + (frame.width - width) / 2, frame.y + (frame.height - height) / 2, width, height);
        let media = self.document.ids().add_media(MediaFormat::Svg, bytes.clone());
        self.resources.add_picture(media, MediaFormat::Svg, &bytes);
        picture.media = media;
        let alt_text = ibis_doc_model::AltText { title: MERMAID_MARKER.into(), description: source };
        self.run(vec![
            Command::SetShapeKind { slide, shape, kind: Box::new(ShapeKind::Picture(picture)) },
            Command::SetShapeAltText { slide, shape, alt_text },
            Command::SetFrame { slide, frames: vec![(shape, updated)], with_attached: false },
        ], cx);
        if self.mermaid_picture(slide, shape).is_some_and(|(picture, _, _)| picture.media == media) {
            Ok(())
        } else {
            Err("docx.picture.mermaid-source.rejected")
        }
    }

    pub(crate) fn pptx_mermaid_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<chrome::SidebarPanel> {
        let edit = self.pptx()?.mermaid_edit.as_ref()?;
        Some(mermaid_source_dialog(
            &edit.input,
            edit.error,
            |editor, window, cx| editor.apply_pptx_mermaid_source(window, cx),
            cx,
        ))
    }
}
