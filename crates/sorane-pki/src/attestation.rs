// SPDX-License-Identifier: AGPL-3.0-only
//! Offline, read-only inspection of Sigstore Bundles (v0.1–v0.3, including
//! GitHub Artifact Attestations `.intoto.jsonl`), DSSE envelopes, and
//! in-toto Attestation Statements (SLSA provenance).

use std::fmt::Write;

use base64::{Engine, engine::general_purpose::STANDARD};
use der::Decode;
use serde_json::Value;
use x509_cert::Certificate;

use super::{Kind, MAX_ROWS, Object, hex, objects};

const SIGSTORE_MEDIA_PREFIX: &str = "application/vnd.dev.sigstore.bundle";
const INTOTO_STATEMENT_PREFIX: &str = "https://in-toto.io/Statement/";
const INTOTO_PAYLOAD_TYPE: &str = "application/vnd.in-toto+json";
const MAX_JSONL_BUNDLES: usize = 16;

pub const SUBJECTS_TABLE_TITLE: &str = "Attested subjects";
pub const TLOG_TABLE_TITLE: &str = "Transparency log entries (Rekor)";
pub const DSSE_SIGS_TABLE_TITLE: &str = "DSSE signatures";

/// Fast, strict candidate check so ordinary JSON / CycloneDX files continue to other readers.
pub(super) fn candidate(trimmed: &[u8]) -> bool {
    if !trimmed.starts_with(b"{") {
        return false;
    }
    let prefix_len = trimmed.len().min(4096);
    let Ok(head) = std::str::from_utf8(&trimmed[..prefix_len]) else {
        return false;
    };
    head.contains(SIGSTORE_MEDIA_PREFIX)
        || head.contains(INTOTO_STATEMENT_PREFIX)
        || head.contains(INTOTO_PAYLOAD_TYPE)
}

pub(super) fn inspect(data: &[u8]) -> Result<Option<Vec<Object>>, String> {
    let Ok(text) = std::str::from_utf8(data) else {
        return Ok(None);
    };
    let trimmed = text.trim();
    if !trimmed.starts_with('{') {
        return Ok(None);
    }

    // Try single JSON document first.
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return Ok(decode_value(&value, "File bytes", data.len()).map(|obj| vec![obj]));
    }

    // Fallback: JSON Lines (e.g. GitHub Artifact Attestations `.intoto.jsonl`).
    let mut objects_out = Vec::new();
    for (idx, line) in trimmed.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if objects_out.len() >= MAX_JSONL_BUNDLES {
            break;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return Ok(None);
        };
        let Some(obj) = decode_value(&value, &format!("JSONL entry {}", idx + 1), line.len())
        else {
            return Ok(None);
        };
        objects_out.push(obj);
    }
    if objects_out.is_empty() {
        Ok(None)
    } else {
        Ok(Some(objects_out))
    }
}

fn decode_value(value: &Value, source: &str, byte_size: usize) -> Option<Object> {
    let obj = value.as_object()?;
    if obj
        .get("mediaType")
        .and_then(Value::as_str)
        .is_some_and(|mt| mt.starts_with(SIGSTORE_MEDIA_PREFIX))
    {
        return Some(decode_sigstore_bundle(value, source, byte_size));
    }
    if obj
        .get("_type")
        .and_then(Value::as_str)
        .is_some_and(|ty| ty.starts_with(INTOTO_STATEMENT_PREFIX))
    {
        let mut out = Object::new(Kind::InTotoAttestation, source, byte_size);
        populate_intoto_statement(&mut out, value);
        return Some(out);
    }
    if obj
        .get("payloadType")
        .and_then(Value::as_str)
        .is_some_and(|pt| pt == INTOTO_PAYLOAD_TYPE)
        && obj.get("payload").and_then(Value::as_str).is_some()
        && obj.get("signatures").and_then(Value::as_array).is_some()
    {
        let mut out = Object::new(Kind::InTotoAttestation, source, byte_size);
        populate_dsse_envelope(&mut out, value);
        return Some(out);
    }
    None
}

