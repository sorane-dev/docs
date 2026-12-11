// SPDX-License-Identifier: AGPL-3.0-only
//! End-to-end regression tests for Wave 1 (e-Gov, MynaPortal, JPO),
//! Wave 3 (JP PINT/UBL, SDMX/e-Stat, CKAN/DCAT/OCDS, JATS/TEI/NDL, iXBRL/TDnet),
//! and Wave 2 (MOJ Registry Map, SIMA, FlatGeobuf/PMTiles/3D Tiles, JMA/Commons, GTFS-RT/NeTEx).

use ibis_formats::extract::{export_svg, extract_to_markdown};
use ibis_formats::save::open;

#[test]
fn wave1_egov_myna_jpo_end_to_end() {
    let egov_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<?xml-stylesheet type="text/xsl" href="notice.xsl"?>
<公文書>
  <到達番号>202612100001</到達番号>
  <手続名称>雇用保険被保険者離職証明書</手続名称>
  <発行機関>ハローワーク</発行機関>
</公文書>"#
        .as_bytes();
    let res = extract_to_markdown(Some("xml"), egov_xml).unwrap();
    assert_eq!(res.format, "egov-xml");
    assert!(res.markdown.contains("202612100001"));
    assert!(open(egov_xml.to_vec()).is_ok());

    let iryouhi = r#"<?xml version="1.0" encoding="UTF-8"?>
<医療費通知情報>
  <医療費明細>
    <受診年月>2026-11</受診年月>
    <療養を受けた者>佐藤花子</療養を受けた者>
    <区分>医科</区分>
    <医療機関等名称>関東総合病院</医療機関等名称>
    <支払った医療費の額>5400</支払った医療費の額>
  </医療費明細>
</医療費通知情報>"#
        .as_bytes();
    let res = extract_to_markdown(Some("xml"), iryouhi).unwrap();
    assert_eq!(res.format, "myna-xml");
    assert!(res.markdown.contains("5400 円"));

    let jpo = r#"<?xml version="1.0" encoding="UTF-8"?>
<jp-official-gazette>
  <patent-document doc-number="JP2026000001A">
    <invention-title>構造化文書変換装置</invention-title>
    <abstract><p>XMLをMarkdownへ変換する。</p></abstract>
    <claims><claim num="1"><claim-text>解析部を備える装置。</claim-text></claim></claims>
  </patent-document>
</jp-official-gazette>"#
        .as_bytes();
    let res = extract_to_markdown(Some("xml"), jpo).unwrap();
    assert_eq!(res.format, "jpo-xml");
    assert!(res.markdown.contains("構造化文書変換装置"));
}

#[test]
fn wave3_open_data_commerce_and_scholarly_end_to_end() {
    let sdmx = r#"<?xml version="1.0" encoding="UTF-8"?>
<message:GenericData xmlns:message="http://www.sdmx.org/resources/sdmxml/schemas/v2_1/message" xmlns:generic="http://www.sdmx.org/resources/sdmxml/schemas/v2_1/data/generic">
  <message:Header><message:ID>SDMX-TEST</message:ID><message:Sender id="ESTAT"/></message:Header>
  <message:DataSet><generic:Series><generic:SeriesKey><generic:Value id="IND" value="POP"/></generic:SeriesKey><generic:Obs><generic:ObsDimension value="2026"/><generic:ObsValue value="123000"/></generic:Obs></generic:Series></message:DataSet>
</message:GenericData>"#
        .as_bytes();
    let res = extract_to_markdown(Some("xml"), sdmx).unwrap();
    assert_eq!(res.format, "sdmx");
    assert!(res.markdown.contains("SDMX-TEST"));

    let ocds = r#"{"version":"1.1","publisher":{"name":"デジタル庁"},"releases":[{"ocid":"ocds-jp-001","buyer":{"name":"デジタル庁"},"tender":{"title":"ガバメントクラウド調達","value":{"amount":50000000,"currency":"JPY"}}}]}"#.as_bytes();
    let res = extract_to_markdown(Some("json"), ocds).unwrap();
    assert_eq!(res.format, "open-data");
    assert!(res.markdown.contains("ocds-jp-001"));

    let jats = r#"<?xml version="1.0" encoding="UTF-8"?>
<article><front><article-meta><article-id pub-id-type="doi">10.5555/test</article-id><title-group><article-title>標準規格論文</article-title></title-group></article-meta></front></article>"#
        .as_bytes();
    let res = extract_to_markdown(Some("xml"), jats).unwrap();
    assert_eq!(res.format, "scholarly-xml");
    assert!(res.markdown.contains("標準規格論文"));

    let ixbrl = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:ix="http://www.xbrl.org/2013/inlineXBRL">
  <body><ix:nonFraction name="jpcrp_cor:NetSales" contextRef="CurrentYearDuration" unitRef="JPY">1000000</ix:nonFraction></body>
</html>"#
        .as_bytes();
    let res = extract_to_markdown(Some("xhtml"), ixbrl).unwrap();
    assert_eq!(res.format, "ixbrl");
    assert!(res.markdown.contains("jpcrp_cor:NetSales"));
}

