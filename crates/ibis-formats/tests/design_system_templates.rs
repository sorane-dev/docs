// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Integration tests for the unified design-system document & presentation
//! template foundation (Phase 1: multi-DS DOCX, Phase 2: single-source DOCX+PPTX
//! metadata badges & footer, Phase 3: declarative `styles.yaml` / `layouts.yaml`).

use ibis_doc_model::{Block, BorderStyle, Rgb, ShapeKind};
use ibis_formats::markdown::{
    open_markdown, open_markdown_presentation, open_markdown_presentation_with_design_system_dirs,
    open_markdown_with_design_system_dirs,
};

fn collect_body_text(blocks: &[Block]) -> String {
    let mut out = String::new();
    for block in blocks {
        match block {
            Block::Paragraph(p) => {
                out.push_str(&p.text());
                out.push('\n');
            }
            Block::Table(t) => {
                for row in &t.rows {
                    for cell in &row.cells {
                        out.push_str(&collect_body_text(&cell.blocks));
                    }
                }
            }
        }
    }
    out
}

fn collect_slide_text(slide: &ibis_doc_model::Slide) -> String {
    let mut out = String::new();
    for shape in &slide.shapes {
        let body = match &shape.kind {
            ShapeKind::Auto(auto) => auto.text.as_ref(),
            ShapeKind::TextBox(tb) => Some(tb),
            _ => None,
        };
        if let Some(body) = body {
            for p in &body.paragraphs {
                for r in &p.runs {
                    out.push_str(&r.text);
                }
                out.push('\n');
            }
        }
    }
    out
}

#[test]
fn multi_design_system_presets_apply_distinct_docx_profiles() {
    // 1. GOV.UK: TopSolidBar + BottomRule H1 + BottomThin H2 + SolidHeader table + "Contents"
    let govuk_md = r#"---
design_system: gov-uk
doc_template: guideline
doc_number: GOV-UK-042
series: Service Standard Guidance
title: Accessible Government Forms
subtitle: Design and Delivery Manual
date: 2026-06-01
organization: Government Digital Service
normative_status: Normative
---

::: toc

# 1 Overview

## 1.1 Scope

| Role | Responsibility |
| :--- | :--- |
| Service Owner | Accountable for compliance |
"#;
    let govuk = open_markdown(govuk_md.as_bytes().to_vec()).expect("open gov-uk docx");
    let flow = govuk.presentation.flow.as_ref().expect("gov-uk flow");
    assert!(flow.title_page);
    let body = collect_body_text(&flow.body);
    assert!(body.contains("GOV-UK-042"));
    assert!(body.contains("Normative"));
    assert!(body.contains("Contents"), "GOV.UK TOC title should be 'Contents'");

    // H1 has bottom rule (border index 2) with GOV.UK blue #1D70B8
    let h1 = flow.styles.styles.get("Heading1").expect("Heading1");
    let h1_bottom = h1.para.borders[2].flatten().expect("GOV.UK H1 bottom border");
    assert_eq!(h1_bottom.color, Rgb(0x1D70B8));

    // H2 has thin bottom rule (border index 2), NOT top dotted
    let h2 = flow.styles.styles.get("Heading2").expect("Heading2");
    assert!(h2.para.borders[0].flatten().is_none());
    assert!(h2.para.borders[2].flatten().is_some());

    // Footer uses "Page " prefix
    let footer = collect_body_text(&flow.footer);
    assert!(footer.contains("Page "), "GOV.UK footer should use 'Page ': {footer}");

    // 2. Carbon: LeftAccentStripe + LeftAccentBar H1 + TopSolid H2 + SolidHeader table
    let carbon_md = govuk_md.replace("design_system: gov-uk", "design_system: carbon");
    let carbon = open_markdown(carbon_md.as_bytes().to_vec()).expect("open carbon docx");
    let cflow = carbon.presentation.flow.as_ref().expect("carbon flow");
    let ch1 = cflow.styles.styles.get("Heading1").expect("Carbon Heading1");
    assert!(
        ch1.para.borders[3].flatten().is_some(),
        "Carbon H1 should have a left accent bar"
    );
    let ch2 = cflow.styles.styles.get("Heading2").expect("Carbon Heading2");
    assert_eq!(
        ch2.para.borders[0].flatten().map(|b| b.style),
        Some(BorderStyle::Single),
        "Carbon H2 should have a solid top rule"
    );

    // 3. Academic: MinimalRule + MinimalHorizontal table + "Table of Contents"
    let acad_md = govuk_md.replace("design_system: gov-uk", "design_system: academic");
    let acad = open_markdown(acad_md.as_bytes().to_vec()).expect("open academic docx");
    let aflow = acad.presentation.flow.as_ref().expect("academic flow");
    let abody = collect_body_text(&aflow.body);
    assert!(
        abody.contains("Table of Contents"),
        "Academic TOC title should be 'Table of Contents'"
    );
    let ah2 = aflow.styles.styles.get("Heading2").expect("Academic Heading2");
    assert!(ah2.para.borders[0].flatten().is_none());
    assert!(ah2.para.borders[2].flatten().is_none());
}

