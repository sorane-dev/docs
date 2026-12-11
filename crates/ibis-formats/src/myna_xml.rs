// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for Japanese MynaPortal / MHLW XML formats:
//! - Specific Health Checkup & Guidance XML (第4期特定健診・特定保健指導 HL7 CDA / ZIP)
//! - Medical Expense Notification XML (医療費通知情報 XML for e-Tax / MynaPortal)

use std::fmt::Write;

use roxmltree::Node;

use crate::format_util::{
    DEFAULT_MAX_XML_BYTES, DEFAULT_MAX_XML_NODES, decode_xml_bytes, escape_md_cell, looks_like_xml,
    parse_xml_bounded, xml_sniff_head,
};
use crate::xmldsig::{append_signature_markdown, inspect_signatures};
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

fn first_text(node: Node<'_, '_>, tag: &str) -> Option<String> {
    node.descendants()
        .find(|n| n.is_element() && n.tag_name().name() == tag)
        .and_then(|n| n.text())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn format_tokutei_kenshin_md(data: &[u8]) -> Result<String, Error> {
    let text = decode_xml_bytes(data);
    let doc = parse_xml_bounded(
        &text,
        "特定健診 CDA XML",
        DEFAULT_MAX_XML_BYTES,
        DEFAULT_MAX_XML_NODES,
    )?;
    let root = doc.root_element();

    let title = first_text(root, "title").unwrap_or_else(|| "特定健康診査結果".to_string());
    let effective_time = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "effectiveTime")
        .and_then(|n| n.attribute("value"))
        .map(str::to_string);
    let insurer_id = root
        .descendants()
        .find(|n| {
            n.is_element()
                && n.tag_name().name() == "id"
                && n.attribute("root")
                    .is_some_and(|r| r.contains("1.2.392.200119.6.101"))
        })
        .and_then(|n| n.attribute("extension"))
        .map(str::to_string);
    let facility_name = root
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "representedOrganization")
        .and_then(|n| first_text(n, "name"));

    let mut observations: Vec<(String, String, String, String)> = Vec::new();
    for obs in root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "observation")
    {
        let code_node = obs
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "code");
        let code = code_node
            .and_then(|n| n.attribute("code"))
            .unwrap_or("-")
            .to_string();
        let display = code_node
            .and_then(|n| n.attribute("displayName"))
            .unwrap_or(&code)
            .to_string();

        let val_node = obs
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "value");
        let (val_str, unit_str) = if let Some(vn) = val_node {
            if let Some(v) = vn.attribute("value") {
                (
                    v.to_string(),
                    vn.attribute("unit").unwrap_or("").to_string(),
                )
            } else if let Some(dn) = vn.attribute("displayName") {
                (dn.to_string(), String::new())
            } else if let Some(c) = vn.attribute("code") {
                (c.to_string(), String::new())
            } else {
                (vn.text().map(str::trim).unwrap_or("-").to_string(), String::new())
            }
        } else {
            ("-".to_string(), String::new())
        };
        if display != "-" || val_str != "-" {
            observations.push((code, display, val_str, unit_str));
        }
        if observations.len() >= 200 {
            break;
        }
    }

    let sigs = inspect_signatures(&doc);
    let mut md = String::new();
    let _ = writeln!(md, "# {title} (特定健診・特定保健指導 XML)\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    if let Some(dt) = effective_time {
        let _ = writeln!(md, "| 実施日 / 作成日時 | `{}` |", escape_md_cell(&dt));
    }
    if let Some(ins) = insurer_id {
        let _ = writeln!(md, "| 保険者番号 | `{}` |", escape_md_cell(&ins));
    }
    if let Some(fac) = facility_name {
        let _ = writeln!(md, "| 健診実施機関 | {} |", escape_md_cell(&fac));
    }
    let _ = writeln!(md, "| 検査・問診項目数 | {} |", observations.len());

    if !observations.is_empty() {
        md.push_str("\n## 健診・問診項目一覧\n\n| コード | 項目名 | 結果値 | 単位 |\n| --- | --- | --- | --- |\n");
        for (code, name, val, unit) in observations {
            let _ = writeln!(
                md,
                "| `{}` | {} | {} | {} |",
                escape_md_cell(&code),
                escape_md_cell(&name),
                escape_md_cell(&val),
                escape_md_cell(&unit)
            );
        }
    }
    append_signature_markdown(&mut md, &sigs);
    Ok(md)
}

