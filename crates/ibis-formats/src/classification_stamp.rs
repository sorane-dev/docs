// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Format-agnostic, idempotent application of sensitivity classification and
//! distribution scope/purpose metadata + visual labels across existing
//! `.docx`, `.pptx`, `.xlsx`, `.pdf`, and `.md` files.

use std::sync::Arc;

use ibis_doc_model::{
    Block, FlowAlign, FlowParagraph, FlowRun, FlowRunKind, FlowRunStyle, ParaFormat, Rgb,
    RunFormat, ShapeId, ShapeKind,
};
use serde::{Deserialize, Serialize};

use crate::markdown::slide_layout::{
    CLASSIFICATION_BADGE_SHAPE_NAME, CLASSIFICATION_FOOTER_SHAPE_NAME,
    CLASSIFICATION_HEADER_SHAPE_NAME, classification_badge_shape, classification_banner_shape,
};
use crate::sensitivity::{
    ALL_SORANE_PROPERTY_NAMES, ClassificationTaxonomy, EffectivePolicySummary, LabelPlacement,
    SensitivityLabel, is_sensitivity_property_name,
};

/// Invisible U+2060 WORD JOINER marker prepended to Sorane-managed DOCX header/footer
/// paragraphs and XLSX print headers/footers so subsequent re-labeling replaces the
/// previous label idempotently without disturbing user-authored headers/footers.
pub(crate) const MANAGED_TEXT_MARKER: char = '\u{2060}';

/// Options controlling [`apply_classification_label`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyLabelOptions {
    pub label: SensitivityLabel,
    #[serde(default)]
    pub placement: LabelPlacement,
    /// Whether to place the visual badge on cover/first slides in PPTX (default `true`).
    #[serde(default = "default_true")]
    pub show_on_cover: bool,
    /// Optional custom header template (supports `{sensitivity}`, `{tags}`, `{distribution_scope}`, `{distribution_purpose}`, etc.).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header_template: Option<String>,
    /// Optional custom footer template (supports `{sensitivity}`, `{tags}`, `{distribution_scope}`, `{distribution_purpose}`, etc.).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer_template: Option<String>,
}

fn default_true() -> bool {
    true
}

impl ApplyLabelOptions {
    pub fn new(label: SensitivityLabel) -> Self {
        Self {
            label,
            placement: LabelPlacement::Auto,
            show_on_cover: true,
            header_template: None,
            footer_template: None,
        }
    }
}

/// Summary returned by [`apply_classification_label`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyLabelReport {
    pub format: String,
    pub label: SensitivityLabel,
    pub placement: LabelPlacement,
    pub metadata_written: bool,
    pub visual_label_applied: bool,
    pub visual_locations: Vec<String>,
    pub replaced_existing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_filename: Option<String>,
    #[serde(default)]
    pub effective_policy: EffectivePolicySummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn resolve_report_policy(label: &SensitivityLabel) -> EffectivePolicySummary {
    label
        .effective_policy
        .clone()
        .unwrap_or_else(|| label.evaluate_policy(&ClassificationTaxonomy::builtin_default()))
}

fn compute_suggested_filename(label: &SensitivityLabel, filename: Option<&str>) -> Option<String> {
    let name = filename?.trim();
    if name.is_empty() {
        return None;
    }
    label.suggested_filename(name)
}

/// Idempotently embed sensitivity classification, distribution scope/purpose, and
/// handling notice as both structured metadata and visual template labels in an
/// existing `.docx`, `.pptx`, `.xlsx`, `.pdf`, or `.md` document.
pub fn apply_classification_label(
    bytes: &[u8],
    filename: Option<&str>,
    opts: &ApplyLabelOptions,
) -> Result<(Vec<u8>, ApplyLabelReport), String> {
    if crate::is_encrypted(bytes) {
        return Err(
            "document is encrypted; decrypt before applying classification labels".to_string(),
        );
    }

    let ext = filename
        .and_then(|n| n.rsplit_once('.'))
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();

    let (out, mut report) = if bytes.starts_with(b"%PDF-") || ext == "pdf" {
        apply_to_pdf(bytes, opts)?
    } else if bytes.starts_with(b"PK\x03\x04") || matches!(ext.as_str(), "docx" | "pptx" | "xlsx") {
        apply_to_ooxml(bytes, opts)?
    } else if matches!(ext.as_str(), "md" | "markdown")
        || bytes.starts_with(b"---\n")
        || bytes.starts_with(b"---\r\n")
    {
        apply_to_markdown(bytes, opts)?
    } else {
        return Err(format!(
            "unsupported format for classification labeling (ext={ext:?}); expected docx, pptx, xlsx, pdf, or md"
        ));
    };

    report.suggested_filename = compute_suggested_filename(&opts.label, filename);
    report.effective_policy = resolve_report_policy(&opts.label);
    Ok((out, report))
}

