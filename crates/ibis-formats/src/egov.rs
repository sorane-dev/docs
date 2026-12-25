// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for Japanese e-Gov electronic filing application XMLs,
//! official document ZIPs (`XML + XSL + XMLDSig`), and Japan Pension Service
//! XML notification packages.

use std::fmt::Write;

use sorane_gov_xml::GovDocument;

use crate::format_util::{SvgCanvas, escape_xml};
use crate::{Error, Opened};

const MAX_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;
const MAX_XML_BYTES: usize = 16 * 1024 * 1024;

/// Returns `true` if `data` is an e-Gov / Japan Pension Service XML document.
pub fn is_egov_xml(data: &[u8]) -> bool {
    !data.is_empty()
        && data.len() <= MAX_XML_BYTES
        && sorane_gov_xml::formats::egov::is_egov_xml(data)
}

/// Returns `true` if any top-level archive entry identifies a non-official container
/// (OOXML/XPS/VSDX/MDBX, ODF/EPUB/HWPX/IDML, OFD, EDINET, or corrupted OOXML missing `[Content_Types].xml`).
fn has_excluded_container_entry(names: &[String]) -> bool {
    names.iter().any(|name| {
        let lower = name.replace('\\', "/").to_ascii_lowercase();
        matches!(
            lower.trim_start_matches('/'),
            "[content_types].xml"
                | "mimetype"
                | "ofd.xml"
                | "meta-inf/container.xml"
                | "_rels/.rels"
                | "word/document.xml"
                | "xl/workbook.xml"
                | "ppt/presentation.xml"
                | "xbrl/publicdoc/manifest_publicdoc.xml"
        )
    })
}

fn is_excluded_container_zip(archive: &sorane_gov_xml::zip::ZipArchive<'_>) -> bool {
    let names = archive.names();
    has_excluded_container_entry(&names)
}

fn is_configuration_xml(basename: &str) -> bool {
    let lower = basename.to_ascii_lowercase();
    basename.starts_with("kousei")
        && lower
            .strip_prefix("kousei")
            .and_then(|suffix| suffix.strip_suffix(".xml"))
            .is_some_and(|stamp| {
                stamp.is_empty() || (stamp.len() == 17 && stamp.bytes().all(|b| b.is_ascii_digit()))
            })
}

fn may_be_issued_egov_xml(bytes: &[u8]) -> bool {
    if !sorane_gov_xml::looks_like_xml(bytes) {
        return false;
    }
    let head = sorane_gov_xml::sniff_head(bytes, 8192);
    head.match_indices("<DOC").any(|(i, _)| {
        head.as_bytes()
            .get(i + 4)
            .is_some_and(|byte| byte.is_ascii_whitespace() || matches!(byte, b'>' | b'/'))
    })
}

fn is_inspectable_xml_path(lower: &str) -> bool {
    lower.ends_with(".xml")
        || lower.ends_with(".xtx")
        || lower.ends_with(".xbrl")
        || lower.ends_with(".gml")
        || lower.ends_with(".landxml")
        || lower.ends_with(".kml")
}

