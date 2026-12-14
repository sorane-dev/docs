use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use sorane_egov_filing::{FilingError, XmlSigner, iso_to_wareki, sign_xml_sha256_with_target};

/// NTA e-Tax XML namespace domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaxDomain {
    /// 所得税 (`http://xml.e-tax.nta.go.jp/XSD/shotoku`)
    Shotoku,
    /// 法人税 (`http://xml.e-tax.nta.go.jp/XSD/hojin`)
    Hojin,
    /// 消費税 (`http://xml.e-tax.nta.go.jp/XSD/shohi`)
    Shohi,
    /// 申請・届出 (`http://xml.e-tax.nta.go.jp/XSD/shinsei`)
    Shinsei,
    /// 共通 (`http://xml.e-tax.nta.go.jp/XSD/kyotsu`)
    Kyotsu,
}

impl TaxDomain {
    pub fn namespace_uri(self) -> &'static str {
        match self {
            Self::Shotoku => "http://xml.e-tax.nta.go.jp/XSD/shotoku",
            Self::Hojin => "http://xml.e-tax.nta.go.jp/XSD/hojin",
            Self::Shohi => "http://xml.e-tax.nta.go.jp/XSD/shohi",
            Self::Shinsei => "http://xml.e-tax.nta.go.jp/XSD/shinsei",
            Self::Kyotsu => "http://xml.e-tax.nta.go.jp/XSD/kyotsu",
        }
    }
}

/// Taxpayer and submission header (`<IT>`) inside an e-Tax `.xtx` `<DATA>` envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EtaxHeader {
    /// 16-digit 利用者識別番号 (optional for unsigned drafts).
    #[serde(default)]
    pub nozeisha_id: Option<String>,
    /// 納税者氏名・名称 (`NOZEISHA_NM`).
    pub nozeisha_nm: String,
    /// 納税者カナ (`NOZEISHA_NM_KN`).
    #[serde(default)]
    pub nozeisha_kana: Option<String>,
    /// 納税者住所・所在地 (`NOZEISHA_ADR`).
    #[serde(default)]
    pub nozeisha_adr: Option<String>,
    /// 提出先税務署コード (`zeimusho_CD`) と税務署名.
    #[serde(default)]
    pub zeimusho_cd: Option<String>,
    #[serde(default)]
    pub zeimusho_nm: Option<String>,
    /// 提出年月日 (`YYYY-MM-DD`, converted to `<gen:era>/<gen:yy>/<gen:mm>/<gen:dd>`).
    #[serde(default)]
    pub teisyutsu_date: Option<String>,
    /// 手続ID (e.g. `RSH0010`).
    #[serde(default)]
    pub tetsuzuki_cd: Option<String>,
    /// 手続名称.
    #[serde(default)]
    pub tetsuzuki_nm: Option<String>,
}

impl EtaxHeader {
    /// Populate an [`EtaxHeader`] from canonical `sorane-vc` claims.
    pub fn from_vc_claims(claims: &BTreeMap<String, String>) -> Self {
        let name = sorane_egov_filing::resolve_claim_value(claims, "full_name")
            .or_else(|| claims.get("organization_name").cloned())
            .unwrap_or_default();
        let addr = sorane_egov_filing::resolve_claim_value(claims, "address.full");
        Self {
            nozeisha_id: claims.get("nozeisha_id").cloned(),
            nozeisha_nm: name,
            nozeisha_kana: claims.get("full_name_kana").cloned(),
            nozeisha_adr: addr,
            zeimusho_cd: claims.get("zeimusho_cd").cloned(),
            zeimusho_nm: claims.get("zeimusho_nm").cloned(),
            teisyutsu_date: claims.get("teisyutsu_date").cloned(),
            tetsuzuki_cd: None,
            tetsuzuki_nm: None,
        }
    }
}

/// Form or attachment XML block embedded inside `<CONTENTS>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XtxContentForm {
    pub form_id: String,
    pub xml_fragment: String,
}

/// Builder for NTA e-Tax `.xtx` `<DATA>` documents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XtxPackage {
    pub domain: TaxDomain,
    pub header: EtaxHeader,
    pub forms: Vec<XtxContentForm>,
}