fn apply_to_pdf(
    bytes: &[u8],
    opts: &ApplyLabelOptions,
) -> Result<(Vec<u8>, ApplyLabelReport), String> {
    let label = &opts.label;
    let placement = opts.placement;

    let info_entries = label.to_info_entries();
    let remove_info_keys: Vec<String> = ALL_SORANE_PROPERTY_NAMES
        .iter()
        .map(|s| (*s).to_string())
        .collect();

    let want_header = placement.renders_visual()
        && matches!(
            placement,
            LabelPlacement::Auto
                | LabelPlacement::Badge
                | LabelPlacement::Header
                | LabelPlacement::HeaderAndFooter
        );
    let want_footer = placement.renders_visual()
        && matches!(
            placement,
            LabelPlacement::Auto | LabelPlacement::Footer | LabelPlacement::HeaderAndFooter
        );

    // 1. Build full Unicode header & footer strings for embedded-font vector rendering.
    let footer_unicode: Option<String> = if want_footer {
        if let Some(tpl) = opts.footer_template.as_deref() {
            let expanded = label.expand_template(tpl);
            (!expanded.trim().is_empty()).then_some(expanded)
        } else if placement == LabelPlacement::Footer {
            Some(label.format_banner_text())
        } else {
            label.format_scope_purpose_line()
        }
    } else {
        None
    };

    let header_unicode: Option<String> = if want_header {
        if let Some(tpl) = opts.header_template.as_deref() {
            let expanded = label.expand_template(tpl);
            (!expanded.trim().is_empty()).then_some(expanded)
        } else if placement == LabelPlacement::Badge || footer_unicode.is_some() {
            Some(format!("[{}]", label.format_badge_text()))
        } else {
            Some(label.format_banner_text())
        }
    } else {
        None
    };

    let needs_unicode_font = header_unicode.as_deref().is_some_and(|s| !s.is_ascii())
        || footer_unicode.as_deref().is_some_and(|s| !s.is_ascii());

    if needs_unicode_font {
        let mut container =
            ibis_pdf::PdfContainer::from_bytes(bytes.to_vec()).map_err(|e| e.to_string())?;
        let pages = ibis_pdf::scene::collect_pages(&mut container).map_err(|e| e.to_string())?;
        if !pages.is_empty() {
            let mut unique_sizes: Vec<(f32, f32)> = Vec::new();
            let mut size_map: std::collections::HashMap<(i32, i32), usize> =
                std::collections::HashMap::new();
            let mut page_overlay_indices: Vec<usize> = Vec::with_capacity(pages.len());

            for p in &pages {
                let raw_w = (p.crop_box.x1 - p.crop_box.x0).max(100.0);
                let raw_h = (p.crop_box.y1 - p.crop_box.y0).max(100.0);
                let (vis_w, vis_h) = if p.rotate % 180 == 90 {
                    (raw_h, raw_w)
                } else {
                    (raw_w, raw_h)
                };
                let key = ((vis_w * 10.0).round() as i32, (vis_h * 10.0).round() as i32);
                let idx = *size_map.entry(key).or_insert_with(|| {
                    let i = unique_sizes.len();
                    unique_sizes.push((vis_w, vis_h));
                    i
                });
                page_overlay_indices.push(idx);
            }

            let colors = label.badge_colors();
            let rgb_bytes = |c: Rgb| [((c.0 >> 16) & 0xFF) as u8, ((c.0 >> 8) & 0xFF) as u8, (c.0 & 0xFF) as u8];
            let overlay_spec = crate::pdf_banner_render::OverlayBannerSpec {
                header_text: header_unicode.as_deref(),
                footer_text: footer_unicode.as_deref(),
                badge_bg: rgb_bytes(colors.bg),
                badge_fg: rgb_bytes(colors.text),
                font_size_pt: 8.5,
            };

            if let Some(overlay) = crate::pdf_banner_render::render_classification_overlay_pdf(
                &unique_sizes,
                &overlay_spec,
            )? {
                let (out, rep) = ibis_pdf::page_ops::apply_classification_overlay_pdf(
                    bytes,
                    &overlay.pdf_bytes,
                    &page_overlay_indices,
                    &info_entries,
                    &remove_info_keys,
                    header_unicode,
                    footer_unicode,
                )
                .map_err(|e| e.to_string())?;

                let mut visual_locations = Vec::new();
                if rep.header_rendered.is_some() {
                    visual_locations.push("pdf_header".to_string());
                }
                if rep.footer_rendered.is_some() {
                    visual_locations.push("pdf_footer".to_string());
                }

                return Ok((
                    out,
                    ApplyLabelReport {
                        format: "pdf".to_string(),
                        label: label.clone(),
                        placement,
                        metadata_written: true,
                        visual_label_applied: !visual_locations.is_empty(),
                        visual_locations,
                        replaced_existing: rep.replaced_existing,
                        suggested_filename: None,
                        effective_policy: EffectivePolicySummary::default(),
                        note: Some(format!(
                            "Rendered PDF classification banner with embedded subset Unicode font '{}'.",
                            overlay.font_family
                        )),
                    },
                ));
            }
        }
    }

    // 2. Pure-ASCII fast path or fallback when no embeddable Unicode font is available.
    let mut header_text = None;
    let mut footer_text = None;
    if want_header {
        let text = opts
            .header_template
            .as_deref()
            .map(|t| label.expand_template(t))
            .unwrap_or_else(|| {
                if placement == LabelPlacement::Badge {
                    format!("[{}]", label.level.ascii_tag())
                } else {
                    label.format_ascii_banner_text()
                }
            });
        // If a custom template expanded to non-ASCII-only text, fall back to ASCII tag so
        // Type1 Helvetica never drops the badge completely.
        let has_ascii_alnum = text.chars().any(|c| c.is_ascii_alphanumeric());
        header_text = Some(if has_ascii_alnum {
            text
        } else {
            format!("[{}]", label.level.ascii_tag())
        });
    }
    if want_footer {
        let candidate = opts
            .footer_template
            .as_deref()
            .map(|t| label.expand_template(t))
            .unwrap_or_else(|| label.format_ascii_banner_text());
        if placement != LabelPlacement::Auto || label.format_scope_purpose_line().is_some() {
            let has_ascii_alnum = candidate.chars().any(|c| c.is_ascii_alphanumeric());
            if has_ascii_alnum {
                footer_text = Some(candidate);
            } else if placement != LabelPlacement::Auto {
                footer_text = Some(format!("[{}]", label.level.ascii_tag()));
            }
        }
    }

    let pdf_opts = ibis_pdf::page_ops::ClassificationBannerOptions {
        header_text,
        footer_text,
        rgb: label.pdf_rgb(),
        font_size_pt: 8.5,
        info_entries,
        remove_info_keys,
    };
    let (out, rep) = ibis_pdf::page_ops::apply_classification_banner(bytes, &pdf_opts)
        .map_err(|e| e.to_string())?;

    let mut visual_locations = Vec::new();
    if rep.header_rendered.is_some() {
        visual_locations.push("pdf_header".to_string());
    }
    if rep.footer_rendered.is_some() {
        visual_locations.push("pdf_footer".to_string());
    }
    let has_non_ascii = !label.display_name.is_ascii()
        || label.tags.iter().any(|t| !t.is_ascii())
        || label.distribution_scope.as_deref().is_some_and(|s| !s.is_ascii())
        || label.distribution_purpose.as_deref().is_some_and(|s| !s.is_ascii());
    let note = if has_non_ascii && !visual_locations.is_empty() {
        Some(
            "Full Unicode classification metadata is stored in PDF /Info (UTF-16BE); raw PDF overlay banners use ASCII fallback."
                .to_string(),
        )
    } else {
        None
    };

    Ok((
        out,
        ApplyLabelReport {
            format: "pdf".to_string(),
            label: label.clone(),
            placement,
            metadata_written: true,
            visual_label_applied: !visual_locations.is_empty(),
            visual_locations,
            replaced_existing: rep.replaced_existing,
            suggested_filename: None,
            effective_policy: EffectivePolicySummary::default(),
            note,
        },
    ))
}

fn apply_to_ooxml(
    bytes: &[u8],
    opts: &ApplyLabelOptions,
) -> Result<(Vec<u8>, ApplyLabelReport), String> {
    let mut opened = crate::open(bytes.to_vec()).map_err(|e| e.to_string())?;

    if opened.presentation.flow.is_some() {
        return apply_to_docx(&mut opened, opts);
    }
    if opened.presentation.workbook.is_some() {
        return apply_to_xlsx(&mut opened, opts);
    }
    apply_to_pptx(&mut opened, opts)
}

fn paragraph_plain_text(p: &FlowParagraph) -> String {
    let mut out = String::new();
    for r in &p.runs {
        if let FlowRunKind::Text(t) = &r.kind {
            out.push_str(t);
        }
    }
    out
}

fn is_managed_docx_label_block(block: &Block, previous_badge: Option<&str>) -> bool {
    let Block::Paragraph(p) = block else {
        return false;
    };
    let text = paragraph_plain_text(p);
    if text.starts_with(MANAGED_TEXT_MARKER) {
        return true;
    }
    if let Some(prev) = previous_badge {
        let prefix = format!("[{prev}]");
        if text.trim_start().starts_with(&prefix) {
            return true;
        }
    }
    false
}

fn build_docx_label_paragraph(
    flow: &mut ibis_doc_model::FlowDocument,
    opts: &ApplyLabelOptions,
    footer: bool,
) -> FlowParagraph {
    let label = &opts.label;
    let style_name = if footer { "footer" } else { "header" };
    let style = flow
        .styles
        .paragraph_style_named(style_name)
        .map(str::to_string)
        .or_else(|| flow.styles.default_paragraph.clone());
    let badge_color = label.badge_colors().bg;

    let custom_tpl = if footer {
        opts.footer_template.as_deref()
    } else {
        opts.header_template.as_deref()
    };

    let runs = if let Some(tpl) = custom_tpl {
        let expanded = label.expand_template(tpl);
        let mut r = FlowRun::new(
            FlowRunKind::Text(format!("{MANAGED_TEXT_MARKER}{expanded}")),
            FlowRunStyle::default(),
        );
        r.format = RunFormat {
            bold: Some(true),
            size: Some(900),
            color: Some(badge_color),
            ..RunFormat::default()
        };
        vec![r]
    } else {
        let mut badge_run = FlowRun::new(
            FlowRunKind::Text(format!("{MANAGED_TEXT_MARKER}[{}]", label.format_badge_text())),
            FlowRunStyle::default(),
        );
        badge_run.format = RunFormat {
            bold: Some(true),
            size: Some(900),
            color: Some(badge_color),
            ..RunFormat::default()
        };
        let mut out = vec![badge_run];
        if let Some(detail) = label.format_scope_purpose_line() {
            let mut detail_run = FlowRun::new(
                FlowRunKind::Text(format!(" {detail}")),
                FlowRunStyle::default(),
            );
            detail_run.format = RunFormat {
                size: Some(850),
                color: Some(Rgb(0x4B5563)),
                ..RunFormat::default()
            };
            out.push(detail_run);
        }
        out
    };

    let mut p = FlowParagraph {
        id: flow.new_id(),
        style,
        direct: ParaFormat {
            align: Some(if footer {
                FlowAlign::Center
            } else {
                FlowAlign::Right
            }),
            ..ParaFormat::default()
        },
        runs,
        ..FlowParagraph::default()
    };
    p.resolve(&flow.styles);
    p
}

