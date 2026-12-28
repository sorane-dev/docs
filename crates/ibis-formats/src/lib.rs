// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Reads PowerPoint (`.pptx`) files into an [`ibis_doc_model::Presentation`],
//! Excel (`.xlsx`) workbooks as one slide per worksheet, and Word (`.docx`)
//! documents as a flowing document to be laid out into pages.
//!
//! Slides, layouts and masters are flattened: placeholders take their
//! position and text format from the layout and master, and the layout's and
//! master's own shapes become each slide's backdrop. Charts are read from
//! the values cached in their parts; tables are kept as placeholders.

/// Whether the names ibisOffice gives what it makes in a document (a shape's
/// name when a document is saved) are English, as the app's UI language is
/// (set by the app; Japanese by default).
static ENGLISH_NAMES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The ISO 15924 script of the East Asian language the UI shows (GitHub #491): `0` Jpan (Japanese, and the UI languages that are not East Asian, as
/// before), `1` Hans, `2` Hant, `3` Hang. Excel picks the theme's East Asian face by the language of Office (a workbook says no language of its text),
/// and Word by it when the document's `w:themeFontLang` names no East Asian language: ibisOffice takes the UI's language for Office's.
static UI_EAST_ASIAN_SCRIPT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Tell the reader the language of the UI (a BCP 47 tag, `zh-CN`): the theme's East Asian face of a workbook, and of a document whose language says
/// none, follows it (GitHub #491).
pub fn set_ui_language(tag: &str) {
    let code = match theme::east_asian_script(tag) {
        Some("Hans") => 1,
        Some("Hant") => 2,
        Some("Hang") => 3,
        _ => 0,
    };
    UI_EAST_ASIAN_SCRIPT.store(code, std::sync::atomic::Ordering::Relaxed);
}

/// The script of the UI's East Asian language (see [`set_ui_language`]).
pub fn ui_east_asian_script() -> &'static str {
    match UI_EAST_ASIAN_SCRIPT.load(std::sync::atomic::Ordering::Relaxed) {
        1 => "Hans",
        2 => "Hant",
        3 => "Hang",
        _ => "Jpan",
    }
}

/// Give the names made in documents in English (`true`) or Japanese, as the
/// UI shows.
pub fn set_english_names(english: bool) {
    ENGLISH_NAMES.store(english, std::sync::atomic::Ordering::Relaxed);
}

/// The patterns (`Sheet{n}`, `Tabelle{n}`) of the names Office gives what is made in a document, in the language the UI shows (the app's tables give them
/// by `set_doc_names`; it is below the tables' crate and cannot ask). Without them (a file read with no screen, a test), the English or Japanese names as before.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocNames {
    pub picture: String,
    pub chart: String,
    pub series: String,
    pub sheet: String,
}

static DOC_NAMES: std::sync::RwLock<Option<DocNames>> = std::sync::RwLock::new(None);

/// Name what is made in a document by `names` (K0129 Q1: the names follow the UI's language, as Excel's `Tabelle1` and `Diagramm 1` do).
pub fn set_doc_names(names: Option<DocNames>) {
    if let Ok(mut guard) = DOC_NAMES.write() {
        *guard = names;
    }
}

fn doc_name(pick: impl Fn(&DocNames) -> &str, n: impl std::fmt::Display, english: &str, japanese: &str) -> String {
    let pattern = DOC_NAMES.read().ok().and_then(|g| g.as_ref().map(|names| pick(names).to_string()));
    match pattern {
        Some(p) if !p.is_empty() => p.replace("{n}", &n.to_string()),
        _ => format!("{}{n}", if english_names() { english } else { japanese }),
    }
}

/// The name Office gives a new picture (`Picture 3`), in the UI's language.
pub(crate) fn picture_name(n: impl std::fmt::Display) -> String {
    doc_name(|d| &d.picture, n, "Picture ", "図 ") // i18n-ok（文書に保存する名前）
}

/// The name Office gives a new chart (`Chart 3`), in the UI's language.
pub(crate) fn chart_name(n: impl std::fmt::Display) -> String {
    doc_name(|d| &d.chart, n, "Chart ", "グラフ ") // i18n-ok（文書に保存する名前）
}

/// The name of a chart's `n`th series (`Series1`, `Reihe1`), in the UI's language.
pub fn series_name(n: impl std::fmt::Display) -> String {
    doc_name(|d| &d.series, n, "Series", "系列") // i18n-ok（文書に保存する名前）
}

/// The name Office gives a new sheet (`Sheet2`, `Tabelle2`), in the UI's language (Excel Japanese's is `Sheet2` too).
pub fn sheet_name(n: impl std::fmt::Display) -> String {
    doc_name(|d| &d.sheet, n, "Sheet", "Sheet") // i18n-ok（文書に保存する名前）
}

pub fn english_names() -> bool {
    ENGLISH_NAMES.load(std::sync::atomic::Ordering::Relaxed)
}

