// SPDX-License-Identifier: AGPL-3.0-only
//! Long-term signature (CAdES / PAdES CMS / RFC 3161) preservation timeline
//! and cryptographic deprecation risk observations.

use std::fmt::Write;

use super::{Kind, Object};

pub const TIMELINE_TABLE_TITLE: &str = "Long-term preservation timeline";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum RiskLevel {
    ImmediateWeak,
    ClassicalTransition,
    ModernOrReview,
    PostQuantum,
}

impl RiskLevel {
    fn label(self) -> &'static str {
        match self {
            Self::ImmediateWeak => "Immediate (weak legacy)",
            Self::ClassicalTransition => "Transition (classical PK)",
            Self::ModernOrReview => "Modern hash / review",
            Self::PostQuantum => "Post-quantum",
        }
    }
}

fn field_value<'a>(object: &'a Object, label: &str) -> Option<&'a str> {
    object
        .fields
        .iter()
        .find(|(k, _)| k == label)
        .map(|(_, v)| v.as_str())
}

fn classify_algorithm_text(text: &str) -> RiskLevel {
    let lower = text.to_ascii_lowercase();
    if lower.contains("sha-1")
        || lower.contains("sha1")
        || lower.contains("1.3.14.3.2.26")
        || lower.contains("md5")
        || lower.contains("1.2.840.113549.2.5")
        || lower.contains("1.2.840.113549.1.1.4")
        || lower.contains("1.2.840.113549.1.1.5")
        || lower.contains("1.2.840.10045.4.1")
    {
        return RiskLevel::ImmediateWeak;
    }
    if lower.contains("ml-dsa")
        || lower.contains("slh-dsa")
        || lower.contains("fn-dsa")
        || lower.contains("falcon")
        || lower.contains("hss-lms")
        || lower.contains("xmss")
        || lower.contains("2.16.840.1.101.3.4.3.17")
        || lower.contains("2.16.840.1.101.3.4.3.18")
        || lower.contains("2.16.840.1.101.3.4.3.19")
        || lower.contains("2.16.840.1.101.3.4.3.2")
        || lower.contains("2.16.840.1.101.3.4.3.3")
    {
        return RiskLevel::PostQuantum;
    }
    if lower.contains("rsa")
        || lower.contains("ecdsa")
        || lower.contains("ecpublickey")
        || lower.contains("ed25519")
        || lower.contains("ed448")
        || lower.contains("1.2.840.113549.1.1.")
        || lower.contains("1.2.840.10045.")
        || lower.contains("1.3.101.112")
    {
        return RiskLevel::ClassicalTransition;
    }
    RiskLevel::ModernOrReview
}

fn combine_risk(current: Option<RiskLevel>, next: RiskLevel) -> Option<RiskLevel> {
    Some(match current {
        None => next,
        Some(prev) => prev.min(next),
    })
}

fn extract_tst_info(ts_obj: &Object) -> (String, String) {
    for child in &ts_obj.embedded {
        if child.kind == Kind::TimestampToken && child.source.starts_with("TSTInfo") {
            let gen_time = field_value(child, "Generation time (encoded)")
                .unwrap_or_default()
                .to_owned();
            let imprint = field_value(child, "Message imprint algorithm")
                .unwrap_or_default()
                .to_owned();
            return (gen_time, imprint);
        }
    }
    (String::new(), String::new())
}

fn first_signer_algs(obj: &Object) -> String {
    let Some(table) = obj.tables.iter().find(|t| t.title == "Signer information") else {
        return String::new();
    };
    let Some(row) = table.rows.first() else {
        return String::new();
    };
    let digest = row.get(1).map(String::as_str).unwrap_or_default();
    let sig = row.get(2).map(String::as_str).unwrap_or_default();
    match (digest.is_empty(), sig.is_empty()) {
        (false, false) => format!("digest={digest} · sig={sig}"),
        (false, true) => format!("digest={digest}"),
        (true, false) => format!("sig={sig}"),
        (true, true) => String::new(),
    }
}

