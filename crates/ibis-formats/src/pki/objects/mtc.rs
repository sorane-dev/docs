// SPDX-License-Identifier: AGPL-3.0-only
//! Offline inspection and Merkle path visualization for IETF PLANTS
//! Merkle Tree Certificates (`draft-ietf-plants-merkle-tree-certs`).

use std::fmt::Write;

use sha2::{Digest, Sha256};
use x509_cert::Certificate;

use super::{Object, hex};

/// Experimental IETF PLANTS WG OID arc for `id-alg-mtcProof`
/// (`1.3.6.1.4.1.44363.47.0` prior to plants-07, `.1`+ for plants-07 and later).
pub const MTC_DRAFT_OID_PREFIX: &str = "1.3.6.1.4.1.44363.47.";

pub const MTC_PROOF_TABLE_TITLE: &str = "MTC Merkle inclusion proof";
pub const MTC_COSIG_TABLE_TITLE: &str = "MTC cosigner signatures";
pub const MTC_SIZE_TABLE_TITLE: &str = "MTC authentication overhead comparison";

const MAX_PROOF_STEPS: usize = 64;
const MAX_COSIGNATURES: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SiblingSide {
    Left,
    Right,
}

impl SiblingSide {
    fn label(self) -> &'static str {
        match self {
            Self::Left => "Left sibling (p || r)",
            Self::Right => "Right sibling (r || p)",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProofStep {
    pub step: usize,
    pub side: Option<SiblingSide>,
    pub sibling_hash: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cosignature {
    pub cosigner_id: Vec<u8>,
    pub signature_len: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MtcProof {
    pub start: u64,
    pub end: u64,
    pub inclusion_proof: Vec<[u8; 32]>,
    pub cosignatures: Vec<Cosignature>,
    pub inclusion_bytes: usize,
    pub cosignature_bytes: usize,
}

impl MtcProof {
    pub fn is_landmark_relative(&self) -> bool {
        self.cosignatures.is_empty()
    }
}

pub fn is_mtc_signature_oid(oid: &str) -> bool {
    oid.starts_with(MTC_DRAFT_OID_PREFIX)
}

/// Decode TLS-presentation-language `MTCProof` carried directly in X.509 `signatureValue`
/// with no ASN.1 wrapping:
/// ```text
/// struct {
///   uint64 start;
///   uint64 end;
///   opaque inclusion_proof<0..2^16-1>;  // multiple of 32 bytes (SHA-256)
///   MTCSignature signatures<0..2^16-1>;
/// } MTCProof;
/// ```
pub fn decode_mtc_proof(bytes: &[u8]) -> Result<MtcProof, &'static str> {
    if bytes.len() < 18 {
        return Err("MTCProof shorter than minimum header (18 bytes)");
    }
    let start = u64::from_be_bytes(bytes[0..8].try_into().unwrap());
    let end = u64::from_be_bytes(bytes[8..16].try_into().unwrap());
    if start >= end {
        return Err("MTCProof subtree range invalid (start >= end)");
    }

    let proof_len = u16::from_be_bytes([bytes[16], bytes[17]]) as usize;
    let mut cursor = 18;
    if cursor + proof_len > bytes.len() {
        return Err("MTCProof inclusion_proof truncated");
    }
    if proof_len % 32 != 0 {
        return Err("MTCProof inclusion_proof length is not a multiple of 32 bytes");
    }
    let step_count = proof_len / 32;
    if step_count > MAX_PROOF_STEPS {
        return Err("MTCProof inclusion_proof exceeds 64-level bound");
    }

    let mut inclusion_proof = Vec::with_capacity(step_count);
    for chunk in bytes[cursor..cursor + proof_len].chunks_exact(32) {
        let mut node = [0u8; 32];
        node.copy_from_slice(chunk);
        inclusion_proof.push(node);
    }
    cursor += proof_len;

    if cursor + 2 > bytes.len() {
        return Err("MTCProof missing signatures vector length");
    }
    let sigs_len = u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]) as usize;
    cursor += 2;
    if cursor + sigs_len != bytes.len() {
        return Err("MTCProof signatures length does not match remaining bytes");
    }

    let sigs_end = cursor + sigs_len;
    let mut cosignatures = Vec::new();
    while cursor < sigs_end {
        if cosignatures.len() >= MAX_COSIGNATURES {
            return Err("MTCProof exceeds maximum cosignature count");
        }
        if cursor + 1 > sigs_end {
            return Err("MTCProof truncated cosigner_id length");
        }
        let id_len = bytes[cursor] as usize;
        cursor += 1;
        if id_len == 0 || cursor + id_len + 2 > sigs_end {
            return Err("MTCProof truncated cosigner_id or signature length");
        }
        let cosigner_id = bytes[cursor..cursor + id_len].to_vec();
        cursor += id_len;
        let sig_len = u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]) as usize;
        cursor += 2;
        if sig_len == 0 || cursor + sig_len > sigs_end {
            return Err("MTCProof truncated cosigner signature bytes");
        }
        cursor += sig_len;
        cosignatures.push(Cosignature {
            cosigner_id,
            signature_len: sig_len,
        });
    }

    Ok(MtcProof {
        start,
        end,
        inclusion_proof,
        cosignatures,
        inclusion_bytes: proof_len,
        cosignature_bytes: sigs_len,
    })
}

