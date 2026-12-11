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
use ibis_formats::markdown::open_markdown;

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
    assert!(reopened.flow.is_some());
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
    let pixels = image::load_from_memory(&cover.data).expect("decode the padded cover").to_rgb8();
    assert_eq!(pixels.dimensions(), (1748, 1240));
    assert!(pixels.rows().next().unwrap().all(|pixel| pixel.0 == [255, 255, 255]));
    assert!(pixels.rows().last().unwrap().all(|pixel| pixel.0 == [0, 23, 193]));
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
