// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for ISO 20022 financial/banking XML messages:
//! - Payment Initiation (`pain.001`, `pain.002`, `pain.008`)
//! - Cash Management / Bank Statements (`camt.052`, `camt.053`, `camt.054`)
//! - FI-to-FI Credit Transfer (`pacs.008`, `pacs.009`)

use crate::format_util::DEFAULT_MAX_XML_BYTES;
use crate::{Error, Opened};

const ISO20022_NS_PREFIX: &str = "urn:iso:std:iso:20022:tech:xsd:";

/// Returns `true` if `data` is an ISO 20022 XML `<Document>`.
pub fn is_iso20022_xml(data: &[u8]) -> bool {
    !data.is_empty()
        && data.len() <= DEFAULT_MAX_XML_BYTES
        && sorane_gov_xml::formats::iso20022::is_iso20022_xml(data)
}

fn msg_type_from_ns(ns: &str) -> &str {
    ns.strip_prefix(ISO20022_NS_PREFIX).unwrap_or(ns)
}

fn inspect_iso20022(data: &[u8]) -> Result<sorane_gov_xml::GovDocument, Error> {
    if !is_iso20022_xml(data) {
        return Err(Error::new("Not an ISO 20022 XML Document"));
    }
    sorane_gov_xml::formats::iso20022::inspect(data).map_err(|e| Error::new(e.to_string()))
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let mut doc = inspect_iso20022(data)?;
    if let Some(ns) = doc.namespace.as_deref() {
        let msg_type = msg_type_from_ns(ns);
        if !doc.title.contains(msg_type) {
            doc.title = format!("{} (`{msg_type}`)", doc.title);
        }
    }
    for kv in &mut doc.metadata {
        if kv.label == "合計金額" {
            kv.value = kv.value.replace(',', "");
        }
    }
    for sec in &mut doc.sections {
        if sec.title == "入出金明細 (Ntry)" {
            for row in &mut sec.rows {
                if let Some(ind) = row.get_mut(1) {
                    match ind.as_str() {
                        "入金" => *ind = "入金 (CRDT)".to_string(),
                        "出金" => *ind = "出金 (DBIT)".to_string(),
                        _ => {}
                    }
                }
            }
        }
    }
    Ok(doc.to_markdown())
}

pub fn open(data: &[u8]) -> Result<Opened, Error> {
    let md = to_markdown(data)?;
    crate::markdown::open_markdown(md.into_bytes())
}

fn text_cell(s: &str) -> ibis_doc_model::CellValue {
    ibis_doc_model::CellValue::Text(s.to_string())
}

fn num_or_text_amount(s: &str) -> ibis_doc_model::CellValue {
    let trimmed = s.trim();
    let stripped = trimmed.replace([',', '円'], "");
    let numeric_part = stripped
        .split_whitespace()
        .next()
        .unwrap_or(stripped.as_str());
    numeric_part
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .map(ibis_doc_model::CellValue::Number)
        .unwrap_or_else(|| text_cell(s))
}

/// Open an ISO 20022 XML message as a two-sheet (`サマリ`, `明細一覧`) XLSX workbook.
pub fn open_workbook(data: &[u8]) -> Result<Opened, Error> {
    let doc = inspect_iso20022(data)?;
    let msg_type = msg_type_from_ns(doc.namespace.as_deref().unwrap_or(""));
    crate::workbook_assembly::assemble(|tpl| {
        let mut info_rows = vec![
            vec![text_cell("項目"), text_cell("値")],
            vec![text_cell("メッセージ型"), text_cell(msg_type)],
        ];
        for kv in &doc.metadata {
            let val_cell = if matches!(kv.label.as_str(), "取引件数" | "合計金額") {
                num_or_text_amount(&kv.value)
            } else {
                text_cell(&kv.value)
            };
            info_rows.push(vec![text_cell(&kv.label), val_cell]);
        }

        let tx_rows = if let Some(sec) = doc.sections.first() {
            let amount_col = sec.headers.iter().position(|h| h == "金額");
            let mut rows = vec![sec.headers.iter().map(|h| text_cell(h)).collect::<Vec<_>>()];
            for r in &sec.rows {
                rows.push(
                    r.iter()
                        .enumerate()
                        .map(|(i, val)| {
                            if Some(i) == amount_col {
                                num_or_text_amount(val)
                            } else {
                                text_cell(val)
                            }
                        })
                        .collect(),
                );
            }
            rows
        } else {
            vec![vec![
                text_cell("ID / 参照"),
                text_cell("区分"),
                text_cell("金額"),
                text_cell("相手先"),
                text_cell("摘要"),
            ]]
        };

        Ok(vec![
            (
                "サマリ".to_string(),
                crate::workbook_assembly::table_sheet(tpl, info_rows)?,
            ),
            (
                "明細一覧".to_string(),
                crate::workbook_assembly::table_sheet(tpl, tx_rows)?,
            ),
        ])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pain001_and_camt053_to_markdown_and_xlsx() {
        let pain001 = r#"<?xml version="1.0" encoding="UTF-8"?>
<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pain.001.001.03">
  <CstmrCdtTrfInitn>
    <GrpHdr>
      <MsgId>MSG-2026-001</MsgId>
      <CreDtTm>2026-12-10T10:00:00Z</CreDtTm>
      <NbOfTxs>1</NbOfTxs>
      <CtrlSum>150000</CtrlSum>
      <InitgPty><Nm>株式会社ソラネ</Nm></InitgPty>
    </GrpHdr>
    <PmtInf>
      <CdtTrfTxInf>
        <PmtId><EndToEndId>E2E-1001</EndToEndId></PmtId>
        <Amt><InstdAmt Ccy="JPY">150000</InstdAmt></Amt>
        <Cdtr><Nm>取引先A株式会社</Nm></Cdtr>
        <RmtInf><Ustrd>12月分業務委託費</Ustrd></RmtInf>
      </CdtTrfTxInf>
    </PmtInf>
  </CstmrCdtTrfInitn>
</Document>"#
            .as_bytes();

        assert!(is_iso20022_xml(pain001));
        let md = to_markdown(pain001).unwrap();
        assert!(md.contains("pain.001.001.03"));
        assert!(md.contains("E2E-1001"));
        assert!(md.contains("150000"));
        let wb = open_workbook(pain001).unwrap();
        assert_eq!(wb.presentation.slides.len(), 2);

        let camt053 = r#"<?xml version="1.0" encoding="UTF-8"?>
<Document xmlns="urn:iso:std:iso:20022:tech:xsd:camt.053.001.02">
  <BkToCstmrStmt>
    <GrpHdr><MsgId>STMT-001</MsgId><CreDtTm>2026-12-10T18:00:00Z</CreDtTm></GrpHdr>
    <Stmt>
      <Id>S-1</Id>
      <Acct><Id><IBAN>JP1234567890</IBAN></Id></Acct>
      <Ntry>
        <NtryRef>N-1</NtryRef>
        <Amt Ccy="JPY">50000</Amt>
        <CdtDbtInd>CRDT</CdtDbtInd>
        <BookgDt><Dt>2026-12-10</Dt></BookgDt>
        <AddtlNtryInf>振込入金</AddtlNtryInf>
      </Ntry>
    </Stmt>
  </BkToCstmrStmt>
</Document>"#
            .as_bytes();
        assert!(is_iso20022_xml(camt053));
        let cmd = to_markdown(camt053).unwrap();
        assert!(cmd.contains("camt.053.001.02"));
        assert!(cmd.contains("CRDT"));
        assert!(cmd.contains("振込入金"));
    }
}
