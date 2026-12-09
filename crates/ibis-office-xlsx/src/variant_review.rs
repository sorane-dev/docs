// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Non-destructive field attribute inference and variant-tolerant cell reconciliation
//! (`SORANE.FIELDMATCH`) rendered directly as green/yellow/red cell highlights.

use crate::ext::*;
use crate::shell::{editor::BaseEditor, i18n::{format as tr_format, text}};
use gpui_kit::*;
use ibis_doc_model::SlideId;
use ibis_doc_model::field_match_review::{
    FieldMatchReviewResult, MatchGrade, detect_table_range, evaluate_sheet_field_match,
};

const MATCH_FILL: u32 = 0x22C55E38;
const REVIEW_FILL: u32 = 0xEAB30848;
const MISMATCH_FILL: u32 = 0xEF44443D;
const REFERENCE_BORDER: u32 = 0x16A34A99;

pub(crate) struct VariantReviewHighlights {
    pub(crate) slide: SlideId,
    pub(crate) result: FieldMatchReviewResult,
}

#[ibis_office_macros::editor_ext(VariantReview)]
impl BaseEditor {
    pub fn variant_review_active(&self) -> bool {
        self.sheet_state().is_some_and(|s| {
            s.variant_review_highlights
                .as_ref()
                .is_some_and(|h| h.slide == self.current_slide)
        })
    }

    pub fn open_sheet_variant_review(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.commit_cell_edit(cx);
        if self.variant_review_active() {
            if let Some(s) = self.sheet_state_mut() {
                s.variant_review_highlights = None;
            }
            self.status = Some(text("xlsx.variant-review.cleared").into());
            cx.notify();
            return;
        }
        let Some((_, sheet)) = self.current_sheet() else {
            return;
        };
        let active_cell = self.current_cell();
        let (active_col, active_row) = active_cell.unwrap_or((0, 0));
        let range = match self.selected_range() {
            Some(r) if r.first_row != r.last_row || r.first_column != r.last_column => r,
            _ => match detect_table_range(sheet, active_col, active_row) {
                Some(r) => r,
                None => {
                    self.status = Some(text("xlsx.variant-review.no-columns").into());
                    cx.notify();
                    return;
                }
            },
        };
        let date1904 = self.presentation().workbook.as_ref().is_some_and(|w| w.date1904);
        let one_sheet = super::conditional::OneSheet(sheet);
        let Some(result) = evaluate_sheet_field_match(
            sheet,
            &one_sheet,
            date1904,
            range,
            active_cell.map(|(_, r)| r),
        ) else {
            self.status = Some(text("xlsx.variant-review.no-columns").into());
            cx.notify();
            return;
        };
        let ref_row_1based = (result.reference_row + 1).to_string();
        let matched = result.match_count.to_string();
        let review = result.review_count.to_string();
        let mismatch = result.mismatch_count.to_string();
        let slide = self.current_slide;
        if let Some(s) = self.sheet_state_mut() {
            s.variant_review_highlights = Some(VariantReviewHighlights { slide, result });
        }
        self.status = Some(
            tr_format(
                "xlsx.variant-review.status",
                &[
                    ("row", &ref_row_1based),
                    ("matched", &matched),
                    ("review", &review),
                    ("mismatch", &mismatch),
                ],
            )
            .into(),
        );
        cx.notify();
    }

    /// Draw non-destructive green/yellow/red highlights over cells evaluated by variant review.
    pub fn render_variant_review_highlights(&self, scale: f32) -> Option<Div> {
        let highlights = self
            .sheet_state()?
            .variant_review_highlights
            .as_ref()
            .filter(|h| h.slide == self.current_slide)?;
        let (shape, sheet) = self.current_sheet()?;
        if highlights.result.cell_grades.is_empty() {
            return None;
        }
        let (xs, ys) = (sheet.column_offsets(), sheet.row_offsets());
        let at_x = |offsets: &[i64], i: u32| {
            let len = offsets.len();
            if (i as usize) < len {
                offsets[i as usize]
            } else {
                let last = offsets.last().copied().unwrap_or(0);
                last + (i as usize - (len - 1)) as i64 * sheet.default_column
            }
        };
        let at_y = |offsets: &[i64], i: u32| {
            let len = offsets.len();
            if (i as usize) < len {
                offsets[i as usize]
            } else {
                let last = offsets.last().copied().unwrap_or(0);
                last + (i as usize - (len - 1)) as i64 * sheet.default_row
            }
        };
        let x = |c: u32| shape.frame.x as f32 * scale + (at_x(&xs, c) as f32 * scale).round();
        let y = |r: u32| shape.frame.y as f32 * scale + (at_y(&ys, r) as f32 * scale).round();
        let direction = ibis_office_base::text_direction::Direction::from_right_to_left(sheet.right_to_left);
        let (fx, sheet_width) = (
            shape.frame.x as f32 * scale,
            super::sheet_view::canvas_size(sheet, shape.frame, scale, &self.resources).0,
        );
        let turned = |v: f32| fx + direction.x(v - fx, sheet_width);
        let xl = |c: u32| if direction.is_right_to_left() { turned(x(c + 1)) } else { x(c) };
        let xr = |c: u32| if direction.is_right_to_left() { turned(x(c)) } else { x(c + 1) };

        let mut layer = div().absolute().top_0().left_0().size_full();
        for &((row, col), grade) in &highlights.result.cell_grades {
            let (x0, x1) = (xl(col), xr(col));
            let (y0, y1) = (y(row), y(row + 1));
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let color = match grade {
                MatchGrade::Match => MATCH_FILL,
                MatchGrade::Review => REVIEW_FILL,
                MatchGrade::Mismatch => MISMATCH_FILL,
            };
            let mut cell_box = div()
                .absolute()
                .left(px(x0))
                .top(px(y0))
                .w(px(x1 - x0))
                .h(px(y1 - y0))
                .bg(rgba(color));
            if row == highlights.result.reference_row {
                cell_box = cell_box.border_1().border_color(rgba(REFERENCE_BORDER));
            }
            layer = layer.child(cell_box);
        }
        Some(layer)
    }
}
