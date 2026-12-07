// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use gpui_kit::{App, AsyncApp};
use ibis_doc_model::{FlowRunKind, Presentation, Shape, ShapeKind, TextBody};
use wasm_bindgen::prelude::*;

use crate::render::math_view;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch, js_name = ibisOfficeMathFont)]
    fn fetch_math_font() -> Result<js_sys::Promise, JsValue>;
}

fn text_has_math(body: &TextBody) -> bool {
    body.paragraphs
        .iter()
        .any(|p| p.runs.iter().any(|run| run.style.math.is_some()))
}

fn shape_has_math(shape: &Shape) -> bool {
    shape.text_body().is_some_and(text_has_math)
        || matches!(&shape.kind, ShapeKind::Table(table) if table.rows.iter().any(|row| {
            row.cells.iter().any(|cell| text_has_math(&cell.text))
        }))
}

pub(crate) fn needed(model: &Presentation) -> bool {
    if math_view::web_font_loaded() {
        return false;
    }
    model.flow.as_deref().is_some_and(|doc| {
        ibis_doc_model::flow_command::all_paragraphs_everywhere(doc)
            .iter()
            .any(|para| {
                para.runs.iter().any(|run| match &run.kind {
                    FlowRunKind::Math { .. } => true,
                    FlowRunKind::Shape(shape) => shape_has_math(shape),
                    _ => false,
                })
            })
    }) || model
        .slides
        .iter()
        .flat_map(|slide| {
            slide
                .shapes
                .iter()
                .chain(&slide.backdrop)
                .chain(&slide.notes_shapes)
        })
        .chain(model.layouts.iter().flat_map(|layout| &layout.backdrop))
        .any(shape_has_math)
}

/// Await the bundled font before presenting a newly opened document with math.
pub(crate) async fn load(cx: &AsyncApp) {
    if math_view::web_font_loaded() {
        return;
    }
    let Ok(promise) = fetch_math_font() else {
        return;
    };
    let Ok(value) = wasm_bindgen_futures::JsFuture::from(promise).await else {
        return;
    };
    if !value.is_null() && !math_view::web_font_loaded() {
        let bytes = js_sys::Uint8Array::new(&value).to_vec();
        cx.update(|cx| {
            if math_view::register_web_font(cx, bytes) {
                cx.refresh_windows();
            }
        });
    }
}

/// Start loading for an equation inserted after a document is open.
pub(crate) fn request(cx: &mut App) {
    if !math_view::web_font_loaded() {
        cx.spawn(async move |cx: &mut AsyncApp| load(cx).await)
            .detach();
    }
}