#[test]
fn single_source_markdown_propagates_document_meta_to_both_docx_and_pptx() {
    let md = r#"---
design_system: dads
doc_template: ds-guideline
ds_number: DS-671.1
series: デジタル社会推進実践ガイドブック
title: ユーザビリティ導入ガイドブック
subtitle: Introduction to Usability
normative_status: Informative
status: draft
version: v0.4
sensitivity: internal
---

# ユーザビリティ導入ガイドブック

デジタル社会推進実践ガイドブック

---

# 1. 基本原則

利用者中心の設計とアクセシビリティ確保のための基本原則を整理します。

- アクセシビリティファースト
- 人間中心設計（HCD）
- 継続的なユーザビリティ評価と改善
"#;

    // 1. DOCX export
    let docx = open_markdown(md.as_bytes().to_vec()).expect("open single-source docx");
    let flow = docx.presentation.flow.as_ref().expect("docx flow");
    let docx_body = collect_body_text(&flow.body);
    assert!(docx_body.contains("DS-671.1"));
    assert!(docx_body.contains("Informative"));
    assert!(docx_body.contains("DRAFT  v0.4"));
    assert_eq!(flow.watermark.as_ref().map(|w| w.text.as_str()), Some("DRAFT"));

    // 2. PPTX export from the exact same Markdown source
    let pptx = open_markdown_presentation(md.as_bytes().to_vec()).expect("open single-source pptx");
    assert!(pptx.presentation.slides.len() >= 2, "expected cover + content slide");

    // Cover slide carries DS number, Informative, and DRAFT badges
    let cover_text = collect_slide_text(&pptx.presentation.slides[0]);
    assert!(
        cover_text.contains("DS-671.1"),
        "PPTX cover should include DS number badge: {cover_text}"
    );
    assert!(
        cover_text.contains("Informative"),
        "PPTX cover should include Informative badge: {cover_text}"
    );
    assert!(
        cover_text.contains("DRAFT  v0.4"),
        "PPTX cover should include DRAFT badge: {cover_text}"
    );

    // Content slide carries DRAFT badge and automatic running doc title footer
    let slide2_text = collect_slide_text(&pptx.presentation.slides[1]);
    assert!(
        slide2_text.contains("DRAFT  v0.4"),
        "PPTX content slide should show DRAFT badge: {slide2_text}"
    );
    assert!(
        slide2_text.contains("DS-671.1  ユーザビリティ導入ガイドブック"),
        "PPTX content slide should show running doc title footer: {slide2_text}"
    );

    // Save both to OOXML packages and verify valid ZIP output
    let docx_bytes = docx
        .source
        .save(&docx.presentation, Default::default())
        .expect("save docx");
    let pptx_bytes = pptx
        .source
        .save(&pptx.presentation, Default::default())
        .expect("save pptx");
    assert!(docx_bytes.starts_with(b"PK\x03\x04"));
    assert!(pptx_bytes.starts_with(b"PK\x03\x04"));
}