/// Returns `true` if `data` is an e-Gov official document ZIP (`XML + XSL`, issued `<DOC>`/`kousei*.xml`,
/// or non-excluded ZIP carrying known Japanese public-document XML such as e-Tax/eLTAX, Myna medical expense,
/// JPO, PMDA, or e-Gov law).
pub fn is_egov_zip(data: &[u8]) -> bool {
    if !data.starts_with(b"PK\x03\x04") || data.len() > MAX_ARCHIVE_BYTES {
        return false;
    }
    let Ok(archive) = sorane_gov_xml::zip::ZipArchive::open(data) else {
        return false;
    };
    if is_excluded_container_zip(&archive) {
        return false;
    }
    if sorane_gov_xml::formats::egov::is_egov_zip(data) {
        return true;
    }
    let Ok(expanded) = archive.expand_nested_zips(1) else {
        return false;
    };
    expanded.iter().any(|(path, bytes)| {
        let basename = path.rsplit('/').next().unwrap_or(path.as_str());
        if is_configuration_xml(basename) {
            return true;
        }
        let lower = path.to_ascii_lowercase();
        (lower.ends_with(".xml") || lower.ends_with(".xtx"))
            && (may_be_issued_egov_xml(bytes)
                || sorane_gov_xml::formats::etax::is_etax_xml(bytes)
                || sorane_gov_xml::formats::etax::is_eltax_xml(bytes)
                || sorane_gov_xml::formats::myna::is_medical_expense_xml(bytes)
                || sorane_gov_xml::formats::jpo::is_jpo_xml(bytes)
                || sorane_gov_xml::formats::pmda_packins::is_pmda_packins_xml(bytes)
                || sorane_gov_xml::formats::egov_law::is_egov_law_xml(bytes))
    })
}

/// Returns `true` if `data` is a non-excluded ZIP archive containing at least one
/// inspectable XML payload (matching `soraneMark`'s public-document viewer scope).
/// Intended as a low-priority fallback after all specialist ZIP formats.
pub fn is_official_xml_package_zip(data: &[u8]) -> bool {
    if !data.starts_with(b"PK\x03\x04") || data.len() > MAX_ARCHIVE_BYTES {
        return false;
    }
    let Ok(archive) = sorane_gov_xml::zip::ZipArchive::open(data) else {
        return false;
    };
    if is_excluded_container_zip(&archive) {
        return false;
    }
    let Ok(expanded) = archive.expand_nested_zips(1) else {
        return false;
    };
    expanded.iter().any(|(path, bytes)| {
        let lower = path.to_ascii_lowercase();
        is_inspectable_xml_path(&lower) && sorane_gov_xml::looks_like_xml(bytes)
    })
}

fn has_xml_or_xtx_name(names: &[String]) -> bool {
    names.iter().any(|name| {
        let lower = name.to_ascii_lowercase();
        lower.ends_with(".xml") || lower.ends_with(".xtx")
    })
}

/// Fallback preview handler for non-OPC XML document ZIPs, surfacing size/unsupported
/// ZIP errors explicitly instead of letting them fall through to the OPC `[Content_Types].xml` error.
pub fn preview_official_xml_package_zip(
    data: &[u8],
) -> Result<Option<(String, Option<String>)>, Error> {
    if !data.starts_with(b"PK\x03\x04") {
        return Ok(None);
    }
    if data.len() > MAX_ARCHIVE_BYTES {
        if let Ok(archive) = crate::zip::Archive::new(data) {
            let names = archive.names();
            if !has_excluded_container_entry(&names) && has_xml_or_xtx_name(&names) {
                return Err(Error::new("e-Gov ZIP archive exceeds maximum allowed size"));
            }
        }
        return Ok(None);
    }
    match sorane_gov_xml::zip::ZipArchive::open(data) {
        Ok(archive) => {
            if is_excluded_container_zip(&archive) {
                return Ok(None);
            }
            match archive.expand_nested_zips(1) {
                Ok(expanded) => {
                    if expanded.iter().any(|(path, bytes)| {
                        let lower = path.to_ascii_lowercase();
                        is_inspectable_xml_path(&lower) && sorane_gov_xml::looks_like_xml(bytes)
                    }) {
                        Ok(Some((to_markdown(data)?, to_svg(data).ok())))
                    } else {
                        Ok(None)
                    }
                }
                Err(err) => {
                    let names = archive.names();
                    let has_xml_or_zip = names.iter().any(|name| {
                        let lower = name.to_ascii_lowercase();
                        lower.ends_with(".xml")
                            || lower.ends_with(".xtx")
                            || lower.ends_with(".zip")
                    });
                    if has_xml_or_zip {
                        Err(Error::new(err.to_string()))
                    } else {
                        Ok(None)
                    }
                }
            }
        }
        Err(err) => {
            if matches!(
                err,
                sorane_gov_xml::GovXmlError::SizeLimit(_)
                    | sorane_gov_xml::GovXmlError::Unsupported(_)
            ) && let Ok(archive) = crate::zip::Archive::new(data)
            {
                let names = archive.names();
                if !has_excluded_container_entry(&names) && has_xml_or_xtx_name(&names) {
                    return Err(Error::new(err.to_string()));
                }
            }
            Ok(None)
        }
    }
}