mod animation;
pub mod accessibility;
pub mod oasys;
#[cfg(feature = "mathtype")]
pub mod mathtype;
#[cfg(feature = "mathtype")]
pub mod mathtype_preview;
#[cfg(feature = "typeset")]
pub mod typeset;
pub mod document_types;
pub mod transition_sounds;
pub mod symbol_font;
pub mod animation_catalog;
mod comments;
pub mod art_borders;
pub mod binary_inspect;
pub mod pki;
pub mod delivery_preflight;
pub mod embedded_objects;
mod blank;
pub mod builtin_styles;
mod normal_template;
pub use normal_template::with_word_language;
mod cfb;
mod cell_style;
mod clip_poster;
pub use clip_poster::{clip_poster, screenshot_snapshot};
mod chart;
mod chart_ex;
pub mod csv;
mod data_binding;
#[cfg(all(not(target_family = "wasm"), feature = "dicom-native"))]
pub mod dicom;
#[cfg(not(all(not(target_family = "wasm"), feature = "dicom-native")))]
#[path = "dicom_wasm.rs"]
pub mod dicom;
#[cfg(all(test, not(target_family = "wasm"), feature = "dicom-native"))]
#[path = "dicom_wasm.rs"]
mod dicom_wasm_test;
pub mod markdown_source_map;
pub mod production_image;
pub mod sanitize;
pub mod sanitization_text;
pub mod content_dlp;
pub mod tabular_anonymize;
pub mod sensitivity;
pub mod classification_taxonomy;
pub mod classification_stamp;
mod pdf_banner_render;
pub use pdf_banner_render::{has_cjk_pdf_banner_font, register_pdf_banner_font};
pub mod pdf_redaction;
pub mod foi_workflow;
pub mod distribution;
pub mod key_handoff;
pub mod c2pa_inspect;
pub use sorane_pki::{age_crypto, detached_sig, openpgp_sym};
pub use sorane_vc;
pub mod mail_merge;
pub mod consolidate;
pub mod doc_diff;
pub mod vba_inspect;
pub mod structured_preview;
pub mod eml;
pub mod eml_fetch;
mod jpegls_stream;
pub mod image_limit;
pub(crate) mod sheet_anchor;
pub mod sbom_review;
mod workbook_assembly;
pub mod student_record;
pub mod school_record_delivery;
pub mod base_view;
pub mod vault_index;
pub mod binding_ir;
pub mod building_confirmation;
mod clock;
pub mod form_assist;
pub mod procedure_template;
pub mod verifier_batch;
pub mod form_data;
pub mod form_fill;
pub mod form_template;
pub mod dpc;
pub mod fhir;
pub mod photo;
pub mod pii_preflight;
pub mod static_triage;
pub mod uke;
pub mod words;
pub mod progress;
mod bibliography;
mod docx;
mod docx_box;
mod docx_repeats;
pub use docx::parse_universal_measure_emu;
pub mod docx_convert;
pub mod ai_disclosure;
pub mod design_system;
pub mod design_system_lint;
pub mod html_export;
pub mod extract;
pub mod format_registry;
pub mod legacy_db_xml;
pub mod tensor_inspect;
pub mod markdown;
pub mod epub;
pub mod marp;
pub mod okf;
pub mod agent_skill;
pub mod mermaid;
pub(crate) mod drawing_table_style;
pub mod geometry;
pub mod shape_clipboard;
pub mod math_xml;
pub mod mathml;
pub mod new_file;
mod package;
mod reader;
pub mod save;
pub mod save_format;
mod style;
mod table_style;
pub use table_style::{restyled_cells, styled_cells, styled_with_table};
pub use xlsx_external::{link_display, link_path, new_external_book, read_external_book, refreshed_sheets};
pub use xlsx_pivot::{pivot_chart_commands, pivot_data, pivot_source, pivot_source_location, rebuilt_pivot, refreshed_pivot};
#[doc(hidden)]
pub mod test_files;
pub mod svg_convert;
pub mod theme_effects;
pub mod theme_colors;
pub mod theme_fonts;
mod theme;
mod drawing_props;
#[doc(hidden)]
pub mod odf;
mod xlsb;
mod xlsb_formula;
mod xls;
pub mod xmlss;
mod msdoc;
mod hangul_structure;
pub mod hwp;
pub mod hwpx;
pub mod uot;
pub mod wpd;
pub mod wpg;
pub mod slides_html;
pub mod officeart_xml;
pub mod ppt;
mod ppt_timing;
mod ppt_write;
mod notes_master;
mod xlsx_timeline;
mod xlsx_legacy_controls;
pub mod xls_chart;
mod xls_write;
mod xls_drawing;
mod xls_features;
pub mod master_page;
pub mod handout_master;
pub mod notes_page;
mod xls_formula;
pub mod font_digit;
pub mod locale_paper;
mod xlsx;
pub use xlsx::{APP_DEFAULT_ROW_PT, EXCEL_METRICS, ExcelMetrics};
mod xlsx_external;
mod xlsx_pivot;
mod xlsx_slicer;
mod xml;
pub mod zip;
pub mod archive;
pub mod email;
pub mod cals_xml;
pub mod cad;
pub mod access;
pub mod legacy_db;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub mod mdbx;
pub mod fgd;
pub mod gsi_dem;
pub mod hdf5;
pub mod landxml;
pub mod geopackage;
pub mod point_cloud;
pub mod gis;
pub mod mlit_gis;
pub mod gtfs;
pub mod moj_map;
pub mod sima;
pub mod cloud_gis;
pub mod jma_commons;
pub mod transit_ext;
pub mod just_legacy;
pub mod etax;
pub mod gov_trust_anchors;
pub mod xmldsig;
pub mod xml_signature;
pub mod egov;
pub mod egov_preflight;
pub mod myna_xml;
pub mod jpo_xml;
pub mod citygml;
pub mod ifc;
pub mod idml;
pub mod ms_project;
pub mod infopath;
pub mod publisher;
pub mod vsd;
pub mod onenote;
pub mod iwork;
pub mod model3d;
pub mod pim;
pub mod bpmn;
pub mod diagram;
pub mod jp_pint;
pub mod sdmx;
pub mod open_data;
pub mod scholarly_xml;
pub mod xbrl;
pub mod xbrl_oim;
pub mod iso20022;
pub mod xvcd;
pub mod techdoc;
mod format_util;
pub mod repair;
pub use repair::{RepairLogEntry, RepairLogLevel, RepairMode, RepairReport, RepairedWorkbook, RepairedDocument, repair_workbook, repair_document};
pub mod chart_template;
pub use chart_template::{apply_chart_template, chart_to_crtx, chart_to_xml, read_crtx};
pub use ibis_ooxml;

