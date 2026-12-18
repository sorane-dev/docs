// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! High-level Freedom of Information (情報公開) PDF redaction helpers:
//! - Image decoder bridge (`image::load_from_memory`) so `ibis-pdf` can
//!   destructively black out scanned JPEG/PNG/TIFF/WebP Image XObject pixels.
//! - Vector Japanese/Unicode non-disclosure reason-code overlay rendering
//!   (e.g. `"5条1号"`, `"5条2号イ"`, `"非開示"`) centered inside redacted boxes.

use std::collections::BTreeMap;

use ibis_pdf::PdfContainer;
use ibis_pdf::page_ops::RedactionBox;
use ibis_pdf::redaction::{
    DecodedRaster, RasterColorSpace, generate_foi_review_vector_overlay_pdf,
    stamp_redaction_labels_overlay_pdf,
};
use ibis_pdf::scene::{PageInfo, PdfRect, collect_pages};

use crate::pdf_banner_render::{
    RedactionLabelBox, render_foi_review_overlay_pdf, render_redaction_reason_overlay_pdf,
};

/// Default top banner printed on every page of an FOI approval review preview PDF.
pub const DEFAULT_FOI_REVIEW_BANNER: &str =
    "【決裁確認用・未確定プレビュー / FOI APPROVAL REVIEW ONLY — DO NOT DISCLOSE】";

/// Decode a compressed PDF Image XObject stream (JPEG `/DCTDecode`, JPEG 2000
/// `/JPXDecode`, PNG, TIFF, WebP, BMP) into top-down 8-bit RGB bytes for
/// destructive pixel redaction.
pub fn decode_pdf_image_for_redaction(raw_bytes: &[u8]) -> Option<DecodedRaster> {
    if let Ok(img) = image::load_from_memory(raw_bytes) {
        let rgb = img.to_rgb8();
        let (width, height) = rgb.dimensions();
        return Some(DecodedRaster {
            width,
            height,
            color_space: RasterColorSpace::Rgb,
            pixels: rgb.into_raw(),
        });
    }
    // Fallback to pure-Rust JPEG 2000 (/JPXDecode) decoder (`j2k-rs`).
    if let Ok(preview) = j2k_rs::decode::decode_srgb_preview(raw_bytes, 64_000_000) {
        let count = (preview.width as usize).checked_mul(preview.height as usize)?;
        let rgb = match (preview.color_space, preview.channels) {
            (j2k_rs::ColorSpace::Gray, 1) => {
                let mut out = Vec::with_capacity(count * 3);
                for &g in preview.data.iter().take(count) {
                    out.extend_from_slice(&[g, g, g]);
                }
                out
            }
            (j2k_rs::ColorSpace::Gray, 2) => {
                let mut out = Vec::with_capacity(count * 3);
                for px in preview.data.chunks_exact(2).take(count) {
                    out.extend_from_slice(&[px[0], px[0], px[0]]);
                }
                out
            }
            (j2k_rs::ColorSpace::Rgb, 3) => {
                if preview.data.len() >= count * 3 {
                    preview.data[..count * 3].to_vec()
                } else {
                    return None;
                }
            }
            (j2k_rs::ColorSpace::Rgb, 4) => {
                let mut out = Vec::with_capacity(count * 3);
                for px in preview.data.chunks_exact(4).take(count) {
                    out.extend_from_slice(&px[..3]);
                }
                out
            }
            _ => return None,
        };
        if rgb.len() == count * 3 {
            return Some(DecodedRaster {
                width: preview.width,
                height: preview.height,
                color_space: RasterColorSpace::Rgb,
                pixels: rgb,
            });
        }
    }
    None
}

