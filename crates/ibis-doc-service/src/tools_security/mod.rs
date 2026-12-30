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

fn get_classification_profiles(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    use ibis_formats::classification_taxonomy::{
        ClassificationTaxonomy, PROJECT_TAXONOMY_CANDIDATES, builtin_profile, builtin_profiles,
    };

    let opt_str = |key: &str| -> Option<String> {
        args.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };

    let profile_filter = opt_str("profile");
    let resolved_dir: Option<std::path::PathBuf> = if let Some(dir_arg) = opt_str("dir") {
        Some(paths::resolve_output_dir(&service.allow_dirs, &dir_arg)?)
    } else if let Some(path_arg) = opt_str("path") {
        let p = paths::resolve(
            &service.allow_dirs,
            &path_arg,
            &["docx", "xlsx", "pptx", "pdf", "md", "markdown", "yaml", "yml"],
            true,
        )?;
        p.parent().map(|parent| parent.to_path_buf())
    } else {
        service.allow_dirs.first().cloned()
    };

    let mut discovered_file: Option<String> = None;
    let mut custom_taxonomy: Option<ClassificationTaxonomy> = None;
    if let Some(ref start) = resolved_dir {
        let mut cursor = Some(start.as_path());
        'search: for _ in 0..6 {
            let Some(dir) = cursor else { break };
            for rel in PROJECT_TAXONOMY_CANDIDATES {
                let candidate = dir.join(rel);
                if candidate.is_file() {
                    let raw = fs::read_to_string(&candidate)
                        .map_err(|e| ToolError::invalid(format!("{}: {e}", candidate.display())))?;
                    let parsed = ClassificationTaxonomy::from_yaml(&raw)
                        .map_err(|e| ToolError::invalid(format!("{}: {e}", candidate.display())))?;
                    discovered_file = Some(candidate.display().to_string());
                    custom_taxonomy = Some(parsed);
                    break 'search;
                }
            }
            cursor = dir.parent();
        }
    }

    let builtins: Vec<ClassificationTaxonomy> = if let Some(ref name) = profile_filter {
        if let Some(p) = builtin_profile(name) {
            vec![p]
        } else {
            Vec::new()
        }
    } else {
        builtin_profiles()
    };

    let effective_taxonomy = ClassificationTaxonomy::resolve_for_dir(
        resolved_dir.as_deref(),
        profile_filter.as_deref(),
    );

    Ok(json!({
        "search_candidates": PROJECT_TAXONOMY_CANDIDATES,
        "searched_dir": resolved_dir.as_ref().map(|p| p.display().to_string()),
        "discovered_taxonomy_file": discovered_file,
        "custom_taxonomy": custom_taxonomy,
        "builtin_profiles": builtins,
        "effective_taxonomy": effective_taxonomy,
    }))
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

    let mut label = if is_encrypted {
        None
    } else {
        ibis_formats::sensitivity::inspect_bytes_sensitivity(&bytes, file_name)
    };
    if let Some(ref mut lbl) = label {
        let taxonomy = ibis_formats::sensitivity::ClassificationTaxonomy::resolve_for_dir(
            path.parent(),
            lbl.profile.as_deref(),
        );
        lbl.resolve_with_taxonomy(&taxonomy);
    }
    let dlp_verdict = ibis_formats::sensitivity::evaluate_ai_dlp(is_encrypted, label.as_ref(), false);
    let classification_banner = label.as_ref().map(|l| l.format_banner_text());
    let effective_policy = label.as_ref().and_then(|l| l.effective_policy.clone());
    let suggested_filename = label
        .as_ref()
        .and_then(|l| file_name.and_then(|n| l.suggested_filename(n)));
    Ok(json!({
        "path": path.display().to_string(),
        "is_encrypted": is_encrypted,
        "sensitivity_label": label,
        "classification_banner": classification_banner,
        "effective_policy": effective_policy,
        "suggested_filename": suggested_filename,
        "ai_dlp_blocked_by_default": dlp_verdict.is_blocked(),
        "ai_dlp_verdict": dlp_verdict,
    }))
}

fn set_sensitivity_label(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["docx", "pptx", "xlsx", "pdf", "md", "markdown"],
        true,
    )?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("docx")
        .to_ascii_lowercase();
    let out_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_path")?,
        &[ext.as_str()],
        false,
    )?;

    let opt_str = |key: &str| -> Option<String> {
        args.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };

    let explicit_level = match opt_str("level") {
        Some(raw) => Some(
            ibis_formats::sensitivity::SensitivityLevel::parse_exact(&raw).ok_or_else(|| {
                ToolError::invalid(format!(
                    "unknown level {raw:?}; expected public, internal, confidential, or restricted"
                ))
            })?,
        ),
        None => None,
    };

    let profile = opt_str("profile");
    let tags: Vec<String> = args
        .get("tags")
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

    let taxonomy = if let Some(tax_arg) = opt_str("taxonomy_path") {
        let tax_path = paths::resolve(&service.allow_dirs, &tax_arg, &["yaml", "yml"], true)?;
        let raw = fs::read_to_string(&tax_path)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", tax_path.display())))?;
        ibis_formats::sensitivity::ClassificationTaxonomy::from_yaml(&raw)
            .map_err(ToolError::invalid)?
    } else {
        ibis_formats::sensitivity::ClassificationTaxonomy::resolve_for_dir(
            path.parent(),
            profile.as_deref(),
        )
    };

    let mut label = if !tags.is_empty() {
        let mut lbl = ibis_formats::sensitivity::SensitivityLabel::from_tags(
            tags,
            profile.as_deref(),
            Some(&taxonomy),
        );
        if let Some(name) = opt_str("sensitivity") {
            lbl.display_name = name;
        }
        if let Some(lvl) = explicit_level {
            lbl.level = lvl;
        }
        lbl
    } else {
        let display_name = match (opt_str("sensitivity"), explicit_level) {
            (Some(name), _) => name,
            (None, Some(lvl)) => lvl.default_display_name().to_string(),
            (None, None) => {
                return Err(ToolError::invalid(
                    "provide at least 'tags' (e.g. ['機密性2', '複製禁止']), 'sensitivity' (e.g. '社外秘'), or 'level'",
                ));
            }
        };
        let mut lbl = ibis_formats::sensitivity::SensitivityLabel::from_name(&display_name);
        if let Some(ref prof) = profile {
            lbl.profile = Some(prof.clone());
        }
        lbl.resolve_with_taxonomy(&taxonomy);
        if let Some(lvl) = explicit_level {
            lbl.level = lvl;
        }
        lbl
    };
    label.distribution_scope = opt_str("distribution_scope");
    label.distribution_purpose = opt_str("distribution_purpose");
    label.handling_notice = opt_str("handling_notice");
    label.owner = opt_str("owner");
    label.contact = opt_str("contact");
    label.valid_until = opt_str("valid_until");

    let placement = match opt_str("placement") {
        Some(raw) => ibis_formats::sensitivity::LabelPlacement::parse(&raw).ok_or_else(|| {
            ToolError::invalid(format!(
                "unknown placement {raw:?}; expected auto, badge, header, footer, header_and_footer, metadata_only, or none"
            ))
        })?,
        None => ibis_formats::sensitivity::LabelPlacement::Auto,
    };
    let show_on_cover = args
        .get("show_on_cover")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let opts = ibis_formats::sensitivity::ApplyLabelOptions {
        label,
        placement,
        show_on_cover,
        header_template: opt_str("header_template"),
        footer_template: opt_str("footer_template"),
    };

    let bytes = fs::read(&path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let file_name = path.file_name().and_then(|n| n.to_str());
    let (out_bytes, report) =
        ibis_formats::sensitivity::apply_classification_label(&bytes, file_name, &opts)
            .map_err(ToolError::invalid)?;
    write_new_copy(&out_path, &out_bytes)?;

    let dlp_verdict =
        ibis_formats::sensitivity::evaluate_ai_dlp(false, Some(&report.label), false);
    Ok(json!({
        "written": out_path.display().to_string(),
        "bytes": out_bytes.len(),
        "classification_banner": report.label.format_banner_text(),
        "suggested_filename": report.suggested_filename,
        "effective_policy": report.effective_policy,
        "ai_dlp_blocked_by_default": dlp_verdict.is_blocked(),
        "report": report,
    }))
}

