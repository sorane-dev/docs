// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for Japanese disaster-prevention XML formats:
//! - JMA Disaster Prevention Information XML (気象庁防災情報 XML: `http://xml.kishou.go.jp/jmaxml1/...`)
//! - L-Alert / Public Information Commons XML (`EDXLDistribution` and `commons`/`pcx_*`)

use std::fmt::Write;

use roxmltree::{Document, Node};

use crate::format_util::{decode_text_auto, escape_md_cell};
use crate::{Error, Opened};

const JMA_NS_PREFIX: &str = "http://xml.kishou.go.jp/jmaxml1/";
const EDXL_NS: &str = "urn:oasis:names:tc:emergency:EDXL:DE:1.0";
const COMMONS_NS_PREFIX: &str = "http://xml.public-commons.jp/";

fn looks_like_xml(data: &[u8]) -> bool {
    let head = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    head.iter()
        .copied()
        .find(|b| !b.is_ascii_whitespace())
        .is_some_and(|b| b == b'<')
}

pub fn is_jma_xml(data: &[u8]) -> bool {
    if data.is_empty() || data.len() > 16 * 1024 * 1024 || !looks_like_xml(data) {
        return false;
    }
    let text = decode_text_auto(&data[..data.len().min(4096)]);
    text.contains(JMA_NS_PREFIX)
}

pub fn is_public_commons_xml(data: &[u8]) -> bool {
    if data.is_empty() || data.len() > 16 * 1024 * 1024 || !looks_like_xml(data) {
        return false;
    }
    let text = decode_text_auto(&data[..data.len().min(4096)]);
    text.contains(EDXL_NS) || text.contains(COMMONS_NS_PREFIX)
}

pub fn is_jma_or_commons(data: &[u8]) -> bool {
    is_jma_xml(data) || is_public_commons_xml(data)
}

fn first_desc_text<'a>(node: Node<'a, 'a>, local: &str) -> Option<&'a str> {
    node.descendants()
        .find(|n| n.is_element() && n.tag_name().name() == local)
        .and_then(|n| n.text())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn render_jma(doc: &Document<'_>) -> Result<String, Error> {
    let root = doc.root_element();
    let control = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "Control");
    let head = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "Head");

    let ctrl_title = control
        .and_then(|c| first_desc_text(c, "Title"))
        .unwrap_or("気象庁防災情報 XML");
    let datetime = control
        .and_then(|c| first_desc_text(c, "DateTime"))
        .unwrap_or("-");
    let status = control
        .and_then(|c| first_desc_text(c, "Status"))
        .unwrap_or("-");
    let publishing = control
        .and_then(|c| first_desc_text(c, "PublishingOffice"))
        .unwrap_or("-");

    let info_kind = head
        .and_then(|h| first_desc_text(h, "InfoKind"))
        .unwrap_or("-");
    let info_ver = head
        .and_then(|h| first_desc_text(h, "InfoKindVersion"))
        .unwrap_or("-");
    let info_type = head
        .and_then(|h| first_desc_text(h, "InfoType"))
        .unwrap_or("-");
    let report_dt = head
        .and_then(|h| first_desc_text(h, "ReportDateTime"))
        .unwrap_or("-");
    let headline = head
        .and_then(|h| h.descendants().find(|n| n.is_element() && n.tag_name().name() == "Headline"))
        .and_then(|hl| first_desc_text(hl, "Text"));

    let mut md = format!("# {ctrl_title} (気象庁防災情報 XML)\n\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(md, "| 情報種別 (InfoKind) | {} (`v{info_ver}`) |", escape_md_cell(info_kind));
    let _ = writeln!(md, "| 発表形態 / 運用種別 | {} / {} |", escape_md_cell(info_type), escape_md_cell(status));
    let _ = writeln!(md, "| 発表官署 | {} |", escape_md_cell(publishing));
    let _ = writeln!(md, "| 発表時刻 (ReportDateTime) | `{}` |", escape_md_cell(report_dt));
    let _ = writeln!(md, "| 配信時刻 (UTC) | `{}` |", escape_md_cell(datetime));

    if let Some(hl) = headline {
        md.push_str("\n## 見出し (Headline)\n\n");
        md.push_str(hl);
        md.push('\n');
    }

    // Extract Warning / Item / Area summaries from Body
    if let Some(body) = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "Body")
    {
        let mut items = Vec::new();
        for item in body
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "Item")
            .take(100)
        {
            let area = item
                .descendants()
                .find(|n| n.is_element() && n.tag_name().name() == "Area")
                .and_then(|a| first_desc_text(a, "Name"))
                .unwrap_or("-");
            let kind = item
                .descendants()
                .find(|n| n.is_element() && n.tag_name().name() == "Kind")
                .and_then(|k| first_desc_text(k, "Name"))
                .unwrap_or("-");
            let status = item
                .descendants()
                .find(|n| n.is_element() && n.tag_name().name() == "Kind")
                .and_then(|k| first_desc_text(k, "Status"))
                .unwrap_or("-");
            if area != "-" || kind != "-" {
                items.push((area, kind, status));
            }
        }
        if !items.is_empty() {
            md.push_str("\n## 対象地域・警報等 (先頭 100 件)\n\n| 地域 | 種別 | 状態 |\n| --- | --- | --- |\n");
            for (area, kind, st) in items {
                let _ = writeln!(
                    md,
                    "| {} | {} | {} |",
                    escape_md_cell(area),
                    escape_md_cell(kind),
                    escape_md_cell(st)
                );
            }
        }
    }
    Ok(md)
}

