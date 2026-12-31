// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! End-to-end CLI tests for commercial print & direct export features:
//! - Phase 1: `--export jpg|jpeg` (`--jpeg-quality`), `--export bmp`, and GPU-free Office-to-SVG 1.1 (`--export svg`, `--pdf-reverse-pages`).
//! - Phase 2: `--export pdfx-4`, `--export pdfx-4p`, CMYK/ICC profile management (`--icc-profile`, `--pdf-cmyk`, `--bleed`, `--icc-output-condition`, `--icc-profile-url`), and `--check pdf-x`.
//! - Phase 3: Hybrid transparency flattening for `--export pdfx-1a` and `--export pdfx-3`, plus `--pdf-transparency keep` and `--no-pdf-error-on-fault`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use ibis_doc_model::sheet::{CellKind, CellValue, SheetCell};
use ibis_doc_model::{
    Alpha, AutoShape, Color, EmuRect, Fill, Geometry, Presentation, Rgb, Shape, ShapeId, ShapeKind,
    SlideId, TextBody, TextStyle,
};
use ibis_pdf::cos::{CosDict, CosObj};
use ibis_pdf::{PdfContainer, PdfXStandard, inspect_pdf_x};

const PT_EMU: i64 = 12_700;

fn rect_pt(x: i64, y: i64, w: i64, h: i64) -> EmuRect {
    EmuRect::new(x * PT_EMU, y * PT_EMU, w * PT_EMU, h * PT_EMU)
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fresh_dir(name: &str) -> PathBuf {
    let dir = root().join("target/print_pdfx_image_svg").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ibisOffice"))
        .args(args)
        .output()
        .expect("ibisOffice binary executes")
}

fn files_with_ext(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)))
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}

fn write_sample_docx(path: &Path) {
    let md = "---\ntitle: Commercial Print Spec\nauthor: Sorane Team\nlang: en-US\n---\n\n\
              # Quarterly Print Report\n\n\
              Body copy with an external link to [Sorane Docs](https://docs.sorane.dev).\n\n\
              | Item | Amount |\n\
              | --- | --- |\n\
              | Offset | 500 |\n\
              | Digital | 250 |\n";
    let bytes =
        ibis_formats::markdown::import_markdown_to_docx_bytes(md.as_bytes()).expect("md -> docx");
    std::fs::write(path, bytes).expect("write docx");
}

fn write_sample_xlsx(path: &Path) {
    let blank = ibis_formats::blank_file(ibis_formats::Kind::Workbook).expect("blank xlsx");
    let mut opened = ibis_formats::save::open(blank).expect("open blank xlsx");
    {
        let pres = &mut opened.presentation;
        pres.properties.title = Some("Print Cost Sheet".into());
        if let Some(wb) = pres.workbook.as_mut() {
            std::sync::Arc::make_mut(wb).properties.title = Some("Print Cost Sheet".into());
        }
        if let Some(slide) = pres.slides.first_mut()
            && let Some(shape) = slide
                .shapes
                .iter_mut()
                .find(|s| matches!(s.kind, ShapeKind::Sheet(_)))
            && let ShapeKind::Sheet(sheet_arc) = &mut shape.kind
        {
            let sheet = std::sync::Arc::make_mut(sheet_arc);
            if sheet.styles.is_empty() {
                sheet.styles.push(Default::default());
            }
            let mk_cell = |row, column, text: &str, value: CellValue, kind: CellKind| SheetCell {
                row,
                column,
                value,
                text: text.into(),
                kind,
                formula: None,
                style: 0,
                phonetic: None,
                runs: None,
            };
            sheet.cells = vec![
                mk_cell(0, 0, "Stock", CellValue::Text("Stock".into()), CellKind::Text),
                mk_cell(0, 1, "GSM", CellValue::Text("GSM".into()), CellKind::Text),
                mk_cell(1, 0, "Coated", CellValue::Text("Coated".into()), CellKind::Text),
                mk_cell(1, 1, "135", CellValue::Number(135.0), CellKind::Number),
            ]
            .into();
        }
    }
    let bytes = opened
        .source
        .save(&opened.presentation, ibis_formats::save::SaveOptions::default())
        .expect("save xlsx");
    std::fs::write(path, bytes).expect("write xlsx");
}

