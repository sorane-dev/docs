// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Pure-Rust CSS Paged Media typesetting and PDF export adapter backed by `sorane-typeset` 1.0.
//!
//! Connects `soraneDocs` directly to deterministic, browser-independent PDF generation for:
//! - Markdown manuscripts (via `sorane_mark_bridge::render_markdown_to_html`)
//! - Standalone HTML5 + CSS documents
//! - Official Japanese e-Gov XML / XSLT ZIP packages (via `egov::render_official_package_html`
//!   and `egov::to_printable_html`)
//! - Multi-chapter W3C / Vivliostyle WebPub directories (`publication.json`)
//!
//! Also provides [`register_font_collection_bytes`] and [`load_auto_fonts`] with first-class
//! `.ttc`/`.otc` multi-face collection support (including Bunsen MJ/GJ/EX composite families).

use std::path::Path;

pub use sorane_typeset::font::{FontBundle, FontRole};
pub use sorane_typeset::layout::{FragmentTree, LayoutDiagnostic};
pub use sorane_typeset::pdf::{PdfOptions, PdfStandard};

use crate::Error;
use crate::markdown::sorane_mark_bridge::{MarkdownHtmlOptions, render_markdown_to_html};

/// Maximum font file size accepted by [`load_font_file`] (accommodates 118 MiB Bunsen `.otc` files).
#[cfg(not(target_family = "wasm"))]
const MAX_FONT_FILE_BYTES: u64 = 160 * 1024 * 1024;

/// Maximum faces extracted from a single OpenType Font Collection (`.ttc`/`.otc`).
const MAX_COLLECTION_FACES: u32 = 8;

/// Options controlling CSS Paged Media typesetting and PDF serialization.
#[derive(Clone, Debug)]
pub struct TypesetPdfOptions<'a> {
    pub title: Option<&'a str>,
    pub lang: Option<&'a str>,
    pub tagged: bool,
    pub standard: PdfStandard,
    pub enable_links: bool,
    pub extra_css: &'a [&'a str],
    /// Optional writing mode override (`"horizontal"`, `"horizontal-tb"`, `"vertical"`, or `"vertical-rl"`).
    pub writing_mode: Option<&'a str>,
    /// Optional CSS `@page { size: ...; }` override (e.g. `"A4"`, `"A4 landscape"`, `"JIS-B5"`).
    pub page_size: Option<&'a str>,
    /// Allow XSS-safe HTML tags when rendering Markdown sources via `sorane-mark` 1.0.
    pub allow_safe_html: bool,
    /// Optional base directory for resolving Markdown `vars_file`, `::: include`, and `design_system`.
    pub base_dir: Option<&'a Path>,
}

impl Default for TypesetPdfOptions<'_> {
    fn default() -> Self {
        Self {
            title: None,
            lang: None,
            tagged: true,
            standard: PdfStandard::Default,
            enable_links: true,
            extra_css: &[],
            writing_mode: None,
            page_size: None,
            allow_safe_html: true,
            base_dir: None,
        }
    }
}

/// Output of PDF typesetting via `sorane-typeset`.
#[derive(Clone, Debug)]
pub struct TypesetPdfOutput {
    pub pdf_bytes: Vec<u8>,
    pub page_count: usize,
    pub diagnostics: Vec<LayoutDiagnostic>,
    pub converged: bool,
    pub outline_count: usize,
}

/// Layout-only diagnostic report (no PDF encoding performed).
#[derive(Clone, Debug, serde::Serialize)]
pub struct TypesetDiagnosticsReport {
    pub page_count: usize,
    pub converged: bool,
    pub error_count: usize,
    pub warning_count: usize,
    pub diagnostics: Vec<LayoutDiagnostic>,
}

/// Parse a user-facing PDF conformance standard identifier into [`PdfStandard`].
pub fn parse_pdf_standard(name: &str) -> Result<PdfStandard, Error> {
    match name.trim().to_ascii_lowercase().as_str() {
        "" | "default" | "pdf" | "pdf-1.7" => Ok(PdfStandard::Default),
        "pdf-a2b" | "pdfa2b" | "pdf/a-2b" | "a2b" => Ok(PdfStandard::PdfA2b),
        "pdf-a4" | "pdfa4" | "pdf/a-4" | "a4" => Ok(PdfStandard::PdfA4),
        "pdf-x4" | "pdfx4" | "pdf/x-4" | "x4" => Ok(PdfStandard::PdfX4),
        "pdf-ua1" | "pdfua1" | "pdf/ua-1" | "ua1" => Ok(PdfStandard::PdfUa1),
        "pdf-a2b-ua1" | "pdfa2b-ua1" | "pdf/a-2b+ua-1" => Ok(PdfStandard::PdfA2bUa1),
        other => Err(Error::new(format!(
            "unsupported PDF standard '{other}' (expected default, pdf-a2b, pdf-a4, pdf-x4, pdf-ua1, or pdf-a2b-ua1)"
        ))),
    }
}

