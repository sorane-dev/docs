// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for Japanese MynaPortal / MHLW XML formats:
//! - Specific Health Checkup & Guidance XML (第4期特定健診・特定保健指導 HL7 CDA / ZIP)
//! - Medical Expense Notification XML (医療費通知情報 XML for e-Tax / MynaPortal)

use std::fmt::Write;

use sorane_gov_xml::{GovDocument, KeyValue};

use crate::format_util::{
    DEFAULT_MAX_XML_BYTES, DEFAULT_MAX_XML_NODES, decode_xml_bytes, escape_md_cell, looks_like_xml,
    parse_xml_bounded, xml_sniff_head,
};
use crate::zip::Archive;
use crate::{Error, Opened};

const MAX_XML_BYTES: usize = 16 * 1024 * 1024;
const MAX_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;

/// Detect MHLW Specific Health Checkup (特定健診) CDA XML.
pub fn is_tokutei_kenshin_xml(data: &[u8]) -> bool {
    if data.is_empty() || data.len() > MAX_XML_BYTES || !looks_like_xml(data) {
        return false;
    }
    let head = xml_sniff_head(data, 6144);
    (head.contains("ClinicalDocument") || head.contains("urn:hl7-org:v3"))
        && (head.contains("1.2.392.200119.6.1")
            || head.contains("特定健康診査")
            || head.contains("特定保健指導")
            || head.contains("健診機関"))
}

/// Detect MHLW Specific Health Checkup submission ZIP (`ix08_*.xml` / `DATA/*.xml`).
pub fn is_tokutei_kenshin_zip(data: &[u8]) -> bool {
    crate::format_util::zip_any_xml_entry(data, MAX_ARCHIVE_BYTES, 256, |bytes| {
        is_tokutei_kenshin_xml(bytes)
    })
}

/// Detect MynaPortal / Health Insurance Medical Expense Notification XML (医療費通知情報).
pub fn is_medical_expense_xml(data: &[u8]) -> bool {
    if data.is_empty() || data.len() > MAX_XML_BYTES || !looks_like_xml(data) {
        return false;
    }
    let head = xml_sniff_head(data, 6144);
    head.contains("医療費通知")
        || head.contains("iryouhi")
        || (head.contains("受診年月")
            && (head.contains("医療機関等名称")
                || head.contains("支払った医療費")
                || head.contains("療養を受けた者")))
}

pub fn is_myna_xml(data: &[u8]) -> bool {
    is_tokutei_kenshin_xml(data) || is_medical_expense_xml(data)
}

pub fn is_myna_zip(data: &[u8]) -> bool {
    is_tokutei_kenshin_zip(data)
}

fn inspect_myna_doc(data: &[u8]) -> Result<GovDocument, Error> {
    let mut doc = sorane_gov_xml::formats::myna::inspect(data)
        .map_err(|e| Error::new(e.to_string()))?;
    if is_tokutei_kenshin_xml(data)
        && !doc.metadata.iter().any(|kv| kv.label == "作成機関" || kv.label == "健診実施機関")
    {
        let text = decode_xml_bytes(data);
        if let Ok(xml) = parse_xml_bounded(
            &text,
            "特定健診 CDA XML",
            DEFAULT_MAX_XML_BYTES,
            DEFAULT_MAX_XML_NODES,
        ) && let Some(org_name) = xml
            .root_element()
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "representedOrganization")
            .and_then(|org| {
                org.descendants()
                    .find(|n| n.is_element() && n.tag_name().name() == "name")
            })
            .and_then(|n| n.text())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            doc.metadata.push(KeyValue {
                label: "健診実施機関".into(),
                value: org_name.to_owned(),
            });
        }
    }
    Ok(doc)
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    if data.starts_with(b"PK\x03\x04") {
        let archive = Archive::new(data)?;
        let mut names = archive.names();
        names.sort();
        let mut reports = Vec::new();
        for name in names.into_iter().take(64) {
            if name.to_ascii_lowercase().ends_with(".xml")
                && let Ok(Some(bytes)) = archive.read(&name)
                && is_tokutei_kenshin_xml(&bytes)
                && let Ok(doc) = inspect_myna_doc(&bytes)
            {
                reports.push((name, doc.to_markdown()));
            }
        }
        if reports.is_empty() {
            return Err(Error::new("No 特定健診 XML found in ZIP archive"));
        }
        let mut md = String::from("# 特定健診・特定保健指導 XML パッケージ (ZIP)\n\n");
        let _ = writeln!(md, "収録ファイル数: {} 件\n", reports.len());
        for (name, rep) in reports.into_iter().take(20) {
            let _ = writeln!(md, "---\n\n> ファイル: `{}`\n\n{rep}", escape_md_cell(&name));
        }
        return Ok(md);
    }
    if is_myna_xml(data) {
        Ok(inspect_myna_doc(data)?.to_markdown())
    } else {
        Err(Error::new("Unsupported MynaPortal / MHLW XML format"))
    }
}

