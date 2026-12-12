use std::collections::BTreeMap;

use sorane_etax::{
    ConsumptionTaxDraft, CorporateTaxDraft, EtaxFormDraft, EtaxHeader, IncomeTaxDraft, TaxDomain,
    XtxPackage, inspect_etax_certificates, validate_xtx_xml,
};

#[test]
fn sorane_etax_generated_koa110_roundtrips_through_ibis_formats_etax_preview() {
    let life_xml =
        include_bytes!("../../../test/fixtures/structured-preview/etax/life-insurance.xml");
    let gen_xml = r#"<GENSEN>
  <SHIHARAISHA_NM>テスト株式会社</SHIHARAISHA_NM>
  <SHIHARAI_KINGAKU>5400000</SHIHARAI_KINGAKU>
  <GENSEN_CHOSHU>180000</GENSEN_CHOSHU>
  <SHAKAI_HOKEN>780000</SHAKAI_HOKEN>
</GENSEN>"#
        .as_bytes();
    let iryo_xml = br#"<IRYO>
  <MEISAI><IRYO_HI>160000</IRYO_HI><HOTEN_GAKU>20000</HOTEN_GAKU></MEISAI>
</IRYO>"#;

    let report = inspect_etax_certificates(&[life_xml, gen_xml, iryo_xml]).unwrap();
    assert_eq!(report.salary_income_yen, 5_400_000);
    assert_eq!(report.withheld_tax_yen, 180_000);
    assert_eq!(report.social_insurance_yen, 780_000);
    assert_eq!(report.medical_expense_yen, 140_000);
    assert_eq!(report.medical_deduction_yen, 40_000);

    let draft = IncomeTaxDraft::from_mixed_xmls(2026, &[life_xml, gen_xml, iryo_xml]).unwrap();
    let mut claims = BTreeMap::new();
    claims.insert("full_name".to_string(), "空音 太郎".to_string());
    claims.insert("address".to_string(), "東京都千代田区1-1-1".to_string());
    claims.insert("etax_user_id".to_string(), "1234567890123456".to_string());
    let mut header = EtaxHeader::from_vc_claims(&claims);
    header.zeimusho_cd = Some("01101".to_string());
    header.zeimusho_nm = Some("麹町".to_string());

    let pkg = XtxPackage {
        domain: TaxDomain::Shotoku,
        header,
        forms: vec![EtaxFormDraft::Koa110(draft).to_xtx_content_form()],
    };
    let xtx = pkg.build_unsigned_xml().unwrap();
    let val = validate_xtx_xml(&xtx).unwrap();
    assert!(val.valid, "issues: {:?}", val.issues);
    assert_eq!(val.domain.as_deref(), Some("shotoku"));

    assert!(ibis_formats::etax::is_etax(&xtx));
    let parsed = ibis_formats::etax::inspect_etax(&xtx).unwrap();
    assert_eq!(parsed.root_tag, "DATA");
    assert!(parsed.fields.iter().any(|f| f.path.starts_with("CONTENTS/KOA110/")));
    assert!(parsed.fields.iter().any(|f| f.value == "空音 太郎"));

    let md = ibis_formats::etax::to_markdown(&xtx).unwrap();
    assert!(md.contains("空音 太郎"));
    assert!(md.contains("KOA110"));

    let svg = ibis_formats::etax::to_svg(&xtx).unwrap();
    assert!(svg.starts_with("<svg "));
    assert!(svg.contains("空音 太郎"));
    assert!(svg.contains("KOA110"));
}

#[test]
fn sorane_etax_shz010_and_hoz600_roundtrip_through_ibis_formats_etax_preview() {
    let shz = ConsumptionTaxDraft {
        taxable_sales_yen: 12_000_000,
        taxable_purchases_yen: 4_500_000,
        invoice_reg_number: Some("T1234567890123".to_string()),
    };
    let hoz = CorporateTaxDraft {
        corporate_number: Some("1234567890123".to_string()),
        taxable_income_yen: 8_000_000,
        corporate_tax_yen: 1_200_000,
    };
    let koa210 = sorane_etax::BlueReturnFinancialDraft {
        tax_year: 2026,
        business_revenue_yen: 9_000_000,
        cost_of_sales_yen: 1_500_000,
        expenses_yen: 2_000_000,
        blue_return_deduction_yen: 650_000,
    };
    assert_eq!(koa210.net_business_income_yen(), 4_850_000);
    let koa220 = sorane_etax::IncomeExpenseStatementDraft {
        tax_year: 2026,
        business_revenue_yen: 4_000_000,
        cost_of_sales_yen: 500_000,
        expenses_yen: 800_000,
    };
    assert_eq!(koa220.net_business_income_yen(), 2_700_000);

    for (domain, draft, expected_form) in [
        (TaxDomain::Shohi, EtaxFormDraft::Shz010(shz), "SHZ010"),
        (TaxDomain::Hojin, EtaxFormDraft::Hoz600(hoz), "HOZ600"),
        (TaxDomain::Shotoku, EtaxFormDraft::Koa210(koa210), "KOA210"),
        (TaxDomain::Shotoku, EtaxFormDraft::Koa220(koa220), "KOA220"),
    ] {
        let pkg = XtxPackage {
            domain,
            header: EtaxHeader {
                nozeisha_id: Some("1234567890123456".to_string()),
                nozeisha_nm: "空音商事株式会社".to_string(),
                nozeisha_kana: None,
                nozeisha_adr: Some("東京都港区1-2-3".to_string()),
                zeimusho_cd: Some("01105".to_string()),
                zeimusho_nm: Some("芝".to_string()),
                teisyutsu_date: Some("2026-05-31".to_string()),
                tetsuzuki_cd: None,
                tetsuzuki_nm: None,
            },
            forms: vec![draft.to_xtx_content_form()],
        };
        let xtx = pkg.build_unsigned_xml().unwrap();
        let val = validate_xtx_xml(&xtx).unwrap();
        assert!(val.valid, "issues: {:?}", val.issues);
        assert!(ibis_formats::etax::is_etax(&xtx));
        let md = ibis_formats::etax::to_markdown(&xtx).unwrap();
        assert!(md.contains(expected_form));
        assert!(md.contains("空音商事株式会社"));
        let svg = ibis_formats::etax::to_svg(&xtx).unwrap();
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains(expected_form));
    }
}