/// What was left out of an old Excel file (`.xls`) a workbook was written as.
pub use xls_write::Report as XlsReport;

/// The workbook as an old Excel file (`.xls`).
pub fn write_xls(presentation: &Presentation) -> Result<Vec<u8>, Error> {
    xls_write::write(presentation)
}

/// What a workbook has that `write_xls_report` cannot keep, as keys (`xlsx.xls-unkept.<key>`).
pub fn xls_unkept(presentation: &Presentation) -> Vec<&'static str> {
    xls_write::unkept(presentation)
}

/// The workbook as an old Excel file, and what had to be left out of it.
pub fn write_xls_report(presentation: &Presentation) -> Result<(Vec<u8>, XlsReport), Error> {
    xls_write::write_report(presentation)
}

/// Password-protected files: whether `data` is one, its package opened with a password, a package protected.
pub use ibis_ooxml::encryption::{encrypt, DecryptError};
pub use ibis_ooxml::password_policy;

/// Whether `data` is protected with a password: a package kept encrypted, or an old workbook (`.xls`), presentation (`.ppt`) or document (`.doc`) with RC4.
pub fn is_encrypted(data: &[u8]) -> bool {
    ibis_ooxml::encryption::is_encrypted(data) || xls::is_encrypted(data) || ppt::is_encrypted(data) || msdoc::is_encrypted(data)
}

/// Whether `data` is an encrypted Word 97-2003 document (`decrypt` gives the `.docx` bytes of it).
pub fn is_encrypted_word_97(data: &[u8]) -> bool {
    msdoc::is_encrypted(data)
}

/// `data` opened with `password`: the package, or (for an old workbook) the `.xlsx` made from it.
pub fn decrypt(data: &[u8], password: &str) -> Result<Vec<u8>, DecryptError> {
    if xls::is_encrypted(data) {
        xls::decrypt(data, password)
    } else if ppt::is_encrypted(data) {
        ppt::decrypt(data, password)
    } else if msdoc::is_encrypted(data) {
        msdoc::decrypt(data, password)
    } else {
        ibis_ooxml::encryption::decrypt(data, password)
    }
}

use ibis_doc_model::Presentation;

pub use geometry::{preset as preset_geometry, preset_names};
pub use geometry::text_warp as text_warp_geometry;
pub use new_file::new_presentation;
#[cfg(not(target_family = "wasm"))]
pub use save::open_package_file;
pub use save::{can_open_staged, open_staged};
pub use save::staged::{BookPiece, BookRest, is_unread};
pub use save::{UNSUPPORTED_FORMAT_ERROR, open_named_document};
pub use save::{CsvProgressiveChunk, ForeignChart, ForeignSlide, ImportWarning, NewChartKind, Opened, SaveOptions, Source, open, open_blank_for_import, open_progressive, open_progressive_table_with, open_progressive_table_with_encoding, open_progressive_with, open_progressive_with_csv_encoding, open_progressive_with_options, table_change};

/// Mark an imported pageless document (`.md`, `.eml`, `.html`, `.txt`) to open in Web Layout by default
/// while keeping `view_mode_explicit = false` so saving to `.docx` writes Word's default `Print` view (K0261 R9 / R13 / D2).
pub fn apply_pageless_default_view(opened: &mut Opened) {
    if let Some(flow) = opened.presentation.flow.as_mut() {
        let doc = std::sync::Arc::make_mut(flow);
        doc.view_mode = ibis_doc_model::DocumentViewMode::Web;
        doc.view_mode_explicit = false;
        let updated = flow.clone();
        if let Some(slide) = opened.presentation.slides.first_mut()
            && let Some(shape) = slide.shapes.first_mut()
            && let ibis_doc_model::ShapeKind::Page { document, .. } = &mut shape.kind
        {
            *document = updated;
        }
    }
}
pub use reader::script_pieces;
pub use save::pptx_chart_data::{ChartData, SeriesRefs, bubble_refs_for_range, chart_from_data, sheet_chart_from_data, format_ref, grown_refs, parse_ref, quote_sheet, refs_for_new_chart, refs_for_range, preferred_series_columns, leading_line_is_time_axis, refs_range, scatter_refs_for_range, sheet_of, stock_refs_for_range};
pub use svg_convert::convert_svg_to_shapes;

