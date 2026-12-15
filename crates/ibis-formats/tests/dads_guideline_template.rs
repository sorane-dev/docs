// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Integration tests for DS-670.1-inspired Digital Agency Design System (DADS)
//! guideline document rendering (cover page, Normative/Informative badges,
//! draft & sensitivity labels, dotted H2 borders, TOC, DOCX save/reload).

use std::io::Cursor;

use ibis_doc_model::{
    Block, BorderStyle, FlowRunKind, MediaFormat, Presentation, Rgb, ShapeKind,
};
use ibis_formats::markdown::{export_presentation_to_markdown, open_markdown};
use ibis_ooxml::Package;

#[test]
fn dads_guideline_public_informative_cover_styles_and_docx_roundtrip() {
    let md = include_str!("../../../docs/templates/dads-ds-guideline.md");
    let opened = open_markdown(md.as_bytes().to_vec()).expect("open public DADS guideline markdown");
    let flow = opened.presentation.flow.as_ref().expect("flow document");

    // 1. Cover page active -> title_page = true, first-page header/footer clean
    assert!(flow.title_page, "cover page should enable title_page");
    assert!(flow.header_first.is_empty(), "cover page header should be empty");
    assert!(flow.footer_first.is_empty(), "cover page footer should be empty");

    // 2. Bottom blue gradient media embedded
    assert!(
        !opened.presentation.media.is_empty(),
        "cover page should embed bottom blue gradient PNG media"
    );

    // 3. Cover text contains DS number, title, subtitle, and Informative badge
    let all_text = collect_all_body_text(&flow.body);
    assert!(all_text.contains("DS-000.0"), "missing DS number in body");
    assert!(all_text.contains("サービスデザイン実践ガイドブック（雛形）"));
    assert!(all_text.contains("Practice Guidebook Template"));
    assert!(all_text.contains("Informative"), "missing Informative badge");
    assert!(all_text.contains("CONTENTS"), "missing CONTENTS TOC heading");

    // 4. H2 style carries DS-670.1 signature dotted blue top border
    let h2 = flow
        .styles
        .styles
        .get("Heading2")
        .or_else(|| {
            flow.styles
                .paragraph_style_named("heading 2")
                .and_then(|id| flow.styles.styles.get(id))
        })
        .expect("Heading2 style");
    let top_border = h2.para.borders[0].flatten().expect("H2 dotted top border");
    assert_eq!(top_border.style, BorderStyle::Dotted);
    assert_eq!(top_border.color, Rgb(0x0017C1));

    // 5. Running footer contains "page " + PageNumber field
    let footer_text = collect_all_body_text(&flow.footer);
    assert!(footer_text.contains("DS-000.0"), "footer should include DS number");
    assert!(footer_text.contains("page "), "footer should include 'page ' prefix");
    let has_page_num = flow.footer.iter().any(|b| {
        matches!(b, Block::Paragraph(p) if p.runs.iter().any(|r| matches!(r.kind, FlowRunKind::PageNumber)))
    });
    assert!(has_page_num, "footer should contain a PageNumber run");

    // 6. No DRAFT watermark on public template
    assert!(flow.watermark.is_none(), "public template should not have DRAFT watermark");

    // 7. Save to DOCX and reload cleanly
    let docx_bytes = opened
        .source
        .save(&opened.presentation, Default::default())
        .expect("save public DADS guideline DOCX");
    assert!(docx_bytes.starts_with(b"PK\x03\x04"), "valid ZIP/DOCX header");
    let reopened = ibis_formats::read(&docx_bytes).expect("reopen saved DOCX");
    assert_indexed_cover(&reopened, (2480, 1754), 330_000);
    let flow = reopened.flow.as_ref().expect("reopened Word document");
    let first = match &flow.body[0] {
        Block::Paragraph(paragraph) => paragraph,
        _ => panic!("the cover starts with a paragraph"),
    };
    let gradient = first.runs.iter().find_map(|run| match &run.kind {
        FlowRunKind::Shape(shape) if matches!(&shape.kind, ShapeKind::Picture(picture) if picture.decorative) => Some(shape),
        _ => None,
    }).expect("decorative cover picture");
    let anchor = gradient.floating.as_ref().expect("floating cover picture");
    assert!(anchor.behind_doc);
    assert_eq!((&*anchor.relative_h, &*anchor.relative_v), ("page", "page"));
    assert_eq!(anchor.offset_x, 0);
    assert_eq!(gradient.frame.width, flow.page.size.width);
    assert!((anchor.offset_y + gradient.frame.height - flow.page.size.height).abs() <= 635);

    let toc = flow.body.iter().find_map(|block| match block {
        Block::Paragraph(p) if p.field_start.as_deref().is_some_and(|field| field.starts_with("TOC")) => Some(p),
        _ => None,
    }).expect("native TOC");
    assert!(matches!(&toc.runs[0].kind, FlowRunKind::Text(number) if number == "1"));
    assert_eq!(toc.runs[0].format.size, Some(4400));
    assert!(toc.runs.iter().any(|run|
        matches!(&run.kind, FlowRunKind::Text(title) if title == "概要") && run.link.is_some()
    ));
    assert!(toc.runs.iter().any(|run| matches!(&run.kind, FlowRunKind::PageRef { .. })));
}

