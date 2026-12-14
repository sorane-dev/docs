// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Security tools for document encryption, password strength assessment,
use super::*;

pub(super) fn get_document_provenance(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["docx", "xlsx", "pptx", "pdf", "jpg", "jpeg", "png", "tif", "tiff", "webp"],
        true,
    )?;
    let bytes = fs::read(&path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let file_name = path.file_name().and_then(|n| n.to_str());
    let report = ibis_formats::c2pa_inspect::inspect_document_c2pa(&bytes, file_name)
        .map_err(ToolError::invalid)?;
    Ok(json!({
        "path": path.display().to_string(),
        "report": report,
    }))
}

pub(super) const SIGNABLE_EXTENSIONS: &[&str] = &[
    "md", "markdown", "txt", "csv", "tsv", "json", "xml", "pdf", "docx", "xlsx", "pptx", "asc",
    "sig",
];

pub(super) fn get_detached_signature(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        SIGNABLE_EXTENSIONS,
        true,
    )?;
    let doc_bytes = fs::read(&path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;

    let (sig_source, sig_bytes) = if let Some(sig_arg) =
        args.get("signature_path").and_then(Value::as_str)
    {
        let sp = paths::resolve(&service.allow_dirs, sig_arg, &["asc", "sig", "pgp", "gpg"], true)?;
        let sb = fs::read(&sp)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", sp.display())))?;
        (sp.display().to_string(), sb)
    } else if std::str::from_utf8(&doc_bytes)
        .is_ok_and(|s| s.contains("-----BEGIN PGP SIGNED MESSAGE-----"))
    {
        (path.display().to_string(), doc_bytes.clone())
    } else {
        // Auto-discover adjacent sidecar `<path>.asc` or `<path>.sig`.
        let raw_str = path.to_string_lossy();
        let mut found = None;
        for ext in ["asc", "sig"] {
            let candidate_str = format!("{raw_str}.{ext}");
            if let Ok(resolved) =
                paths::resolve(&service.allow_dirs, &candidate_str, &["asc", "sig"], true)
                && let Ok(sb) = fs::read(&resolved)
            {
                found = Some((resolved.display().to_string(), sb));
                break;
            }
        }
        found.ok_or_else(|| {
            ToolError::invalid(
                "no signature_path provided, document is not PGP cleartext-signed, and no adjacent .asc/.sig sidecar found",
            )
        })?
    };

    if let Some(fingerprint) = args.get("registered_fingerprint") {
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        {
            if args.get("public_key").is_some() || args.get("public_key_path").is_some() {
                return Err(ToolError::invalid("choose one public key source"));
            }
            let fingerprint = fingerprint.as_str().ok_or_else(|| {
                ToolError::invalid("registered_fingerprint must be a string")
            })?;
            let mut result = super::openpgp_keys::verify_registered(
                service, fingerprint, &doc_bytes, &sig_bytes,
            )?;
            result["path"] = json!(path.display().to_string());
            result["signature_source"] = json!(sig_source);
            return Ok(result);
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            let _ = fingerprint;
            return Err(ToolError::invalid("registered OpenPGP keys are unavailable"));
        }
    }

    let pubkey_bytes: Option<Vec<u8>> = if let Some(pk_path_arg) =
        args.get("public_key_path").and_then(Value::as_str)
    {
        let pkp = paths::resolve(
            &service.allow_dirs,
            pk_path_arg,
            &["asc", "pgp", "gpg", "pub", "txt"],
            true,
        )?;
        Some(
            fs::read(&pkp)
                .map_err(|e| ToolError::invalid(format!("{}: {e}", pkp.display())))?,
        )
    } else {
        args.get("public_key")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.as_bytes().to_vec())
    };

    let expected_ns = args.get("namespace").and_then(Value::as_str);
    let verification = ibis_formats::detached_sig::verify_detached_signature(
        &doc_bytes,
        &sig_bytes,
        pubkey_bytes.as_deref(),
        expected_ns,
    );
    Ok(json!({
        "path": path.display().to_string(),
        "signature_source": sig_source,
        "verification": verification,
    }))
}