pub fn open(data: &[u8]) -> Result<Opened, Error> {
    let md = to_markdown(data)?;
    crate::markdown::open_markdown(md.into_bytes())
}

fn text_cell(s: &str) -> ibis_doc_model::CellValue {
    ibis_doc_model::CellValue::Text(s.to_string())
}

fn split_val_unit(raw: &str) -> (&str, &str) {
    match raw.trim().split_once(' ') {
        Some((v, u)) => (v.trim(), u.trim()),
        None => (raw.trim(), ""),
    }
}

fn extract_kenshin_rows(data: &[u8], out: &mut Vec<Vec<ibis_doc_model::CellValue>>) -> Result<(), Error> {
    let doc = inspect_myna_doc(data)?;
    let meta = |label: &str| {
        doc.metadata
            .iter()
            .find(|kv| kv.label == label)
            .map(|kv| kv.value.as_str())
            .unwrap_or("-")
    };
    let effective_time = meta("実施日");
    let insurer_id = meta("受診券・識別番号");
    if let Some(sec) = doc.sections.iter().find(|s| s.title.contains("observation")) {
        for row in sec.rows.iter().take(500) {
            let code = row.first().map(String::as_str).unwrap_or("-");
            let name = row.get(1).map(String::as_str).unwrap_or("-");
            let (val, unit) = split_val_unit(row.get(2).map(String::as_str).unwrap_or("-"));
            if name != "-" || val != "-" {
                out.push(vec![
                    text_cell(insurer_id),
                    text_cell(effective_time),
                    text_cell(code),
                    text_cell(name),
                    text_cell(val),
                    text_cell(unit),
                ]);
            }
        }
    }
    Ok(())
}