#[test]
fn dads_guideline_draft_normative_with_sensitivity_badges_and_watermark() {
    let md = include_str!("../../../docs/templates/dads-ds-guideline-draft.md");
    let opened = open_markdown(md.as_bytes().to_vec()).expect("open draft DADS guideline markdown");
    let flow = opened.presentation.flow.as_ref().expect("flow document");

    // 1. Cover page contains Normative, Draft label, Sensitivity badge, and handling card
    let all_text = collect_all_body_text(&flow.body);
    assert!(all_text.contains("DS-000.1"));
    assert!(all_text.contains("Normative"), "missing Normative badge");
    assert!(
        all_text.contains("DRAFT  検討中 (v0.3)"),
        "missing custom draft badge"
    );
    assert!(all_text.contains("配布範囲"), "missing handling card distribution scope");
    assert!(all_text.contains("取扱注意"), "missing handling card notice");

    // 2. Automatic DRAFT watermark applied
    let wm = flow.watermark.as_ref().expect("draft should add DRAFT watermark");
    assert_eq!(wm.text, "DRAFT");

    // 3. Running header includes draft and classification indicator
    let header_text = collect_all_body_text(&flow.header);
    assert!(
        header_text.contains("DRAFT  検討中 (v0.3)"),
        "running header should show draft label: {header_text}"
    );
    assert!(
        header_text.contains("DS-000.1"),
        "running header should show DS number: {header_text}"
    );

    // 4. Sensitivity custom properties persisted in DOCX properties
    assert!(
        flow.properties
            .custom
            .iter()
            .any(|prop| prop.name.to_ascii_lowercase().contains("sensitivity")),
        "sensitivity metadata should be stored in custom properties"
    );

    // 5. Save to DOCX and verify reload
    let docx_bytes = opened
        .source
        .save(&opened.presentation, Default::default())
        .expect("save draft DADS guideline DOCX");
    let reopened = ibis_formats::read(&docx_bytes).expect("reopen draft DOCX");
    assert_indexed_cover(&reopened, (2480, 1169), 225_000);
    assert_watermarked_template(&reopened, "DRAFT");
    assert_watermark_headers(&docx_bytes, "DRAFT");
}

fn assert_watermarked_template(doc: &Presentation, text: &str) {
    let flow = doc.flow.as_ref().unwrap();
    let mark = flow.watermark.as_ref().unwrap();
    assert_eq!(mark.text, text);
    assert_eq!(mark.font, "Noto Sans JP");
    assert!(mark.semitransparent);
    assert_eq!(mark.rotation.rem_euclid(360), 315);
    let mut data_tables = 0;
    for block in &flow.body {
        match block {
            Block::Table(table) => {
                if table.rows.len() > 1 {
                    data_tables += 1;
                    assert!(table.rows[0].header);
                    let header = &table.rows[0].cells[0];
                    assert_eq!(header.borders[2].unwrap().color, Rgb(0x0017C1));
                }
                for cell in table.rows.iter().flat_map(|row| &row.cells) {
                    assert!(cell.shading.or(cell.style_fill).is_none());
                    assert!(cell.shading_pattern.is_none());
                }
            }
            Block::Paragraph(p) if p.text().contains("取扱注意:") || p.text().contains("ドラフト文書に関する注意") => {
                assert!(p.shading.is_none());
                assert!(p.borders[3].is_some());
            }
            _ => {}
        }
    }
    assert!(data_tables > 0);
}