/// Append a long-term preservation timeline table and summary fields to a top-level
/// CMS SignedData object (CAdES / PAdES / RFC 3161 container).
pub(super) fn append_timeline(object: &mut Object) {
    if object.kind != Kind::Cms {
        return;
    }

    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut worst_risk: Option<RiskLevel> = None;
    let mut sig_ts_count = 0usize;
    let mut archive_ts_count = 0usize;
    let mut revocation_count = 0usize;

    // 1. Primary signers
    if let Some(signers) = object
        .tables
        .iter()
        .find(|t| t.title == "Signer information")
    {
        for (idx, row) in signers.rows.iter().enumerate() {
            let digest = row.get(1).map(String::as_str).unwrap_or_default();
            let sig = row.get(2).map(String::as_str).unwrap_or_default();
            let algs = format!("digest={digest} · sig={sig}");
            let signing_time = object
                .fields
                .iter()
                .find(|(k, _)| k.starts_with(&format!("Signer {} · signingTime", idx + 1)))
                .map(|(_, v)| v.clone())
                .unwrap_or_else(|| "Not asserted".into());
            let risk = classify_algorithm_text(&algs);
            worst_risk = combine_risk(worst_risk, risk);
            rows.push(vec![
                "1. Signature".into(),
                format!("Signer {}", idx + 1),
                signing_time,
                algs,
                risk.label().into(),
            ]);
        }
    }

    // 2. Embedded certificates, timestamps, and revocation evidence
    for child in &object.embedded {
        match child.kind {
            Kind::Certificate => {
                let subject = field_value(child, "Subject").unwrap_or("Certificate");
                let not_after = field_value(child, "Not after (UTC)").unwrap_or_default();
                let sig = field_value(child, "Signature algorithm").unwrap_or_default();
                let key = field_value(child, "Public key algorithm").unwrap_or_default();
                let algs = format!("key={key} · sig={sig}");
                let risk = classify_algorithm_text(&algs);
                worst_risk = combine_risk(worst_risk, risk);
                rows.push(vec![
                    "2. Certificate".into(),
                    format!("{} ({subject})", child.source),
                    format!("Expires {not_after}"),
                    algs,
                    risk.label().into(),
                ]);
            }
            Kind::TimestampToken => {
                let is_archive = child.source.contains("archive timestamp");
                if is_archive {
                    archive_ts_count += 1;
                } else {
                    sig_ts_count += 1;
                }
                let (gen_time, imprint) = extract_tst_info(child);
                let tsa_algs = first_signer_algs(child);
                let algs = match (imprint.is_empty(), tsa_algs.is_empty()) {
                    (false, false) => format!("imprint={imprint} · {tsa_algs}"),
                    (false, true) => format!("imprint={imprint}"),
                    (true, false) => tsa_algs,
                    (true, true) => "Unspecified".into(),
                };
                let risk = classify_algorithm_text(&algs);
                worst_risk = combine_risk(worst_risk, risk);
                rows.push(vec![
                    if is_archive {
                        "5. Archive timestamp".into()
                    } else {
                        "3. Signature timestamp".into()
                    },
                    child.source.clone(),
                    if gen_time.is_empty() {
                        "Time not decoded".into()
                    } else {
                        gen_time
                    },
                    algs,
                    risk.label().into(),
                ]);
            }
            Kind::Crl | Kind::OcspResponse => {
                revocation_count += 1;
                let time = field_value(child, "This update (UTC)")
                    .or_else(|| field_value(child, "Produced at (UTC)"))
                    .unwrap_or("Time not decoded");
                let sig = field_value(child, "Signature algorithm").unwrap_or("Unspecified");
                let risk = classify_algorithm_text(sig);
                worst_risk = combine_risk(worst_risk, risk);
                rows.push(vec![
                    "4. Revocation evidence".into(),
                    child.source.clone(),
                    time.into(),
                    format!("sig={sig}"),
                    risk.label().into(),
                ]);
            }
            _ => {}
        }
    }

    if rows.is_empty() {
        return;
    }

    let profile = if archive_ts_count > 0 {
        format!(
            "Long-term / Archive timestamped ({sig_ts_count} sig TS, {archive_ts_count} archive TS, {revocation_count} revocation)"
        )
    } else if sig_ts_count > 0 {
        format!("Timestamped ({sig_ts_count} sig TS, no archive TS, {revocation_count} revocation)")
    } else {
        "Basic CMS signature (no embedded RFC 3161 timestamp)".into()
    };
    object.field("Preservation profile", profile);

    if let Some(risk) = worst_risk {
        object.field("Weakest observed cryptographic layer", risk.label());
        if risk == RiskLevel::ImmediateWeak {
            object.warnings.push(
                "Long-term signature contains a weak legacy algorithm (MD5/SHA-1); re-timestamping or migration review required"
                    .into(),
            );
        }
    }
    if sig_ts_count == 0 && archive_ts_count == 0 {
        object.warnings.push(
            "No embedded RFC 3161 timestamp observed; long-term verification cannot rely on asserted signing time alone"
                .into(),
        );
    }

    let total = rows.len();
    let table = object.table(
        TIMELINE_TABLE_TITLE,
        &[
            "Layer",
            "Role / Source",
            "Timestamp / Expiry (UTC)",
            "Algorithms",
            "Cryptographic risk",
        ],
        total,
    );
    table.rows = rows;
}

