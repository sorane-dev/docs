// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Reading a file for editing (on a thread of its own), with its password if it has one.

#[cfg(not(target_family = "wasm"))]
use crate::timing;

/// The source identity of the CycloneDX file used to generate a workbook.
#[derive(Clone)]
pub(crate) struct BomSource {
    #[cfg(not(target_family = "wasm"))]
    pub path: std::path::PathBuf,
    #[cfg(target_family = "wasm")]
    pub name: String,
    #[cfg(target_family = "wasm")]
    pub bytes: std::sync::Arc<Vec<u8>>,
    pub digest: [u8; 32],
    pub has_crypto_assets: bool,
}

/// A file read for editing: its model, and what saving it needs.
#[cfg(not(target_family = "wasm"))]
pub struct Loaded {
    pub presentation: ibis_doc_model::Presentation,
    pub source: std::sync::Arc<ibis_formats::Source>,
    /// The password a protected file was opened with: saving protects it again.
    pub password: Option<String>,
    pub standard_encryption: bool,
    pub(crate) import_warning: Option<ibis_formats::ImportWarning>,
    pub(crate) editable_import: Option<EditableImport>,
    /// A document of another word processor (一太郎, OASYS): its format and its bytes. The window shows it read only.
    pub foreign_original: Option<(crate::foreign::ForeignFormat, Vec<u8>)>,
    pub jtd_gallery: bool,
    /// Precomputed omitted-content summary from the 8 MiB `file-read` thread so opening a JTD
    /// never re-parses the container on Android's 1 MiB main thread.
    pub jtd_omissions: Option<ibis_jtd::OmittedContent>,
    pub structured_preview: bool,
    /// An XML file read as a list of its fields. Saving asks where to write the result.
    pub(crate) xml_document_preview: bool,
    #[cfg(not(target_family = "wasm"))]
    pub(crate) card_evidence: Option<crate::card_evidence::CardEvidencePreview>,
    pub(crate) structured_bytes: Option<std::sync::Arc<Vec<u8>>>,
    /// Raw bytes of a signed official XML / e-Gov ZIP / e-Tax document for the DigitalSignature InfoBar & offline verifier.
    pub(crate) xml_signature_bytes: Option<std::sync::Arc<Vec<u8>>>,
    pub(crate) bom_source: Option<BomSource>,
    pub(crate) image_provenance: Option<crate::image_provenance::Report>,
    pub(crate) exr_exposure: Option<ibis_formats::production_image::ExrExposure>,
    pub(crate) csv_stream: Option<std::sync::mpsc::Receiver<ibis_formats::CsvProgressiveChunk>>,
    pub(crate) sensitivity_label: Option<ibis_formats::sensitivity::SensitivityLabel>,
    pub(crate) opened_from_encrypted_envelope: bool,
    /// An XML file read as a list of its fields (#293): the window shows it as a new document, and saving asks where (the XML is left as it is).
    pub xml_view: bool,
    /// The rest of a workbook read a sheet at a time (`read_file_staged`, GitHub issue #418): the window reads it (`BaseEditor::set_book_rest`).
    pub rest: Option<ibis_formats::BookRest>,
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub(crate) const LINKAGE_CSV_NEEDS_TREE: &str = "\u{1}linkage-csv-needs-tree";

#[cfg(not(target_family = "wasm"))]
fn read_only_preview(opened: ibis_formats::Opened, structured_bytes: Option<std::sync::Arc<Vec<u8>>>) -> Loaded {
    crate::render::preload::Preload::start_for_next(&opened.presentation);
    let xml_signature_bytes = structured_bytes
        .as_ref()
        .filter(|bytes| ibis_formats::xml_signature::has_xml_or_egov_signatures(bytes))
        .cloned();
    Loaded {
        presentation: opened.presentation, source: std::sync::Arc::new(opened.source),
        password: None, standard_encryption: false, editable_import: None, import_warning: None, csv_stream: None,
        foreign_original: None, jtd_gallery: false, jtd_omissions: None, structured_preview: true, xml_document_preview: false, structured_bytes, xml_signature_bytes, bom_source: None, card_evidence: None,
        exr_exposure: None, image_provenance: None, sensitivity_label: None, opened_from_encrypted_envelope: false, xml_view: false, rest: None,
    }
}

/// Identify municipal standard linkage files before the ordinary CSV importer infers cell types.
/// Shared between Desktop and Web builds so both choose the same tabular/tree path.
pub(crate) fn linkage_csv(data: &[u8]) -> Option<(&str, bool)> {
    let text = std::str::from_utf8(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data)).ok()?;
    let mut records = ibis_formats::csv::CsvRecordIter::new(text, ',');
    let header = records.next()?;
    let signature = ["削除フラグ", "操作者ID", "操作年月日", "操作時刻"];
    if !signature.iter().all(|name| header.iter().any(|column| column == name)) {
        return None;
    }
    let needs_tree = header.len() > 256
        || header.iter().filter_map(|column| column.rsplit_once('_')).any(|(name, index)| {
            !name.is_empty() && index.trim_start_matches('0') == "1"
                && header.iter().filter_map(|column| column.rsplit_once('_'))
                    .any(|(other, index)| other == name && index.trim_start_matches('0') == "2")
        })
        || records.enumerate().any(|(index, fields)| fields.len() != header.len() || index >= 1_048_575);
    Some((text, needs_tree))
}

/// Format-specific document open result shared by Desktop (`read_file_data`) and
/// Web (`open_web_bytes`) so newly added importers never diverge between platforms.
pub(crate) enum CommonOpen {
    Standard {
        opened: ibis_formats::Opened,
        editable_import: Option<EditableImport>,
        bom_format: Option<ibis_formats::sbom_review::ReportFormat>,
        #[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
        is_law: bool,
    },
    StructuredPreview(ibis_formats::Opened),
    XmlDocumentPreview(ibis_formats::Opened),
    PkiPreview(ibis_formats::Opened),
}

/// Dispatch specialized document formats (Lawtext, DICOM, FHIR, CycloneDX/OSV JSON,
/// Markdown, Hancom/ODF editable imports, and DocxConvert formats) from raw bytes.
/// Returns `Ok(None)` when the caller should fall through to the primary OOXML/CSV/image path.
pub(crate) fn open_document_bytes(
    name: &str,
    base_dir: Option<&std::path::Path>,
    data: &[u8],
) -> Result<Option<CommonOpen>, String> {
    open_document_bytes_with_password(name, base_dir, data, None)
}

