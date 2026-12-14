// SPDX-License-Identifier: AGPL-3.0-only
//! Offline, read-only inspection of JWK / JWKS and OpenSSH public keys & certificates.
//! Private and symmetric key material is never printed or exported.

use std::fmt::Write;

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE_NO_PAD},
};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{Kind, MAX_ROWS, Object};

const KNOWN_JWK_KTYS: &[&str] = &["RSA", "EC", "OKP", "oct", "AKP"];
const SECRET_JWK_FIELDS: &[&str] = &["d", "p", "q", "dp", "dq", "qi", "oth", "k", "priv"];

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
    let Ok(text) = std::str::from_utf8(data) else {
        return Ok(None);
    };
    let trimmed = text.trim();
    if jwk_candidate(trimmed.as_bytes()) {
        return Ok(inspect_jwk(trimmed, data.len()).map(|o| vec![o]));
    }
    if ssh_candidate(trimmed.as_bytes()) {
        return Ok(inspect_ssh(trimmed, data.len()));
    }
    Ok(None)
}

fn inspect_jwk(text: &str, byte_size: usize) -> Option<Object> {
    let value: Value = serde_json::from_str(text).ok()?;
    let obj = value.as_object()?;

    if let Some(keys) = obj.get("keys").and_then(Value::as_array) {
        if !keys.iter().any(is_valid_jwk) {
            return None;
        }
        let mut out = Object::new(Kind::JwkSet, "File bytes", byte_size);
        out.field("Key count", keys.len());
        let mut redacted_count = 0usize;
        let mut weak_count = 0usize;
        let table = out.table(
            "JWK Set keys",
            &[
                "Key ID (kid)",
                "Type (kty)",
                "Algorithm / Curve",
                "Use / Ops",
                "Key size",
                "Key material",
                "Cryptographic profile",
            ],
            keys.len(),
        );
        for key in keys.iter().take(MAX_ROWS) {
            let Some(summary) = summarize_jwk(key) else {
                continue;
            };
            if summary.has_secret {
                redacted_count += 1;
            }
            if summary.is_weak {
                weak_count += 1;
            }
            table.rows.push(vec![
                summary.kid,
                summary.kty,
                summary.alg_or_crv,
                summary.use_or_ops,
                summary.key_size,
                if summary.has_secret {
                    "Private / symmetric (redacted)".into()
                } else {
                    "Public".into()
                },
                summary.posture,
            ]);
        }
        if redacted_count > 0 {
            out.warnings.push(format!(
                "{redacted_count} key(s) contain private or symmetric key material (redacted from display)"
            ));
        }
        if weak_count > 0 {
            out.warnings.push(format!(
                "{weak_count} key(s) use weak legacy algorithms or < 2048-bit RSA"
            ));
        }
        return Some(out);
    }

    if !is_valid_jwk(&value) {
        return None;
    }
    let summary = summarize_jwk(&value)?;
    let mut out = Object::new(Kind::JwkSet, "File bytes", byte_size);
    out.field("Format", "Single JWK");
    if !summary.kid.is_empty() {
        out.field("Key ID (kid)", &summary.kid);
    }
    out.field("Key type (kty)", &summary.kty);
    if !summary.alg_or_crv.is_empty() {
        out.field("Algorithm / Curve", &summary.alg_or_crv);
    }
    if !summary.use_or_ops.is_empty() {
        out.field("Use / Key ops", &summary.use_or_ops);
    }
    if !summary.key_size.is_empty() {
        out.field("Key size", &summary.key_size);
    }
    out.field(
        "Key material",
        if summary.has_secret {
            "Private / symmetric (redacted)"
        } else {
            "Public"
        },
    );
    out.field("Cryptographic profile", &summary.posture);
    if summary.has_secret {
        out.warnings
            .push("Private or symmetric key material detected and redacted from display".into());
    }
    if summary.is_weak {
        out.warnings.push(format!(
            "Weak legacy key or algorithm observed: {}",
            summary.posture
        ));
    }
    Some(out)
}

fn is_valid_jwk(value: &Value) -> bool {
    value
        .get("kty")
        .and_then(Value::as_str)
        .is_some_and(|kty| KNOWN_JWK_KTYS.contains(&kty))
}