fn export_public_copy(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["docx", "pptx", "xlsx", "pdf", "md", "markdown"],
        true,
    )?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("docx")
        .to_ascii_lowercase();
    let out_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("output_path")?,
        &[ext.as_str()],
        false,
    )?;

    let opt_str = |key: &str| -> Option<String> {
        args.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };

    let taxonomy = if let Some(tax_arg) = opt_str("taxonomy_path") {
        let tax_path = paths::resolve(&service.allow_dirs, &tax_arg, &["yaml", "yml"], true)?;
        let raw = fs::read_to_string(&tax_path)
            .map_err(|e| ToolError::invalid(format!("{}: {e}", tax_path.display())))?;
        ibis_formats::sensitivity::ClassificationTaxonomy::from_yaml(&raw)
            .map_err(ToolError::invalid)?
    } else {
        ibis_formats::sensitivity::ClassificationTaxonomy::resolve_for_dir(path.parent(), None)
    };

    let mut opts = ibis_formats::sensitivity::RemoveLabelOptions::default();
    opts.sanitize = args
        .get("sanitize")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    opts.ooxml_sanitize.strip_image_provenance = args
        .get("strip_image_provenance")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    opts.allow_confidential = args
        .get("allow_confidential")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    opts.taxonomy = Some(taxonomy);

    let bytes = fs::read(&path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    let file_name = path.file_name().and_then(|n| n.to_str());
    let (out_bytes, report) =
        ibis_formats::sensitivity::remove_classification_label(&bytes, file_name, &opts)
            .map_err(ToolError::invalid)?;
    write_new_copy(&out_path, &out_bytes)?;

    Ok(json!({
        "written": out_path.display().to_string(),
        "bytes": out_bytes.len(),
        "sha256": sha256_hex(&out_bytes),
        "suggested_public_filename": report.suggested_public_filename,
        "report": report,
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


fn get_dlp_policy(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &[])?;
    let guarded: Vec<Value> = service
        .documents
        .iter()
        .filter(|(_, open)| open.sensitivity_guarded)
        .map(|(id, open)| {
            json!({
                "document_id": id,
                "path": paths::shown(&open.path),
                "sensitivity_summary": open.sensitivity_summary,
            })
        })
        .collect();
    let mode = service.mcp_dlp_mode();
    Ok(json!({
        "mcp_dlp_mode": mode.as_str(),
        "blocks_confidential_documents": mode == crate::McpDlpMode::BlockConfidential,
        "masks_pii_on_read": mode == crate::McpDlpMode::MaskPiiOnRead,
        "open_guarded_documents": guarded,
    }))
}

fn preflight_egov_submission(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &["path", "paths"])?;
    let mut raw_paths: Vec<String> = Vec::new();
    if let Some(single) = args.opt_str("path")? {
        raw_paths.push(single.to_string());
    }
    if let Some(arr) = args.get("paths") {
        let items = arr.as_array().ok_or_else(|| {
            ToolError::new("invalid_params", "'paths' must be an array of file paths")
        })?;
        for item in items {
            let p = item.as_str().ok_or_else(|| {
                ToolError::new("invalid_params", "each entry in 'paths' must be a string")
            })?;
            raw_paths.push(p.to_string());
        }
    }
    if raw_paths.is_empty() {
        return Err(ToolError::new(
            "invalid_params",
            "provide 'path' or 'paths' with at least one file to check",
        ));
    }
    if raw_paths.len() > 256 {
        return Err(ToolError::new(
            "invalid_params",
            "too many files for e-Gov preflight (max 256)",
        ));
    }

    const MAX_PREFLIGHT_READ_BYTES: u64 = 128 * 1024 * 1024;
    let mut loaded: Vec<(String, Vec<u8>)> = Vec::with_capacity(raw_paths.len());
    for raw in &raw_paths {
        let resolved = paths::resolve(&service.allow_dirs, raw, &[], true)?;
        let meta = fs::metadata(&resolved).map_err(|e| {
            ToolError::new("io", format!("failed to stat {}: {e}", paths::shown(&resolved)))
        })?;
        if meta.len() > MAX_PREFLIGHT_READ_BYTES {
            return Err(ToolError::new(
                "limit_exceeded",
                format!(
                    "{} exceeds 128 MiB preflight read limit",
                    paths::shown(&resolved)
                ),
            ));
        }
        let bytes = fs::read(&resolved).map_err(|e| {
            ToolError::new("io", format!("failed to read {}: {e}", paths::shown(&resolved)))
        })?;
        let filename = resolved
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(raw)
            .to_string();
        loaded.push((filename, bytes));
    }

    let inputs: Vec<ibis_formats::egov_preflight::EgovPreflightInput<'_>> = loaded
        .iter()
        .map(|(name, bytes)| ibis_formats::egov_preflight::EgovPreflightInput {
            filename: name.as_str(),
            bytes: bytes.as_slice(),
        })
        .collect();
    let report = ibis_formats::egov_preflight::preflight_egov_package(&inputs);
    serde_json::to_value(&report)
        .map_err(|e| ToolError::new("internal", format!("failed to serialize report: {e}")))
}

fn submission_preflight(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["docx", "xlsx", "pptx"],
        true,
    )?;
    let bytes = fs::read(&path)
        .map_err(|e| ToolError::invalid(format!("{}: {e}", path.display())))?;
    if ibis_formats::is_encrypted(&bytes) {
        return Err(ToolError::invalid("Encrypted document cannot be inspected without decryption"));
    }
    let byte_size = bytes.len();
    let max_bytes = args
        .get("max_bytes")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .unwrap_or(10 * 1024 * 1024);
    let has_signature_or_vc = args
        .get("has_signature_or_vc")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let opened = ibis_formats::open(std::sync::Arc::<[u8]>::from(bytes))
        .map_err(|e| ToolError::invalid(e.to_string()))?;
    let report = ibis_formats::pii_preflight::inspect_presentation_pii(&opened.presentation);
    let checklist = ibis_formats::pii_preflight::build_submission_preflight_checklist(
        &opened.presentation,
        &file_name,
        byte_size,
        max_bytes,
        has_signature_or_vc,
    );
    let all_passed = checklist.iter().all(|item| item.passed);
    let checklist_json: Vec<Value> = checklist
        .into_iter()
        .map(|item| {
            json!({
                "category": item.category,
                "passed": item.passed,
                "detail": item.detail,
            })
        })
        .collect();
    Ok(json!({
        "path": path.to_string_lossy(),
        "file_name": file_name,
        "byte_size": byte_size,
        "max_bytes": max_bytes,
        "all_passed": all_passed,
        "pii_report": {
            "hidden_slides": report.hidden_slides,
            "notes_count": report.notes_count,
            "comments_count": report.comments_count,
            "hidden_sheets": report.hidden_sheets,
            "sensitive_pattern_hits": report.sensitive_pattern_hits,
            "cloud_identifier_hits": report.cloud_identifier_hits,
            "finding_count": report.findings.len(),
        },
        "checklist": checklist_json,
    }))
}

mod distribution;
mod egov_filing;
mod envelope;
#[cfg(not(target_arch = "wasm32"))]
pub mod openpgp_keys;

use distribution::*;
use egov_filing::*;
use envelope::*;

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "app_get_dlp_policy",
            description: "Return the active server-side MCP DLP enforcement policy (block_confidential, mask_pii_on_read, or allow_all) and any currently open sensitivity-guarded documents.",
            access: Access::Read,
            returns_content: false,
            schema: &|| object(&[], &[]),
            run: get_dlp_policy,
        },
        Tool {
            name: "app_submission_preflight",
            description: "Run a unified administrative and cloud pre-submission checklist on a .docx, .xlsx, or .pptx document: inspects hidden slides/sheets/notes/comments, PII patterns, cloud identifiers (AWS ARN, OCI OCID, AKIA, Azure Subscription), e-Gov filename/size limits, embedded fonts, and signature/VC state.",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Readable .docx, .xlsx, or .pptx file path.")),
                        (
                            "max_bytes",
                            json!({
                                "type": "integer",
                                "description": "Maximum allowed submission byte size (default 10485760 = 10 MiB)."
                            }),
                        ),
                        (
                            "has_signature_or_vc",
                            boolean("Whether a signature or verifiable credential (VC) is attached (default false)."),
                        ),
                    ],
                    &["path"],
                )
            },
            run: submission_preflight,
        },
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
            name: "app_get_classification_profiles",
            description: "List built-in tag-driven classification profiles (nco-gov, corporate, tlp) and discover any workspace/project custom taxonomy (.sorane/classification-tags.yaml) with tag definitions, colors, filename prefixes, and security policies.",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("dir", string("Optional directory inside an allowed folder to search upward for .sorane/classification-tags.yaml.")),
                        ("path", string("Optional document path inside an allowed folder (its parent directory is searched).")),
                        ("profile", string("Optional built-in profile filter: nco-gov, corporate, tlp, or default.")),
                    ],
                    &[],
                )
            },
            run: get_classification_profiles,
        },
        Tool {
            name: "app_get_sensitivity_label",
            description: "Inspect a document (.docx, .xlsx, .pptx, .pdf, .md) for Microsoft Purview (MSIP_Label_*), tag-driven classification profiles/tags, distribution scope/purpose, handling notice, owner/contact, effective tag policies, suggested filename prefix, encryption status, and default AI DLP guard verdict.",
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
            name: "app_set_sensitivity_label",
            description: "Idempotently embed tag-driven classification profiles/tags, sensitivity label, distribution scope/purpose, handling notice, and owner/contact as structured metadata and visual template labels (header/footer/badge) into a new copy of a .docx, .pptx, .xlsx, .pdf, or .md file. Returns resolved policy flags and suggested filename prefix. The destination must not exist.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Source unencrypted .docx, .pptx, .xlsx, .pdf, or .md path.")),
                        ("output_path", string("New destination path (same extension). The file must not exist.")),
                        ("profile", string("Optional classification profile name (e.g. 'nco-gov', 'corporate', 'tlp', or custom profile from .sorane/classification-tags.yaml).")),
                        (
                            "tags",
                            json!({
                                "type": "array",
                                "description": "Optional structured classification & handling restriction tags (e.g. ['機密性2', '完全性2', '複製禁止', '暗号化必須'] or ['TLP:AMBER', '外部AI入力禁止']). Can be provided without 'sensitivity' or 'level'.",
                                "items": { "type": "string" }
                            }),
                        ),
                        ("taxonomy_path", string("Optional path to a custom classification taxonomy YAML file inside an allowed folder.")),
                        ("sensitivity", string("Human-readable classification name (e.g. '社外秘', '極秘', '機密性2', 'TLP:AMBER'). Optional if tags or level is supplied.")),
                        ("level", string("Optional explicit classification level override: public, internal, confidential, or restricted.")),
                        ("distribution_scope", string("Optional allowed distribution scope / audience (e.g. '経営会議メンバー限定', '情報システム課限り').")),
                        ("distribution_purpose", string("Optional distribution / usage purpose (e.g. '第3四半期予算審議用', '見積審査用').")),
                        ("handling_notice", string("Optional handling instruction (e.g. '無断転載・再配布・外部AI入力禁止').")),
                        ("owner", string("Optional managing department, affiliation, or document owner.")),
                        ("contact", string("Optional contact information (e.g. '内線 1234', 'sec@example.go.jp').")),
                        ("valid_until", string("Optional validity / retention date (e.g. '2027-03-31').")),
                        ("placement", string("Visual label placement: auto (default), badge, header, footer, header_and_footer, metadata_only, or none.")),
                        ("show_on_cover", boolean("Display the classification badge on PPTX cover/first slide (default true).")),
                        ("header_template", string("Optional custom header template supporting {sensitivity}, {tags}, {restriction_tags}, {profile}, {filename_prefix}, {distribution_scope}, {distribution_purpose}, {handling_notice}, {owner}, {contact}, {classification_banner}.")),
                        ("footer_template", string("Optional custom footer template supporting {sensitivity}, {tags}, {restriction_tags}, {profile}, {filename_prefix}, {distribution_scope}, {distribution_purpose}, {handling_notice}, {owner}, {contact}, {classification_banner}.")),
                    ],
                    &["path", "output_path"],
                )
            },
            run: set_sensitivity_label,
        },
        Tool {
            name: "app_export_public_copy",
            description: "Prepare a public-release copy of a .docx, .pptx, .xlsx, .pdf, or .md file (strip_on_publish): removes Sorane-managed classification metadata and visual badges/headers/footers, sanitizes personal/hidden metadata by default, and suggests a filename with classification prefixes (e.g. 【機１】) stripped. Refuses Confidential/Restricted or DLP-blocked documents unless allow_confidential=true. The destination must not exist.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Source unencrypted .docx, .pptx, .xlsx, .pdf, or .md path.")),
                        ("output_path", string("New destination path (same extension). The file must not exist.")),
                        ("taxonomy_path", string("Optional path to a custom classification taxonomy YAML file inside an allowed folder.")),
                        ("sanitize", boolean("Run personal/hidden metadata sanitization alongside label removal (default true).")),
                        ("strip_image_provenance", boolean("Losslessly strip C2PA/EXIF/XMP provenance from embedded JPEG/PNG images during OOXML sanitization (default false).")),
                        ("allow_confidential", boolean("Allow stripping Confidential/Restricted or DLP-blocked documents (default false; safety guard prevents accidental publication).")),
                    ],
                    &["path", "output_path"],
                )
            },
            run: export_public_copy,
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
            description: "Prepare controlled per-recipient distribution copies (.pdf, .docx, .xlsx, .pptx, .md, .txt, .csv, .json): inspect risks, sanitize, optionally embed per-recipient tag-driven classification/scope/purpose labels, enforce tag encryption policy, stamp forensic watermarks, encrypt each copy (age public key or unique >=128-bit password), optionally auto-sign with detached Ed25519 signatures (SSHSIG .sig or OpenPGP .asc), write a password-free audit manifest, and return separated out-of-band secrets.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Source unencrypted .pdf, .docx, .xlsx, .pptx, .md, .txt, .csv, or .json path.")),
                        ("output_dir", string("Directory inside an allowed folder to receive recipient copies and manifest.")),
                        (
                            "recipients",
                            json!({
                                "type": "array",
                                "description": "Non-empty list of recipients ({ id, display_name?, recipient_did?, alias?, public_keys?, distribution_scope? }).",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "id": { "type": "string" },
                                        "display_name": { "type": "string" },
                                        "recipient_did": { "type": "string" },
                                        "alias": { "type": "string" },
                                        "public_keys": { "type": "array", "items": { "type": "string" } },
                                        "distribution_scope": { "type": "string" }
                                    },
                                    "required": ["id"]
                                }
                            }),
                        ),
                        ("sanitize", boolean("Sanitize metadata/comments/hidden data before distribution (default true).")),
                        ("strip_image_provenance", boolean("Losslessly strip C2PA/EXIF/XMP provenance from embedded JPEG/PNG images during OOXML sanitization (default false, preserving Content Credentials).")),
                        ("watermark", boolean("Stamp per-recipient forensic watermark on PDF/DOCX (default true).")),
                        ("watermark_prefix", string("Watermark prefix (default 'CONFIDENTIAL').")),
                        ("classification_profile", string("Optional classification profile name (e.g. 'nco-gov', 'corporate', 'tlp').")),
                        (
                            "classification_tags",
                            json!({
                                "type": "array",
                                "description": "Optional structured classification & restriction tags stamped into every copy (e.g. ['機密性2', '完全性2', '複製禁止']).",
                                "items": { "type": "string" }
                            }),
                        ),
                        ("taxonomy_path", string("Optional path to a custom classification taxonomy YAML file inside an allowed folder.")),
                        ("sensitivity", string("Optional sensitivity classification name stamped into every copy (e.g. '社外秘').")),
                        ("distribution_purpose", string("Optional distribution purpose recorded in manifest and embedded in copies (e.g. '見積審査用').")),
                        ("handling_notice", string("Optional handling instruction embedded in copies (e.g. '再配布・外部AI入力禁止').")),
                        ("embed_classification_label", boolean("Embed per-recipient classification metadata + visual labels in each copy (auto-enabled when classification_tags, sensitivity, distribution_purpose, handling_notice, or distribution_scope is set).")),
                        ("encrypt", boolean("Encrypt each copy with a unique CSPRNG password or recipient age public keys (default true).")),
                        ("enforce_policy", boolean("Abort with an error if the resolved classification policy has require_encryption=true and encrypt=false (default false; otherwise records a manifest policy_warning).")),
                        ("sign", boolean("Generate a detached Ed25519 signature sidecar (.sig or .asc) for every distributed copy (default false).")),
                        ("sign_when_recommended", boolean("Automatically sign every distributed copy when the resolved classification policy has recommend_signature=true, e.g. NCO 完全性2 (default false).")),
                        ("signature_format", string("Detached signature format when signing: sshsig (default, writes .sig) or openpgp_detached (writes .asc).")),
                        ("signing_seed_hex", string("Optional 64-hex-char 32-byte Ed25519 signing seed. If omitted when signing, a fresh OS-random key is generated.")),
                        ("signer_label", string("Optional signer identity comment embedded in the exported verification public key.")),
                        ("signing_namespace", string("Optional SSHSIG signing namespace (default 'file').")),
                        ("write_public_key", boolean("Write distribution-signing-key.pub/.asc into output_dir when copies are signed (default true).")),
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
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        Tool {
            name: "app_add_openpgp_public_key",
            description: "Register one OpenPGP public key in the configured store after matching its full primary fingerprint. Registration records the key without authenticating its User IDs.",
            access: Access::File,
            returns_content: false,
            schema: &|| object(&[
                ("path", string("Public key file within an allowed directory.")),
                ("fingerprint", string("Expected full primary fingerprint obtained independently.")),
            ], &["path", "fingerprint"]),
            run: openpgp_keys::add_openpgp_public_key,
        },
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        Tool {
            name: "app_update_openpgp_public_key",
            description: "Merge another export of a registered OpenPGP public key, retaining previous signatures including revocations.",
            access: Access::File,
            returns_content: false,
            schema: &|| object(&[
                ("path", string("Updated public key file within an allowed directory.")),
                ("fingerprint", string("Full fingerprint of the registered primary key.")),
            ], &["path", "fingerprint"]),
            run: openpgp_keys::update_openpgp_public_key,
        },
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        Tool {
            name: "app_export_openpgp_public_key",
            description: "Export a registered OpenPGP public key as ASCII armor.",
            access: Access::Read,
            returns_content: false,
            schema: &|| object(&[
                ("fingerprint", string("Full fingerprint of the registered primary key.")),
            ], &["fingerprint"]),
            run: openpgp_keys::export_openpgp_public_key,
        },
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        Tool {
            name: "app_list_openpgp_public_keys",
            description: "List registered public keys and their unverified User IDs and subkey metadata.",
            access: Access::Read,
            returns_content: false,
            schema: &|| object(&[], &[]),
            run: openpgp_keys::list_openpgp_public_keys,
        },
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        Tool {
            name: "app_remove_openpgp_public_key",
            description: "Remove a registered OpenPGP public key from the configured store by full fingerprint.",
            access: Access::File,
            returns_content: false,
            schema: &|| object(&[
                ("fingerprint", string("Full fingerprint of the registered primary key to remove.")),
            ], &["fingerprint"]),
            run: openpgp_keys::remove_openpgp_public_key,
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
                        ("registered_fingerprint", string("Full registered OpenPGP primary fingerprint. Mutually exclusive with public_key and public_key_path.")),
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
            description: "Encrypt any supported file (.md, .txt, .csv, .json, .xml, .pdf, .docx, .xlsx, .pptx) into a standard age-encryption.org/v1 envelope (using age1... or ssh-ed25519 public keys, or auto-generated age identity) or into an OpenPGP password or registered-recipient envelope. The destination must not exist.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Source document path to encrypt.")),
                        ("output_path", string("New encrypted destination path (.age, .gpg, .pgp, or .asc).")),
                        ("format", string("age, openpgp_v6 (AES-256-GCM password), or openpgp_recipients (desktop MCP/CLI; inferred when registered_recipients is set).")),
                        (
                            "recipients",
                            json!({
                                "type": "array",
                                "description": "Optional list of age1... or ssh-ed25519 AAAA... recipient public keys (in age mode, auto-generates an identity pair if omitted).",
                                "items": { "type": "string" }
                            }),
                        ),
                        (
                            "registered_recipients",
                            json!({
                                "type": "array",
                                "description": "Full fingerprints from the configured OpenPGP public-key store. Selects OpenPGP recipient encryption.",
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
            description: "Decrypt an age-encryption.org/v1 (.age) or an integrity-protected OpenPGP password envelope (.gpg/.pgp/.asc) to a new destination path. The destination must not exist.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Encrypted .age, .gpg, .pgp, or .asc path.")),
                        ("output_path", string("New plaintext destination path (.md, .txt, .csv, .json, .pdf, .docx, .xlsx, .pptx, .xml).")),
                        ("age_secret_key", string("AGE-SECRET-KEY-1... secret key or 64-hex-char Ed25519 seed for age envelopes.")),
                        ("password", string("Password for OpenPGP envelopes (also accepted as fallback for age_secret_key).")),
                    ],
                    &["path", "output_path"],
                )
            },
            run: export_decrypted_envelope,
        },
        Tool {
            name: "app_preflight_egov_submission",
            description: "Run local pre-submission preflight checks for Japanese e-Gov electronic filing attachments and packages (file size <= 100 MiB, filename rules, password/encryption detection on PDF/ZIP/Office, magic-byte consistency, digital signature presence/XMLDSig verification, and My Number 12-digit hint).",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Single readable file path to check.")),
                        (
                            "paths",
                            json!({
                                "type": "array",
                                "description": "List of readable file paths in the submission package.",
                                "items": { "type": "string" }
                            }),
                        ),
                    ],
                    &[],
                )
            },
            run: preflight_egov_submission,
        },
        Tool {
            name: "app_list_egov_procedures",
            description: "Search built-in e-Gov electronic filing procedure profiles (88 procedures across 6 labor/social insurance categories) by keyword and/or category.",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("keyword", string("Optional keyword to filter by procedure name, ID, or category.")),
                        ("category", string("Optional category filter (雇用保険, 社会保険, 労働基準, 労働保険適用徴収, 労災保険, 電子送達・共通).")),
                    ],
                    &[],
                )
            },
            run: list_egov_procedures_tool,
        },
        Tool {
            name: "app_extract_egov_skeleton_schema",
            description: "Extract a dynamic form schema (editable XPaths, inferred field types, VC claims, repeatable groups, and optional XSD constraints/options) from an e-Gov skeleton XML.",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Readable skeleton .xml file path.")),
                        ("xml", string("Inline UTF-8 skeleton XML string (alternative to 'path').")),
                        ("xsd_path", string("Optional readable W3C .xsd schema file path to overlay enumerations and constraints.")),
                        ("proc_id", string("Optional e-Gov procedure ID (手続ID) to apply built-in procedure profile constraints.")),
                    ],
                    &[],
                )
            },
            run: extract_egov_skeleton_schema,
        },
        Tool {
            name: "app_fill_egov_skeleton_xml",
            description: "Fill an e-Gov skeleton XML using XPath-keyed 'values' and/or canonical 'vc_claims' while preserving structure, expanding repeatable rows, and returning validation issues.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Readable skeleton .xml file path.")),
                        ("xml", string("Inline UTF-8 skeleton XML string (alternative to 'path').")),
                        ("xsd_path", string("Optional readable W3C .xsd schema file path for validation.")),
                        ("proc_id", string("Optional e-Gov procedure ID (手続ID) to apply built-in procedure profile constraints.")),
                        (
                            "vc_claims",
                            json!({
                                "type": "object",
                                "description": "Optional canonical VC/prefill claims (e.g. family_name, given_name, birth_date, my_number).",
                                "additionalProperties": { "type": "string" }
                            }),
                        ),
                        (
                            "values",
                            json!({
                                "type": "object",
                                "description": "Map of XPath strings to field values (overrides vc_claims).",
                                "additionalProperties": { "type": "string" }
                            }),
                        ),
                        ("output_path", string("Destination .xml path for the filled form.")),
                    ],
                    &["output_path"],
                )
            },
            run: fill_egov_skeleton_xml_tool,
        },
        Tool {
            name: "app_build_egov_package",
            description: "Assemble an e-Gov submission ZIP package (DataRoot 構成管理情報 XML + forms + attachments, enforcing 100 MiB / 256-byte filename / 999-folder limits).",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("procedure_id", string("e-Gov procedure ID (手続ID).")),
                        ("procedure_name", string("e-Gov procedure name (手続名).")),
                        ("applicant_name", string("Optional applicant name.")),
                        ("signature_mode", string("'standard' (default) or 'individual'.")),
                        (
                            "forms",
                            json!({
                                "type": "array",
                                "description": "Application form XML entries.",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "file_name": { "type": "string" },
                                        "form_id": { "type": "string" },
                                        "path": { "type": "string" }
                                    },
                                    "required": ["file_name", "form_id", "path"]
                                }
                            }),
                        ),
                        (
                            "attachments",
                            json!({
                                "type": "array",
                                "description": "Optional attachment entries.",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "file_name": { "type": "string" },
                                        "mime_type": { "type": "string" },
                                        "description": { "type": "string" },
                                        "path": { "type": "string" }
                                    },
                                    "required": ["file_name", "path"]
                                }
                            }),
                        ),
                        ("output_path", string("Destination .zip path.")),
                    ],
                    &["procedure_id", "procedure_name", "forms", "output_path"],
                )
            },
            run: build_egov_package_tool,
        },
        Tool {
            name: "app_inspect_etax_deduction",
            description: "Parse NTA e-Tax deduction certificate XMLs (TEG800 life insurance, TEG810 earthquake insurance, TEG700 donation) and return structured summaries and total yen.",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("Readable deduction certificate .xml path.")),
                        (
                            "paths",
                            json!({
                                "type": "array",
                                "description": "List of readable deduction certificate .xml paths.",
                                "items": { "type": "string" }
                            }),
                        ),
                    ],
                    &[],
                )
            },
            run: inspect_etax_deduction_tool,
        },
        Tool {
            name: "app_build_etax_xtx",
            description: "Assemble an NTA e-Tax .xtx <DATA> XML envelope from domain, header/vc_claims, and form XML fragments.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("domain", string("'shotoku' (default), 'hojin', 'shohi', 'shinsei', or 'kyotsu'.")),
                        ("header", json!({ "type": "object", "description": "EtaxHeader JSON (alternative to vc_claims)." })),
                        (
                            "vc_claims",
                            json!({
                                "type": "object",
                                "description": "Canonical VC claims to populate EtaxHeader.",
                                "additionalProperties": { "type": "string" }
                            }),
                        ),
                        (
                            "forms",
                            json!({
                                "type": "array",
                                "description": "Form XML entries.",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "form_id": { "type": "string" },
                                        "path": { "type": "string" }
                                    },
                                    "required": ["form_id", "path"]
                                }
                            }),
                        ),
                        ("output_path", string("Destination .xtx or .xml path.")),
                    ],
                    &["forms", "output_path"],
                )
            },
            run: build_etax_xtx_tool,
        },
        Tool {
            name: "app_check_signing_preflight",
            description: "Check whether an X.509 signing certificate (DER/PEM) and optional chain/algorithm satisfy DocumentSigning, eIDAS QES/QESeal, C2PA, or CAWG pre-flight eligibility via sorane-trust 0.2.1 before invoking a signing key or smart card.",
            access: Access::Read,
            returns_content: true,
            schema: &|| {
                object(
                    &[
                        ("path", string("Readable X.509 certificate path (.cer, .crt, .der, or .pem).")),
                        ("chain_paths", json!({ "type": "array", "items": { "type": "string" }, "description": "Optional intermediate CA certificate paths." })),
                        ("target_profile", json!({ "enum": ["document", "eidas-qes", "eidas-qeseal", "c2pa", "cawg"], "description": "Target signing profile (default: document)." })),
                        ("signature_algorithm", string("Optional planned signature algorithm (e.g. 'RS256', 'ES256', 'PS256').")),
                        ("digest_algorithm", string("Optional planned digest algorithm (e.g. 'SHA-256', 'SHA-384').")),
                        ("use_jp_public_anchors", boolean("Evaluate chain qualification against bundled GPKI/LGPKI anchors (default: false).")),
                    ],
                    &["path"],
                )
            },
            run: check_signing_preflight_tool,
        },
    ]
}

