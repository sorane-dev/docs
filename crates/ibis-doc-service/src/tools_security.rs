// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Security tools for document encryption, password strength assessment,
//! high-entropy password generation, sensitivity label inspection, forensic
//! watermarking, distribution packaging, and soraneSend key-handoff envelopes.

use std::fs;
use std::io::Write as _;
use std::path::Path;

use ibis_formats::password_policy::{
    PasswordAssessment, PasswordPreset, assess_password, generate_password,
};
use ibis_pdf::{PdfContainer, Permissions};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::catalog::{Access, Tool, boolean, object, string};
use crate::paths;
use crate::service::Args;
use crate::{Service, ToolError};

/// Fill `buf` with cryptographically secure random bytes from the operating system.
pub(crate) fn fill_os_random(buf: &mut [u8]) -> Result<(), ToolError> {
    #[cfg(unix)]
    {
        use std::io::Read as _;
        let mut f = fs::File::open("/dev/urandom")
            .map_err(|e| ToolError::new("internal", format!("failed to open /dev/urandom: {e}")))?;
        f.read_exact(buf)
            .map_err(|e| ToolError::new("internal", format!("failed to read OS randomness: {e}")))?;
        Ok(())
    }
    #[cfg(windows)]
    {
        #[link(name = "bcrypt")]
        unsafe extern "system" {
            fn BCryptGenRandom(
                h_algorithm: *mut core::ffi::c_void,
                pb_buffer: *mut u8,
                cb_buffer: u32,
                dw_flags: u32,
            ) -> i32;
        }
        const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
        let len = u32::try_from(buf.len())
            .map_err(|_| ToolError::new("internal", "random buffer too large"))?;
        let status = unsafe {
            BCryptGenRandom(
                core::ptr::null_mut(),
                buf.as_mut_ptr(),
                len,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status < 0 {
            return Err(ToolError::new(
                "internal",
                format!("BCryptGenRandom failed with NTSTATUS 0x{:08x}", status as u32),
            ));
        }
        Ok(())
    }
    #[cfg(target_family = "wasm")]
    {
        let global = js_sys::global();
        let crypto = js_sys::Reflect::get(&global, &js_sys::JsString::from("crypto"))
            .map_err(|_| ToolError::new("internal", "Web Crypto API is unavailable"))?;
        let array = js_sys::Uint8Array::new_with_length(buf.len() as u32);
        let get_random = js_sys::Reflect::get(&crypto, &js_sys::JsString::from("getRandomValues"))
            .map_err(|_| ToolError::new("internal", "crypto.getRandomValues is unavailable"))?;
        let func = js_sys::Function::from(get_random);
        func.call1(&crypto, &array)
            .map_err(|_| ToolError::new("internal", "crypto.getRandomValues failed"))?;
        array.copy_to(buf);
        Ok(())
    }
    #[cfg(not(any(unix, windows, target_family = "wasm")))]
    {
        let _ = buf;
        Err(ToolError::new("internal", "OS randomness is unavailable on this target"))
    }
}

pub(crate) fn parse_preset(name: Option<&str>) -> Result<PasswordPreset, ToolError> {
    match name.unwrap_or("standard128") {
        "compact96" => Ok(PasswordPreset::Compact96),
        "standard128" => Ok(PasswordPreset::Standard128),
        "high256" => Ok(PasswordPreset::High256),
        other => Err(ToolError::invalid(format!(
            "unsupported password preset {other:?}; expected compact96, standard128, or high256"
        ))),
    }
}

pub(crate) fn assessment_json(assessment: &PasswordAssessment) -> Value {
    let warnings: Vec<String> = assessment
        .warnings
        .iter()
        .map(|w| w.code().to_string())
        .collect();
    json!({
        "entropy_bits": assessment.entropy_bits,
        "length_chars": assessment.length_chars,
        "strength": assessment.strength.as_str(),
        "meets_recommended": assessment.meets_recommended,
        "warnings": warnings,
    })
}

pub(crate) fn write_new_copy(output: &Path, bytes: &[u8]) -> Result<(), ToolError> {
    let io_error = |error| ToolError::new("internal", format!("{}: {error}", output.display()));
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| ToolError::invalid("Invalid output path"))?;
        let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(io_error)?;
        staged.write_all(bytes).map_err(io_error)?;
        staged
            .persist_noclobber(output)
            .map_err(|error| ToolError::invalid(format!("{}: {}", output.display(), error.error)))?;
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let mut file = fs::File::create_new(output).map_err(io_error)?;
        if let Err(error) = file.write_all(bytes) {
            drop(file);
            let _ = fs::remove_file(output);
            return Err(io_error(error));
        }
    }
    Ok(())
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) fn generate_os_password(preset: PasswordPreset) -> Result<String, ToolError> {
    let mut rng_err: Option<ToolError> = None;
    let pw = generate_password(preset, &mut |buf| {
        if rng_err.is_none()
            && let Err(e) = fill_os_random(buf)
        {
            rng_err = Some(e);
        }
    });
    if let Some(err) = rng_err {
        return Err(err);
    }
    Ok(pw)
}

fn get_password_strength(_service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let generate = args
        .get("generate")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if generate {
        let preset = parse_preset(args.get("preset").and_then(Value::as_str))?;
        let password = generate_os_password(preset)?;
        let assessment = assess_password(&password);
        return Ok(json!({
            "generated_password": password,
            "guaranteed_entropy_bits": (preset.guaranteed_entropy_bits() * 10.0).round() / 10.0,
            "assessment": assessment_json(&assessment),
        }));
    }
    let password = args.str_arg("password")?;
    let assessment = assess_password(password);
    Ok(json!({
        "assessment": assessment_json(&assessment),
    }))
}