/// Idempotently apply a classification label (metadata + visual header/footer/badge)
/// directly to an in-memory [`ibis_doc_model::Presentation`] (DOCX, XLSX, or PPTX).
pub fn apply_classification_to_presentation(
    pres: &mut ibis_doc_model::Presentation,
    opts: &ApplyLabelOptions,
) -> ApplyLabelReport {
    let mut report = if pres.flow.is_some() {
        apply_to_docx_presentation(pres, opts)
    } else if pres.workbook.is_some() {
        apply_to_xlsx_presentation(pres, opts)
    } else {
        apply_to_pptx_presentation(pres, opts)
    };
    report.effective_policy = resolve_report_policy(&opts.label);
    report
}

/// Remove Sorane-managed classification metadata and visual badges/headers/footers
/// from an in-memory [`ibis_doc_model::Presentation`] (DOCX, XLSX, or PPTX).
/// Returns `true` if any property or visual label was removed.
pub fn remove_classification_from_presentation(pres: &mut ibis_doc_model::Presentation) -> bool {
    let mut removed = false;
    if let Some(flow_arc) = pres.flow.as_mut() {
        let flow = Arc::make_mut(flow_arc);
        let prev_badge = SensitivityLabel::from_doc_properties(&flow.properties)
            .map(|l| l.format_badge_text());
        removed |= SensitivityLabel::remove_from_doc_properties(&mut flow.properties);
        let before_h = flow.header.len();
        flow.header
            .retain(|b| !is_managed_docx_label_block(b, prev_badge.as_deref()));
        let before_f = flow.footer.len();
        flow.footer
            .retain(|b| !is_managed_docx_label_block(b, prev_badge.as_deref()));
        if flow.header.len() != before_h {
            removed = true;
            if flow.header.is_empty() && flow.watermark.is_none() {
                flow.linked[0] = true;
            }
        }
        if flow.footer.len() != before_f {
            removed = true;
            if flow.footer.is_empty() {
                flow.linked[1] = true;
            }
        }
        return removed;
    }

    if let Some(wb_arc) = pres.workbook.as_mut() {
        let wb = Arc::make_mut(wb_arc);
        removed |= SensitivityLabel::remove_from_doc_properties(&mut wb.properties);
        for slide in &mut pres.slides {
            for shape in &mut slide.shapes {
                if let ShapeKind::Sheet(sheet_arc) = &mut shape.kind {
                    let sheet = Arc::make_mut(sheet_arc);
                    if sheet
                        .print
                        .header_footer
                        .odd_header
                        .as_deref()
                        .is_some_and(|s| s.contains(MANAGED_TEXT_MARKER))
                    {
                        sheet.print.header_footer.odd_header = None;
                        removed = true;
                    }
                    if sheet
                        .print
                        .header_footer
                        .odd_footer
                        .as_deref()
                        .is_some_and(|s| s.contains(MANAGED_TEXT_MARKER))
                    {
                        sheet.print.header_footer.odd_footer = None;
                        removed = true;
                    }
                }
            }
        }
        return removed;
    }

    removed |= SensitivityLabel::remove_from_doc_properties(&mut pres.properties);
    for slide in &mut pres.slides {
        let managed_ids: Vec<ShapeId> = slide
            .shape_names
            .iter()
            .filter(|(_, name)| {
                matches!(
                    name.as_str(),
                    CLASSIFICATION_BADGE_SHAPE_NAME
                        | CLASSIFICATION_HEADER_SHAPE_NAME
                        | CLASSIFICATION_FOOTER_SHAPE_NAME
                )
            })
            .map(|(id, _)| *id)
            .collect();
        if !managed_ids.is_empty() {
            removed = true;
            slide.shapes.retain(|s| !managed_ids.contains(&s.id));
            for id in managed_ids {
                slide.shape_names.remove(&id);
            }
        }
    }
    removed
}

fn apply_to_docx_presentation(
    pres: &mut ibis_doc_model::Presentation,
    opts: &ApplyLabelOptions,
) -> ApplyLabelReport {
    let mut replaced_existing = false;
    let mut visual_locations = Vec::new();
    if let Some(flow_arc) = pres.flow.as_mut() {
        let flow = Arc::make_mut(flow_arc);
        let previous = SensitivityLabel::from_doc_properties(&flow.properties);
        let prev_badge = previous.as_ref().map(|l| l.format_badge_text());

        opts.label.apply_to_doc_properties(&mut flow.properties);

        let before_h = flow.header.len();
        flow.header
            .retain(|b| !is_managed_docx_label_block(b, prev_badge.as_deref()));
        let before_f = flow.footer.len();
        flow.footer
            .retain(|b| !is_managed_docx_label_block(b, prev_badge.as_deref()));
        if flow.header.len() != before_h || flow.footer.len() != before_f {
            replaced_existing = true;
        }

        if opts.placement.renders_visual() {
            let want_header = matches!(
                opts.placement,
                LabelPlacement::Auto
                    | LabelPlacement::Badge
                    | LabelPlacement::Header
                    | LabelPlacement::HeaderAndFooter
            );
            let want_footer = matches!(
                opts.placement,
                LabelPlacement::Footer | LabelPlacement::HeaderAndFooter
            );
            if want_header {
                let p = build_docx_label_paragraph(flow, opts, false);
                flow.header.insert(0, Block::Paragraph(p));
                flow.linked[0] = false;
                visual_locations.push("header".to_string());
            } else if flow.header.len() != before_h
                && flow.header.is_empty()
                && flow.watermark.is_none()
            {
                flow.linked[0] = true;
            }
            if want_footer {
                let p = build_docx_label_paragraph(flow, opts, true);
                flow.footer.push(Block::Paragraph(p));
                flow.linked[1] = false;
                visual_locations.push("footer".to_string());
            } else if flow.footer.len() != before_f && flow.footer.is_empty() {
                flow.linked[1] = true;
            }
        } else {
            if flow.header.len() != before_h
                && flow.header.is_empty()
                && flow.watermark.is_none()
            {
                flow.linked[0] = true;
            }
            if flow.footer.len() != before_f && flow.footer.is_empty() {
                flow.linked[1] = true;
            }
        }
    }

    ApplyLabelReport {
        format: "docx".to_string(),
        label: opts.label.clone(),
        placement: opts.placement,
        metadata_written: true,
        visual_label_applied: !visual_locations.is_empty(),
        visual_locations,
        replaced_existing,
        suggested_filename: None,
        effective_policy: EffectivePolicySummary::default(),
        note: None,
    }
}

fn apply_to_docx(
    opened: &mut crate::Opened,
    opts: &ApplyLabelOptions,
) -> Result<(Vec<u8>, ApplyLabelReport), String> {
    if opened.presentation.flow.is_none() {
        return Err("not a DOCX document".to_string());
    }
    let report = apply_to_docx_presentation(&mut opened.presentation, opts);
    let saved = opened
        .source
        .save(&opened.presentation, crate::SaveOptions::default())
        .map_err(|e| e.to_string())?;
    Ok((saved, report))
}