impl XtxPackage {
    /// Build an unsigned `.xtx` XML document.
    pub fn build_unsigned_xml(&self) -> Result<Vec<u8>, FilingError> {
        if self.header.nozeisha_nm.trim().is_empty() {
            return Err(FilingError::InvalidInput(
                "nozeisha_nm (納税者氏名・名称) must not be empty".into(),
            ));
        }
        if self.forms.is_empty() {
            return Err(FilingError::InvalidInput(
                "at least one form fragment is required in XtxPackage".into(),
            ));
        }

        let ns = self.domain.namespace_uri();
        let mut xml = String::new();
        let _ = writeln!(xml, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
        let _ = writeln!(xml, "<DATA xmlns=\"{ns}\">");
        let _ = writeln!(
            xml,
            "  <IT Id=\"IT\" xmlns:gen=\"http://xml.e-tax.nta.go.jp/XSD/general\">"
        );
        if let Some(id) = &self.header.nozeisha_id
            && !id.trim().is_empty()
        {
            let _ = writeln!(xml, "    <NOZEISHA_ID>{}</NOZEISHA_ID>", escape_xml(id.trim()));
        }
        if let Some(kana) = &self.header.nozeisha_kana
            && !kana.trim().is_empty()
        {
            let _ = writeln!(
                xml,
                "    <NOZEISHA_NM_KN>{}</NOZEISHA_NM_KN>",
                escape_xml(kana.trim())
            );
        }
        let _ = writeln!(
            xml,
            "    <NOZEISHA_NM>{}</NOZEISHA_NM>",
            escape_xml(self.header.nozeisha_nm.trim())
        );
        if let Some(adr) = &self.header.nozeisha_adr
            && !adr.trim().is_empty()
        {
            let _ = writeln!(
                xml,
                "    <NOZEISHA_ADR>{}</NOZEISHA_ADR>",
                escape_xml(adr.trim())
            );
        }
        if let Some(day) = &self.header.teisyutsu_date
            && let Some((era, yy, mm, dd)) = iso_to_wareki(day)
        {
            let _ = writeln!(
                xml,
                "    <TEISYUTSU_DAY><gen:era>{era}</gen:era><gen:yy>{yy:02}</gen:yy><gen:mm>{mm:02}</gen:mm><gen:dd>{dd:02}</gen:dd></TEISYUTSU_DAY>"
            );
        }
        if let Some(znm) = &self.header.zeimusho_nm
            && !znm.trim().is_empty()
        {
            if let Some(zcd) = &self.header.zeimusho_cd {
                let _ = writeln!(
                    xml,
                    "    <ZEIMUSHO zeimusho_CD=\"{}\">{}</ZEIMUSHO>",
                    escape_xml(zcd.trim()),
                    escape_xml(znm.trim())
                );
            } else {
                let _ = writeln!(xml, "    <ZEIMUSHO>{}</ZEIMUSHO>", escape_xml(znm.trim()));
            }
        }
        if let Some(tcd) = &self.header.tetsuzuki_cd {
            let _ = writeln!(
                xml,
                "    <TETSUZUKI id=\"{}\">{}</TETSUZUKI>",
                escape_xml(tcd.trim()),
                escape_xml(self.header.tetsuzuki_nm.as_deref().unwrap_or(tcd).trim())
            );
        }
        let _ = writeln!(xml, "  </IT>");

        let _ = writeln!(xml, "  <CATALOG Id=\"CATALOG\">");
        let _ = writeln!(
            xml,
            "    <RDF:RDF xmlns:RDF=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">"
        );
        for form in &self.forms {
            let _ = writeln!(
                xml,
                "      <RDF:Description RDF:about=\"#{}\"/>",
                escape_xml(&form.form_id)
            );
        }
        let _ = writeln!(xml, "    </RDF:RDF>");
        let _ = writeln!(xml, "  </CATALOG>");

        let _ = writeln!(xml, "  <CONTENTS Id=\"CONTENTS\">");
        for form in &self.forms {
            let trimmed = strip_xml_decl(&form.xml_fragment);
            let _ = writeln!(xml, "    {trimmed}");
        }
        let _ = writeln!(xml, "  </CONTENTS>");
        xml.push_str("</DATA>");

        Ok(xml.into_bytes())
    }

    /// Build and sign the `.xtx` `<DATA>` document by targeting `<CONTENTS Id="CONTENTS">`.
    pub fn build_signed_xml(
        &self,
        signer: &dyn XmlSigner,
        signature_id: Option<&str>,
    ) -> Result<Vec<u8>, FilingError> {
        let unsigned = self.build_unsigned_xml()?;
        sign_xml_sha256_with_target(&unsigned, Some("CONTENTS"), signer, signature_id)
    }
}

fn strip_xml_decl(s: &str) -> &str {
    let trimmed = s.trim();
    if let Some(rest) = trimmed.strip_prefix("<?xml")
        && let Some(end) = rest.find("?>")
    {
        return rest[end + 2..].trim();
    }
    trimmed
}

fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_ooxml::signature::{Check, verify_standalone_xml_signatures};
    use rsa::Pkcs1v15Sign;
    use rsa::pkcs8::DecodePrivateKey;
    use sha2::{Digest, Sha256};

