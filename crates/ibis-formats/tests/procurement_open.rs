use ibis_formats::{Kind, open};

#[test]
fn opens_procurement_formats_via_ibis_formats_open() {
    // 1. EML -> Document
    let eml = b"From: a@example.jp\r\nSubject: Procurement Notice\r\n\r\nBody text\r\n";
    let opened = open(eml.to_vec()).expect("eml opens");
    assert_eq!(Kind::of(&opened.presentation), Kind::Document);

    // 2. CALS/EC XML -> Document
    let cals = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><report><基礎情報><工事名>橋梁点検</工事名></基礎情報></report>";
    let opened = open(cals.as_bytes().to_vec()).expect("cals xml opens");
    assert_eq!(Kind::of(&opened.presentation), Kind::Document);

    // 3. DXF -> Document
    let dxf = b"0\nSECTION\n2\nENTITIES\n0\nLINE\n8\nWALL\n10\n0\n20\n0\n11\n10\n21\n10\n0\nENDSEC\n0\nEOF\n";
    let opened = open(dxf.to_vec()).expect("dxf opens");
    assert_eq!(Kind::of(&opened.presentation), Kind::Document);

    // 4. GeoJSON -> Document
    let gj = r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"庁舎"},"geometry":{"type":"Point","coordinates":[139.75,35.68]}}]}"#;
    let opened = open(gj.as_bytes().to_vec()).expect("geojson opens");
    assert_eq!(Kind::of(&opened.presentation), Kind::Document);

    // 5. Synthetic Sanshiro (.jsd) -> Workbook
    let mut sheet_rec = vec![0u8; 10];
    sheet_rec[0..2].copy_from_slice(&0x000Au16.to_le_bytes());
    for u in "予算".encode_utf16() {
        sheet_rec.extend_from_slice(&u.to_le_bytes());
    }
    sheet_rec.extend_from_slice(&[0, 0]);
    let slen = sheet_rec.len() as u16;
    sheet_rec[2..4].copy_from_slice(&slen.to_le_bytes());
    let mut book = vec![0xff, 0xff];
    book.extend_from_slice(&sheet_rec);

    let mut sub = vec![0u8; 6];
    sub[0..2].copy_from_slice(&0x0001u16.to_le_bytes());
    sub[4..6].copy_from_slice(&0x0027u16.to_le_bytes());
    for u in "品目A".encode_utf16() {
        sub.extend_from_slice(&u.to_le_bytes());
    }
    sub.extend_from_slice(&[0, 0]);
    let sub_len = sub.len() as u16;
    sub[2..4].copy_from_slice(&sub_len.to_le_bytes());

    let mut ws = vec![0u8; 12];
    ws[0..2].copy_from_slice(&0x1000u16.to_le_bytes());
    ws[4..8].copy_from_slice(&5u32.to_le_bytes());
    ws.extend_from_slice(&sub);
    let ws_len = ws.len() as u16;
    ws[2..4].copy_from_slice(&ws_len.to_le_bytes());

    let jsd = ibis_ooxml::cfb::write(&[
        ibis_ooxml::cfb::Item::stream("Book", book),
        ibis_ooxml::cfb::Item::stream("WorkSheet1", ws),
        ibis_ooxml::cfb::Item::stream("WorkSheet2", vec![0u8; 8]),
    ]);
    let opened = open(jsd).expect("sanshiro opens as workbook");
    assert_eq!(Kind::of(&opened.presentation), Kind::Workbook);
    let sheet_count = opened
        .presentation
        .workbook
        .as_ref()
        .map(|w| w.sheets.len())
        .unwrap_or(opened.presentation.slides.len());
    assert_eq!(sheet_count, 2);

    // 6. Synthetic Hanako (.jhd) -> Presentation with shapes
    let mut vec_rec = vec![0u8; 32];
    vec_rec[0..4].copy_from_slice(&[0x01, 0x00, 0x01, 0x60]);
    vec_rec[4..6].copy_from_slice(&32u16.to_be_bytes());
    vec_rec[16..20].copy_from_slice(&100i32.to_be_bytes());
    vec_rec[20..24].copy_from_slice(&200i32.to_be_bytes());
    vec_rec[24..28].copy_from_slice(&500i32.to_be_bytes());
    vec_rec[28..32].copy_from_slice(&400i32.to_be_bytes());
    let jhd = ibis_ooxml::cfb::write(&[ibis_ooxml::cfb::Item::stream("FDMVector", vec_rec)]);
    let opened = open(jhd).expect("hanako opens as presentation");
    assert_eq!(Kind::of(&opened.presentation), Kind::Presentation);
    assert!(!opened.presentation.slides[0].shapes.is_empty());

    // 7. e-Tax XML (.xtx) -> Document
    let etax_bytes = include_bytes!("../../../test/fixtures/structured-preview/etax/life-insurance.xml");
    let opened = open(etax_bytes.to_vec()).expect("etax xml opens");
    assert_eq!(Kind::of(&opened.presentation), Kind::Document);

    // 8. CityGML / PLATEAU GML (.gml) -> Document
    let gml = r#"<?xml version="1.0" encoding="UTF-8"?>