fn format_medical_expense_md(data: &[u8]) -> Result<String, Error> {
    let text = decode_xml_bytes(data);
    let doc = parse_xml_bounded(
        &text,
        "医療費通知 XML",
        DEFAULT_MAX_XML_BYTES,
        DEFAULT_MAX_XML_NODES,
    )?;
    let root = doc.root_element();

    let mut rows: Vec<(String, String, String, String, String)> = Vec::new();
    let mut total_paid: i64 = 0;

    for node in root.descendants().filter(|n| n.is_element()) {
        let ym = first_text(node, "受診年月");
        let facility = first_text(node, "医療機関等名称");
        let paid = first_text(node, "支払った医療費の額")
            .or_else(|| first_text(node, "窓口負担額"))
            .or_else(|| first_text(node, "自己負担額"));
        if let (Some(ym), Some(facility)) = (ym, facility) {
            // Only match the immediate record container (avoid matching root)
            let is_record = node
                .children()
                .filter(|c| c.is_element())
                .any(|c| c.tag_name().name() == "受診年月" || c.tag_name().name() == "医療機関等名称");
            if is_record {
                let patient = first_text(node, "療養を受けた者")
                    .or_else(|| first_text(node, "受診者氏名"))
                    .unwrap_or_else(|| "-".to_string());
                let category = first_text(node, "区分")
                    .or_else(|| first_text(node, "診療区分"))
                    .unwrap_or_else(|| "-".to_string());
                let paid_str = paid.unwrap_or_else(|| "0".to_string());
                if let Ok(n) = paid_str.replace(',', "").parse::<i64>() {
                    total_paid = total_paid.saturating_add(n);
                }
                rows.push((ym, patient, category, facility, paid_str));
                if rows.len() >= 500 {
                    break;
                }
            }
        }
    }

    let sigs = inspect_signatures(&doc);
    let mut md = String::from("# 医療費通知情報 XML (マイナポータル / 医療費控除連携)\n\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(md, "| ルート要素 | `{}` |", root.tag_name().name());
    let _ = writeln!(md, "| 明細件数 | {} 件 |", rows.len());
    let _ = writeln!(md, "| 支払医療費合計 | {} 円 |", total_paid);
    let _ = writeln!(md, "| 電子署名 (XMLDSig) | {} 件 |", sigs.len());

    if !rows.is_empty() {
        md.push_str("\n## 受診明細一覧\n\n| 受診年月 | 受診者 | 区分 | 医療機関等名称 | 支払医療費 (円) |\n| --- | --- | --- | --- | ---: |\n");
        for (ym, pat, cat, fac, paid) in rows {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} |",
                escape_md_cell(&ym),
                escape_md_cell(&pat),
                escape_md_cell(&cat),
                escape_md_cell(&fac),
                escape_md_cell(&paid)
            );
        }
    }
    append_signature_markdown(&mut md, &sigs);
    Ok(md)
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
                && let Ok(rep) = format_tokutei_kenshin_md(&bytes)
            {
                reports.push((name, rep));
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
    if is_tokutei_kenshin_xml(data) {
        format_tokutei_kenshin_md(data)
    } else if is_medical_expense_xml(data) {
        format_medical_expense_md(data)
    } else {
        Err(Error::new("Unsupported MynaPortal / MHLW XML format"))
    }
}

pub fn open(data: &[u8]) -> Result<Opened, Error> {
    let md = to_markdown(data)?;
    crate::markdown::open_markdown(md.into_bytes())
}

fn text_cell(s: &str) -> ibis_doc_model::CellValue {
    ibis_doc_model::CellValue::Text(s.to_string().into())
}