    const TEST_KEY_DER: &[u8] =
        include_bytes!("../../ibis-pdf/tests/fixtures/signatures/synthetic-signing-key.der");
    const TEST_CERT_DER: &[u8] =
        include_bytes!("../../ibis-pdf/tests/fixtures/signatures/synthetic-signing-cert.der");

    struct TestSigner(rsa::RsaPrivateKey);
    impl XmlSigner for TestSigner {
        fn sign_rsa_sha256(&self, signed_info_c14n: &[u8]) -> Result<Vec<u8>, FilingError> {
            let digest = Sha256::digest(signed_info_c14n);
            self.0
                .sign(Pkcs1v15Sign::new::<Sha256>(), &digest)
                .map_err(|e| FilingError::Signing(e.to_string()))
        }
        fn certificate_der(&self) -> &[u8] {
            TEST_CERT_DER
        }
    }

    #[test]
    fn builds_and_signs_xtx_package_from_vc_claims() {
        let mut vc = BTreeMap::new();
        vc.insert("family_name".into(), "空音".into());
        vc.insert("given_name".into(), "太郎".into());
        vc.insert("address.region".into(), "東京都".into());
        vc.insert("address.locality".into(), "千代田区".into());
        vc.insert("address.street_address".into(), "1-1-1".into());
        vc.insert("nozeisha_id".into(), "1234567890123456".into());
        vc.insert("teisyutsu_date".into(), "2026-12-11".into());
        vc.insert("zeimusho_cd".into(), "01101".into());
        vc.insert("zeimusho_nm".into(), "麹町".into());

        let header = EtaxHeader::from_vc_claims(&vc);
        let pkg = XtxPackage {
            domain: TaxDomain::Shotoku,
            header,
            forms: vec![XtxContentForm {
                form_id: "KOA110".into(),
                xml_fragment: "<KOA110 VR=\"1.0\"><SHINKOKU_ZEI>150000</SHINKOKU_ZEI></KOA110>"
                    .into(),
            }],
        };

        let key = rsa::RsaPrivateKey::from_pkcs8_der(TEST_KEY_DER).unwrap();
        let signer = TestSigner(key);
        let signed = pkg.build_signed_xml(&signer, Some("EtaxSig1")).unwrap();
        let signed_str = String::from_utf8(signed.clone()).unwrap();

        assert!(signed_str.contains("<NOZEISHA_NM>空音 太郎</NOZEISHA_NM>"));
        assert!(signed_str.contains("<NOZEISHA_ADR>東京都千代田区1-1-1</NOZEISHA_ADR>"));
        assert!(signed_str.contains("<gen:era>5</gen:era><gen:yy>08</gen:yy>"));

        let checks = verify_standalone_xml_signatures(&signed);
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].id.as_deref(), Some("EtaxSig1"));
        assert_eq!(checks[0].signature_check, Check::Match);
        assert_eq!(checks[0].reference_checks[0].1, Check::Match);
    }
}