pub(super) fn parse_seed_hex(hex_str: &str) -> Result<[u8; 32], ToolError> {
    let trimmed = hex_str.trim();
    if trimmed.len() != 64 {
        return Err(ToolError::invalid("seed_hex must be exactly 64 hex characters (32 bytes)"));
    }
    let mut seed = [0u8; 32];
    for (i, slot) in seed.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&trimmed[i * 2..i * 2 + 2], 16)
            .map_err(|_| ToolError::invalid("seed_hex contains invalid hexadecimal digits"))?;
    }
    Ok(seed)
}

pub(super) fn apply_detached_signature(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    use ibis_formats::detached_sig::{
        export_openpgp_ed25519_public_key, export_ssh_ed25519_public_key,
        sign_openpgp_ed25519_cleartext, sign_openpgp_ed25519_detached, sign_sshsig_ed25519,
    };

    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        SIGNABLE_EXTENSIONS,
        true,
    )?;
    let out_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_path")?,
        &["sig", "asc", "md", "txt"],
        false,
    )?;
    let format = args
        .get("format")
        .and_then(Value::as_str)
        .unwrap_or("sshsig");
    let signer_label = args
        .get("signer_label")
        .and_then(Value::as_str)
        .unwrap_or("soraneDocs signer");
    let namespace = args
        .get("namespace")
        .and_then(Value::as_str)
        .unwrap_or("file");

    let seed = if let Some(hex_str) = args.get("seed_hex").and_then(Value::as_str) {
        parse_seed_hex(hex_str)?
    } else {
        let mut s = [0u8; 32];
        fill_os_random(&mut s)?;
        s
    };

    let doc_bytes = fs::read(&path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let created_unix = u32::try_from(crate::clock::unix_seconds().max(0)).unwrap_or(0);

    let (signature_text, public_key_text, fingerprint) = match format {
        "sshsig" => {
            let (sig, fp) = sign_sshsig_ed25519(&doc_bytes, &seed, namespace)
                .map_err(ToolError::invalid)?;
            let (pk, _) = export_ssh_ed25519_public_key(&seed, signer_label)
                .map_err(ToolError::invalid)?;
            (sig, pk, fp)
        }
        "openpgp_detached" => {
            let (sig, fp) = sign_openpgp_ed25519_detached(&doc_bytes, &seed, created_unix)
                .map_err(ToolError::invalid)?;
            let (pk, _) = export_openpgp_ed25519_public_key(&seed, signer_label, created_unix)
                .map_err(ToolError::invalid)?;
            (sig, pk, fp)
        }
        "openpgp_cleartext" => {
            let text = std::str::from_utf8(&doc_bytes)
                .map_err(|_| ToolError::invalid("openpgp_cleartext requires UTF-8 text input"))?;
            let (sig, fp) = sign_openpgp_ed25519_cleartext(text, &seed, created_unix)
                .map_err(ToolError::invalid)?;
            let (pk, _) = export_openpgp_ed25519_public_key(&seed, signer_label, created_unix)
                .map_err(ToolError::invalid)?;
            (sig, pk, fp)
        }
        other => {
            return Err(ToolError::invalid(format!(
                "unsupported signature format {other:?}; expected sshsig, openpgp_detached, or openpgp_cleartext"
            )));
        }
    };

    write_new_copy(&out_path, signature_text.as_bytes())?;
    let public_key_written =
        if let Some(pk_out_arg) = args.get("public_key_output_path").and_then(Value::as_str) {
            let pk_out = paths::resolve(
                &service.allow_dirs,
                pk_out_arg,
                &["pub", "asc", "txt"],
                false,
            )?;
            write_new_copy(&pk_out, public_key_text.as_bytes())?;
            Some(pk_out.display().to_string())
        } else {
            None
        };

    Ok(json!({
        "written": out_path.display().to_string(),
        "format": format,
        "fingerprint": fingerprint,
        "public_key": public_key_text,
        "public_key_written": public_key_written,
    }))
}

pub(super) const ENVELOPE_SOURCE_EXTENSIONS: &[&str] = &[
    "md", "markdown", "txt", "csv", "tsv", "json", "xml", "pdf", "docx", "xlsx", "pptx",
];