/// Why a file could not be read. The message is for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    message: String,
    /// The writer does not write this change of the model (nothing went wrong in the writing): [`Error::is_refusal`].
    refusal: bool,
}

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into(), refusal: false }
    }

    /// The error of a change the writer does not write.
    pub fn refusal(message: impl Into<String>) -> Self {
        Self { message: message.into(), refusal: true }
    }

    /// Whether a change of the model is refused, not a failure of the reading or the writing (K0321: the windows say so in their own language).
    pub fn is_refusal(&self) -> bool {
        self.refusal
    }

    pub fn xml(part: &str, err: roxmltree::Error) -> Self {
        Self::new(format!("{part} を読めません: {err}"))
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Whether `data` is an old binary Office file (.ppt, .xls, .doc): the window opens it in Compatibility Mode.
pub fn is_legacy_binary(data: &[u8]) -> bool {
    ppt::is_ppt(data) || xls::is_xls(data) || docx_convert::is_doc(data)
}

/// Why an OpenDocument file (`.odt`, `.ods`, `.odp`) is not read here: `ibis-odf` reads it (it sits above this crate).
pub(crate) const ODF_MESSAGE: &str = "OpenDocument ファイルは ibis_odf（read・open）で読みます";

/// Why an Ichitaro file (`.jtd`, `.jtt`, `.jttc`) is not read here: `ibis-jtd` reads it (it sits above this crate).
pub(crate) const JTD_MESSAGE: &str = "一太郎ファイルは ibis_jtd（read・read_preview）で読みます";

/// Whether `data` is an OpenDocument package (a zip whose `mimetype` is `application/vnd.oasis.opendocument.*`).
pub(crate) fn is_opendocument(data: &[u8]) -> bool {
    if !data.starts_with(b"PK") {
        return false;
    }
    let Ok(archive) = zip::Archive::new(data) else { return false };
    archive.read_bounded("mimetype", crate::odf::MIMETYPE_LIMIT).ok().flatten().is_some_and(|m| m.starts_with(b"application/vnd.oasis.opendocument."))
}

/// Whether `data` is an Ichitaro compound file (`.jtd`, `.jtt`, `.jttc`).
pub(crate) fn is_jtd(data: &[u8]) -> bool {
    const MAX_FILE: usize = 64 * 1024 * 1024;
    const MAX_STREAM: usize = 32 * 1024 * 1024;
    if data.len() > MAX_FILE || !cfb::is_cfb(data) {
        return false;
    }
    let Ok(container) = ibis_ooxml::cfb::Reader::new(std::borrow::Cow::Borrowed(data)) else {
        return false;
    };
    container
        .stream_path_bounded("DocumentText", MAX_STREAM)
        .is_ok_and(|s| s.starts_with(b"SsmgV.01"))
        || container
            .stream_path_bounded("JSCompDocument", MAX_STREAM)
            .is_ok_and(|s| s.starts_with(b"\x26\0JustCompressedDocument"))
}

/// Read a `.pptx` presentation, a `.xlsx` workbook (see [`read_xlsx`]) or a
/// `.docx` document (see [`read_docx`]): which one is told by the package's
/// main part.
pub fn read(data: &[u8]) -> Result<Presentation, Error> {
    if let Some(format) = hwp::Format::detect(None, data) { return Ok(format.open(data)?.presentation); }
    if epub::is_epub(data) { return Ok(epub::open(data)?.presentation); }
    if uot::is_uot(data) { return Ok(uot::open(data)?.presentation); }
    if wpd::is_wordperfect(data) { return Ok(wpd::open(data)?.presentation); }
    if is_jtd(data) { return Err(Error::new(JTD_MESSAGE)); }
    if is_opendocument(data) { return Err(Error::new(ODF_MESSAGE)); }
    if xls::is_bare_biff(data) { return Err(xls::bare_biff_error()); }
    if markdown::is_markdown(data) { return markdown::open_markdown_file(data.to_vec(), None).map(|o| o.presentation); }
    // An old workbook (.xls) is read as the .xlsx made from it.
    let converted;
    let data = if ppt::is_ppt(data) {
        converted = ppt_write::to_pptx(data)?;
        converted.as_slice()
    } else if xls::is_xls(data) {
        converted = xls::to_xlsx(data)?;
        converted.as_slice()
    } else if xlsb::is_xlsb(data) {
        converted = xlsb::to_xlsx(data)?;
        converted.as_slice()
    } else if docx_convert::is_doc(data) {
        converted = docx_convert::import_doc_to_docx_bytes(data)?;
        converted.as_slice()
    } else {
        data
    };
    if reader::is_workbook(data)? {
        reader::read_xlsx(data)
    } else if docx::is_document(&package::Package::new(data)?)? {
        docx::read(data)
    } else {
        reader::read(data)
    }
}

/// The extensions of the text tables: workbooks (`Kind::from_extension`).
pub const TEXT_TABLE_EXTENSIONS: &[&str] = ibis_doc_model::document_types::TEXT_TABLE_EXTENSIONS;

/// The kinds of document, as their files are named.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Presentation,
    Workbook,
    Document,
    Pdf,
    /// A drawing (`.vsdx` that ibisOffice wrote and edits, #292).
    Diagram,
}

impl From<ibis_doc_model::document_types::DocKind> for Kind {
    fn from(k: ibis_doc_model::document_types::DocKind) -> Self {
        match k {
            ibis_doc_model::document_types::DocKind::Presentation => Kind::Presentation,
            ibis_doc_model::document_types::DocKind::Workbook => Kind::Workbook,
            ibis_doc_model::document_types::DocKind::Document => Kind::Document,
            ibis_doc_model::document_types::DocKind::Pdf => Kind::Pdf,
            ibis_doc_model::document_types::DocKind::Diagram => Kind::Diagram,
        }
    }
}

