// SPDX-License-Identifier: AGPL-3.0-only
//! Thin adapter delegating offline, read-only inspection of JWK / JWKS and
//! OpenSSH public keys & certificates to `sorane_trust_artifacts`.
//! Private and symmetric key material is never printed or exported.

use sorane_trust_artifacts::{ArtifactKind, ArtifactObject};

use super::{Kind, Object};

const SSH_PREFIXES: &[&str] = &[
    "ssh-rsa ",
    "ssh-dss ",
    "ssh-ed25519 ",
    "ecdsa-sha2-nistp256 ",
    "ecdsa-sha2-nistp384 ",
    "ecdsa-sha2-nistp521 ",
    "sk-ssh-ed25519@openssh.com ",
    "sk-ecdsa-sha2-nistp256@openssh.com ",
    "ssh-ml-dsa-44 ",
    "ssh-ml-dsa-65 ",
    "ssh-ml-dsa-87 ",
    "ssh-rsa-cert-v01@openssh.com ",
    "ssh-dss-cert-v01@openssh.com ",
    "ssh-ed25519-cert-v01@openssh.com ",
    "ecdsa-sha2-nistp256-cert-v01@openssh.com ",
    "ecdsa-sha2-nistp384-cert-v01@openssh.com ",
    "ecdsa-sha2-nistp521-cert-v01@openssh.com ",
    "sk-ssh-ed25519-cert-v01@openssh.com ",
    "sk-ecdsa-sha2-nistp256-cert-v01@openssh.com ",
    "ssh-ml-dsa-44-cert-v01@openssh.com ",
    "ssh-ml-dsa-65-cert-v01@openssh.com ",
    "ssh-ml-dsa-87-cert-v01@openssh.com ",
];

const JWK_SET_TABLE_TITLE: &str = "JWK Set keys";
const JWK_SET_TABLE_HEADERS: &[&str] = &[
    "Key ID (kid)",
    "Type (kty)",
    "Algorithm / Curve",
    "Use / Ops",
    "Key size",
    "Key material",
    "Cryptographic profile",
];

pub(super) fn candidate(trimmed: &[u8]) -> bool {
    jwk_candidate(trimmed) || ssh_candidate(trimmed)
}

fn jwk_candidate(trimmed: &[u8]) -> bool {
    if !trimmed.starts_with(b"{") {
        return false;
    }
    let head_len = trimmed.len().min(4096);
    let Ok(head) = std::str::from_utf8(&trimmed[..head_len]) else {
        return false;
    };
    head.contains("\"kty\"")
}

fn ssh_candidate(trimmed: &[u8]) -> bool {
    let head_len = trimmed.len().min(512);
    let Ok(head) = std::str::from_utf8(&trimmed[..head_len]) else {
        return false;
    };
    for line in head.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        return SSH_PREFIXES.iter().any(|prefix| line.starts_with(prefix));
    }
    false
}

pub(super) fn inspect(data: &[u8]) -> Result<Option<Vec<Object>>, String> {
    let Some(inspection) =
        sorane_trust_artifacts::inspect_artifact(data).map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    let objects: Vec<Object> = inspection
        .objects
        .into_iter()
        .filter_map(convert_artifact_object)
        .collect();
    if objects.is_empty() {
        Ok(None)
    } else {
        Ok(Some(objects))
    }
}

fn convert_artifact_object(artifact: ArtifactObject) -> Option<Object> {
    let kind = match artifact.kind {
        ArtifactKind::JwkSet => Kind::JwkSet,
        ArtifactKind::SshKey => Kind::SshKey,
        ArtifactKind::SshCertificate => Kind::SshCertificate,
        _ => return None,
    };
    let mut out = Object::new(kind, artifact.source, artifact.byte_size);
    for (label, value) in artifact.fields {
        out.field(label, value);
    }
    for src_table in artifact.tables {
        if src_table.title == JWK_SET_TABLE_TITLE {
            let table = out.table(JWK_SET_TABLE_TITLE, JWK_SET_TABLE_HEADERS, src_table.total);
            table.rows = src_table.rows;
        }
    }
    out.warnings = artifact.warnings;
    Some(out)
}