fn collection_face_count(bytes: &[u8]) -> u32 {
    if bytes.len() >= 12 && &bytes[0..4] == b"ttcf" {
        let count = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        count.clamp(1, MAX_COLLECTION_FACES)
    } else {
        1
    }
}

/// Register raw TTF/OTF/WOFF/WOFF2 or OpenType collection (`.ttc`/`.otc`) bytes in `bundle`.
///
/// Face `0` is registered under `role` (and `family`/`aliases` if specified). Additional faces
/// in multi-face collections (such as Bunsen MJ/GJ/EX `.otc` files) are registered as
/// [`FontRole::CjkFallback`] and attached to the same `family`/`aliases` so composite glyph
/// fallback works seamlessly during shaping.
///
/// Returns the number of registered faces.
pub fn register_font_collection_bytes(
    bundle: &mut FontBundle,
    family: Option<&str>,
    aliases: &[&str],
    role: FontRole,
    bytes: Vec<u8>,
) -> Result<usize, Error> {
    let face_count = collection_face_count(&bytes);
    let mut registered = 0usize;

    let primary_id = if let Some(fam) = family.map(str::trim).filter(|s| !s.is_empty()) {
        let weight = match role {
            FontRole::Bold | FontRole::BoldItalic => 700,
            _ => 400,
        };
        let italic = matches!(role, FontRole::Italic | FontRole::BoldItalic);
        bundle
            .add_named_font(fam, weight, italic, bytes.clone(), 0)
            .map_err(|e| Error::new(e.to_string()))?
    } else {
        bundle
            .add_font(role, bytes.clone(), 0)
            .map_err(|e| Error::new(e.to_string()))?
    };
    for &alias in aliases {
        if !alias.trim().is_empty() {
            bundle.add_family_alias(primary_id, alias);
        }
    }
    if family.is_some() {
        let _ = bundle.add_font(role, bytes.clone(), 0);
    }
    registered += 1;

    for face_idx in 1..face_count {
        let aux_res = if let Some(fam) = family.map(str::trim).filter(|s| !s.is_empty()) {
            let id = bundle.add_named_font(fam, 400, false, bytes.clone(), face_idx);
            if let Ok(fid) = id {
                for &alias in aliases {
                    if !alias.trim().is_empty() {
                        bundle.add_family_alias(fid, alias);
                    }
                }
            }
            let _ = bundle.add_font(FontRole::CjkFallback, bytes.clone(), face_idx);
            id
        } else {
            bundle.add_font(FontRole::CjkFallback, bytes.clone(), face_idx)
        };
        if aux_res.is_ok() {
            registered += 1;
        }
    }

    Ok(registered)
}

/// Load a font file (`.ttf`, `.otf`, `.ttc`, `.otc`, `.woff`, `.woff2`) into `bundle`.
///
/// When `face_index` is `Some(idx)`, only that single face is loaded; when `None`, all faces
/// in `.ttc`/`.otc` collections (up to 8) are registered via [`register_font_collection_bytes`].
#[cfg(not(target_family = "wasm"))]
pub fn load_font_file(
    bundle: &mut FontBundle,
    role: FontRole,
    path: &Path,
    face_index: Option<u32>,
    family: Option<&str>,
) -> Result<usize, Error> {
    let meta = std::fs::metadata(path)
        .map_err(|e| Error::new(format!("{}: {e}", path.display())))?;
    if !meta.is_file() {
        return Err(Error::new(format!("{}: not a regular file", path.display())));
    }
    if meta.len() > MAX_FONT_FILE_BYTES {
        return Err(Error::new(format!(
            "{}: font file exceeds {MAX_FONT_FILE_BYTES} bytes",
            path.display()
        )));
    }
    let bytes = std::fs::read(path)
        .map_err(|e| Error::new(format!("{}: {e}", path.display())))?;

    if let Some(idx) = face_index {
        if let Some(fam) = family.map(str::trim).filter(|s| !s.is_empty()) {
            let weight = match role {
                FontRole::Bold | FontRole::BoldItalic => 700,
                _ => 400,
            };
            let italic = matches!(role, FontRole::Italic | FontRole::BoldItalic);
            bundle
                .add_named_font(fam, weight, italic, bytes.clone(), idx)
                .map_err(|e| Error::new(e.to_string()))?;
            let _ = bundle.add_font(role, bytes, idx);
        } else {
            bundle
                .add_font(role, bytes, idx)
                .map_err(|e| Error::new(e.to_string()))?;
        }
        return Ok(1);
    }

    register_font_collection_bytes(bundle, family, &[], role, bytes)
}