fn extract_kenshin_rows(data: &[u8], out: &mut Vec<Vec<ibis_doc_model::CellValue>>) -> Result<(), Error> {
    let text = decode_xml_bytes(data);
    let doc = parse_xml_bounded(
        &text,
        "特定健診 CDA XML",
        DEFAULT_MAX_XML_BYTES,
        DEFAULT_MAX_XML_NODES,
    )?;
    let root = doc.root_element();
    let effective_time = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "effectiveTime")
        .and_then(|n| n.attribute("value"))
        .unwrap_or("-");
    let insurer_id = root
        .descendants()
        .find(|n| {
            n.is_element()
                && n.tag_name().name() == "id"
                && n.attribute("root")
                    .is_some_and(|r| r.contains("1.2.392.200119.6.101"))
        })
        .and_then(|n| n.attribute("extension"))
        .unwrap_or("-");
    for obs in root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "observation")
        .take(500)
    {
        let code_node = obs
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "code");
        let code = code_node.and_then(|n| n.attribute("code")).unwrap_or("-");
        let display = code_node
            .and_then(|n| n.attribute("displayName"))
            .unwrap_or(code);
        let val_node = obs
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "value");
        let (val_str, unit_str) = if let Some(vn) = val_node {
            if let Some(v) = vn.attribute("value") {
                (v.to_string(), vn.attribute("unit").unwrap_or("").to_string())
            } else if let Some(dn) = vn.attribute("displayName") {
                (dn.to_string(), String::new())
            } else if let Some(c) = vn.attribute("code") {
                (c.to_string(), String::new())
            } else {
                (vn.text().map(str::trim).unwrap_or("-").to_string(), String::new())
            }
        } else {
            ("-".to_string(), String::new())
        };
        if display != "-" || val_str != "-" {
            out.push(vec![
                text_cell(insurer_id),
                text_cell(effective_time),
                text_cell(code),
                text_cell(display),
                text_cell(&val_str),
                text_cell(&unit_str),
            ]);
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
        let text = decode_xml_bytes(data);
        let doc = parse_xml_bounded(
            &text,
            "医療費通知 XML",
            DEFAULT_MAX_XML_BYTES,
            DEFAULT_MAX_XML_NODES,
        )?;
        let mut rows = vec![vec![
            text_cell("受診年月"),
            text_cell("受診者"),
            text_cell("区分"),
            text_cell("医療機関等名称"),
            text_cell("支払医療費"),
        ]];
        for node in doc.root_element().descendants().filter(|n| n.is_element()) {
            let is_record = node
                .children()
                .filter(|c| c.is_element())
                .any(|c| c.tag_name().name() == "受診年月" || c.tag_name().name() == "医療機関等名称");
            if is_record
                && let (Some(ym), Some(fac)) = (first_text(node, "受診年月"), first_text(node, "医療機関等名称"))
            {
                let pat = first_text(node, "療養を受けた者")
                    .or_else(|| first_text(node, "受診者氏名"))
                    .unwrap_or_else(|| "-".to_string());
                let cat = first_text(node, "区分")
                    .or_else(|| first_text(node, "診療区分"))
                    .unwrap_or_else(|| "-".to_string());
                let paid = first_text(node, "支払った医療費の額")
                    .or_else(|| first_text(node, "窓口負担額"))
                    .unwrap_or_else(|| "0".to_string());
                let paid_cell = paid
                    .replace(',', "")
                    .parse::<f64>()
                    .map(CellValue::Number)
                    .unwrap_or_else(|_| text_cell(&paid));
                rows.push(vec![
                    text_cell(&ym),
                    text_cell(&pat),
                    text_cell(&cat),
                    text_cell(&fac),
                    paid_cell,
                ]);
                if rows.len() > 5_000 {
                    break;
                }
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

    let text = decode_xml_bytes(data);
    let doc = parse_xml_bounded(
        &text,
        "MynaPortal XML",
        DEFAULT_MAX_XML_BYTES,
        DEFAULT_MAX_XML_NODES,
    )?;
    let root = doc.root_element();
    let sigs = inspect_signatures(&doc);
    let checks = crate::xmldsig::verify_xml_signatures(text.as_bytes());

    let (badge_bg, badge_text) = if sigs.is_empty() {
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
        ("#b45309", format!("XML署名あり ({}件)", sigs.len()))
    };

    let (header_title, card_title, sub_left_1, sub_left_2, sub_right_1, sub_right_2, col1, col2, rows_data): (
        &str,
        String,
        String,
        String,
        String,
        String,
        &str,
        &str,
        Vec<(String, String)>,
    ) = if is_tokutei_kenshin_xml(data) {
        let title = first_text(root, "title").unwrap_or_else(|| "特定健康診査結果".to_string());
        let facility = root
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "representedOrganization")
            .and_then(|n| first_text(n, "name"))
            .unwrap_or_else(|| "-".to_string());
        let effective = root
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "effectiveTime")
            .and_then(|n| n.attribute("value"))
            .unwrap_or("-")
            .to_string();
        let mut obs_rows = Vec::new();
        for obs in root
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "observation")
            .take(16)
        {
            let code_node = obs
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "code");
            let label = code_node
                .and_then(|n| n.attribute("displayName").or_else(|| n.attribute("code")))
                .unwrap_or("-")
                .to_string();
            let val_node = obs
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "value");
            let value = val_node
                .and_then(|n| {
                    n.attribute("value").map(|v| {
                        let u = n.attribute("unit").unwrap_or("");
                        if u.is_empty() { v.to_string() } else { format!("{v} {u}") }
                    })
                })
                .or_else(|| val_node.and_then(|n| n.text()).map(|t| t.trim().to_string()))
                .unwrap_or_else(|| "-".to_string());
            obs_rows.push((label, value));
        }
        (
            "マイナポータル / 特定健診 CDA XML",
            title,
            format!("健診機関: {facility}"),
            format!("検査項目数: {}件", obs_rows.len()),
            format!("実施日: {effective}"),
            "規格: HL7 CDA R2".to_string(),
            "検査項目",
            "測定値",
            obs_rows,
        )
    } else {
        let mut med_rows = Vec::new();
        for node in doc.root_element().descendants().filter(|n| n.is_element()) {
            let is_record = node
                .children()
                .filter(|c| c.is_element())
                .any(|c| c.tag_name().name() == "受診年月" || c.tag_name().name() == "医療機関等名称");
            if is_record
                && let (Some(ym), Some(fac)) = (first_text(node, "受診年月"), first_text(node, "医療機関等名称"))
            {
                let paid = first_text(node, "支払った医療費の額")
                    .or_else(|| first_text(node, "窓口負担額"))
                    .unwrap_or_else(|| "-".to_string());
                med_rows.push((format!("{ym} / {fac}"), format!("{paid} 円")));
                if med_rows.len() >= 16 {
                    break;
                }
            }
        }
        (
            "マイナポータル / 医療費通知情報 XML",
            "医療費通知情報".to_string(),
            format!("抽出明細数: {}件", med_rows.len()),
            format!("ルート要素: <{}>", root.tag_name().name()),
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
