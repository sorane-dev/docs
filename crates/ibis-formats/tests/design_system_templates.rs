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

#[test]
fn docx_roundtrip_strips_generated_cover_and_toc_chrome() {
    let md = include_str!("../../../docs/templates/dads-ds-guideline.md");
    let opened = open_markdown(md.as_bytes().to_vec()).expect("open public DADS markdown");
    let docx_bytes = opened
        .source
        .save(&opened.presentation, Default::default())
        .expect("save docx");
    let reopened = ibis_formats::read(&docx_bytes).expect("read saved docx");
    let exported_md =
        ibis_formats::markdown::export_presentation_to_markdown(&reopened).expect("export md");

    // Frontmatter and TOC directive are preserved, while synthetic cover/CONTENTS chrome is omitted
    assert!(exported_md.contains("doc_template: ds-guideline"), "{exported_md}");
    assert!(exported_md.contains("ds_number: DS-000.0"), "{exported_md}");
    assert!(exported_md.contains("::: toc"), "TOC directive should roundtrip:\n{exported_md}");
    assert!(
        !exported_md.contains("\nCONTENTS\n"),
        "synthetic CONTENTS heading should be stripped on roundtrip:\n{exported_md}"
    );
    assert!(
        !exported_md.contains("Practice Guidebook Template\n\n2026年"),
        "synthetic cover page paragraphs should not duplicate into body:\n{exported_md}"
    );
    assert!(exported_md.contains("標準ガイドラインにおける本文書の位置づけ"));
}

#[test]
fn custom_design_system_cover_logo_and_background_embed_in_docx_and_pptx() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ds_dir = tmp.path().join("DesignSystems/logo-brand");
    std::fs::create_dir_all(&ds_dir).unwrap();

    // Synthesize tiny valid PNG assets (no external fixtures required)
    let mut logo_img = image::RgbaImage::from_pixel(64, 24, image::Rgba([0, 23, 193, 255]));
    logo_img.save(ds_dir.join("logo.png")).unwrap();
    let bg_img = image::RgbaImage::from_pixel(128, 48, image::Rgba([232, 241, 254, 255]));
    bg_img.save(ds_dir.join("cover-bg.png")).unwrap();
    let _ = &mut logo_img;

    std::fs::write(
        ds_dir.join("tokens.yaml"),
        "name: \"logo-brand\"\ncolors:\n  primary: \"#0017C1\"\n  text: \"#1A1A1C\"\n",
    )
    .unwrap();
    std::fs::write(
        ds_dir.join("styles.yaml"),
        "document:\n  cover_logo: logo.png\n  cover_logo_height_mm: 14\n  cover_background: cover-bg.png\n",
    )
    .unwrap();
    std::fs::write(
        ds_dir.join("layouts.yaml"),
        "presentation:\n  cover_logo: logo.png\n",
    )
    .unwrap();

    let md = "---\ndesign_system: logo-brand\ndoc_template: guideline\ndoc_number: LB-01\ntitle: ロゴ付き文書\n---\n\n# 1 はじめに\n\n本文です。\n";

    // DOCX embeds both logo.png and cover-bg.png (2 media items)
    let docx =
        open_markdown_with_design_system_dirs(md.as_bytes().to_vec(), Some(tmp.path()), None)
            .expect("open docx with logo/background");
    assert!(
        docx.presentation.media.len() >= 2,
        "expected logo + background media in DOCX, got {}",
        docx.presentation.media.len()
    );

    // PPTX embeds logo.png on cover slide with sorane:cover-logo shape name
    let pptx = open_markdown_presentation_with_design_system_dirs(
        md.as_bytes().to_vec(),
        Some(tmp.path()),
        None,
    )
    .expect("open pptx with cover logo");
    assert!(
        pptx.presentation.slides[0]
            .shape_names
            .values()
            .any(|n| n == "sorane:cover-logo"),
        "PPTX cover slide should contain sorane:cover-logo shape"
    );

    // Path traversal outside design system folder must be rejected
    std::fs::write(
        ds_dir.join("styles.yaml"),
        "document:\n  cover_logo: ../escape.png\n",
    )
    .unwrap();
    let err = open_markdown_with_design_system_dirs(md.as_bytes().to_vec(), Some(tmp.path()), None);
    assert!(err.is_err(), "path traversal in cover_logo must fail");
}