/// Discover common OS Latin/Mono/CJK fonts (plus user Bunsen `.otc` composite fonts when installed).
#[cfg(not(target_family = "wasm"))]
pub fn load_auto_fonts() -> FontBundle {
    let mut bundle = FontBundle::new();

    let role_candidates: &[(FontRole, &[(&str, u32)])] = &[
        (
            FontRole::Regular,
            &[
                ("/System/Library/Fonts/Helvetica.ttc", 0),
                ("/System/Library/Fonts/Supplemental/Arial.ttf", 0),
                ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 0),
                ("/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf", 0),
                (r"C:\Windows\Fonts\segoeui.ttf", 0),
                (r"C:\Windows\Fonts\arial.ttf", 0),
            ],
        ),
        (
            FontRole::Bold,
            &[
                ("/System/Library/Fonts/Helvetica.ttc", 1),
                ("/System/Library/Fonts/Supplemental/Arial Bold.ttf", 0),
                ("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", 0),
                (r"C:\Windows\Fonts\segoeuib.ttf", 0),
            ],
        ),
        (
            FontRole::Mono,
            &[
                ("/System/Library/Fonts/Menlo.ttc", 0),
                ("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", 0),
                (r"C:\Windows\Fonts\consola.ttf", 0),
            ],
        ),
        (
            FontRole::CjkFallback,
            &[
                ("/System/Library/Fonts/ヒラギノ明朝 ProN.ttc", 0),
                ("/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc", 0),
                ("/System/Library/Fonts/Hiragino Sans GB.ttc", 0),
                ("/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc", 0),
                ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 0),
                ("/usr/share/fonts/opentype/ipafont-mincho/ipam.ttf", 0),
                ("/usr/share/fonts/opentype/ipafont-gothic/ipag.ttf", 0),
                (r"C:\Windows\Fonts\YuGothR.ttc", 0),
                (r"C:\Windows\Fonts\meiryo.ttc", 0),
                (r"C:\Windows\Fonts\msgothic.ttc", 0),
            ],
        ),
    ];

    for (role, candidates) in role_candidates {
        for (path_str, face_index) in *candidates {
            let path = Path::new(path_str);
            if path.is_file()
                && load_font_file(&mut bundle, *role, path, Some(*face_index), None).is_ok()
            {
                break;
            }
        }
    }

    // Register user-installed Bunsen OTC composite families if available.
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let home_path = Path::new(&home);
        let bunsen_dirs = [
            home_path.join("Library/Fonts"),
            home_path.join(".local/share/fonts"),
        ];
        let bunsen_specs: &[(&str, &str, &[&str])] = &[
            ("BunsenMincho-VF.otc", "Bunsen Mincho", &["文選明朝"]),
            ("BunsenGothic-VF.otc", "Bunsen Gothic", &["文選ゴシック"]),
        ];
        for dir in &bunsen_dirs {
            for &(file_name, family, aliases) in bunsen_specs {
                let path = dir.join(file_name);
                if path.is_file()
                    && let Ok(meta) = std::fs::metadata(&path)
                    && meta.len() <= MAX_FONT_FILE_BYTES
                    && let Ok(bytes) = std::fs::read(&path)
                {
                    let _ = register_font_collection_bytes(
                        &mut bundle,
                        Some(family),
                        aliases,
                        FontRole::CjkFallback,
                        bytes,
                    );
                }
            }
        }
    }

    bundle
}