/// Convert a PDF user-space rectangle (bottom-left origin) to top-down visual
/// page coordinates `(x0, y0, x1, y1)` matching `krilla`'s page coordinate system.
fn pdf_rect_to_visual_top_down(rect: PdfRect, page: &PageInfo) -> (f32, f32, f32, f32) {
    let cb = page.crop_box;
    let (vx0, vy0, vx1, vy1) = match page.rotate % 360 {
        90 => (
            cb.y1 - rect.y1,
            rect.x0 - cb.x0,
            cb.y1 - rect.y0,
            rect.x1 - cb.x0,
        ),
        180 => (
            cb.x1 - rect.x1,
            rect.y0 - cb.y0,
            cb.x1 - rect.x0,
            rect.y1 - cb.y0,
        ),
        270 => (
            rect.y0 - cb.y0,
            cb.x1 - rect.x1,
            rect.y1 - cb.y0,
            cb.x1 - rect.x0,
        ),
        _ => (
            rect.x0 - cb.x0,
            cb.y1 - rect.y1,
            rect.x1 - cb.x0,
            cb.y1 - rect.y0,
        ),
    };
    (vx0.min(vx1), vy0.min(vy1), vx0.max(vx1), vy0.max(vy1))
}

/// Stamp white centered non-disclosure reason labels (e.g. `"5条1号"`) inside
/// redacted black boxes using an embedded subset Unicode/Japanese font.
///
/// If no boxes carry non-empty labels or no embeddable font is available on the
/// current platform (e.g. WASM), returns the input bytes unchanged.
pub fn stamp_redaction_reason_labels(
    pdf_bytes: &[u8],
    labeled_boxes: &[(RedactionBox, String)],
) -> Result<Vec<u8>, String> {
    let mut by_page: BTreeMap<usize, Vec<(PdfRect, String)>> = BTreeMap::new();
    for (rbox, label) in labeled_boxes {
        let trimmed = label.trim();
        if trimmed.is_empty() {
            continue;
        }
        by_page
            .entry(rbox.page_1based)
            .or_default()
            .push((rbox.rect, trimmed.to_string()));
    }
    if by_page.is_empty() {
        return Ok(pdf_bytes.to_vec());
    }

    let mut container =
        PdfContainer::from_bytes(pdf_bytes.to_vec()).map_err(|e| e.to_string())?;
    let pages = collect_pages(&mut container).map_err(|e| e.to_string())?;
    if pages.is_empty() {
        return Ok(pdf_bytes.to_vec());
    }

    let mut overlay_specs: Vec<(f32, f32, Vec<RedactionLabelBox>)> = Vec::new();
    let mut page_overlay_map: BTreeMap<usize, usize> = BTreeMap::new();

    for (page_1based, items) in by_page {
        let Some(page_info) = pages.get(page_1based.saturating_sub(1)) else {
            continue;
        };
        let raw_w = (page_info.crop_box.x1 - page_info.crop_box.x0).max(100.0);
        let raw_h = (page_info.crop_box.y1 - page_info.crop_box.y0).max(100.0);
        let (vis_w, vis_h) = if page_info.rotate % 180 == 90 {
            (raw_h, raw_w)
        } else {
            (raw_w, raw_h)
        };
        let label_boxes: Vec<RedactionLabelBox> = items
            .into_iter()
            .map(|(rect, label)| {
                let (x0, y0, x1, y1) = pdf_rect_to_visual_top_down(rect, page_info);
                RedactionLabelBox {
                    x0,
                    y0,
                    x1,
                    y1,
                    label,
                }
            })
            .collect();
        let overlay_idx = overlay_specs.len();
        overlay_specs.push((vis_w, vis_h, label_boxes));
        page_overlay_map.insert(page_1based, overlay_idx);
    }

    let Some(rendered) = render_redaction_reason_overlay_pdf(&overlay_specs)? else {
        return Ok(pdf_bytes.to_vec());
    };

    stamp_redaction_labels_overlay_pdf(pdf_bytes, &rendered.pdf_bytes, &page_overlay_map)
        .map_err(|e| e.to_string())
}