<core:CityModel xmlns:core="http://www.opengis.net/citygml/2.0" xmlns:bldg="http://www.opengis.net/citygml/building/2.0" xmlns:gml="http://www.opengis.net/gml">
  <gml:name>Sample PLATEAU</gml:name>
  <core:cityObjectMember>
    <bldg:Building gml:id="bldg_1"><bldg:measuredHeight uom="m">12.0</bldg:measuredHeight></bldg:Building>
  </core:cityObjectMember>
</core:CityModel>"#;
    let opened = open(gml.as_bytes().to_vec()).expect("citygml opens");
    assert_eq!(Kind::of(&opened.presentation), Kind::Document);

    // 9. BIM/CIM IFC (.ifc) -> Document
    let ifc = "ISO-10303-21;\nHEADER;\nFILE_SCHEMA(('IFC4'));\nENDSEC;\nDATA;\n#1=IFCPROJECT('01',$,'Bridge',$,$,$,$,$,$);\nENDSEC;\nEND-ISO-10303-21;\n";
    let opened = open(ifc.as_bytes().to_vec()).expect("ifc opens");
    assert_eq!(Kind::of(&opened.presentation), Kind::Document);

    // 10. Microsoft Project MSPDI XML -> Document (with Gantt SVG)
    let mspdi = r#"<?xml version="1.0" encoding="UTF-8"?>
<Project xmlns="http://schemas.microsoft.com/project">
  <Title>工程表</Title>
  <Tasks><Task><UID>1</UID><ID>1</ID><Name>設計</Name><Start>2026-04-01T08:00:00</Start><Finish>2026-04-10T17:00:00</Finish><PercentComplete>50</PercentComplete></Task></Tasks>
</Project>"#;
    let opened = open(mspdi.as_bytes().to_vec()).expect("mspdi opens");
    assert_eq!(Kind::of(&opened.presentation), Kind::Document);

    // 11. Microsoft InfoPath Form XML -> Document
    let infopath = r#"<?xml version="1.0" encoding="UTF-8"?>
