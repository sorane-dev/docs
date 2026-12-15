// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

impl BaseEditor {
    pub(super) fn execute_pptx_tool(
        call: &ToolCall,
        turn: &mut AssistantTurn,
    ) -> (String, Option<Command>, String) {
        let name = call.function.name.as_str();
        let args = call.function.arguments.as_str();
        match name {
            "select_slide" => {
                let parsed: Result<SlideIndexRequiredArg, _> = serde_json::from_str(args);
                match parsed
                    .map_err(|e| format!("invalid arguments: {e}"))
                    .and_then(|a| {
                        Self::resolve_pptx_slide_id(turn, Some(a.slide_index))
                            .map(|id| (a.slide_index, id))
                    }) {
                    Err(e) => (
                        json!({ "error": e }).to_string(),
                        None,
                        format!("✗ select_slide: {e}"),
                    ),
                    Ok((idx, slide_id)) => {
                        turn.active = slide_id;
                        turn.selection = None;
                        turn.navigate = true;
                        (
                            json!({ "ok": true, "slide_index": idx }).to_string(),
                            None,
                            format!("✓ select_slide ({idx})"),
                        )
                    }
                }
            }
            "duplicate_slide" => {
                let parsed: Result<SlideIndexOptionalArg, _> = if args.trim().is_empty() {
                    Ok(SlideIndexOptionalArg { slide_index: None })
                } else {
                    serde_json::from_str(args)
                };
                match parsed
                    .map_err(|e| format!("invalid arguments: {e}"))
                    .and_then(|a| Self::resolve_pptx_slide_id(turn, a.slide_index))
                {
                    Err(e) => (
                        json!({ "error": e }).to_string(),
                        None,
                        format!("✗ duplicate_slide: {e}"),
                    ),
                    Ok(src_id) => {
                        let copy_id = turn.draft.ids().new_slide_id();
                        let Some(copy) = turn.draft.presentation().duplicate_slide(src_id, copy_id)
                        else {
                            return (
                                json!({ "error": "failed to duplicate slide" }).to_string(),
                                None,
                                "✗ duplicate_slide: failed".to_string(),
                            );
                        };
                        let index = turn.draft
                            .presentation()
                            .slide_index(src_id)
                            .map_or(turn.draft.presentation().slides.len(), |i| i + 1);
                        turn.active = copy_id;
                        turn.selection = None;
                        turn.navigate = true;
                        (
                            json!({ "ok": true, "slide_index": index + 1 }).to_string(),
                            Some(Command::InsertSlide { index, slide: copy }),
                            format!("✓ duplicate_slide (slide {})", index + 1),
                        )
                    }
                }
            }
            "insert_text_box" => {
                let parsed: Result<InsertTextBoxArgs, _> = serde_json::from_str(args);
                match parsed {
                    Err(e) => (
                        json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                        None,
                        format!("✗ insert_text_box: {e}"),
                    ),
                    Ok(a) => match Self::resolve_pptx_slide_id(turn, a.slide_index) {
                        Err(e) => (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ insert_text_box: {e}"),
                        ),
                        Ok(slide_id) => {
                            let size = turn.draft.presentation().slide_size;
                            let x = ((a.x_pct.clamp(0.0, 100.0) / 100.0) * size.width as f32) as i64;
                            let y =
                                ((a.y_pct.clamp(0.0, 100.0) / 100.0) * size.height as f32) as i64;
                            let w =
                                ((a.w_pct.clamp(1.0, 100.0) / 100.0) * size.width as f32) as i64;
                            let h =
                                ((a.h_pct.clamp(1.0, 100.0) / 100.0) * size.height as f32) as i64;
                            let shape_id = turn.draft.ids().new_shape_id();
                            let index = turn.draft
                                .presentation()
                                .slide(slide_id)
                                .map_or(0, |s| s.shapes.len());
                            let mut auto = AutoShape::new(Geometry::Rect, Fill::None, None);
                            let mut style = TextStyle::default();
                            if let Some(pt) = a.font_size
                                && pt.is_finite()
                                && pt > 0.0
                            {
                                style.font_size = (pt * 100.0).round() as u32;
                            }
                            if let Some(b) = a.bold {
                                style.bold = b;
                            }
                            auto.text = Some(TextBody::plain(&a.text, style));
                            let shape = Shape::new(
                                shape_id,
                                EmuRect::new(x, y, w, h),
                                ShapeKind::Auto(auto),
                            );
                            (
                                json!({ "ok": true, "shape_id": shape_id.0 }).to_string(),
                                Some(Command::InsertShape {
                                    slide: slide_id,
                                    shapes: vec![(index, shape)],
                                }),
                                format!("✓ insert_text_box (shape {})", shape_id.0),
                            )
                        }
                    },
                }
            }
            "set_shape_fill" => {
                let result = (|| {
                    let args: SetShapeFillArgs = serde_json::from_str(args).map_err(|error| error.to_string())?;
                    let slide = Self::resolve_pptx_slide_id(turn, args.slide_index)?;
                    let shape = ShapeId(args.shape_id);
                    if turn.draft.presentation().slide(slide).and_then(|slide| slide.shape(shape)).is_none() {
                        return Err(format!("shape {} not found", shape.0));
                    }
                    let fill = match args.fill_color {
                        Some(hex) => Fill::Solid(Color::opaque(parse_hex_rgb(&hex)?)),
                        None => Fill::None,
                    };
                    Ok(Command::SetFill { slide, shape, fill })
                })();
                match result {
                    Ok(command) => (json!({ "ok": true }).to_string(), Some(command), "図形の塗りつぶしを変更".into()),
                    Err(error) => (json!({ "error": error }).to_string(), None, format!("✗ {name}: {error}")),
                }
            }
            other => (
                json!({ "error": format!("unknown tool: {other}") }).to_string(),
                None,
                format!("✗ {other}: unknown tool"),
            ),
        }
    }
}