fn build_override_css(opts: &TypesetPdfOptions<'_>) -> Option<String> {
    let mut css = String::new();
    if let Some(size) = opts.page_size.map(str::trim).filter(|s| !s.is_empty()) {
        css.push_str(&format!("@page {{ size: {size}; }}\n"));
    }
    if let Some(mode) = opts.writing_mode.map(str::trim).filter(|s| !s.is_empty()) {
        let mode_lower = mode.to_ascii_lowercase();
        let css_mode = match mode_lower.as_str() {
            "vertical" | "vertical-rl" => "vertical-rl",
            "vertical-lr" => "vertical-lr",
            "horizontal" | "horizontal-tb" => "horizontal-tb",
            other => other,
        };
        css.push_str(&format!("html {{ writing-mode: {css_mode}; }}\n"));
    }
    (!css.is_empty()).then_some(css)
}

fn build_pdf_options(opts: &TypesetPdfOptions<'_>) -> PdfOptions {
    PdfOptions {
        title: opts.title.map(str::to_owned),
        lang: opts.lang.map(str::to_owned),
        tagged: opts.tagged,
        standard: opts.standard,
        enable_links: opts.enable_links,
        cmyk_profile: None,
        output_intent_name: None,
    }
}

fn collect_extra_css<'a>(opts: &'a TypesetPdfOptions<'a>, override_css: Option<&'a str>, tail: Option<&'a str>) -> Vec<&'a str> {
    let mut list: Vec<&'a str> = Vec::with_capacity(opts.extra_css.len() + 2);
    if let Some(t) = tail {
        list.push(t);
    }
    list.extend_from_slice(opts.extra_css);
    if let Some(ov) = override_css {
        list.push(ov);
    }
    list
}

fn report_from_tree(tree: &FragmentTree) -> TypesetDiagnosticsReport {
    let error_count = tree
        .diagnostics
        .iter()
        .filter(|d| d.severity == "error")
        .count();
    let warning_count = tree
        .diagnostics
        .iter()
        .filter(|d| d.severity == "warning")
        .count();
    TypesetDiagnosticsReport {
        page_count: tree.pages.len(),
        converged: tree.convergence.converged,
        error_count,
        warning_count,
        diagnostics: tree.diagnostics.clone(),
    }
}

/// Render an HTML5 document (plus optional CSS overrides) directly to deterministic PDF bytes.
pub fn render_html_to_typeset_pdf(
    html: &str,
    fonts: &FontBundle,
    opts: &TypesetPdfOptions<'_>,
) -> Result<TypesetPdfOutput, Error> {
    let override_css = build_override_css(opts);
    let extra_css = collect_extra_css(opts, override_css.as_deref(), None);
    let pdf_opts = build_pdf_options(opts);
    let (tree, pdf_bytes) = sorane_typeset::render_html_to_pdf(html, &extra_css, fonts, &pdf_opts)
        .map_err(|e| Error::new(e.to_string()))?;
    Ok(TypesetPdfOutput {
        pdf_bytes,
        page_count: tree.pages.len(),
        diagnostics: tree.diagnostics,
        converged: tree.convergence.converged,
        outline_count: tree.outlines.len(),
    })
}

/// Paginate an HTML5 document and return layout diagnostics without encoding PDF bytes.
pub fn check_html_typeset_layout(
    html: &str,
    fonts: &FontBundle,
    opts: &TypesetPdfOptions<'_>,
) -> Result<TypesetDiagnosticsReport, Error> {
    let override_css = build_override_css(opts);
    let extra_css = collect_extra_css(opts, override_css.as_deref(), None);
    let doc = sorane_typeset::prepare_document(html, &extra_css);
    let augmented;
    let effective_fonts = if doc.stylesheet.font_faces.is_empty() {
        fonts
    } else {
        augmented = fonts.with_stylesheet_font_faces(&doc.stylesheet);
        &augmented
    };
    let tree = sorane_typeset::layout::paginate_document(&doc, effective_fonts)
        .map_err(|e| Error::new(e.to_string()))?;
    Ok(report_from_tree(&tree))
}

/// Render Markdown directly to PDF via `sorane-mark` 1.0 -> `sorane-typeset` 1.0.
pub fn render_markdown_to_typeset_pdf(
    source: &str,
    fonts: &FontBundle,
    opts: &TypesetPdfOptions<'_>,
) -> Result<TypesetPdfOutput, Error> {
    let rendered = render_markdown_to_html(
        source,
        &MarkdownHtmlOptions {
            title: opts.title,
            base_dir: opts.base_dir,
            allow_safe_html: opts.allow_safe_html,
            ..MarkdownHtmlOptions::default()
        },
    )?;
    render_html_to_typeset_pdf(&rendered.html, fonts, opts)
}