fn set_pdf_password(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(&service.allow_dirs, args.str_arg("path")?, &["pdf"], true)?;
    let out_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_path")?,
        &["pdf"],
        false,
    )?;

    let generate = args
        .get("generate_password")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let preset = parse_preset(args.get("preset").and_then(Value::as_str))?;
    let (user_password, generated_password) = match (args.get("password").and_then(Value::as_str), generate) {
        (Some(""), false) => {
            return Err(ToolError::invalid("password must not be empty"));
        }
        (Some(pw), false) => (pw.to_string(), None),
        (None, true) | (None, false) => {
            let pw = generate_os_password(preset)?;
            (pw.clone(), Some(pw))
        }
        (Some(_), true) => {
            return Err(ToolError::invalid(
                "specify either password or generate_password=true, not both",
            ));
        }
    };

    let owner_password = args
        .get("owner_password")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let permissions = Permissions {
        print: args.get("allow_print").and_then(Value::as_bool).unwrap_or(true),
        modify: args.get("allow_modify").and_then(Value::as_bool).unwrap_or(false),
        copy: args.get("allow_copy").and_then(Value::as_bool).unwrap_or(false),
        annotate: args.get("allow_annotate").and_then(Value::as_bool).unwrap_or(false),
    };
    let encrypt_metadata = args
        .get("encrypt_metadata")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let assessment = assess_password(&user_password);
    let require_strong = args
        .get("require_strong")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if require_strong && !assessment.meets_recommended {
        return Err(ToolError::invalid(format!(
            "password does not meet recommended strength ({:.1} bits)",
            assessment.entropy_bits
        )));
    }

    let bytes = fs::read(&path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let mut rng_err: Option<ToolError> = None;
    let encrypted = PdfContainer::encrypt_bytes_aes256(
        bytes,
        &user_password,
        owner_password,
        permissions,
        encrypt_metadata,
        &mut |buf| {
            if rng_err.is_none()
                && let Err(e) = fill_os_random(buf)
            {
                rng_err = Some(e);
            }
        },
    )
    .map_err(|e| ToolError::invalid(e.to_string()))?;
    if let Some(err) = rng_err {
        return Err(err);
    }

    write_new_copy(&out_path, &encrypted)?;
    let mut out = json!({
        "written": out_path.display().to_string(),
        "bytes": encrypted.len(),
        "sha256": sha256_hex(&encrypted),
        "encryption": "AES-256-R6",
        "encrypt_metadata": encrypt_metadata,
        "permissions": {
            "print": permissions.print,
            "modify": permissions.modify,
            "copy": permissions.copy,
            "annotate": permissions.annotate,
        },
        "password_assessment": assessment_json(&assessment),
    });
    if let Some(pw) = generated_password {
        out["generated_password"] = json!(pw);
    }
    Ok(out)
}

fn get_sensitivity_label(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["docx", "xlsx", "pptx", "pdf", "md", "markdown"],
        true,
    )?;
    let bytes = fs::read(&path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let file_name = path.file_name().and_then(|n| n.to_str());
    let is_pdf_encrypted = bytes.starts_with(b"%PDF-")
        && PdfContainer::from_bytes(bytes.clone())
            .err()
            .is_some_and(|e| e.kind() == ibis_pdf::ErrorKind::NeedsPassword);
    let is_ooxml_encrypted = ibis_formats::is_encrypted(&bytes);
    let is_encrypted = is_pdf_encrypted || is_ooxml_encrypted;

    let label = if is_encrypted {
        None
    } else {
        ibis_formats::sensitivity::inspect_bytes_sensitivity(&bytes, file_name)
    };
    let dlp_verdict = ibis_formats::sensitivity::evaluate_ai_dlp(is_encrypted, label.as_ref(), false);
    Ok(json!({
        "path": path.display().to_string(),
        "is_encrypted": is_encrypted,
        "sensitivity_label": label,
        "ai_dlp_blocked_by_default": dlp_verdict.is_blocked(),
        "ai_dlp_verdict": dlp_verdict,
    }))
}