pub(crate) fn open_document_bytes_with_password(
    name: &str,
    base_dir: Option<&std::path::Path>,
    data: &[u8],
    password: Option<&str>,
) -> Result<Option<CommonOpen>, String> {
    use ibis_formats::docx_convert::DocxConvertFormat;
    if let Some(opened) = ibis_formats::xmlss::try_open(data).map_err(|e| e.to_string())? {
        return Ok(Some(CommonOpen::Standard {
            opened,
            editable_import: Some(EditableImport::XmlSpreadsheet),
            bom_format: None,
            is_law: false,
        }));
    }
    let virtual_path = std::path::Path::new(name);
    let extension = virtual_path.extension().and_then(|ext| ext.to_str());
    if extension.is_some_and(|ext| ext.eq_ignore_ascii_case("zip")) {
        let preview = ibis_formats::xbrl::edinet::open_inline_document(data);
        if let Ok(Some(opened)) = preview {
            return Ok(Some(CommonOpen::XmlDocumentPreview(opened)));
        }
        if let Some(opened) = ibis_formats::xbrl::edinet::open_workbook(data).map_err(|e| e.to_string())? {
            return Ok(Some(CommonOpen::Standard {
                opened,
                editable_import: Some(EditableImport::EdinetReport),
                bom_format: None,
                is_law: false,
            }));
        }
        preview.map_err(|e| e.to_string())?;
    }
    if extension.is_some_and(|ext| ext.eq_ignore_ascii_case("oas") || ext.eq_ignore_ascii_case("oa2"))
        || (extension.is_some_and(|ext| ext.eq_ignore_ascii_case("bin"))
            && ibis_formats::oasys::has_online_signature(data))
    {
        let _notice = crate::i18n::text("oasys.text-preview");
        let parsed = ibis_formats::oasys::read(data).map_err(|e| format!("{e:?}"))?;
        let opened = ibis_formats::oasys::open(&parsed)?;
        return Ok(Some(CommonOpen::StructuredPreview(opened)));
    }
    let external_document_format = DocxConvertFormat::from_path(virtual_path)
        .and_then(|format| format.by_content(data))
        .filter(|format| *format != DocxConvertFormat::Txt
            || !(ibis_formats::dpc::is_dpc_ef(data) || ibis_formats::uke::is_uke(data)));
    let editable_import = EditableImport::detect(extension, data).filter(|format| {
        matches!(format, EditableImport::Hancom(_) | EditableImport::Uot | EditableImport::Epub | EditableImport::WordPerfect)
            || matches!(external_document_format, None | Some(DocxConvertFormat::Odt))
    });

    if let Some(law_md) = ibis_lawtext::path_input_to_markdown(virtual_path, data)
        .map_err(|e| e.to_string())?
    {
        let opened = open_markdown_bytes(law_md.into_bytes(), base_dir, false)?;
        return Ok(Some(CommonOpen::Standard { opened, editable_import: None, bom_format: None, is_law: true }));
    }
    if let Some(dicom_md) = ibis_formats::dicom::input_to_markdown(data).map_err(|e| e.to_string())? {
        let opened = open_markdown_bytes(dicom_md.into_bytes(), base_dir, false)?;
        return Ok(Some(CommonOpen::Standard { opened, editable_import: None, bom_format: None, is_law: false }));
    }
    if let Some(fhir_md) = ibis_formats::fhir::input_to_markdown(data).map_err(|e| e.to_string())? {
        let opened = open_markdown_bytes(fhir_md.into_bytes(), base_dir, false)?;
        return Ok(Some(CommonOpen::Standard { opened, editable_import: None, bom_format: None, is_law: false }));
    }
    if extension.is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        && let Some((opened, format)) = ibis_formats::sbom_review::open_table_with_format((name, data))?
    {
        return Ok(Some(CommonOpen::Standard {
            opened,
            editable_import: None,
            bom_format: Some(format),
            is_law: false,
        }));
    }
    if let Some(icba_md) = ibis_formats::building_confirmation::input_to_markdown(data).map_err(|e| e.to_string())? {
        let opened = open_markdown_bytes(icba_md.into_bytes(), base_dir, false)?;
        return Ok(Some(CommonOpen::Standard {
            opened,
            editable_import: None,
            bom_format: None,
            is_law: false,
        }));
    }
    // XML trust lists use the normal XML definition and structured-view routing.
    if !ibis_formats::pki::looks_like_trust_list(data)
        && let Some(inspection) = ibis_formats::pki::inspect(data, Some(name), None)?
    {
        let opened = crate::structured_preview::open_pki(&inspection)?;
        return Ok(Some(CommonOpen::PkiPreview(opened)));
    }
    if extension.is_some_and(ibis_formats::format_registry::is_xml_document_extension) {
        #[cfg(not(target_family = "wasm"))]
        let definition = extension.filter(|ext| ext.eq_ignore_ascii_case("xml"))
            .and_then(|_| base_dir.zip(virtual_path.file_name()))
            .map(|(directory, file_name)| directory.join(file_name).with_extension("view.json"));
        #[cfg(target_family = "wasm")]
        let definition: Option<std::path::PathBuf> = None;
        if let Some(opened) = crate::structured_preview::open_xml_document(data, definition.as_deref())? {
            return Ok(Some(CommonOpen::XmlDocumentPreview(opened)));
        }
        if extension.is_some_and(|ext| ext.eq_ignore_ascii_case("xml")) {
            let opened = crate::structured_preview::open_generic_xml(data)?;
            return Ok(Some(CommonOpen::StructuredPreview(opened)));
        }
    }
    if ibis_formats::pki::looks_like_trust_list(data)
        && let Some(inspection) = ibis_formats::pki::inspect(data, Some(name), None)?
    {
        let opened = crate::structured_preview::open_pki(&inspection)?;
        return Ok(Some(CommonOpen::PkiPreview(opened)));
    }
    if ibis_formats::eml::detect(extension, data) {
        // An RFC 5322 / MIME email file (.eml): opened as an editable converted Word document with zero external network access (K0260).
        let opened = ibis_formats::eml::open(data).map_err(|e| e.to_string())?;
        return Ok(Some(CommonOpen::Standard {
            opened,
            editable_import: Some(EditableImport::Eml),
            bom_format: None,
            is_law: false,
        }));
    }
    if let Some(ext) = extension.filter(|ext| ibis_formats::structured_preview::supports_extension(ext)) {
        let opened = crate::structured_preview::open(ext, data, None)?;
        return Ok(Some(CommonOpen::StructuredPreview(opened)));
    }
    if external_document_format == Some(DocxConvertFormat::Markdown) {
        match crate::markdown_split::detect_text_content_kind(data) {
            crate::markdown_split::TextContentKind::Marp => {
                let opened = open_markdown_bytes(data.to_vec(), base_dir, true)?;
                return Ok(Some(CommonOpen::Standard { opened, editable_import: None, bom_format: None, is_law: false }));
            }
            crate::markdown_split::TextContentKind::Workbook => {
                let opened = ibis_formats::markdown::open_markdown_workbook(data.to_vec())
                    .map_err(|e| e.to_string())?;
                return Ok(Some(CommonOpen::Standard { opened, editable_import: None, bom_format: None, is_law: false }));
            }
            crate::markdown_split::TextContentKind::Lawtext => {
                if let Ok(text) = std::str::from_utf8(data)
                    && let Ok(law) = ibis_lawtext::parse_lawtext(text)
                {
                    let law_md = ibis_lawtext::to_markdown(&law);
                    let opened = open_markdown_bytes(law_md.into_bytes(), base_dir, false)?;
                    return Ok(Some(CommonOpen::Standard { opened, editable_import: None, bom_format: None, is_law: true }));
                }
                let opened = open_markdown_bytes(data.to_vec(), base_dir, false)?;
                return Ok(Some(CommonOpen::Standard { opened, editable_import: None, bom_format: None, is_law: false }));
            }
            crate::markdown_split::TextContentKind::Markdown => {
                let opened = open_markdown_bytes(data.to_vec(), base_dir, false)?;
                return Ok(Some(CommonOpen::Standard { opened, editable_import: None, bom_format: None, is_law: false }));
            }
        }
    }
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    if extension.is_some_and(ibis_formats::mdbx::is_mdbx_extension) {
        let (presentation, _) = ibis_formats::mdbx::open_mdbx_to_workbook(data, 5_000)?;
        let opened = ibis_formats::open_imported_workbook(&presentation).map_err(|e| e.to_string())?;
        return Ok(Some(CommonOpen::Standard { opened, editable_import: None, bom_format: None, is_law: false }));
    }
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    if let Some(ext) = extension.filter(|ext| ibis_doc_model::query::is_db_workbook_extension(ext)) {
        let opened = open_db_workbook_bytes(name, ext, base_dir, data, password)?;
        return Ok(Some(CommonOpen::Standard { opened, editable_import: None, bom_format: None, is_law: false }));
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    if ibis_formats::access::is_access(data)
        || extension.is_some_and(|ext| {
            ["mdb", "accdb", "mde", "accde"]
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
    {
        let opened = ibis_formats::access::open_workbook_with_password(data, password).map_err(
            |err| {
                let msg = err.to_string();
                if msg.contains("password_required") {
                    NEEDS_PASSWORD.to_string()
                } else if msg.contains("invalid_password") {
                    WRONG_PASSWORD.to_string()
                } else {
                    msg
                }
            },
        )?;
        return Ok(Some(CommonOpen::Standard {
            opened,
            editable_import: None,
            bom_format: None,
            is_law: false,
        }));
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    if extension.is_some_and(|ext| ext.eq_ignore_ascii_case("dbf")) || ibis_formats::gis::is_dbf(data) {
        let opened = ibis_formats::gis::open_dbf_workbook(data).map_err(|e| e.to_string())?;
        return Ok(Some(CommonOpen::Standard {
            opened,
            editable_import: None,
            bom_format: None,
            is_law: false,
        }));
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    if extension.is_some_and(|ext| ext.eq_ignore_ascii_case("bson"))
        || ibis_formats::legacy_db::is_bson(data)
    {
        let opened = ibis_formats::legacy_db::open_workbook(data).map_err(|e| e.to_string())?;
        return Ok(Some(CommonOpen::Standard {
            opened,
            editable_import: None,
            bom_format: None,
            is_law: false,
        }));
    }
    if let Some(format) = editable_import {
        let opened = format.open(data, base_dir).map_err(|e| e.to_string())?;
        return Ok(Some(CommonOpen::Standard { opened, editable_import: Some(format), bom_format: None, is_law: false }));
    }
    if let Some(format) = external_document_format {
        let ui_locale = crate::i18n::language().code();
        let opened = ibis_formats::docx_convert::import_docx_format_for_locale(data, format, ui_locale)
            .map_err(|e| e.to_string())?;
        return Ok(Some(CommonOpen::Standard { opened, editable_import: None, bom_format: None, is_law: false }));
    }
    Ok(None)
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn open_db_workbook_bytes(
    name: &str,
    ext: &str,
    base_dir: Option<&std::path::Path>,
    data: &[u8],
    password: Option<&str>,
) -> Result<ibis_formats::Opened, String> {
    let direct_path = base_dir
        .zip(std::path::Path::new(name).file_name())
        .map(|(dir, file)| dir.join(file))
        .filter(|p| p.is_file());
    let temp_path = if direct_path.is_none() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = std::env::temp_dir().join(format!("sorane_db_open_{nanos}.{ext}"));
        std::fs::write(&p, data).map_err(|e| format!("Failed to stage database file: {e}"))?;
        Some(p)
    } else {
        None
    };

    let target = direct_path.as_deref().or(temp_path.as_deref()).unwrap();
    let res = ibis_doc_model::query::db_to_workbook_with_password(target, 5_000, password);
    if let Some(ref tmp) = temp_path {
        let _ = std::fs::remove_file(tmp);
    }
    let (presentation, _binding) = res.map_err(|err| {
        if err.contains("password_required") {
            NEEDS_PASSWORD.to_string()
        } else if err.contains("invalid_password") {
            WRONG_PASSWORD.to_string()
        } else {
            err
        }
    })?;
    ibis_formats::open_imported_workbook(&presentation).map_err(|e| e.to_string())
}

pub(crate) fn open_markdown_bytes(
    bytes: Vec<u8>,
    base_dir: Option<&std::path::Path>,
    presentation: bool,
) -> Result<ibis_formats::Opened, String> {
    #[cfg(not(target_family = "wasm"))]
    let result = {
        let system_dir = ibis_office_base::app_data::design_systems_dir();
        if presentation {
            ibis_formats::markdown::open_markdown_presentation_with_design_system_dirs(
                bytes,
                base_dir,
                system_dir.as_deref(),
            )
        } else {
            ibis_formats::markdown::open_markdown_with_design_system_dirs(
                bytes,
                base_dir,
                system_dir.as_deref(),
            )
        }
    };
    #[cfg(target_family = "wasm")]
    let result = {
        let _ = base_dir;
        if presentation {
            ibis_formats::markdown::open_markdown_presentation(bytes)
        } else {
            ibis_formats::markdown::open_markdown(bytes)
        }
    };
    result.map_err(|e| e.to_string())
}

/// What `read_file` says when the file is protected and needs its password.
pub const NEEDS_PASSWORD: &str = crate::fixed_layout::NEEDS_PASSWORD;
/// What it says when the password given is not the file's.
pub const WRONG_PASSWORD: &str = crate::fixed_layout::WRONG_PASSWORD;

pub use crate::fixed_layout::readable;

/// What to say of a file read for something that cannot ask for a password (a comparison, a combination): that it is protected, when it is (an Office file with a password, an OpenDocument file with
/// an encryption), else `None` (GitHub issue #347).
pub fn protected_message(data: &[u8]) -> Option<String> {
    (ibis_formats::is_encrypted(data) || ibis_odf::is_encrypted(data)).then(|| crate::i18n::text("_shell.this-file-is-protected-with-a-password").to_string())
}

/// The file at `path`, read and parsed. Its pictures and fonts start
/// decoding on other threads (`preload`).
#[cfg(not(target_family = "wasm"))]
pub fn read_file(path: &std::path::Path) -> Result<Loaded, String> {
    read_file_with(path, None)
}

/// As `read_file`, for a window: a workbook (.xlsx and its kin, read into memory, not protected) is read a sheet at a time (GitHub issue #418):
/// the model has the sheet the file shows read and the others standing in, and `Loaded::rest` reads them, which the window takes
/// (`BaseEditor::set_book_rest`). Any other file is read as `read_file` reads it.
#[cfg(not(target_family = "wasm"))]
pub fn read_file_staged(path: &std::path::Path) -> Result<Loaded, String> {
    if !crate::fixed_layout::is_staged_workbook_name(&path.to_string_lossy()) || std::fs::metadata(path).map_or(true, |m| m.len() >= positioned_read_from()) {
        return read_file(path);
    }
    catch_read_panic(path, || {
        timing::mark_read_start();
        let read_t0 = crate::clock::Instant::now();
        let data = std::fs::read(path).map_err(|e| e.to_string())?;
        if ibis_formats::is_encrypted(&data) || !ibis_formats::can_open_staged(&data) {
            return read_file_unguarded(path, None, ibis_formats::csv::TextEncoding::Auto);
        }
        timing::mark("read");
        let (mut opened, rest) = ibis_calc::eval::convert::with_opening_file(Some(path.to_string_lossy().into_owned()), || ibis_formats::open_staged(data)).map_err(|e| {
            note_open_failed(path);
            e.to_string()
        })?;
        for (_, driver) in crate::format::drivers() {
            driver.note_opened(path);
        }
        opened.presentation.opened_from_legacy = false;
        timing::mark("parsed");
        eprintln!("ibisOffice timing: read_file total: {:.1} ms (a sheet at a time: {})", read_t0.elapsed().as_secs_f64() * 1000.0, rest.is_some());
        crate::render::preload::Preload::start_for_next(&opened.presentation);
        Ok(Loaded {
            presentation: opened.presentation,
            source: std::sync::Arc::new(opened.source),
            password: None,
            standard_encryption: false,
            import_warning: None,
            editable_import: None,
            foreign_original: None,
            jtd_gallery: false,
            jtd_omissions: None,
            structured_preview: false,
            xml_document_preview: false,
            card_evidence: None,
            structured_bytes: None,
            xml_signature_bytes: None,
            bom_source: None,
            image_provenance: None,
            exr_exposure: None,
            csv_stream: None,
            sensitivity_label: None,
            opened_from_encrypted_envelope: false,
            xml_view: false,
            rest,
        })
    })
}

/// As `read_file`; `password` opens a protected file (パスワードを使用して暗号化).
#[cfg(not(target_family = "wasm"))]
pub fn read_file_with(path: &std::path::Path, password: Option<&str>) -> Result<Loaded, String> {
    read_file_with_stack(path, password, ibis_formats::csv::TextEncoding::Auto)
}

/// Re-read a CSV after the user has selected its encoding.
#[cfg(not(target_family = "wasm"))]
pub fn read_file_with_csv_encoding(path: &std::path::Path, encoding: ibis_formats::csv::TextEncoding) -> Result<Loaded, String> {
    read_file_with_stack(path, None, encoding)
}

/// ZIP creation during CSV import needs more stack than GPUI workers provide.
/// Both automatic and explicitly selected reads can run on those workers.
#[cfg(not(target_family = "wasm"))]
fn read_file_with_stack(path: &std::path::Path, password: Option<&str>, encoding: ibis_formats::csv::TextEncoding) -> Result<Loaded, String> {
    let path = path.to_owned();
    let password = password.map(|value| zeroize::Zeroizing::new(value.to_owned()));
    std::thread::Builder::new().name("file-read".into()).stack_size(8 * 1024 * 1024)
        .spawn(move || catch_read_panic(&path, || read_file_unguarded(&path, password.as_ref().map(|value| value.as_str()), encoding)))
        .map_err(|error| error.to_string())?
        .join().map_err(|_| "File reader thread failed".to_string())?
}

#[cfg(not(target_family = "wasm"))]
pub fn read_dpx_with_color(path: &std::path::Path, color: ibis_formats::production_image::DpxColor) -> Result<Loaded, String> {
    catch_read_panic(path, || {
        let data = std::fs::read(path).map_err(|error| error.to_string())?;
        let (opened, exposure) = ibis_formats::production_image::open_with_dpx_color(Some("dpx"), &data, Some(color))?
            .ok_or("DPX preview is unavailable")?;
        Ok(load_production_image(opened, exposure, None))
    })
}

#[cfg(not(target_family = "wasm"))]
fn load_production_image(
    opened: ibis_formats::Opened,
    exr_exposure: Option<ibis_formats::production_image::ExrExposure>,
    image_provenance: Option<crate::image_provenance::Report>,
) -> Loaded {
    crate::render::preload::Preload::start_for_next(&opened.presentation);
    Loaded {
        presentation: opened.presentation,
        source: std::sync::Arc::new(opened.source),
        password: None,
        standard_encryption: false,
        import_warning: None,
        editable_import: None,
        foreign_original: None,
        jtd_gallery: false,
        jtd_omissions: None,
        structured_preview: false,
        xml_document_preview: false,
        card_evidence: None,
        structured_bytes: None,
        xml_signature_bytes: None,
        bom_source: None,
        image_provenance,
        exr_exposure,
        csv_stream: None,
        sensitivity_label: None,
        opened_from_encrypted_envelope: false,
        xml_view: false,
        rest: None,
    }
}

/// Run `read` for the file at `path`. One file's reader going wrong must close that file only: every window shares this
/// process, so a panic here would take the other open documents with it (review 0.8.5, C1). The panic is caught and becomes
/// this file's open error. (No `panic = "abort"` is set anywhere in the workspace, so the unwind reaches this frame.)
#[cfg(not(target_family = "wasm"))]
pub fn catch_read_panic<T>(path: &std::path::Path, read: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(read)).unwrap_or_else(|payload| {
        let what = payload.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| payload.downcast_ref::<String>().cloned()).unwrap_or_default();
        log::error!("{}: the reader panicked: {what}", path.display());
        note_open_failed(path);
        Err(crate::i18n::text("file.read-crashed").to_string())
    })
}

#[cfg(all(test, not(target_family = "wasm")))]
mod stack_tests {
    #[test]
    fn imported_opendocument_uses_detected_type_for_save() {
        use super::EditableImport;
        use ibis_formats::Kind;
        use ibis_odf::Format;

        type WriteOdf = fn(&ibis_doc_model::Presentation) -> Result<Vec<u8>, ibis_formats::Error>;
        let cases: [(Kind, Format, &str, WriteOdf); 3] = [
            (Kind::Document, Format::Text, "docx", ibis_odf::export_docx_to_odt),
            (Kind::Workbook, Format::Spreadsheet, "xlsx", ibis_odf::write_ods),
            (Kind::Presentation, Format::Presentation, "pptx", ibis_odf::write_odp),
        ];
        for (kind, format, extension, write) in cases {
            let blank = ibis_formats::open(ibis_formats::blank_file(kind).unwrap()).unwrap();
            let bytes = write(&blank.presentation).unwrap();
            let detected = EditableImport::detect(None, &bytes).unwrap();
            assert_eq!(detected, EditableImport::OpenDocument(format));
            assert_eq!(detected.save_extension(), extension);
            assert_eq!(detected.open(&bytes, None).unwrap().source.kind(), kind);
        }
    }

    #[test]
    fn pki_opens_through_the_shared_read_only_routes() {
        let ocsp = include_bytes!("../../ibis-ooxml/tests/fixtures/signatures/ocsp-good.der");
        let result = super::open_document_bytes("response.bin", None, ocsp).unwrap();
        let Some(super::CommonOpen::PkiPreview(opened)) = result else {
            panic!("expected OCSP read-only preview");
        };
        let text = ibis_formats::markdown::export_document_markdown_with_metafile_previews(
            &opened.presentation,
        ).unwrap();
        assert!(text.contains("OCSP response"));
        assert!(text.contains("good"));

        let bytes = br#"<t:TrustServiceStatusList xmlns:t="http://uri.etsi.org/02231/v2#">
            <t:SchemeInformation><t:SchemeTerritory>JP</t:SchemeTerritory></t:SchemeInformation>
        </t:TrustServiceStatusList>"#;
        let result = super::open_document_bytes("trust-list.xml", None, bytes).unwrap();
        assert!(matches!(result, Some(super::CommonOpen::XmlDocumentPreview(_))));
    }

    #[test]
    fn xml_open_prioritizes_detected_reports_and_keeps_generic_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let xbrl = include_bytes!("../../../www/samples/financial-report-sample.xbrl");
        let project = include_bytes!("../../../www/samples/project-plan-sample.xml");
        let bpmn = include_bytes!("../../ibis-formats/tests/bpmn/workflow.bpmn");
        let cals = br#"<?xml version="1.0"?><INDEX_D><DRAWING>Example</DRAWING></INDEX_D>"#;
        let kml = br#"<k:kml xmlns:k="http://www.opengis.net/kml/2.2">
            <k:Placemark><k:name>Station</k:name><k:Point><k:coordinates>139,35</k:coordinates></k:Point></k:Placemark>
        </k:kml>"#;
        for (name, data, expected) in [
            ("report.xml", xbrl.as_slice(), "売上高"),
            ("report.XBRL", xbrl.as_slice(), "営業利益"),
            ("project.xml", project.as_slice(), "現地調査"),
            ("delivery.xml", cals.as_slice(), "電子納品管理XML"),
            ("map.xml", kml.as_slice(), "Station"),
            ("workflow.BPMN", bpmn.as_slice(), "```bpmn\n"),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, data).unwrap();
            let loaded = super::read_file(&path).unwrap();
            assert!(loaded.xml_document_preview, "expected specialist preview for {name}");
            let markdown = ibis_formats::markdown::export_document_markdown_with_metafile_previews(
                &loaded.presentation,
            ).unwrap();
            assert!(markdown.contains(expected), "{name}: {markdown}");
        }
        let generic = br#"<data xmlns:xbrli="http://www.xbrl.org/2003/instance"
            xmlns:p="http://schemas.microsoft.com/project"
            xmlns:kml="http://www.opengis.net/kml/2.2"
            xmlns:gpx="http://www.topografix.com/GPX/1/1">
            <value>42</value>
        </data>"#;
        let path = dir.path().join("generic.xml");
        std::fs::write(&path, generic).unwrap();
        let loaded = super::read_file(&path).unwrap();
        assert!(loaded.structured_preview);
        assert!(!loaded.xml_document_preview);
    }

    #[test]
    fn xml_open_prefers_an_explicit_definition_over_an_automatic_report() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("report.view.json"), r#"{
            "version": 1,
            "title": "Custom XML review",
            "root": { "namespace": "http://www.xbrl.org/2003/instance", "name": "xbrl" },
            "namespaces": { "demo": "urn:sorane:synthetic-financial-report" },
            "entries": [{ "kind": "field", "label": "Company", "path": ["demo:CompanyName"] }]
        }"#).unwrap();
        let bytes = include_bytes!("../../../www/samples/financial-report-sample.xbrl");
        let path = dir.path().join("report.xml");
        std::fs::write(&path, bytes).unwrap();
        let loaded = super::read_file(&path).unwrap();
        assert!(loaded.xml_document_preview, "expected the configured XML preview");
        let markdown = ibis_formats::markdown::export_document_markdown_with_metafile_previews(
            &loaded.presentation,
        ).unwrap();
        assert!(markdown.contains("Custom XML review"), "{markdown}");
    }

    #[test]
    fn oasys_opens_via_the_read_only_preview_route() {
        let online = include_bytes!("../../../test/fixtures/oasys/synthetic.oas");
        let oa2 = include_bytes!("../../../test/fixtures/oasys/synthetic.oa2");
        for (name, bytes) in [
            ("sample.OAS", online.as_slice()),
            ("sample.BIN", online.as_slice()),
            ("sample.OA2", oa2.as_slice()),
        ] {
            let result = super::open_document_bytes(name, None, bytes).unwrap();
            assert!(matches!(result, Some(super::CommonOpen::StructuredPreview(_))));
        }
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../test/fixtures/oasys");
        for name in ["synthetic.oas", "synthetic.oa2"] {
            assert!(super::read_file(&fixtures.join(name)).unwrap().structured_preview);
        }
    }

    #[test]
    fn imported_preview_formats_use_the_shared_routes() {
        use super::{EditableImport, FixedLayoutFormat, PreviewImport};
        assert_eq!(PreviewImport::detect(Some("XDW"), b""), Some(PreviewImport::FixedLayout(FixedLayoutFormat::Xdw)));
        assert_eq!(PreviewImport::detect(Some("JTT"), b""), Some(PreviewImport::Jtd));
        assert_eq!(EditableImport::detect(Some("HWPX"), b""), Some(EditableImport::Hancom(ibis_formats::hwp::Format::Hwpx)));
        assert_eq!(EditableImport::detect(Some("HWP"), b"").unwrap().save_extension(), "docx");
        assert_eq!(EditableImport::detect(Some("UOT"), b""), Some(EditableImport::Uot));
        assert_eq!(EditableImport::Uot.save_extension(), "docx");
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn plain_cyclonedx_workbook_retains_source_without_enabling_cbom_comparison() {
        let path = std::env::temp_dir().join(format!("ibis-plain-sbom-{}.json", std::process::id()));
        std::fs::write(&path, br#"{"bomFormat":"CycloneDX","specVersion":"1.6","components":[{"name":"demo","type":"library"}]}"#).unwrap();
        let loaded = super::read_file(&path);
        std::fs::remove_file(&path).unwrap();
        let loaded = loaded.unwrap();
        let source = loaded.bom_source.unwrap();
        assert_eq!(source.path, path);
        assert!(!source.has_crypto_assets);
        assert!(loaded.presentation.workbook.is_some());
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linkage_csv_distinguishes_plain_tabular_and_structured_inputs() {
        use super::linkage_csv;
        let header = "操作時刻,削除フラグ,操作者ID,操作年月日";
        assert!(linkage_csv("削除フラグ,操作者ID,操作年月日\n0,u,20261124".as_bytes()).is_none());
        assert!(!linkage_csv(format!("\u{feff}{header}\r\n090000,0,000001,20261124").as_bytes()).unwrap().1);
        assert!(linkage_csv(format!("{header},項目_01,項目_02\n090000,0,000001,20261124,x,y").as_bytes()).unwrap().1);
        assert!(linkage_csv(format!("{header}\n090000,0,000001").as_bytes()).unwrap().1);
        let wide = (1..=253).map(|index| format!(",列{index}")).collect::<String>();
        assert!(linkage_csv(format!("{header}{wide}").as_bytes()).unwrap().1);
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linkage_csv_opens_as_read_only_literal_cells() {
        let path = std::env::temp_dir().join(format!("ibis-linkage-csv-{}.csv", std::process::id()));
        std::fs::write(&path, "削除フラグ,操作者ID,操作年月日,操作時刻,備考\r\n0,000001,20261124,090000,=1+2\r\n").unwrap();
        let loaded = super::read_file(&path);
        let definition = path.with_extension("definition.json");
        std::fs::write(&definition, "{}").unwrap();
        let with_definition = super::read_file(&path);
        std::fs::remove_file(definition).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(with_definition.err().as_deref(), Some(super::LINKAGE_CSV_NEEDS_TREE));
        let loaded = loaded.unwrap();
        assert!(loaded.structured_preview);
        let sheet = ibis_doc_model::sheet_calc::sheet_of_slide(&loaded.presentation.slides[0]).unwrap();
        for (column, expected) in [(1, "000001"), (2, "20261124"), (3, "090000"), (4, "=1+2")] {
            let cell = sheet.cell(1, column).unwrap();
            assert_eq!(cell.value, ibis_doc_model::CellValue::Text(expected.into()));
            assert!(cell.formula.is_none());
        }
    }

    #[test]
    fn osv_json_opens_as_an_editable_workbook() {
        let path = std::env::temp_dir().join(format!("ibis-review-{}.osv.json", std::process::id()));
        std::fs::write(&path, br#"{"results":[]}"#).unwrap();
        let loaded = super::read_file(&path);
        std::fs::remove_file(path).unwrap();
        let loaded = loaded.unwrap();
        assert_eq!(ibis_formats::Kind::of(&loaded.presentation), ibis_formats::Kind::Workbook);
        assert!(ibis_formats::sbom_review::can_refresh(&loaded.presentation));
        assert!(!loaded.structured_preview);
    }

    #[test]
    fn hdf5_geopackage_xml_and_raster_images_set_expected_preview_flags() {
        const SYNTHETIC_HDF5: [u8; 398] = [
            137, 72, 68, 70, 13, 10, 26, 10, 3, 8, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255,
            255, 255, 255, 255, 142, 1, 0, 0, 0, 0, 0, 0, 48, 0, 0, 0, 0, 0, 0, 0, 26, 12, 107, 104,
            79, 72, 68, 82, 2, 0, 115, 2, 18, 0, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255,
            255, 255, 255, 255, 255, 255, 255, 10, 2, 0, 0, 0, 0, 6, 21, 0, 0, 1, 0, 10, 73, 109, 97,
            103, 101, 95, 100, 97, 116, 97, 174, 0, 0, 0, 0, 0, 0, 0, 21, 18, 0, 0, 0, 0, 255, 255,
            255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 12, 36, 0, 0, 2, 0,
            10, 0, 8, 0, 4, 0, 83, 97, 116, 101, 108, 108, 105, 116, 101, 0, 19, 17, 0, 0, 6, 0, 0,
            0, 2, 0, 0, 0, 71, 67, 79, 77, 45, 67, 32, 135, 147, 200, 79, 72, 68, 82, 2, 0, 46, 2,
            18, 0, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
            255, 10, 2, 0, 0, 0, 0, 6, 14, 0, 0, 1, 0, 3, 83, 83, 84, 231, 0, 0, 0, 0, 0, 0, 0, 103,
            116, 46, 140, 79, 72, 68, 82, 2, 0, 140, 3, 12, 0, 1, 16, 8, 0, 0, 4, 0, 0, 0, 0, 0, 32,
            0, 1, 20, 0, 0, 2, 2, 0, 1, 2, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 5, 2, 0, 1,
            3, 10, 8, 18, 0, 0, 4, 1, 126, 1, 0, 0, 0, 0, 0, 0, 16, 0, 0, 0, 0, 0, 0, 0, 21, 18, 0,
            0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
            12, 46, 0, 0, 2, 0, 6, 0, 20, 0, 4, 0, 83, 108, 111, 112, 101, 0, 17, 32, 63, 0, 8, 0, 0,
            0, 0, 0, 64, 0, 52, 11, 0, 52, 255, 3, 0, 0, 2, 0, 0, 0, 123, 20, 174, 71, 225, 122, 132,
            63, 134, 191, 100, 14, 100, 0, 0, 0, 200, 0, 0, 0, 44, 1, 0, 0, 144, 1, 0, 0,
        ];
        const MINIMAL_PNG: [u8; 75] = [
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2, 8,
            2, 0, 0, 0, 253, 212, 154, 115, 0, 0, 0, 18, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192,
            192, 0, 194, 12, 255, 129, 0, 0, 31, 238, 5, 251, 11, 217, 104, 139, 0, 0, 0, 0, 73, 69,
            78, 68, 174, 66, 96, 130,
        ];
        const MINIMAL_GEOTIFF: [u8; 250] = [
            73, 73, 42, 0, 8, 0, 0, 0, 12, 0, 0, 1, 4, 0, 1, 0, 0, 0, 2, 0, 0, 0, 1, 1, 4, 0, 1, 0,
            0, 0, 2, 0, 0, 0, 2, 1, 3, 0, 1, 0, 0, 0, 8, 0, 0, 0, 3, 1, 3, 0, 1, 0, 0, 0, 1, 0, 0, 0,
            6, 1, 3, 0, 1, 0, 0, 0, 1, 0, 0, 0, 17, 1, 4, 0, 1, 0, 0, 0, 246, 0, 0, 0, 21, 1, 3, 0,
            1, 0, 0, 0, 1, 0, 0, 0, 22, 1, 4, 0, 1, 0, 0, 0, 2, 0, 0, 0, 23, 1, 4, 0, 1, 0, 0, 0, 4,
            0, 0, 0, 14, 131, 12, 0, 3, 0, 0, 0, 158, 0, 0, 0, 130, 132, 12, 0, 6, 0, 0, 0, 182, 0,
            0, 0, 175, 135, 3, 0, 8, 0, 0, 0, 230, 0, 0, 0, 0, 0, 0, 0, 252, 169, 241, 210, 77, 98,
            80, 63, 252, 169, 241, 210, 77, 98, 80, 63, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 96, 97, 64, 0, 0, 0, 0,
            0, 128, 65, 64, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 0, 0, 1, 0, 0, 8, 0, 0, 1, 0, 230,
            16, 10, 80, 160, 240,
        ];
        let gpkg: &[u8] = include_bytes!("../../ibis-formats/tests/data/preview.gpkg");
        let cases: &[(&str, &[u8], bool)] = &[
            ("h5", &SYNTHETIC_HDF5, true),
            ("gpkg", gpkg, true),
            ("xml", br#"<?xml version="1.0"?><note><title>Test</title></note>"#, true),
            ("png", &MINIMAL_PNG, false),
            ("tif", &MINIMAL_GEOTIFF, false),
        ];
        for (ext, bytes, expect_preview) in cases {
            let path = std::env::temp_dir().join(format!(
                "ibis-matrix-{}-{ext}.{ext}",
                std::process::id()
            ));
            std::fs::write(&path, bytes).unwrap();
            let loaded = super::read_file(&path);
            let _ = std::fs::remove_file(&path);
            let loaded = loaded.unwrap_or_else(|e| panic!("{ext} failed to open: {e}"));
            assert_eq!(
                ibis_formats::Kind::of(&loaded.presentation),
                ibis_formats::Kind::Document,
                "{ext} should open as Kind::Document"
            );
            assert_eq!(
                loaded.structured_preview, *expect_preview,
                "{ext} structured_preview mismatch"
            );
        }
    }

    #[test]
    fn automatic_csv_read_works_from_a_small_stack() {
        let path = std::env::temp_dir().join(format!("ibis-csv-small-stack-{}-{}.csv", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let bytes = ibis_formats::csv::encode_sjis("名前,数量\r\nりんご,00123\r\n");
        std::fs::write(&path, &bytes).unwrap();
        let read_path = path.clone();
        let loaded = std::thread::Builder::new().stack_size(512 * 1024).spawn(move || super::read_file(&read_path)).unwrap().join().unwrap().unwrap();
        assert_eq!(loaded.source.original_csv_bytes().unwrap().as_ref(), bytes);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn jtd_read_precomputes_omissions_from_a_small_stack() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/fixtures/jtd/synthetic.jtd");
        let loaded = std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(move || super::read_file(&path))
            .unwrap()
            .join()
            .unwrap()
            .unwrap();
        assert!(loaded.foreign_original.is_some());
        assert!(!loaded.jtd_gallery);
        assert!(loaded.jtd_omissions.is_some());
    }

    #[test]
    fn xsl_less_egov_zip_opens_via_read_file_and_open_any_staged() {
        let mut writer = ibis_formats::ibis_ooxml::zip::Writer::new();
        writer
            .add(
                "issued.xml",
                ibis_formats::ibis_ooxml::zip::EntryMeta::new(),
                br#"<?xml version="1.0" encoding="UTF-8"?><DOC><DATA><Title>Notice</Title></DATA></DOC>"#,
            )
            .unwrap();
        writer
            .add(
                "attachment.pdf",
                ibis_formats::ibis_ooxml::zip::EntryMeta::new(),
                b"%PDF-1.4\n",
            )
            .unwrap();
        let zip = writer.finish().unwrap();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("official-issued.zip");
        std::fs::write(&path, &zip).unwrap();

        let loaded = super::read_file(&path).expect("read_file opens XSL-less e-Gov ZIP");
        assert!(loaded.structured_preview);

        let (opened, _) = crate::fixed_layout::open_any_staged("official-issued.zip", zip)
            .expect("open_any_staged opens XSL-less e-Gov ZIP");
        assert!(opened.source.is_format_preview());
    }
}

/// Imports that can be edited and saved to a new OOXML file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EditableImport {
    Hancom(ibis_formats::hwp::Format),
    OpenDocument(ibis_odf::Format),
    Uot,
    Epub,
    WordPerfect,
    Eml,
    XmlSpreadsheet,
    EdinetReport,
}

impl EditableImport {
    pub(crate) fn detect(extension: Option<&str>, data: &[u8]) -> Option<Self> {
        if let Some(format) = ibis_formats::hwp::Format::detect(extension, data) {
            return Some(Self::Hancom(format));
        }
        if extension.is_some_and(|ext| ext.eq_ignore_ascii_case("epub")) || ibis_formats::epub::is_epub(data) {
            return Some(Self::Epub);
        }
        if extension.is_some_and(ibis_formats::uot::is_extension) || ibis_formats::uot::is_uot(data) {
            return Some(Self::Uot);
        }
        if extension.is_some_and(ibis_formats::wpd::is_extension) || ibis_formats::wpd::is_wordperfect(data) {
            return Some(Self::WordPerfect);
        }
        if ibis_formats::eml::detect(extension, data) {
            return Some(Self::Eml);
        }
        // A text-document extension also routes malformed input to its importer.
        if extension.is_some_and(|ext| ext.eq_ignore_ascii_case("odt") || ext.eq_ignore_ascii_case("ott")) {
            return Some(Self::OpenDocument(ibis_odf::Format::Text));
        }
        ibis_odf::Format::detect(data).map(Self::OpenDocument)
    }

    pub(crate) fn open(self, data: &[u8], base_dir: Option<&std::path::Path>) -> Result<ibis_formats::Opened, ibis_formats::Error> {
        match self {
            Self::Hancom(format) => format.open(data),
            Self::Epub => ibis_formats::epub::open(data),
            Self::Uot => ibis_formats::uot::open_with_base_dir(data, base_dir),
            Self::WordPerfect => ibis_formats::wpd::open(data),
            Self::Eml => ibis_formats::eml::open(data),
            Self::EdinetReport => ibis_formats::xbrl::edinet::open_workbook(data)?
                .ok_or_else(|| ibis_formats::Error::new("Invalid EDINET report package")),
            Self::XmlSpreadsheet => ibis_formats::xmlss::try_open(data)?
                .ok_or_else(|| ibis_formats::Error::new("Invalid Excel XML Spreadsheet 2003")),
            Self::OpenDocument(format) => ibis_formats::open(format.to_ooxml(data)?),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn save_extension(self) -> &'static str {
        match self {
            Self::Hancom(_) | Self::Uot | Self::Epub | Self::WordPerfect | Self::Eml | Self::OpenDocument(ibis_odf::Format::Text) => "docx",
            Self::OpenDocument(ibis_odf::Format::Spreadsheet) | Self::XmlSpreadsheet | Self::EdinetReport => "xlsx",
            Self::OpenDocument(ibis_odf::Format::Presentation) => "pptx",
        }
    }
}

/// Imports displayed through a preview instead of an editable OOXML source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PreviewImport {
    FixedLayout(FixedLayoutFormat),
    /// The JTD document model can subsequently be exported or reopened as DOCX.
    Jtd,
}

impl PreviewImport {
    pub(crate) fn detect(extension: Option<&str>, data: &[u8]) -> Option<Self> {
        if let Some(format) = FixedLayoutFormat::detect(extension, data) {
            Some(Self::FixedLayout(format))
        } else if extension.is_some_and(ibis_jtd::is_extension) || ibis_jtd::is_jtd(data) {
            Some(Self::Jtd)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FixedLayoutFormat {
    Pdf,
    Ofd,
    Xps,
    Xdw,
    Vsdx,
}

impl FixedLayoutFormat {
    pub(crate) fn detect(extension: Option<&str>, data: &[u8]) -> Option<Self> {
        let extension = extension.map(str::to_ascii_lowercase);
        if matches!(extension.as_deref(), Some("xdw" | "xbd")) || ibis_xdw::is_xdw(data) {
            return Some(Self::Xdw);
        }
        if data.starts_with(b"%PDF-") {
            return Some(Self::Pdf);
        }
        if ibis_ofd::is_ofd(data) {
            return Some(Self::Ofd);
        }
        if ibis_xps::is_xps(data) {
            return Some(Self::Xps);
        }
        if ibis_vsdx::is_vsdx(data) {
            return Some(Self::Vsdx);
        }
        match extension.as_deref() {
            Some("vsdx") => Some(Self::Vsdx),
            Some("pdf") => Some(Self::Pdf),
            Some("ofd") => Some(Self::Ofd),
            Some("xps" | "oxps") => Some(Self::Xps),
            _ => None,
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) const NEEDS_CARD_PASSKEY: &str = "\u{1}card-passkey";

/// From this size an Office package (docx, xlsx, pptx, ...) is opened from its file by position, not read into memory whole (#323 (d)): below it, reading the file in one go is faster, and
/// it is what was always done. 64 MiB is the design's start; the start-up measurements (`scripts/startup-bench.ps1`, MT04) say where the two meet. `IBIS_POSITIONED_READ_FROM` (bytes) sets
/// it for those measurements.
pub const POSITIONED_READ_FROM: u64 = 64 << 20;

fn positioned_read_from() -> u64 {
    std::env::var("IBIS_POSITIONED_READ_FROM").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(POSITIONED_READ_FROM)
}

/// Whether `path`'s extension is one of an Office package of the three kinds (the macro, template and show forms too).
fn is_office_package_name(path: &std::path::Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(ibis_formats::document_types::is_ooxml_package)
}

/// A big Office package opened by position (see `POSITIONED_READ_FROM`): `None` when the file is smaller, or not a package this reads that way (an encrypted file, a legacy one, a zip that is
/// not Office's): the caller reads it whole as for any other file.
#[cfg(not(target_family = "wasm"))]
fn read_big_package(path: &std::path::Path) -> Option<Loaded> {
    if !is_office_package_name(path) || std::fs::metadata(path).ok()?.len() < positioned_read_from() {
        return None;
    }
    let read_t0 = crate::clock::Instant::now();
    // The volatile cells calculated again on open (CELL("filename") among them) need the file's path, as in the other way of opening.
    let mut opened = match ibis_calc::eval::convert::with_opening_file(Some(path.to_string_lossy().into_owned()), || ibis_formats::open_package_file(path)) {
        Ok(opened) => opened,
        Err(error) => {
            log::info!("{}: not opened by position ({error}); read whole", path.display());
            return None;
        }
    };
    timing::mark("read");
    timing::mark("parsed");
    for (_, driver) in crate::format::drivers() {
        driver.note_opened(path);
    }
    opened.presentation.opened_from_legacy = false;
    let total_ms = read_t0.elapsed().as_secs_f64() * 1000.0;
    eprintln!("ibisOffice timing: read_file total: {total_ms:.1} ms (opened by position, the file is not held in memory)");
    crate::render::preload::Preload::start_for_next(&opened.presentation);
    Some(Loaded { presentation: opened.presentation, source: std::sync::Arc::new(opened.source), password: None, csv_stream: None, foreign_original: None, jtd_gallery: false, jtd_omissions: None, standard_encryption: false, editable_import: None, import_warning: opened.import_warning, structured_preview: false, xml_document_preview: false, card_evidence: None, structured_bytes: None, xml_signature_bytes: None, bom_source: None, exr_exposure: None, image_provenance: None, sensitivity_label: None, opened_from_encrypted_envelope: false, xml_view: false, rest: None })
}

/// The most of a log shown (the end of it: the lines are in time order).
const LOG_SHOWN_BYTES: usize = 2 * 1024 * 1024;

/// The text of a log file for reading: UTF-16 with a mark is decoded, else UTF-8 with the replacement character for what is not; a BOM and control characters other than the tab and
/// line ends are left out; the lines end with a line feed; past `LOG_SHOWN_BYTES` the last of it, from the start of a line.
pub(crate) fn log_text(data: &[u8]) -> String {
    let data = if data.len() > LOG_SHOWN_BYTES {
        let tail = &data[data.len() - LOG_SHOWN_BYTES..];
        tail.iter().position(|&b| b == b'\n').map_or(tail, |at| &tail[at + 1..])
    } else {
        data
    };
    let text = if data.starts_with(&[0xFF, 0xFE]) || data.starts_with(&[0xFE, 0xFF]) {
        let be = data[0] == 0xFE;
        let units: Vec<u16> = data[2..].chunks_exact(2).map(|c| if be { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) }).collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(data)).into_owned()
    };
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    text.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect()
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn read_card_evidence_bytes(path: &std::path::Path) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take((crate::card_evidence::MAX_EVIDENCE_BYTES + 1) as u64)
        .read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    Ok(bytes)
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn load_card_preview(evidence: crate::card_evidence::CardEvidencePreview) -> Result<Loaded, String> {
    let blank = ibis_formats::blank_file(ibis_formats::Kind::Document).map_err(|error| error.to_string())?;
    let opened = ibis_formats::open(blank).map_err(|error| error.to_string())?;
    let mut loaded = read_only_preview(opened, None);
    loaded.card_evidence = Some(evidence);
    Ok(loaded)
}

#[cfg(not(target_family = "wasm"))]
fn read_file_unguarded(path: &std::path::Path, password: Option<&str>, csv_encoding: ibis_formats::csv::TextEncoding) -> Result<Loaded, String> {
    timing::mark_read_start();
    if let Some(loaded) = read_big_package(path) {
        return Ok(loaded);
    }
    let read_t0 = crate::clock::Instant::now();
    if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("sorid")) {
        use crate::card_evidence::{PASSKEY_EVIDENCE_HEADER, is_evidence_file, preview};
        let bytes = read_card_evidence_bytes(path)?;
        if bytes.starts_with(PASSKEY_EVIDENCE_HEADER) {
            #[cfg(target_os = "macos")]
            {
                crate::card_evidence::passkey::binding(&bytes)?;
                return Err(NEEDS_CARD_PASSKEY.into());
            }
            #[cfg(not(target_os = "macos"))]
            return Err(crate::i18n::text("card-evidence.passkey-macos").to_string());
        }
        if !is_evidence_file(&bytes) {
            return Err(crate::i18n::text("card-evidence.invalid").to_string());
        }
        return load_card_preview(preview(&bytes, password.ok_or(NEEDS_PASSWORD)?)?);
    }
    #[cfg(any(target_os = "android", target_os = "ios", target_os = "macos"))]
    if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("cose")) {
        let bytes = read_card_evidence_bytes(path)?;
        if sorane_vc::sd_jwt_mdoc::is_cose_encrypt0(&bytes) {
            let storage_key = crate::cose_mdoc_store::load_hardware_storage_key(
                crate::cose_mdoc_store::DEFAULT_STORAGE_KEY_ALIAS,
            )?;
            return load_card_preview(crate::card_evidence::preview_from_cose_mdoc(
                &bytes,
                &storage_key,
            )?);
        }
    }
    let data = if path.extension().and_then(|ext| ext.to_str()).is_some_and(ibis_formats::pki::recognizes_extension) {
        use std::io::Read;
        let mut data = Vec::new();
        let limit = ibis_formats::pki::MAX_INPUT_BYTES;
        std::fs::File::open(path).and_then(|file| file.take(limit as u64 + 1).read_to_end(&mut data))
            .map_err(|error| error.to_string())?;
        if data.len() > limit {
            return Err(crate::i18n::text("structured-preview.pki-size").to_string());
        }
        data
    } else {
        std::fs::read(path).map_err(|e| e.to_string())?
    };
    read_file_data(path, password, csv_encoding, data, read_t0)
}

/// Validate a citation against the same snapshot passed to the editor's reader.
#[cfg(not(target_family = "wasm"))]
pub fn read_file_at_ai_citation(path: &std::path::Path, query_path: &std::path::Path) -> Result<(Loaded, u32), String> {
    if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("docx")) {
        return Err("Opening an AI citation requires a .docx document".into());
    }
    let path = path.to_owned();
    let query_path = query_path.to_owned();
    std::thread::Builder::new().name("file-read".into()).stack_size(8 * 1024 * 1024)
        .spawn(move || catch_read_panic(&path, || {
            timing::mark_read_start();
            let read_t0 = crate::clock::Instant::now();
            let data = std::fs::read(&path).map_err(|e| e.to_string())?;
            let query = std::fs::read(&query_path).map_err(|e| e.to_string())?;
            let query = serde_json::from_slice(&query).map_err(|e| e.to_string())?;
            let paragraph = ibis_formats::markdown::locate_ai_paragraph(&data, &query).map_err(|e| e.to_string())?;
            let loaded = read_file_data(&path, None, ibis_formats::csv::TextEncoding::Auto, data, read_t0)?;
            Ok((loaded, paragraph))
        }))
        .map_err(|error| error.to_string())?
        .join().map_err(|_| "File reader thread failed".to_string())?
}

#[cfg(not(target_family = "wasm"))]
fn strip_envelope_extension(path: &std::path::Path, fallback_name: Option<&str>) -> std::path::PathBuf {
    if let Some(name) = fallback_name.filter(|s| !s.is_empty() && !s.contains(['/', '\\'])) {
        return path.with_file_name(name);
    }
    if let Some(stem) = path.file_stem() {
        return path.with_file_name(stem);
    }
    path.to_path_buf()
}

#[cfg(not(target_family = "wasm"))]
fn read_file_data(
    path: &std::path::Path,
    password: Option<&str>,
    csv_encoding: ibis_formats::csv::TextEncoding,
    mut data: Vec<u8>,
    read_t0: crate::clock::Instant,
) -> Result<Loaded, String> {
    // In-memory decryption for format-agnostic age and OpenPGP password envelopes
    // (no plaintext written to disk; marks Loaded.password so the AI DLP guard stays active).
    if ibis_formats::age_crypto::is_age_encrypted(&data) {
        let Some(secret) = password else {
            return Err(NEEDS_PASSWORD.to_string());
        };
        let plaintext = ibis_formats::age_crypto::decrypt_age(&data, secret)
            .map_err(|_| WRONG_PASSWORD.to_string())?;
        let inner_path = strip_envelope_extension(path, None);
        let mut loaded = read_file_data(&inner_path, None, csv_encoding, plaintext, read_t0)?;
        loaded.password = Some(secret.to_string());
        loaded.opened_from_encrypted_envelope = true;
        return Ok(loaded);
    }
    if ibis_formats::openpgp_sym::password_envelope_version(&data).is_some() {
        let Some(pw) = password else {
            return Err(NEEDS_PASSWORD.to_string());
        };
        let (plaintext, embedded_name, _) =
            ibis_formats::openpgp_sym::decrypt_password_envelope(&data, pw)
                .map_err(|_| WRONG_PASSWORD.to_string())?;
        let inner_path = strip_envelope_extension(path, embedded_name.as_deref());
        let mut loaded = read_file_data(&inner_path, None, csv_encoding, plaintext, read_t0)?;
        loaded.password = Some(pw.to_string());
        loaded.opened_from_encrypted_envelope = true;
        return Ok(loaded);
    }

    let extension = path.extension().and_then(|ext| ext.to_str());
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    if extension.is_some_and(|ext| ext.eq_ignore_ascii_case("csv"))
        && let Some((text, needs_tree)) = linkage_csv(&data)
    {
        if needs_tree || path.with_extension("definition.json").is_file() {
            return Err(LINKAGE_CSV_NEEDS_TREE.into());
        }
        let encoding = if data.starts_with(b"\xef\xbb\xbf") {
            ibis_formats::csv::OriginalEncoding::Utf8Bom
        } else {
            ibis_formats::csv::OriginalEncoding::Utf8
        };
        ibis_formats::csv::raw_csv_record_ranges(&data, encoding, ',', 0)
            .map_err(|error| error.to_string())?;
        let font = crate::settings_dialog::csv_font();
        let workbook = ibis_formats::csv::workbook_from_literal_fields(text, "Sheet1", font.as_ref())
            .map_err(|error| error.to_string())?;
        let opened = ibis_formats::open(workbook).map_err(|error| error.to_string())?;
        return Ok(read_only_preview(opened, None));
    }
    let preview_import = PreviewImport::detect(extension, &data);
    if crate::fixed_layout::is_fixed_layout(extension, &data) {
        let opened = crate::fixed_layout::open_fixed_layout(data.into(), password)?;
        let sensitivity_label = resolve_loaded_sensitivity(
            opened
                .presentation
                .pdf_bytes
                .as_deref()
                .and_then(|pdf| ibis_formats::sensitivity::inspect_pdf_sensitivity(pdf).ok().flatten()),
            path,
        );
        return Ok(Loaded { presentation: opened.presentation, source: std::sync::Arc::new(opened.source), password: None, standard_encryption: false, editable_import: None, import_warning: opened.import_warning, csv_stream: None, foreign_original: None, jtd_gallery: false, jtd_omissions: None, structured_preview: false, xml_document_preview: false, card_evidence: None, structured_bytes: None, xml_signature_bytes: None, bom_source: None, exr_exposure: None, image_provenance: None, sensitivity_label, opened_from_encrypted_envelope: false, xml_view: false, rest: None });
    }
    let extension = path.extension().and_then(|e| e.to_str());
    if let Some((opened, exr_exposure)) = ibis_formats::production_image::open_with_exposure(extension, &data)? {
        let image_provenance = extension.and_then(|ext| crate::image_provenance::inspect(ext, &data));
        return Ok(load_production_image(opened, exr_exposure, image_provenance));
    }
    let foreign = if preview_import == Some(PreviewImport::Jtd) {
        Some(crate::foreign::ForeignFormat::Jtd)
    } else {
        crate::foreign::ForeignFormat::detect(&path.to_string_lossy(), &data)
    };
    if let Some(format) = foreign {
        let (presentation, jtd_gallery) = format.read(&data)?;
        let jtd_omissions = (format == crate::foreign::ForeignFormat::Jtd && !jtd_gallery)
            .then(|| ibis_jtd::omitted_content(&data).ok())
            .flatten();
        let blank = ibis_formats::blank_file_for_locale(ibis_formats::Kind::Document, crate::i18n::language().code()).map_err(|e| e.to_string())?;
        let source = ibis_formats::open_blank_for_import(blank).map_err(|e| e.to_string())?.source;
        crate::render::preload::Preload::start_for_next(&presentation);
        return Ok(Loaded { presentation, source: std::sync::Arc::new(source), password: None, standard_encryption: false, editable_import: None, import_warning: None, csv_stream: None, foreign_original: Some((format, data)), jtd_gallery, jtd_omissions, structured_preview: false, xml_document_preview: false, card_evidence: None, structured_bytes: None, xml_signature_bytes: None, bom_source: None, exr_exposure: None, image_provenance: None, sensitivity_label: None, opened_from_encrypted_envelope: false, xml_view: false, rest: None });
    }
    if crate::fixed_layout::is_fixed_layout(path.extension().and_then(|e| e.to_str()), &data) {
        let opened = crate::fixed_layout::open_fixed_layout(data.into(), password)?;
        return Ok(Loaded { presentation: opened.presentation, source: std::sync::Arc::new(opened.source), password: None, standard_encryption: false, editable_import: None, import_warning: None, csv_stream: None, foreign_original: None, jtd_gallery: false, jtd_omissions: None, structured_preview: false, xml_document_preview: false, card_evidence: None, structured_bytes: None, xml_signature_bytes: None, bom_source: None, exr_exposure: None, image_provenance: None, sensitivity_label: None, opened_from_encrypted_envelope: false, xml_view: false, rest: None });
    }
    let standard_encryption = ibis_formats::ibis_ooxml::encryption::is_standard_encrypted(&data);
    let read_fs_ms = read_t0.elapsed().as_secs_f64() * 1000.0;
    timing::mark("read");
    let mut used = None;
    // An encrypted Word 97-2003 document is read as the .docx `decrypt` makes of it (its extension no longer tells what it is).
    let was_word_97 = ibis_formats::is_encrypted_word_97(&data);
    if ibis_formats::is_encrypted(&data) {
        let Some(password) = password else { return Err(NEEDS_PASSWORD.to_string()) };
        data = ibis_formats::decrypt(&data, password).map_err(|e| if e == ibis_formats::DecryptError::WrongPassword { WRONG_PASSWORD.to_string() } else { e.to_string() })?;
        used = Some(password.to_string());
    }
    let file_name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
    let sensitivity_label = resolve_loaded_sensitivity(
        ibis_formats::sensitivity::inspect_bytes_sensitivity(&data, Some(&file_name)),
        path,
    );
    let xml_signature_bytes = ibis_formats::xml_signature::has_xml_or_egov_signatures(&data)
        .then(|| std::sync::Arc::new(data.clone()));
    let open_t0 = crate::clock::Instant::now();
    // An old binary file (.xls, .ppt, .doc): read by its content, not by its extension.
    let is_legacy_binary = ibis_formats::is_legacy_binary(&data) || was_word_97;
    let mut opened_import = None;
    let mut bom_source = None;
    let named_table = extension.is_some_and(ibis_formats::Kind::is_text_table_extension);
    let ui_locale = crate::i18n::language().code();
    let common = ibis_calc::eval::convert::with_opening_file(Some(path.to_string_lossy().into_owned()), || {
        if was_word_97 || named_table {
            return Ok(None);
        }
        if extension.is_some_and(|ext| ext.eq_ignore_ascii_case("log")) {
            let data = log_text(&data);
            let opened = ibis_formats::docx_convert::import_docx_format_for_locale(
                data.as_bytes(),
                ibis_formats::docx_convert::DocxConvertFormat::Txt,
                ui_locale,
            )
            .map_err(|error| error.to_string())?;
            return Ok(Some(CommonOpen::Standard { opened, editable_import: None, bom_format: None, is_law: false }));
        }
        open_document_bytes_with_password(&file_name, path.parent(), &data, password)
    }).map_err(|e| {
        note_open_failed(path);
        e
    })?;
    let mut structured_bytes = None;
    let (opened, csv_stream) = match common {
        Some(CommonOpen::XmlDocumentPreview(opened)) => {
            let mut loaded = read_only_preview(opened, Some(std::sync::Arc::new(data)));
            loaded.xml_document_preview = true;
            loaded.xml_signature_bytes = xml_signature_bytes;
            loaded.sensitivity_label = sensitivity_label;
            return Ok(loaded);
        }
        Some(CommonOpen::PkiPreview(opened)) => return Ok(read_only_preview(opened, None)),
        Some(CommonOpen::StructuredPreview(opened)) => {
            let mut loaded = read_only_preview(opened, Some(std::sync::Arc::new(data)));
            loaded.xml_signature_bytes = xml_signature_bytes;
            loaded.sensitivity_label = sensitivity_label;
            return Ok(loaded);
        }
        Some(CommonOpen::Standard { opened, editable_import, bom_format, .. }) => {
            opened_import = editable_import;
            let is_md = extension.is_some_and(|e| {
                e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown")
            });
            if bom_format.is_some() || is_md {
                structured_bytes = Some(std::sync::Arc::new(data.clone()));
            }
            if bom_format == Some(ibis_formats::sbom_review::ReportFormat::CycloneDx) {
                use sha2::{Digest, Sha256};
                bom_source = Some(BomSource {
                    path: path.to_owned(),
                    digest: Sha256::digest(&data).into(),
                    has_crypto_assets: ibis_formats::sbom_review::is_cbom_inventory(&opened.presentation),
                });
            }
            (opened, None)
        }
        None => {
            // K0189 D5-B / T8: refuse files outside the openable/converted list unless recognized by binary/DPC/UKE content.
            let known_ext = extension.is_some_and(ibis_formats::document_types::is_known_openable_or_aux);
            let known_content = is_legacy_binary || ibis_formats::dpc::is_dpc_ef(&data) || ibis_formats::uke::is_uke(&data);
            if !known_ext && !known_content {
                note_open_failed(path);
                return Err(crate::fixed_layout::UNSUPPORTED_FORMAT_ERROR.to_string());
            }
            // The volatile cells calculated again on open (CELL("filename") among them) need the file's path.
            ibis_calc::eval::convert::with_opening_file(Some(path.to_string_lossy().into_owned()), || {
                let font = crate::settings_dialog::csv_font();
                if named_table {
                    ibis_formats::open_progressive_table_with_encoding(data, 100_000, font.as_ref(), csv_encoding)
                } else {
                    ibis_formats::open_progressive_with_options(data, 100_000, font.as_ref(), csv_encoding)
                }
            })
            .map_err(|e| {
                note_open_failed(path);
                e.to_string()
            })?
        }
    };
    for (_, driver) in crate::format::drivers() {
        driver.note_opened(path);
    }
    let is_format_preview = opened.source.is_format_preview();
    let mut opened = opened;
    opened.presentation.opened_from_legacy = is_legacy_binary;
    let open_ms = open_t0.elapsed().as_secs_f64() * 1000.0;
    timing::mark("parsed");
    let total_file_ms = read_t0.elapsed().as_secs_f64() * 1000.0;
    eprintln!("ibisOffice timing: read_file total: {total_file_ms:.1} ms (fs::read: {read_fs_ms:.1} ms, open: {open_ms:.1} ms)");
    crate::render::preload::Preload::start_for_next(&opened.presentation);
    Ok(Loaded { presentation: opened.presentation, source: std::sync::Arc::new(opened.source), password: used, csv_stream, standard_encryption, editable_import: opened_import, import_warning: opened.import_warning, foreign_original: None, jtd_gallery: false, jtd_omissions: None, structured_preview: is_format_preview, xml_document_preview: false, card_evidence: None, structured_bytes, xml_signature_bytes, bom_source, exr_exposure: None, image_provenance: None, sensitivity_label, opened_from_encrypted_envelope: false, xml_view: false, rest: None })
}

/// Resolve a document's detected sensitivity label against any workspace/project
/// `.sorane/classification-tags.yaml` taxonomy discovered upward from `path`.
#[cfg(not(target_family = "wasm"))]
fn resolve_loaded_sensitivity(
    label: Option<ibis_formats::sensitivity::SensitivityLabel>,
    path: &std::path::Path,
) -> Option<ibis_formats::sensitivity::SensitivityLabel> {
    let mut lbl = label?;
    let taxonomy = ibis_formats::sensitivity::ClassificationTaxonomy::resolve_for_dir(
        path.parent(),
        lbl.profile.as_deref(),
    );
    lbl.resolve_with_taxonomy(&taxonomy);
    Some(lbl)
}

/// Tell every format that the file at `path` could not be parsed (in the order of their registration, as they were told
/// before the shell was a crate of its own: the workbook's, then the document's).
#[cfg(not(target_family = "wasm"))]
fn note_open_failed(path: &std::path::Path) {
    for (_, driver) in crate::format::drivers() {
        driver.note_open_failed(path);
    }
}

/// Let the queries of a workbook read the files their sources name (`Excel.Workbook(File.Contents(path))`): the model has no file reader of
/// its own, so it is given this one (the app's, which reads every format). Called once at start; the browser reads no files.
#[cfg(not(target_family = "wasm"))]
pub fn register_query_workbook_loader() {
    ibis_doc_model::query::set_workbook_loader(|path| read_file(std::path::Path::new(path)).map(|loaded| loaded.presentation));
}

#[cfg(all(test, not(target_family = "wasm")))]
mod classification_taxonomy_tests {
    #[test]
    fn read_file_resolves_workspace_classification_taxonomy_for_custom_tags() {
        let dir = tempfile::tempdir().unwrap();
        let sorane_dir = dir.path().join(".sorane");
        std::fs::create_dir_all(&sorane_dir).unwrap();
        std::fs::write(
            sorane_dir.join("classification-tags.yaml"),
            r##"
schema: sorane.classification.taxonomy.v1
profile: custom-org
extends:
  - nco-gov
tags:
  - id: custom.board_only
    label: 役員会限定
    aliases: ["EXEC-ONLY"]
    category: confidentiality
    sensitivity_level: restricted
    badge_bg: "#7F1D1D"
    filename_prefix: "【役員】"
    policy:
      block_external_ai: true
      require_encryption: true
      recommend_signature: true
"##,
        )
        .unwrap();

        let sub = dir.path().join("notes");
        std::fs::create_dir_all(&sub).unwrap();
        let md_path = sub.join("memo.md");
        std::fs::write(
            &md_path,
            "---\nclassification_tags: [EXEC-ONLY]\n---\n\n# Board Memo\n",
        )
        .unwrap();

        let loaded = super::read_file(&md_path).expect("read markdown");
        let lbl = loaded.sensitivity_label.expect("resolved sensitivity label");
        assert_eq!(lbl.level, ibis_formats::sensitivity::SensitivityLevel::Restricted);
        assert!(lbl.requires_dlp_guard());
        let pol = lbl.effective_policy.as_ref().expect("effective policy");
        assert!(pol.block_external_ai);
        assert!(pol.require_encryption);
        assert!(pol.recommend_signature);
        assert_eq!(
            lbl.suggested_filename("memo.md").as_deref(),
            Some("【役員】memo.md")
        );
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod hancom_tests {
    #[test]
    fn a_hwpx_file_opens_as_a_word_document() {
        let package = r#"<package xmlns="http://www.idpf.org/2007/opf/"><manifest><item id="a" href="section0.xml"/></manifest><spine><itemref idref="a"/></spine></package>"#;
        let section = r#"<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section" xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph"><hp:p><hp:run><hp:t>신청서</hp:t></hp:run></hp:p></hs:sec>"#;
        let mut writer = ibis_formats::ibis_ooxml::zip::Writer::new();
        for (name, data) in [("mimetype", b"application/hwp+zip".as_slice()), ("Contents/content.hpf", package.as_bytes()), ("Contents/section0.xml", section.as_bytes())] {
            writer.add(name, Default::default(), data).unwrap();
        }
        let path = std::env::temp_dir().join(format!("ibis-hancom-{}.hwpx", std::process::id()));
        std::fs::write(&path, writer.finish().unwrap()).unwrap();
        let loaded = super::read_file(&path);
        std::fs::remove_file(&path).unwrap();
        let loaded = loaded.unwrap();
        assert_eq!(ibis_formats::Kind::of(&loaded.presentation), ibis_formats::Kind::Document);
        let flow = loaded.presentation.flow.as_ref().unwrap();
        assert!(matches!(&flow.body[0], ibis_doc_model::Block::Paragraph(p) if p.text() == "신청서"));
    }
}

#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
pub(crate) fn static_triage_warning(data: &[u8], extension: Option<&str>) -> Option<String> {
    let ext = extension?.to_ascii_lowercase();
    let report = match ext.as_str() {
        "docx" | "xlsx" | "pptx" | "docm" | "xlsm" | "pptm" => {
            ibis_formats::static_triage::triage_ooxml_bytes(data).ok()?
        }
        "pdf" => ibis_formats::static_triage::triage_pdf_bytes(data),
        "csv" => ibis_formats::static_triage::triage_csv_bytes(data),
        _ => return None,
    };
    let risky: Vec<_> = report
        .signals
        .iter()
        .filter(|s| {
            matches!(
                s.severity,
                ibis_formats::static_triage::TriageSeverity::High
                    | ibis_formats::static_triage::TriageSeverity::Medium
            )
        })
        .collect();
    if risky.is_empty() {
        return None;
    }
    let first = &risky[0];
    Some(crate::i18n::format(
        "editor.static-triage-warning",
        &[
            ("count", &risky.len().to_string()),
            ("first", &format!("{}: {}", first.category, first.detail)),
        ],
    ))
}

#[cfg(all(test, not(target_family = "wasm")))]
mod sbom_tests {
    #[test]
    fn osv_and_cyclonedx_json_open_as_editable_workbooks() {
        for (name, refreshable) in [("old.osv.json", true), ("old.cdx.json", false)] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/fixtures/sbom-review").join(name);
            let loaded = super::read_file(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(ibis_formats::Kind::of(&loaded.presentation), ibis_formats::Kind::Workbook, "{name}");
            assert_eq!(ibis_formats::sbom_review::can_refresh(&loaded.presentation), refreshable, "{name}");
        }
        // Another JSON file is read as it was.
        let path = std::env::temp_dir().join(format!("ibis-plain-{}.json", std::process::id()));
        std::fs::write(&path, br#"{"hello":"world"}"#).unwrap();
        let loaded = super::read_file(&path);
        std::fs::remove_file(&path).unwrap();
        assert!(loaded.is_ok_and(|l| ibis_formats::sbom_review::can_refresh(&l.presentation) == false));
    }
}

#[cfg(test)]
mod log_text_tests {
    use super::log_text;

    /// K0125: a log is text for reading.
    #[test]
    fn a_log_is_read_as_lines_of_text() {
        assert_eq!(log_text(b"\xEF\xBB\xBFone\r\ntwo\rthree\nfo\0ur\n"), "one\ntwo\nthree\nfour\n");
        assert_eq!(log_text(b"ba\xFFd"), "ba\u{FFFD}d");
        assert_eq!(log_text(&[0xFF, 0xFE, b'a', 0, b'\n', 0]), "a\n");
        // Past 2 MiB: the end of it, from the start of a line; a single line has no start to find and shows its end.
        let line = "2026-11-30 13:00:00 info a line\n";
        let big = line.repeat(5 * 1024 * 1024 / line.len());
        let shown = log_text(big.as_bytes());
        assert!(shown.len() <= 2 * 1024 * 1024 && shown.len() > 2 * 1024 * 1024 - line.len() * 2 && shown.starts_with("2026-11-30"));
        assert_eq!(log_text("x".repeat(5 * 1024 * 1024).as_bytes()).len(), 2 * 1024 * 1024);
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod openpgp_password_tests {
    #[test]
    fn opens_gnupg_password_document_through_the_file_reader() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("envelope.asc");
        std::fs::write(
            &path,
            include_bytes!("../../../test/fixtures/openpgp/gnupg-password.asc"),
        ).unwrap();
        assert_eq!(super::read_file(&path).err().as_deref(), Some(super::NEEDS_PASSWORD));
        assert_eq!(
            super::read_file_with(&path, Some("wrong")).err().as_deref(),
            Some(super::WRONG_PASSWORD),
        );
        let loaded = super::read_file_with(&path, Some("test-password")).unwrap();
        assert!(loaded.opened_from_encrypted_envelope);
        let flow = loaded.presentation.flow.as_ref().unwrap();
        assert!(matches!(&flow.body[0], ibis_doc_model::Block::Paragraph(p) if p.text() == "GnuPG password fixture"));
    }
}