fn apply_to_pptx_presentation(
    pres: &mut ibis_doc_model::Presentation,
    opts: &ApplyLabelOptions,
) -> ApplyLabelReport {
    opts.label.apply_to_doc_properties(&mut pres.properties);

    let slide_size = pres.slide_size;
    let font = pres
        .theme_fonts
        .as_ref()
        .and_then(|tf| tf.minor.east_asian.clone().or_else(|| tf.minor.latin.clone()));
    let mut replaced_existing = false;
    let mut added_badge = false;
    let mut added_header = false;
    let mut added_footer = false;

    for (idx, slide) in pres.slides.iter_mut().enumerate() {
        let managed_ids: Vec<ShapeId> = slide
            .shape_names
            .iter()
            .filter(|(_, name)| {
                matches!(
                    name.as_str(),
                    CLASSIFICATION_BADGE_SHAPE_NAME
                        | CLASSIFICATION_HEADER_SHAPE_NAME
                        | CLASSIFICATION_FOOTER_SHAPE_NAME
                )
            })
            .map(|(id, _)| *id)
            .collect();
        let mut next_id = slide
            .shapes
            .iter()
            .map(|s| s.id.0)
            .max()
            .unwrap_or(1000)
            .saturating_add(1);
        if !managed_ids.is_empty() {
            replaced_existing = true;
            slide.shapes.retain(|s| !managed_ids.contains(&s.id));
            for id in managed_ids {
                slide.shape_names.remove(&id);
            }
        }

        if !opts.placement.renders_visual() || (idx == 0 && !opts.show_on_cover) {
            continue;
        }

        let mut fresh_id = || {
            let id = ShapeId(next_id);
            next_id = next_id.saturating_add(1);
            id
        };

        if matches!(
            opts.placement,
            LabelPlacement::Auto
                | LabelPlacement::Badge
                | LabelPlacement::Header
                | LabelPlacement::HeaderAndFooter
        ) {
            let bid = fresh_id();
            slide.shapes.push(classification_badge_shape(
                &opts.label,
                slide_size,
                font.as_deref(),
                None,
                bid,
            ));
            slide
                .shape_names
                .insert(bid, CLASSIFICATION_BADGE_SHAPE_NAME.to_string());
            added_badge = true;
        }

        if matches!(
            opts.placement,
            LabelPlacement::Header | LabelPlacement::HeaderAndFooter
        ) {
            let text = opts
                .header_template
                .as_deref()
                .map(|t| opts.label.expand_template(t))
                .or_else(|| opts.label.format_scope_purpose_line())
                .unwrap_or_else(|| opts.label.format_banner_text());
            if !text.trim().is_empty() {
                let hid = fresh_id();
                slide.shapes.push(classification_banner_shape(
                    &text,
                    true,
                    slide_size,
                    font.as_deref(),
                    opts.label.badge_colors().bg,
                    hid,
                ));
                slide
                    .shape_names
                    .insert(hid, CLASSIFICATION_HEADER_SHAPE_NAME.to_string());
                added_header = true;
            }
        }

        if matches!(
            opts.placement,
            LabelPlacement::Auto | LabelPlacement::Footer | LabelPlacement::HeaderAndFooter
        ) {
            let text = opts
                .footer_template
                .as_deref()
                .map(|t| opts.label.expand_template(t))
                .or_else(|| {
                    if opts.placement == LabelPlacement::Footer {
                        Some(opts.label.format_banner_text())
                    } else {
                        opts.label.format_scope_purpose_line()
                    }
                });
            if let Some(text) = text.filter(|s| !s.trim().is_empty()) {
                let fid = fresh_id();
                slide.shapes.push(classification_banner_shape(
                    &text,
                    false,
                    slide_size,
                    font.as_deref(),
                    Rgb(0x4B5563),
                    fid,
                ));
                slide
                    .shape_names
                    .insert(fid, CLASSIFICATION_FOOTER_SHAPE_NAME.to_string());
                added_footer = true;
            }
        }
    }

    let mut visual_locations = Vec::new();
    if added_badge {
        visual_locations.push("slide_badge".to_string());
    }
    if added_header {
        visual_locations.push("slide_header".to_string());
    }
    if added_footer {
        visual_locations.push("slide_footer".to_string());
    }

    ApplyLabelReport {
        format: "pptx".to_string(),
        label: opts.label.clone(),
        placement: opts.placement,
        metadata_written: true,
        visual_label_applied: !visual_locations.is_empty(),
        visual_locations,
        replaced_existing,
        suggested_filename: None,
        effective_policy: EffectivePolicySummary::default(),
        note: None,
    }
}

fn apply_to_pptx(
    opened: &mut crate::Opened,
    opts: &ApplyLabelOptions,
) -> Result<(Vec<u8>, ApplyLabelReport), String> {
    let report = apply_to_pptx_presentation(&mut opened.presentation, opts);
    let saved = opened
        .source
        .save(&opened.presentation, crate::SaveOptions::default())
        .map_err(|e| e.to_string())?;
    Ok((saved, report))
}

fn escape_excel_header_footer(text: &str) -> String {
    text.replace('&', "&&")
}

fn apply_to_xlsx_presentation(
    pres: &mut ibis_doc_model::Presentation,
    opts: &ApplyLabelOptions,
) -> ApplyLabelReport {
    if let Some(wb_arc) = pres.workbook.as_mut() {
        let wb = Arc::make_mut(wb_arc);
        opts.label.apply_to_doc_properties(&mut wb.properties);
    }

    let mut replaced_existing = false;
    let mut header_written = false;
    let mut footer_written = false;

    let want_header = opts.placement.renders_visual()
        && matches!(
            opts.placement,
            LabelPlacement::Auto
                | LabelPlacement::Badge
                | LabelPlacement::Header
                | LabelPlacement::HeaderAndFooter
        );
    let want_footer = opts.placement.renders_visual()
        && matches!(
            opts.placement,
            LabelPlacement::Footer | LabelPlacement::HeaderAndFooter
        );

    let header_str = opts
        .header_template
        .as_deref()
        .map(|t| opts.label.expand_template(t))
        .unwrap_or_else(|| opts.label.format_banner_text());
    let footer_str = opts
        .footer_template
        .as_deref()
        .map(|t| opts.label.expand_template(t))
        .unwrap_or_else(|| opts.label.format_banner_text());

    for slide in &mut pres.slides {
        for shape in &mut slide.shapes {
            if let ShapeKind::Sheet(sheet_arc) = &mut shape.kind {
                let sheet = Arc::make_mut(sheet_arc);
                if sheet
                    .print
                    .header_footer
                    .odd_header
                    .as_deref()
                    .is_some_and(|s| s.contains(MANAGED_TEXT_MARKER))
                {
                    sheet.print.header_footer.odd_header = None;
                    replaced_existing = true;
                }
                if sheet
                    .print
                    .header_footer
                    .odd_footer
                    .as_deref()
                    .is_some_and(|s| s.contains(MANAGED_TEXT_MARKER))
                {
                    sheet.print.header_footer.odd_footer = None;
                    replaced_existing = true;
                }
                if want_header {
                    sheet.print.header_footer.odd_header = Some(format!(
                        "&R{MANAGED_TEXT_MARKER}{}",
                        escape_excel_header_footer(&header_str)
                    ));
                    header_written = true;
                }
                if want_footer {
                    sheet.print.header_footer.odd_footer = Some(format!(
                        "&C{MANAGED_TEXT_MARKER}{}",
                        escape_excel_header_footer(&footer_str)
                    ));
                    footer_written = true;
                }
            }
        }
    }

    let mut visual_locations = Vec::new();
    if header_written {
        visual_locations.push("sheet_print_header".to_string());
    }
    if footer_written {
        visual_locations.push("sheet_print_footer".to_string());
    }

    ApplyLabelReport {
        format: "xlsx".to_string(),
        label: opts.label.clone(),
        placement: opts.placement,
        metadata_written: true,
        visual_label_applied: !visual_locations.is_empty(),
        visual_locations,
        replaced_existing,
        suggested_filename: None,
        effective_policy: EffectivePolicySummary::default(),
        note: None,
    }
}