/// Open a Specific Health Checkup XML/ZIP or Medical Expense XML as an editable workbook.
pub fn open_workbook(data: &[u8]) -> Result<Opened, Error> {
    use ibis_doc_model::CellValue;

    if data.starts_with(b"PK\x03\x04") {
        let archive = Archive::new(data)?;
        let mut names = archive.names();
        names.sort();
        let mut rows = vec![vec![
            text_cell("保険者番号"),
            text_cell("実施日"),
            text_cell("項目コード"),
            text_cell("項目名"),
            text_cell("結果値"),
            text_cell("単位"),
        ]];
        for name in names.into_iter().take(64) {
            if name.to_ascii_lowercase().ends_with(".xml")
                && let Ok(Some(bytes)) = archive.read(&name)
                && is_tokutei_kenshin_xml(&bytes)
            {
                let _ = extract_kenshin_rows(&bytes, &mut rows);
            }
        }
        return crate::workbook_assembly::assemble(|tpl| {
            Ok(vec![(
                "特定健診結果".to_string(),
                crate::workbook_assembly::table_sheet(tpl, rows)?,
            )])
        });
    }

    if is_tokutei_kenshin_xml(data) {
        let mut rows = vec![vec![
            text_cell("保険者番号"),
            text_cell("実施日"),
            text_cell("項目コード"),
            text_cell("項目名"),
            text_cell("結果値"),
            text_cell("単位"),
        ]];
        extract_kenshin_rows(data, &mut rows)?;
        return crate::workbook_assembly::assemble(|tpl| {
            Ok(vec![(
                "特定健診結果".to_string(),
                crate::workbook_assembly::table_sheet(tpl, rows)?,
            )])
        });
    }

    if is_medical_expense_xml(data) {
        let doc = inspect_myna_doc(data)?;
        let mut rows = vec![vec![
            text_cell("受診年月"),
            text_cell("受診者"),
            text_cell("医療機関等名称"),
            text_cell("支払医療費"),
        ]];
        if let Some(sec) = doc.sections.iter().find(|s| s.title == "医療費明細") {
            for r in sec.rows.iter().take(5_000) {
                let ym = r.first().map(String::as_str).unwrap_or("-");
                let pat = r.get(1).map(String::as_str).unwrap_or("-");
                let fac = r.get(2).map(String::as_str).unwrap_or("-");
                let paid = r.get(3).map(String::as_str).unwrap_or("0");
                let paid_cell = paid
                    .replace(',', "")
                    .parse::<f64>()
                    .map(CellValue::Number)
                    .unwrap_or_else(|_| text_cell(paid));
                rows.push(vec![text_cell(ym), text_cell(pat), text_cell(fac), paid_cell]);
            }
        }
        return crate::workbook_assembly::assemble(|tpl| {
            Ok(vec![(
                "医療費明細".to_string(),
                crate::workbook_assembly::table_sheet(tpl, rows)?,
            )])
        });
    }

    Err(Error::new("Unsupported MynaPortal / MHLW XML format"))
}