pub(super) fn export_encrypted_envelope(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        ENVELOPE_SOURCE_EXTENSIONS,
        true,
    )?;
    let out_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_path")?,
        &["age", "gpg", "pgp", "asc"],
        false,
    )?;
    let armored = args
        .get("armored")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| {
            out_path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("asc"))
        });
    let recipients_arg: Vec<String> = args
        .get("recipients")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let format = args.get("format").and_then(Value::as_str).unwrap_or_else(|| {
        if args.get("registered_recipients").is_some() {
            "openpgp_recipients"
        } else if !recipients_arg.is_empty()
            || out_path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("age"))
        {
            "age"
        } else {
            "openpgp_v6"
        }
    });

    if args.get("registered_recipients").is_some() && format != "openpgp_recipients" {
        return Err(ToolError::invalid("registered_recipients requires openpgp_recipients format"));
    }
    if format == "openpgp_recipients" {
        if args.get("recipients").is_some() || args.get("password").is_some()
            || args.get("preset").is_some()
        {
            return Err(ToolError::invalid("choose registered OpenPGP recipients without an age recipient or password"));
        }
        if out_path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("age")) {
            return Err(ToolError::invalid("use .gpg, .pgp or .asc for OpenPGP encryption"));
        }
    }

    let plaintext = fs::read(&path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("document.bin");

    let mut rng_err: Option<ToolError> = None;
    let mut rng = |buf: &mut [u8]| {
        if rng_err.is_none()
            && let Err(e) = fill_os_random(buf)
        {
            rng_err = Some(e);
        }
    };

    match format {
        "age" => {
            let (parsed_recipients, generated_identity) = if recipients_arg.is_empty() {
                let id = ibis_formats::age_crypto::generate_age_identity(&mut rng);
                let rec = ibis_formats::age_crypto::parse_age_recipient(&id.public_key)
                    .map_err(ToolError::invalid)?;
                (vec![rec], Some(id))
            } else {
                let parsed = recipients_arg
                    .iter()
                    .map(|r| ibis_formats::age_crypto::parse_age_recipient(r))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(ToolError::invalid)?;
                (parsed, None)
            };
            let sealed = ibis_formats::age_crypto::encrypt_age(
                &plaintext,
                &parsed_recipients,
                armored,
                &mut rng,
            )
            .map_err(ToolError::invalid)?;
            if let Some(err) = rng_err {
                return Err(err);
            }
            write_new_copy(&out_path, &sealed)?;
            let mut out = json!({
                "written": out_path.display().to_string(),
                "format": "age-encryption.org/v1",
                "armored": armored,
                "bytes": sealed.len(),
                "sha256": sha256_hex(&sealed),
                "recipient_count": parsed_recipients.len(),
            });
            if let Some(id) = generated_identity {
                out["generated_identity"] = json!({
                    "public_key": id.public_key,
                    "secret_key": id.secret_key,
                });
            }
            Ok(out)
        }
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        "openpgp_recipients" => {
            let keys = super::openpgp_keys::load_encryption_recipients(service, args)?;
            let recipients: Vec<_> = keys.iter().map(|(id, key)| (id.as_str(), key.as_slice())).collect();
            let (sealed, encryption_fingerprints) = ibis_formats::openpgp_envelope::encrypt_openpgp_recipients(
                &plaintext, file_name, &recipients, armored,
            ).map_err(ToolError::invalid)?;
            write_new_copy(&out_path, &sealed)?;
            Ok(json!({
                "written": out_path.display().to_string(),
                "format": "OpenPGP-SEIPD-v1",
                "armored": armored,
                "bytes": sealed.len(),
                "sha256": sha256_hex(&sealed),
                "registered_recipients": keys.iter().map(|(id, _)| id).collect::<Vec<_>>(),
                "encryption_fingerprints": encryption_fingerprints,
            }))
        }
        "openpgp_v6" => {
            let preset = parse_preset(args.get("preset").and_then(Value::as_str))?;
            let (password, generated_password) =
                match args.get("password").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    Some(pw) => (pw.to_string(), None),
                    None => {
                        let pw = generate_os_password(preset)?;
                        (pw.clone(), Some(pw))
                    }
                };
            let assessment = assess_password(&password);
            let created_unix = u32::try_from(crate::clock::unix_seconds().max(0)).unwrap_or(0);
            let sealed = ibis_formats::openpgp_sym::encrypt_openpgp_v6_password(
                &plaintext,
                &password,
                file_name,
                created_unix,
                armored,
                &mut rng,
            )
            .map_err(ToolError::invalid)?;
            if let Some(err) = rng_err {
                return Err(err);
            }
            write_new_copy(&out_path, &sealed)?;
            let mut out = json!({
                "written": out_path.display().to_string(),
                "format": "OpenPGP-v6-AES-256-GCM",
                "armored": armored,
                "bytes": sealed.len(),
                "sha256": sha256_hex(&sealed),
                "password_assessment": assessment_json(&assessment),
            });
            if let Some(pw) = generated_password {
                out["generated_password"] = json!(pw);
            }
            Ok(out)
        }
        other => Err(ToolError::invalid(format!(
            "unsupported envelope format {other:?}; expected age, openpgp_v6 or openpgp_recipients"
        ))),
    }
}