<?mso-infoPathSolution solutionVersion="1.0.0.0" name="申請書"?>
<myFields><applicant>職員A</applicant></myFields>"#;
    let opened = open(infopath.as_bytes().to_vec()).expect("infopath opens");
    assert_eq!(Kind::of(&opened.presentation), Kind::Document);

    // 12. Microsoft Publisher (.pub CFB) -> Document
    let mut quill = Vec::new();
    for u in "広報テスト".encode_utf16() {
        quill.extend_from_slice(&u.to_le_bytes());
    }
    let pub_cfb = ibis_ooxml::cfb::write(&[
        ibis_ooxml::cfb::Item::storage("Quill"),
        ibis_ooxml::cfb::Item::stream("Quill/CONTENTS", quill),
    ]);
    let opened = open(pub_cfb).expect("publisher opens");
    assert_eq!(Kind::of(&opened.presentation), Kind::Document);

    // 13. KML & GPX -> Document
    let kml = r#"<?xml version="1.0" encoding="UTF-8"?><kml xmlns="http://www.opengis.net/kml/2.2"><Placemark><name>地点</name><Point><coordinates>139.75,35.68,0</coordinates></Point></Placemark></kml>"#;
    let opened = open(kml.as_bytes().to_vec()).expect("kml opens");
    assert_eq!(Kind::of(&opened.presentation), Kind::Document);

    let gpx = r#"<?xml version="1.0" encoding="UTF-8"?><gpx version="1.1"><wpt lat="35.68" lon="139.75"><name>GP</name></wpt></gpx>"#;
    let opened = open(gpx.as_bytes().to_vec()).expect("gpx opens");
    assert_eq!(Kind::of(&opened.presentation), Kind::Document);

    // 14. Legacy Visio (.vsd CFB) -> Document
    let mut visio_doc = b"Visio (TM) Drawing\r\n\x00\x00\x00\x00\x00\x00\x0b\x00".to_vec();
    for u in "ネットワーク図\0".encode_utf16() {
        visio_doc.extend_from_slice(&u.to_le_bytes());
    }
    let vsd_cfb = ibis_ooxml::cfb::write(&[ibis_ooxml::cfb::Item::stream("VisioDocument", visio_doc)]);
    let opened = open(vsd_cfb).expect("vsd opens");
    assert_eq!(Kind::of(&opened.presentation), Kind::Document);

    // 15. Microsoft OneNote (.one) -> Document
    let mut one = vec![0u8; 1024];
    one[..16].copy_from_slice(&[
        0xE4, 0x52, 0x5C, 0x7B, 0x8C, 0xD8, 0xA7, 0x4D,
        0xAE, 0xB1, 0x53, 0x78, 0xD0, 0x29, 0x96, 0xD3,
    ]);
    for u in "会議ノート\r".encode_utf16() {
        one.extend_from_slice(&u.to_le_bytes());
    }
    let opened = open(one).expect("onenote opens");
    assert_eq!(Kind::of(&opened.presentation), Kind::Document);

    // 16. 3D Mesh (.obj) & PIM (.ics, .vcf) -> Document
    let obj = b"o Box\nv 0 0 0\nv 1 0 0\nv 1 1 0\nf 1 2 3\n";
    let opened = open(obj.to_vec()).expect("obj opens");
    assert_eq!(Kind::of(&opened.presentation), Kind::Document);

    let ics = b"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:Event\r\nDTSTART:20260401T090000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let opened = open(ics.to_vec()).expect("ics opens");
    assert_eq!(Kind::of(&opened.presentation), Kind::Document);

    // 17. Extension registration checks
    // ZIP is offered by the picker; the archive's contents determine its kind.
    assert!(Kind::OPENABLE_EXTENSIONS.contains(&"zip"));
    assert_eq!(Kind::from_extension("zip"), None);
    for ext in ["dxf", "sfc", "jww", "geojson", "shp", "kml", "kmz", "gpx", "eml", "msg", "mbox", "lzh", "7z", "xtx", "gml", "ifc", "idml", "mpp", "mpx", "xsn", "pub", "vsd", "one", "onepkg", "onetoc2", "pages", "numbers", "key", "stl", "obj", "glb", "ics", "vcf", "p7s", "drawio", "dio", "dot", "xbrl", "tex", "adoc", "rst", "ttf", "otf"] {
        assert_eq!(Kind::from_extension(ext), Some(Kind::Document), "ext {ext}");
        assert!(Kind::OPENABLE_EXTENSIONS.contains(&ext), "openable {ext}");
    }
    for ext in ["jhd", "jhb"] {
        assert_eq!(Kind::from_extension(ext), Some(Kind::Presentation), "ext {ext}");
        assert!(Kind::OPENABLE_EXTENSIONS.contains(&ext), "openable {ext}");
    }
    for ext in ["jsd", "jst", "dbf", "mdb"] {
        assert_eq!(Kind::from_extension(ext), Some(Kind::Workbook), "ext {ext}");
        assert!(Kind::OPENABLE_EXTENSIONS.contains(&ext), "openable {ext}");
    }
}