fn render_commons(doc: &Document<'_>) -> Result<String, Error> {
    let root = doc.root_element();
    let sender = first_desc_text(root, "senderID").unwrap_or("-");
    let sent = first_desc_text(root, "dateTimeSent").unwrap_or("-");
    let status = first_desc_text(root, "distributionStatus").unwrap_or("-");
    let dist_type = first_desc_text(root, "distributionType").unwrap_or("-");
    let headline = first_desc_text(root, "Headline")
        .or_else(|| first_desc_text(root, "Title"))
        .unwrap_or("公共情報コモンズ (Lアラート)");

    let mut md = format!("# {headline} (公共情報コモンズ / EDXL-DE)\n\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(md, "| 送信元 ID | `{}` |", escape_md_cell(sender));
    let _ = writeln!(md, "| 送信日時 | `{}` |", escape_md_cell(sent));
    let _ = writeln!(md, "| 配信ステータス / 種別 | `{}` / `{}` |", escape_md_cell(status), escape_md_cell(dist_type));
    if let Some(area) = first_desc_text(root, "AreaName").or_else(|| first_desc_text(root, "areaDesc")) {
        let _ = writeln!(md, "| 対象地域 | {} |", escape_md_cell(area));
    }
    Ok(md)
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let text = decode_text_auto(data);
    let doc = Document::parse(text.trim_start_matches('\u{FEFF}'))
        .map_err(|e| Error::new(format!("Invalid JMA / Public Commons XML: {e}")))?;
    if is_jma_xml(data) {
        render_jma(&doc)
    } else if is_public_commons_xml(data) {
        render_commons(&doc)
    } else {
        Err(Error::new("Not a JMA or Public Commons XML document"))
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
    fn parses_jma_warning_xml_and_edxl_commons() {
        let jma = r#"<?xml version="1.0" encoding="UTF-8"?>
<Report xmlns="http://xml.kishou.go.jp/jmaxml1/" xmlns:jmx="http://xml.kishou.go.jp/jmaxml1/">
  <Control>
    <Title>気象警報・注意報（Ｈ２７）</Title>
    <DateTime>2026-12-10T00:00:00Z</DateTime>
    <Status>通常</Status>
    <PublishingOffice>気象庁</PublishingOffice>
  </Control>
  <Head xmlns="http://xml.kishou.go.jp/jmaxml1/informationBasis1/">
    <Title>東京都気象警報・注意報</Title>
    <ReportDateTime>2026-12-10T09:00:00+09:00</ReportDateTime>
    <InfoType>発表</InfoType>
    <InfoKind>気象警報・注意報</InfoKind>
    <InfoKindVersion>1.3_0</InfoKindVersion>
    <Headline><Text>東京地方では強風に注意してください。</Text></Headline>
  </Head>
  <Body>
    <Warning><Item><Kind><Name>強風注意報</Name><Status>発表</Status></Kind><Areas><Area><Name>東京地方</Name></Area></Areas></Item></Warning>
  </Body>
</Report>"#
        .as_bytes();
        assert!(is_jma_xml(jma));
        let md = to_markdown(jma).unwrap();
        assert!(md.contains("気象警報・注意報"));
        assert!(md.contains("東京地方"));
        assert!(md.contains("強風注意報"));

        let edxl = r#"<?xml version="1.0" encoding="UTF-8"?>
<EDXLDistribution xmlns="urn:oasis:names:tc:emergency:EDXL:DE:1.0">
  <senderID>lalert@example.jp</senderID>
  <dateTimeSent>2026-12-10T09:00:00+09:00</dateTimeSent>
  <distributionStatus>Actual</distributionStatus>
  <distributionType>Report</distributionType>
</EDXLDistribution>"#
        .as_bytes();
        assert!(is_public_commons_xml(edxl));
        assert!(to_markdown(edxl).unwrap().contains("lalert@example.jp"));
    }
}