#[test]
fn base_docx_and_base_pptx_inherit_from_design_system_folder() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ds_dir = tmp.path().join("DesignSystems/base-inherit");
    std::fs::create_dir_all(&ds_dir).unwrap();

    std::fs::write(
        ds_dir.join("tokens.yaml"),
        "name: \"base-inherit\"\ncolors:\n  primary: \"#1D4ED8\"\n  text: \"#111827\"\n",
    )
    .unwrap();

    // Create a synthetic base.docx carrying a distinctive document property
    let mut base_doc = open_markdown(b"# Base\n".to_vec()).unwrap();
    if let Some(flow) = base_doc.presentation.flow.as_mut() {
        let f = std::sync::Arc::make_mut(flow);
        f.properties.company = Some("Inherited Base Corp".to_string());
    }
    let base_docx_bytes = base_doc
        .source
        .save(&base_doc.presentation, Default::default())
        .unwrap();
    std::fs::write(ds_dir.join("base.docx"), &base_docx_bytes).unwrap();

    // Create a synthetic base.pptx with custom 4:3 slide dimensions
    let mut base_pres = open_markdown_presentation(b"# Base\n".to_vec()).unwrap();
    base_pres.presentation.slide_size = ibis_doc_model::EmuSize::new(9_144_000, 6_858_000);
    let base_pptx_bytes = base_pres
        .source
        .save(&base_pres.presentation, Default::default())
        .unwrap();
    std::fs::write(ds_dir.join("base.pptx"), &base_pptx_bytes).unwrap();

    let md = "---\ndesign_system: base-inherit\ndoc_number: BI-01\ntitle: 母体継承テスト\n---\n\n# 1 本編\n\n本文です。\n";

    let opened_docx =
        open_markdown_with_design_system_dirs(md.as_bytes().to_vec(), Some(tmp.path()), None)
            .expect("open docx inheriting base.docx");
    let flow = opened_docx.presentation.flow.as_ref().unwrap();
    assert_eq!(
        flow.properties.company.as_deref(),
        Some("Inherited Base Corp"),
        "base.docx document properties should be inherited"
    );

    let opened_pptx = open_markdown_presentation_with_design_system_dirs(
        md.as_bytes().to_vec(),
        Some(tmp.path()),
        None,
    )
    .expect("open pptx inheriting base.pptx");
    assert_eq!(
        opened_pptx.presentation.slide_size,
        ibis_doc_model::EmuSize::new(9_144_000, 6_858_000),
        "base.pptx slide size should be inherited"
    );
    assert_eq!(opened_pptx.presentation.slides.len(), 1);
}

#[test]
fn workbook_xlsx_applies_design_system_theme_and_document_meta_print_headers() {
    let md = r#"---
type: workbook
design_system: dads
ds_number: DS-671.1
title: ユーザビリティ評価チェックリスト
status: draft
version: v0.2
sensitivity: confidential
---

| 項目ID | 評価観点 | 判定 |
| :--- | :--- | :---: |
| UX-01 | ラベルが平易で一貫している | 適合 |
| UX-02 | キーボードのみで操作完結できる | 要改善 |
"#;

    let opened = ibis_formats::markdown::open_markdown_workbook(md.as_bytes().to_vec())
        .expect("open themed markdown workbook");
    assert_eq!(
        opened
            .presentation
            .theme_colors
            .iter()
            .find(|(k, _)| k == "accent1")
            .map(|(_, c)| *c),
        Some(Rgb(0x0017C1)),
        "workbook should inherit DADS primary accent1"
    );

    let sheet = ibis_doc_model::sheet_calc::sheet_of_slide(&opened.presentation.slides[0])
        .expect("first worksheet");
    // Header style (index 1) styled with DADS blue primary text and tinted fill
    let hdr_style = &sheet.styles[1];
    assert!(hdr_style.bold);
    assert_eq!(hdr_style.color, Rgb(0x0017C1));
    assert!(hdr_style.fill.is_some(), "header cell should have tinted fill");

    // Print header/footer populated from DocumentMeta + SensitivityLabel
    let odd_hdr = sheet
        .print
        .header_footer
        .odd_header
        .as_deref()
        .expect("odd_header populated");
    assert!(odd_hdr.contains("DS-671.1  ユーザビリティ評価チェックリスト"), "{odd_hdr}");
    assert!(odd_hdr.contains("DRAFT  v0.2"), "{odd_hdr}");
    assert!(odd_hdr.contains("confidential"), "{odd_hdr}");

    let odd_ftr = sheet
        .print
        .header_footer
        .odd_footer
        .as_deref()
        .expect("odd_footer populated");
    assert!(odd_ftr.contains("&P / &N"), "{odd_ftr}");

    // Save to XLSX and reload cleanly
    let xlsx_bytes = opened
        .source
        .save(&opened.presentation, Default::default())
        .expect("save themed xlsx");
    assert!(xlsx_bytes.starts_with(b"PK\x03\x04"));
    let reopened = ibis_formats::read(&xlsx_bytes).expect("reopen themed xlsx");
    assert!(reopened.workbook.is_some());
}