/// Generate a non-destructive Freedom of Information (決裁確認用) review preview PDF.
///
/// Unlike final surgical redaction, the original document text and imagery remain
/// completely readable underneath translucent crimson boxes, solid red outlines,
/// reason-code pill tags (e.g. `"5条1号"`), and a top review-only warning banner so
/// supervisors and legal reviewers can verify every planned mask before approving
/// permanent black-out.
///
/// On platforms without `krilla` / system fonts (such as WASM), automatically falls
/// back to [`generate_foi_review_vector_overlay_pdf`] (pure-PDF `/ExtGState` translucent
/// crimson boxes + red outlines + top review stripe).
pub fn generate_foi_review_preview_pdf(
    original_pdf_bytes: &[u8],
    labeled_boxes: &[(RedactionBox, String)],
    header_banner: Option<&str>,
) -> Result<Vec<u8>, String> {
    let mut container =
        PdfContainer::from_bytes(original_pdf_bytes.to_vec()).map_err(|e| e.to_string())?;
    let pages = collect_pages(&mut container).map_err(|e| e.to_string())?;
    if pages.is_empty() {
        return Ok(original_pdf_bytes.to_vec());
    }

    let mut by_page: BTreeMap<usize, Vec<(PdfRect, String)>> = BTreeMap::new();
    for (rbox, label) in labeled_boxes {
        by_page
            .entry(rbox.page_1based)
            .or_default()
            .push((rbox.rect, label.trim().to_string()));
    }

    let banner = header_banner.or(Some(DEFAULT_FOI_REVIEW_BANNER));
    let mut overlay_specs: Vec<(f32, f32, Vec<RedactionLabelBox>)> = Vec::with_capacity(pages.len());
    let mut page_overlay_map: BTreeMap<usize, usize> = BTreeMap::new();

    for (idx, page_info) in pages.iter().enumerate() {
        let page_1based = idx + 1;
        let raw_w = (page_info.crop_box.x1 - page_info.crop_box.x0).max(100.0);
        let raw_h = (page_info.crop_box.y1 - page_info.crop_box.y0).max(100.0);
        let (vis_w, vis_h) = if page_info.rotate % 180 == 90 {
            (raw_h, raw_w)
        } else {
            (raw_w, raw_h)
        };
        let label_boxes: Vec<RedactionLabelBox> = by_page
            .remove(&page_1based)
            .unwrap_or_default()
            .into_iter()
            .map(|(rect, label)| {
                let (x0, y0, x1, y1) = pdf_rect_to_visual_top_down(rect, page_info);
                RedactionLabelBox {
                    x0,
                    y0,
                    x1,
                    y1,
                    label,
                }
            })
            .collect();
        let overlay_idx = overlay_specs.len();
        overlay_specs.push((vis_w, vis_h, label_boxes));
        page_overlay_map.insert(page_1based, overlay_idx);
    }

    let Some(rendered) = render_foi_review_overlay_pdf(&overlay_specs, banner)? else {
        let plain_boxes: Vec<RedactionBox> = labeled_boxes.iter().map(|(b, _)| *b).collect();
        return generate_foi_review_vector_overlay_pdf(original_pdf_bytes, &plain_boxes)
            .map_err(|e| e.to_string());
    };

    stamp_redaction_labels_overlay_pdf(original_pdf_bytes, &rendered.pdf_bytes, &page_overlay_map)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_jpeg_stream_for_destructive_pdf_image_redaction() {
        // Generate an 8x8 white JPEG in memory and verify decode_pdf_image_for_redaction.
        let img = image::RgbImage::from_pixel(8, 8, image::Rgb([255, 255, 255]));
        let mut jpeg_bytes = Vec::new();
        img.write_to(
            &mut std::io::Cursor::new(&mut jpeg_bytes),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
        let decoded = decode_pdf_image_for_redaction(&jpeg_bytes).expect("decode jpeg");
        assert_eq!(decoded.width, 8);
        assert_eq!(decoded.height, 8);
        assert_eq!(decoded.pixels.len(), 8 * 8 * 3);
        assert!(decoded.pixels[0] > 240);
    }

    #[test]
    fn decodes_jp2_stream_for_destructive_pdf_image_redaction() {
        let pixels = vec![245u8; 8 * 8 * 3];
        let jp2 = j2k_rs::encode_jp2(
            &pixels,
            8,
            8,
            j2k_rs::PixelFormat::Rgb8,
            &j2k_rs::EncodeOptions::default(),
        )
        .unwrap();
        let decoded = decode_pdf_image_for_redaction(&jp2).expect("decode jp2");
        assert_eq!(decoded.width, 8);
        assert_eq!(decoded.height, 8);
        assert_eq!(decoded.pixels.len(), 8 * 8 * 3);
        assert!(decoded.pixels[0] > 220);
    }

    #[cfg(all(not(target_family = "wasm"), feature = "form-pdf"))]
    #[test]
    fn stamps_japanese_foi_reason_label_inside_redacted_box() {
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.7\n");
        let objs: Vec<&[u8]> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>",
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R >>",
            b"<< /Length 31 >>\nstream\n0 0 0 rg 72 716 120 18 re f\nendstream",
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

        let labeled = stamp_redaction_reason_labels(
            &pdf,
            &[(
                RedactionBox {
                    page_1based: 1,
                    rect: PdfRect {
                        x0: 72.0,
                        y0: 716.0,
                        x1: 192.0,
                        y1: 734.0,
                    },
                },
                "5条1号".to_string(),
            )],
        )
        .unwrap();

        let mut c = PdfContainer::from_bytes(labeled).unwrap();
        let pages = collect_pages(&mut c).unwrap();
        let pobj = c.resolve(pages[0].object_id).unwrap();
        let res = c.deref(pobj.as_dict().unwrap().get(b"Resources").unwrap()).unwrap();
        let xobjs = c.deref(res.as_dict().unwrap().get(b"XObject").unwrap()).unwrap();
        assert!(xobjs.as_dict().unwrap().get(b"XO_SoraneRedLbl").is_some());
    }

    #[cfg(all(not(target_family = "wasm"), feature = "form-pdf"))]
    #[test]
    fn generates_translucent_foi_review_preview_pdf_preserving_readable_original_text() {
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.7\n");
        let stream = b"BT /F1 12 Tf 72 720 Td (Tel: 090-1234-5678) Tj ET\n";
        let objs: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
            format!(
                "<< /Length {} >>\nstream\n{}endstream",
                stream.len(),
                std::str::from_utf8(stream).unwrap()
            )
            .into_bytes(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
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

        let preview = generate_foi_review_preview_pdf(
            &pdf,
            &[(
                RedactionBox {
                    page_1based: 1,
                    rect: PdfRect {
                        x0: 70.0,
                        y0: 714.0,
                        x1: 210.0,
                        y1: 734.0,
                    },
                },
                "5条1号".to_string(),
            )],
            None,
        )
        .unwrap();

        // Overlay XObject must be present AND original text must remain readable for approvers!
        let mut c = PdfContainer::from_bytes(preview.clone()).unwrap();
        let pages = collect_pages(&mut c).unwrap();
        let pobj = c.resolve(pages[0].object_id).unwrap();
        let res = c.deref(pobj.as_dict().unwrap().get(b"Resources").unwrap()).unwrap();
        let xobjs = c.deref(res.as_dict().unwrap().get(b"XObject").unwrap()).unwrap();
        assert!(xobjs.as_dict().unwrap().get(b"XO_SoraneRedLbl").is_some());

        let extracted = ibis_pdf::redaction::find_pdf_redaction_candidates(
            &preview,
            &ibis_pdf::redaction::CandidateSearchOptions {
                custom_phrases: vec!["090-1234-5678".to_string()],
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            !extracted.is_empty(),
            "review preview PDF must preserve readable underlying text for approvers"
        );
    }
}