fn assert_watermark_headers(docx: &[u8], text: &str) {
    let package = Package::open(docx).unwrap();
    let headers: Vec<_> = package.names().filter(|part| part.starts_with("word/header") && part.ends_with(".xml")).collect();
    assert_eq!(headers.len(), 2, "first and default header");
    for part in headers {
        let xml = package.xml(part).unwrap();
        let shapes: Vec<_> = xml.descendants(xml.root_element().unwrap()).into_iter()
            .filter(|&n| xml.is_element(n) && xml.local_name(n) == "shape")
            .collect();
        assert_eq!(shapes.len(), 1, "{part}");
        let shape = shapes[0];
        assert_eq!(xml.attr(shape, "o:spt"), Some("136"));
        assert_eq!(xml.attr(xml.child(shape, "textpath").unwrap(), "string"), Some(text));
    }
}

#[test]
fn japanese_watermark_overrides_draft_and_survives_word_and_markdown() {
    let md = include_str!("../../../docs/templates/dads-ds-guideline-draft.md")
        .replacen("status: draft", "status: draft\nwatermark: \"関係者限り\"", 1);
    let opened = open_markdown(md.into_bytes()).unwrap();
    assert_watermarked_template(&opened.presentation, "関係者限り");
    let bytes = opened.source.save(&opened.presentation, Default::default()).unwrap();
    assert_watermark_headers(&bytes, "関係者限り");
    let reopened = ibis_formats::read(&bytes).unwrap();
    assert_watermarked_template(&reopened, "関係者限り");
    let md = export_presentation_to_markdown(&reopened).unwrap();
    let reimported = open_markdown(md.into_bytes()).unwrap();
    assert_eq!(reimported.presentation.flow.as_ref().unwrap().watermark.as_ref().unwrap().text, "関係者限り");
}

#[test]
fn table_backgrounds_follow_the_effective_watermark_or_explicit_override() {
    for (settings, transparent) in [
        ("draft: true", true),
        ("draft: true\ndraft_watermark: false", false),
        ("watermark: 社外秘", true),
        ("transparent_tables: true", true),
        ("watermark: 社外秘\ntransparent_tables: false", false),
    ] {
        let md = format!("---\ndoc_template: ds-guideline\ncover: false\n{settings}\n---\n\n| 列 |\n| --- |\n| 一 |\n| 二 |\n");
        let opened = open_markdown(md.into_bytes()).unwrap();
        let bytes = opened.source.save(&opened.presentation, Default::default()).unwrap();
        let doc = ibis_formats::read(&bytes).unwrap();
        let table = doc.flow.as_ref().unwrap().body.iter().find_map(|block| match block {
            Block::Table(t) => Some(t),
            _ => None,
        }).unwrap();
        let fills: Vec<_> = table.rows.iter().map(|row| row.cells[0].shading).collect();
        let expected = if transparent { [None; 3] } else { [Some(Rgb(0xE8F1FE)), None, Some(Rgb(0xF8FAFC))] };
        assert_eq!(fills, expected, "{settings}");
    }
}

#[test]
fn changing_a_watermark_on_the_published_docx_updates_only_automatic_table_fills() {
    // Match the stack used by the desktop and MCP workflows for debug
    // builds of the complete document command dispatcher.
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(check_watermark_edit)
        .unwrap()
        .join()
        .unwrap();
}