/// Evaluate `draft-ietf-plants-merkle-tree-certs` Section 4.3.2 subtree inclusion proof
/// geometry and compute the expected subtree root hash from a leaf hash.
pub fn evaluate_subtree_proof(
    start: u64,
    end: u64,
    index: u64,
    entry_hash: [u8; 32],
    inclusion_proof: &[[u8; 32]],
) -> Result<(Vec<ProofStep>, [u8; 32]), &'static str> {
    if start >= end || index < start || index >= end {
        return Err("log index is outside subtree [start, end)");
    }
    let mut fn_idx = index - start;
    let mut sn_idx = end - start - 1;
    let mut r = entry_hash;
    let mut steps = Vec::with_capacity(inclusion_proof.len());

    for (i, sibling) in inclusion_proof.iter().enumerate() {
        if sn_idx == 0 {
            return Err("inclusion proof has extra sibling nodes beyond subtree root");
        }
        let side = if (fn_idx & 1) == 1 || fn_idx == sn_idx {
            let mut hasher = Sha256::new();
            hasher.update([0x01]);
            hasher.update(sibling);
            hasher.update(r);
            r = hasher.finalize().into();
            while (fn_idx & 1) == 0 && fn_idx != 0 {
                fn_idx >>= 1;
                sn_idx >>= 1;
            }
            SiblingSide::Left
        } else {
            let mut hasher = Sha256::new();
            hasher.update([0x01]);
            hasher.update(r);
            hasher.update(sibling);
            r = hasher.finalize().into();
            SiblingSide::Right
        };
        fn_idx >>= 1;
        sn_idx >>= 1;
        steps.push(ProofStep {
            step: i + 1,
            side: Some(side),
            sibling_hash: *sibling,
        });
    }

    if sn_idx != 0 {
        return Err("inclusion proof ended before reaching subtree root");
    }
    Ok((steps, r))
}

fn serial_as_u64(bytes: &[u8]) -> Option<u64> {
    let trimmed = bytes
        .iter()
        .skip_while(|&&b| b == 0)
        .copied()
        .collect::<Vec<_>>();
    if trimmed.len() > 8 {
        return None;
    }
    let mut buf = [0u8; 8];
    let offset = 8 - trimmed.len();
    buf[offset..].copy_from_slice(&trimmed);
    Some(u64::from_be_bytes(buf))
}