fn apply_to_xlsx(
    opened: &mut crate::Opened,
    opts: &ApplyLabelOptions,
) -> Result<(Vec<u8>, ApplyLabelReport), String> {
    let report = apply_to_xlsx_presentation(&mut opened.presentation, opts);
    let saved = opened
        .source
        .save(&opened.presentation, crate::SaveOptions::default())
        .map_err(|e| e.to_string())?;
    Ok((saved, report))
}

fn quote_yaml_scalar(value: &str) -> String {
    if value.is_empty()
        || value.starts_with(' ')
        || value.ends_with(' ')
        || value.contains(':')
        || value.contains('#')
        || value.contains('"')
        || value.contains('\'')
        || value.contains('\n')
        || value.starts_with(['[', '{', '&', '*', '!', '|', '>', '%', '@', '`', '-'])
    {
        let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        value.to_string()
    }
}

fn is_managed_markdown_key(line: &str) -> bool {
    if line.starts_with(' ') || line.starts_with('\t') {
        return false;
    }
    let Some((k, _)) = line.split_once(':') else {
        return false;
    };
    let key = k.trim();
    let norm = key.to_ascii_lowercase().replace('-', "_");
    is_sensitivity_property_name(key)
        || matches!(
            norm.as_str(),
            "sensitivity"
                | "sensitivity_level"
                | "classification_profile"
                | "classification_tags"
                | "handling_tags"
                | "restriction_tags"
                | "distribution_scope"
                | "distribution_purpose"
                | "handling_notice"
                | "classification_owner"
                | "label_owner"
                | "classification_contact"
                | "valid_until"
                | "label_placement"
                | "classification_placement"
                | "label_on_cover"
                | "classification_on_cover"
                | "show_label_on_cover"
        )
}