/// Check Markdown pagination and typesetting diagnostics without encoding PDF bytes.
pub fn check_markdown_typeset_layout(
    source: &str,
    fonts: &FontBundle,
    opts: &TypesetPdfOptions<'_>,
) -> Result<TypesetDiagnosticsReport, Error> {
    let rendered = render_markdown_to_html(
        source,
        &MarkdownHtmlOptions {
            title: opts.title,
            base_dir: opts.base_dir,
            allow_safe_html: opts.allow_safe_html,
            ..MarkdownHtmlOptions::default()
        },
    )?;
    check_html_typeset_layout(&rendered.html, fonts, opts)
}

/// Render an e-Gov XML or ZIP package directly to PDF.
///
/// When `prefer_xslt` is `true` and `data` is a ZIP containing an official XSL stylesheet,
/// uses `egov::render_official_package_html` (pure-Rust XSLT 1.0 + sandboxed HTML) with
/// `sorane_xml::DEFAULT_PRINT_CSS`; otherwise falls back to `egov::to_printable_html`.
pub fn render_egov_to_typeset_pdf(
    data: &[u8],
    prefer_xslt: bool,
    fonts: &FontBundle,
    opts: &TypesetPdfOptions<'_>,
) -> Result<TypesetPdfOutput, Error> {
    let mut use_default_print_css = false;
    let html = if prefer_xslt && data.starts_with(b"PK\x03\x04") {
        match crate::egov::render_official_package_html(data) {
            Ok(pkg) => {
                if let Some(form) = pkg.documents.iter().find(|d| d.rendered_via_xslt) {
                    use_default_print_css = true;
                    form.sanitized_html.html.clone()
                } else {
                    crate::egov::to_printable_html(data)?
                }
            }
            Err(_) => crate::egov::to_printable_html(data)?,
        }
    } else {
        crate::egov::to_printable_html(data)?
    };

    let override_css = build_override_css(opts);
    let extra_css = collect_extra_css(
        opts,
        override_css.as_deref(),
        use_default_print_css.then_some(sorane_xml::DEFAULT_PRINT_CSS),
    );
    let pdf_opts = build_pdf_options(opts);
    let (tree, pdf_bytes) = sorane_typeset::render_html_to_pdf(&html, &extra_css, fonts, &pdf_opts)
        .map_err(|e| Error::new(e.to_string()))?;
    Ok(TypesetPdfOutput {
        pdf_bytes,
        page_count: tree.pages.len(),
        diagnostics: tree.diagnostics,
        converged: tree.convergence.converged,
        outline_count: tree.outlines.len(),
    })
}

