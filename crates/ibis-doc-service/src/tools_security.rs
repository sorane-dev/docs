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
}