fn check_watermark_edit() {
    let bytes = include_bytes!("../../../docs/templates/dads-ds-guideline.docx");
    let mut opened = ibis_formats::open(bytes.to_vec()).unwrap();
    let doc = std::sync::Arc::make_mut(opened.presentation.flow.as_mut().unwrap());
    let table = doc.body.iter_mut().find_map(|block| match block {
        Block::Table(t) if t.rows.len() >= 3 => Some(t),
        _ => None,
    }).unwrap();
    let custom = Rgb(0xFFDD88);
    table.rows[2].cells[0].shading = Some(custom);
    let original = doc.body.clone();
    let mark = ibis_doc_model::Watermark {
        text: "社外秘".into(),
        font: "Noto Sans JP".into(),
        color: Rgb(0xC0C0C0),
        semitransparent: true,
        rotation: 315,
        size: None,
    };
    let add = ibis_formats::markdown::watermark_commands(doc, Some(mark));
    let mut editor = ibis_doc_model::Document::new(opened.presentation);
    editor.execute(add.into_iter().map(ibis_doc_model::Command::Flow).collect()).unwrap();
    let saved = opened.source.save(editor.presentation(), Default::default()).unwrap();
    let reopened = ibis_formats::read(&saved).unwrap();
    let doc = reopened.flow.as_ref().unwrap();
    let table = doc.body.iter().find_map(|block| match block {
        Block::Table(t) if t.rows.len() >= 3 => Some(t),
        _ => None,
    }).unwrap();
    assert_eq!(doc.watermark.as_ref().unwrap().text, "社外秘");
    assert_eq!(table.rows[0].cells[0].shading, None);
    assert_eq!(table.rows[2].cells[0].shading, Some(custom));
    assert_eq!(table.rows[2].cells[1].shading, None);
    assert!(editor.undo());
    assert_eq!(editor.presentation().flow.as_ref().unwrap().body, original);
    assert!(editor.presentation().flow.as_ref().unwrap().watermark.is_none());
    assert!(editor.redo());
    let remove = ibis_formats::markdown::watermark_commands(editor.presentation().flow.as_ref().unwrap(), None);
    editor.execute(remove.into_iter().map(ibis_doc_model::Command::Flow).collect()).unwrap();
    assert_eq!(editor.presentation().flow.as_ref().unwrap().body, original);
}

#[test]
fn shipped_templates_have_transparent_gradients_and_the_expected_watermarks() {
    let public = ibis_formats::read(include_bytes!("../../../docs/templates/dads-ds-guideline.docx")).unwrap();
    assert_indexed_cover(&public, (2480, 1754), 330_000);
    assert!(public.flow.as_ref().unwrap().watermark.is_none());

    let draft = include_bytes!("../../../docs/templates/dads-ds-guideline-draft.docx");
    let reopened = ibis_formats::read(draft).unwrap();
    assert_indexed_cover(&reopened, (2480, 1169), 225_000);
    assert_watermarked_template(&reopened, "DRAFT");
    assert_watermark_headers(draft, "DRAFT");
}

#[test]
fn dads_guideline_auto_activates_with_design_system_dads_and_ds_number() {
    let md = "---\ndesign_system: dads\nds_number: DS-999.1\nsize: A5\ntitle: 自動判定テスト\nnormative_status: Normative\ndraft: true\ndraft_watermark: false\n---\n\n# 1 はじめに\n\n## 1.1 テスト節\n\n本文です。\n";
    let opened = open_markdown(md.as_bytes().to_vec()).expect("open markdown");
    let flow = opened.presentation.flow.as_ref().expect("flow");

    assert!(flow.title_page, "auto-activated DADS guideline should generate cover");
    assert!(
        flow.watermark.is_none(),
        "draft_watermark: false should suppress automatic DRAFT watermark"
    );
    let body_text = collect_all_body_text(&flow.body);
    assert!(body_text.contains("DS-999.1"));
    assert!(body_text.contains("Normative"));
    assert!(body_text.contains("DRAFT"));

    // A5 is 1,748 pixels wide at 300 ppi, so every packed row needs four pad bits.
    let cover = opened.presentation.media.iter()
        .find(|media| media.format == MediaFormat::Png)
        .expect("A5 cover PNG");
    let pixels = image::load_from_memory(&cover.data).expect("decode the padded cover").to_rgba8();
    assert_eq!(pixels.dimensions(), (1748, 1240));
    assert!(pixels.rows().next().unwrap().all(|pixel| pixel.0 == [255, 255, 255, 0]));
    assert!(pixels.rows().last().unwrap().all(|pixel| pixel.0 == [0, 23, 193, 255]));
}