#[test]
fn signed_xtx_eltax_and_tax_estimate_roundtrip_with_binding_ir_crosswalk() {
    use ibis_formats::binding_ir::{
        Crosswalk, DocumentPayload, Provenance, TrustLevel, apply_crosswalk, json_get_path,
    };
    use sorane_egov_filing::{FilingError, XmlSigner};
    use sorane_etax::{
        EltaxHeader, EltaxPackage, SalaryPaymentReportDraft, XtxContentForm, parse_withholding_slip,
        validate_eltax_xml,
    };

    const TEST_CERT_DER: &[u8] =
        include_bytes!("../../ibis-pdf/tests/fixtures/signatures/synthetic-signing-cert.der");
    struct MockCertSigner;
    impl XmlSigner for MockCertSigner {
        fn sign_rsa_sha256(&self, _signed_info_c14n: &[u8]) -> Result<Vec<u8>, FilingError> {
            Ok(vec![0x01, 0x02, 0x03, 0x04])
        }
        fn certificate_der(&self) -> &[u8] {
            TEST_CERT_DER
        }
    }

    let life_xml =
        include_bytes!("../../../test/fixtures/structured-preview/etax/life-insurance.xml");
    let gen_xml = r#"<GENSEN>
  <SHIHARAISHA_NM>空音株式会社</SHIHARAISHA_NM>
  <SHIHARAI_KINGAKU>6000000</SHIHARAI_KINGAKU>
  <GENSEN_CHOSHU>180000</GENSEN_CHOSHU>
  <SHAKAI_HOKEN>850000</SHAKAI_HOKEN>
</GENSEN>"#
        .as_bytes();

    let draft = IncomeTaxDraft::from_mixed_xmls(2026, &[life_xml, gen_xml]).unwrap();
    let est = draft.estimate_tax();
    assert_eq!(est.salary_deduction_yen, 1_640_000);
    assert_eq!(est.salary_income_after_deduction_yen, 4_360_000);
    assert!(est.taxable_income_yen > 0);
    assert!(est.total_tax_yen > 0);

    // Signed .xtx -> ibis_formats::etax signature inspection
    let pkg = XtxPackage {
        domain: TaxDomain::Shotoku,
        header: EtaxHeader {
            nozeisha_id: Some("1234567890123456".into()),
            nozeisha_nm: "空音 太郎".into(),
            nozeisha_kana: None,
            nozeisha_adr: Some("東京都千代田区1-1-1".into()),
            zeimusho_cd: Some("01101".into()),
            zeimusho_nm: Some("麹町".into()),
            teisyutsu_date: Some("2026-12-11".into()),
            tetsuzuki_cd: None,
            tetsuzuki_nm: None,
        },
        forms: vec![EtaxFormDraft::Koa110(draft).to_xtx_content_form()],
    };
    let signed_xtx = pkg.build_signed_xml(&MockCertSigner, Some("Sig1")).unwrap();
    let val = validate_xtx_xml(&signed_xtx).unwrap();
    assert!(val.valid && val.has_signature);

    let parsed = ibis_formats::etax::inspect_etax(&signed_xtx).unwrap();
    let sig = parsed.signature.expect("signature info should be extracted");
    assert!(sig.has_x509);
    let md = ibis_formats::etax::to_markdown(&signed_xtx).unwrap();
    assert!(md.contains("電子署名 (XMLDSig)"));

    // eLTAX R0100 round-trip
    let slip = parse_withholding_slip(gen_xml).unwrap();
    let r0100 = SalaryPaymentReportDraft::from_withholding_slip(2026, "空音 太郎", &slip);
    let eltax_pkg = EltaxPackage {
        header: EltaxHeader {
            riyosha_id: Some("12345678901".into()),
            name: "空音株式会社".into(),
            address: Some("東京都千代田区1-1-1".into()),
            municipality_code: Some("131016".into()),
            municipality_name: Some("東京都千代田区".into()),
            teisyutsu_date: Some("2026-01-31".into()),
        },
        forms: vec![XtxContentForm {
            form_id: "R0100".into(),
            xml_fragment: r0100.build_r0100_fragment(),
        }],
    };
    let eltax_bytes = eltax_pkg.build_unsigned_xml().unwrap();
    assert!(validate_eltax_xml(&eltax_bytes).unwrap().valid);
    assert!(ibis_formats::etax::is_etax(&eltax_bytes));
    let eltax_md = ibis_formats::etax::to_markdown(&eltax_bytes).unwrap();
    assert!(eltax_md.contains("eLTAX"));
    assert!(eltax_md.contains("空音株式会社"));

    // Binding IR crosswalk from e-Tax report payload -> year-end adjustment target payload
    let report = inspect_etax_certificates(&[life_xml, gen_xml]).unwrap();
    let mut prov = BTreeMap::new();
    prov.insert(
        "deductions.life_insurance_yen".to_string(),
        Provenance {
            source_id: "life-insurance.xml".to_string(),
            source_sha256: String::new(),
            anchor: "TEG800".to_string(),
            trust: TrustLevel::Extracted,
        },
    );
    let src_payload = DocumentPayload {
        spec_id: "etax.certificates.v1".to_string(),
        data: serde_json::json!({
            "income": { "salary_income_yen": report.salary_income_yen },
            "deductions": { "life_insurance_yen": report.life_insurance_yen },
        }),
        provenance: prov,
        diagnostics: Vec::new(),
    };
    let mut mappings = BTreeMap::new();
    mappings.insert(
        "salary.total_yen".to_string(),
        "income.salary_income_yen".to_string(),
    );
    mappings.insert(
        "life_insurance.total_yen".to_string(),
        "deductions.life_insurance_yen".to_string(),
    );
    let crosswalk = Crosswalk {
        id: "nta.insurance_deduction_sheet.v1".to_string(),
        mappings,
    };
    let target = apply_crosswalk(&src_payload, &crosswalk);
    assert_eq!(target.spec_id, "nta.insurance_deduction_sheet.v1");
    assert_eq!(
        json_get_path(&target.data, "salary.total_yen").and_then(|v| v.as_u64()),
        Some(6_000_000)
    );
    assert_eq!(
        json_get_path(&target.data, "life_insurance.total_yen").and_then(|v| v.as_u64()),
        Some(report.life_insurance_yen)
    );
}