impl From<Kind> for ibis_doc_model::document_types::DocKind {
    fn from(k: Kind) -> Self {
        match k {
            Kind::Presentation => ibis_doc_model::document_types::DocKind::Presentation,
            Kind::Workbook => ibis_doc_model::document_types::DocKind::Workbook,
            Kind::Document => ibis_doc_model::document_types::DocKind::Document,
            Kind::Pdf => ibis_doc_model::document_types::DocKind::Pdf,
            Kind::Diagram => ibis_doc_model::document_types::DocKind::Diagram,
        }
    }
}

impl Kind {
    /// The kind a file's extension names (delegates to the single table in `document_types`, K0189).
    pub fn from_extension(extension: &str) -> Option<Self> {
        ibis_doc_model::document_types::kind_from_extension(extension).map(Into::into)
    }

    /// The canonical extension of `self` (`"docx"`, `"xlsx"`, `"pptx"`, `"pdf"`, `"vsdx"`).
    pub const fn own_extension(self) -> &'static str {
        match self {
            Kind::Document => ibis_doc_model::document_types::EXT_DOCX,
            Kind::Workbook => ibis_doc_model::document_types::EXT_XLSX,
            Kind::Presentation => ibis_doc_model::document_types::EXT_PPTX,
            Kind::Pdf => ibis_doc_model::document_types::EXT_PDF,
            Kind::Diagram => ibis_doc_model::document_types::EXT_VSDX,
        }
    }

    /// Parse a canonical kind name (`"docx"`, `"xlsx"`, `"pptx"`, `"pdf"`, `"vsdx"`).
    pub fn from_own_extension(ext: &str) -> Option<Self> {
        ibis_doc_model::document_types::DocKind::from_own_extension(ext).map(Into::into)
    }

    /// The kind a file opens as, by its extension and the start of its bytes (`head`, `marp::HEAD_BYTES` are enough): a Markdown file whose front matter
    /// says it is a Marp deck is a presentation (GitHub #404), any other Markdown a document. Every way of opening a file asks this (or [`Kind::of_path`]):
    /// the window shown while it loads, the icon of the recent files, the Web, the MCP server.
    pub fn of_file(extension: &str, head: &[u8]) -> Option<Self> {
        let kind = Self::from_extension(extension)?;
        if kind == Kind::Document && ibis_doc_model::document_types::is_markdown(extension) && marp::is_marp(head) {
            return Some(Kind::Presentation);
        }
        Some(kind)
    }

    /// [`Kind::of_file`] of the file at `path` (its first bytes read; a file that cannot be read is told by its extension).
    #[cfg(not(target_family = "wasm"))]
    pub fn of_path(path: &std::path::Path) -> Option<Self> {
        use std::io::Read;
        let extension = path.extension()?.to_str()?;
        let mut head = Vec::new();
        if ibis_doc_model::document_types::is_markdown(extension)
            && let Ok(file) = std::fs::File::open(path)
        {
            let _ = file.take(marp::HEAD_BYTES as u64).read_to_end(&mut head);
        }
        Self::of_file(extension, &head)
    }

    /// Whether `extension` names a text table (`csv`, `tsv`, `tab`, any case): read as a table whatever its text looks like (#368).
    pub fn is_text_table_extension(extension: &str) -> bool {
        ibis_doc_model::document_types::is_text_table(extension)
    }

    /// The extensions of the files that can be opened (what `from_extension` knows), for the file dialog.
    pub const OPENABLE_EXTENSIONS: &[&str] = ibis_doc_model::document_types::OPENABLE_EXTENSIONS;

    /// The kind of document contained in `presentation`.
    pub fn of(presentation: &Presentation) -> Self {
        if presentation.diagram.is_some() {
            Kind::Diagram
        } else if presentation.pdf_bytes.is_some() {
            Kind::Pdf
        } else if presentation.workbook.is_some() {
            Kind::Workbook
        } else if presentation.flow.is_some() {
            Kind::Document
        } else {
            Kind::Presentation
        }
    }

    /// Whether the app draws the first page of a file of this kind as a picture (`ibisOffice.exe --export png --range 1`): what Explorer's thumbnail and preview handler asks for
    /// (K0185).
    pub fn draws_first_page(self) -> bool {
        ibis_doc_model::document_types::DocKind::from(self).draws_first_page()
    }

    /// Whether `extension` names a file with macros (`docm`, `xlsm`, `pptm`, `ppsm`, `potm`).
    pub fn has_macros(extension: &str) -> bool {
        ibis_doc_model::document_types::has_macros(extension)
    }
}

/// Whether `extension` names a PowerPoint slide show (`ppsx` or `ppsm`).
pub fn is_slideshow(extension: &str) -> bool {
    ibis_doc_model::document_types::is_slideshow(extension)
}

/// Whether `extension` names a document, workbook or presentation template (`potx`, `potm`, `xltx`, `xltm`, `dotx`, `dotm`, `crtx`, and older/ODF templates `dot`, `pot`, `ott`, `otp`, `ots`; K0173 D1).
pub fn is_template(extension: &str) -> bool {
    ibis_doc_model::document_types::is_template(extension)
}

/// Whether `extension` names an Office chart template (`crtx`).
pub fn is_chart_template(extension: &str) -> bool {
    ibis_doc_model::document_types::is_chart_template(extension)
}