fn assert_indexed_cover(doc: &Presentation, dimensions: (u32, u32), max_bytes: usize) {
    let cover = doc.media.iter()
        .find(|media| media.format == MediaFormat::Png)
        .expect("embedded cover PNG");
    assert!(cover.data.len() < max_bytes, "cover PNG is {} bytes", cover.data.len());
    let decoder = png::Decoder::new(Cursor::new(cover.data.as_ref()));
    let reader = decoder.read_info().expect("decode cover PNG header");
    let info = reader.info();
    assert_eq!((info.width, info.height), dimensions);
    assert_eq!(info.color_type, png::ColorType::Indexed);
    assert_eq!(info.bit_depth, png::BitDepth::One);
    assert_eq!(info.palette.as_deref(), Some(&[255, 255, 255, 0, 23, 193][..]));
    assert_eq!(info.trns.as_deref(), Some(&[0][..]));
}

fn collect_all_body_text(blocks: &[Block]) -> String {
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
                        out.push_str(&collect_all_body_text(&cell.blocks));
                    }
                }
            }
        }
    }
    out
}

#[test]
fn dads_docx_body_and_table_line_spacing_avoid_double_scale_and_fill_body_width() {
    use ibis_doc_model::LineHeight;

    let md = r#"---
design_system: dads
doc_template: ds-guideline
title: 行間の確認
cover: false
lang: ja
---

# 行間の確認

日本語の本文の段落です。日本語の本文の段落です。日本語の本文の段落です。日本語の本文の段落です。

| 項目 | 内容 |
| :--- | :--- |
| 一 | 表のセルの中の文章です。表のセルの中の文章です。 |

| 列A | 列B | 列C |
| --- | --- | --- |
| 1 | 2 | 3 |

| W | X | Y | Z |
| --- | --- | --- | --- |
| a | b | c | d |
"#;
    let opened = open_markdown(md.as_bytes().to_vec()).expect("open DADS markdown");
    let docx_bytes = opened
        .source
        .save(&opened.presentation, Default::default())
        .expect("save DADS DOCX");

    // 1. Inspect XML directly: Normal style w:line="240", table cell w:line="240", gridCol sum == body width (9866 twips)
    let package = Package::open(docx_bytes.clone()).unwrap();
    let styles_xml = String::from_utf8(package.read("word/styles.xml").unwrap()).unwrap();
    assert!(styles_xml.contains(r#"w:line="240""#), "styles.xml missing 240 line: {styles_xml}");
    let doc_xml = package.xml("word/document.xml").unwrap();
    let root = doc_xml.root_element().unwrap();
    let ppr_lines: Vec<_> = doc_xml
        .descendants(root)
        .into_iter()
        .filter(|&n| doc_xml.is_element(n) && doc_xml.local_name(n) == "spacing")
        .filter_map(|n| doc_xml.attr(n, "w:line").map(str::to_string))
        .collect();
    assert!(!ppr_lines.is_empty(), "expected table cell spacing attributes");
    assert!(
        ppr_lines.iter().all(|v| v == "240"),
        "expected all cell w:line=240, got {ppr_lines:?}"
    );
    assert!(
        !ppr_lines.iter().any(|v| v == "348" || v == "360"),
        "table cells must not double-scale East Asian fonts: {ppr_lines:?}"
    );

    let tables: Vec<_> = doc_xml
        .descendants(root)
        .into_iter()
        .filter(|&n| doc_xml.is_element(n) && doc_xml.local_name(n) == "tbl")
        .collect();
    assert_eq!(tables.len(), 3);
    for (idx, tbl) in tables.into_iter().enumerate() {
        let grid = doc_xml.child(tbl, "tblGrid").expect("tblGrid");
        let sum_twips: i64 = doc_xml
            .elements(grid)
            .filter(|&c| doc_xml.local_name(c) == "gridCol")
            .filter_map(|c| doc_xml.attr(c, "w:w")?.parse::<i64>().ok())
            .sum();
        assert_eq!(
            sum_twips, 9866,
            "DADS A4 18mm margins table #{idx} gridCol sum should be 9866 twips, got {sum_twips}"
        );
    }

    // 2. Inspect reopened FlowDocument model as well
    let reopened = ibis_formats::read(&docx_bytes).expect("reopen DADS DOCX");
    let flow = reopened.flow.as_ref().expect("flow document");
    let normal = flow
        .styles
        .default_paragraph
        .as_deref()
        .and_then(|id| flow.styles.styles.get(id))
        .or_else(|| {
            flow.styles
                .paragraph_style_named("Normal")
                .and_then(|id| flow.styles.styles.get(id))
        })
        .expect("Normal style");
    assert_eq!(normal.para.line, Some(LineHeight::Auto(240)));

    let mut table_count = 0usize;
    for block in &flow.body {
        if let Block::Table(t) = block {
            table_count += 1;
            let total_twips: i64 = t.columns.iter().map(|c| c / 635).sum();
            assert_eq!(total_twips, 9866, "reopened table column twips");
            for row in &t.rows {
                for cell in &row.cells {
                    for blk in &cell.blocks {
                        if let Block::Paragraph(p) = blk {
                            assert_eq!(p.line, LineHeight::Auto(240));
                        }
                    }
                }
            }
        }
    }
    assert_eq!(table_count, 3);

    // 3. Plain design_system: dads without doc_template also avoids double-scaling Normal and fits A4 default 30mm margins (8504 twips)
    let plain_md = "---\ndesign_system: dads\ntitle: 確認\ncover: false\n---\n\n本文。\n\n| A | B | C |\n| --- | --- | --- |\n| 1 | 2 | 3 |\n";
    let plain = open_markdown(plain_md.as_bytes().to_vec()).expect("open plain dads md");
    let plain_bytes = plain.source.save(&plain.presentation, Default::default()).unwrap();
    let plain_reopened = ibis_formats::read(&plain_bytes).unwrap();
    let plain_flow = plain_reopened.flow.as_ref().unwrap();
    let plain_normal = plain_flow
        .styles
        .default_paragraph
        .as_deref()
        .and_then(|id| plain_flow.styles.styles.get(id))
        .unwrap();
    assert_eq!(plain_normal.para.line, Some(LineHeight::Auto(240)));
    let plain_table = plain_flow
        .body
        .iter()
        .find_map(|b| if let Block::Table(t) = b { Some(t) } else { None })
        .unwrap();
    assert_eq!(plain_table.columns.iter().map(|c| c / 635).sum::<i64>(), 8504);
}

#[test]
fn non_dads_presets_clamp_japanese_line_height_and_respect_explicit_styles_yaml() {
    use ibis_doc_model::LineHeight;

    let normal_and_cell_lines = |md: &str, ds_dir: Option<&std::path::Path>| -> (Option<LineHeight>, LineHeight) {
        let opened = ibis_formats::markdown::open_markdown_with_design_system_dirs(
            md.as_bytes().to_vec(),
            ds_dir,
            None,
        )
        .unwrap();
        let flow = opened.presentation.flow.as_ref().unwrap();
        let normal = flow
            .styles
            .default_paragraph
            .as_deref()
            .and_then(|id| flow.styles.styles.get(id))
            .unwrap();
        let cell_line = flow
            .body
            .iter()
            .find_map(|b| match b {
                Block::Table(t) => t.rows.last()?.cells.first()?.blocks.iter().find_map(|cb| match cb {
                    Block::Paragraph(p) => Some(p.line),
                    _ => None,
                }),
                _ => None,
            })
            .unwrap();
        (normal.para.line, cell_line)
    };

    for (preset, latin_expected) in [
        ("gov-uk", 348),
        ("uswds", 348),
        ("carbon", 348),
        ("material", 348),
        ("academic", 360),
    ] {
        let en_md = format!(
            "---\ndesign_system: {preset}\ndoc_template: guideline\ncover: false\nlang: en\n---\n\nEnglish paragraph.\n\n| A | B |\n| --- | --- |\n| 1 | 2 |\n"
        );
        let (en_normal, en_cell) = normal_and_cell_lines(&en_md, None);
        assert_eq!(en_normal, Some(LineHeight::Auto(latin_expected)), "{preset} en normal");
        assert_eq!(en_cell, LineHeight::Auto(latin_expected), "{preset} en cell");

        let ja_md = format!(
            "---\ndesign_system: {preset}\ndoc_template: guideline\ncover: false\nlang: ja\n---\n\n日本語の本文です。\n\n| 項目 | 値 |\n| --- | --- |\n| 一 | 値 |\n"
        );
        let (ja_normal, ja_cell) = normal_and_cell_lines(&ja_md, None);
        assert_eq!(ja_normal, Some(LineHeight::Auto(240)), "{preset} ja normal");
        assert_eq!(ja_cell, LineHeight::Auto(240), "{preset} ja cell");

        // Omitted lang with Japanese body text also clamps to 240.
        let omitted_lang_ja_md = format!(
            "---\ndesign_system: {preset}\ndoc_template: guideline\ncover: false\n---\n\n日本語の本文です。\n\n| 項目 | 値 |\n| --- | --- |\n| 一 | 値 |\n"
        );
        let (om_normal, om_cell) = normal_and_cell_lines(&omitted_lang_ja_md, None);
        assert_eq!(om_normal, Some(LineHeight::Auto(240)), "{preset} implicit ja normal");
        assert_eq!(om_cell, LineHeight::Auto(240), "{preset} implicit ja cell");
    }

    // Explicit `styles.yaml` `line_height: 1.25` overrides even for DADS/Japanese.
    let tmp = tempfile::tempdir().unwrap();
    let ds = tmp.path().join("DesignSystems/custom-ja");
    std::fs::create_dir_all(&ds).unwrap();
    std::fs::write(
        ds.join("tokens.yaml"),
        "name: custom-ja\ntypography:\n  font_family: \"Noto Sans JP\"\n  east_asian_font: \"Noto Sans JP\"\n",
    )
    .unwrap();
    std::fs::write(ds.join("styles.yaml"), "document:\n  line_height: 1.25\n").unwrap();
    let custom_md = "---\ndesign_system: custom-ja\ndoc_template: guideline\ncover: false\nlang: ja\n---\n\n日本語です。\n\n| 項目 | 値 |\n| --- | --- |\n| 一 | 二 |\n";
    let (c_normal, c_cell) = normal_and_cell_lines(custom_md, Some(tmp.path()));
    assert_eq!(c_normal, Some(LineHeight::Auto(300)));
    assert_eq!(c_cell, LineHeight::Auto(300));
}

#[test]
fn multi_section_and_explicit_form_table_column_widths() {
    let md = r#"| Portrait A | Portrait B |
| --- | --- |
| 1 | 2 |

::: section {"break":"next-page","size":[11906,16838],"margins":[1440,1440,1440,1440,720,720,0]}

| Landscape A | Landscape B |
| --- | --- |
| 3 | 4 |

| <!-- docx-table:1500,2500;left;top;true --> Form A | Form B |
| --- | --- |
| X | Y |

::: section {"break":"end","size":[16838,11906],"margins":[1440,1000,1440,1000,720,720,0]}
"#;
    let opened = open_markdown(md.as_bytes().to_vec()).expect("open multi-section markdown");
    let flow = opened.presentation.flow.as_ref().unwrap();
    let tables: Vec<_> = flow
        .body
        .iter()
        .filter_map(|b| if let Block::Table(t) = b { Some(t) } else { None })
        .collect();
    assert_eq!(tables.len(), 3);
    // Section 1: 11906 - 1440 - 1440 = 9026 twips
    assert_eq!(tables[0].columns.iter().map(|c| c / 635).sum::<i64>(), 9026);
    // Section 2 (trailing): 16838 - 1000 - 1000 = 14838 twips
    assert_eq!(tables[1].columns.iter().map(|c| c / 635).sum::<i64>(), 14838);
    // Explicit docx-table preserves exact widths [1500, 2500]
    assert_eq!(
        tables[2].columns.iter().map(|c| c / 635).collect::<Vec<_>>(),
        vec![1500, 2500]
    );
}
