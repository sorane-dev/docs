// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for ISO 20022 financial/banking XML messages:
//! - Payment Initiation (`pain.001`, `pain.002`, `pain.008`)
//! - Cash Management / Bank Statements (`camt.052`, `camt.053`, `camt.054`)
//! - FI-to-FI Credit Transfer (`pacs.008`, `pacs.009`)

use std::fmt::Write;

use roxmltree::Node;

use crate::format_util::{
    DEFAULT_MAX_XML_BYTES, DEFAULT_MAX_XML_NODES, decode_xml_bytes, escape_md_cell, looks_like_xml,
    parse_xml_bounded, strip_external_doctype, xml_sniff_head,
};
use crate::{Error, Opened};

const ISO20022_NS_PREFIX: &str = "urn:iso:std:iso:20022:tech:xsd:";
const MAX_ROWS: usize = 500;

/// Returns `true` if `data` is an ISO 20022 XML `<Document>`.
pub fn is_iso20022_xml(data: &[u8]) -> bool {
    if data.is_empty() || data.len() > DEFAULT_MAX_XML_BYTES || !looks_like_xml(data) {
        return false;
    }
    let head = xml_sniff_head(data, 4096);
    head.contains(ISO20022_NS_PREFIX) && head.contains("<Document")
}

fn child_text<'a>(node: Node<'a, 'a>, local: &str) -> Option<&'a str> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == local)
        .and_then(|n| n.text())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn desc_text<'a>(node: Node<'a, 'a>, local: &str) -> Option<&'a str> {
    node.descendants()
        .find(|n| n.is_element() && n.tag_name().name() == local)
        .and_then(|n| n.text())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn msg_type_from_ns(ns: &str) -> &str {
    ns.strip_prefix(ISO20022_NS_PREFIX).unwrap_or(ns)
}

#[derive(Debug, Clone)]
struct IsoTxRow {
    id: String,
    direction: String,
    amount: String,
    currency: String,
    party: String,
    date: String,
    remittance: String,
}

struct IsoSummary {
    msg_type: String,
    root_child: String,
    msg_id: String,
    created_at: String,
    nb_of_txs: String,
    ctrl_sum: String,
    account_or_party: String,
    rows: Vec<IsoTxRow>,
}

fn parse_iso20022(data: &[u8]) -> Result<IsoSummary, Error> {
    let text = decode_xml_bytes(data);
    let clean = strip_external_doctype(&text);
    let doc = parse_xml_bounded(
        &clean,
        "ISO 20022 XML",
        DEFAULT_MAX_XML_BYTES,
        DEFAULT_MAX_XML_NODES,
    )?;
    let root = doc.root_element();
    let ns = root.default_namespace().unwrap_or("");
    if root.tag_name().name() != "Document" || !ns.starts_with(ISO20022_NS_PREFIX) {
        return Err(Error::new("Not an ISO 20022 XML Document"));
    }
    let msg_type = msg_type_from_ns(ns).to_string();
    let msg_root = root
        .children()
        .find(|n| n.is_element())
        .ok_or_else(|| Error::new("Empty ISO 20022 Document"))?;
    let root_child = msg_root.tag_name().name().to_string();

    let grp_hdr = msg_root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "GrpHdr");
    let msg_id = grp_hdr
        .and_then(|g| child_text(g, "MsgId"))
        .unwrap_or("-")
        .to_string();
    let created_at = grp_hdr
        .and_then(|g| child_text(g, "CreDtTm"))
        .unwrap_or("-")
        .to_string();
    let nb_of_txs = grp_hdr
        .and_then(|g| child_text(g, "NbOfTxs"))
        .unwrap_or("-")
        .to_string();
    let ctrl_sum = grp_hdr
        .and_then(|g| child_text(g, "CtrlSum"))
        .unwrap_or("-")
        .to_string();
    let account_or_party = grp_hdr
        .and_then(|g| {
            g.children()
                .find(|n| n.is_element() && n.tag_name().name() == "InitgPty")
                .and_then(|p| child_text(p, "Nm"))
        })
        .or_else(|| desc_text(msg_root, "IBAN"))
        .unwrap_or("-")
        .to_string();

    let mut rows = Vec::new();
    // 1) pain.001 / pacs.008 / pain.008 style transactions (`CdtTrfTxInf` / `DrctDbtTxInf`)
    for tx in msg_root
        .descendants()
        .filter(|n| n.is_element() && matches!(n.tag_name().name(), "CdtTrfTxInf" | "DrctDbtTxInf"))
        .take(MAX_ROWS)
    {
        let id = desc_text(tx, "EndToEndId")
            .or_else(|| desc_text(tx, "InstrId"))
            .unwrap_or("-")
            .to_string();
        let amt_node = tx
            .descendants()
            .find(|n| n.is_element() && matches!(n.tag_name().name(), "InstdAmt" | "IntrBkSttlmAmt"));
        let amount = amt_node
            .and_then(|n| n.text())
            .map(str::trim)
            .unwrap_or("-")
            .to_string();
        let currency = amt_node
            .and_then(|n| n.attribute("Ccy"))
            .unwrap_or("-")
            .to_string();
        let cdtr = tx
            .children()
            .find(|n| n.is_element() && matches!(n.tag_name().name(), "Cdtr" | "Dbtr"))
            .and_then(|p| child_text(p, "Nm"))
            .unwrap_or("-")
            .to_string();
        let rem = desc_text(tx, "Ustrd").unwrap_or("-").to_string();
        let direction = if tx.tag_name().name() == "DrctDbtTxInf" {
            "DR (引落)".to_string()
        } else {
            "CR (送金)".to_string()
        };
        rows.push(IsoTxRow {
            id,
            direction,
            amount,
            currency,
            party: cdtr,
            date: created_at.chars().take(10).collect(),
            remittance: rem,
        });
    }

    // 2) camt.052 / camt.053 / camt.054 statement entries (`Ntry`)
    if rows.is_empty() {
        for ntry in msg_root
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "Ntry")
            .take(MAX_ROWS)
        {
            let id = child_text(ntry, "NtryRef")
                .or_else(|| desc_text(ntry, "AcctSvcrRef"))
                .unwrap_or("-")
                .to_string();
            let amt_node = ntry
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "Amt");
            let amount = amt_node
                .and_then(|n| n.text())
                .map(str::trim)
                .unwrap_or("-")
                .to_string();
            let currency = amt_node
                .and_then(|n| n.attribute("Ccy"))
                .unwrap_or("-")
                .to_string();
            let direction = child_text(ntry, "CdtDbtInd").unwrap_or("-").to_string();
            let date = ntry
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "BookgDt")
                .and_then(|d| desc_text(d, "Dt").or_else(|| desc_text(d, "DtTm")))
                .unwrap_or("-")
                .to_string();
            let party = desc_text(ntry, "Nm").unwrap_or("-").to_string();
            let remittance = desc_text(ntry, "Ustrd")
                .or_else(|| child_text(ntry, "AddtlNtryInf"))
                .unwrap_or("-")
                .to_string();
            rows.push(IsoTxRow {
                id,
                direction,
                amount,
                currency,
                party,
                date,
                remittance,
            });
        }
    }

    Ok(IsoSummary {
        msg_type,
        root_child,
        msg_id,
        created_at,
        nb_of_txs,
        ctrl_sum,
        account_or_party,
        rows,
    })
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let s = parse_iso20022(data)?;
    let mut md = format!("# ISO 20022 金融電文 (`{}`)\n\n", escape_md_cell(&s.msg_type));
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(md, "| メッセージ要素 | `{}` |", escape_md_cell(&s.root_child));
    let _ = writeln!(md, "| メッセージ ID | `{}` |", escape_md_cell(&s.msg_id));
    let _ = writeln!(md, "| 作成日時 | {} |", escape_md_cell(&s.created_at));
    let _ = writeln!(md, "| 依頼人 / 口座 | {} |", escape_md_cell(&s.account_or_party));
    if s.nb_of_txs != "-" {
        let _ = writeln!(md, "| 件数 (NbOfTxs) | {} |", escape_md_cell(&s.nb_of_txs));
    }
    if s.ctrl_sum != "-" {
        let _ = writeln!(md, "| 合計金額 (CtrlSum) | {} |", escape_md_cell(&s.ctrl_sum));
    }

    if !s.rows.is_empty() {
        md.push_str("\n## 取引明細\n\n| ID / 参照 | 区分 | 金額 | 通貨 | 相手先 | 日付 | 摘要 |\n| --- | --- | ---: | --- | --- | --- | --- |\n");
        for r in s.rows.iter().take(100) {
            let _ = writeln!(
                md,
                "| `{}` | {} | {} | `{}` | {} | {} | {} |",
                escape_md_cell(&r.id),
                escape_md_cell(&r.direction),
                escape_md_cell(&r.amount),
                escape_md_cell(&r.currency),
                escape_md_cell(&r.party),
                escape_md_cell(&r.date),
                escape_md_cell(&r.remittance),
            );
        }
    }
    Ok(md)
}