fn inspect_egov(data: &[u8]) -> Result<(GovDocument, bool), Error> {
    let is_zip = data.starts_with(b"PK\x03\x04");
    if is_zip {
        if data.len() > MAX_ARCHIVE_BYTES {
            return Err(Error::new("e-Gov ZIP archive exceeds maximum allowed size"));
        }
        let doc = sorane_gov_xml::formats::egov::inspect_zip(data)
            .map_err(|e| Error::new(e.to_string()))?;
        Ok((doc, true))
    } else {
        if data.len() > MAX_XML_BYTES {
            return Err(Error::new("e-Gov XML document exceeds maximum allowed size"));
        }
        let doc = sorane_gov_xml::formats::egov::inspect_xml(data)
            .map_err(|e| Error::new(e.to_string()))?;
        Ok((doc, false))
    }
}

/// Convert an e-Gov XML or official document ZIP (`XML + XSL`) into Markdown.
pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let (doc, is_zip) = inspect_egov(data)?;
    let mut md = doc.to_markdown();
    if (is_zip || !doc.signatures.is_empty())
        && let Ok(official) = crate::xml_signature::verify_official_document_signatures(
            data,
            &crate::xml_signature::OfflineTrustPolicy::default(),
            1,
        )
    {
        crate::xml_signature::append_official_signature_markdown(&mut md, &official);
    }
    Ok(md)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut iter = s.chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

fn field_leaf(path: &str) -> &str {
    path.rsplit(['/', ':']).next().unwrap_or(path)
}

