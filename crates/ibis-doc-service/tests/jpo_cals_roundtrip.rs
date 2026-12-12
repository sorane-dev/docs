use sorane_egov_filing::{
    CalsDeliveryPackage, CalsDrawingEntry, CalsPhotoEntry, CalsProjectMeta, CalsReportEntry,
    DetectedFormat, JpoPatentDraft, PreflightProfile, inspect_submission_file,
};

#[test]
fn jpo_patent_draft_roundtrips_through_ibis_formats_jpo_xml() {
    let md = "# 技術分野\n本発明は電子文書の検証技術に関する。\n# 実施形態\n署名検証ステップを実行する。\n# 特許請求の範囲\n- 電子文書と公開鍵とを受け取るステップと、署名を検証するステップとを含む方法。\n# 要約\n高速かつ安全な署名検証を提供する。";
    let draft = JpoPatentDraft::from_markdown("電子署名検証方法", "空音株式会社", md);
    assert!(draft.validate().is_empty());

    let st96_xml = draft.build_st96_xml().unwrap();
    assert!(ibis_formats::jpo_xml::is_jpo_xml(&st96_xml));
    let rendered = ibis_formats::jpo_xml::to_markdown(&st96_xml).unwrap();
    assert!(rendered.contains("電子署名検証方法"));
    assert!(rendered.contains("電子文書と公開鍵"));

    let html = draft.build_internet_shutsugan_html();
    assert!(html.contains("【書類名】明細書"));
    assert!(html.contains("【請求項1】"));
}

#[test]
fn cals_delivery_package_roundtrips_through_ibis_formats_cals_xml_and_preflight() {
    let pkg = CalsDeliveryPackage {
        meta: CalsProjectMeta {
            project_name: "令和8年度橋梁補修工事".into(),
            project_number: Some("B-2026-01".into()),
            contractor_name: "空音建設株式会社".into(),
            ordering_agency: "国土交通省".into(),
            completion_date: Some("2026-12-01".into()),
        },
        drawings: vec![CalsDrawingEntry {
            file_name: "DWG001.P21".into(),
            title: "一般図".into(),
            drawing_number: "D-01".into(),
            bytes: b"ISO-10303-21;\nEND-ISO-10303-21;".to_vec(),
        }],
        photos: vec![CalsPhotoEntry {
            file_name: "P000001.JPG".into(),
            title: "施工前全景".into(),
            shooting_date: "2026-05-01".into(),
            location: Some("A1橋台".into()),
            bytes: vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10],
        }],
        reports: vec![CalsReportEntry {
            file_name: "REP001.PDF".into(),
            title: "完成検査報告書".into(),
            bytes: b"%PDF-1.7\n/FontFile2\n/Outlines\n%%EOF".to_vec(),
        }],
    };

    let preflight = pkg.preflight();
    assert!(preflight.valid, "issues: {:?}", preflight.issues);
    assert_eq!(preflight.files[0].detected_format, DetectedFormat::Sxf);
    assert_eq!(preflight.files[1].detected_format, DetectedFormat::Jpeg);
    assert_eq!(preflight.files[2].detected_format, DetectedFormat::Pdf);

    let index_c = pkg.build_index_c_xml();
    assert!(ibis_formats::cals_xml::is_cals_xml(index_c.as_bytes()));
    let md_index = ibis_formats::cals_xml::to_markdown(index_c.as_bytes()).unwrap();
    assert!(md_index.contains("令和8年度橋梁補修工事"));

    let drawing_xml = pkg.build_drawing_xml();
    assert!(ibis_formats::cals_xml::is_cals_xml(drawing_xml.as_bytes()));

    let photo_xml = pkg.build_photo_xml();
    assert!(ibis_formats::cals_xml::is_cals_xml(photo_xml.as_bytes()));

    let zip = pkg.build_delivery_zip().unwrap();
    assert!(zip.starts_with(b"PK\x03\x04"));

    // Preflight catches non-embedded fonts in PDF
    let bad_pdf = inspect_submission_file(
        "unsigned_report.pdf",
        b"%PDF-1.4\n%%EOF",
        PreflightProfile::GenericPdfSubmission,
    );
    assert!(
        bad_pdf
            .issues
            .iter()
            .any(|i| i.code == "PDF_FONTS_NOT_EMBEDDED")
    );
}