fn decode_sigstore_bundle(value: &Value, source: &str, byte_size: usize) -> Object {
    let mut object = Object::new(Kind::SigstoreBundle, source, byte_size);
    if let Some(mt) = value.get("mediaType").and_then(Value::as_str) {
        object.field("Media type", mt);
    }
    object.field(
        "Verification notice",
        "Offline observation only; Fulcio certificate chain, Rekor inclusion proof, and signature trust are not verified",
    );

    if let Some(vm) = value.get("verificationMaterial") {
        // 1. Single Fulcio certificate (v0.3) or certificate chain (v0.1/v0.2)
        if let Some(raw) = vm
            .get("certificate")
            .and_then(|c| c.get("rawBytes"))
            .and_then(Value::as_str)
        {
            attach_certificate(&mut object, raw, "Fulcio signing certificate");
        }
        if let Some(chain) = vm
            .get("x509CertificateChain")
            .and_then(|c| c.get("certificates"))
            .and_then(Value::as_array)
        {
            for (idx, item) in chain.iter().take(8).enumerate() {
                if let Some(raw) = item.get("rawBytes").and_then(Value::as_str) {
                    attach_certificate(
                        &mut object,
                        raw,
                        &format!("Signing certificate chain #{}", idx + 1),
                    );
                }
            }
        }
        if let Some(key_hint) = vm
            .get("publicKey")
            .and_then(|k| k.get("hint"))
            .and_then(Value::as_str)
        {
            object.field("Public key hint", key_hint);
        }

        // 2. Rekor transparency log entries
        if let Some(entries) = vm.get("tlogEntries").and_then(Value::as_array)
            && !entries.is_empty()
        {
            let table = object.table(
                TLOG_TABLE_TITLE,
                &[
                    "Log index",
                    "Kind / version",
                    "Integrated time (Unix)",
                    "Tree size",
                    "Proof hashes",
                    "Log ID (hex)",
                ],
                entries.len(),
            );
            for entry in entries.iter().take(MAX_ROWS) {
                let log_index = scalar_str(entry.get("logIndex"));
                let kind_ver = entry
                    .get("kindVersion")
                    .map(|kv| {
                        format!(
                            "{} v{}",
                            kv.get("kind").and_then(Value::as_str).unwrap_or("?"),
                            kv.get("version").and_then(Value::as_str).unwrap_or("?")
                        )
                    })
                    .unwrap_or_default();
                let integrated = scalar_str(entry.get("integratedTime"));
                let tree_size = entry
                    .get("inclusionProof")
                    .map(|p| scalar_str(p.get("treeSize")))
                    .unwrap_or_default();
                let proof_hashes = entry
                    .get("inclusionProof")
                    .and_then(|p| p.get("hashes"))
                    .and_then(Value::as_array)
                    .map(|h| h.len().to_string())
                    .unwrap_or_else(|| "0".into());
                let log_id = entry
                    .get("logId")
                    .and_then(|id| id.get("keyId"))
                    .and_then(Value::as_str)
                    .and_then(|b64| STANDARD.decode(b64).ok())
                    .map(|bytes| hex(&bytes))
                    .unwrap_or_default();
                table.rows.push(vec![
                    log_index,
                    kind_ver,
                    integrated,
                    tree_size,
                    proof_hashes,
                    log_id,
                ]);
            }
        }

        // 3. RFC 3161 timestamps
        if let Some(timestamps) = vm
            .get("timestampVerificationData")
            .and_then(|t| t.get("rfc3161Timestamps"))
            .and_then(Value::as_array)
        {
            object.field("RFC 3161 timestamps", timestamps.len());
            for (idx, ts) in timestamps.iter().take(4).enumerate() {
                if let Some(raw) = ts.get("signedTimestamp").and_then(Value::as_str) {
                    match STANDARD.decode(raw) {
                        Ok(der) => {
                            if let Some(mut decoded) = objects::decode(&der, "tsr", None, 0) {
                                decoded.source = format!("RFC 3161 timestamp #{}", idx + 1);
                                object.embedded.push(decoded);
                            } else {
                                object.warnings.push(format!(
                                    "Could not decode RFC 3161 timestamp #{}",
                                    idx + 1
                                ));
                            }
                        }
                        Err(_) => object
                            .warnings
                            .push(format!("Invalid base64 in RFC 3161 timestamp #{}", idx + 1)),
                    }
                }
            }
        }
    }

    // 4. Payload: DSSE envelope or raw messageSignature
    if let Some(dsse) = value.get("dsseEnvelope") {
        populate_dsse_envelope(&mut object, dsse);
    } else if let Some(msg_sig) = value.get("messageSignature") {
        if let Some(digest) = msg_sig.get("messageDigest") {
            let alg = digest
                .get("algorithm")
                .and_then(Value::as_str)
                .unwrap_or("unspecified");
            let val = digest
                .get("digest")
                .and_then(Value::as_str)
                .and_then(|b64| STANDARD.decode(b64).ok())
                .map(|b| hex(&b))
                .unwrap_or_default();
            object.field("Message digest", format!("{alg} · {val}"));
        }
        if let Some(sig) = msg_sig
            .get("signature")
            .and_then(Value::as_str)
            .and_then(|b64| STANDARD.decode(b64).ok())
        {
            object.field("Message signature bytes", sig.len());
        }
    }

    object
}