fn render_doc_form_svg(
    data: &[u8],
    doc: &GovDocument,
    source_name: Option<&str>,
    zip_stats: Option<(usize, usize)>,
) -> String {
    let find_meta = |names: &[&str]| -> Option<String> {
        for wanted in names {
            if let Some(kv) = doc.metadata.iter().find(|kv| kv.label == *wanted) {
                return Some(kv.value.clone());
            }
            if let Some(field) = doc.fields.iter().find(|f| field_leaf(&f.path) == *wanted) {
                return Some(field.value.clone());
            }
        }
        None
    };

    let form_title = find_meta(&["通知書名称", "手続名称", "申請書様式名称", "件名"])
        .unwrap_or_else(|| doc.title.clone());
    let agency = find_meta(&["発行機関", "提出先行政機関"]);
    let arrival_no = find_meta(&["到達番号", "受付番号"]);
    let arrival_dt = find_meta(&["到達日時", "作成日"]);
    let recipient = find_meta(&["宛名", "事業所名称"]);

    let official = if !doc.signatures.is_empty() {
        crate::xml_signature::verify_official_document_signatures(
            data,
            &crate::xml_signature::OfflineTrustPolicy::default(),
            1,
        )
        .ok()
    } else {
        None
    };

    let (badge_bg, badge_fg, badge_text) = if doc.signatures.is_empty() {
        ("#475569", "#f8fafc", "XML署名なし".to_string())
    } else if official.as_ref().is_some_and(|r| r.any_mismatch()) {
        ("#dc2626", "#ffffff", "XML署名: 不一致".to_string())
    } else if official.as_ref().is_some_and(|r| r.all_integrity_match()) {
        let ca_hint = doc
            .signatures
            .iter()
            .find_map(|s| s.x509_cert.as_ref()?.authority_hint.as_deref())
            .map(|ca| {
                if ca.starts_with("GPKI") {
                    "GPKI"
                } else if ca.starts_with("JPKI") {
                    "JPKI"
                } else if ca.starts_with("LGPKI") {
                    "LGPKI"
                } else {
                    "PKI"
                }
            });
        let label = match ca_hint {
            Some(ca) => format!("XML署名: 一致 ({ca})"),
            None => format!("XML署名: 一致 ({}件)", doc.signatures.len()),
        };
        ("#15803d", "#ffffff", label)
    } else {
        (
            "#b45309",
            "#ffffff",
            format!("XML署名あり ({}件・要確認)", doc.signatures.len()),
        )
    };

    let visible_fields: Vec<(&str, &str)> = doc
        .fields
        .iter()
        .take(16)
        .map(|f| {
            let display_path = if zip_stats.is_some() {
                f.path.split_once(':').map(|(_, rest)| rest).unwrap_or(&f.path)
            } else {
                &f.path
            };
            (display_path, f.value.as_str())
        })
        .collect();
    let rows = visible_fields.len().max(1);
    let width = 800.0;
    let table_top = 188.0;
    let row_h = 28.0;
    let footer_h = 44.0;
    let height = (table_top + rows as f64 * row_h + footer_h).max(320.0);

    let header_title = source_name
        .map(|n| format!("e-Gov 電子公文書 / 申請書 ({n})"))
        .unwrap_or_else(|| "e-Gov 電子公文書 / 申請書".to_string());
    let mut canvas = SvgCanvas::new(width, height, "#f8fafc")
        .with_header(&truncate_chars(&header_title, 56), 40.0, "#0f172a");

    let body = canvas.body_mut();
    // Signature status badge in header
    let _ = writeln!(
        body,
        "<rect x=\"596\" y=\"8\" width=\"188\" height=\"24\" rx=\"12\" fill=\"{badge_bg}\"/>\n\
         <text x=\"690\" y=\"24\" text-anchor=\"middle\" fill=\"{badge_fg}\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\">{}</text>",
        escape_xml(&badge_text)
    );

    // Form summary card
    let _ = writeln!(
        body,
        "<rect x=\"20\" y=\"54\" width=\"760\" height=\"116\" rx=\"6\" fill=\"#ffffff\" stroke=\"#cbd5e1\" stroke-width=\"1\"/>"
    );
    let _ = writeln!(
        body,
        "<text x=\"36\" y=\"80\" fill=\"#0f172a\" font-family=\"sans-serif\" font-size=\"16\" font-weight=\"bold\">{}</text>",
        escape_xml(&truncate_chars(&form_title, 44))
    );

    let meta_left_1 = format!("機関: {}", agency.as_deref().unwrap_or("-"));
    let meta_left_2 = format!("宛名・事業所: {}", recipient.as_deref().unwrap_or("-"));
    let meta_right_1 = format!("到達/受付番号: {}", arrival_no.as_deref().unwrap_or("-"));
    let meta_right_2 = format!("日時/作成日: {}", arrival_dt.as_deref().unwrap_or("-"));
    let _ = writeln!(
        body,
        "<text x=\"36\" y=\"106\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>",
        escape_xml(&truncate_chars(&meta_left_1, 34))
    );
    let _ = writeln!(
        body,
        "<text x=\"36\" y=\"128\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>",
        escape_xml(&truncate_chars(&meta_left_2, 34))
    );
    let _ = writeln!(
        body,
        "<text x=\"420\" y=\"106\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>",
        escape_xml(&truncate_chars(&meta_right_1, 32))
    );
    let _ = writeln!(
        body,
        "<text x=\"420\" y=\"128\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>",
        escape_xml(&truncate_chars(&meta_right_2, 32))
    );

    let sub_info = match (zip_stats, doc.stylesheet_href.as_deref()) {
        (Some((files, xsls)), Some(xsl)) => {
            format!("ZIP同梱: {files}件 (XSL {xsls}件) / 参照XSL: {xsl}")
        }
        (Some((files, xsls)), None) => format!("ZIP同梱: {files}件 (XSL {xsls}件)"),
        (None, Some(xsl)) => format!("参照XSL: {xsl} / 抽出項目: {}件", doc.fields.len()),
        (None, None) => format!(
            "ルート: <{}> / 抽出項目: {}件",
            doc.root_element,
            doc.fields.len()
        ),
    };
    let _ = writeln!(
        body,
        "<text x=\"36\" y=\"154\" fill=\"#64748b\" font-family=\"sans-serif\" font-size=\"11\">{}</text>",
        escape_xml(&truncate_chars(&sub_info, 72))
    );

    // Table header
    let _ = writeln!(
        body,
        "<rect x=\"20\" y=\"{table_top:.0}\" width=\"760\" height=\"26\" fill=\"#e2e8f0\"/>\n\
         <text x=\"32\" y=\"{:.0}\" fill=\"#1e293b\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\">項目パス</text>\n\
         <text x=\"320\" y=\"{:.0}\" fill=\"#1e293b\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\">記載値</text>",
        table_top + 17.0,
        table_top + 17.0
    );

    if visible_fields.is_empty() {
        let y = table_top + 26.0;
        let _ = writeln!(
            body,
            "<rect x=\"20\" y=\"{y:.0}\" width=\"760\" height=\"{row_h:.0}\" fill=\"#ffffff\" stroke=\"#e2e8f0\" stroke-width=\"1\"/>\n\
             <text x=\"32\" y=\"{:.0}\" fill=\"#64748b\" font-family=\"sans-serif\" font-size=\"11\">(表示可能な記載項目がありません)</text>",
            y + 18.0
        );
    } else {
        for (idx, (path, val)) in visible_fields.iter().enumerate() {
            let y = table_top + 26.0 + idx as f64 * row_h;
            let fill = if idx % 2 == 0 { "#ffffff" } else { "#f8fafc" };
            let _ = writeln!(
                body,
                "<rect x=\"20\" y=\"{y:.0}\" width=\"760\" height=\"{row_h:.0}\" fill=\"{fill}\" stroke=\"#e2e8f0\" stroke-width=\"1\"/>\n\
                 <text x=\"32\" y=\"{:.0}\" fill=\"#475569\" font-family=\"monospace\" font-size=\"11\">{}</text>\n\
                 <text x=\"320\" y=\"{:.0}\" fill=\"#0f172a\" font-family=\"sans-serif\" font-size=\"11\">{}</text>",
                y + 18.0,
                escape_xml(&truncate_chars(path, 34)),
                y + 18.0,
                escape_xml(&truncate_chars(val, 42))
            );
        }
    }

    canvas.finish()
}