pub use blank::{
    LocaleDefaults, MarkdownFonts, TargetOs, blank_file, blank_file_for, blank_file_for_locale,
    blank_markdown_file, blank_markdown_file_for_locale, blank_markdown_file_for_locale_and_os,
    markdown_default_fonts,
};
pub use ppt::dump as ppt_dump;
pub use ppt_write::to_pptx as ppt_to_pptx;
pub use xlsb::to_xlsx as xlsb_to_xlsx;
pub use xls::to_xlsx as xls_to_xlsx;
pub use cell_style::{
    PresetCellStyle, preset_cell_styles, preset_cell_styles_of, preset_cell_styles_with_theme, tinted,
    document_theme_colors, workbook_theme_colors, workbook_theme_colors_from_slice,
};

/// An empty document of `kind`, as a new one looks: one blank slide, an
/// empty worksheet with its grid, or one blank A4 page.
pub fn blank(kind: Kind) -> Presentation {
    use ibis_doc_model::{EmuRect, EmuSize, FlowDocument, PageSetup, Shape, ShapeKind, Sheet, Slide};
    let frame_shape = |presentation: &mut Presentation, frame: EmuRect, kind: ShapeKind| Shape {
        id: presentation.new_shape_id(),
        frame,
        rotation: 0,
        flip_h: false,
        flip_v: false,
        kind,
        floating: None,
    };
    match kind {
        Kind::Presentation => {
            let mut presentation = Presentation::new();
            let (colours, fonts) = new_file::theme_365_model();
            presentation.theme_colors = colours;
            presentation.theme_fonts = Some(fonts);
            presentation
        }
        Kind::Workbook => {
            // Excel's defaults: 8.43 characters (64 px) wide, 15 pt high.
            let (width, height) = (64 * ibis_doc_model::EMU_PER_POINT, 15 * ibis_doc_model::EMU_PER_POINT);
            let (columns, rows) = (reader::MIN_GRID_COLUMNS as usize, reader::MIN_GRID_ROWS as usize);
            // limit-ok: sized by what is already in memory (a length of something read, not a number the file declares)
            let sheet = Sheet { columns: vec![width; columns], rows: vec![height; rows], grid_lines: true, headings: true, show_ruler: true, ..Sheet::default() };
            let mut presentation = Presentation::empty(EmuSize::new(1, 1));
            let mut slide = Slide::new(presentation.new_slide_id());
            slide.name = Some(sheet_name(1));
            slide.size = Some(EmuSize::new(1, 1));
            let frame = EmuRect::new(0, 0, width * columns as i64, height * rows as i64);
            let slide_id = slide.id;
            slide.shapes.push(frame_shape(&mut presentation, frame, ShapeKind::Sheet(std::sync::Arc::new(sheet))));
            presentation.slides.push(slide);
            let (colours, fonts) = new_file::theme_365_model();
            let workbook = ibis_doc_model::Workbook {
                theme_colors: colours,
                theme_fonts: Some(fonts),
                sheets: vec![ibis_doc_model::WorkbookSheet {
                    name: sheet_name(1),
                    state: ibis_doc_model::SheetState::Visible,
                    slide: Some(slide_id),
                    hidden: None,
                    other: false, hidden_shapes: Vec::new(),
                }],
                ..Default::default()
            };
            presentation.workbook = Some(std::sync::Arc::new(workbook));
            presentation
        }
        Kind::Document => {
            let page = PageSetup::default();
            let document = std::sync::Arc::new(FlowDocument { page, ..FlowDocument::default() });
            let mut presentation = Presentation::empty(page.size);
            let mut slide = Slide::new(presentation.new_slide_id());
            let frame = EmuRect::new(0, 0, page.size.width, page.size.height);
            slide.shapes.push(frame_shape(&mut presentation, frame, ShapeKind::Page { document: document.clone(), index: 0 }));
            presentation.slides.push(slide);
            presentation.flow = Some(document);
            let (colours, fonts) = new_file::theme_365_model();
            presentation.theme_colors = colours;
            presentation.theme_fonts = Some(fonts);
            presentation
        }
        Kind::Pdf => {
            let mut presentation = Presentation::empty(EmuSize::new(595 * ibis_doc_model::EMU_PER_POINT, 842 * ibis_doc_model::EMU_PER_POINT));
            let slide = Slide::new(presentation.new_slide_id());
            presentation.slides.push(slide);
            presentation.pdf_bytes = Some(std::sync::Arc::from([]));
            presentation
        }
        Kind::Diagram => {
            // One blank slide stands for the page (the window's lists of pages); the diagram is the page's content: an empty A4 landscape.
            let diagram = ibis_doc_model::diagram::Diagram::new();
            let size = EmuSize::new((diagram.page.0 * ibis_doc_model::EMU_PER_POINT as f64).round() as i64, (diagram.page.1 * ibis_doc_model::EMU_PER_POINT as f64).round() as i64);
            let mut presentation = Presentation::empty(size);
            let slide = Slide::new(presentation.new_slide_id());
            presentation.slides.push(slide);
            presentation.diagram = Some(std::sync::Arc::new(diagram));
            presentation
        }
    }
}

/// Read a `.docx` document. Its content is in [`Presentation::flow`], for
/// the viewer to lay out into pages; the presentation holds one slide for
/// the first page.
pub fn read_docx(data: &[u8]) -> Result<Presentation, Error> {
    docx::read(data)
}

fn sanitize_xlsx_cell_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut utf16_len = 0usize;
    for ch in raw.chars() {
        let code = ch as u32;
        if code <= 0x08 || code == 0x0B || code == 0x0C || (0x0E..=0x1F).contains(&code) {
            continue;
        }
        let unit_len = ch.len_utf16();
        if utf16_len + unit_len > 32_767 {
            break;
        }
        out.push(ch);
        utf16_len += unit_len;
    }
    out
}