fn check_signing_preflight_tool(
    service: &mut Service,
    args: &Value,
) -> Result<Value, ToolError> {
    use ibis_formats::xml_signature::{
        CertificatePreflightTarget, OfflineTrustPolicy, check_certificate_signing_preflight,
    };

    let cert_path = paths::resolve(
        &service.allow_dirs,
        args.str_arg("path")?,
        &["cer", "crt", "der", "pem"],
        true,
    )?;
    let cert_bytes =
        fs::read(&cert_path).map_err(|e| ToolError::invalid(format!("{}: {e}", cert_path.display())))?;
    let cert_name = cert_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("signer.cer");
    let cert_der = match ibis_formats::gov_trust_anchors::parse_trust_material_file(cert_name, &cert_bytes)
        .map_err(ToolError::invalid)?
    {
        ibis_formats::gov_trust_anchors::ParsedTrustMaterial::Certificates(mut certs)
            if !certs.is_empty() =>
        {
            certs.remove(0)
        }
        _ => {
            return Err(ToolError::invalid(
                "path must contain an X.509 certificate (DER or PEM)",
            ));
        }
    };

    let mut chain_ders = Vec::new();
    if let Some(arr) = args.get("chain_paths").and_then(Value::as_array) {
        for item in arr {
            let p = item
                .as_str()
                .ok_or_else(|| ToolError::invalid("chain_paths entries must be strings"))?;
            let real = paths::resolve(&service.allow_dirs, p, &["cer", "crt", "der", "pem"], true)?;
            let data =
                fs::read(&real).map_err(|e| ToolError::invalid(format!("{}: {e}", real.display())))?;
            let name = real
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("chain.cer");
            if let ibis_formats::gov_trust_anchors::ParsedTrustMaterial::Certificates(certs) =
                ibis_formats::gov_trust_anchors::parse_trust_material_file(name, &data)
                    .map_err(ToolError::invalid)?
            {
                chain_ders.extend(certs);
            }
        }
    }

    let target = match args.opt_str("target_profile")?.unwrap_or("document") {
        "document" | "document-signing" => CertificatePreflightTarget::DocumentSigning,
        "eidas-qes" | "qes" => CertificatePreflightTarget::EidasQualifiedSignature,
        "eidas-qeseal" | "qeseal" => CertificatePreflightTarget::EidasQualifiedSeal,
        "c2pa" | "c2pa-claim" => CertificatePreflightTarget::C2paClaimSigning,
        "cawg" | "cawg-identity" => CertificatePreflightTarget::CawgIdentitySigning,
        other => {
            return Err(ToolError::invalid(format!(
                "unsupported target_profile '{other}' (expected document, eidas-qes, eidas-qeseal, c2pa, or cawg)"
            )));
        }
    };

    let now_secs = crate::clock::unix_seconds().max(1) as u64;
    let policy = args
        .get("use_jp_public_anchors")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        .then(|| {
            let mut p = OfflineTrustPolicy::default();
            p.use_jp_public_anchors = true;
            p
        });

    let report = check_certificate_signing_preflight(
        &cert_der,
        &chain_ders,
        target,
        now_secs,
        args.opt_str("signature_algorithm")?,
        args.opt_str("digest_algorithm")?,
        policy.as_ref(),
    )
    .map_err(|e| ToolError::invalid(format!("signing preflight failed: {e}")))?;

    serde_json::to_value(report).map_err(|e| ToolError::new("internal", e.to_string()))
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

    #[test]
    fn set_sensitivity_label_tool_stamps_and_replaces_across_formats() {
        let dir = tempfile::tempdir().unwrap();
        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

        // 1. PPTX: stamp internal -> upgrade to confidential (idempotent)
        let pptx_src = dir.path().join("deck.pptx");
        let pptx_v1 = dir.path().join("deck-v1.pptx");
        let pptx_v2 = dir.path().join("deck-v2.pptx");
        fs::write(&pptx_src, ibis_formats::blank_file(ibis_formats::Kind::Presentation).unwrap()).unwrap();

        let res1 = svc
            .call(
                "app_set_sensitivity_label",
                &json!({
                    "path": pptx_src.to_string_lossy(),
                    "output_path": pptx_v1.to_string_lossy(),
                    "sensitivity": "社内限り",
                    "distribution_scope": "製品開発部",
                    "distribution_purpose": "社内レビュー",
                }),
            )
            .unwrap();
        assert_eq!(res1["report"]["format"], "pptx");
        assert_eq!(res1["report"]["replaced_existing"], false);
        assert_eq!(res1["ai_dlp_blocked_by_default"], false);

        let res2 = svc
            .call(
                "app_set_sensitivity_label",
                &json!({
                    "path": pptx_v1.to_string_lossy(),
                    "output_path": pptx_v2.to_string_lossy(),
                    "sensitivity": "社外秘",
                    "distribution_scope": "経営会議メンバー限定",
                    "distribution_purpose": "予算承認",
                    "handling_notice": "再配布禁止",
                }),
            )
            .unwrap();
        assert_eq!(res2["report"]["replaced_existing"], true);
        assert_eq!(res2["ai_dlp_blocked_by_default"], true);
        assert_eq!(
            res2["classification_banner"],
            "[社外秘] 配布範囲: 経営会議メンバー限定 ｜ 目的: 予算承認 ｜ 再配布禁止"
        );

        let got = svc
            .call("app_get_sensitivity_label", &json!({ "path": pptx_v2.to_string_lossy() }))
            .unwrap();
        assert_eq!(got["sensitivity_label"]["level"], "confidential");
        assert_eq!(got["sensitivity_label"]["distribution_scope"], "経営会議メンバー限定");
        assert_eq!(got["sensitivity_label"]["distribution_purpose"], "予算承認");
        assert_eq!(got["sensitivity_label"]["handling_notice"], "再配布禁止");
        assert_eq!(got["ai_dlp_blocked_by_default"], true);

        // 2. PDF: Unicode /Info + visual ASCII banner
        let pdf_src = dir.path().join("quote.pdf");
        let pdf_labeled = dir.path().join("quote-labeled.pdf");
        fs::write(&pdf_src, minimal_pdf()).unwrap();
        let pdf_res = svc
            .call(
                "app_set_sensitivity_label",
                &json!({
                    "path": pdf_src.to_string_lossy(),
                    "output_path": pdf_labeled.to_string_lossy(),
                    "sensitivity": "社外秘",
                    "distribution_scope": "Acme Corp 担当者限り",
                    "distribution_purpose": "見積審査用",
                }),
            )
            .unwrap();
        assert_eq!(pdf_res["report"]["format"], "pdf");
        assert_eq!(pdf_res["report"]["visual_label_applied"], true);
        let got_pdf = svc
            .call("app_get_sensitivity_label", &json!({ "path": pdf_labeled.to_string_lossy() }))
            .unwrap();
        assert_eq!(got_pdf["sensitivity_label"]["display_name"], "社外秘");
        assert_eq!(got_pdf["sensitivity_label"]["distribution_scope"], "Acme Corp 担当者限り");
        assert_eq!(got_pdf["sensitivity_label"]["distribution_purpose"], "見積審査用");
    }

    #[test]
    fn classification_profiles_and_nco_tags_workflow() {
        let dir = tempfile::tempdir().unwrap();
        let sorane_dir = dir.path().join(".sorane");
        fs::create_dir_all(&sorane_dir).unwrap();
        fs::write(
            sorane_dir.join("classification-tags.yaml"),
            r##"
schema: sorane.classification.taxonomy.v1
profile: ministry-custom
title: Ministry Custom Tags
extends:
  - nco-gov
tags:
  - id: ministry.cabinet
    label: 閣議案件
    aliases: ["CABINET-ONLY"]
    category: confidentiality
    sensitivity_level: restricted
    badge_bg: "#7F1D1D"
    filename_prefix: "【閣議】"
    policy:
      block_external_ai: true
      require_encryption: true
      recommend_signature: true
"##,
        )
        .unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

        // 1. List profiles and auto-discover workspace .sorane/classification-tags.yaml
        let profiles = svc
            .call(
                "app_get_classification_profiles",
                &json!({ "dir": dir.path().to_string_lossy() }),
            )
            .unwrap();
        let builtins = profiles["builtin_profiles"].as_array().unwrap();
        assert_eq!(builtins.len(), 3);
        assert_eq!(profiles["custom_taxonomy"]["profile"], "ministry-custom");
        assert!(profiles["discovered_taxonomy_file"]
            .as_str()
            .unwrap()
            .ends_with(".sorane/classification-tags.yaml"));

        // 2. Apply NCO tags without explicit sensitivity or level
        let src = dir.path().join("整備計画.docx");
        let dst = dir.path().join("整備計画-labeled.docx");
        fs::write(&src, ibis_formats::blank_file(ibis_formats::Kind::Document).unwrap()).unwrap();
        let res = svc
            .call(
                "app_set_sensitivity_label",
                &json!({
                    "path": src.to_string_lossy(),
                    "output_path": dst.to_string_lossy(),
                    "profile": "nco-gov",
                    "tags": ["機密性2", "完全性2", "複製禁止", "暗号化必須"],
                    "distribution_scope": "情報システム課限り",
                    "owner": "情報システム課",
                    "contact": "内線 1234",
                }),
            )
            .unwrap();
        assert_eq!(res["suggested_filename"], "【機２】整備計画.docx");
        assert_eq!(res["effective_policy"]["block_external_ai"], true);
        assert_eq!(res["effective_policy"]["require_encryption"], true);
        assert_eq!(res["effective_policy"]["recommend_signature"], true);
        assert_eq!(res["ai_dlp_blocked_by_default"], true);

        let got = svc
            .call("app_get_sensitivity_label", &json!({ "path": dst.to_string_lossy() }))
            .unwrap();
        assert_eq!(got["sensitivity_label"]["profile"], "nco-gov");
        assert_eq!(got["sensitivity_label"]["display_name"], "機密性2");
        assert_eq!(got["sensitivity_label"]["contact"], "内線 1234");
        assert_eq!(got["effective_policy"]["recommend_signature"], true);
        assert_eq!(got["suggested_filename"], "【機２】整備計画-labeled.docx");

        // 3. Apply custom workspace tag discovered from .sorane/classification-tags.yaml
        let dst_custom = dir.path().join("cabinet.docx");
        let res_custom = svc
            .call(
                "app_set_sensitivity_label",
                &json!({
                    "path": src.to_string_lossy(),
                    "output_path": dst_custom.to_string_lossy(),
                    "tags": ["CABINET-ONLY"],
                }),
            )
            .unwrap();
        assert_eq!(res_custom["report"]["label"]["display_name"], "閣議案件");
        assert_eq!(res_custom["report"]["label"]["level"], "restricted");
        assert_eq!(res_custom["suggested_filename"], "【閣議】整備計画.docx");
        assert_eq!(res_custom["effective_policy"]["require_encryption"], true);
        assert_eq!(res_custom["effective_policy"]["recommend_signature"], true);
    }

    #[test]
    fn export_public_copy_strips_nco_c1_and_refuses_c2_by_default() {
        let dir = tempfile::tempdir().unwrap();
        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

        let blank = ibis_formats::blank_file(ibis_formats::Kind::Document).unwrap();
        let src = dir.path().join("draft.docx");
        fs::write(&src, &blank).unwrap();

        // 1. Stamp NCO 機密性1 (Public) into a prefixed file and export a public copy.
        let c1_path = dir.path().join("【機１】プレスリリース.docx");
        svc.call(
            "app_set_sensitivity_label",
            &json!({
                "path": src.to_string_lossy(),
                "output_path": c1_path.to_string_lossy(),
                "profile": "nco-gov",
                "tags": ["機密性1"],
                "distribution_scope": "報道関係各位",
            }),
        )
        .unwrap();

        let pub_path = dir.path().join("プレスリリース-public.docx");
        let pub_res = svc
            .call(
                "app_export_public_copy",
                &json!({
                    "path": c1_path.to_string_lossy(),
                    "output_path": pub_path.to_string_lossy(),
                }),
            )
            .unwrap();
        assert_eq!(pub_res["suggested_public_filename"], "プレスリリース.docx");
        assert_eq!(pub_res["report"]["sanitized"], true);
        assert_eq!(pub_res["report"]["classification_removed"], true);

        let inspected = svc
            .call(
                "app_get_sensitivity_label",
                &json!({ "path": pub_path.to_string_lossy() }),
            )
            .unwrap();
        assert!(inspected["sensitivity_label"].is_null());

        // 2. Stamp NCO 機密性2 (Confidential) -> refused by default, allowed with allow_confidential=true.
        let c2_path = dir.path().join("【機２】内部会議資料.docx");
        svc.call(
            "app_set_sensitivity_label",
            &json!({
                "path": src.to_string_lossy(),
                "output_path": c2_path.to_string_lossy(),
                "profile": "nco-gov",
                "tags": ["機密性2", "複製禁止"],
            }),
        )
        .unwrap();

        let blocked_out = dir.path().join("should-not-exist.docx");
        let err = svc
            .call(
                "app_export_public_copy",
                &json!({
                    "path": c2_path.to_string_lossy(),
                    "output_path": blocked_out.to_string_lossy(),
                }),
            )
            .unwrap_err();
        assert!(err.message.contains("allow_confidential=true"), "got: {}", err.message);
        assert!(!blocked_out.exists());

        let forced_out = dir.path().join("内部会議資料-declassified.docx");
        let forced = svc
            .call(
                "app_export_public_copy",
                &json!({
                    "path": c2_path.to_string_lossy(),
                    "output_path": forced_out.to_string_lossy(),
                    "allow_confidential": true,
                }),
            )
            .unwrap();
        assert_eq!(forced["suggested_public_filename"], "内部会議資料.docx");
        assert_eq!(forced["report"]["classification_removed"], true);
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn distribution_package_enforces_policy_and_auto_signs_nco_i2() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("official.pdf");
        fs::write(&src, minimal_pdf()).unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

        // 1. enforce_policy=true rejects encrypt=false for NCO 機密性2.
        let blocked_dir = dir.path().join("blocked");
        let err = svc
            .call(
                "app_export_distribution_package",
                &json!({
                    "path": src.to_string_lossy(),
                    "output_dir": blocked_dir.to_string_lossy(),
                    "recipients": [{ "id": "agency", "display_name": "Agency" }],
                    "classification_profile": "nco-gov",
                    "classification_tags": ["機密性2", "完全性2"],
                    "encrypt": false,
                    "enforce_policy": true,
                }),
            )
            .unwrap_err();
        assert!(err.message.contains("require_encryption=true"), "got: {}", err.message);

        // 2. encrypt=true + enforce_policy=true + sign_when_recommended=true signs with SSHSIG and writes .sig + .pub.
        let out_dir = dir.path().join("signed-out");
        let res = svc
            .call(
                "app_export_distribution_package",
                &json!({
                    "path": src.to_string_lossy(),
                    "output_dir": out_dir.to_string_lossy(),
                    "recipients": [{ "id": "agency", "display_name": "Agency" }],
                    "classification_profile": "nco-gov",
                    "classification_tags": ["機密性2", "完全性2"],
                    "encrypt": true,
                    "enforce_policy": true,
                    "sign_when_recommended": true,
                    "signature_format": "sshsig",
                    "signer_label": "gov-dist@example.go.jp",
                }),
            )
            .unwrap();

        let pub_key_path = res["signing_public_key_path"]
            .as_str()
            .expect("signing public key written");
        assert!(pub_key_path.ends_with("distribution-signing-key.pub"));
        let file0 = &res["written_files"][0];
        let doc_path = file0["path"].as_str().unwrap();
        let sig_path = file0["signature_path"].as_str().expect("sidecar .sig written");
        assert!(sig_path.ends_with(".pdf.sig"));

        // Verify the written encrypted copy + detached .sig sidecar using app_get_detached_signature.
        let verify = svc
            .call(
                "app_get_detached_signature",
                &json!({
                    "path": doc_path,
                    "signature_path": sig_path,
                    "public_key_path": pub_key_path,
                    "namespace": "file",
                }),
            )
            .unwrap();
        assert_eq!(verify["verification"]["verified"], true);
        assert_eq!(verify["verification"]["crypto_valid"], true);
    }

    #[test]
    fn mcp_dlp_policy_blocks_confidential_and_masks_on_read() {
        let dir = tempfile::tempdir().unwrap();
        let src_plain = dir.path().join("draft.docx");
        let confidential = dir.path().join("secret-c2.docx");

        let api_key = format!("sk-proj-{}1234567890", "AbCdEfGhIjKlMnOpQr");
        let email = "hanako@example.go.jp";
        let mynum = "123456789018";
        let secret_body = format!("連絡先: {email} / 番号: {mynum} / key={api_key}");

        // Build minimal DOCX directly with PII text, then label it 機密性2 (Confidential).
        let mut w = ibis_ooxml::zip::Writer::new();
        w.add(
            "[Content_Types].xml",
            ibis_ooxml::zip::EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#,
        )
        .unwrap();
        w.add(
            "_rels/.rels",
            ibis_ooxml::zip::EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#,
        )
        .unwrap();
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>{secret_body}</w:t></w:r></w:p></w:body></w:document>"#
        );
        w.add(
            "word/document.xml",
            ibis_ooxml::zip::EntryMeta::new(),
            doc_xml.as_bytes(),
        )
        .unwrap();
        fs::write(&src_plain, w.finish().unwrap()).unwrap();

        let mut setup = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let policy = setup.call("app_get_dlp_policy", &json!({})).unwrap();
        assert_eq!(policy["mcp_dlp_mode"], "block_confidential");
        assert_eq!(policy["blocks_confidential_documents"], true);
        assert_eq!(policy["masks_pii_on_read"], false);

        setup
            .call(
                "app_set_sensitivity_label",
                &json!({
                    "path": src_plain.to_string_lossy(),
                    "output_path": confidential.to_string_lossy(),
                    "profile": "nco-gov",
                    "tags": ["機密性2"],
                }),
            )
            .unwrap();

        // 1. Default BlockConfidential refuses app_open_document AND direct app_get_document_markdown.
        let mut blocked_svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let err_open = blocked_svc
            .call("app_open_document", &json!({ "path": confidential.to_string_lossy() }))
            .unwrap_err();
        assert_eq!(err_open.code, "dlp_blocked");

        let err_extract = blocked_svc
            .call("app_get_document_markdown", &json!({ "path": confidential.to_string_lossy() }))
            .unwrap_err();
        assert_eq!(err_extract.code, "dlp_blocked");

        // 2. MaskPiiOnRead allows opening and redacts PII/API key on read outputs.
        let mut masked_svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        masked_svc.set_mcp_dlp_mode(crate::McpDlpMode::MaskPiiOnRead);
        let masked_open = masked_svc
            .call("app_open_document", &json!({ "path": confidential.to_string_lossy() }))
            .unwrap();
        let masked_id = masked_open["document_id"].as_str().unwrap();

        let pol_masked = masked_svc.call("app_get_dlp_policy", &json!({})).unwrap();
        assert_eq!(pol_masked["mcp_dlp_mode"], "mask_pii_on_read");
        assert_eq!(pol_masked["masks_pii_on_read"], true);
        assert_eq!(pol_masked["open_guarded_documents"].as_array().unwrap().len(), 1);

        let read_masked = masked_svc
            .call("docx_get_text", &json!({ "document_id": masked_id, "format": "plain" }))
            .unwrap();
        let rendered = read_masked["text"].as_str().unwrap();
        assert!(!rendered.contains(email), "raw email leaked: {rendered}");
        assert!(!rendered.contains(mynum), "raw mynum leaked: {rendered}");
        assert!(!rendered.contains(&api_key), "raw api_key leaked: {rendered}");
        assert!(rendered.contains("[REDACTED:EMAIL]"));
        assert!(rendered.contains("[REDACTED:MY_NUMBER]"));
        assert!(rendered.contains("[REDACTED:CLOUD_API_KEY]"));
        assert!(read_masked["dlp_masked_count"].as_u64().unwrap() >= 3);

        // 3. AllowAll bypasses both open block and masking.
        let mut allow_svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        allow_svc.set_mcp_dlp_mode(crate::McpDlpMode::AllowAll);
        let allow_open = allow_svc
            .call("app_open_document", &json!({ "path": confidential.to_string_lossy() }))
            .unwrap();
        let allow_id = allow_open["document_id"].as_str().unwrap();
        let read_raw = allow_svc
            .call("docx_get_text", &json!({ "document_id": allow_id, "format": "plain" }))
            .unwrap();
        let rendered_raw = read_raw["text"].as_str().unwrap();
        assert!(rendered_raw.contains(email));
        assert!(rendered_raw.contains(mynum));
        assert!(rendered_raw.contains(&api_key));
    }

    #[test]
    fn mcp_egov_submission_preflight_checks_files_and_encryption() {
        let dir = tempfile::tempdir().unwrap();
        let clean_pdf = dir.path().join("attachment.pdf");
        fs::write(&clean_pdf, minimal_pdf()).unwrap();

        let enc_pdf = dir.path().join("locked.pdf");
        fs::write(&enc_pdf, b"%PDF-1.7\n1 0 obj<</Encrypt 2 0 R>>endobj\n%%EOF").unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let ok_res = svc
            .call(
                "app_preflight_egov_submission",
                &json!({ "path": clean_pdf.to_string_lossy() }),
            )
            .unwrap();
        assert_eq!(ok_res["ready_for_submission"], true);
        assert_eq!(ok_res["error_count"], 0);

        let ng_res = svc
            .call(
                "app_preflight_egov_submission",
                &json!({
                    "paths": [
                        clean_pdf.to_string_lossy(),
                        enc_pdf.to_string_lossy()
                    ]
                }),
            )
            .unwrap();
        assert_eq!(ng_res["ready_for_submission"], false);
        assert_eq!(ng_res["error_count"], 1);
        assert!(
            ng_res["markdown_summary"]
                .as_str()
                .unwrap()
                .contains("要修正")
        );
    }

    #[test]
    fn submission_preflight_tool_reports_checklist_and_egov_constraints() {
        let dir = tempfile::tempdir().unwrap();
        let doc_path = dir.path().join("application_2026.docx");
        let blank = ibis_formats::blank_file(ibis_formats::Kind::Document).unwrap();
        std::fs::write(&doc_path, &*blank).unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], true, Limits::default());
        let ok_res = svc
            .call(
                "app_submission_preflight",
                &json!({
                    "path": doc_path.to_string_lossy(),
                    "has_signature_or_vc": true,
                }),
            )
            .unwrap();
        assert_eq!(ok_res["file_name"], "application_2026.docx");
        let checklist = ok_res["checklist"].as_array().unwrap();
        assert_eq!(checklist.len(), 5);
        assert_eq!(checklist[0]["passed"], true); // PII / 隠しデータ
        assert_eq!(checklist[1]["passed"], true); // クラウド識別子
        assert_eq!(checklist[2]["passed"], true); // e-Gov / 電子申請制約
        assert_eq!(checklist[4]["passed"], true); // 電子署名 / VC

        let over_limit = svc
            .call(
                "app_submission_preflight",
                &json!({
                    "path": doc_path.to_string_lossy(),
                    "max_bytes": 10,
                }),
            )
            .unwrap();
        assert_eq!(over_limit["all_passed"], false);
        assert_eq!(over_limit["checklist"][2]["passed"], false);
    }

    #[test]
    fn signing_preflight_mcp_tool_evaluates_synthetic_certificate() {
        let dir = tempfile::tempdir().unwrap();
        let cert_path = dir.path().join("signer.cer");
        std::fs::write(
            &cert_path,
            include_bytes!("../../../ibis-pdf/tests/fixtures/signatures/synthetic-signing-cert.der"),
        )
        .unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());
        let res = svc
            .call(
                "app_check_signing_preflight",
                &json!({
                    "path": cert_path.to_string_lossy(),
                    "target_profile": "document",
                    "signature_algorithm": "RS256",
                    "digest_algorithm": "SHA-256",
                }),
            )
            .expect("app_check_signing_preflight succeeds");
        assert_eq!(res["target"], "document-signing");
        assert!(res["not_before_unix"].is_u64());
        assert!(res["not_after_unix"].is_u64());
    }
}