struct JwkSummary {
    kid: String,
    kty: String,
    alg_or_crv: String,
    use_or_ops: String,
    key_size: String,
    has_secret: bool,
    is_weak: bool,
    posture: String,
}

fn summarize_jwk(value: &Value) -> Option<JwkSummary> {
    let obj = value.as_object()?;
    let kty = obj.get("kty")?.as_str()?.to_owned();
    let kid = obj
        .get("kid")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let alg = obj.get("alg").and_then(Value::as_str).unwrap_or_default();
    let crv = obj.get("crv").and_then(Value::as_str).unwrap_or_default();
    let alg_or_crv = match (alg.is_empty(), crv.is_empty()) {
        (false, false) => format!("{alg} · {crv}"),
        (false, true) => alg.to_owned(),
        (true, false) => crv.to_owned(),
        (true, true) => String::new(),
    };
    let use_str = obj.get("use").and_then(Value::as_str).unwrap_or_default();
    let ops = obj
        .get("key_ops")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let use_or_ops = match (use_str.is_empty(), ops.is_empty()) {
        (false, false) => format!("{use_str} ({ops})"),
        (false, true) => use_str.to_owned(),
        (true, false) => ops,
        (true, true) => String::new(),
    };

    let has_secret = SECRET_JWK_FIELDS
        .iter()
        .any(|field| obj.contains_key(*field));

    let rsa_bits = if kty == "RSA" {
        obj.get("n")
            .and_then(Value::as_str)
            .and_then(|n| URL_SAFE_NO_PAD.decode(n).ok())
            .and_then(|bytes| effective_bit_len(&bytes))
    } else {
        None
    };

    let key_size = if let Some(bits) = rsa_bits {
        format!("{bits} bits")
    } else if kty == "AKP" {
        obj.get("pub")
            .and_then(Value::as_str)
            .and_then(|p| URL_SAFE_NO_PAD.decode(p).ok())
            .map(|b| format!("{} bytes (pub)", b.len()))
            .unwrap_or_default()
    } else if !crv.is_empty() {
        crv.to_owned()
    } else {
        String::new()
    };

    let alg_lower = alg.to_ascii_lowercase();
    let is_pqc = kty == "AKP"
        || alg_lower.contains("ml-dsa")
        || alg_lower.contains("ml-kem")
        || alg_lower.contains("slh-dsa")
        || alg_lower.contains("fn-dsa")
        || alg_lower.contains("falcon");
    let is_weak = rsa_bits.is_some_and(|b| b < 2048)
        || alg_lower == "rs1"
        || alg_lower == "rsa1_5"
        || alg_lower.contains("sha1");

    let posture = if is_weak {
        "Legacy / weak".into()
    } else if is_pqc {
        "Post-quantum".into()
    } else if kty == "oct" {
        "Symmetric (review key strength)".into()
    } else if matches!(kty.as_str(), "RSA" | "EC" | "OKP") {
        "Classical (quantum-vulnerable)".into()
    } else {
        "Unclassified".into()
    };

    Some(JwkSummary {
        kid,
        kty,
        alg_or_crv,
        use_or_ops,
        key_size,
        has_secret,
        is_weak,
        posture,
    })
}

fn effective_bit_len(bytes: &[u8]) -> Option<usize> {
    let first_nonzero = bytes.iter().position(|&b| b != 0)?;
    let significant = &bytes[first_nonzero..];
    let leading_zeros = significant[0].leading_zeros() as usize;
    Some(significant.len() * 8 - leading_zeros)
}