#[test]
fn mcp_inspect_etax_crosswalk_and_build_eltax_xtx() {
    use ibis_doc_service::{Limits, Service};
    use serde_json::json;
    use tempfile::TempDir;

    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let life_path = dir.join("life.xml");
    let gen_path = dir.join("gensen.xml");
    let out_eltax = dir.join("eltax_r0100.xml");

    std::fs::write(
        &life_path,
        include_bytes!("../../../test/fixtures/structured-preview/etax/life-insurance.xml"),
    )
    .unwrap();
    std::fs::write(
        &gen_path,
        r#"<GENSEN>
  <SHIHARAISHA_NM>空音株式会社</SHIHARAISHA_NM>
  <SHIHARAI_KINGAKU>5000000</SHIHARAI_KINGAKU>
  <GENSEN_CHOSHU>150000</GENSEN_CHOSHU>
  <SHAKAI_HOKEN>700000</SHAKAI_HOKEN>
</GENSEN>"#,
    )
    .unwrap();

    let mut service = Service::new(&[dir], false, Limits::default());
    let inspected = service
        .call(
            "app_inspect_etax_deduction",
            &json!({
                "paths": [life_path, gen_path],
                "include_binding_payload": true,
                "crosswalk_preset": "nta_insurance",
            }),
        )
        .unwrap();
    assert_eq!(inspected["salary_income_yen"], 5_000_000);
    assert!(inspected["tax_estimate"]["taxable_income_yen"].as_u64().unwrap() > 0);
    assert_eq!(
        inspected["crosswalk_payload"]["spec_id"],
        "nta.insurance_deduction_sheet.v1"
    );
    assert_eq!(
        inspected["crosswalk_payload"]["data"]["salary"]["total_yen"],
        5_000_000
    );

    let built = service
        .call(
            "app_build_etax_xtx",
            &json!({
                "domain": "eltax",
                "vc_claims": {
                    "full_name": "空音株式会社",
                    "address": "東京都千代田区1-1-1",
                    "etax_user_id": "12345678901"
                },
                "drafts": [{
                    "type": "r0100",
                    "tax_year": 2026,
                    "payer_name": "空音株式会社",
                    "recipient_name": "空音 太郎",
                    "payment_amount_yen": 5000000,
                    "withheld_tax_yen": 150000,
                    "social_insurance_yen": 700000
                }],
                "output_path": out_eltax
            }),
        )
        .unwrap();
    assert_eq!(built["validation"]["valid"], true);
    assert_eq!(built["validation"]["domain"], "eltax");
    let written = std::fs::read(&out_eltax).unwrap();
    assert!(ibis_formats::etax::is_etax(&written));
}