#[test]
fn custom_design_system_styles_yaml_and_layouts_yaml_drive_docx_and_pptx() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ds_dir = tmp.path().join("DesignSystems/acme-gov");
    std::fs::create_dir_all(&ds_dir).unwrap();

    std::fs::write(
        ds_dir.join("tokens.yaml"),
        r##"name: "acme-gov"
colors:
  primary: "#0F766E"
  secondary: "#115E59"
  surface: "#FFFFFF"
  surface_subtle: "#CCFBF1"
  text: "#134E4A"
typography:
  font_family: "Noto Sans JP"
  heading_font_family: "Noto Sans JP"
  east_asian_font: "Noto Sans JP"
"##,
    )
    .unwrap();

    std::fs::write(
        ds_dir.join("styles.yaml"),
        r#"document:
  cover_accent: top_solid_bar
  chapter_heading: left_accent_bar
  section_rule: top_dotted
  table_style: solid_header
  toc_title: "目次"
  footer_page_prefix: "p."
"#,
    )
    .unwrap();

    std::fs::write(
        ds_dir.join("layouts.yaml"),
        r#"presentation:
  show_doc_number_badge: true
  show_normative_badge: false
  show_draft_badge: true
  footer_doc_title: false
"#,
    )
    .unwrap();

    let md = r#"---
design_system: acme-gov
doc_template: guideline
doc_number: ACME-100
title: 独自デザインシステム指針
normative_status: Normative
draft: true
---

::: toc

# 1 方針

## 1.1 基準

本文テキストです。

---

# 2 運用

- 項目A
"#;

    // DOCX picks up styles.yaml overrides (left_accent_bar H1, top_dotted H2, toc_title "目次", "p." footer)
    let opened_docx =
        open_markdown_with_design_system_dirs(md.as_bytes().to_vec(), Some(tmp.path()), None)
            .expect("open custom DS docx");
    let flow = opened_docx.presentation.flow.as_ref().expect("custom flow");
    let body = collect_body_text(&flow.body);
    assert!(body.contains("目次"), "custom styles.yaml toc_title should be used");
    let footer = collect_body_text(&flow.footer);
    assert!(footer.contains("p."), "custom styles.yaml footer_page_prefix should be used: {footer}");

    let h1 = flow.styles.styles.get("Heading1").expect("Heading1");
    let h1_left = h1.para.borders[3].flatten().expect("custom H1 left accent bar");
    assert_eq!(h1_left.color, Rgb(0x0F766E));

    let h2 = flow.styles.styles.get("Heading2").expect("Heading2");
    let h2_top = h2.para.borders[0].flatten().expect("custom H2 top dotted border");
    assert_eq!(h2_top.style, BorderStyle::Dotted);
    assert_eq!(h2_top.color, Rgb(0x0F766E));

    // PPTX picks up layouts.yaml overrides (doc_number shown, normative hidden, footer_doc_title false)
    let opened_pptx = open_markdown_presentation_with_design_system_dirs(
        md.as_bytes().to_vec(),
        Some(tmp.path()),
        None,
    )
    .expect("open custom DS pptx");
    let cover_text = collect_slide_text(&opened_pptx.presentation.slides[0]);
    assert!(cover_text.contains("ACME-100"), "doc_number badge should be shown");
    assert!(
        !cover_text.contains("Normative"),
        "layouts.yaml show_normative_badge: false should hide Normative badge"
    );
    assert!(cover_text.contains("DRAFT"), "draft badge should be shown");
    if let Some(slide2) = opened_pptx.presentation.slides.get(1) {
        let s2 = collect_slide_text(slide2);
        assert!(
            !s2.contains("ACME-100  独自デザインシステム指針"),
            "layouts.yaml footer_doc_title: false should suppress auto doc title footer"
        );
    }
}