#[test]
fn design_system_lint_catches_wcag_governance_and_heading_skip_issues() {
    use ibis_formats::design_system_lint::{lint_markdown_document, wcag_contrast_ratio};

    // High contrast DADS blue on white passes WCAG AA (>= 4.5)
    assert!(wcag_contrast_ratio(Rgb(0x0017C1), Rgb::WHITE) >= 8.0);
    // Low contrast light gray on white fails WCAG AA (< 4.5)
    assert!(wcag_contrast_ratio(Rgb(0xCCCCCC), Rgb::WHITE) < 2.0);

    // Draft guideline missing sensitivity, normative_status, date/org, and skipping H1 -> H3
    let bad_md = r#"---
design_system: dads
ds_number: DS-888.1
title: ガバナンス検査テスト
status: draft
---

# 1 章見出し

### 1.0.1 階層が飛んだ見出し

本文です。
"#;
    let report = lint_markdown_document(bad_md, None, None).expect("lint markdown");
    let codes: Vec<&str> = report.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(codes.contains(&"DS-GOV-001"), "missing DS-GOV-001 (draft without sensitivity): {codes:?}");
    assert!(codes.contains(&"DS-GOV-002"), "missing DS-GOV-002 (missing normative_status): {codes:?}");
    assert!(codes.contains(&"DS-GOV-003"), "missing DS-GOV-003 (missing date/org): {codes:?}");
    assert!(codes.contains(&"DS-STR-001"), "missing DS-STR-001 (H1 -> H3 skip): {codes:?}");

    // Compliant public template has zero errors and zero governance warnings
    let good_md = include_str!("../../../docs/templates/dads-ds-guideline.md");
    let good_report = lint_markdown_document(good_md, None, None).expect("lint public template");
    assert!(good_report.is_compliant(), "public template should have 0 errors: {:?}", good_report.diagnostics);
    assert_eq!(good_report.warnings, 0, "public template should have 0 warnings: {:?}", good_report.diagnostics);
}

#[test]
fn restyle_existing_docx_applies_design_system_theme_and_table_styles() {
    use ibis_formats::design_system_lint::{RestyleOptions, restyle_docx_with_design_system};

    // Create a plain unstyled DOCX without any design system
    let plain_md = "# 既存文書\n\n## セクション\n\n| 項目 | 値 |\n| --- | --- |\n| A | 1 |\n";
    let opened = open_markdown(plain_md.as_bytes().to_vec()).expect("open plain md");
    let plain_docx = opened
        .source
        .save(&opened.presentation, Default::default())
        .expect("save plain docx");

    // Restyle onto DADS
    let (restyled_bytes, report) = restyle_docx_with_design_system(
        &plain_docx,
        "dads",
        None,
        None,
        &RestyleOptions {
            reset_direct_run_formatting: true,
        },
    )
    .expect("restyle docx onto dads");

    assert_eq!(report.design_system, "dads");
    assert_eq!(report.tables_restyled, 1);

    let reread = ibis_formats::read(&restyled_bytes).expect("read restyled docx");
    assert_eq!(
        reread
            .theme_colors
            .iter()
            .find(|(k, _)| k == "accent1")
            .map(|(_, c)| *c),
        Some(Rgb(0x0017C1)),
        "restyled DOCX should adopt DADS primary accent1"
    );
    let flow = reread.flow.as_ref().expect("flow");
    let h2 = flow
        .styles
        .styles
        .values()
        .find(|s| s.name.eq_ignore_ascii_case("heading 2"))
        .expect("Heading 2");
    assert_eq!(
        h2.para.borders[0].flatten().map(|b| b.style),
        Some(BorderStyle::Dotted),
        "restyled DOCX H2 should gain DADS dotted top border"
    );
}