fn inspect_ssh(text: &str, byte_size: usize) -> Option<Vec<Object>> {
    let mut objects = Vec::new();
    for (line_idx, raw_line) in text.lines().enumerate() {
        if objects.len() >= MAX_ROWS {
            break;
        }
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(key_type) = parts.next() else {
            continue;
        };
        let Some(blob_b64) = parts.next() else {
            continue;
        };
        if !SSH_PREFIXES.iter().any(|p| p.trim_end() == key_type) {
            continue;
        }
        let comment = parts.collect::<Vec<_>>().join(" ");
        let Ok(blob) = STANDARD.decode(blob_b64) else {
            let mut obj = Object::new(
                Kind::SshKey,
                format!("Line {}", line_idx + 1),
                raw_line.len(),
            );
            obj.field("Key type", key_type);
            obj.warnings
                .push("Could not base64-decode OpenSSH key blob".into());
            objects.push(obj);
            continue;
        };

        let is_cert = key_type.ends_with("-cert-v01@openssh.com");
        let kind = if is_cert {
            Kind::SshCertificate
        } else {
            Kind::SshKey
        };
        let source = if objects.is_empty() && text.lines().count() <= 1 {
            "File bytes".to_owned()
        } else {
            format!("SSH entry #{}", line_idx + 1)
        };
        let mut obj = Object::new(kind, source, blob.len().min(byte_size));
        obj.field("Key type", key_type);
        let fp = format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(&blob)));
        obj.field("Fingerprint (SHA-256)", fp);
        if !comment.is_empty() {
            obj.field("Comment", comment);
        }

        if is_cert {
            parse_ssh_certificate(&mut obj, key_type, &blob);
        } else {
            parse_ssh_public_key(&mut obj, key_type, &blob);
        }
        objects.push(obj);
    }
    if objects.is_empty() {
        None
    } else {
        Some(objects)
    }
}

fn read_ssh_string<'a>(buf: &'a [u8], cursor: &mut usize) -> Option<&'a [u8]> {
    if *cursor + 4 > buf.len() {
        return None;
    }
    let len = u32::from_be_bytes(buf[*cursor..*cursor + 4].try_into().ok()?) as usize;
    *cursor += 4;
    if *cursor + len > buf.len() {
        return None;
    }
    let slice = &buf[*cursor..*cursor + len];
    *cursor += len;
    Some(slice)
}

fn read_ssh_u32(buf: &[u8], cursor: &mut usize) -> Option<u32> {
    if *cursor + 4 > buf.len() {
        return None;
    }
    let v = u32::from_be_bytes(buf[*cursor..*cursor + 4].try_into().ok()?);
    *cursor += 4;
    Some(v)
}

fn read_ssh_u64(buf: &[u8], cursor: &mut usize) -> Option<u64> {
    if *cursor + 8 > buf.len() {
        return None;
    }
    let v = u64::from_be_bytes(buf[*cursor..*cursor + 8].try_into().ok()?);
    *cursor += 8;
    Some(v)
}

fn parse_ssh_public_key(obj: &mut Object, expected_type: &str, blob: &[u8]) {
    let mut cursor = 0;
    let Some(wire_type) =
        read_ssh_string(blob, &mut cursor).and_then(|b| std::str::from_utf8(b).ok())
    else {
        obj.warnings
            .push("Truncated OpenSSH public key header".into());
        return;
    };
    if wire_type != expected_type {
        obj.warnings.push(format!(
            "Key type mismatch: line declares {expected_type}, blob declares {wire_type}"
        ));
    }

    match wire_type {
        "ssh-rsa" => {
            let _e = read_ssh_string(blob, &mut cursor);
            let bits = read_ssh_string(blob, &mut cursor).and_then(effective_bit_len);
            if let Some(bits) = bits {
                obj.field("Key size", format!("{bits} bits (RSA modulus)"));
                if bits < 2048 {
                    obj.field("Cryptographic profile", "Legacy / weak");
                    obj.warnings.push(format!(
                        "Weak legacy RSA key size observed: {bits} bits (< 2048)"
                    ));
                } else {
                    obj.field("Cryptographic profile", "Classical (quantum-vulnerable)");
                }
            } else {
                obj.field("Cryptographic profile", "Classical (quantum-vulnerable)");
            }
            obj.warnings.push(
                "ssh-rsa key format: ensure rsa-sha2-256/512 (not legacy SHA-1 ssh-rsa) is enforced in sshd_config"
                    .into(),
            );
        }
        "ssh-dss" => {
            obj.field("Cryptographic profile", "Legacy / weak");
            obj.warnings
                .push("Deprecated legacy DSA (ssh-dss) key; immediate replacement required".into());
        }
        "ssh-ed25519" | "sk-ssh-ed25519@openssh.com" => {
            obj.field("Key size", "256 bits (Ed25519)");
            obj.field("Cryptographic profile", "Classical (quantum-vulnerable)");
        }
        "ecdsa-sha2-nistp256" | "sk-ecdsa-sha2-nistp256@openssh.com" => {
            obj.field("Key size", "256 bits (NIST P-256)");
            obj.field("Cryptographic profile", "Classical (quantum-vulnerable)");
        }
        "ecdsa-sha2-nistp384" => {
            obj.field("Key size", "384 bits (NIST P-384)");
            obj.field("Cryptographic profile", "Classical (quantum-vulnerable)");
        }
        "ecdsa-sha2-nistp521" => {
            obj.field("Key size", "521 bits (NIST P-521)");
            obj.field("Cryptographic profile", "Classical (quantum-vulnerable)");
        }
        _ => {
            obj.field("Cryptographic profile", "Unclassified");
        }
    }
}