fn attach_certificate(object: &mut Object, b64: &str, source: &str) {
    let Ok(der) = STANDARD.decode(b64) else {
        object.warnings.push(format!("Invalid base64 in {source}"));
        return;
    };
    let Ok(cert) = Certificate::from_der(&der) else {
        object
            .warnings
            .push(format!("Could not decode DER X.509 in {source}"));
        return;
    };
    extract_fulcio_claims(object, &cert);
    object
        .embedded
        .push(objects::certificate(&cert, &der, source));
}

/// Extract Fulcio OIDC / GitHub Actions provenance extensions (OID arc `1.3.6.1.4.1.57264.1.*`).
fn extract_fulcio_claims(object: &mut Object, cert: &Certificate) {
    let Some(exts) = cert.tbs_certificate.extensions.as_ref() else {
        return;
    };
    for ext in exts {
        let oid = ext.extn_id.to_string();
        let label = match oid.as_str() {
            "1.3.6.1.4.1.57264.1.1" | "1.3.6.1.4.1.57264.1.8" => "Fulcio OIDC Issuer",
            "1.3.6.1.4.1.57264.1.9" => "Fulcio Build Signer URI",
            "1.3.6.1.4.1.57264.1.12" => "Fulcio Source Repository URI",
            "1.3.6.1.4.1.57264.1.13" => "Fulcio Source Repository Digest",
            "1.3.6.1.4.1.57264.1.14" => "Fulcio Source Repository Ref",
            "1.3.6.1.4.1.57264.1.18" => "Fulcio Runner Environment",
            _ => continue,
        };
        let raw = ext.extn_value.as_bytes();
        let text = der::asn1::Utf8StringRef::from_der(raw)
            .ok()
            .map(|s| s.as_str().to_owned())
            .or_else(|| std::str::from_utf8(raw).ok().map(str::to_owned));
        if let Some(value) = text
            && !value.is_empty()
        {
            object.field(label, value);
        }
    }
}

fn populate_dsse_envelope(object: &mut Object, dsse: &Value) {
    if let Some(pt) = dsse.get("payloadType").and_then(Value::as_str) {
        object.field("DSSE payload type", pt);
    }
    if let Some(sigs) = dsse.get("signatures").and_then(Value::as_array)
        && !sigs.is_empty()
    {
        let table = object.table(
            DSSE_SIGS_TABLE_TITLE,
            &["Signature #", "Key ID", "Signature bytes"],
            sigs.len(),
        );
        for (idx, sig) in sigs.iter().take(MAX_ROWS).enumerate() {
            let keyid = sig
                .get("keyid")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let sig_len = sig
                .get("sig")
                .and_then(Value::as_str)
                .and_then(|b64| STANDARD.decode(b64).ok())
                .map(|b| b.len().to_string())
                .unwrap_or_else(|| "invalid base64".into());
            table
                .rows
                .push(vec![format!("{}", idx + 1), keyid, sig_len]);
        }
    }
    if let Some(payload_b64) = dsse.get("payload").and_then(Value::as_str) {
        match STANDARD.decode(payload_b64) {
            Ok(bytes) => {
                object.field("DSSE payload bytes", bytes.len());
                if let Ok(stmt) = serde_json::from_slice::<Value>(&bytes) {
                    populate_intoto_statement(object, &stmt);
                } else {
                    object
                        .warnings
                        .push("DSSE payload is not valid JSON".into());
                }
            }
            Err(_) => {
                object
                    .warnings
                    .push("Invalid base64 in DSSE payload".into());
            }
        }
    }
}