#[test]
fn wave2_geospatial_and_disaster_end_to_end() {
    let sim = "G00,01,公共基準点測量,\nA00,\nA01,1,K1,35000.0,10000.0,10.0,\nA01,2,K2,35010.0,10000.0,10.5,\nA01,3,K3,35010.0,10010.0,11.0,\nA99,\nD00,1,A区画,1,\nB01,1,K1,\nB01,2,K2,\nB01,3,K3,\nD99,\nZ00,\n".as_bytes();
    let res = extract_to_markdown(Some("sim"), sim).unwrap();
    assert_eq!(res.format, "sima");
    assert!(res.markdown.contains("公共基準点測量"));
    let svg = export_svg(Some("sim"), sim).unwrap().unwrap();
    assert!(svg.contains("<path"));

    let jma = r#"<?xml version="1.0" encoding="UTF-8"?>
<Report xmlns="http://xml.kishou.go.jp/jmaxml1/">
  <Control><Title>地震情報</Title><DateTime>2026-12-10T01:00:00Z</DateTime><Status>通常</Status><PublishingOffice>気象庁</PublishingOffice></Control>
  <Head xmlns="http://xml.kishou.go.jp/jmaxml1/informationBasis1/"><InfoKind>震源・震度に関する情報</InfoKind><InfoKindVersion>1.0_0</InfoKindVersion><ReportDateTime>2026-12-10T10:00:00+09:00</ReportDateTime></Head>
</Report>"#
        .as_bytes();
    let res = extract_to_markdown(Some("xml"), jma).unwrap();
    assert_eq!(res.format, "jma-commons");
    assert!(res.markdown.contains("震源・震度に関する情報"));
}

#[test]
fn real_downloaded_public_samples_if_present() {
    let base = std::path::Path::new("/tmp/public-samples");
    if !base.exists() {
        return;
    }

    let kenshin = base.join("tokutei_kenshin_2024.zip");
    if kenshin.exists() {
        let bytes = std::fs::read(&kenshin).unwrap();
        let res = extract_to_markdown(Some("zip"), &bytes).unwrap();
        assert_eq!(res.format, "myna-zip");
        assert!(res.markdown.contains("01130012"));
        assert!(res.markdown.contains("協会健診センタ"));
    }

    let peppol = base.join("peppol-base-example.xml");
    if peppol.exists() {
        let bytes = std::fs::read(&peppol).unwrap();
        let res = extract_to_markdown(Some("xml"), &bytes).unwrap();
        assert_eq!(res.format, "jp-pint");
        assert!(res.markdown.contains("Snippet1"));
    }

    let jma = base.join("jma_sample.xml");
    if jma.exists() {
        let bytes = std::fs::read(&jma).unwrap();
        let res = extract_to_markdown(Some("xml"), &bytes).unwrap();
        assert_eq!(res.format, "jma-commons");
        assert!(res.markdown.contains("気象庁"));
    }

    let fgb = base.join("countries.fgb");
    if fgb.exists() {
        let bytes = std::fs::read(&fgb).unwrap();
        let res = extract_to_markdown(Some("fgb"), &bytes).unwrap();
        assert_eq!(res.format, "cloud-gis");
        assert!(res.markdown.contains("179 件") || res.markdown.contains("FlatGeobuf"));
        let svg = export_svg(Some("fgb"), &bytes).unwrap().unwrap();
        assert!(svg.contains("<rect"));
    }

    let jats = base.join("pmc_jats.xml");
    if jats.exists() {
        let bytes = std::fs::read(&jats).unwrap();
        let res = extract_to_markdown(Some("xml"), &bytes).unwrap();
        assert_eq!(res.format, "scholarly-xml");
        assert!(res.markdown.contains("JATS XML"));
    }
}