fn parse_ssh_certificate(obj: &mut Object, expected_type: &str, blob: &[u8]) {
    let mut cursor = 0;
    let Some(wire_type) =
        read_ssh_string(blob, &mut cursor).and_then(|b| std::str::from_utf8(b).ok())
    else {
        obj.warnings
            .push("Truncated OpenSSH certificate header".into());
        return;
    };
    if wire_type != expected_type {
        obj.warnings.push(format!(
            "Certificate type mismatch: line declares {expected_type}, blob declares {wire_type}"
        ));
    }

    // nonce
    if read_ssh_string(blob, &mut cursor).is_none() {
        obj.warnings
            .push("Truncated OpenSSH certificate nonce".into());
        return;
    }

    // Key-type-specific public key fields
    let mut rsa_bits = None;
    let pubkey_ok = match wire_type {
        "ssh-rsa-cert-v01@openssh.com" => {
            let _e = read_ssh_string(blob, &mut cursor);
            let n = read_ssh_string(blob, &mut cursor);
            rsa_bits = n.and_then(effective_bit_len);
            n.is_some()
        }
        "ssh-dss-cert-v01@openssh.com" => {
            read_ssh_string(blob, &mut cursor).is_some()
                && read_ssh_string(blob, &mut cursor).is_some()
                && read_ssh_string(blob, &mut cursor).is_some()
                && read_ssh_string(blob, &mut cursor).is_some()
        }
        "ssh-ed25519-cert-v01@openssh.com" => read_ssh_string(blob, &mut cursor).is_some(),
        "sk-ssh-ed25519-cert-v01@openssh.com" => {
            read_ssh_string(blob, &mut cursor).is_some()
                && read_ssh_string(blob, &mut cursor).is_some()
        }
        "ecdsa-sha2-nistp256-cert-v01@openssh.com"
        | "ecdsa-sha2-nistp384-cert-v01@openssh.com"
        | "ecdsa-sha2-nistp521-cert-v01@openssh.com" => {
            read_ssh_string(blob, &mut cursor).is_some()
                && read_ssh_string(blob, &mut cursor).is_some()
        }
        "sk-ecdsa-sha2-nistp256-cert-v01@openssh.com" => {
            read_ssh_string(blob, &mut cursor).is_some()
                && read_ssh_string(blob, &mut cursor).is_some()
                && read_ssh_string(blob, &mut cursor).is_some()
        }
        _ => false,
    };
    if !pubkey_ok {
        obj.warnings
            .push("Could not decode OpenSSH certificate public key fields".into());
        return;
    }

    let Some(serial) = read_ssh_u64(blob, &mut cursor) else {
        obj.warnings
            .push("Truncated OpenSSH certificate serial".into());
        return;
    };
    let Some(cert_type) = read_ssh_u32(blob, &mut cursor) else {
        obj.warnings
            .push("Truncated OpenSSH certificate type".into());
        return;
    };
    let Some(key_id_bytes) = read_ssh_string(blob, &mut cursor) else {
        obj.warnings
            .push("Truncated OpenSSH certificate key_id".into());
        return;
    };
    let Some(principals_bytes) = read_ssh_string(blob, &mut cursor) else {
        obj.warnings
            .push("Truncated OpenSSH certificate principals".into());
        return;
    };
    let Some(valid_after) = read_ssh_u64(blob, &mut cursor) else {
        obj.warnings
            .push("Truncated OpenSSH certificate valid_after".into());
        return;
    };
    let Some(valid_before) = read_ssh_u64(blob, &mut cursor) else {
        obj.warnings
            .push("Truncated OpenSSH certificate valid_before".into());
        return;
    };
    let Some(crit_opts) = read_ssh_string(blob, &mut cursor) else {
        return;
    };
    let Some(exts) = read_ssh_string(blob, &mut cursor) else {
        return;
    };
    let _reserved = read_ssh_string(blob, &mut cursor);
    let sig_key = read_ssh_string(blob, &mut cursor);
    let sig_blob = read_ssh_string(blob, &mut cursor);

    obj.field("Serial", serial);
    obj.field(
        "Certificate type",
        match cert_type {
            1 => "User certificate (1)",
            2 => "Host certificate (2)",
            _ => "Unknown",
        },
    );
    obj.field("Key ID", String::from_utf8_lossy(key_id_bytes));

    let principals = decode_ssh_name_list(principals_bytes);
    if !principals.is_empty() {
        obj.field("Valid principals", principals.join(", "));
    }
    obj.field("Valid after (UTC)", format_ssh_time(valid_after));
    obj.field("Valid before (UTC)", format_ssh_time(valid_before));

    if let Some(bits) = rsa_bits {
        obj.field("Key size", format!("{bits} bits (RSA modulus)"));
    }

    let crit_names = decode_ssh_option_names(crit_opts);
    if !crit_names.is_empty() {
        obj.field("Critical options", crit_names.join(", "));
    }
    let ext_names = decode_ssh_option_names(exts);
    if !ext_names.is_empty() {
        obj.field("Extensions", ext_names.join(", "));
    }

    if let Some(ca_blob) = sig_key {
        let mut ca_cur = 0;
        let ca_type = read_ssh_string(ca_blob, &mut ca_cur)
            .and_then(|b| std::str::from_utf8(b).ok())
            .unwrap_or("unknown");
        let ca_fp = format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(ca_blob)));
        obj.field("Signing CA key", format!("{ca_type} · {ca_fp}"));
    }

    let mut weak_sig = false;
    if let Some(sig) = sig_blob {
        let mut sig_cur = 0;
        let sig_alg = read_ssh_string(sig, &mut sig_cur)
            .and_then(|b| std::str::from_utf8(b).ok())
            .unwrap_or("unknown");
        let sig_val_len = read_ssh_string(sig, &mut sig_cur)
            .map(|b| b.len())
            .unwrap_or(0);
        obj.field(
            "Signature algorithm",
            format!("{sig_alg} ({sig_val_len} bytes)"),
        );
        if sig_alg == "ssh-rsa" || sig_alg == "ssh-dss" {
            weak_sig = true;
            obj.warnings.push(format!(
                "Weak legacy SHA-1 OpenSSH certificate signature algorithm observed: {sig_alg}"
            ));
        }
    }

    let weak_key = wire_type.starts_with("ssh-dss") || rsa_bits.is_some_and(|b| b < 2048);
    if weak_key || weak_sig {
        obj.field("Cryptographic profile", "Legacy / weak");
    } else {
        obj.field("Cryptographic profile", "Classical (quantum-vulnerable)");
    }
}

fn decode_ssh_name_list(buf: &[u8]) -> Vec<String> {
    let mut cursor = 0;
    let mut out = Vec::new();
    while cursor < buf.len() && out.len() < MAX_ROWS {
        let Some(item) = read_ssh_string(buf, &mut cursor) else {
            break;
        };
        out.push(String::from_utf8_lossy(item).into_owned());
    }
    out
}

fn decode_ssh_option_names(buf: &[u8]) -> Vec<String> {
    let mut cursor = 0;
    let mut out = Vec::new();
    while cursor < buf.len() && out.len() < MAX_ROWS {
        let Some(name) = read_ssh_string(buf, &mut cursor) else {
            break;
        };
        if read_ssh_string(buf, &mut cursor).is_none() {
            break;
        }
        out.push(String::from_utf8_lossy(name).into_owned());
    }
    out
}

fn format_ssh_time(secs: u64) -> String {
    if secs == 0 {
        return "epoch (0)".into();
    }
    if secs == u64::MAX {
        return "forever".into();
    }
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let mut year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    let mut out = String::with_capacity(24);
    let _ = write!(
        out,
        "{year:04}-{month:02}-{day:02} {hour:02}:{min:02}:{sec:02} UTC"
    );
    out
}