/// Inspect an X.509 certificate's `signatureAlgorithm` and, if it is an MTC proof OID,
/// decode `signatureValue` as an `MTCProof` and append structured attributes and tables.
pub(super) fn append_mtc_details(object: &mut Object, cert: &Certificate) {
    let oid = cert.signature_algorithm.oid.to_string();
    if !is_mtc_signature_oid(&oid) {
        return;
    }

    let raw_proof = cert.signature.raw_bytes();
    let proof = match decode_mtc_proof(raw_proof) {
        Ok(p) => p,
        Err(reason) => {
            object.field("MTC certificate", "Detected (proof decode failed)");
            object.warnings.push(format!(
                "Could not decode MTCProof in signatureValue: {reason}"
            ));
            return;
        }
    };

    let mode = if proof.is_landmark_relative() {
        "Landmark-relative (signatureless)"
    } else {
        "Standalone (cosigned subtree)"
    };
    let subtree_size = proof.end - proof.start;
    let log_index = serial_as_u64(cert.tbs_certificate.serial_number.as_bytes());

    object.field("MTC mode", mode);
    object.field(
        "MTC subtree range",
        format!(
            "[{}, {}) · {} entries",
            proof.start, proof.end, subtree_size
        ),
    );
    if let Some(index) = log_index {
        object.field("MTC log index (serial)", index);
    } else {
        object
            .warnings
            .push("Certificate serial number exceeds 64-bit MTC log index".into());
    }
    object.field(
        "MTC inclusion proof",
        format!(
            "{} steps · {} bytes",
            proof.inclusion_proof.len(),
            proof.inclusion_bytes
        ),
    );
    object.field(
        "MTC cosigner signatures",
        format!(
            "{} signature(s) · {} bytes",
            proof.cosignatures.len(),
            proof.cosignature_bytes
        ),
    );
    object.field("MTC total proof bytes", raw_proof.len());

    // Validate proof geometry against [start, end) and log index.
    let mut evaluated_steps: Vec<ProofStep> = proof
        .inclusion_proof
        .iter()
        .enumerate()
        .map(|(i, h)| ProofStep {
            step: i + 1,
            side: None,
            sibling_hash: *h,
        })
        .collect();

    if let Some(index) = log_index {
        // Use a deterministic placeholder leaf hash to check inclusion-proof path geometry.
        // Full cryptographic leaf hash verification requires the issuer's log-entry encoding
        // and predistributed landmark / cosigner trust configuration.
        let placeholder_leaf: [u8; 32] =
            Sha256::digest(cert.tbs_certificate.serial_number.as_bytes()).into();
        match evaluate_subtree_proof(
            proof.start,
            proof.end,
            index,
            placeholder_leaf,
            &proof.inclusion_proof,
        ) {
            Ok((steps, _)) => {
                evaluated_steps = steps;
                object.field(
                    "MTC proof geometry",
                    "Valid RFC 9162 subtree path (offline geometry only; landmark/cosigner trust not checked)",
                );
            }
            Err(reason) => {
                object.field("MTC proof geometry", format!("Invalid ({reason})"));
                object.warnings.push(format!(
                    "MTC subtree inclusion proof geometry invalid: {reason}"
                ));
            }
        }
    }

    if !evaluated_steps.is_empty() {
        let table = object.table(
            MTC_PROOF_TABLE_TITLE,
            &["Step", "Combine order", "Sibling node hash (SHA-256)"],
            evaluated_steps.len(),
        );
        for step in &evaluated_steps {
            table.rows.push(vec![
                step.step.to_string(),
                step.side
                    .map(SiblingSide::label)
                    .unwrap_or("Not evaluated")
                    .into(),
                hex(&step.sibling_hash),
            ]);
        }
    }

    if !proof.cosignatures.is_empty() {
        let table = object.table(
            MTC_COSIG_TABLE_TITLE,
            &["Cosigner", "Trust Anchor ID (hex)", "Signature bytes"],
            proof.cosignatures.len(),
        );
        for (idx, cosig) in proof.cosignatures.iter().enumerate() {
            table.rows.push(vec![
                format!("Cosigner {}", idx + 1),
                hex(&cosig.cosigner_id),
                cosig.signature_len.to_string(),
            ]);
        }
    }

    // Size comparison against PQC X.509 + 2 CT SCTs (draft-ietf-plants-merkle-tree-certs Section 1).
    let proof_bytes = raw_proof.len();
    let pct_vs = |baseline: usize| -> String {
        if proof_bytes <= baseline {
            let saved = ((baseline - proof_bytes) * 100) / baseline;
            format!("-{saved}% vs baseline")
        } else {
            let added = ((proof_bytes - baseline) * 100) / baseline;
            format!("+{added}% vs baseline")
        }
    };
    let cmp = object.table(
        MTC_SIZE_TABLE_TITLE,
        &[
            "Authentication format",
            "Auth overhead (bytes)",
            "Comparison",
        ],
        4,
    );
    cmp.rows.push(vec![
        format!("This MTC ({mode})"),
        proof_bytes.to_string(),
        "Observed MTCProof".into(),
    ]);
    cmp.rows.push(vec![
        "Classical X.509 (ECDSA P-256 + 2 SCTs)".into(),
        "192".into(),
        pct_vs(192),
    ]);
    cmp.rows.push(vec![
        "PQC X.509 (ML-DSA-44 leaf sig + 2 SCTs)".into(),
        "7260".into(),
        pct_vs(7260),
    ]);
    cmp.rows.push(vec![
        "PQC X.509 (ML-DSA-65 leaf sig + 2 SCTs)".into(),
        "9927".into(),
        pct_vs(9927),
    ]);
}

