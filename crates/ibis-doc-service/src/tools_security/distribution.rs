// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Security tools for document encryption, password strength assessment,
use super::*;

pub(super) fn export_distribution_package(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    use ibis_formats::distribution::{
        DistributionOptions, RecipientSpec, prepare_distribution_packages,
    };

    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["pdf", "docx", "xlsx", "pptx", "md", "markdown", "txt", "csv", "json"],
        true,
    )?;
    let out_dir = paths::resolve_output_dir(&service.allow_dirs, args.str_arg("output_dir")?)?;
    fs::create_dir_all(&out_dir)
        .map_err(|e| ToolError::new("internal", format!("{}: {e}", out_dir.display())))?;

    let recipients_val = args
        .get("recipients")
        .and_then(Value::as_array)
        .ok_or_else(|| ToolError::invalid("recipients must be a non-empty array of objects"))?;
    let mut recipients = Vec::with_capacity(recipients_val.len());
    for entry in recipients_val {
        let id = entry
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ToolError::invalid("each recipient requires a non-empty id"))?
            .to_string();
        let display_name = entry
            .get("display_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&id)
            .to_string();
        let recipient_did = entry
            .get("recipient_did")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let alias = entry
            .get("alias")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let public_keys: Vec<String> = entry
            .get("public_keys")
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
        let distribution_scope = entry
            .get("distribution_scope")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        recipients.push(RecipientSpec {
            id,
            display_name,
            recipient_did,
            alias,
            public_keys,
            distribution_scope,
        });
    }

    let preset = parse_preset(args.get("preset").and_then(Value::as_str))?;
    let timestamp_label = args
        .get("timestamp_label")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("unix:{}", crate::clock::unix_seconds()));
    let mut ooxml_sanitize = ibis_formats::sanitize::SanitizeOptions::default();
    ooxml_sanitize.strip_image_provenance = args
        .get("strip_image_provenance")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let opt_str = |key: &str| -> Option<String> {
        args.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let classification_tags: Vec<String> = args
        .get("classification_tags")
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
    let opts = DistributionOptions {
        sanitize: args.get("sanitize").and_then(Value::as_bool).unwrap_or(true),
        ooxml_sanitize,
        watermark: args.get("watermark").and_then(Value::as_bool).unwrap_or(true),
        watermark_prefix: args
            .get("watermark_prefix")
            .and_then(Value::as_str)
            .unwrap_or("CONFIDENTIAL")
            .to_string(),
        encrypt: args.get("encrypt").and_then(Value::as_bool).unwrap_or(true),
        password_preset: preset,
        pdf_permissions: Permissions {
            print: args.get("allow_print").and_then(Value::as_bool).unwrap_or(true),
            modify: false,
            copy: args.get("allow_copy").and_then(Value::as_bool).unwrap_or(false),
            annotate: false,
        },
        timestamp_label,
        classification_profile: opt_str("classification_profile"),
        classification_tags,
        sensitivity: opt_str("sensitivity"),
        distribution_purpose: opt_str("distribution_purpose"),
        handling_notice: opt_str("handling_notice"),
        embed_classification_label: args
            .get("embed_classification_label")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    };

    let bytes = fs::read(&path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("document.pdf");

    let mut rng_err: Option<ToolError> = None;
    let batch = prepare_distribution_packages(&bytes, file_name, &recipients, &opts, &mut |buf| {
        if rng_err.is_none()
            && let Err(e) = fill_os_random(buf)
        {
            rng_err = Some(e);
        }
    })
    .map_err(ToolError::invalid)?;
    if let Some(err) = rng_err {
        return Err(err);
    }

    let mut written_files = Vec::with_capacity(batch.artifacts.len());
    let mut out_of_band_secrets = Vec::with_capacity(batch.artifacts.len());
    for artifact in &batch.artifacts {
        let dest = out_dir.join(&artifact.manifest_entry.filename);
        write_new_copy(&dest, &artifact.bytes)?;
        written_files.push(json!({
            "recipient_id": artifact.manifest_entry.recipient_id,
            "distribution_id": artifact.manifest_entry.distribution_id,
            "path": dest.display().to_string(),
            "sha256": artifact.manifest_entry.sha256,
            "bytes": artifact.manifest_entry.bytes,
        }));
        if let Some(ref pw) = artifact.password {
            out_of_band_secrets.push(json!({
                "recipient_id": artifact.manifest_entry.recipient_id,
                "display_name": artifact.manifest_entry.display_name,
                "recipient_did": artifact.manifest_entry.recipient_did,
                "distribution_id": artifact.manifest_entry.distribution_id,
                "filename": artifact.manifest_entry.filename,
                "document_sha256": artifact.manifest_entry.sha256,
                "encryption": artifact.manifest_entry.encryption,
                "password": pw,
            }));
        }
    }

    let write_manifest = args
        .get("write_manifest")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let manifest_path = if write_manifest {
        let p = out_dir.join("distribution-manifest.json");
        let manifest_bytes = serde_json::to_vec_pretty(&batch.manifest)
            .map_err(|e| ToolError::new("internal", e.to_string()))?;
        write_new_copy(&p, &manifest_bytes)?;
        Some(p.display().to_string())
    } else {
        None
    };

    Ok(json!({
        "output_dir": out_dir.display().to_string(),
        "manifest_path": manifest_path,
        "written_files": written_files,
        "manifest": batch.manifest,
        "out_of_band_secrets": out_of_band_secrets,
    }))
}

pub(super) fn export_key_handoff(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    use ibis_formats::key_handoff::{
        DEFAULT_EXPIRY_SECONDS, DeliveryMode, KeyHandoffRecipient, KeyHandoffRequest,
        build_key_handoff_envelope, to_soranesend_submission, verify_key_handoff_against_file,
    };

    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["pdf", "docx", "xlsx", "pptx"],
        true,
    )?;
    let bytes = fs::read(&path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("document.bin");

    let delivery_mode = match args
        .get("delivery_mode")
        .and_then(Value::as_str)
        .unwrap_or("out_of_band_password")
    {
        "out_of_band_password" => DeliveryMode::OutOfBandPassword,
        "direct_e2ee_document" => DeliveryMode::DirectE2eeDocument,
        other => {
            return Err(ToolError::invalid(format!(
                "unsupported delivery_mode {other:?}; expected out_of_band_password or direct_e2ee_document"
            )));
        }
    };

    let recipient_name = args.str_arg("recipient_name")?.trim().to_string();
    let recipient_did = args
        .get("recipient_did")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let recipient = KeyHandoffRecipient {
        display_name: recipient_name,
        did: recipient_did.clone(),
        alias: args
            .get("recipient_alias")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        corporate_number: args
            .get("recipient_corporate_number")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    };

    let password = args
        .get("password")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let expires_in_seconds = match args.get("expires_in_seconds").and_then(Value::as_u64) {
        Some(0) => None,
        Some(secs) => Some(secs),
        None => Some(DEFAULT_EXPIRY_SECONDS),
    };
    let require_receipt_vc = args
        .get("require_receipt_vc")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let verify_decryption = args
        .get("verify_decryption")
        .and_then(Value::as_bool)
        .unwrap_or(delivery_mode == DeliveryMode::OutOfBandPassword);

    let now_unix = u64::try_from(crate::clock::unix_seconds()).unwrap_or(0);
    let mut rng_err: Option<ToolError> = None;
    let envelope = build_key_handoff_envelope(
        &KeyHandoffRequest {
            filename: file_name,
            format: None,
            document_bytes: &bytes,
            distribution_id: args.get("distribution_id").and_then(Value::as_str),
            encryption: args.get("encryption").and_then(Value::as_str),
            sensitivity_label: ibis_formats::sensitivity::inspect_bytes_sensitivity(
                &bytes,
                Some(file_name),
            ),
            delivery_mode,
            sender_did: args.get("sender_did").and_then(Value::as_str),
            recipient,
            password,
            expires_in_seconds,
            require_receipt_vc,
            note: args.get("note").and_then(Value::as_str),
        },
        now_unix,
        &mut |buf| {
            if rng_err.is_none()
                && let Err(e) = fill_os_random(buf)
            {
                rng_err = Some(e);
            }
        },
    )
    .map_err(ToolError::invalid)?;
    if let Some(err) = rng_err {
        return Err(err);
    }

    let decryption_verified = if verify_decryption {
        let check = verify_key_handoff_against_file(
            &envelope,
            &bytes,
            recipient_did.as_deref(),
            now_unix,
            true,
        );
        if !check.valid {
            return Err(ToolError::invalid(format!(
                "key-handoff preflight verification failed: {}",
                check.errors.join("; ")
            )));
        }
        check.decryption_verified
    } else {
        None
    };

    let thread_id = args.get("thread_id").and_then(Value::as_str);
    let soranesend_submission = if envelope.recipient.did.is_some() {
        Some(to_soranesend_submission(&envelope, thread_id).map_err(ToolError::invalid)?)
    } else {
        None
    };

    let written = if let Some(out_raw) = args.get("output_path").and_then(Value::as_str) {
        let out_path = paths::resolve(&service.allow_dirs, out_raw, &["json"], false)?;
        let payload_to_write = match &soranesend_submission {
            Some(sub) => serde_json::to_vec_pretty(sub),
            None => serde_json::to_vec_pretty(&envelope),
        }
        .map_err(|e| ToolError::new("internal", e.to_string()))?;
        write_new_copy(&out_path, &payload_to_write)?;
        Some(out_path.display().to_string())
    } else {
        None
    };

    Ok(json!({
        "handoff_id": envelope.handoff_id,
        "short_auth_code": envelope.verification.short_auth_code,
        "decryption_verified": decryption_verified,
        "written": written,
        "envelope": envelope,
        "soranesend_submission": soranesend_submission,
    }))
}

pub(super) fn get_key_handoff_verification(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    use ibis_formats::key_handoff::{KeyHandoffEnvelope, verify_key_handoff_against_file};

    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["pdf", "docx", "xlsx", "pptx"],
        true,
    )?;
    let bytes = fs::read(&path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;

    let raw_value: Value = if let Some(env_val) = args.get("envelope") {
        env_val.clone()
    } else if let Some(env_path_str) = args.get("envelope_path").and_then(Value::as_str) {
        let env_path = paths::resolve(&service.allow_dirs, env_path_str, &["json"], true)?;
        let text = fs::read_to_string(&env_path)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", env_path.display())))?;
        serde_json::from_str(&text)
            .map_err(|e| ToolError::invalid(format!("invalid envelope JSON: {e}")))?
    } else {
        return Err(ToolError::invalid(
            "provide either envelope (JSON object) or envelope_path (.json file)",
        ));
    };

    // Accept either a raw KeyHandoffEnvelope or a soraneSend submission wrapper (`{ "payload": ... }`).
    let envelope_value = if raw_value.get("schema").and_then(Value::as_str)
        == Some("sorane.send.docs_submission.v1")
    {
        raw_value
            .get("payload")
            .cloned()
            .ok_or_else(|| ToolError::invalid("soraneSend submission wrapper is missing payload"))?
    } else {
        raw_value
    };
    let envelope: KeyHandoffEnvelope = serde_json::from_value(envelope_value)
        .map_err(|e| ToolError::invalid(format!("invalid KeyHandoffEnvelope: {e}")))?;

    let expected_did = args
        .get("expected_recipient_did")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let verify_decryption = args
        .get("verify_decryption")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let now_unix = u64::try_from(crate::clock::unix_seconds()).unwrap_or(0);

    let verification = verify_key_handoff_against_file(
        &envelope,
        &bytes,
        expected_did,
        now_unix,
        verify_decryption,
    );
    Ok(json!({
        "path": path.display().to_string(),
        "handoff_id": envelope.handoff_id,
        "delivery_mode": envelope.delivery_mode,
        "verification": verification,
    }))
}