#[test]
fn rejects_corrupt_and_extreme_inputs_without_panicking() {
    let corrupt_cfb = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1\x00\x00\x00\x00\xFF\xFF\xFF\xFF".to_vec();
    let _ = open(corrupt_cfb);

    let corrupt_7z = b"\x37\x7A\xBC\xAF\x27\x1C\x00\x04\xFF\xFF".to_vec();
    assert!(ibis_formats::archive::to_markdown(&corrupt_7z).is_err());

    let corrupt_lzh = b"\x16\x00-lh5-\xFF\xFF\xFF\xFF\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00".to_vec();
    assert!(ibis_formats::archive::to_markdown(&corrupt_lzh).is_err());

    let mut corrupt_glb = b"glTF".to_vec();
    corrupt_glb.extend_from_slice(&2u32.to_le_bytes());
    corrupt_glb.extend_from_slice(&100u32.to_le_bytes());
    corrupt_glb.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    corrupt_glb.extend_from_slice(b"JSON");
    let _ = ibis_formats::model3d::to_svg(&corrupt_glb);

    let nan_obj = b"v NaN Infinity -Infinity\nv 0 0 0\nv 1 0 0\nf 1 2 3\n";
    let svg = ibis_formats::model3d::to_svg(nan_obj).expect("nan obj svg does not panic");
    assert!(svg.contains("<svg"));

    let _ = ibis_formats::pim::to_markdown(b"\x30\x04\x06\x02\x2a\x86");
}

