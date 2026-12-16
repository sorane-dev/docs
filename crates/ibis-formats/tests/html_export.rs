// SPDX-License-Identifier: AGPL-3.0-only
use ibis_doc_model::{Block, FlowDocument, FlowParagraph, FlowRun, FlowRunKind, Link};
use ibis_formats::docx_convert::export_html;

#[test]
fn html_escapes_text_and_omits_unsafe_links() {
    let run = |text: &str, url: &str| FlowRun {
        kind: FlowRunKind::Text(text.into()),
        link: Some(Link::Url(url.into())),
        ..FlowRun::default()
    };
    let doc = FlowDocument {
        body: vec![Block::Paragraph(FlowParagraph {
            runs: vec![
                run("safe<&", "https://example.test/?a=1&b=2"),
                run("fragment", "#section"),
                run("relative", "folder/page.html"),
                run("script", "jAvAsCrIpT:alert(1)"),
                run("control", "java\nscript:alert(1)"),
                run("local", "file:///etc/passwd"),
                run("data", "data:text/html,hello"),
            ],
            ..FlowParagraph::default()
        })],
        ..FlowDocument::default()
    };
    let html = export_html(&doc);
    assert!(
        html.contains("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">")
    );
    assert!(html.contains("<a href=\"https://example.test/?a=1&amp;b=2\">safe&lt;&amp;</a>"));
    assert!(html.contains("<a href=\"#section\">fragment</a>"));
    assert!(html.contains("<a href=\"folder/page.html\">relative</a>"));
    assert!(html.contains("scriptcontrollocaldata"));
    assert!(!html.to_ascii_lowercase().contains("javascript:"));
    assert!(!html.contains("file:///"));
    assert!(!html.contains("data:text/html"));
}

#[test]
fn workbook_html_contains_visible_sheets_values_and_merges_only() {
    use ibis_formats::html_export::export_workbook_html;
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../test/web/fixtures/html-export.xlsx"
    ))
    .unwrap();
    let p = ibis_formats::open(bytes).unwrap().presentation;
    let html = String::from_utf8(export_workbook_html(&p, "Book & report").unwrap()).unwrap();
    assert!(html.contains("Book &amp; report"));
    assert!(html.contains("Sales &amp; 実績"));
    assert!(html.contains("売上 &lt;2026&gt;"));
    assert!(html.contains("123.5"));
    assert!(html.contains("colspan=\"2\""));
    assert!(html.contains("Second sheet"));
    assert!(!html.contains("hidden sheet secret"));
    assert!(!html.contains("hidden row secret"));
    assert!(!html.contains("hidden column secret"));
}

#[test]
fn presentation_html_contains_visible_slide_text_image_and_table() {
    use ibis_formats::slides_html::{Labels, slides_to_html};
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../test/web/fixtures/html-export.pptx"
    ))
    .unwrap();
    let p = ibis_formats::open(bytes).unwrap().presentation;
    let html = slides_to_html(&p, "Slides", "ja", &Labels::default()).unwrap();
    assert!(html.contains("Slide &lt;one&gt;") && html.contains("日本語"));
    assert!(html.contains("data:image/png;base64,"));
    assert!(html.contains("Third slide"));
    assert!(html.contains("Cell A") && html.contains("Cell B"));
    assert!(html.to_ascii_lowercase().contains("background:#4f81bd"));
    assert!(!html.contains("hidden slide secret"));
    assert_eq!(html.matches("class=\"slide\"").count(), 2);
}

#[test]
fn workbook_html_rejects_unbounded_sparse_grid() {
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../test/web/fixtures/html-export.xlsx"
    ))
    .unwrap();
    let mut p = ibis_formats::open(bytes).unwrap().presentation;
    let sheet = p
        .slides
        .iter_mut()
        .flat_map(|s| s.shapes.iter_mut())
        .find_map(|shape| match &mut shape.kind {
            ibis_doc_model::ShapeKind::Sheet(sheet) => Some(std::sync::Arc::make_mut(sheet)),
            _ => None,
        })
        .unwrap();
    let mut far = sheet.cells[0].clone();
    far.row = 1_000_000;
    far.column = 20;
    sheet.cells.push(far);
    sheet.cells.sort_by_key(|c| (c.row, c.column));
    let error = ibis_formats::html_export::export_workbook_html(&p, "Sparse").unwrap_err();
    assert!(error.to_string().contains("too large or sparse"));
}