#[test]
fn tabular_formats_export_to_xlsx_workbooks() {
    let iryouhi = r#"<?xml version="1.0" encoding="UTF-8"?>
<医療費通知情報>
  <医療費明細>
    <受診年月>2026-11</受診年月>
    <療養を受けた者>佐藤花子</療養を受けた者>
    <区分>医科</区分>
    <医療機関等名称>関東総合病院</医療機関等名称>
    <支払った医療費の額>5400</支払った医療費の額>
  </医療費明細>
</医療費通知情報>"#
        .as_bytes();
    let wb = ibis_formats::myna_xml::open_workbook(iryouhi).unwrap();
    let xlsx = wb.source.save(&wb.presentation, Default::default()).unwrap();
    assert!(xlsx.starts_with(b"PK\x03\x04"));

    let sdmx = r#"<?xml version="1.0" encoding="UTF-8"?>
<message:GenericData xmlns:message="http://www.sdmx.org/resources/sdmxml/schemas/v2_1/message" xmlns:generic="http://www.sdmx.org/resources/sdmxml/schemas/v2_1/data/generic">
  <message:Header><message:ID>SDMX-WB</message:ID></message:Header>
  <message:DataSet><generic:Series><generic:SeriesKey><generic:Value id="IND" value="POP"/></generic:SeriesKey><generic:Obs><generic:ObsDimension value="2026"/><generic:ObsValue value="123000"/></generic:Obs></generic:Series></message:DataSet>
</message:GenericData>"#
        .as_bytes();
    let wb = ibis_formats::sdmx::open_workbook(sdmx).unwrap();
    let xlsx = wb.source.save(&wb.presentation, Default::default()).unwrap();
    assert!(xlsx.starts_with(b"PK\x03\x04"));

    let sim = "G00,01,測量,\nA01,1,K1,35000.0,10000.0,10.0,\nZ00,\n".as_bytes();
    let wb = ibis_formats::sima::open_workbook(sim).unwrap();
    let xlsx = wb.source.save(&wb.presentation, Default::default()).unwrap();
    assert!(xlsx.starts_with(b"PK\x03\x04"));

    let ubl = r#"<?xml version="1.0" encoding="UTF-8"?>
<Invoice xmlns="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2" xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2" xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">
  <cbc:ID>INV-1</cbc:ID>
  <cbc:IssueDate>2026-12-10</cbc:IssueDate>
  <cbc:DocumentCurrencyCode>JPY</cbc:DocumentCurrencyCode>
  <cac:InvoiceLine><cbc:ID>1</cbc:ID><cbc:InvoicedQuantity>2</cbc:InvoicedQuantity><cbc:LineExtensionAmount>2000</cbc:LineExtensionAmount><cac:Item><cbc:Name>品目A</cbc:Name></cac:Item><cac:Price><cbc:PriceAmount>1000</cbc:PriceAmount></cac:Price></cac:InvoiceLine>
</Invoice>"#
        .as_bytes();
    let wb = ibis_formats::jp_pint::invoice_to_workbook(ubl).unwrap();
    assert_eq!(wb.presentation.slides.len(), 2);
    let xlsx = wb.source.save(&wb.presentation, Default::default()).unwrap();
    assert!(xlsx.starts_with(b"PK\x03\x04"));
}

#[test]
fn iso20022_and_xbrl_oim_end_to_end() {
    let pain001 = r#"<?xml version="1.0" encoding="UTF-8"?>
<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pain.001.001.03">
  <CstmrCdtTrfInitn>
    <GrpHdr><MsgId>M1</MsgId><CreDtTm>2026-12-10T09:00:00Z</CreDtTm><NbOfTxs>1</NbOfTxs><CtrlSum>9800</CtrlSum></GrpHdr>
    <PmtInf><CdtTrfTxInf><PmtId><EndToEndId>E2E-1</EndToEndId></PmtId><Amt><InstdAmt Ccy="JPY">9800</InstdAmt></Amt><Cdtr><Nm>受取人</Nm></Cdtr></CdtTrfTxInf></PmtInf>
  </CstmrCdtTrfInitn>
</Document>"#
        .as_bytes();
    let res = extract_to_markdown(Some("xml"), pain001).unwrap();
    assert_eq!(res.format, "iso20022");
    assert!(res.markdown.contains("E2E-1"));
    let wb = ibis_formats::iso20022::open_workbook(pain001).unwrap();
    assert!(wb.source.save(&wb.presentation, Default::default()).unwrap().starts_with(b"PK\x03\x04"));

    let oim = br#"{"documentInfo":{"documentType":"https://xbrl.org/2021/xbrl-json"},"facts":{"f1":{"value":4200,"dimensions":{"concept":"eg:Assets","entity":"eg:Co","period":"2026-12-31","unit":"iso4217:JPY"}}}}"#;
    let res = extract_to_markdown(Some("json"), oim).unwrap();
    assert_eq!(res.format, "xbrl-oim");
    assert!(res.markdown.contains("eg:Assets"));
    let wb = ibis_formats::xbrl_oim::open_workbook(oim).unwrap();
    assert!(wb.source.save(&wb.presentation, Default::default()).unwrap().starts_with(b"PK\x03\x04"));
}