/// Render an e-Gov XML or official document ZIP (`XML + XSL`) as a form-layout SVG preview.
pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    let (doc, is_zip) = inspect_egov(data)?;
    if is_zip {
        let total_files = doc.package_entries.len();
        let xsl_count = doc
            .package_entries
            .iter()
            .filter(|e| e.kind_hint == "xsl")
            .count();
        let source_name = doc
            .package_entries
            .iter()
            .find(|e| e.kind_hint == "xml")
            .map(|e| e.path.as_str());
        Ok(render_doc_form_svg(
            data,
            &doc,
            source_name,
            Some((total_files, xsl_count)),
        ))
    } else {
        Ok(render_doc_form_svg(data, &doc, None, None))
    }
}

pub fn open(data: &[u8]) -> Result<Opened, Error> {
    let md = to_markdown(data)?;
    crate::markdown::open_markdown(md.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_and_extracts_egov_xml() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<?xml-stylesheet type="text/xsl" href="notice.xsl"?>
<公文書>
  <到達番号>2026120100001234</到達番号>
  <手続名称>算定基礎届</手続名称>
  <発行機関>日本年金機構</発行機関>
  <事業所名称>テスト株式会社</事業所名称>
</公文書>"#
        .as_bytes();
        assert!(is_egov_xml(xml));
        let md = to_markdown(xml).unwrap();
        assert!(md.contains("2026120100001234"));
        assert!(md.contains("算定基礎届"));
        assert!(md.contains("notice.xsl"));
    }

    #[test]
    fn detects_and_extracts_egov_official_zip() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<申請データ>
  <申請書様式名称>雇用保険被保険者資格取得届</申請書様式名称>
  <受付番号>9876543210</受付番号>
</申請データ>"#
        .as_bytes();
        let xsl = br#"<?xml version="1.0" encoding="UTF-8"?>
<xsl:stylesheet version="1.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:template match="/"><html><body/></html></xsl:template>
</xsl:stylesheet>"#;
        let mut writer = ibis_ooxml::zip::Writer::new();
        writer
            .add("koubunsho.xml", ibis_ooxml::zip::EntryMeta::new(), xml)
            .unwrap();
        writer
            .add("koubunsho.xsl", ibis_ooxml::zip::EntryMeta::new(), xsl)
            .unwrap();
        let zip = writer.finish().unwrap();

        assert!(is_egov_zip(&zip));
        let md = to_markdown(&zip).unwrap();
        assert!(md.contains("koubunsho.xml"));
        assert!(md.contains("koubunsho.xsl"));
        assert!(md.contains("雇用保険被保険者資格取得届"));
        assert!(md.contains("テンプレート数"));

        let svg = to_svg(&zip).unwrap();
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("雇用保険被保険者資格取得届"));
        assert!(svg.contains("XML署名なし"));
        assert!(svg.contains("ZIP同梱: 2件 (XSL 1件)"));
    }

    #[test]
    fn renders_egov_xml_svg_with_agency_and_fields() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<公文書>
  <通知書名称>決定通知書</通知書名称>
  <発行機関>日本年金機構</発行機関>
  <到達番号>2026120100009999</到達番号>
  <事業所名称>そらね株式会社</事業所名称>