pub(super) fn get_encrypted_envelope(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["age", "gpg", "pgp", "asc"],
        true,
    )?;
    let bytes = fs::read(&path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;

    if ibis_formats::age_crypto::is_age_encrypted(&bytes) {
        let summary = ibis_formats::age_crypto::inspect_age_header(&bytes)
            .map_err(ToolError::invalid)?;
        return Ok(json!({
            "path": path.display().to_string(),
            "envelope_kind": "age",
            "bytes": bytes.len(),
            "sha256": sha256_hex(&bytes),
            "summary": summary,
        }));
    }
    if ibis_formats::openpgp_sym::is_openpgp_encrypted(&bytes) {
        let summary = ibis_formats::detached_sig::inspect_openpgp_message(&bytes)
            .map_err(ToolError::invalid)?;
        return Ok(json!({
            "path": path.display().to_string(),
            "envelope_kind": "openpgp",
            "bytes": bytes.len(),
            "sha256": sha256_hex(&bytes),
            "summary": summary,
        }));
    }
    Err(ToolError::invalid(
        "file is neither an age-encryption.org/v1 envelope nor an OpenPGP encrypted message",
    ))
}

pub(super) fn export_decrypted_envelope(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["age", "gpg", "pgp", "asc"],
        true,
    )?;
    let out_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_path")?,
        ENVELOPE_SOURCE_EXTENSIONS,
        false,
    )?;
    let bytes = fs::read(&path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;

    let (plaintext, format, embedded_filename) =
        if ibis_formats::age_crypto::is_age_encrypted(&bytes) {
            let secret = args
                .get("age_secret_key")
                .or_else(|| args.get("password"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    ToolError::invalid(
                        "decrypting an age envelope requires age_secret_key (AGE-SECRET-KEY-1... or 64-hex Ed25519 seed)",
                    )
                })?;
            let pt = ibis_formats::age_crypto::decrypt_age(&bytes, secret)
                .map_err(ToolError::invalid)?;
            (pt, "age-encryption.org/v1", None)
        } else if ibis_formats::openpgp_sym::is_openpgp_encrypted(&bytes) {
            let pw = args
                .get("password")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    ToolError::invalid("decrypting an OpenPGP password envelope requires password")
                })?;
            let (pt, fname, format) = ibis_formats::openpgp_sym::decrypt_password_envelope(&bytes, pw)
                .map_err(ToolError::invalid)?;
            (pt, format, fname)
        } else {
            return Err(ToolError::invalid(
                "unsupported encrypted envelope; expected an age or OpenPGP password envelope",
            ));
        };

    write_new_copy(&out_path, &plaintext)?;
    Ok(json!({
        "written": out_path.display().to_string(),
        "format": format,
        "bytes": plaintext.len(),
        "sha256": sha256_hex(&plaintext),
        "embedded_filename": embedded_filename,
    }))
}

