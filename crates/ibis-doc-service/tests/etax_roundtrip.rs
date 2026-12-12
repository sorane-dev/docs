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