/// Render a compact Mermaid `flowchart TD` diagram of the long-term signature
/// preservation layers when a timeline table is present.
pub fn mermaid_graph(object: &Object) -> Option<String> {
    let table = object
        .tables
        .iter()
        .find(|t| t.title == TIMELINE_TABLE_TITLE)?;
    if table.rows.is_empty() {
        return None;
    }
    let mut out = String::from("flowchart TD\n");
    let mut prev: Option<usize> = None;
    for (idx, row) in table.rows.iter().take(12).enumerate() {
        let layer = row.first().map(String::as_str).unwrap_or_default();
        let role = row.get(1).map(String::as_str).unwrap_or_default();
        let risk = row.get(4).map(String::as_str).unwrap_or_default();
        let label = sanitize_label(&format!("{layer}: {role} [{risk}]"));
        let _ = writeln!(out, "  t{idx}[\"{label}\"]");
        if let Some(p) = prev {
            let _ = writeln!(out, "  t{p} --> t{idx}");
        }
        prev = Some(idx);
    }
    Some(out)
}

fn sanitize_label(text: &str) -> String {
    text.chars()
        .take(56)
        .map(|ch| match ch {
            '"' => '”',
            '[' => '［',
            ']' => '］',
            '<' => '‹',
            '>' => '›',
            '&' => '＆',
            '\\' | '`' | '#' | ';' => ' ',
            ch if ch.is_control() => ' ',
            ch => ch,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_timeline_and_mermaid_for_archive_timestamped_cms() {
        let mut root = Object::new(Kind::Cms, "File bytes", 1024);
        let signers = root.table(
            "Signer information",
            &[
                "Signer identifier",
                "Digest",
                "Signature",
                "Signed attribute OIDs",
                "Unsigned attribute OIDs",
            ],
            1,
        );
        signers.rows.push(vec![
            "CN=Demo · 01".into(),
            "SHA-1 (1.3.14.3.2.26)".into(),
            "sha1WithRSAEncryption (1.2.840.113549.1.1.5)".into(),
            String::new(),
            String::new(),
        ]);
        root.field(
            "Signer 1 · signingTime (1.2.840.113549.1.9.5)",
            "2020-05-01T00:00:00Z",
        );

        let mut sig_ts = Object::new(Kind::TimestampToken, "CMS signature timestamp", 512);
        let mut tst1 = Object::new(Kind::TimestampToken, "TSTInfo · timestamp claims", 128);
        tst1.field("Generation time (encoded)", "20200501000010Z");
        tst1.field(
            "Message imprint algorithm",
            "SHA-256 (2.16.840.1.101.3.4.2.1)",
        );
        sig_ts.embedded.push(tst1);
        let s1 = sig_ts.table(
            "Signer information",
            &["ID", "Digest", "Signature", "", ""],
            1,
        );
        s1.rows.push(vec![
            "TSA-1".into(),
            "SHA-256".into(),
            "sha256WithRSAEncryption".into(),
            String::new(),
            String::new(),
        ]);
        root.embedded.push(sig_ts);

        let mut ats = Object::new(Kind::TimestampToken, "CAdES archive timestamp V3", 2048);
        let mut tst2 = Object::new(Kind::TimestampToken, "TSTInfo · timestamp claims", 128);
        tst2.field("Generation time (encoded)", "20261201000000Z");
        tst2.field(
            "Message imprint algorithm",
            "SHA-384 (2.16.840.1.101.3.4.2.2)",
        );
        ats.embedded.push(tst2);
        let s2 = ats.table(
            "Signer information",
            &["ID", "Digest", "Signature", "", ""],
            1,
        );
        s2.rows.push(vec![
            "TSA-PQC".into(),
            "SHA-384".into(),
            "ML-DSA-65 (2.16.840.1.101.3.4.3.18)".into(),
            String::new(),
            String::new(),
        ]);
        root.embedded.push(ats);

        append_timeline(&mut root);

        let profile = field_value(&root, "Preservation profile").unwrap();
        assert!(profile.contains("1 sig TS, 1 archive TS"));
        assert_eq!(
            field_value(&root, "Weakest observed cryptographic layer"),
            Some("Immediate (weak legacy)")
        );
        assert!(root.warnings.iter().any(|w| w.contains("weak legacy")));

        let table = root
            .tables
            .iter()
            .find(|t| t.title == TIMELINE_TABLE_TITLE)
            .unwrap();
        assert_eq!(table.rows.len(), 3);
        assert_eq!(table.rows[0][4], "Immediate (weak legacy)");
        assert_eq!(table.rows[1][4], "Transition (classical PK)");
        assert_eq!(table.rows[2][4], "Post-quantum");

        let graph = mermaid_graph(&root).unwrap();
        assert!(graph.starts_with("flowchart TD\n"));
        assert!(graph.contains("t0 --> t1"));
        assert!(graph.contains("t1 --> t2"));
    }
}