/// Render a W3C / Vivliostyle WebPub directory (`publication.json`) containing `.html` and/or
/// `.md` chapters directly to PDF.
#[cfg(not(target_family = "wasm"))]
pub fn render_webpub_dir_to_typeset_pdf(
    dir: &Path,
    fonts: &FontBundle,
    opts: &TypesetPdfOptions<'_>,
) -> Result<TypesetPdfOutput, Error> {
    let override_css = build_override_css(opts);
    let extra_css = collect_extra_css(opts, override_css.as_deref(), None);
    let pdf_opts = build_pdf_options(opts);
    let allow_safe_html = opts.allow_safe_html;
    let (tree, pdf_bytes) = sorane_typeset::webpub::render_webpub_directory_with_transform(
        dir,
        &[],
        &extra_css,
        fonts,
        &pdf_opts,
        |_url, chapter_path, raw| {
            let ext = chapter_path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase());
            if matches!(ext.as_deref(), Some("md" | "markdown")) {
                let rendered = render_markdown_to_html(
                    raw,
                    &MarkdownHtmlOptions {
                        base_dir: chapter_path.parent(),
                        allow_safe_html,
                        ..MarkdownHtmlOptions::default()
                    },
                )
                .map_err(|e| sorane_typeset::TypesetError::WebPub(e.to_string()))?;
                Ok(rendered.html)
            } else {
                Ok(raw.to_owned())
            }
        },
    )
    .map_err(|e| Error::new(e.to_string()))?;
    Ok(TypesetPdfOutput {
        pdf_bytes,
        page_count: tree.pages.len(),
        diagnostics: tree.diagnostics,
        converged: tree.convergence.converged,
        outline_count: tree.outlines.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_pdf_standard_handles_all_variants() {
        assert_eq!(parse_pdf_standard("default").unwrap(), PdfStandard::Default);
        assert_eq!(parse_pdf_standard("pdf-a2b").unwrap(), PdfStandard::PdfA2b);
        assert_eq!(parse_pdf_standard("PDF/A-4").unwrap(), PdfStandard::PdfA4);
        assert_eq!(parse_pdf_standard("pdf-x4").unwrap(), PdfStandard::PdfX4);
        assert_eq!(parse_pdf_standard("pdf-ua1").unwrap(), PdfStandard::PdfUa1);
        assert_eq!(
            parse_pdf_standard("pdf-a2b-ua1").unwrap(),
            PdfStandard::PdfA2bUa1
        );
        assert!(parse_pdf_standard("invalid-standard").is_err());
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn renders_markdown_to_pdf_horizontal_vertical_and_diagnostics() {
        let fonts = load_auto_fonts();
        if fonts.is_empty() {
            return;
        }
        let md = "# 組版テスト\n\n日本語と English の混在文書です。\n\n## 第2節\n\n本文テキスト。\n";

        let h_out = render_markdown_to_typeset_pdf(
            md,
            &fonts,
            &TypesetPdfOptions {
                title: Some("Horizontal Test"),
                lang: Some("ja"),
                page_size: Some("A4"),
                writing_mode: Some("horizontal"),
                ..TypesetPdfOptions::default()
            },
        )
        .expect("horizontal markdown pdf");
        assert!(h_out.pdf_bytes.starts_with(b"%PDF-"));
        assert!(h_out.page_count >= 1);
        assert!(h_out.converged);

        let v_out = render_markdown_to_typeset_pdf(
            md,
            &fonts,
            &TypesetPdfOptions {
                title: Some("Vertical Test"),
                lang: Some("ja"),
                page_size: Some("A4"),
                writing_mode: Some("vertical"),
                ..TypesetPdfOptions::default()
            },
        )
        .expect("vertical markdown pdf");
        assert!(v_out.pdf_bytes.starts_with(b"%PDF-"));
        assert!(v_out.page_count >= 1);
        assert!(v_out.converged);

        let diag = check_markdown_typeset_layout(
            md,
            &fonts,
            &TypesetPdfOptions {
                lang: Some("ja"),
                page_size: Some("A4"),
                ..TypesetPdfOptions::default()
            },
        )
        .expect("layout diagnostics");
        assert!(diag.page_count >= 1);
        assert!(diag.converged);
        assert_eq!(diag.error_count, 0, "{:?}", diag.diagnostics);
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn renders_egov_xml_and_xslt_zip_to_pdf() {
        let fonts = load_auto_fonts();
        if fonts.is_empty() {
            return;
        }
        let xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<?xml-stylesheet type=\"text/xsl\" href=\"notice.xsl\"?>\
<公文書><通知書名称>組版通知書テスト</通知書名称><発行機関>デジタル庁</発行機関></公文書>"
            .as_bytes();
        let xsl = r#"<?xml version="1.0" encoding="UTF-8"?>
<xsl:stylesheet version="1.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:output method="html"/>
  <xsl:template match="/">
    <html><body><h1><xsl:value-of select="/公文書/通知書名称"/></h1><p>公式様式</p></body></html>
  </xsl:template>
</xsl:stylesheet>"#
            .as_bytes();
        let mut writer = ibis_ooxml::zip::Writer::new();
        writer
            .add("notice.xml", ibis_ooxml::zip::EntryMeta::new(), xml)
            .unwrap();
        writer
            .add("notice.xsl", ibis_ooxml::zip::EntryMeta::new(), xsl)
            .unwrap();
        let zip = writer.finish().unwrap();

        let xslt_pdf = render_egov_to_typeset_pdf(
            &zip,
            true,
            &fonts,
            &TypesetPdfOptions {
                lang: Some("ja"),
                page_size: Some("A4"),
                ..TypesetPdfOptions::default()
            },
        )
        .expect("egov xslt pdf");
        assert!(xslt_pdf.pdf_bytes.starts_with(b"%PDF-"));
        assert!(xslt_pdf.page_count >= 1);

        let fallback_pdf = render_egov_to_typeset_pdf(
            xml,
            false,
            &fonts,
            &TypesetPdfOptions {
                lang: Some("ja"),
                page_size: Some("A4"),
                ..TypesetPdfOptions::default()
            },
        )
        .expect("egov xml printable html pdf");
        assert!(fallback_pdf.pdf_bytes.starts_with(b"%PDF-"));
        assert!(fallback_pdf.page_count >= 1);
    }
}