#[test]
fn imports_w3c_dtcg_tokens_json_with_aliases_and_semantic_colors() {
    let dtcg = r##"{
  "$name": "civic-dtcg",
  "color": {
    "$type": "color",
    "primitive": {
      "blue900": { "$value": "#0017C1" },
      "green700": { "$value": "#197A4B" },
      "amber700": { "$value": "#B45309" },
      "red700": { "$value": "#C62828" }
    },
    "brand": {
      "primary": { "$value": "{color.primitive.blue900}" },
      "secondary": { "$value": "#3345CD" }
    },
    "surface": { "$value": "#FFFFFF" },
    "text": { "$value": "#1A1A1C" },
    "semantic": {
      "info": { "$value": "{color.primitive.blue900}" },
      "success": { "$value": "{color.primitive.green700}" },
      "warning": { "$value": "{color.primitive.amber700}" },
      "danger": { "$value": "{color.primitive.red700}" }
    }
  },
  "typography": {
    "fontFamily": {
      "$type": "fontFamily",
      "body": { "$value": ["Noto Sans JP", "sans-serif"] },
      "heading": { "$value": "Noto Sans JP" }
    },
    "fontSize": {
      "$type": "dimension",
      "body": { "$value": { "value": 10.5, "unit": "pt" } },
      "h1": { "$value": "24pt" }
    },
    "lineHeight": { "$value": 1.5 }
  }
}"##;

    let tokens = ibis_formats::design_system::import_dtcg_json(dtcg).expect("import DTCG JSON");
    assert_eq!(tokens.name.as_deref(), Some("civic-dtcg"));
    let theme = tokens.to_theme().expect("resolve DTCG theme");
    assert_eq!(theme.primary, Rgb(0x0017C1));
    assert_eq!(theme.secondary, Rgb(0x3345CD));
    assert_eq!(theme.semantic.success, Rgb(0x197A4B));
    assert_eq!(theme.semantic.warning, Rgb(0xB45309));
    assert_eq!(theme.semantic.danger, Rgb(0xC62828));
    assert_eq!(theme.body_font.as_deref(), Some("Noto Sans JP"));
    assert_eq!(theme.body_size_hp, 1050);
    assert_eq!(theme.heading_sizes_hp[0], 2400);
}