fn populate_intoto_statement(object: &mut Object, stmt: &Value) {
    if let Some(ty) = stmt.get("_type").and_then(Value::as_str) {
        object.field("Statement type", ty);
    }
    if let Some(pt) = stmt.get("predicateType").and_then(Value::as_str) {
        object.field("Predicate type", pt);
    }
    if let Some(subjects) = stmt.get("subject").and_then(Value::as_array)
        && !subjects.is_empty()
    {
        let table = object.table(
            SUBJECTS_TABLE_TITLE,
            &["Subject name", "Digest algorithm", "Digest value"],
            subjects.len(),
        );
        for subj in subjects.iter().take(MAX_ROWS) {
            let name = subj
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if let Some(digests) = subj.get("digest").and_then(Value::as_object) {
                for (alg, val) in digests.iter().take(4) {
                    table.rows.push(vec![
                        name.clone(),
                        alg.clone(),
                        val.as_str().unwrap_or_default().to_owned(),
                    ]);
                }
            } else {
                table.rows.push(vec![name, String::new(), String::new()]);
            }
        }
    }

    // Extract key SLSA Provenance v1.0 / v0.2 fields when present.
    if let Some(pred) = stmt.get("predicate") {
        if let Some(bt) = pred
            .get("buildDefinition")
            .and_then(|b| b.get("buildType"))
            .and_then(Value::as_str)
            .or_else(|| pred.get("buildType").and_then(Value::as_str))
        {
            object.field("SLSA build type", bt);
        }
        if let Some(builder) = pred
            .get("runDetails")
            .and_then(|r| r.get("builder"))
            .and_then(|b| b.get("id"))
            .and_then(Value::as_str)
            .or_else(|| {
                pred.get("builder")
                    .and_then(|b| b.get("id"))
                    .and_then(Value::as_str)
            })
        {
            object.field("SLSA builder ID", builder);
        }
        if let Some(inv_id) = pred
            .get("runDetails")
            .and_then(|r| r.get("metadata"))
            .and_then(|m| m.get("invocationId"))
            .and_then(Value::as_str)
        {
            object.field("SLSA invocation ID", inv_id);
        }
        if let Some(started) = pred
            .get("runDetails")
            .and_then(|r| r.get("metadata"))
            .and_then(|m| m.get("startedOn"))
            .and_then(Value::as_str)
        {
            object.field("Build started (UTC)", started);
        }
    }
}

fn scalar_str(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// Render a compact Mermaid `flowchart LR` provenance diagram connecting
/// attested subjects, predicate/builder, Fulcio identity, and Rekor transparency log.
pub fn mermaid_graph(object: &Object) -> Option<String> {
    if !matches!(object.kind, Kind::SigstoreBundle | Kind::InTotoAttestation) {
        return None;
    }
    let mut out = String::from("flowchart LR\n");
    let mut has_edges = false;

    let stmt_label = object
        .fields
        .iter()
        .find(|(k, _)| k == "Predicate type")
        .map(|(_, v)| sanitize_label(v))
        .unwrap_or_else(|| "in-toto Attestation".into());
    let _ = writeln!(out, "  stmt[\"{stmt_label}\"]");

    if let Some(subjects) = object
        .tables
        .iter()
        .find(|t| t.title == SUBJECTS_TABLE_TITLE)
    {
        for (idx, row) in subjects.rows.iter().take(4).enumerate() {
            let name = sanitize_label(row.first().map(String::as_str).unwrap_or("Subject"));
            let _ = writeln!(out, "  subj{idx}[\"Subject: {name}\"]");
            let _ = writeln!(out, "  subj{idx} --> stmt");
            has_edges = true;
        }
    }

    if let Some((_, builder)) = object.fields.iter().find(|(k, _)| k == "SLSA builder ID") {
        let _ = writeln!(out, "  builder[\"Builder: {}\"]", sanitize_label(builder));
        let _ = writeln!(out, "  stmt --> builder");
        has_edges = true;
    }

    if let Some((_, issuer)) = object
        .fields
        .iter()
        .find(|(k, _)| k == "Fulcio OIDC Issuer")
    {
        let _ = writeln!(out, "  fulcio[\"Fulcio: {}\"]", sanitize_label(issuer));
        let _ = writeln!(out, "  stmt --> fulcio");
        has_edges = true;
    }

    if let Some(tlog) = object.tables.iter().find(|t| t.title == TLOG_TABLE_TITLE)
        && let Some(first) = tlog.rows.first()
    {
        let idx_str = first.first().map(String::as_str).unwrap_or("?");
        let hashes = first.get(4).map(String::as_str).unwrap_or("0");
        let _ = writeln!(
            out,
            "  rekor[\"Rekor log #{idx_str} ({hashes} proof hashes)\"]"
        );
        let _ = writeln!(out, "  stmt --> rekor");
        has_edges = true;
    }

    has_edges.then_some(out)
}

fn sanitize_label(text: &str) -> String {
    text.chars()
        .take(44)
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