fn apply_pdf_watermark(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(&service.allow_dirs, args.str_arg("path")?, &["pdf"], true)?;
    let out_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_path")?,
        &["pdf"],
        false,
    )?;
    let text = args.str_arg("text")?.trim().to_string();
    if text.is_empty() {
        return Err(ToolError::invalid("watermark text must not be empty"));
    }
    let subtitle = args
        .get("subtitle")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let forensic_id = args
        .get("forensic_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let recipient_label = args
        .get("recipient_label")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let opacity = args
        .get("opacity")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(0.18);
    let angle_deg = args
        .get("angle_deg")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(45.0);
    let font_size_pt = args
        .get("font_size_pt")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(28.0);
    let strip_existing_metadata = args
        .get("strip_metadata")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let bytes = fs::read(&path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let (stamped, report) = ibis_pdf::page_ops::apply_watermark(
        &bytes,
        &ibis_pdf::page_ops::WatermarkOptions {
            text,
            subtitle,
            opacity,
            angle_deg,
            font_size_pt,
            forensic_id,
            recipient_label,
            strip_existing_metadata,
        },
    )
    .map_err(|e| ToolError::invalid(e.to_string()))?;

    write_new_copy(&out_path, &stamped)?;
    Ok(json!({
        "written": out_path.display().to_string(),
        "bytes": stamped.len(),
        "sha256": sha256_hex(&stamped),
        "stamped_pages": report.stamped_pages,
        "rendered_text": report.rendered_text,
        "forensic_id": report.forensic_id,
    }))
}

fn export_distribution_package(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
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
        recipients.push(RecipientSpec {
            id,
            display_name,
            recipient_did,
            alias,
            public_keys,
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

fn export_key_handoff(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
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

fn get_key_handoff_verification(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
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

fn get_document_provenance(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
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

const SIGNABLE_EXTENSIONS: &[&str] = &[
    "md", "markdown", "txt", "csv", "tsv", "json", "xml", "pdf", "docx", "xlsx", "pptx", "asc",
    "sig",
];

fn get_detached_signature(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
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

fn parse_seed_hex(hex_str: &str) -> Result<[u8; 32], ToolError> {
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

fn apply_detached_signature(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    #[cfg(target_family = "wasm")]
    {
        let _ = (service, args);
        return Err(ToolError::invalid(
            "Ed25519 detached signing is unavailable in the wasm target",
        ));
    }
    #[cfg(not(target_family = "wasm"))]
    {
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
}

const ENVELOPE_SOURCE_EXTENSIONS: &[&str] = &[
    "md", "markdown", "txt", "csv", "tsv", "json", "xml", "pdf", "docx", "xlsx", "pptx",
];

fn export_encrypted_envelope(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    #[cfg(target_family = "wasm")]
    {
        let _ = (service, args);
        return Err(ToolError::invalid(
            "encrypted envelope export is unavailable on wasm",
        ));
    }
    #[cfg(not(target_family = "wasm"))]
    {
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
            if !recipients_arg.is_empty()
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
                "unsupported envelope format {other:?}; expected age or openpgp_v6"
            ))),
        }
    }
}

fn get_encrypted_envelope(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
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

fn export_decrypted_envelope(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    #[cfg(target_family = "wasm")]
    {
        let _ = (service, args);
        return Err(ToolError::invalid(
            "encrypted envelope decryption is unavailable on wasm",
        ));
    }
    #[cfg(not(target_family = "wasm"))]
    {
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
                        ToolError::invalid("decrypting an OpenPGP v6 envelope requires password")
                    })?;
                let (pt, fname) = ibis_formats::openpgp_sym::decrypt_openpgp_v6_password(&bytes, pw)
                    .map_err(ToolError::invalid)?;
                (pt, "OpenPGP-v6-AES-256-GCM", fname)
            } else {
                return Err(ToolError::invalid(
                    "unsupported encrypted envelope; expected age-encryption.org/v1 or OpenPGP v6 AES-256-GCM",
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
}

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "app_get_password_strength",
            description: "Assess a candidate document password's entropy and weaknesses, or generate a high-entropy CSPRNG password (compact96, standard128, high256) compatible with Office Agile AES-256 and PDF AES-256 R=6.",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("password", string("Candidate password to assess (omit when generate=true).")),
                        ("generate", boolean("Generate a new CSPRNG high-entropy password instead of assessing input.")),
                        ("preset", string("Password preset when generate=true: compact96, standard128 (default), or high256.")),
                    ],
                    &[],
                )
            },
            run: get_password_strength,
        },
        Tool {
            name: "app_get_sensitivity_label",
            description: "Inspect a document (.docx, .xlsx, .pptx, .pdf, .md) for Microsoft Purview (MSIP_Label_*), custom sensitivity labels, encryption status, and default AI DLP guard verdict.",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[("path", string("Readable .docx, .xlsx, .pptx, .pdf, or .md file path."))],
                    &["path"],
                )
            },
            run: get_sensitivity_label,
        },
        Tool {
            name: "app_set_pdf_password",
            description: "Write a new ISO 32000-2 Revision 6 (AES-256 / AESV3) password-protected copy of a PDF. Auto-generates a >=128-bit password if password is omitted or generate_password=true. The destination must not exist.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Source PDF path.")),
                        ("output_path", string("New encrypted PDF destination path.")),
                        ("password", string("User open password. Omit to auto-generate a high-entropy CSPRNG password.")),
                        ("generate_password", boolean("Explicitly request auto-generated CSPRNG password.")),
                        ("preset", string("Preset when auto-generating: compact96, standard128 (default), or high256.")),
                        ("owner_password", string("Optional owner password (random 32-byte key generated if omitted).")),
                        ("allow_print", boolean("Allow printing under user password (default true).")),
                        ("allow_modify", boolean("Allow modifying under user password (default false).")),
                        ("allow_copy", boolean("Allow copying text/images under user password (default false).")),
                        ("allow_annotate", boolean("Allow annotations/forms under user password (default false).")),
                        ("encrypt_metadata", boolean("Encrypt XMP metadata stream (default true).")),
                        ("require_strong", boolean("Reject passwords below recommended 80-bit strength (default false).")),
                    ],
                    &["path", "output_path"],
                )
            },
            run: set_pdf_password,
        },
        Tool {
            name: "app_apply_pdf_watermark",
            description: "Stamp a semi-transparent diagonal forensic watermark onto every page of a PDF, preserving existing page content and optionally recording a forensic distribution ID. The destination must not exist.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Source PDF path.")),
                        ("output_path", string("New watermarked PDF destination path.")),
                        ("text", string("Primary watermark text (e.g. 'CONFIDENTIAL - Acme Corp').")),
                        ("subtitle", string("Optional second line (e.g. date and distribution ID).")),
                        ("forensic_id", string("Optional forensic distribution ID stored in stream and /Info.")),
                        ("recipient_label", string("Optional UTF-8 recipient label stored in /Info.")),
                        ("opacity", json!({"type": "number", "description": "Opacity in 0.05..0.85 (default 0.18)."})),
                        ("angle_deg", json!({"type": "number", "description": "Rotation angle in degrees (default 45)."})),
                        ("font_size_pt", json!({"type": "number", "description": "Primary font size in points (default 28)."})),
                        ("strip_metadata", boolean("Strip pre-existing /Info metadata before writing forensic fields (default false).")),
                    ],
                    &["path", "output_path", "text"],
                )
            },
            run: apply_pdf_watermark,
        },
        Tool {
            name: "app_export_distribution_package",
            description: "Prepare controlled per-recipient distribution copies (.pdf, .docx, .xlsx, .pptx): inspect risks, sanitize, stamp per-recipient forensic watermarks, encrypt each copy with a unique >=128-bit password, write a password-free audit manifest, and return separated out-of-band secrets.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Source unencrypted .pdf, .docx, .xlsx, or .pptx path.")),
                        ("output_dir", string("Directory inside an allowed folder to receive recipient copies and manifest.")),
                        (
                            "recipients",
                            json!({
                                "type": "array",
                                "description": "Non-empty list of recipients ({ id, display_name?, recipient_did?, alias? }).",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "id": { "type": "string" },
                                        "display_name": { "type": "string" },
                                        "recipient_did": { "type": "string" },
                                        "alias": { "type": "string" }
                                    },
                                    "required": ["id"]
                                }
                            }),
                        ),
                        ("sanitize", boolean("Sanitize metadata/comments/hidden data before distribution (default true).")),
                        ("strip_image_provenance", boolean("Losslessly strip C2PA/EXIF/XMP provenance from embedded JPEG/PNG images during OOXML sanitization (default false, preserving Content Credentials).")),
                        ("watermark", boolean("Stamp per-recipient forensic watermark on PDF/DOCX (default true).")),
                        ("watermark_prefix", string("Watermark prefix (default 'CONFIDENTIAL').")),
                        ("encrypt", boolean("Encrypt each copy with a unique CSPRNG password (default true).")),
                        ("preset", string("Password preset: compact96, standard128 (default), or high256.")),
                        ("allow_print", boolean("Allow printing for encrypted PDF copies (default true).")),
                        ("allow_copy", boolean("Allow copying for encrypted PDF copies (default false).")),
                        ("timestamp_label", string("Optional timestamp string stamped in watermarks (default current Unix seconds).")),
                        ("write_manifest", boolean("Write password-free distribution-manifest.json into output_dir (default true).")),
                    ],
                    &["path", "output_dir", "recipients"],
                )
            },
            run: export_distribution_package,
        },
        Tool {
            name: "app_export_key_handoff",
            description: "Build a Docs <-> soraneSend key-handoff envelope (sorane.docs.key_handoff.v1) binding a distributed document's SHA-256, recipient DID, and short authentication code (SAS) to its decryption password (out_of_band_password) or direct E2EE delivery metadata (direct_e2ee_document), optionally writing a soraneSend submission JSON.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Path to the distributed .pdf, .docx, .xlsx, or .pptx file.")),
                        ("recipient_name", string("Human-readable recipient name.")),
                        ("recipient_did", string("Optional soraneSend recipient DID (did:jwk:... or did:key:...). Required to emit soranesend_submission.")),
                        ("recipient_alias", string("Optional recipient email or alias hint.")),
                        ("recipient_corporate_number", string("Optional recipient Japanese corporate number.")),
                        ("sender_did", string("Optional sender DID (did:jwk:... or did:key:...).")),
                        ("delivery_mode", string("out_of_band_password (default) or direct_e2ee_document.")),
                        ("password", string("Document open password (required for out_of_band_password).")),
                        ("distribution_id", string("Optional forensic distribution ID (e.g. DIST-AABBCC).")),
                        ("encryption", string("Optional encryption label override (auto-detected if omitted).")),
                        ("thread_id", string("Optional soraneSend thread identifier.")),
                        ("expires_in_seconds", json!({"type": "integer", "description": "Envelope lifetime in seconds (default 604800 = 7 days; 0 disables expiry)."})),
                        ("require_receipt_vc", boolean("Request 3-layer soraneSend delivery receipt VCs (default true).")),
                        ("verify_decryption", boolean("Verify the password decrypts path before returning (default true for out_of_band_password).")),
                        ("output_path", string("Optional new .json file path to write the submission/envelope.")),
                        ("note", string("Optional human-readable delivery note.")),
                    ],
                    &["path", "recipient_name"],
                )
            },
            run: export_key_handoff,
        },
        Tool {
            name: "app_get_key_handoff_verification",
            description: "Verify a received sorane.docs.key_handoff.v1 envelope (or soraneSend submission JSON) against a local .pdf, .docx, .xlsx, or .pptx file: checks schema, expiry, SHA-256, byte size, recipient DID, short authentication code (SAS), password strength, and optional dry-run decryption.",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Path to the local received .pdf, .docx, .xlsx, or .pptx file.")),
                        ("envelope", json!({"type": "object", "description": "KeyHandoffEnvelope or sorane.send.docs_submission.v1 JSON object (alternative to envelope_path)."})),
                        ("envelope_path", string("Path to a .json file containing KeyHandoffEnvelope or soraneSend submission wrapper.")),
                        ("expected_recipient_did", string("Optional receiver DID to verify against envelope.recipient.did.")),
                        ("verify_decryption", boolean("Dry-run decrypt the local file using the envelope password (default true).")),
                    ],
                    &["path"],
                )
            },
            run: get_key_handoff_verification,
        },
        Tool {
            name: "app_get_document_provenance",
            description: "Inspect embedded images inside an OOXML (.docx, .xlsx, .pptx) or PDF document, or a standalone image (.jpg, .png, .tif, .webp), for offline C2PA Content Credentials, signer/issuer info, actions, ingredients, and AI-generation hints.",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[("path", string("Readable .docx, .xlsx, .pptx, .pdf, or image file path."))],
                    &["path"],
                )
            },
            run: get_document_provenance,
        },
        Tool {
            name: "app_get_detached_signature",
            description: "Inspect and cryptographically verify an OpenPGP detached signature (.asc/.sig), OpenPGP cleartext-signed Markdown/text, or OpenSSH SSHSIG (.sig) against a document and optional public key or allowed_signers file. Auto-discovers adjacent <path>.asc or <path>.sig sidecars when signature_path is omitted.",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Document path (.md, .txt, .csv, .json, .pdf, .docx, .xlsx, .pptx, etc.).")),
                        ("signature_path", string("Optional detached signature path (.asc/.sig). Auto-discovers adjacent sidecar or inline PGP cleartext if omitted.")),
                        ("public_key_path", string("Optional OpenPGP public key (.asc/.pgp) or OpenSSH .pub/allowed_signers file path.")),
                        ("public_key", string("Optional inline OpenPGP armored public key or OpenSSH .pub/allowed_signers text.")),
                        ("namespace", string("Optional expected SSHSIG namespace (e.g. 'file').")),
                    ],
                    &["path"],
                )
            },
            run: get_detached_signature,
        },
        Tool {
            name: "app_apply_detached_signature",
            description: "Create an OpenSSH SSHSIG (default), OpenPGP v4 Ed25519 detached signature (.asc), or OpenPGP cleartext-signed document for any supported file (including Markdown, CSV, JSON, PDF, OOXML). The destination must not exist.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Source document path to sign.")),
                        ("output_path", string("New destination path for the signature (.sig/.asc) or cleartext-signed document (.md/.txt).")),
                        ("format", string("sshsig (default), openpgp_detached, or openpgp_cleartext.")),
                        ("signer_label", string("Optional signer UID or SSH key comment (e.g. 'Alice <alice@sorane.dev>').")),
                        ("namespace", string("Optional SSHSIG namespace (default 'file').")),
                        ("seed_hex", string("Optional 64-hex-char Ed25519 seed (fresh OS CSPRNG key generated if omitted).")),
                        ("public_key_output_path", string("Optional new .pub/.asc file path to save the corresponding public key.")),
                    ],
                    &["path", "output_path"],
                )
            },
            run: apply_detached_signature,
        },
        Tool {
            name: "app_export_encrypted_envelope",
            description: "Encrypt any supported file (.md, .txt, .csv, .json, .xml, .pdf, .docx, .xlsx, .pptx) into a standard age-encryption.org/v1 envelope (using age1... or ssh-ed25519 public keys, or auto-generated age identity) or an RFC 9580 OpenPGP v6 AES-256-GCM password envelope. The destination must not exist.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Source document path to encrypt.")),
                        ("output_path", string("New encrypted destination path (.age, .gpg, .pgp, or .asc).")),
                        ("format", string("age (public-key, default for .age or when recipients is set) or openpgp_v6 (AES-256-GCM password).")),
                        (
                            "recipients",
                            json!({
                                "type": "array",
                                "description": "Optional list of age1... or ssh-ed25519 AAAA... recipient public keys (in age mode, auto-generates an identity pair if omitted).",
                                "items": { "type": "string" }
                            }),
                        ),
                        ("password", string("Optional password for openpgp_v6 mode (auto-generates a >=128-bit CSPRNG password if omitted).")),
                        ("preset", string("Password preset when auto-generating for openpgp_v6: compact96, standard128 (default), or high256.")),
                        ("armored", boolean("Write ASCII-armored PEM output (defaults to true for .asc, false otherwise).")),
                    ],
                    &["path", "output_path"],
                )
            },
            run: export_encrypted_envelope,
        },
        Tool {
            name: "app_get_encrypted_envelope",
            description: "Inspect an age-encryption.org/v1 (.age) or OpenPGP (.gpg, .pgp, .asc) encrypted envelope header without decrypting it (shows recipient types, cipher suite, armor status, and size).",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[("path", string("Readable .age, .gpg, .pgp, or .asc encrypted envelope path."))],
                    &["path"],
                )
            },
            run: get_encrypted_envelope,
        },
        Tool {
            name: "app_export_decrypted_envelope",
            description: "Decrypt an age-encryption.org/v1 (.age) or RFC 9580 OpenPGP v6 AES-256-GCM (.gpg/.asc) envelope to a new destination path. The destination must not exist.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Encrypted .age, .gpg, .pgp, or .asc path.")),
                        ("output_path", string("New plaintext destination path (.md, .txt, .csv, .json, .pdf, .docx, .xlsx, .pptx, .xml).")),
                        ("age_secret_key", string("AGE-SECRET-KEY-1... secret key or 64-hex-char Ed25519 seed for age envelopes.")),
                        ("password", string("Password for OpenPGP v6 envelopes (also accepted as fallback for age_secret_key).")),
                    ],
                    &["path", "output_path"],
                )
            },
            run: export_decrypted_envelope,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;

    fn minimal_pdf() -> Vec<u8> {
        let content = b"BT /F1 12 Tf 72 720 Td (Confidential Memo) Tj ET";
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.7\n");
        let mut offsets = Vec::new();
        let objs: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_vec(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
            format!("<< /Length {} >>\nstream\n{}\nendstream", content.len(), std::str::from_utf8(content).unwrap()).into_bytes(),
        ];
        for (idx, body) in objs.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", idx + 1).as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for off in offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1)
                .as_bytes(),
        );
        pdf
    }

    #[test]
    fn password_strength_tool_assesses_and_generates() {
        let dir = tempfile::tempdir().unwrap();
        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

        let weak = svc
            .call("app_get_password_strength", &json!({ "password": "password1234" }))
            .unwrap();
        assert_eq!(weak["assessment"]["strength"], "weak");
        assert_eq!(weak["assessment"]["meets_recommended"], false);

        let generated = svc
            .call("app_get_password_strength", &json!({ "generate": true }))
            .unwrap();
        let pw = generated["generated_password"].as_str().unwrap();
        assert_eq!(pw.len(), 29);
        assert_eq!(generated["assessment"]["strength"], "very_strong");
        assert_eq!(generated["assessment"]["meets_recommended"], true);
    }

    #[test]
    fn set_pdf_password_auto_generates_and_encrypts_with_r6() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("memo.pdf");
        let dst = dir.path().join("memo-protected.pdf");
        fs::write(&src, minimal_pdf()).unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let res = svc
            .call(
                "app_set_pdf_password",
                &json!({
                    "path": src.to_string_lossy(),
                    "output_path": dst.to_string_lossy(),
                    "allow_print": false,
                    "allow_copy": false,
                }),
            )
            .unwrap();
        assert_eq!(res["encryption"], "AES-256-R6");
        let pw = res["generated_password"].as_str().unwrap();
        assert!(res["password_assessment"]["meets_recommended"].as_bool().unwrap());

        let enc_bytes = fs::read(&dst).unwrap();
        assert!(PdfContainer::from_bytes(enc_bytes.clone()).is_err());
        let opened = PdfContainer::from_bytes_with_password(enc_bytes, pw).unwrap();
        assert!(opened.is_encrypted());
        assert_eq!(opened.permissions(), Permissions::RESTRICTED);

        // Weak password rejected when require_strong=true.
        let dst2 = dir.path().join("memo-weak.pdf");
        let err = svc
            .call(
                "app_set_pdf_password",
                &json!({
                    "path": src.to_string_lossy(),
                    "output_path": dst2.to_string_lossy(),
                    "password": "password1234",
                    "require_strong": true,
                }),
            )
            .unwrap_err();
        assert!(err.message.contains("strength"));
    }

    #[test]
    fn sensitivity_label_tool_detects_labels_and_encrypted_dlp_guard() {
        let dir = tempfile::tempdir().unwrap();
        let md_path = dir.path().join("board.md");
        fs::write(&md_path, "---\ntitle: Board\nsensitivity: 社外秘\n---\n\nSecret content\n").unwrap();
        let pdf_path = dir.path().join("plain.pdf");
        let enc_pdf_path = dir.path().join("protected.pdf");
        fs::write(&pdf_path, minimal_pdf()).unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let md_res = svc
            .call("app_get_sensitivity_label", &json!({ "path": md_path.to_string_lossy() }))
            .unwrap();
        assert_eq!(md_res["sensitivity_label"]["level"], "confidential");
        assert_eq!(md_res["sensitivity_label"]["display_name"], "社外秘");
        assert_eq!(md_res["ai_dlp_blocked_by_default"], true);

        let plain_res = svc
            .call("app_get_sensitivity_label", &json!({ "path": pdf_path.to_string_lossy() }))
            .unwrap();
        assert_eq!(plain_res["is_encrypted"], false);
        assert_eq!(plain_res["ai_dlp_blocked_by_default"], false);

        svc.call(
            "app_set_pdf_password",
            &json!({ "path": pdf_path.to_string_lossy(), "output_path": enc_pdf_path.to_string_lossy() }),
        )
        .unwrap();
        let enc_res = svc
            .call("app_get_sensitivity_label", &json!({ "path": enc_pdf_path.to_string_lossy() }))
            .unwrap();
        assert_eq!(enc_res["is_encrypted"], true);
        assert_eq!(enc_res["ai_dlp_blocked_by_default"], true);
    }

    #[test]
    fn pdf_watermark_and_distribution_package_tools_work_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("rfp.pdf");
        let wm_out = dir.path().join("rfp-wm.pdf");
        let dist_dir = dir.path().join("dist-out");
        fs::write(&src, minimal_pdf()).unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let wm_res = svc
            .call(
                "app_apply_pdf_watermark",
                &json!({
                    "path": src.to_string_lossy(),
                    "output_path": wm_out.to_string_lossy(),
                    "text": "CONFIDENTIAL - Audit",
                    "forensic_id": "DIST-AABBCC",
                }),
            )
            .unwrap();
        assert_eq!(wm_res["stamped_pages"], 1);
        assert_eq!(wm_res["forensic_id"], "DIST-AABBCC");
        assert!(wm_out.exists());

        let dist_res = svc
            .call(
                "app_export_distribution_package",
                &json!({
                    "path": src.to_string_lossy(),
                    "output_dir": dist_dir.to_string_lossy(),
                    "recipients": [
                        { "id": "vendor_a", "display_name": "Vendor A", "recipient_did": "did:key:z6MkVendorA" },
                        { "id": "vendor_b", "display_name": "Vendor B", "recipient_did": "did:key:z6MkVendorB" }
                    ],
                    "timestamp_label": "2026-12-06",
                }),
            )
            .unwrap();
        assert_eq!(dist_res["written_files"].as_array().unwrap().len(), 2);
        let secrets = dist_res["out_of_band_secrets"].as_array().unwrap();
        assert_eq!(secrets.len(), 2);
        let manifest_path = dist_res["manifest_path"].as_str().unwrap();
        let manifest_text = fs::read_to_string(manifest_path).unwrap();
        for s in secrets {
            let pw = s["password"].as_str().unwrap();
            assert!(!manifest_text.contains(pw), "manifest must never contain passwords");
        }
        // Verify first file opens with its own out-of-band password.
        let file0 = dist_res["written_files"][0]["path"].as_str().unwrap();
        let pw0 = secrets[0]["password"].as_str().unwrap();
        let bytes0 = fs::read(file0).unwrap();
        assert!(PdfContainer::from_bytes(bytes0.clone()).is_err());
        assert!(PdfContainer::from_bytes_with_password(bytes0, pw0).is_ok());
    }

    #[test]
    fn key_handoff_export_and_verification_tools_work_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("board.pdf");
        let dist_dir = dir.path().join("dist");
        let handoff_json = dir.path().join("handoff-vendor-a.json");
        fs::write(&src, minimal_pdf()).unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let dist = svc
            .call(
                "app_export_distribution_package",
                &json!({
                    "path": src.to_string_lossy(),
                    "output_dir": dist_dir.to_string_lossy(),
                    "recipients": [
                        { "id": "vendor_a", "display_name": "Vendor A", "recipient_did": "did:key:z6MkVendorA" }
                    ],
                    "timestamp_label": "2026-12-06",
                }),
            )
            .unwrap();
        let file_path = dist["written_files"][0]["path"].as_str().unwrap();
        let dist_id = dist["written_files"][0]["distribution_id"].as_str().unwrap();
        let pw = dist["out_of_band_secrets"][0]["password"].as_str().unwrap();

        let exported = svc
            .call(
                "app_export_key_handoff",
                &json!({
                    "path": file_path,
                    "recipient_name": "Vendor A",
                    "recipient_did": "did:key:z6MkVendorA",
                    "sender_did": "did:key:z6MkSender",
                    "password": pw,
                    "distribution_id": dist_id,
                    "output_path": handoff_json.to_string_lossy(),
                }),
            )
            .unwrap();
        assert_eq!(exported["decryption_verified"], true);
        assert_eq!(
            exported["soranesend_submission"]["content_type"],
            ibis_formats::key_handoff::SORANESEND_KEY_HANDOFF_CONTENT_TYPE
        );
        assert!(handoff_json.exists());

        // Wrong password must be caught during preflight decryption verification.
        let wrong_pw = svc
            .call(
                "app_export_key_handoff",
                &json!({
                    "path": file_path,
                    "recipient_name": "Vendor A",
                    "recipient_did": "did:key:z6MkVendorA",
                    "password": "WrongPassword-12345-67890",
                }),
            )
            .unwrap_err();
        assert!(wrong_pw.message.contains("preflight"));

        // Receiver-side verification reading the written soraneSend submission wrapper JSON.
        let verified = svc
            .call(
                "app_get_key_handoff_verification",
                &json!({
                    "path": file_path,
                    "envelope_path": handoff_json.to_string_lossy(),
                    "expected_recipient_did": "did:key:z6MkVendorA",
                }),
            )
            .unwrap();
        assert_eq!(verified["verification"]["valid"], true);
        assert_eq!(verified["verification"]["decryption_verified"], true);
        assert_eq!(verified["verification"]["recipient_did_matches"], true);
        assert_eq!(verified["verification"]["sas_matches"], true);

        // Wrong receiver DID fails verification cleanly (without panicking).
        let mismatch = svc
            .call(
                "app_get_key_handoff_verification",
                &json!({
                    "path": file_path,
                    "envelope_path": handoff_json.to_string_lossy(),
                    "expected_recipient_did": "did:key:z6MkIntruder",
                }),
            )
            .unwrap();
        assert_eq!(mismatch["verification"]["valid"], false);
        assert_eq!(mismatch["verification"]["recipient_did_matches"], false);
    }

    #[test]
    fn detached_signature_tools_sign_and_verify_markdown_sidecars() {
        let dir = tempfile::tempdir().unwrap();
        let md = dir.path().join("policy.md");
        let md_asc = dir.path().join("policy.md.asc");
        let pgp_pub = dir.path().join("alice.asc");
        let md2 = dir.path().join("release.md");
        let md2_sig = dir.path().join("release.md.sig");
        let ssh_pub = dir.path().join("bob.pub");
        let md_clear = dir.path().join("signed-memo.md");

        fs::write(&md, "# Security Policy\n\n- Keep keys offline.\n").unwrap();
        fs::write(&md2, "# Release 1.0\n\nVerified build.\n").unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

        // 1. OpenPGP detached sidecar (`policy.md.asc`) + auto-discovery!
        let pgp_signed = svc
            .call(
                "app_apply_detached_signature",
                &json!({
                    "path": md.to_string_lossy(),
                    "output_path": md_asc.to_string_lossy(),
                    "format": "openpgp_detached",
                    "signer_label": "Alice <alice@sorane.dev>",
                    "public_key_output_path": pgp_pub.to_string_lossy(),
                }),
            )
            .unwrap();
        assert!(md_asc.exists());
        assert!(pgp_pub.exists());

        let pgp_verified = svc
            .call(
                "app_get_detached_signature",
                &json!({
                    "path": md.to_string_lossy(),
                    "public_key_path": pgp_pub.to_string_lossy(),
                }),
            )
            .unwrap();
        assert_eq!(pgp_verified["verification"]["verified"], true);
        assert_eq!(pgp_verified["verification"]["format"], "open_pgp_detached");
        assert_eq!(
            pgp_verified["verification"]["key_fingerprint"],
            pgp_signed["fingerprint"]
        );

        // 2. OpenSSH SSHSIG sidecar (`release.md.sig`) + auto-discovery!
        let ssh_signed = svc
            .call(
                "app_apply_detached_signature",
                &json!({
                    "path": md2.to_string_lossy(),
                    "output_path": md2_sig.to_string_lossy(),
                    "format": "sshsig",
                    "signer_label": "bob@sorane.dev",
                    "namespace": "file",
                    "public_key_output_path": ssh_pub.to_string_lossy(),
                }),
            )
            .unwrap();
        let ssh_verified = svc
            .call(
                "app_get_detached_signature",
                &json!({
                    "path": md2.to_string_lossy(),
                    "public_key_path": ssh_pub.to_string_lossy(),
                    "namespace": "file",
                }),
            )
            .unwrap();
        assert_eq!(ssh_verified["verification"]["verified"], true);
        assert_eq!(ssh_verified["verification"]["format"], "ssh_sig");
        assert_eq!(
            ssh_verified["verification"]["key_fingerprint"],
            ssh_signed["fingerprint"]
        );

        // 3. OpenPGP cleartext-signed Markdown!
        let clear = svc
            .call(
                "app_apply_detached_signature",
                &json!({
                    "path": md.to_string_lossy(),
                    "output_path": md_clear.to_string_lossy(),
                    "format": "openpgp_cleartext",
                    "signer_label": "Alice <alice@sorane.dev>",
                }),
            )
            .unwrap();
        let clear_verified = svc
            .call(
                "app_get_detached_signature",
                &json!({
                    "path": md_clear.to_string_lossy(),
                    "public_key": clear["public_key"].as_str().unwrap(),
                }),
            )
            .unwrap();
        assert_eq!(clear_verified["verification"]["verified"], true);
        assert_eq!(clear_verified["verification"]["format"], "open_pgp_cleartext");
    }

    #[test]
    fn encrypted_envelope_tools_roundtrip_age_and_openpgp_v6() {
        let dir = tempfile::tempdir().unwrap();
        let md = dir.path().join("plan.md");
        let md_age = dir.path().join("plan.md.age");
        let md_age_dec = dir.path().join("plan-from-age.md");
        let md_gpg = dir.path().join("plan.md.gpg");
        let md_gpg_dec = dir.path().join("plan-from-gpg.md");
        let content = "---\nsensitivity: Confidential\n---\n\n# Secret Plan\n";
        fs::write(&md, content).unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

        // 1. age public-key envelope (auto-generated X25519 identity)
        let enc_age = svc
            .call(
                "app_export_encrypted_envelope",
                &json!({
                    "path": md.to_string_lossy(),
                    "output_path": md_age.to_string_lossy(),
                    "format": "age",
                    "armored": true,
                }),
            )
            .unwrap();
        let secret_key = enc_age["generated_identity"]["secret_key"].as_str().unwrap();
        assert!(secret_key.starts_with("AGE-SECRET-KEY-1"));

        let insp_age = svc
            .call(
                "app_get_encrypted_envelope",
                &json!({ "path": md_age.to_string_lossy() }),
            )
            .unwrap();
        assert_eq!(insp_age["envelope_kind"], "age");
        assert_eq!(insp_age["summary"]["armored"], true);
        assert_eq!(insp_age["summary"]["recipient_count"], 1);

        svc.call(
            "app_export_decrypted_envelope",
            &json!({
                "path": md_age.to_string_lossy(),
                "output_path": md_age_dec.to_string_lossy(),
                "age_secret_key": secret_key,
            }),
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&md_age_dec).unwrap(), content);

        // 2. OpenPGP v6 AES-256-GCM password envelope (auto-generated >=128-bit password)
        let enc_gpg = svc
            .call(
                "app_export_encrypted_envelope",
                &json!({
                    "path": md.to_string_lossy(),
                    "output_path": md_gpg.to_string_lossy(),
                    "format": "openpgp_v6",
                }),
            )
            .unwrap();
        let pw = enc_gpg["generated_password"].as_str().unwrap();
        assert_eq!(enc_gpg["password_assessment"]["meets_recommended"], true);

        let insp_gpg = svc
            .call(
                "app_get_encrypted_envelope",
                &json!({ "path": md_gpg.to_string_lossy() }),
            )
            .unwrap();
        assert_eq!(insp_gpg["envelope_kind"], "openpgp");
        assert_eq!(insp_gpg["summary"]["seipd_version"], 2);
        assert_eq!(insp_gpg["summary"]["seipd_cipher"], "AES-256");

        svc.call(
            "app_export_decrypted_envelope",
            &json!({
                "path": md_gpg.to_string_lossy(),
                "output_path": md_gpg_dec.to_string_lossy(),
                "password": pw,
            }),
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&md_gpg_dec).unwrap(), content);
    }
}