fn myna_truncate(s: &str, max_chars: usize) -> String {
    let mut iter = s.chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

/// Render a MynaPortal / MHLW XML or ZIP document as a form-layout SVG preview.
pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    if data.starts_with(b"PK\x03\x04") {
        let archive = Archive::new(data)?;
        let mut names = archive.names();
        names.sort();
        for name in names.into_iter().take(256) {
            if name.to_ascii_lowercase().ends_with(".xml")
                && let Ok(Some(bytes)) = archive.read(&name)
                && is_myna_xml(&bytes)
            {
                return to_svg(&bytes);
            }
        }
        return Err(Error::new("MynaPortal ZIP contains no readable XML documents"));
    }

    let doc = inspect_myna_doc(data)?;
    let checks = if doc.signatures.is_empty() {
        Vec::new()
    } else {
        let text = decode_xml_bytes(data);
        crate::xmldsig::verify_xml_signatures(text.as_bytes())
    };

    let (badge_bg, badge_text) = if doc.signatures.is_empty() {
        ("#475569", "XML署名なし".to_string())
    } else if checks
        .iter()
        .any(|c| matches!(c.signature_check, crate::xmldsig::XmlSigCheck::Mismatch))
    {
        ("#dc2626", "XML署名: 不一致".to_string())
    } else if checks
        .iter()
        .any(|c| matches!(c.signature_check, crate::xmldsig::XmlSigCheck::Match))
    {
        ("#15803d", "XML署名: 一致".to_string())
    } else {
        ("#b45309", format!("XML署名あり ({}件)", doc.signatures.len()))
    };

    let meta = |labels: &[&str]| {
        labels
            .iter()
            .find_map(|lbl| doc.metadata.iter().find(|kv| kv.label == *lbl))
            .map(|kv| kv.value.as_str())
            .unwrap_or("-")
    };

    let (header_title, card_title, sub_left_1, sub_left_2, sub_right_1, sub_right_2, col1, col2, rows_data) =
        if is_tokutei_kenshin_xml(data) {
            let obs_rows: Vec<(String, String)> = doc
                .sections
                .iter()
                .find(|s| s.title.contains("observation"))
                .map(|s| {
                    s.rows
                        .iter()
                        .take(16)
                        .map(|r| {
                            (
                                r.get(1).cloned().unwrap_or_else(|| "-".to_string()),
                                r.get(2).cloned().unwrap_or_else(|| "-".to_string()),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            (
                "マイナポータル / 特定健診 CDA XML",
                doc.title.clone(),
                format!("健診機関: {}", meta(&["健診実施機関", "作成機関"])),
                format!("検査項目数: {}件", obs_rows.len()),
                format!("実施日: {}", meta(&["実施日"])),
                "規格: HL7 CDA R2".to_string(),
                "検査項目",
                "測定値",
                obs_rows,
            )
        } else {
            let med_rows: Vec<(String, String)> = doc
                .sections
                .iter()
                .find(|s| s.title == "医療費明細")
                .map(|s| {
                    s.rows
                        .iter()
                        .take(16)
                        .map(|r| {
                            let ym = r.first().map(String::as_str).unwrap_or("-");
                            let fac = r.get(2).map(String::as_str).unwrap_or("-");
                            let paid = r.get(3).map(String::as_str).unwrap_or("-");
                            (format!("{ym} / {fac}"), format!("{paid} 円"))
                        })
                        .collect()
                })
                .unwrap_or_default();
            (
                "マイナポータル / 医療費通知情報 XML",
                "医療費通知情報".to_string(),
                format!("抽出明細数: {}件", med_rows.len()),
                format!("ルート要素: <{}>", doc.root_element),
                "用途: e-Tax / 確定申告控除".to_string(),
                "形式: 医療費通知 XML".to_string(),
                "受診年月 / 医療機関",
                "支払医療費",
                med_rows,
            )
        };

    let rows = rows_data.len().max(1);
    let width = 800.0;
    let table_top = 188.0;
    let row_h = 28.0;
    let height = (table_top + rows as f64 * row_h + 44.0).max(320.0);

    let mut canvas = crate::format_util::SvgCanvas::new(width, height, "#f8fafc")
        .with_header(header_title, 40.0, "#0f172a");
    let body = canvas.body_mut();

    let _ = writeln!(
        body,
        "<rect x=\"604\" y=\"8\" width=\"180\" height=\"24\" rx=\"12\" fill=\"{badge_bg}\"/>\n\
         <text x=\"694\" y=\"24\" text-anchor=\"middle\" fill=\"#ffffff\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\">{}</text>",
        crate::format_util::escape_xml(&badge_text)
    );
    let _ = writeln!(
        body,
        "<rect x=\"20\" y=\"54\" width=\"760\" height=\"116\" rx=\"6\" fill=\"#ffffff\" stroke=\"#cbd5e1\" stroke-width=\"1\"/>\n\
         <text x=\"36\" y=\"80\" fill=\"#0f172a\" font-family=\"sans-serif\" font-size=\"16\" font-weight=\"bold\">{}</text>\n\
         <text x=\"36\" y=\"106\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>\n\
         <text x=\"36\" y=\"128\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>\n\
         <text x=\"420\" y=\"106\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>\n\
         <text x=\"420\" y=\"128\" fill=\"#334155\" font-family=\"sans-serif\" font-size=\"12\">{}</text>",
        crate::format_util::escape_xml(&myna_truncate(&card_title, 44)),
        crate::format_util::escape_xml(&myna_truncate(&sub_left_1, 34)),
        crate::format_util::escape_xml(&myna_truncate(&sub_left_2, 34)),
        crate::format_util::escape_xml(&myna_truncate(&sub_right_1, 32)),
        crate::format_util::escape_xml(&myna_truncate(&sub_right_2, 32)),
    );
    let _ = writeln!(
        body,
        "<rect x=\"20\" y=\"{table_top:.0}\" width=\"760\" height=\"26\" fill=\"#e2e8f0\"/>\n\
         <text x=\"32\" y=\"{:.0}\" fill=\"#1e293b\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\">{}</text>\n\
         <text x=\"460\" y=\"{:.0}\" fill=\"#1e293b\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\">{}</text>",
        table_top + 17.0,
        crate::format_util::escape_xml(col1),
        table_top + 17.0,
        crate::format_util::escape_xml(col2),
    );

    if rows_data.is_empty() {
        let y = table_top + 26.0;
        let _ = writeln!(
            body,
            "<rect x=\"20\" y=\"{y:.0}\" width=\"760\" height=\"{row_h:.0}\" fill=\"#ffffff\" stroke=\"#e2e8f0\" stroke-width=\"1\"/>\n\
             <text x=\"32\" y=\"{:.0}\" fill=\"#64748b\" font-family=\"sans-serif\" font-size=\"11\">(表示可能な項目がありません)</text>",
            y + 18.0
        );
    } else {
        for (idx, (k, v)) in rows_data.iter().enumerate() {
            let y = table_top + 26.0 + idx as f64 * row_h;
            let fill = if idx % 2 == 0 { "#ffffff" } else { "#f8fafc" };
            let _ = writeln!(
                body,
                "<rect x=\"20\" y=\"{y:.0}\" width=\"760\" height=\"{row_h:.0}\" fill=\"{fill}\" stroke=\"#e2e8f0\" stroke-width=\"1\"/>\n\
                 <text x=\"32\" y=\"{:.0}\" fill=\"#475569\" font-family=\"sans-serif\" font-size=\"11\">{}</text>\n\
                 <text x=\"460\" y=\"{:.0}\" fill=\"#0f172a\" font-family=\"sans-serif\" font-size=\"11\">{}</text>",
                y + 18.0,
                crate::format_util::escape_xml(&myna_truncate(k, 42)),
                y + 18.0,
                crate::format_util::escape_xml(&myna_truncate(v, 30))
            );
        }
    }

    Ok(canvas.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tokutei_kenshin_cda_xml() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<ClinicalDocument xmlns="urn:hl7-org:v3">
  <title>特定健康診査結果</title>
  <effectiveTime value="20261110"/>
  <recordTarget>
    <patientRole>
      <id root="1.2.392.200119.6.101" extension="06130012"/>
    </patientRole>
  </recordTarget>
  <custodian>
    <assignedCustodian>
      <representedCustodianOrganization>
        <representedOrganization>
          <name>東京都健診センター</name>
        </representedOrganization>
      </representedCustodianOrganization>
    </assignedCustodian>
  </custodian>
  <component>
    <structuredBody>
      <component>
        <section>
          <entry>
            <observation>
              <code code="9N001000000000001" displayName="身長"/>
              <value value="170.5" unit="cm"/>
            </observation>
          </entry>
        </section>
      </component>
    </structuredBody>
  </component>
</ClinicalDocument>"#
        .as_bytes();
        assert!(is_tokutei_kenshin_xml(xml));
        let md = to_markdown(xml).unwrap();
        assert!(md.contains("06130012"));
        assert!(md.contains("身長"));
        assert!(md.contains("170.5"));
    }

    #[test]
    fn parses_medical_expense_xml() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<医療費通知情報>
  <医療費明細>
    <受診年月>2026-10</受診年月>
    <療養を受けた者>山田太郎</療養を受けた者>
    <区分>医科</区分>
    <医療機関等名称>東京中央病院</医療機関等名称>
    <支払った医療費の額>3200</支払った医療費の額>
  </医療費明細>
  <医療費明細>
    <受診年月>2026-11</受診年月>
    <療養を受けた者>山田太郎</療養を受けた者>
    <区分>調剤</区分>
    <医療機関等名称>さくら薬局</医療機関等名称>
    <支払った医療費の額>1450</支払った医療費の額>
  </医療費明細>
</医療費通知情報>"#
        .as_bytes();
        assert!(is_medical_expense_xml(xml));
        let md = to_markdown(xml).unwrap();
        assert!(md.contains("2 件"));
        assert!(md.contains("4650 円"));
        assert!(md.contains("東京中央病院"));

        let svg = to_svg(xml).unwrap();
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("医療費通知情報"));
        assert!(svg.contains("東京中央病院"));
    }
}