/// 2-slide PPTX:
/// - Slide 1: 100% opaque vector rectangle + text (`Slide One Vector`).
/// - Slide 2: 50%-alpha translucent rectangle + text (`Slide Two Alpha`).
fn write_two_slide_pptx(path: &Path) {
    let blank = ibis_formats::blank_file(ibis_formats::Kind::Presentation).expect("blank pptx");
    let mut opened = ibis_formats::save::open(blank).expect("open blank pptx");
    {
        let pres: &mut Presentation = &mut opened.presentation;
        pres.properties.title = Some("Hybrid Print Deck".into());

        let mut slide1 = pres.slides[0].clone();
        slide1.shapes.clear();
        let mut opaque_box = AutoShape::new(
            Geometry::Rect,
            Fill::Solid(Color::opaque(Rgb(0x1E64C8))),
            None,
        );
        opaque_box.text = Some(TextBody::plain("Slide One Vector", TextStyle::default()));
        slide1.shapes.push(Shape::new(
            ShapeId(201),
            rect_pt(60, 60, 420, 120),
            ShapeKind::Auto(opaque_box),
        ));

        let mut slide2 = pres.slides[0].clone();
        slide2.id = SlideId(slide1.id.0.saturating_add(1));
        slide2.shapes.clear();
        let translucent = Color {
            rgb: Rgb(0xDC2828),
            alpha: Alpha::from_ooxml(50_000),
            theme: None,
        };
        let mut alpha_box = AutoShape::new(Geometry::Rect, Fill::Solid(translucent), None);
        alpha_box.text = Some(TextBody::plain("Slide Two Alpha", TextStyle::default()));
        slide2.shapes.push(Shape::new(
            ShapeId(202),
            rect_pt(80, 90, 420, 140),
            ShapeKind::Auto(alpha_box),
        ));

        pres.slides = vec![slide1, slide2];
    }
    let bytes = opened
        .source
        .save(&opened.presentation, ibis_formats::save::SaveOptions::default())
        .expect("save pptx");
    std::fs::write(path, bytes).expect("write pptx");
}

fn deref_dict(container: &mut PdfContainer, obj: &CosObj) -> Option<CosDict> {
    match container.deref(obj).ok()? {
        CosObj::Dict(d) | CosObj::Stream { dict: d, .. } => Some(d),
        _ => None,
    }
}

fn collect_page_dicts(container: &mut PdfContainer) -> Vec<CosDict> {
    let (_, catalog) = container.catalog().unwrap();
    let Some(pages_ref) = catalog.get(b"Pages").cloned() else {
        return Vec::new();
    };
    let mut stack = vec![pages_ref];
    let mut out = Vec::new();
    while let Some(obj) = stack.pop() {
        let Some(dict) = deref_dict(container, &obj) else {
            continue;
        };
        match dict.get_name(b"Type") {
            Some(b"Pages") => {
                if let Some(CosObj::Array(kids)) = dict
                    .get(b"Kids")
                    .and_then(|o| container.deref(o).ok())
                {
                    for kid in kids.into_iter().rev() {
                        stack.push(kid);
                    }
                }
            }
            Some(b"Page") => out.push(dict),
            _ => {}
        }
    }
    out
}

fn extract_embedded_icc(pdf_bytes: &[u8]) -> Option<Vec<u8>> {
    let mut container = PdfContainer::from_bytes(pdf_bytes.to_vec()).ok()?;
    let (_, catalog) = container.catalog().ok()?;
    let intents = match container.deref(catalog.get(b"OutputIntents")?).ok()? {
        CosObj::Array(a) => a,
        _ => return None,
    };
    for item in intents {
        let Some(oi) = deref_dict(&mut container, &item) else {
            continue;
        };
        if let Some(dest) = oi.get(b"DestOutputProfile")
            && let Ok(CosObj::Stream { dict, data }) = container.deref(dest)
        {
            return container.decode_stream(&dict, &data).ok();
        }
    }
    None
}