/// Serialize the worksheet contents of a freshly imported model as XLSX bytes.
/// Assembles against the blank package's slide IDs rather than presenting foreign
/// slide IDs as edits to an existing workbook.
pub fn save_imported_workbook_xlsx(imported: &Presentation) -> Result<Vec<u8>, Error> {
    let workbook = imported.workbook.as_ref()
        .ok_or_else(|| Error::new("Missing imported workbook"))?;
    let sheets = workbook.sheets.iter().map(|tab| {
        tab.slide
            .and_then(|id| imported.slides.iter().find(|slide| slide.id == id))
            .and_then(ibis_doc_model::sheet_calc::sheet_of_slide)
            .ok_or_else(|| Error::new("Missing imported worksheet"))
    }).collect::<Result<Vec<_>, _>>()?;
    // Record empty new tabs in the structural log. Apply imported content
    // afterwards, so every tab has the same real XLSX baseline for both
    // supported settings (e.g. frozen panes) and unsupported defaults.
    let mut assembled = workbook_assembly::assemble(|template| {
        Ok(workbook.sheets.iter().map(|tab| (tab.name.clone(), template.clone())).collect())
    })?;
    for (slide, source) in assembled.presentation.slides.iter_mut().zip(sheets) {
        let target = slide.shapes.iter_mut().find_map(|shape| match &mut shape.kind {
            ibis_doc_model::ShapeKind::Sheet(sheet) => Some(std::sync::Arc::make_mut(sheet)),
            _ => None,
        }).ok_or_else(|| Error::new("Missing XLSX worksheet"))?;
        let mut cells = source.cells.clone();
        for cell in &mut cells {
            cell.text = sanitize_xlsx_cell_text(&cell.text);
            if let ibis_doc_model::CellValue::Text(t) = &mut cell.value {
                *t = sanitize_xlsx_cell_text(t);
            }
        }
        target.cells = cells;
        target.styles = source.styles.clone();
        // Keep XLSX defaults and write widths explicitly rather than
        // treating an imported default as an unsavable settings edit.
        for (column, width) in target.columns.iter_mut().zip(&source.columns) {
            *column = *width;
        }
        target.rows.clone_from(&source.rows);
        target.frozen = source.frozen;
    }
    assembled.source.save(&assembled.presentation, SaveOptions::default())
}

/// Materialize the worksheet contents of a freshly imported model as an
/// editable XLSX document. Assemble against the blank package's slide IDs,
/// rather than presenting foreign slide IDs as edits to an existing workbook.
pub fn open_imported_workbook(imported: &Presentation) -> Result<Opened, Error> {
    let xlsx = save_imported_workbook_xlsx(imported)?;
    open(xlsx)
}

/// Assemble an editable multi-sheet XLSX workbook from a JSON table snapshot
/// extracted by `www/sqlite-worker.ts` (`.sqlite` / `.sqlite3` / `.db` / `.mdbx`).
pub fn open_sqlite_workbook_json(json: &str) -> Result<Opened, String> {
    #[derive(serde::Deserialize)]
    struct WireSheet {
        name: String,
        columns: Vec<String>,
        rows: Vec<Vec<serde_json::Value>>,
    }
    #[derive(serde::Deserialize)]
    struct WireWorkbook {
        sheets: Vec<WireSheet>,
    }

    fn sanitize_sheet_tab(raw: &str, used: &mut Vec<String>) -> String {
        let mut clean: String = raw
            .chars()
            .map(|c| match c {
                ':' | '\\' | '/' | '?' | '*' | '[' | ']' => '_',
                c if c.is_control() => ' ',
                c => c,
            })
            .collect();
        clean = clean.trim().trim_matches('\'').to_string();
        if clean.is_empty() {
            clean = "Sheet".to_string();
        }
        let base: String = clean.chars().take(31).collect();
        if !used.iter().any(|u| u.eq_ignore_ascii_case(&base)) {
            used.push(base.clone());
            return base;
        }
        for idx in 2..=999 {
            let suffix = format!("_{idx}");
            let prefix: String = clean.chars().take(31usize.saturating_sub(suffix.len())).collect();
            let candidate = format!("{prefix}{suffix}");
            if !used.iter().any(|u| u.eq_ignore_ascii_case(&candidate)) {
                used.push(candidate.clone());
                return candidate;
            }
        }
        base
    }

    let wire: WireWorkbook =
        serde_json::from_str(json).map_err(|e| format!("SQLite workbook parse error: {e}"))?;
    if wire.sheets.is_empty() {
        return Err("SQLite database contains no tables".into());
    }
    let assembled = workbook_assembly::assemble(|template| {
        let mut used_names = Vec::new();
        let mut prepared = Vec::with_capacity(wire.sheets.len());
        for s in wire.sheets {
            let tab_name = sanitize_sheet_tab(&s.name, &mut used_names);
            let mut records = Vec::with_capacity(1 + s.rows.len());
            records.push(
                s.columns
                    .into_iter()
                    .map(ibis_doc_model::CellValue::Text)
                    .collect(),
            );
            for row in s.rows {
                records.push(
                    row.into_iter()
                        .map(|v| match v {
                            serde_json::Value::Null => ibis_doc_model::CellValue::Empty,
                            serde_json::Value::Number(n) => n
                                .as_f64()
                                .map_or(ibis_doc_model::CellValue::Empty, ibis_doc_model::CellValue::Number),
                            serde_json::Value::String(text) => ibis_doc_model::CellValue::Text(text),
                            serde_json::Value::Bool(b) => ibis_doc_model::CellValue::Bool(b),
                            other => ibis_doc_model::CellValue::Text(other.to_string()),
                        })
                        .collect(),
                );
            }
            let sheet = workbook_assembly::table_sheet(template, records)?;
            prepared.push((tab_name, sheet));
        }
        Ok(prepared)
    })
    .map_err(|e| e.to_string())?;
    let xlsx = assembled
        .source
        .save(&assembled.presentation, SaveOptions::default())
        .map_err(|e| e.to_string())?;
    open(xlsx).map_err(|e| e.to_string())
}