</公文書>"#
            .as_bytes();
        let svg = to_svg(xml).unwrap();
        assert!(svg.contains("決定通知書"));
        assert!(svg.contains("日本年金機構"));
        assert!(svg.contains("2026120100009999"));
        assert!(svg.contains("そらね株式会社"));
    }

    fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = ibis_ooxml::zip::Writer::new();
        for (name, body) in entries {
            writer
                .add(name, ibis_ooxml::zip::EntryMeta::new(), body)
                .unwrap();
        }
        writer.finish().unwrap()
    }

    #[test]
    fn opens_xsl_less_egov_issued_application_and_nested_zips() {
        let doc_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<DOC>
  <DATA><Notice>Issued Record</Notice></DATA>
  <Signature xmlns="http://www.w3.org/2000/09/xmldsig#"/>
</DOC>"#;
        let issued_zip = make_zip(&[("issued.xml", doc_xml), ("attach.pdf", b"%PDF-1.4\n")]);
        assert!(is_egov_zip(&issued_zip));
        assert!(crate::format_registry::is_extractable_zip(&issued_zip));
        let opened = crate::open(issued_zip.clone()).expect("open issued e-Gov ZIP");
        assert!(opened.source.is_format_preview());
        let extracted = crate::extract::extract_to_markdown(Some("zip"), &issued_zip).unwrap();
        assert_eq!(extracted.format, "egov-zip");
        assert!(extracted.markdown.contains("issued.xml"));

        let kousei_xml = br#"<?xml version="1.0" encoding="UTF-8"?><DATA><Item>1</Item></DATA>"#;
        let app_zip = make_zip(&[("kousei.xml", kousei_xml), ("form.pdf", b"%PDF-1.4\n")]);
        assert!(is_egov_zip(&app_zip));
        assert!(crate::open(app_zip).is_ok());

        let kousei_ts_zip = make_zip(&[("kousei20261225010203004.xml", kousei_xml)]);
        assert!(is_egov_zip(&kousei_ts_zip));

        let nested_zip = make_zip(&[("inner/issued.zip", &issued_zip)]);
        assert!(is_egov_zip(&nested_zip));
        assert!(crate::open(nested_zip).is_ok());
    }

    #[test]
    fn opens_etax_xtx_myna_medical_and_generic_xml_zips_without_xsl() {
        let xtx = br#"<?xml version="1.0" encoding="UTF-8"?>
<DATA xmlns="http://xml.e-tax.nta.go.jp/XSD/shotoku">
  <IT><ZEIMUSHO>Test Tax Office</ZEIMUSHO></IT>
</DATA>"#;
        let etax_zip = make_zip(&[("return.xtx", xtx)]);
        assert!(is_egov_zip(&etax_zip));
        assert!(crate::open(etax_zip).is_ok());

        let medical = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<医療費通知><受診年月>2026-01</受診年月><医療機関等名称>テスト診療所</医療機関等名称></医療費通知>"
            .as_bytes();
        let myna_med_zip = make_zip(&[("medical.xml", medical)]);
        assert!(is_egov_zip(&myna_med_zip));
        assert!(crate::open(myna_med_zip).is_ok());

        let generic = br#"<?xml version="1.0" encoding="UTF-8"?><Notice><Item>1</Item></Notice>"#;
        let generic_zip = make_zip(&[("notice.xml", generic)]);
        assert!(!is_egov_zip(&generic_zip));
        assert!(is_official_xml_package_zip(&generic_zip));
        assert!(crate::format_registry::is_extractable_zip(&generic_zip));
        let opened = crate::open(generic_zip.clone()).expect("open generic XML ZIP");
        assert!(opened.source.is_format_preview());
        let extracted = crate::extract::extract_to_markdown(Some("zip"), &generic_zip).unwrap();
        assert_eq!(extracted.format, "official-xml-zip");
        assert!(extracted.markdown.contains("notice.xml"));
    }

    #[test]
    fn excludes_ooxml_broken_ooxml_odf_and_preserves_specialist_zip_routing() {
        let docx = crate::blank_file(crate::Kind::Document).unwrap();
        assert!(!is_egov_zip(&docx));
        assert!(!is_official_xml_package_zip(&docx));
        let opened = crate::open(docx).expect("open blank docx");
        assert_eq!(crate::Kind::of(&opened.presentation), crate::Kind::Document);
        assert!(!opened.source.is_format_preview());

        let broken_docx = make_zip(&[
            ("_rels/.rels", br#"<Relationships/>"#),
            ("word/document.xml", br#"<w:document/>"#),
        ]);
        assert!(!is_egov_zip(&broken_docx));
        assert!(!is_official_xml_package_zip(&broken_docx));
        let err = crate::open(broken_docx).err().expect("broken docx must fail");
        assert!(err.to_string().contains("[Content_Types].xml"), "{err}");

        let odf_like = make_zip(&[
            ("mimetype", b"application/vnd.oasis.opendocument.text"),
            ("content.xml", br#"<?xml version="1.0"?><office:document-content/>"#),
        ]);
        assert!(!is_egov_zip(&odf_like));
        assert!(!is_official_xml_package_zip(&odf_like));

        let kenshin = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<ClinicalDocument xmlns=\"urn:hl7-org:v3\"><title>特定健康診査結果</title></ClinicalDocument>"
            .as_bytes();
        let kenshin_zip = make_zip(&[("DATA/ix08_001.xml", kenshin)]);
        assert!(!is_egov_zip(&kenshin_zip));
        let extracted = crate::extract::extract_to_markdown(Some("zip"), &kenshin_zip).unwrap();
        assert_eq!(extracted.format, "myna-zip");
    }
}