#[test]
fn phase1_jpeg_and_bmp_export_from_office_docs() {
    let dir = fresh_dir("phase1_images");
    let docx = dir.join("sample.docx");
    let pptx = dir.join("deck.pptx");
    write_sample_docx(&docx);
    write_two_slide_pptx(&pptx);

    // JPEG with explicit quality
    let jpg_out = dir.join("jpg");
    let out = run_cli(&[
        "--export",
        "jpg",
        "--jpeg-quality",
        "82",
        "--dpi",
        "72",
        "--out-dir",
        jpg_out.to_str().unwrap(),
        pptx.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "jpg export failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let jpgs = files_with_ext(&jpg_out, "jpg");
    assert_eq!(jpgs.len(), 2, "2 slides -> 2 JPEGs: {jpgs:?}");
    for p in &jpgs {
        let bytes = std::fs::read(p).unwrap();
        assert!(bytes.starts_with(&[0xFF, 0xD8]), "JPEG SOI header in {}", p.display());
        let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
            .expect("valid JPEG");
        assert!(img.width() > 50 && img.height() > 50);
    }

    // BMP from DOCX
    let bmp_out = dir.join("bmp");
    let out = run_cli(&[
        "--export",
        "bmp",
        "--dpi",
        "72",
        "--out-dir",
        bmp_out.to_str().unwrap(),
        docx.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "bmp export failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let bmps = files_with_ext(&bmp_out, "bmp");
    assert!(!bmps.is_empty(), "at least one BMP exported");
    for p in &bmps {
        let bytes = std::fs::read(p).unwrap();
        assert!(bytes.starts_with(b"BM"), "BMP magic header in {}", p.display());
        let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Bmp)
            .expect("valid BMP");
        assert!(img.width() > 50 && img.height() > 50);
    }

    // PNG without GPU/Vulkan driver (CPU fallback for ibisjp/ibis-office#524)
    let png_out = dir.join("png");
    let out = run_cli(&[
        "--export",
        "png",
        "--dpi",
        "72",
        "--out-dir",
        png_out.to_str().unwrap(),
        pptx.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "png export failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let pngs = files_with_ext(&png_out, "png");
    assert_eq!(pngs.len(), 2, "2 slides -> 2 PNGs: {pngs:?}");
    for p in &pngs {
        let bytes = std::fs::read(p).unwrap();
        assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']), "PNG header in {}", p.display());
        let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
            .expect("valid PNG");
        assert!(img.width() > 50 && img.height() > 50);
    }

    // Multi-page TIFF and image PDF without GPU/Vulkan driver
    let tif_out = dir.join("tif");
    let out = run_cli(&[
        "--export",
        "tif",
        "--dpi",
        "72",
        "--out-dir",
        tif_out.to_str().unwrap(),
        pptx.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "tif export failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let tifs = files_with_ext(&tif_out, "tif");
    assert_eq!(tifs.len(), 1, "multipage TIFF written: {tifs:?}");
    assert!(std::fs::metadata(&tifs[0]).unwrap().len() > 256);

    let pdf_img_out = dir.join("pdf-image");
    let out = run_cli(&[
        "--export",
        "pdf-image",
        "--dpi",
        "72",
        "--out-dir",
        pdf_img_out.to_str().unwrap(),
        docx.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "pdf-image export failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let pdf_imgs = files_with_ext(&pdf_img_out, "pdf");
    assert_eq!(pdf_imgs.len(), 1, "pdf-image written: {pdf_imgs:?}");
    assert!(std::fs::read(&pdf_imgs[0]).unwrap().starts_with(b"%PDF-"));
}

#[test]
fn phase1_svg_page_export_and_reverse_pages() {
    let dir = fresh_dir("phase1_svg");
    let docx = dir.join("sample.docx");
    let xlsx = dir.join("sheet.xlsx");
    let pptx = dir.join("deck.pptx");
    write_sample_docx(&docx);
    write_sample_xlsx(&xlsx);
    write_two_slide_pptx(&pptx);

    for (label, input, expected_min) in [
        ("docx", &docx, 1usize),
        ("xlsx", &xlsx, 1usize),
        ("pptx", &pptx, 2usize),
    ] {
        let svg_out = dir.join(format!("svg-{label}"));
        let out = run_cli(&[
            "--export",
            "svg",
            "--out-dir",
            svg_out.to_str().unwrap(),
            input.to_str().unwrap(),
        ]);
        assert!(
            out.status.success(),
            "svg export ({label}) failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let svgs = files_with_ext(&svg_out, "svg");
        assert!(
            svgs.len() >= expected_min,
            "{label}: expected >= {expected_min} SVGs, got {svgs:?}"
        );
        for p in &svgs {
            let xml = std::fs::read_to_string(p).unwrap();
            assert!(xml.contains("<svg ") && xml.contains("viewBox="), "{label}: valid svg root");
            roxmltree::Document::parse(&xml).expect("well-formed XML");
            let tree = usvg::Tree::from_str(&xml, &usvg::Options::default())
                .expect("usvg parses exported SVG");
            assert!(tree.size().width() > 10.0 && tree.size().height() > 10.0);
        }
    }

    // Reverse pages order check on 2-slide PPTX
    let fwd_dir = dir.join("svg-pptx");
    let rev_dir = dir.join("svg-pptx-rev");
    let out = run_cli(&[
        "--export",
        "svg",
        "--pdf-reverse-pages",
        "--out-dir",
        rev_dir.to_str().unwrap(),
        pptx.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "reverse svg export failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let fwd = files_with_ext(&fwd_dir, "svg");
    let rev = files_with_ext(&rev_dir, "svg");
    assert_eq!(fwd.len(), 2);
    assert_eq!(rev.len(), 2);
    let fwd1 = std::fs::read_to_string(&fwd[0]).unwrap();
    let fwd2 = std::fs::read_to_string(&fwd[1]).unwrap();
    let rev1 = std::fs::read_to_string(&rev[0]).unwrap();
    let rev2 = std::fs::read_to_string(&rev[1]).unwrap();
    assert_ne!(fwd1, fwd2, "slide 1 and slide 2 differ");
    assert_eq!(rev1, fwd2, "--pdf-reverse-pages puts slide 2 first");
    assert_eq!(rev2, fwd1, "--pdf-reverse-pages puts slide 1 second");
}

#[test]
fn phase2_pdfx4_and_pdfx4p_and_custom_icc_and_cmyk() {
    let dir = fresh_dir("phase2_pdfx4");
    let docx = dir.join("sample.docx");
    let pptx = dir.join("deck.pptx");
    write_sample_docx(&docx);
    write_two_slide_pptx(&pptx);

    // 1. PDF/X-4 with bleed + OutputConditionIdentifier on DOCX (contains hyperlink which must be stripped)
    let x4_out = dir.join("x4-docx");
    let out = run_cli(&[
        "--export",
        "pdfx-4",
        "--bleed",
        "3",
        "--icc-output-condition",
        "JC200103",
        "--out-dir",
        x4_out.to_str().unwrap(),
        docx.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "pdfx-4 export failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let x4_pdf = files_with_ext(&x4_out, "pdf").pop().expect("x4 pdf");
    let x4_bytes = std::fs::read(&x4_pdf).unwrap();
    assert!(x4_bytes.starts_with(b"%PDF-1.6"), "PDF/X-4 header version 1.6");
    let report = inspect_pdf_x(&x4_bytes, Some(PdfXStandard::X4)).expect("inspect pdfx-4");
    assert!(report.passed, "PDF/X-4 preflight failed: {report:#?}");

    // Verify TrimBox inset by 3mm (~8.504 pt), BleedBox present, no Annots/Outlines
    let mut container = PdfContainer::from_bytes(x4_bytes.clone()).unwrap();
    let (_, catalog) = container.catalog().unwrap();
    assert!(catalog.get(b"Outlines").is_none(), "PDF/X strips Outlines");
    let pages = collect_page_dicts(&mut container);
    assert!(!pages.is_empty());
    for page in &pages {
        assert!(page.get(b"TrimBox").is_some(), "TrimBox present");
        assert!(page.get(b"BleedBox").is_some(), "BleedBox present when --bleed 3");
        assert!(page.get(b"Annots").is_none(), "PDF/X strips interactive link annotations");
    }

    // 2. --check pdf-x CLI exits 0 for valid PDF/X-4, and exits 1 for plain PDF
    let check_ok = run_cli(&[
        "--check",
        "pdf-x",
        "--pdfx-profile",
        "4",
        x4_pdf.to_str().unwrap(),
    ]);
    assert!(
        check_ok.status.success(),
        "--check pdf-x should pass: stdout={} stderr={}",
        String::from_utf8_lossy(&check_ok.stdout),
        String::from_utf8_lossy(&check_ok.stderr)
    );
    let check_json: serde_json::Value =
        serde_json::from_slice(&check_ok.stdout).expect("valid JSON from --check pdf-x");
    assert_eq!(check_json["passed"], serde_json::Value::Bool(true));

    let plain_out = dir.join("plain-docx");
    let out = run_cli(&[
        "--export",
        "pdf",
        "--out-dir",
        plain_out.to_str().unwrap(),
        docx.to_str().unwrap(),
    ]);
    assert!(out.status.success());
    let plain_pdf = files_with_ext(&plain_out, "pdf").pop().expect("plain pdf");
    let check_fail = run_cli(&["--check", "pdf-x", plain_pdf.to_str().unwrap()]);
    assert_eq!(
        check_fail.status.code(),
        Some(1),
        "plain PDF should fail --check pdf-x with exit code 1"
    );
    let fail_json: serde_json::Value =
        serde_json::from_slice(&check_fail.stdout).expect("valid JSON");
    assert_eq!(fail_json["passed"], serde_json::Value::Bool(false));

    // 3. Extract embedded ICC and pass it back via `--icc-profile` + `--pdf-cmyk`
    let icc_bytes = extract_embedded_icc(&x4_bytes).expect("PDF/X-4 embeds CMYK ICC");
    assert!(icc_bytes.len() > 128 && &icc_bytes[16..20] == b"CMYK");
    let icc_path = dir.join("custom_cmyk.icc");
    std::fs::write(&icc_path, &icc_bytes).unwrap();

    let x4_cmyk_out = dir.join("x4-cmyk");
    let out = run_cli(&[
        "--export",
        "pdfx-4",
        "--pdf-cmyk",
        "--icc-profile",
        icc_path.to_str().unwrap(),
        "--out-dir",
        x4_cmyk_out.to_str().unwrap(),
        pptx.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "pdfx-4 --pdf-cmyk failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let x4_cmyk_pdf = files_with_ext(&x4_cmyk_out, "pdf").pop().unwrap();
    let x4_cmyk_bytes = std::fs::read(&x4_cmyk_pdf).unwrap();
    let report = inspect_pdf_x(&x4_cmyk_bytes, Some(PdfXStandard::X4)).unwrap();
    assert!(report.passed, "PDF/X-4 CMYK preflight failed: {report:#?}");
    // Because --pdf-cmyk converts all colors to DeviceCMYK, even X-1a's colorspace check sees zero RGB.
    let x1a_color_check = inspect_pdf_x(&x4_cmyk_bytes, Some(PdfXStandard::X1a2001))
        .unwrap()
        .checks
        .into_iter()
        .find(|c| c.id == "colorspace_rule")
        .unwrap();
    assert!(
        x1a_color_check.passed,
        "--pdf-cmyk must emit zero RGB ops: {x1a_color_check:?}"
    );

    // 4. PDF/X-4p with external profile URL (must use DestOutputProfileRef, no embedded profile)
    let x4p_out = dir.join("x4p");
    let out = run_cli(&[
        "--export",
        "pdfx-4p",
        "--icc-profile-url",
        "https://example.org/JapanColor2001Coated.icc",
        "--out-dir",
        x4p_out.to_str().unwrap(),
        pptx.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "pdfx-4p export failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let x4p_pdf = files_with_ext(&x4p_out, "pdf").pop().unwrap();
    let x4p_bytes = std::fs::read(&x4p_pdf).unwrap();
    let report = inspect_pdf_x(&x4p_bytes, Some(PdfXStandard::X4p)).unwrap();
    assert!(report.passed, "PDF/X-4p preflight failed: {report:#?}");
    assert!(
        extract_embedded_icc(&x4p_bytes).is_none(),
        "PDF/X-4p must not embed DestOutputProfile"
    );
}

#[test]
fn phase3_pdfx1a_and_pdfx3_hybrid_transparency_flattening() {
    let dir = fresh_dir("phase3_flatten");
    let pptx = dir.join("hybrid.pptx");
    write_two_slide_pptx(&pptx);

    // 1. PDF/X-1a:2001 (CMYK only + auto hybrid transparency flattening)
    let x1a_out = dir.join("x1a");
    let out = run_cli(&[
        "--export",
        "pdfx-1a",
        "--dpi",
        "150",
        "--bleed",
        "3",
        "--out-dir",
        x1a_out.to_str().unwrap(),
        pptx.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "pdfx-1a export failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let x1a_pdf = files_with_ext(&x1a_out, "pdf").pop().expect("x1a pdf");
    let x1a_bytes = std::fs::read(&x1a_pdf).unwrap();
    assert!(x1a_bytes.starts_with(b"%PDF-1.4"), "PDF/X-1a header version 1.4");
    let report = inspect_pdf_x(&x1a_bytes, Some(PdfXStandard::X1a2001)).expect("inspect pdfx-1a");
    assert!(report.passed, "PDF/X-1a preflight failed: {report:#?}");

    // Verify hybrid behavior: slide 1 stays vector (has fonts + extractable text), slide 2 is flattened to an opaque CMYK image XObject
    let mut container = PdfContainer::from_bytes(x1a_bytes).unwrap();
    let pages = collect_page_dicts(&mut container);
    assert_eq!(pages.len(), 2, "2 pages");
    let res1 = deref_dict(&mut container, pages[0].get(b"Resources").unwrap()).unwrap();
    let res2 = deref_dict(&mut container, pages[1].get(b"Resources").unwrap()).unwrap();
    assert!(
        res1.get(b"Font").is_some(),
        "Slide 1 (opaque) should stay vector with embedded font resources"
    );
    let xobjs2 = deref_dict(&mut container, res2.get(b"XObject").expect("Slide 2 flattened image XObject"))
        .unwrap();
    let mut saw_cmyk_image = false;
    for (_, val) in xobjs2.entries() {
        if let Ok(CosObj::Stream { dict, .. }) = container.deref(val)
            && dict.get_name(b"Subtype") == Some(b"Image")
        {
            assert!(dict.get(b"SMask").is_none(), "Flattened PDF/X-1a image must have no /SMask");
            if dict.get_name(b"ColorSpace") == Some(b"DeviceCMYK") {
                saw_cmyk_image = true;
            }
        }
    }
    assert!(saw_cmyk_image, "Slide 2 must contain a DeviceCMYK flattened image XObject");

    // Extract text from x1a PDF to confirm slide 1 vector text survived
    let txt_out = dir.join("x1a-txt");
    let out = run_cli(&[
        "--export",
        "txt",
        "--out-dir",
        txt_out.to_str().unwrap(),
        x1a_pdf.to_str().unwrap(),
    ]);
    assert!(out.status.success());
    let txt_file = files_with_ext(&txt_out, "txt").pop().unwrap();
    let extracted = std::fs::read_to_string(txt_file).unwrap();
    assert!(
        extracted.contains("Slide One Vector"),
        "Slide 1 vector text preserved: got {extracted:?}"
    );

    // 2. PDF/X-3:2002 on the same transparent 2-slide PPTX
    let x3_out = dir.join("x3");
    let out = run_cli(&[
        "--export",
        "pdfx-3",
        "--dpi",
        "150",
        "--out-dir",
        x3_out.to_str().unwrap(),
        pptx.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "pdfx-3 export failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let x3_pdf = files_with_ext(&x3_out, "pdf").pop().expect("x3 pdf");
    let x3_bytes = std::fs::read(&x3_pdf).unwrap();
    let report = inspect_pdf_x(&x3_bytes, Some(PdfXStandard::X32002)).expect("inspect pdfx-3");
    assert!(report.passed, "PDF/X-3 preflight failed: {report:#?}");

    // 3. `--pdf-transparency keep` on PDF/X-1a with translucent shape must fail preflight & leave no broken file
    let keep_fail_out = dir.join("x1a-keep-fail");
    let out = run_cli(&[
        "--export",
        "pdfx-1a",
        "--pdf-transparency",
        "keep",
        "--out-dir",
        keep_fail_out.to_str().unwrap(),
        pptx.to_str().unwrap(),
    ]);
    assert!(
        !out.status.success(),
        "pdfx-1a --pdf-transparency keep on transparent deck must fail preflight"
    );
    assert!(
        files_with_ext(&keep_fail_out, "pdf").is_empty(),
        "failed PDF/X export must not leave a broken output file"
    );

    // 4. `--no-pdf-error-on-fault` warns and still writes the file
    let keep_warn_out = dir.join("x1a-keep-warn");
    let out = run_cli(&[
        "--export",
        "pdfx-1a",
        "--pdf-transparency",
        "keep",
        "--no-pdf-error-on-fault",
        "--out-dir",
        keep_warn_out.to_str().unwrap(),
        pptx.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "pdfx-1a --no-pdf-error-on-fault should succeed with warning: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !files_with_ext(&keep_warn_out, "pdf").is_empty(),
        "PDF written when --no-pdf-error-on-fault is set"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("warning"),
        "expected preflight warning on stderr, got: {stderr}"
    );
}