pub fn open(data: &[u8]) -> Result<Opened, Error> {
    let md = to_markdown(data)?;
    crate::markdown::open_markdown(md.into_bytes())
}

fn text_cell(s: &str) -> ibis_doc_model::CellValue {
    ibis_doc_model::CellValue::Text(s.to_string().into())
}

fn num_or_text(s: &str) -> ibis_doc_model::CellValue {
    s.trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .map(ibis_doc_model::CellValue::Number)
        .unwrap_or_else(|| text_cell(s))
}

/// Open an ISO 20022 XML message as a two-sheet (`サマリ`, `明細一覧`) XLSX workbook.
pub fn open_workbook(data: &[u8]) -> Result<Opened, Error> {
    let s = parse_iso20022(data)?;
    crate::workbook_assembly::assemble(|tpl| {
        let info_rows = vec![
            vec![text_cell("項目"), text_cell("値")],
            vec![text_cell("メッセージ型"), text_cell(&s.msg_type)],
            vec![text_cell("メッセージ要素"), text_cell(&s.root_child)],
            vec![text_cell("メッセージ ID"), text_cell(&s.msg_id)],
            vec![text_cell("作成日時"), text_cell(&s.created_at)],
            vec![text_cell("依頼人 / 口座"), text_cell(&s.account_or_party)],
            vec![text_cell("件数 (NbOfTxs)"), num_or_text(&s.nb_of_txs)],
            vec![text_cell("合計金額 (CtrlSum)"), num_or_text(&s.ctrl_sum)],
        ];
        let mut tx_rows = vec![vec![
            text_cell("ID / 参照"),
            text_cell("区分"),
            text_cell("金額"),
            text_cell("通貨"),
            text_cell("相手先"),
            text_cell("日付"),
            text_cell("摘要"),
        ]];
        for r in &s.rows {
            tx_rows.push(vec![
                text_cell(&r.id),
                text_cell(&r.direction),
                num_or_text(&r.amount),
                text_cell(&r.currency),
                text_cell(&r.party),
                text_cell(&r.date),
                text_cell(&r.remittance),
            ]);
        }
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
