// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for Japanese disaster-prevention XML formats:
//! - JMA Disaster Prevention Information XML (気象庁防災情報 XML: `http://xml.kishou.go.jp/jmaxml1/...`)
//! - L-Alert / Public Information Commons XML (`EDXLDistribution` and `commons`/`pcx_*`)

use roxmltree::Node;
use sorane_gov_xml::{DocKind, GovDocument};

use crate::format_util::{
    DEFAULT_MAX_XML_BYTES, DEFAULT_MAX_XML_NODES, decode_xml_bytes, parse_xml_bounded,
};
use crate::{Error, Opened};

pub fn is_jma_xml(data: &[u8]) -> bool {
    !data.is_empty()
        && data.len() <= DEFAULT_MAX_XML_BYTES
        && sorane_gov_xml::formats::jma::is_jma_xml(data)
}

pub fn is_public_commons_xml(data: &[u8]) -> bool {
    !data.is_empty()
        && data.len() <= DEFAULT_MAX_XML_BYTES
        && sorane_gov_xml::formats::jma::is_l_alert_xml(data)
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

/// Work around `sorane-gov-xml` 0.8.0 picking `<Kind><Name>` before `<Areas><Area><Name>`
/// inside generic JMA `<Body><Warning><Item>` elements.
fn fixup_jma_warning_areas(doc: &mut GovDocument, data: &[u8]) {
    if doc.kind != DocKind::JmaDisaster {
        return;
    }
    let Some(section) = doc
        .sections
        .iter_mut()
        .find(|s| s.title == "対象区域・警報等")
    else {
        return;
    };
    let text = decode_xml_bytes(data);
    let Ok(xml) = parse_xml_bounded(
        &text,
        "JMA / Public Commons XML",
        DEFAULT_MAX_XML_BYTES,
        DEFAULT_MAX_XML_NODES,
    ) else {
        return;
    };
    let Some(body) = xml
        .root_element()
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "Body")
    else {
        return;
    };
    let mut rows = Vec::new();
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
        let kind_node = item
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "Kind");
        let kind = kind_node
            .and_then(|k| first_desc_text(k, "Name"))
            .unwrap_or("-");
        let status = kind_node
            .and_then(|k| first_desc_text(k, "Status"))
            .unwrap_or("-");
        if area != "-" || kind != "-" {
            rows.push(vec![area.to_owned(), kind.to_owned(), status.to_owned()]);
        }
    }
    if !rows.is_empty() {
        section.headers = vec!["地域".into(), "種別".into(), "状態".into()];
        section.rows = rows;
    }
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    if !is_jma_or_commons(data) {
        return Err(Error::new("Not a JMA or Public Commons XML document"));
    }
    let mut doc = sorane_gov_xml::formats::jma::inspect(data)
        .map_err(|e| Error::new(e.to_string()))?;
    fixup_jma_warning_areas(&mut doc, data);
    Ok(doc.to_markdown())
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

    #[test]
    fn accepts_jma_atom_feed_and_cap_alert() {
        let atom = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>高頻度（気象警報・注意報等）</title>
  <id>https://www.data.jma.go.jp/developer/xml/feed/extra.xml</id>
  <updated>2026-12-10T00:00:00Z</updated>
  <entry>
    <id>urn:example:1</id>
    <title>気象特別警報・警報・注意報</title>
    <updated>2026-12-10T00:00:00Z</updated>
    <author><name>気象庁</name></author>
  </entry>
</feed>"#
        .as_bytes();
        assert!(is_jma_xml(atom));
        assert!(to_markdown(atom).unwrap().contains("高頻度"));

        let cap = r#"<?xml version="1.0" encoding="UTF-8"?>
<alert xmlns="urn:oasis:names:tc:emergency:cap:1.2">
  <identifier>cap-2026-001</identifier>
  <sender>bosai@example.jp</sender>
  <sent>2026-12-10T09:00:00+09:00</sent>
  <status>Actual</status>
  <msgType>Alert</msgType>
  <info>
    <event>大雨警報</event>
    <severity>Severe</severity>
    <urgency>Immediate</urgency>
    <certainty>Observed</certainty>
    <area><areaDesc>東京都心</areaDesc></area>
  </info>
</alert>"#
        .as_bytes();
        assert!(is_public_commons_xml(cap));
        assert!(to_markdown(cap).unwrap().contains("大雨警報"));
    }
}