/// Read a `.xlsx` workbook: one slide per visible worksheet.
pub fn read_xlsx(data: &[u8]) -> Result<Presentation, Error> {
    reader::read_xlsx(data)
}

#[cfg(not(target_family = "wasm"))]
pub mod pdfa_validation;

#[cfg(test)]
mod jtd_guard_tests {
    use super::*;

    #[test]
    fn jtd_is_not_treated_as_xls_and_points_to_ibis_jtd() {
        let jtd = ibis_ooxml::cfb::write(&[ibis_ooxml::cfb::Item::stream(
            "DocumentText",
            b"SsmgV.01".to_vec(),
        )]);
        assert!(is_jtd(&jtd));
        assert!(!xls::is_xls(&jtd));
        assert!(!is_legacy_binary(&jtd));
        assert_eq!(read(&jtd).err(), Some(Error::new(JTD_MESSAGE)));
        assert_eq!(open(jtd).err(), Some(Error::new(JTD_MESSAGE)));

        let jttc = ibis_ooxml::cfb::write(&[ibis_ooxml::cfb::Item::stream(
            "JSCompDocument",
            b"\x26\0JustCompressedDocument".to_vec(),
        )]);
        assert!(is_jtd(&jttc));
        assert!(!xls::is_xls(&jttc));
        assert!(!is_legacy_binary(&jttc));
        assert_eq!(read(&jttc).err(), Some(Error::new(JTD_MESSAGE)));
    }

    #[test]
    fn openable_extensions_match_from_extension_and_have_no_duplicates() {
        let mut seen = std::collections::HashSet::new();
        for &ext in Kind::OPENABLE_EXTENSIONS {
            assert!(seen.insert(ext), "duplicate extension in OPENABLE_EXTENSIONS: {ext}");
            assert!(
                Kind::from_extension(ext).is_some(),
                "OPENABLE_EXTENSIONS contains {ext}, which Kind::from_extension does not recognize"
            );
        }
        for ext in [
            "oas", "oa2", "lawtext", "dcm", "dicom", "odt", "ott", "citygml", "etax", "mspdi",
            "dat", "heic", "heif", "json", "xml", "sd-jwt", "mdoc", "yaml", "yml", "toml",
            "jsonl", "ndjson", "ipynb", "parquet", "arrow",
        ] {
            assert!(Kind::from_extension(ext).is_some(), "missing from_extension for {ext}");
            assert!(Kind::OPENABLE_EXTENSIONS.contains(&ext), "missing OPENABLE_EXTENSIONS for {ext}");
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub use sorane_pki::openpgp_certificate;

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub use sorane_pki::openpgp_envelope;

#[cfg(all(test, any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod save_imported_workbook_tests {
    use super::*;
    use ibis_doc_model::query::{db_to_workbook, sqlite_execute};

    #[test]
    fn save_imported_workbook_xlsx_exports_multi_sheet_sqlite_workbook() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("ibis_save_imp_wb_{nanos}.sqlite"));
        let _ = std::fs::remove_file(&db_path);
        sqlite_execute(
            &db_path,
            &[
                ("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT)", &[]),
                ("CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT)", &[]),
                ("INSERT INTO users (id, name) VALUES (1, 'Alice')", &[]),
                ("INSERT INTO notes (id, body) VALUES (1, 'hello\u{0007}world')", &[]),
            ],
            true,
        )
        .unwrap();

        let (pres, _) = db_to_workbook(&db_path, 100).unwrap();
        let xlsx_bytes = save_imported_workbook_xlsx(&pres).unwrap();
        let reopened = read_xlsx(&xlsx_bytes).unwrap();
        let wb = reopened.workbook.as_ref().unwrap();
        let names: Vec<&str> = wb.sheets.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["_Schema", "notes", "users"]);

        let notes_slide_id = wb.sheets.iter().find(|s| s.name == "notes").unwrap().slide.unwrap();
        let notes_slide = reopened.slides.iter().find(|s| s.id == notes_slide_id).unwrap();
        let notes_sheet = ibis_doc_model::sheet_calc::sheet_of_slide(notes_slide).unwrap();
        let body = notes_sheet
            .cells
            .iter()
            .find(|c| c.row == 1 && c.column == 1)
            .unwrap();
        assert_eq!(body.text, "helloworld");

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn sanitize_xlsx_cell_text_strips_controls_and_caps_utf16_without_splitting_surrogates() {
        assert_eq!(sanitize_xlsx_cell_text("a\u{0000}b\u{000B}c\td\ne"), "abc\td\ne");
        let long = "😀".repeat(20_000);
        let sanitized = sanitize_xlsx_cell_text(&long);
        assert!(sanitized.encode_utf16().count() <= 32_767);
        assert_eq!(sanitized.encode_utf16().count() % 2, 0);
    }
}