#[test]
fn roundtrips_converted_ooxml_for_project_idml_pub_vsd() {
    // 1. MS Project -> XLSX -> reopen + extract
    let mspdi = br#"<?xml version="1.0" encoding="UTF-8"?>
<Project xmlns="http://schemas.microsoft.com/project">
  <Title>Roundtrip Project</Title>
  <Tasks>
    <Task><UID>1</UID><ID>1</ID><Name>Phase A</Name><Start>2026-06-01T09:00:00</Start><Finish>2026-06-10T18:00:00</Finish><PercentComplete>40</PercentComplete></Task>
  </Tasks>
</Project>"#;
    let opened_xlsx = ibis_formats::ms_project::open_workbook(mspdi).expect("ms_project open_workbook");
    let xlsx_bytes = opened_xlsx.source.save(&opened_xlsx.presentation, Default::default()).expect("save xlsx");
    let reopened = open(xlsx_bytes.clone()).expect("reopen xlsx");
    assert_eq!(Kind::of(&reopened.presentation), Kind::Workbook);
    let md = ibis_formats::extract::extract_to_markdown(Some("xlsx"), &xlsx_bytes).expect("extract xlsx");
    assert!(md.markdown.contains("Phase A"));

    // 2. Multi-spread IDML -> multi-slide PPTX -> reopen + extract
    let mut w = ibis_ooxml::zip::Writer::new();
    let meta = ibis_ooxml::zip::EntryMeta::default();
    w.add("mimetype", meta, b"application/vnd.adobe.indesign-idml-package").unwrap();
    w.add(
        "designmap.xml",
        meta,
        br#"<?xml version="1.0" encoding="UTF-8"?><Document xmlns:idPkg="http://ns.adobe.com/AdobeInDesign/idml/1.0/packaging" Name="Catalog"><idPkg:Spread src="Spreads/Spread_1.xml"/><idPkg:Spread src="Spreads/Spread_2.xml"/></Document>"#,
    ).unwrap();
    w.add(
        "Spreads/Spread_1.xml",
        meta,
        br#"<?xml version="1.0" encoding="UTF-8"?><idPkg:Spread xmlns:idPkg="http://ns.adobe.com/AdobeInDesign/idml/1.0/packaging"><Spread Self="s1"><Page GeometricBounds="0 0 400 300"/></Spread></idPkg:Spread>"#,
    ).unwrap();
    w.add(
        "Spreads/Spread_2.xml",
        meta,
        br#"<?xml version="1.0" encoding="UTF-8"?><idPkg:Spread xmlns:idPkg="http://ns.adobe.com/AdobeInDesign/idml/1.0/packaging"><Spread Self="s2"><Page GeometricBounds="0 0 400 300"/></Spread></idPkg:Spread>"#,
    ).unwrap();
    let idml_bytes = w.finish().unwrap();
    let opened_idml = ibis_formats::idml::open_presentation(&idml_bytes).expect("idml open_presentation");
    assert_eq!(opened_idml.presentation.slides.len(), 2);
    let pptx_bytes = opened_idml.source.save(&opened_idml.presentation, Default::default()).expect("save idml pptx");
    let reopened_idml = open(pptx_bytes).expect("reopen idml pptx");
    assert_eq!(Kind::of(&reopened_idml.presentation), Kind::Presentation);

    // 3. VSD -> PPTX -> reopen
    let mut visio_doc = b"Visio (TM) Drawing\r\n\x00\x00\x00\x00\x00\x00\x0b\x00".to_vec();
    for u in "Gateway\0Switch\0".encode_utf16() {
        visio_doc.extend_from_slice(&u.to_le_bytes());
    }
    let vsd_cfb = ibis_ooxml::cfb::write(&[ibis_ooxml::cfb::Item::stream("VisioDocument", visio_doc)]);
    let opened_vsd = ibis_formats::vsd::open_presentation(&vsd_cfb).expect("vsd open_presentation");
    let vsd_pptx = opened_vsd.source.save(&opened_vsd.presentation, Default::default()).expect("save vsd pptx");
    let reopened_vsd = open(vsd_pptx).expect("reopen vsd pptx");
    assert_eq!(Kind::of(&reopened_vsd.presentation), Kind::Presentation);
}

#[test]
fn fuzz_mutated_and_random_inputs_never_panic() {
    let prefixes: &[&[u8]] = &[
        b"",
        b"PK\x03\x04",
        b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1",
        b"glTF\x02\x00\x00\x00",
        b"ISO-10303-21;",
        b"<?xml version=\"1.0\"?>",
        b"solid fuzz\n",
        b"BEGIN:VCALENDAR\r\n",
        b"BEGIN:VCARD\r\n",
        b"\x37\x7A\xBC\xAF\x27\x1C",
        b"\x16\x00-lh5-",
        b"\x78\x9f\x3e\x22\x00\x00",
        b"MPX,",
        b"\x30\x80\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x07\x02",
    ];
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next_byte = || -> u8 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed & 0xFF) as u8
    };

    for iter in 0..224 {
        let prefix = prefixes[iter % prefixes.len()];
        let extra_len = (iter * 17) % 256;
        let mut buf = prefix.to_vec();
        for _ in 0..extra_len {
            buf.push(next_byte());
        }
        let _ = open(buf.clone());
        let _ = ibis_formats::extract::extract_to_markdown(None, &buf);
        let _ = ibis_formats::model3d::to_svg(&buf);
        let _ = ibis_formats::iwork::inspect_iwork(&buf);
        let _ = ibis_formats::pim::to_markdown(&buf);
        let _ = ibis_formats::vsd::to_markdown(&buf);
        let _ = ibis_formats::ms_project::to_markdown(&buf);
    }
}