fn apply_to_markdown(
    bytes: &[u8],
    opts: &ApplyLabelOptions,
) -> Result<(Vec<u8>, ApplyLabelReport), String> {
    let raw = std::str::from_utf8(bytes)
        .map_err(|_| "Markdown file is not valid UTF-8".to_string())?;
    let (bom, text) = match raw.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", raw),
    };

    let mut replaced_existing = false;
    let mut kept_fm_lines: Vec<String> = Vec::new();
    let body: &str;

    if let Some(after_open) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    {
        let mut found_end = None;
        let mut offset = 0usize;
        for line in after_open.split_inclusive('\n') {
            let trimmed = line.trim();
            if trimmed == "---" || trimmed == "..." {
                found_end = Some((offset, offset + line.len()));
                break;
            }
            offset += line.len();
        }
        if let Some((fm_end, body_start)) = found_end {
            let fm_block = &after_open[..fm_end];
            let mut skipping_managed_block = false;
            for line in fm_block.lines() {
                if skipping_managed_block && (line.starts_with(' ') || line.starts_with('\t')) {
                    continue;
                }
                if is_managed_markdown_key(line) {
                    replaced_existing = true;
                    skipping_managed_block = true;
                } else {
                    skipping_managed_block = false;
                    kept_fm_lines.push(line.to_string());
                }
            }
            body = &after_open[body_start..];
        } else {
            body = text;
        }
    } else {
        body = text;
    }

    let label = &opts.label;
    if let Some(profile) = label.profile.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        kept_fm_lines.push(format!("classification_profile: {}", quote_yaml_scalar(profile)));
    }
    kept_fm_lines.push(format!(
        "sensitivity: {}",
        quote_yaml_scalar(&label.format_badge_text())
    ));
    let clean_tags: Vec<String> = label
        .tags
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .map(quote_yaml_scalar)
        .collect();
    if !clean_tags.is_empty() {
        kept_fm_lines.push(format!("classification_tags: [{}]", clean_tags.join(", ")));
    }
    if let Some(scope) = label.distribution_scope.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        kept_fm_lines.push(format!("distribution_scope: {}", quote_yaml_scalar(scope)));
    }
    if let Some(purpose) = label.distribution_purpose.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        kept_fm_lines.push(format!("distribution_purpose: {}", quote_yaml_scalar(purpose)));
    }
    if let Some(notice) = label.handling_notice.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        kept_fm_lines.push(format!("handling_notice: {}", quote_yaml_scalar(notice)));
    }
    if let Some(owner) = label.owner.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        kept_fm_lines.push(format!("classification_owner: {}", quote_yaml_scalar(owner)));
    }
    if let Some(contact) = label.contact.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        kept_fm_lines.push(format!("classification_contact: {}", quote_yaml_scalar(contact)));
    }
    if let Some(until) = label.valid_until.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        kept_fm_lines.push(format!("valid_until: {}", quote_yaml_scalar(until)));
    }
    if opts.placement != LabelPlacement::Auto {
        kept_fm_lines.push(format!("label_placement: {}", opts.placement.as_str()));
    }
    if !opts.show_on_cover {
        kept_fm_lines.push("label_on_cover: false".to_string());
    }

    let mut out = String::with_capacity(raw.len() + 256);
    out.push_str(bom);
    out.push_str("---\n");
    for line in &kept_fm_lines {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str("---\n");
    out.push_str(body);

    Ok((
        out.into_bytes(),
        ApplyLabelReport {
            format: "md".to_string(),
            label: label.clone(),
            placement: opts.placement,
            metadata_written: true,
            visual_label_applied: false,
            visual_locations: vec!["frontmatter".to_string()],
            replaced_existing,
            suggested_filename: None,
            effective_policy: EffectivePolicySummary::default(),
            note: Some(
                "Classification metadata written to YAML frontmatter; visual labels render automatically when exporting to DOCX or PPTX."
                    .to_string(),
            ),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sensitivity::{SensitivityLevel, inspect_bytes_sensitivity};

    fn sample_label(name: &str, scope: &str, purpose: &str) -> SensitivityLabel {
        let mut l = SensitivityLabel::from_name(name);
        l.distribution_scope = Some(scope.to_string());
        l.distribution_purpose = Some(purpose.to_string());
        l.handling_notice = Some("再配布禁止".to_string());
        l
    }

    #[test]
    fn applies_and_idempotently_replaces_labels_across_docx_pptx_xlsx_and_md() {
        // 1. DOCX
        let blank_docx = crate::blank::blank_file(crate::Kind::Document).unwrap();
        let l1 = sample_label("社内限り", "開発部内", "設計レビュー");
        let (docx1, r1) =
            apply_classification_label(&blank_docx, Some("spec.docx"), &ApplyLabelOptions::new(l1))
                .unwrap();
        assert_eq!(r1.format, "docx");
        assert!(!r1.replaced_existing);
        assert!(r1.visual_label_applied);
        let det1 = inspect_bytes_sensitivity(&docx1, Some("spec.docx")).unwrap();
        assert_eq!(det1.level, SensitivityLevel::Internal);
        assert_eq!(det1.distribution_scope.as_deref(), Some("開発部内"));

        let l2 = sample_label("社外秘", "経営会議限定", "予算承認");
        let (docx2, r2) =
            apply_classification_label(&docx1, Some("spec.docx"), &ApplyLabelOptions::new(l2.clone()))
                .unwrap();
        assert!(r2.replaced_existing, "re-labeling DOCX should replace existing header");
        let det2 = inspect_bytes_sensitivity(&docx2, Some("spec.docx")).unwrap();
        assert_eq!(det2.level, SensitivityLevel::Confidential);
        assert_eq!(det2.display_name, "社外秘");
        assert_eq!(det2.distribution_purpose.as_deref(), Some("予算承認"));
        let opened_docx2 = crate::open(docx2).unwrap();
        assert_eq!(
            opened_docx2.presentation.flow.as_ref().unwrap().header.len(),
            1,
            "header must not duplicate after re-labeling"
        );

        // 2. PPTX
        let blank_pptx = crate::blank::blank_file(crate::Kind::Presentation).unwrap();
        let (pptx1, pr1) = apply_classification_label(
            &blank_pptx,
            Some("deck.pptx"),
            &ApplyLabelOptions::new(sample_label("社内限り", "営業部", "定例報告")),
        )
        .unwrap();
        assert_eq!(pr1.format, "pptx");
        assert!(!pr1.replaced_existing);
        assert!(pr1.visual_locations.contains(&"slide_badge".to_string()));
        assert!(pr1.visual_locations.contains(&"slide_footer".to_string()));

        let (pptx2, pr2) =
            apply_classification_label(&pptx1, Some("deck.pptx"), &ApplyLabelOptions::new(l2.clone()))
                .unwrap();
        assert!(pr2.replaced_existing, "re-labeling PPTX should replace old badge/footer shapes");
        let opened_pptx2 = crate::open(pptx2.clone()).unwrap();
        let badge_count = opened_pptx2.presentation.slides[0]
            .shape_names
            .values()
            .filter(|n| n.as_str() == CLASSIFICATION_BADGE_SHAPE_NAME)
            .count();
        assert_eq!(badge_count, 1);
        let det_pptx = inspect_bytes_sensitivity(&pptx2, Some("deck.pptx")).unwrap();
        assert_eq!(det_pptx.display_name, "社外秘");
        assert_eq!(det_pptx.distribution_scope.as_deref(), Some("経営会議限定"));

        // 3. XLSX
        let blank_xlsx = crate::blank::blank_file(crate::Kind::Workbook).unwrap();
        let (xlsx1, xr1) =
            apply_classification_label(&blank_xlsx, Some("budget.xlsx"), &ApplyLabelOptions::new(l2.clone()))
                .unwrap();
        assert_eq!(xr1.format, "xlsx");
        assert!(xr1.visual_locations.contains(&"sheet_print_header".to_string()));
        let det_xlsx = inspect_bytes_sensitivity(&xlsx1, Some("budget.xlsx")).unwrap();
        assert_eq!(det_xlsx.display_name, "社外秘");
        assert_eq!(det_xlsx.distribution_purpose.as_deref(), Some("予算承認"));

        let (_xlsx2, xr2) =
            apply_classification_label(&xlsx1, Some("budget.xlsx"), &ApplyLabelOptions::new(l2.clone()))
                .unwrap();
        assert!(xr2.replaced_existing);

        // 4. Markdown
        let md_src = b"---\ntitle: Architecture\nsensitivity: Internal\n---\n\n# Body\n";
        let (md1, mr1) =
            apply_classification_label(md_src, Some("arch.md"), &ApplyLabelOptions::new(l2))
                .unwrap();
        assert_eq!(mr1.format, "md");
        assert!(mr1.replaced_existing);
        let md_str = String::from_utf8(md1.clone()).unwrap();
        assert!(md_str.contains("title: Architecture"));
        assert!(md_str.contains("# Body"));
        let det_md = inspect_bytes_sensitivity(&md1, Some("arch.md")).unwrap();
        assert_eq!(det_md.display_name, "社外秘");
        assert_eq!(det_md.distribution_scope.as_deref(), Some("経営会議限定"));
        assert_eq!(det_md.distribution_purpose.as_deref(), Some("予算承認"));
    }

    #[test]
    fn apply_and_remove_in_memory_presentation_labels() {
        let label = SensitivityLabel::from_tags(
            vec!["機密性2".to_string(), "完全性2".to_string(), "複製禁止".to_string()],
            Some("nco-gov"),
            None,
        );
        let opts = ApplyLabelOptions::new(label);

        // DOCX in-memory apply & remove
        let mut docx = crate::open(crate::blank::blank_file(crate::Kind::Document).unwrap()).unwrap();
        let rep = apply_classification_to_presentation(&mut docx.presentation, &opts);
        assert_eq!(rep.format, "docx");
        assert!(rep.visual_label_applied);
        assert!(rep.effective_policy.recommend_signature);
        assert_eq!(docx.presentation.flow.as_ref().unwrap().header.len(), 1);
        assert!(SensitivityLabel::from_doc_properties(&docx.presentation.flow.as_ref().unwrap().properties).is_some());
        assert!(remove_classification_from_presentation(&mut docx.presentation));
        assert!(docx.presentation.flow.as_ref().unwrap().header.is_empty());
        assert!(SensitivityLabel::from_doc_properties(&docx.presentation.flow.as_ref().unwrap().properties).is_none());

        // PPTX in-memory apply & remove
        let mut pptx = crate::open(crate::blank::blank_file(crate::Kind::Presentation).unwrap()).unwrap();
        let rep = apply_classification_to_presentation(&mut pptx.presentation, &opts);
        assert_eq!(rep.format, "pptx");
        assert!(pptx.presentation.slides[0].shape_names.values().any(|n| n == CLASSIFICATION_BADGE_SHAPE_NAME));
        assert!(remove_classification_from_presentation(&mut pptx.presentation));
        assert!(!pptx.presentation.slides[0].shape_names.values().any(|n| n == CLASSIFICATION_BADGE_SHAPE_NAME));
        assert!(SensitivityLabel::from_doc_properties(&pptx.presentation.properties).is_none());

        // XLSX in-memory apply & remove
        let mut xlsx = crate::open(crate::blank::blank_file(crate::Kind::Workbook).unwrap()).unwrap();
        let rep = apply_classification_to_presentation(&mut xlsx.presentation, &opts);
        assert_eq!(rep.format, "xlsx");
        assert!(remove_classification_from_presentation(&mut xlsx.presentation));
        assert!(SensitivityLabel::from_doc_properties(&xlsx.presentation.workbook.as_ref().unwrap().properties).is_none());
    }

    #[test]
    fn public_release_cleanup_strips_nco_c1_and_refuses_confidential_by_default() {
        // 1. NCO 機密性1 (strip_on_publish=true) on DOCX -> stripped & sanitized + prefix removed
        let blank_docx = crate::blank::blank_file(crate::Kind::Document).unwrap();
        let c1 = SensitivityLabel::from_tags(vec!["機密性1".to_string()], Some("nco-gov"), None);
        let (labeled_c1, _) = apply_classification_label(
            &blank_docx,
            Some("公表資料.docx"),
            &ApplyLabelOptions::new(c1),
        )
        .unwrap();

        let (public_docx, rep) = remove_classification_label(
            &labeled_c1,
            Some("【機１】公表資料.docx"),
            &RemoveLabelOptions::default(),
        )
        .unwrap();
        assert_eq!(rep.format, "docx");
        assert!(rep.classification_removed);
        assert!(rep.sanitized);
        assert_eq!(rep.suggested_public_filename.as_deref(), Some("公表資料.docx"));
        assert!(inspect_bytes_sensitivity(&public_docx, Some("公表資料.docx")).is_none());
        let opened = crate::open(public_docx).unwrap();
        assert!(opened.presentation.flow.as_ref().unwrap().header.is_empty());

        // 2. NCO 機密性2 -> refused unless allow_confidential=true
        let c2 = SensitivityLabel::from_tags(
            vec!["機密性2".to_string(), "複製禁止".to_string()],
            Some("nco-gov"),
            None,
        );
        let (labeled_c2, _) = apply_classification_label(
            &blank_docx,
            Some("秘密計画.docx"),
            &ApplyLabelOptions::new(c2),
        )
        .unwrap();
        let err = remove_classification_label(
            &labeled_c2,
            Some("【機２】秘密計画.docx"),
            &RemoveLabelOptions::default(),
        )
        .unwrap_err();
        assert!(err.contains("allow_confidential"), "err={err}");

        let (forced, rep_forced) = remove_classification_label(
            &labeled_c2,
            Some("【機２】秘密計画.docx"),
            &RemoveLabelOptions {
                allow_confidential: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(rep_forced.classification_removed);
        assert!(inspect_bytes_sensitivity(&forced, Some("秘密計画.docx")).is_none());

        // 3. Markdown block-list frontmatter cleanup removes empty frontmatter cleanly
        let md_c1 = b"---\nclassification_profile: nco-gov\nclassification_tags:\n  - \xe6\xa9\x9f\xe5\xaf\x86\xe6\x80\xa71\n---\n\n# Public Notice\n";
        let (public_md, rep_md) = remove_classification_label(
            md_c1,
            Some("【機１】notice.md"),
            &RemoveLabelOptions::default(),
        )
        .unwrap();
        assert_eq!(rep_md.format, "md");
        assert!(rep_md.classification_removed);
        assert_eq!(rep_md.suggested_public_filename.as_deref(), Some("notice.md"));
        let md_text = String::from_utf8(public_md).unwrap();
        assert!(!md_text.contains("---"), "empty frontmatter should be removed: {md_text}");
        assert!(md_text.contains("# Public Notice"));
    }

    #[cfg(all(not(target_family = "wasm"), feature = "form-pdf"))]
    #[test]
    fn pdf_japanese_classification_banner_embeds_subset_font_replaces_and_strips() {
        // Minimal 2-page PDF (page 1 portrait, page 2 landscape) to exercise mixed sizes.
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.7\n");
        let objs: Vec<&[u8]> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>",
            b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 5 0 R >>",
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 842 595] /Contents 5 0 R >>",
            b"<< /Length 22 >>\nstream\n0 0 0 rg 10 10 5 5 re f\nendstream",
        ];
        let mut offsets = Vec::new();
        for (i, body) in objs.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for off in offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1)
                .as_bytes(),
        );

        let mut label = SensitivityLabel::from_tags(
            vec!["機密性2".to_string(), "完全性2".to_string(), "複製禁止".to_string()],
            Some("nco-gov"),
            None,
        );
        label.distribution_scope = Some("情報システム課限り".to_string());
        label.distribution_purpose = Some("予算審議用".to_string());

        let (stamped, rep) = apply_classification_label(
            &pdf,
            Some("計画.pdf"),
            &ApplyLabelOptions::new(label),
        )
        .unwrap();
        assert_eq!(rep.format, "pdf");
        assert!(rep.visual_label_applied);
        assert!(rep.visual_locations.contains(&"pdf_header".to_string()));
        assert!(rep.visual_locations.contains(&"pdf_footer".to_string()));
        assert_eq!(rep.suggested_filename.as_deref(), Some("【機２】計画.pdf"));

        // Verify metadata round-trip.
        let det = inspect_bytes_sensitivity(&stamped, Some("計画.pdf")).unwrap();
        assert_eq!(det.display_name, "機密性2");
        assert_eq!(det.distribution_scope.as_deref(), Some("情報システム課限り"));
        assert_eq!(det.distribution_purpose.as_deref(), Some("予算審議用"));

        // When an embeddable CJK font is available on the host, verify Form XObject + Type0 + ToUnicode CMap.
        if rep
            .note
            .as_deref()
            .is_some_and(|n| n.contains("embedded subset Unicode font"))
        {
            let mut c = ibis_pdf::PdfContainer::from_bytes(stamped.clone()).unwrap();
            let pages = ibis_pdf::scene::collect_pages(&mut c).unwrap();
            assert_eq!(pages.len(), 2);

            let mut found_tounicode_kanji = false;
            for p in &pages {
                let pobj = c.resolve(p.object_id).unwrap();
                let res = c.deref(pobj.as_dict().unwrap().get(b"Resources").unwrap()).unwrap();
                let xobjs = c.deref(res.as_dict().unwrap().get(b"XObject").unwrap()).unwrap();
                let xo_ref = xobjs
                    .as_dict()
                    .unwrap()
                    .get(b"XO_SoraneCL")
                    .expect("XO_SoraneCL Form XObject attached to page");
                let xo = c.deref(xo_ref).unwrap();
                let ibis_pdf::CosObj::Stream { dict: xdict, .. } = xo else {
                    panic!("XO_SoraneCL must be a Form XObject stream");
                };
                let xres = c.deref(xdict.get(b"Resources").unwrap()).unwrap();
                let xfonts = c.deref(xres.as_dict().unwrap().get(b"Font").unwrap()).unwrap();
                for (_, fref) in xfonts.as_dict().unwrap().entries() {
                    let fobj = c.deref(fref).unwrap();
                    let fdict = fobj.as_dict().unwrap();
                    assert_eq!(fdict.get_name(b"Subtype"), Some(b"Type0".as_slice()));
                    if let Some(tu_ref) = fdict.get(b"ToUnicode")
                        && let Ok(ibis_pdf::CosObj::Stream { dict: tdict, data: tdata }) =
                            c.deref(tu_ref)
                        && let Ok(cmap_bytes) = c.decode_stream(&tdict, &tdata)
                    {
                        let cmap = String::from_utf8_lossy(&cmap_bytes).to_ascii_uppercase();
                        // U+6A5F = 機, U+60C5 = 情
                        if cmap.contains("6A5F") && cmap.contains("60C5") {
                            found_tounicode_kanji = true;
                        }
                    }
                }
            }
            assert!(
                found_tounicode_kanji,
                "embedded Type0 font ToUnicode CMap should map Japanese banner glyphs (機/情)"
            );
        }

        // Re-applying with NCO 機密性1 replaces idempotently.
        let c1 = SensitivityLabel::from_tags(vec!["機密性1".to_string()], Some("nco-gov"), None);
        let (relabeled, rep2) = apply_classification_label(
            &stamped,
            Some("【機１】計画.pdf"),
            &ApplyLabelOptions::new(c1),
        )
        .unwrap();
        assert!(rep2.replaced_existing);

        // Public-release cleanup removes both banner stream and /XO_SoraneCL XObject + font.
        let (public_pdf, rep_strip) = remove_classification_label(
            &relabeled,
            Some("【機１】計画.pdf"),
            &RemoveLabelOptions::default(),
        )
        .unwrap();
        assert!(rep_strip.classification_removed);
        assert_eq!(rep_strip.suggested_public_filename.as_deref(), Some("計画.pdf"));
        assert!(inspect_bytes_sensitivity(&public_pdf, Some("計画.pdf")).is_none());

        let mut c = ibis_pdf::PdfContainer::from_bytes(public_pdf).unwrap();
        let pages = ibis_pdf::scene::collect_pages(&mut c).unwrap();
        for p in &pages {
            let pobj = c.resolve(p.object_id).unwrap();
            if let Some(res_obj) = pobj.as_dict().unwrap().get(b"Resources")
                && let Ok(res) = c.deref(res_obj)
                && let Some(xobj) = res.as_dict().unwrap().get(b"XObject")
                && let Ok(xobjs) = c.deref(xobj)
            {
                assert!(
                    xobjs.as_dict().unwrap().get(b"XO_SoraneCL").is_none(),
                    "XO_SoraneCL must be purged after public-release cleanup"
                );
            }
        }
    }
}

/// Options controlling [`remove_classification_label`] (public-release / `strip_on_publish` cleanup).
#[derive(Clone, Debug)]
pub struct RemoveLabelOptions {
    /// Also sanitize author/comments/hidden data on OOXML and strip `/Info` metadata on PDF (default `true`).
    pub sanitize: bool,
    /// Detailed OOXML sanitization flags (`preserve_sensitivity_metadata` is always forced `false`).
    pub ooxml_sanitize: crate::sanitize::SanitizeOptions,
    /// Permit stripping labels from `Confidential`/`Restricted` or `block_external_ai`/`require_encryption`
    /// documents (default `false`, preventing accidental declassification during public release).
    pub allow_confidential: bool,
    /// Optional custom taxonomy used to resolve policies and strip custom filename prefixes.
    pub taxonomy: Option<ClassificationTaxonomy>,
}

impl Default for RemoveLabelOptions {
    fn default() -> Self {
        let mut ooxml_sanitize = crate::sanitize::SanitizeOptions::default();
        ooxml_sanitize.preserve_sensitivity_metadata = false;
        Self {
            sanitize: true,
            ooxml_sanitize,
            allow_confidential: false,
            taxonomy: None,
        }
    }
}

/// Summary returned by [`remove_classification_label`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveLabelReport {
    pub format: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_label: Option<SensitivityLabel>,
    pub classification_removed: bool,
    pub sanitized: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_public_filename: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Strip Sorane-managed classification metadata, visual badges/headers/footers, and
/// optionally sanitize personal/hidden metadata to produce a clean public-release copy
/// (fulfilling NCO Unified Standards 3.1.1(1)-2 `strip_on_publish` for 機密性1 / Public).
///
/// Refuses documents classified as `Confidential`/`Restricted` or carrying `block_external_ai`
/// / `require_encryption` tags unless `opts.allow_confidential` is explicitly set to `true`.
pub fn remove_classification_label(
    bytes: &[u8],
    filename: Option<&str>,
    opts: &RemoveLabelOptions,
) -> Result<(Vec<u8>, RemoveLabelReport), String> {
    if crate::is_encrypted(bytes) {
        return Err(
            "document is encrypted; decrypt before preparing a public-release copy".to_string(),
        );
    }

    let taxonomy = opts
        .taxonomy
        .clone()
        .unwrap_or_else(ClassificationTaxonomy::builtin_default);

    let mut previous_label = crate::sensitivity::inspect_bytes_sensitivity(bytes, filename);
    if let Some(ref mut lbl) = previous_label {
        lbl.resolve_with_taxonomy(&taxonomy);
    }

    if let Some(ref lbl) = previous_label
        && !opts.allow_confidential
    {
        let blocked_by_policy = lbl
            .effective_policy
            .as_ref()
            .is_some_and(|p| p.block_external_ai || p.require_encryption);
        if lbl.level.requires_dlp_guard() || blocked_by_policy {
            return Err(format!(
                "refusing to strip classification label '{}' (level={}) for public release; pass allow_confidential=true only after authorized declassification",
                lbl.display_name,
                lbl.level.as_str()
            ));
        }
    }

    let suggested_public_filename = filename
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|name| crate::classification_taxonomy::strip_filename_prefix(name, &taxonomy));

    let ext = filename
        .and_then(|n| n.rsplit_once('.'))
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();

    let mut warnings = Vec::new();
    if let Some(ref lbl) = previous_label
        && lbl.label_id.is_some()
    {
        warnings.push(
            "Microsoft Purview (MSIP_Label_*) properties were detected; sanitize=true removes custom properties from OOXML.".to_string(),
        );
    }

    if bytes.starts_with(b"%PDF-") || ext == "pdf" {
        let strip_opts = ibis_pdf::page_ops::ClassificationBannerOptions {
            header_text: None,
            footer_text: None,
            rgb: [0.0, 0.0, 0.0],
            font_size_pt: 8.5,
            info_entries: Vec::new(),
            remove_info_keys: ALL_SORANE_PROPERTY_NAMES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
        };
        let (mut out, rep) = ibis_pdf::page_ops::apply_classification_banner(bytes, &strip_opts)
            .map_err(|e| e.to_string())?;
        let mut sanitized = false;
        if opts.sanitize {
            let mut c = ibis_pdf::PdfContainer::from_bytes(out.clone()).map_err(|e| e.to_string())?;
            let page_count = ibis_pdf::scene::collect_pages(&mut c)
                .map_err(|e| e.to_string())?
                .len();
            let specs: Vec<ibis_pdf::page_ops::PageTransformSpec> = (1..=page_count)
                .map(|p| ibis_pdf::page_ops::PageTransformSpec {
                    page_1based: p,
                    rotate_delta_deg: 0,
                })
                .collect();
            out = ibis_pdf::page_ops::transform_pages(&out, &specs, true)
                .map_err(|e| e.to_string())?;
            sanitized = true;
        }
        let classification_removed = rep.replaced_existing || previous_label.is_some();
        return Ok((
            out,
            RemoveLabelReport {
                format: "pdf".to_string(),
                previous_label,
                classification_removed,
                sanitized,
                suggested_public_filename,
                warnings,
            },
        ));
    }

    if bytes.starts_with(b"PK\x03\x04") || matches!(ext.as_str(), "docx" | "pptx" | "xlsx") {
        let mut opened = crate::open(bytes.to_vec()).map_err(|e| e.to_string())?;
        let format = if opened.presentation.flow.is_some() {
            "docx"
        } else if opened.presentation.workbook.is_some() {
            "xlsx"
        } else {
            "pptx"
        }
        .to_string();
        let removed_in_mem = remove_classification_from_presentation(&mut opened.presentation);
        let mut out = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .map_err(|e| e.to_string())?;
        let mut sanitized = false;
        if opts.sanitize {
            let mut san_opts = opts.ooxml_sanitize;
            san_opts.preserve_sensitivity_metadata = false;
            let (clean, _) = crate::sanitize::sanitize_ooxml(&out, san_opts)?;
            out = clean;
            sanitized = true;
        }
        let classification_removed = removed_in_mem || previous_label.is_some();
        return Ok((
            out,
            RemoveLabelReport {
                format,
                previous_label,
                classification_removed,
                sanitized,
                suggested_public_filename,
                warnings,
            },
        ));
    }

    if matches!(ext.as_str(), "md" | "markdown")
        || bytes.starts_with(b"---\n")
        || bytes.starts_with(b"---\r\n")
    {
        let raw = std::str::from_utf8(bytes)
            .map_err(|_| "Markdown file is not valid UTF-8".to_string())?;
        let (bom, text) = match raw.strip_prefix('\u{feff}') {
            Some(rest) => ("\u{feff}", rest),
            None => ("", raw),
        };
        let mut removed = false;
        let out_str = if let Some(after_open) = text
            .strip_prefix("---\n")
            .or_else(|| text.strip_prefix("---\r\n"))
        {
            let mut found_end = None;
            let mut offset = 0usize;
            for line in after_open.split_inclusive('\n') {
                let trimmed = line.trim();
                if trimmed == "---" || trimmed == "..." {
                    found_end = Some((offset, offset + line.len()));
                    break;
                }
                offset += line.len();
            }
            if let Some((fm_end, body_start)) = found_end {
                let fm_block = &after_open[..fm_end];
                let mut kept_fm_lines = Vec::new();
                let mut skipping_managed_block = false;
                for line in fm_block.lines() {
                    if skipping_managed_block && (line.starts_with(' ') || line.starts_with('\t')) {
                        continue;
                    }
                    if is_managed_markdown_key(line) {
                        removed = true;
                        skipping_managed_block = true;
                    } else {
                        skipping_managed_block = false;
                        kept_fm_lines.push(line);
                    }
                }
                let body = &after_open[body_start..];
                if kept_fm_lines.iter().all(|l| l.trim().is_empty()) {
                    format!("{bom}{}", body.trim_start_matches(['\r', '\n']))
                } else {
                    let mut buf = String::with_capacity(raw.len());
                    buf.push_str(bom);
                    buf.push_str("---\n");
                    for line in kept_fm_lines {
                        buf.push_str(line);
                        buf.push('\n');
                    }
                    buf.push_str("---\n");
                    buf.push_str(body);
                    buf
                }
            } else {
                raw.to_string()
            }
        } else {
            raw.to_string()
        };
        return Ok((
            out_str.into_bytes(),
            RemoveLabelReport {
                format: "md".to_string(),
                previous_label,
                classification_removed: removed,
                sanitized: false,
                suggested_public_filename,
                warnings,
            },
        ));
    }

    Err(format!(
        "unsupported format for public-release label cleanup (ext={ext:?}); expected docx, pptx, xlsx, pdf, or md"
    ))
}
