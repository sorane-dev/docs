// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust XMLDSig (`http://www.w3.org/2000/09/xmldsig#`) and XAdES
//! (`http://uri.etsi.org/01903/...`) signature metadata inspector for
//! Japanese e-Gov, e-Tax, and MynaPortal XML documents.

use std::fmt::Write;

use base64::Engine as _;
use roxmltree::{Document, Node};

pub const XMLDSIG_NS: &str = "http://www.w3.org/2000/09/xmldsig#";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlSigReference {
    pub uri: Option<String>,
    pub digest_method: Option<String>,
    pub digest_value: Option<String>,
    pub transforms: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XadesInfo {
    pub signing_time: Option<String>,
    pub has_signing_certificate: bool,
    pub policy_id: Option<String>,
    pub has_timestamp: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlSignatureInfo {
    pub id: Option<String>,
    pub c14n_method: Option<String>,
    pub signature_method: Option<String>,
    pub references: Vec<XmlSigReference>,
    pub key_name: Option<String>,
    pub x509_subject_name: Option<String>,
    pub cert_issuer: Option<String>,
    pub cert_subject: Option<String>,
    pub cert_validity: Option<String>,
    pub cert_serial: Option<String>,
    pub cert_fingerprint_sha256: Option<String>,
    pub cert_key_profile: Option<String>,
    pub cert_key_usage: Option<String>,
    pub cert_ca_classification: Option<String>,
    pub signing_time_in_validity: Option<bool>,
    pub xades: Option<XadesInfo>,
}

fn is_xmldsig_or_local(node: Node<'_, '_>, local: &str) -> bool {
    if !node.is_element() || node.tag_name().name() != local {
        return false;
    }
    match node.tag_name().namespace() {
        Some(ns) => ns == XMLDSIG_NS,
        None => true,
    }
}

fn child_text(node: Node<'_, '_>, local: &str) -> Option<String> {
    node.descendants()
        .find(|n| n.is_element() && n.tag_name().name() == local)
        .and_then(|n| n.text())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub fn short_algorithm_name(uri: &str) -> &str {
    uri.rsplit(['#', '/']).next().unwrap_or(uri)
}

/// Inspect all `<Signature>` elements in an XML document.
pub fn inspect_signatures(doc: &Document<'_>) -> Vec<XmlSignatureInfo> {
    let mut out = Vec::new();
    for sig in doc
        .descendants()
        .filter(|n| is_xmldsig_or_local(*n, "Signature"))
    {
        let id = sig.attribute("Id").map(str::to_string);
        let c14n_method = sig
            .descendants()
            .find(|n| is_xmldsig_or_local(*n, "CanonicalizationMethod"))
            .and_then(|n| n.attribute("Algorithm"))
            .map(str::to_string);
        let signature_method = sig
            .descendants()
            .find(|n| is_xmldsig_or_local(*n, "SignatureMethod"))
            .and_then(|n| n.attribute("Algorithm"))
            .map(str::to_string);

        let references = sig
            .descendants()
            .filter(|n| is_xmldsig_or_local(*n, "Reference"))
            .map(|r| {
                let uri = r.attribute("URI").map(str::to_string);
                let digest_method = r
                    .descendants()
                    .find(|n| is_xmldsig_or_local(*n, "DigestMethod"))
                    .and_then(|n| n.attribute("Algorithm"))
                    .map(str::to_string);
                let digest_value = r
                    .descendants()
                    .find(|n| is_xmldsig_or_local(*n, "DigestValue"))
                    .and_then(|n| n.text())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let transforms = r
                    .descendants()
                    .filter(|n| is_xmldsig_or_local(*n, "Transform"))
                    .filter_map(|n| n.attribute("Algorithm").map(str::to_string))
                    .collect();
                XmlSigReference {
                    uri,
                    digest_method,
                    digest_value,
                    transforms,
                }
            })
            .collect();

        let key_name = child_text(sig, "KeyName");
        let x509_subject_name = child_text(sig, "X509SubjectName");
        let xades = sig
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "QualifyingProperties")
            .map(|qp| XadesInfo {
                signing_time: child_text(qp, "SigningTime"),
                has_signing_certificate: qp.descendants().any(|n| {
                    n.is_element()
                        && matches!(
                            n.tag_name().name(),
                            "SigningCertificate" | "SigningCertificateV2"
                        )
                }),
                policy_id: qp
                    .descendants()
                    .find(|n| n.is_element() && n.tag_name().name() == "SignaturePolicyId")
                    .and_then(|n| child_text(n, "Identifier")),
                has_timestamp: qp.descendants().any(|n| {
                    n.is_element()
                        && matches!(
                            n.tag_name().name(),
                            "SignatureTimeStamp" | "ArchiveTimeStamp"
                        )
                }),
            });

        let cert_details = sig
            .descendants()
            .find(|n| is_xmldsig_or_local(*n, "X509Certificate"))
            .and_then(|n| n.text())
            .and_then(parse_x509_rich);

        let (
            cert_issuer,
            cert_subject,
            cert_validity,
            cert_serial,
            cert_fingerprint_sha256,
            cert_key_profile,
            cert_key_usage,
        ) = cert_details.unwrap_or_default();

        let cert_ca_classification = classify_japanese_pki(
            cert_issuer.as_deref(),
            cert_subject.as_deref().or(x509_subject_name.as_deref()),
        );
        let signing_time_in_validity = match (
            xades.as_ref().and_then(|x| x.signing_time.as_deref()),
            cert_validity.as_deref(),
        ) {
            (Some(st), Some(val)) => check_signing_time_in_validity(st, val),
            _ => None,
        };

        out.push(XmlSignatureInfo {
            id,
            c14n_method,
            signature_method,
            references,
            key_name,
            x509_subject_name,
            cert_issuer,
            cert_subject,
            cert_validity,
            cert_serial,
            cert_fingerprint_sha256,
            cert_key_profile,
            cert_key_usage,
            cert_ca_classification,
            signing_time_in_validity,
            xades,
        });
    }
    out
}

pub use ibis_ooxml::signature::{Check as XmlSigCheck, StandaloneXmlSigCheck};

fn map_gov_sig_check(
    check: &sorane_xml::signature::SignatureCheck,
    for_reference: bool,
) -> XmlSigCheck {
    use ibis_ooxml::signature::Reason;
    use sorane_xml::signature::SignatureCheck;
    match check {
        SignatureCheck::Match => XmlSigCheck::Match,
        SignatureCheck::Mismatch => XmlSigCheck::Mismatch,
        SignatureCheck::Unsupported(s) => XmlSigCheck::Unsupported(s.clone()),
        SignatureCheck::Unavailable(msg) => {
            let lower = msg.to_ascii_lowercase();
            let reason = if lower.contains("missing") {
                Reason::TargetMissing
            } else if for_reference && lower.contains("ambiguous") {
                return XmlSigCheck::Mismatch;
            } else if for_reference {
                Reason::NotXml
            } else {
                Reason::BadKey
            };
            XmlSigCheck::Uninspectable(reason)
        }
        _ => XmlSigCheck::Unsupported("unsupported signature check status".to_owned()),
    }
}

/// Verify all `<ds:Signature>` elements in a standalone XML document.
///
/// Delegates to `sorane-xml`'s offline XMLDSig verifier first and falls back to
/// `ibis-ooxml` when `sorane-xml` rejects or leaves a signature unsupported
/// (for example duplicate-ID XSW checks, >4 MiB inputs, or legacy SHA-1/ECDSA).
pub fn verify_xml_signatures(xml_bytes: &[u8]) -> Vec<StandaloneXmlSigCheck> {
    use sorane_xml::signature::SignatureCheck;
    if let Ok(verifications) = sorane_xml::signature::xml::verify_xml_signatures(xml_bytes) {
        let has_unsupported = verifications.iter().any(|v| {
            matches!(v.signature_value, SignatureCheck::Unsupported(_))
                || v.references
                    .iter()
                    .any(|r| matches!(r.digest, SignatureCheck::Unsupported(_)))
        });
        if !verifications.is_empty() && !has_unsupported {
            return verifications
                .into_iter()
                .map(|v| {
                    let signer = v
                        .embedded_certificates
                        .iter()
                        .find(|c| c.matching_key)
                        .or_else(|| v.embedded_certificates.first())
                        .and_then(|c| c.identity.subject.clone());
                    let signature_check = map_gov_sig_check(&v.signature_value, false);
                    let reference_checks = v
                        .references
                        .iter()
                        .map(|r| {
                            (
                                r.uri.clone().unwrap_or_default(),
                                map_gov_sig_check(&r.digest, true),
                            )
                        })
                        .collect();
                    StandaloneXmlSigCheck {
                        id: v.id,
                        signer,
                        signature_check,
                        reference_checks,
                    }
                })
                .collect();
        }
    }
    ibis_ooxml::signature::verify_standalone_xml_signatures(xml_bytes)
}

pub fn format_check_label(check: &XmlSigCheck) -> &'static str {
    match check {
        XmlSigCheck::Match => "一致 (検証成功)",
        XmlSigCheck::Mismatch => "不一致 (改ざん・破損の可能性)",
        XmlSigCheck::PartMissing => "対象欠落",
        XmlSigCheck::Unsupported(_) => "未対応アルゴリズム/形式",
        XmlSigCheck::Uninspectable(_) => "検証不可",
    }
}

pub fn append_signature_markdown(md: &mut String, sigs: &[XmlSignatureInfo]) {
    append_signature_markdown_with_checks(md, sigs, &[]);
}

pub fn append_signature_markdown_with_checks(
    md: &mut String,
    sigs: &[XmlSignatureInfo],
    checks: &[StandaloneXmlSigCheck],
) {
    if sigs.is_empty() {
        return;
    }
    md.push_str("\n## 電子署名情報 (XMLDSig / XAdES)\n\n");
    if !checks.is_empty() {
        md.push_str("> 注: 暗号検証はファイル内の埋め込み証明書・鍵との整合性のみを確認します（信頼ストア・失効確認 CRL/OCSP は対象外）。\n\n");
    }
    for (idx, sig) in sigs.iter().enumerate() {
        let label = sig
            .id
            .as_deref()
            .map(|id| format!("署名 #{} (`{id}`)", idx + 1))
            .unwrap_or_else(|| format!("署名 #{}", idx + 1));
        let _ = writeln!(md, "### {label}\n");
        md.push_str("| 項目 | 値 |\n| --- | --- |\n");
        if let Some(chk) = checks.get(idx) {
            let _ = writeln!(
                md,
                "| 暗号署名検証 (SignedInfo) | **{}** |",
                format_check_label(&chk.signature_check)
            );
            for (uri, rchk) in chk.reference_checks.iter().take(5) {
                let target = if uri.is_empty() { "(文書全体)" } else { uri.as_str() };
                let _ = writeln!(
                    md,
                    "| ダイジェスト検証 (`{target}`) | {} |",
                    format_check_label(rchk)
                );
            }
        }
        if let Some(m) = sig.signature_method.as_deref() {
            let _ = writeln!(md, "| 署名アルゴリズム | `{}` |", short_algorithm_name(m));
        }
        if let Some(c) = sig.c14n_method.as_deref() {
            let _ = writeln!(md, "| 正規化 (C14N) | `{}` |", short_algorithm_name(c));
        }
        if let Some(ca) = sig.cert_ca_classification.as_deref() {
            let _ = writeln!(md, "| 認証局区分 (推定) | {} |", crate::format_util::escape_md_cell(ca));
        }
        if let Some(subj) = sig
            .cert_subject
            .as_deref()
            .or(sig.x509_subject_name.as_deref())
        {
            let _ = writeln!(md, "| 署名者証明書 (Subject) | {} |", crate::format_util::escape_md_cell(subj));
        }
        if let Some(iss) = sig.cert_issuer.as_deref() {
            let _ = writeln!(md, "| 発行者 (Issuer) | {} |", crate::format_util::escape_md_cell(iss));
        }
        if let Some(serial) = sig.cert_serial.as_deref() {
            let _ = writeln!(md, "| 証明書シリアル番号 | `{}` |", crate::format_util::escape_md_cell(serial));
        }
        if let Some(val) = sig.cert_validity.as_deref() {
            let _ = writeln!(md, "| 証明書有効期間 | {} |", crate::format_util::escape_md_cell(val));
        }
        if let Some(prof) = sig.cert_key_profile.as_deref() {
            let _ = writeln!(md, "| 暗号プロファイル | {} |", crate::format_util::escape_md_cell(prof));
        }
        if let Some(ku) = sig.cert_key_usage.as_deref() {
            let _ = writeln!(md, "| 鍵用途 (KeyUsage) | {} |", crate::format_util::escape_md_cell(ku));
        }
        if let Some(fp) = sig.cert_fingerprint_sha256.as_deref() {
            let _ = writeln!(md, "| 証明書 SHA-256 | `{}` |", crate::format_util::escape_md_cell(fp));
        }
        if let Some(xades) = &sig.xades {
            if let Some(ts) = xades.signing_time.as_deref() {
                let validity_note = match sig.signing_time_in_validity {
                    Some(true) => " (証明書有効期間内)",
                    Some(false) => " (**証明書有効期間外**)",
                    None => "",
                };
                let _ = writeln!(
                    md,
                    "| XAdES 署名時刻 | {}{} |",
                    crate::format_util::escape_md_cell(ts),
                    validity_note
                );
            }
            if let Some(pol) = xades.policy_id.as_deref() {
                let _ = writeln!(md, "| 署名ポリシー | `{}` |", crate::format_util::escape_md_cell(pol));
            }
            let _ = writeln!(
                md,
                "| XAdES タイムスタンプ | {} |",
                if xades.has_timestamp { "あり" } else { "なし" }
            );
        }
        if !sig.references.is_empty() {
            let _ = writeln!(md, "| 参照 (Reference) 件数 | {} |", sig.references.len());
            for (r_idx, r) in sig.references.iter().take(5).enumerate() {
                let uri = r.uri.as_deref().unwrap_or("(文書全体)");
                let dm = r
                    .digest_method
                    .as_deref()
                    .map(short_algorithm_name)
                    .unwrap_or("-");
                let _ = writeln!(md, "| 参照 #{} | URI=`{uri}` / Digest=`{dm}` |", r_idx + 1);
            }
        }
        md.push('\n');
    }
}

fn read_der_len(der: &[u8], pos: usize) -> Option<(usize, usize)> {
    let first = *der.get(pos)?;
    if first < 0x80 {
        return Some((first as usize, pos + 1));
    }
    let count = (first & 0x7f) as usize;
    let end = pos.checked_add(1)?.checked_add(count)?;
    if count == 0 || count > 4 || end > der.len() {
        return None;
    }
    let mut len = 0usize;
    for &b in &der[pos + 1..end] {
        len = (len << 8) | (b as usize);
    }
    Some((len, end))
}

fn format_asn1_time(tag: u8, s: &str) -> Option<String> {
    if !s.is_ascii() {
        return None;
    }
    if tag == 0x17 && s.len() >= 13 {
        let yy: u16 = s[0..2].parse().ok()?;
        let yyyy = if yy >= 50 { 1900 + yy } else { 2000 + yy };
        Some(format!("{yyyy}-{}-{}", &s[2..4], &s[4..6]))
    } else if tag == 0x18 && s.len() >= 15 {
        Some(format!("{}-{}-{}", &s[0..4], &s[4..6], &s[6..8]))
    } else {
        None
    }
}

pub(crate) fn parse_x509_summary(b64: &str) -> Option<(Option<String>, Option<String>, Option<String>)> {
    let clean: String = b64.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let der = base64::engine::general_purpose::STANDARD
        .decode(clean.as_bytes())
        .ok()?;
    let mut cns = Vec::new();
    let mut i = 0usize;
    while i + 7 < der.len() {
        if der[i..i + 5] == [0x06, 0x03, 0x55, 0x04, 0x03] {
            let tag = der[i + 5];
            if matches!(tag, 0x0c | 0x13 | 0x16 | 0x1e)
                && let Some((len, start)) = read_der_len(&der, i + 6)
                && let Some(end) = start.checked_add(len)
                && end <= der.len()
            {
                if let Ok(s) = std::str::from_utf8(&der[start..end]) {
                    cns.push(s.to_string());
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }

    let mut times = Vec::new();
    let mut j = 0usize;
    while j + 2 < der.len() && times.len() < 2 {
        let tag = der[j];
        if (tag == 0x17 || tag == 0x18)
            && let Some((len, start)) = read_der_len(&der, j + 1)
            && (10..=20).contains(&len)
            && let Some(end) = start.checked_add(len)
            && end <= der.len()
            && let Ok(s) = std::str::from_utf8(&der[start..end])
            && s.ends_with('Z')
            && let Some(fmt) = format_asn1_time(tag, s)
        {
            times.push(fmt);
            j = end;
            continue;
        }
        j += 1;
    }

    let issuer = cns.first().cloned();
    let subject = cns.get(1).cloned().or_else(|| cns.first().cloned());
    let validity = if times.len() >= 2 {
        Some(format!("{} 〜 {}", times[0], times[1]))
    } else {
        None
    };
    if issuer.is_none() && subject.is_none() && validity.is_none() {
        None
    } else {
        Some((issuer, subject, validity))
    }
}

type RichX509Fields = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

fn normalize_pki_date(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() >= 10
        && trimmed.as_bytes()[4] == b'-'
        && trimmed.as_bytes()[7] == b'-'
        && trimmed[..4].bytes().all(|b| b.is_ascii_digit())
        && trimmed[5..7].bytes().all(|b| b.is_ascii_digit())
        && trimmed[8..10].bytes().all(|b| b.is_ascii_digit())
    {
        return Some(trimmed[..10].to_string());
    }
    None
}

fn parse_x509_rich(b64: &str) -> Option<RichX509Fields> {
    let clean: String = b64.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let der = base64::engine::general_purpose::STANDARD
        .decode(clean.as_bytes())
        .ok()?;
    if let Ok(Some(inspection)) = sorane_pki::inspect(&der, Some("cert.der"), None)
        && let Some(obj) = inspection
            .objects
            .iter()
            .find(|o| o.kind == sorane_pki::Kind::Certificate)
    {
        let mut issuer = None;
        let mut subject = None;
        let mut not_before = None;
        let mut not_after = None;
        let mut serial = None;
        let mut fingerprint = None;
        let mut key_profile = None;
        let mut key_usage = None;

        for (k, v) in &obj.fields {
            match k.as_str() {
                "Issuer" => issuer = Some(v.clone()),
                "Subject" => subject = Some(v.clone()),
                "Not before (UTC)" => not_before = Some(v.clone()),
                "Not after (UTC)" => not_after = Some(v.clone()),
                "Serial number (hex)" => serial = Some(v.clone()),
                "SHA-256" => fingerprint = Some(v.clone()),
                "Cryptographic profile" => key_profile = Some(v.clone()),
                "Key usage" => key_usage = Some(v.clone()),
                _ => {}
            }
        }
        let validity = match (not_before, not_after) {
            (Some(nb), Some(na)) => Some(format!("{nb} 〜 {na}")),
            _ => None,
        };
        if issuer.is_some() || subject.is_some() || validity.is_some() || serial.is_some() {
            return Some((
                issuer,
                subject,
                validity,
                serial,
                fingerprint,
                key_profile,
                key_usage,
            ));
        }
    }

    let (issuer, subject, validity) = parse_x509_summary(b64)?;
    Some((issuer, subject, validity, None, None, None, None))
}

pub(crate) fn classify_japanese_pki(
    issuer: Option<&str>,
    subject: Option<&str>,
) -> Option<String> {
    let combined = format!(
        "{} {}",
        issuer.unwrap_or_default(),
        subject.unwrap_or_default()
    );
    let lower = combined.to_ascii_lowercase();
    if combined.is_empty() {
        return None;
    }
    if lower.contains("lgpki") || combined.contains("地方公共団体組織認証基盤") {
        return Some("LGPKI (地方公共団体組織認証基盤)".to_string());
    }
    if lower.contains("gpki")
        || lower.contains("government public key infrastructure")
        || lower.contains("applicationca")
        || lower.contains("bridgeca")
        || combined.contains("政府共用認証局")
        || combined.contains("官職認証局")
        || combined.contains("日本年金機構")
    {
        return Some("GPKI (政府認証基盤 / 行政機関等)".to_string());
    }
    if lower.contains("jpki")
        || lower.contains("public certification service for individuals")
        || combined.contains("公的個人認証")
    {
        return Some("JPKI (公的個人認証 / マイナンバーカード)".to_string());
    }
    if lower.contains("e-tax") || combined.contains("国税庁") {
        return Some("国税庁 / e-Tax 関連証明書".to_string());
    }
    None
}

pub(crate) fn check_signing_time_in_validity(signing_time: &str, validity: &str) -> Option<bool> {
    let sign_date = normalize_pki_date(signing_time)?;
    let (left, right) = validity.split_once('〜')?;
    let nb = normalize_pki_date(left)?;
    let na = normalize_pki_date(right)?;
    Some(sign_date >= nb && sign_date <= na)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_xmldsig_and_xades_metadata() {
        let xml = r##"<Root xmlns:ds="http://www.w3.org/2000/09/xmldsig#" xmlns:xades="http://uri.etsi.org/01903/v1.3.2#">
            <Data Id="body">hello</Data>
            <ds:Signature Id="sig-1">
                <ds:SignedInfo>
                    <ds:CanonicalizationMethod Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/>
                    <ds:SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#rsa-sha256"/>
                    <ds:Reference URI="#body">
                        <ds:DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/>
                        <ds:DigestValue>abc123==</ds:DigestValue>
                    </ds:Reference>
                </ds:SignedInfo>
                <ds:SignatureValue>sigval</ds:SignatureValue>
                <ds:KeyInfo>
                    <ds:X509Data>
                        <ds:X509SubjectName>CN=Example Signer,O=Sorane</ds:X509SubjectName>
                    </ds:X509Data>
                </ds:KeyInfo>
                <ds:Object>
                    <xades:QualifyingProperties Target="#sig-1">
                        <xades:SignedProperties>
                            <xades:SignedSignatureProperties>
                                <xades:SigningTime>2026-12-01T09:00:00Z</xades:SigningTime>
                                <xades:SigningCertificate/>
                            </xades:SignedSignatureProperties>
                        </xades:SignedProperties>
                        <xades:UnsignedProperties>
                            <xades:UnsignedSignatureProperties>
                                <xades:SignatureTimeStamp/>
                            </xades:UnsignedSignatureProperties>
                        </xades:UnsignedProperties>
                    </xades:QualifyingProperties>
                </ds:Object>
            </ds:Signature>
        </Root>"##;
        let doc = Document::parse(xml).unwrap();
        let sigs = inspect_signatures(&doc);
        assert_eq!(sigs.len(), 1);
        assert_eq!(sigs[0].id.as_deref(), Some("sig-1"));
        assert_eq!(
            sigs[0].x509_subject_name.as_deref(),
            Some("CN=Example Signer,O=Sorane")
        );
        let xades = sigs[0].xades.as_ref().unwrap();
        assert_eq!(xades.signing_time.as_deref(), Some("2026-12-01T09:00:00Z"));
        assert!(xades.has_signing_certificate);
        assert!(xades.has_timestamp);

        let mut md = String::new();
        append_signature_markdown(&mut md, &sigs);
        assert!(md.contains("rsa-sha256"));
        assert!(md.contains("2026-12-01T09:00:00Z"));
        assert!(md.contains("タイムスタンプ | あり"));
    }

    #[test]
    fn verifies_rsa_sha256_signature_and_detects_tampering() {
        let valid = include_bytes!("../../ibis-ooxml/tests/fixtures/signatures/rsa-sha256-synthetic.xml");
        let checks = verify_xml_signatures(valid);
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].signature_check, XmlSigCheck::Match);

        let tampered = String::from_utf8_lossy(valid).replace("#test", "#evil");
        let tampered_checks = verify_xml_signatures(tampered.as_bytes());
        assert_eq!(tampered_checks.len(), 1);
        assert_eq!(tampered_checks[0].signature_check, XmlSigCheck::Mismatch);

        // XML Signature Wrapping guard: duplicate Id attributes must be rejected
        let wrapped = r##"<?xml version="1.0" encoding="UTF-8"?>
            <Signature xmlns="http://www.w3.org/2000/09/xmldsig#">
                <SignedInfo>
                    <CanonicalizationMethod Algorithm="http://www.w3.org/TR/2001/REC-xml-c14n-20010315"/>
                    <SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#rsa-sha256"/>
                    <Reference URI="#test">
                        <DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/>
                        <DigestValue>AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=</DigestValue>
                    </Reference>
                </SignedInfo>
                <SignatureValue>AAAA</SignatureValue>
                <Object Id="test">a</Object>
                <Object Id="test">b</Object>
            </Signature>"##;
        let wrapped_checks = verify_xml_signatures(wrapped.as_bytes());
        assert_eq!(wrapped_checks.len(), 1);
        assert_eq!(wrapped_checks[0].reference_checks.len(), 1);
        assert_eq!(wrapped_checks[0].reference_checks[0].1, XmlSigCheck::Mismatch);

        // Non-ASCII UTF-8 bytes in ASN.1 time must not panic on byte-index slicing
        assert_eq!(format_asn1_time(0x17, "あいうえおかきくけこZ"), None);
        assert_eq!(format_asn1_time(0x18, "あいうえおかきくけこZ"), None);
    }

    #[test]
    fn classifies_japanese_pki_and_checks_signing_time_validity() {
        assert_eq!(
            classify_japanese_pki(Some("CN=ApplicationCA2 GPKI, O=Japanese Government"), None)
                .as_deref(),
            Some("GPKI (政府認証基盤 / 行政機関等)")
        );
        assert_eq!(
            classify_japanese_pki(
                Some("CN=JPKI Signature CA, OU=Public Certification Service for Individuals"),
                None
            )
            .as_deref(),
            Some("JPKI (公的個人認証 / マイナンバーカード)")
        );
        assert_eq!(
            classify_japanese_pki(Some("CN=LGPKI Organization CA"), None).as_deref(),
            Some("LGPKI (地方公共団体組織認証基盤)")
        );
        assert_eq!(
            check_signing_time_in_validity("2026-12-01T09:00:00Z", "2025-01-01 〜 2028-12-31"),
            Some(true)
        );
        assert_eq!(
            check_signing_time_in_validity("2029-01-01T00:00:00Z", "2025-01-01 〜 2028-12-31"),
            Some(false)
        );

        let valid = include_bytes!("../../ibis-ooxml/tests/fixtures/signatures/rsa-sha256-synthetic.xml");
        let doc = Document::parse(std::str::from_utf8(valid).unwrap()).unwrap();
        let sigs = inspect_signatures(&doc);
        assert_eq!(sigs.len(), 1);
        assert!(sigs[0].cert_serial.is_some());
        assert!(sigs[0].cert_fingerprint_sha256.is_some());
        assert!(sigs[0].cert_validity.is_some());
    }
}