#[test]
fn workbook_html_rasterizes_charts_deduplicates_pictures_and_notes_omissions() {
    use ibis_doc_model::{
        AutoShape, Color, EmuRect, Fill, Geometry, MediaFormat, Picture, Placeholder, Rgb, Shape,
        ShapeId, ShapeKind, SheetState,
    };
    use ibis_formats::html_export::{export_workbook_html, export_workbook_html_with};

    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../test/web/fixtures/html-export.xlsx"
    ))
    .unwrap();
    let mut p = ibis_formats::open(bytes).unwrap().presentation;
    let media = p.add_media(MediaFormat::Png, vec![0x89, b'P', b'N', b'G', 1, 2, 3, 4]);
    let slide_id = p
        .workbook
        .as_ref()
        .unwrap()
        .sheets
        .iter()
        .find(|s| s.state == SheetState::Visible && !s.other)
        .and_then(|s| s.slide)
        .unwrap();
    let slide = p.slides.iter_mut().find(|s| s.id == slide_id).unwrap();
    for id in [10_001, 10_002] {
        slide.shapes.push(Shape::new(
            ShapeId(id),
            EmuRect::new(0, 0, 952_500, 952_500),
            ShapeKind::Picture(Picture::new(media)),
        ));
    }
    slide.shapes.push(Shape::new(
        ShapeId(10_003),
        EmuRect::new(0, 0, 1_905_000, 952_500),
        ShapeKind::Placeholder(Placeholder::Chart),
    ));
    slide.shapes.push(Shape::new(
        ShapeId(10_004),
        EmuRect::new(0, 0, 952_500, 952_500),
        ShapeKind::Auto(AutoShape::new(
            Geometry::Ellipse,
            Fill::Solid(Color::opaque(Rgb(0x336699))),
            None,
        )),
    ));

    let plain = String::from_utf8(export_workbook_html(&p, "Book").unwrap()).unwrap();
    assert_eq!(plain.matches("data:image/png;base64,").count(), 1);
    assert_eq!(plain.matches("class=\"sheet-pic m").count(), 2);
    assert!(plain.contains("data-omitted-objects=\"2\""), "{plain}");

    let rasterized = String::from_utf8(
        export_workbook_html_with(&p, "Book", &|shape, _| {
            if matches!(shape.kind, ShapeKind::Chart(_) | ShapeKind::Placeholder(_)) {
                Some(vec![0x89, b'P', b'N', b'G', 9, 8, 7])
            } else {
                None
            }
        })
        .unwrap(),
    )
    .unwrap();
    assert!(
        rasterized.contains("class=\"sheet-object\"><img alt=\"Chart\" src=\"data:image/png;base64,"),
        "{rasterized}"
    );
    assert!(rasterized.contains("data-omitted-objects=\"1\""), "{rasterized}");
}

#[test]
fn single_sheet_html_escapes_text_and_handles_empty_or_missing_sheet() {
    use ibis_formats::html_export::{SheetHtmlError, export_sheet_html};

    let book = |csv: &str| {
        let bytes = ibis_formats::csv::workbook_from(csv, "Data").expect("a workbook");
        ibis_formats::open(bytes).expect("opens").presentation
    };

    let html = export_sheet_html(&book("品名,数量\n\"a<b & \"\"c\"\"\nline2\",1234.5\n"), 0).unwrap();
    assert!(html.starts_with("<!DOCTYPE html>"));
    assert!(html.contains("品名"));
    assert!(html.contains("a&lt;b &amp; \"c\"<br>line2"), "{html}");
    assert!(!html.contains("mso-") && !html.contains("x:num"));

    let empty = export_sheet_html(&book(""), 0).unwrap();
    assert!(!empty.contains("<tr>"));
    assert_eq!(export_sheet_html(&book(""), 5), Err(SheetHtmlError::NoSheet));
}
