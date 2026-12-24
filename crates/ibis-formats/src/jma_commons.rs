// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for Japanese disaster-prevention XML formats:
//! - JMA Disaster Prevention Information XML (気象庁防災情報 XML: `http://xml.kishou.go.jp/jmaxml1/...`)
//! - L-Alert / Public Information Commons XML (`EDXLDistribution` and `commons`/`pcx_*`)

use crate::format_util::DEFAULT_MAX_XML_BYTES;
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

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    if !is_jma_or_commons(data) {
        return Err(Error::new("Not a JMA or Public Commons XML document"));
    }
    let doc = sorane_gov_xml::formats::jma::inspect(data)
        .map_err(|e| Error::new(e.to_string()))?;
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