#[test]
fn wcag_and_ds671_accessibility_defaults_and_lint_rules() {
    // 1. Cover semantics (no 1x1 layout tables for handling card, decorative flag on cover art,
    //    tblHeader + cantSplit on data tables, >= 4.5:1 warning callout contrast, lang/title propagation)
    let md = r#"---
design_system: dads
doc_template: ds-guideline
ds_number: DS-671.2
title: ウェブアクセシビリティ導入ガイドブック
organization: デジタル庁
date: 2026年6月1日
lang: ja-JP
normative_status: Informative
sensitivity: internal
distribution_scope: 庁内関係者限定
handling_notice: 外部共有前に公開版へ差し替えてください
---

# 1 アクセシビリティの基本

> [!WARNING]
> コントラスト比 4.5:1 以上を満たすこと。

| 項目 | 基準 |
| :--- | :--- |
| コントラスト | WCAG 2.1 AA (4.5:1) |
| 代替テキスト | すべての非装飾画像に必須 |
"#;
    let opened = open_markdown(md.as_bytes().to_vec()).expect("open accessible dads doc");
    let flow = opened.presentation.flow.as_ref().expect("flow");

    // Document title & language propagated (WCAG 2.4.2 / 3.1.1)
    assert_eq!(
        flow.properties.title.as_deref(),
        Some("ウェブアクセシビリティ導入ガイドブック")
    );
    assert_eq!(
        flow.theme_font_lang
            .as_ref()
            .and_then(|l| l.east_asia.as_deref()),
        Some("ja-JP")
    );

    // Cover gradient graphic is marked decorative (a1611:decorative) and handling notice is paragraphs (not a 1x1 table)
    let mut in_cover = false;
    let mut cover_tables = 0usize;
    let mut cover_decorative_pics = 0usize;
    let mut body_tables_checked = 0usize;
    let mut warning_callout_checked = false;

    for block in &flow.body {
        match block {
            Block::Paragraph(p) => {
                if p.bookmarks.iter().any(|b| b == "_sorane_cover_start") {
                    in_cover = true;
                }
                if in_cover {
                    for run in &p.runs {
                        let decorative = match &run.kind {
                            ibis_doc_model::FlowRunKind::Picture { look, .. } => look.decorative,
                            ibis_doc_model::FlowRunKind::Shape(shape) => matches!(
                                &shape.kind, ibis_doc_model::ShapeKind::Picture(picture) if picture.decorative
                            ),
                            _ => false,
                        };
                        if decorative {
                            cover_decorative_pics += 1;
                        }
                    }
                } else if let Some(bg) = p.direct.shading.flatten()
                    && (p.text().contains("WARNING") || p.text().contains("コントラスト比"))
                {
                    for run in &p.runs {
                        if matches!(run.kind, ibis_doc_model::FlowRunKind::Text(ref s) if !s.trim().is_empty()) {
                            let fg = run.format.color.unwrap_or(run.style.color);
                            let ratio =
                                ibis_formats::design_system_lint::wcag_contrast_ratio(fg, bg);
                            assert!(
                                ratio >= 4.5,
                                "warning callout text (#{:06X}) on bg (#{:06X}) must satisfy WCAG AA 4.5:1, got {:.2}:1",
                                fg.0,
                                bg.0,
                                ratio
                            );
                            warning_callout_checked = true;
                        }
                    }
                }
                if p.bookmarks.iter().any(|b| b == "_sorane_cover_end") {
                    in_cover = false;
                }
            }
            Block::Table(t) => {
                if in_cover {
                    cover_tables += 1;
                } else {
                    assert!(
                        t.rows[0].header,
                        "data table header row must set w:tblHeader (WCAG 1.3.1)"
                    );
                    assert!(
                        t.rows.iter().all(|r| r.cant_split),
                        "data table rows must set w:cantSplit"
                    );
                    body_tables_checked += 1;
                }
            }
        }
    }
    assert_eq!(cover_decorative_pics, 1, "cover gradient graphic must be flagged decorative");
    assert_eq!(
        cover_tables, 1,
        "only the horizontal badge bar should use a table; handling card must be paragraphs"
    );
    assert_eq!(body_tables_checked, 1);
    assert!(warning_callout_checked, "warning callout contrast must be verified");

    // 2. Expanded WCAG 2.1 AA / DS-671-2 lint diagnostics
    let bad_md = r#"---
design_system: dads
ds_number: DS-999
---

## 1.1 H1なしで開始

詳細は [こちら](https://example.go.jp/guide) を参照してください。
"#;
    let report = ibis_formats::design_system_lint::lint_markdown_document(bad_md, None, None)
        .expect("lint bad markdown");
    let codes: Vec<&str> = report.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(codes.contains(&"DS-STR-002"), "expected H2-without-H1 warning: {codes:?}");
    assert!(codes.contains(&"DS-A11Y-003"), "expected ambiguous link text warning: {codes:?}");
    assert!(codes.contains(&"DS-A11Y-007"), "expected missing title warning: {codes:?}");
    assert!(codes.contains(&"DS-A11Y-008"), "expected missing lang info: {codes:?}");
}

#[test]
fn pptx_xlsx_cud_and_svg_accessibility_checks() {
    use ibis_doc_model::{
        CellRange, CellValue, EmuRect, Presentation, Shape, ShapeId, ShapeKind, Sheet, Slide,
        SlideId, TextBody, TextStyle, Workbook, WorkbookSheet,
    };
    use ibis_formats::design_system_lint::{
        inject_svg_accessibility, lint_chart_palette_cud, lint_presentation, lint_workbook,
        resolve_design_system_theme,
    };

    // 1. CUD chart palette check detects confusable isoluminant red/green pair
    let mut bad_theme = resolve_design_system_theme("dads", None, None).expect("dads theme");
    bad_theme.chart_colors = vec![Rgb(0xB84A39), Rgb(0x6B8235)];
    let cud = lint_chart_palette_cud(&bad_theme);
    assert!(
        cud.iter().any(|d| d.code == "DS-CUD-001"),
        "expected DS-CUD-001 for red/green pair: {cud:?}"
    );

    // 2. PPTX lint catches missing slide title + small body text
    let mut pres = Presentation::default();
    let mut slide = Slide::new(SlideId(1));
    let mut tb = TextBody::plain("小さい本文テキスト", TextStyle::default());
    tb.paragraphs[0].runs[0].style.font_size = Some(1000); // 10pt < 14pt
    slide.shapes.push(Shape::new(
        ShapeId(1),
        EmuRect::new(500_000, 2_000_000, 4_000_000, 1_000_000),
        ShapeKind::TextBox(tb),
    ));
    pres.slides.push(slide);
    let pptx_report = lint_presentation(&pres, None, "dads");
    let pptx_codes: Vec<&str> = pptx_report.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(pptx_codes.contains(&"DS-PPTX-001"), "expected missing slide title: {pptx_codes:?}");
    assert!(pptx_codes.contains(&"DS-PPTX-003"), "expected small slide text info: {pptx_codes:?}");

    // 3. XLSX lint catches default sheet name, merged cells, and unfrozen multi-row table
    let mut sheet = Sheet::default();
    let cells: Vec<ibis_doc_model::SheetCell> = (0..7u32)
        .map(|r| ibis_doc_model::SheetCell {
            row: r,
            column: 0,
            value: CellValue::Text(format!("Row {r}")),
            text: format!("Row {r}"),
            kind: ibis_doc_model::CellKind::Text,
            formula: None,
            style: 0,
            phonetic: None,
            runs: None,
        })
        .collect();
    sheet.cells = cells.into();
    sheet.merges.push(CellRange {
        first_row: 0,
        first_column: 0,
        last_row: 0,
        last_column: 2,
    });
    let mut wb = Workbook::default();
    wb.sheets.push(WorkbookSheet {
        name: "Sheet1".to_string(),
        state: ibis_doc_model::SheetState::Visible,
        slide: Some(SlideId(1)),
        hidden: None,
        hidden_shapes: Vec::new(),
        other: false,
    });
    let mut wb_pres = Presentation::default();
    wb_pres.workbook = Some(std::sync::Arc::new(wb));
    let mut sheet_slide = Slide::new(SlideId(1));
    sheet_slide.name = Some("Sheet1".to_string());
    sheet_slide.shapes.push(Shape::new(
        ShapeId(1),
        EmuRect::new(0, 0, 10_000_000, 10_000_000),
        ShapeKind::Sheet(std::sync::Arc::new(sheet)),
    ));
    wb_pres.slides.push(sheet_slide);
    let xlsx_report = lint_workbook(&wb_pres, None, "dads");
    let xlsx_codes: Vec<&str> = xlsx_report.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(xlsx_codes.contains(&"DS-XLSX-001"), "expected default sheet name: {xlsx_codes:?}");
    assert!(xlsx_codes.contains(&"DS-XLSX-002"), "expected merged cell warning: {xlsx_codes:?}");
    assert!(xlsx_codes.contains(&"DS-XLSX-003"), "expected unfrozen header info: {xlsx_codes:?}");

    // 4. SVG accessibility injection adds role="img", aria-label, <title>, and <desc>
    let raw_svg = r#"<svg viewBox="0 0 100 50"><rect width="100" height="50"/></svg>"#;
    let accessible_svg =
        inject_svg_accessibility(raw_svg, "システム構成図", Some("3層アーキテクチャの概要"));
    assert!(accessible_svg.contains(r#"role="img""#));
    assert!(accessible_svg.contains(r#"aria-label="システム構成図""#));
    assert!(accessible_svg.contains("<title>システム構成図</title>"));
    assert!(accessible_svg.contains("<desc>3層アーキテクチャの概要</desc>"));
}

#[test]
fn layouts_yaml_presentation_chrome_overrides_drive_pptx() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ds_dir = tmp.path().join("DesignSystems/civic-demo");
    std::fs::create_dir_all(&ds_dir).unwrap();

    std::fs::write(
        ds_dir.join("tokens.yaml"),
        r##"name: "civic-demo"
colors:
  primary: "#1E40AF"
  secondary: "#0369A1"
  surface: "#FFFFFF"
  surface_subtle: "#EFF6FF"
  text: "#111827"
typography:
  font_family: "Noto Sans JP"
  heading_font_family: "Noto Sans JP"
  east_asian_font: "Noto Sans JP"
"##,
    )
    .unwrap();

    std::fs::write(
        ds_dir.join("layouts.yaml"),
        r##"presentation:
  cover_style: split_band
  section_style: warm_band
  content_chrome: dads_editorial
  backcover_style: bottom_gradient
  agenda_style: dads_circles
  surface_warm: "#EFECE6"
"##,
    )
    .unwrap();

    let md = r#"---
marp: true
design_system: civic-demo
organization: "Civic Lab"
presenter: "Jane Doe"
---

# Civic Presentation

Modern public service design

---

# Agenda

<!-- _agenda: 1 -->

---

# Section One

---

# Key Highlights

- Point A: Standardized public service architecture
- Point B: Accessible typography and high contrast
- Point C: Automated layout and geometric checks
- Point D: Native editable OOXML presentation output

---

<!-- _layout: backcover -->

# Civic Lab
"#;

    let opened = open_markdown_presentation_with_design_system_dirs(
        md.as_bytes().to_vec(),
        Some(tmp.path()),
        None,
    )
    .expect("open civic-demo pptx");
    assert_eq!(opened.presentation.slides.len(), 5);

    // Cover uses split_band with primary #1E40AF
    assert!(
        opened.presentation.slides[0].shapes.iter().any(|sh| {
            matches!(
                &sh.kind,
                ibis_doc_model::ShapeKind::Auto(a)
                    if a.text.is_none()
                        && sh.frame.x == 0
                        && sh.frame.height == opened.presentation.slide_size.height
                        && matches!(&a.fill, ibis_doc_model::Fill::Solid(c) if c.rgb == Rgb(0x1E40AF))
            )
        }),
        "expected split_band cover panel from layouts.yaml"
    );

    // Agenda uses dads_circles (Ellipse)
    assert!(
        opened.presentation.slides[1].shapes.iter().any(|sh| {
            matches!(
                &sh.kind,
                ibis_doc_model::ShapeKind::Auto(a)
                    if matches!(a.geometry, ibis_doc_model::Geometry::Ellipse)
            )
        }),
        "expected dads_circles agenda from layouts.yaml"
    );

    // Section uses custom surface_warm #EFECE6
    assert!(
        matches!(
            opened.presentation.slides[2].background,
            ibis_doc_model::Fill::Solid(c) if c.rgb == Rgb(0xEFECE6)
        ),
        "expected custom surface_warm #EFECE6, got {:?}",
        opened.presentation.slides[2].background
    );

    // Content uses dads_editorial left stripe (x=0, narrow width, height=slide_h)
    assert!(
        opened.presentation.slides[3].shapes.iter().any(|sh| {
            matches!(
                &sh.kind,
                ibis_doc_model::ShapeKind::Auto(a)
                    if a.text.is_none()
                        && sh.frame.x == 0
                        && sh.frame.height == opened.presentation.slide_size.height
                        && sh.frame.width < 120_000
            )
        }),
        "expected dads_editorial left accent stripe on content slide"
    );

    // Backcover uses bottom_gradient (Fill::Linear)
    assert!(
        opened.presentation.slides[4].shapes.iter().any(|sh| {
            matches!(
                &sh.kind,
                ibis_doc_model::ShapeKind::Auto(a)
                    if a.text.is_none() && matches!(&a.fill, ibis_doc_model::Fill::Linear { .. })
            )
        }),
        "expected bottom_gradient on backcover slide"
    );
}