/// Render a Mermaid `flowchart BT` diagram of the Merkle inclusion path
/// from the certificate leaf up to the subtree landmark root.
pub fn merkle_mermaid_graph(object: &Object) -> Option<String> {
    let table = object
        .tables
        .iter()
        .find(|t| t.title == MTC_PROOF_TABLE_TITLE)?;
    if table.rows.is_empty() {
        return None;
    }
    let subtree = object
        .fields
        .iter()
        .find(|(k, _)| k == "MTC subtree range")
        .map(|(_, v)| v.as_str())
        .unwrap_or("Subtree");
    let log_index = object
        .fields
        .iter()
        .find(|(k, _)| k == "MTC log index (serial)")
        .map(|(_, v)| v.as_str())
        .unwrap_or("?");

    let mut out = String::from("flowchart BT\n");
    let _ = writeln!(out, "  leaf[\"Leaf index {log_index}\"]");
    let mut prev = String::from("leaf");
    for (idx, row) in table.rows.iter().take(16).enumerate() {
        let step_num = idx + 1;
        let order = row.get(1).map(String::as_str).unwrap_or_default();
        let hash_prefix: String = row
            .get(2)
            .map(|h| h.chars().take(12).collect())
            .unwrap_or_default();
        let side_short = if order.starts_with("Left") {
            "L"
        } else if order.starts_with("Right") {
            "R"
        } else {
            "?"
        };
        let sib_id = format!("s{step_num}");
        let node_id = format!("n{step_num}");
        let _ = writeln!(
            out,
            "  {sib_id}[\"Sibling {step_num} ({side_short}): {hash_prefix}…\"]"
        );
        let _ = writeln!(out, "  {node_id}[\"Hash step {step_num}\"]");
        let _ = writeln!(out, "  {prev} --> {node_id}");
        let _ = writeln!(out, "  {sib_id} --> {node_id}");
        prev = node_id;
    }
    let root_label: String = subtree.chars().take(40).collect();
    let _ = writeln!(out, "  root[\"Landmark Subtree {root_label}\"]");
    let _ = writeln!(out, "  {prev} --> root");
    Some(out)
}
