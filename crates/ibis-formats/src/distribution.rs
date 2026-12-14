// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Unified safe distribution package builder: combines pre-distribution risk
//! inspection, sanitization, per-recipient dynamic forensic watermarking, and
//! per-recipient high-entropy encryption (OOXML Agile AES-256 or PDF R=6 AES-256)
//! while strictly separating audit manifests from out-of-band encryption keys.

use ibis_doc_model::{Rgb, Watermark};
use ibis_ooxml::password_policy::{PasswordPreset, generate_password};
use ibis_pdf::{PdfContainer, Permissions, page_ops};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::sanitize::{
    PdfRiskReport, RiskReport, SanitizeOptions, inspect_ooxml_risks, inspect_pdf_risks,
    sanitize_ooxml,
};
use crate::sensitivity::SensitivityLabel;

/// One target recipient in a controlled distribution batch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipientSpec {
    /// Stable short identifier used for output filenames and manifests (e.g. `"acme"`).
    pub id: String,
    /// Human-readable recipient name stamped into watermarks and manifests.
    pub display_name: String,
    /// Optional soraneSend DID (`did:jwk:...` or `did:key:...`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient_did: Option<String>,
    /// Optional email or alias hint for out-of-band key delivery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// Optional recipient public keys (`age1...` or `ssh-ed25519 AAAA...`) for passwordless
    /// `age-encryption.org/v1` public-key encryption (eliminating out-of-band password sharing).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub public_keys: Vec<String>,
    /// Optional explicit distribution scope stamped into this recipient's copy
    /// (defaults to `display_name` when classification label embedding is enabled).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distribution_scope: Option<String>,
}

/// Detached signature format produced for each distributed copy when signing is enabled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DistributionSignatureFormat {
    /// OpenSSH `SSHSIG` armored detached signature (`<file>.sig`).
    Sshsig,
    /// OpenPGP RFC 9580 Ed25519 armored detached signature (`<file>.asc`).
    OpenPgpDetached,
    /// Post-quantum FIPS 204 `ML-DSA-65` armored detached signature (`<file>.mldsa.sig`).
    MlDsa65Detached,
    /// Post-quantum FIPS 205 `SLH-DSA-SHA2-128f` armored detached signature (`<file>.slhdsa.sig`).
    SlhDsaSha2_128fDetached,
    /// Post-quantum FIPS 206 `FN-DSA-512` armored detached signature (`<file>.fndsa.sig`).
    FnDsa512Detached,
}

/// Signing configuration for [`DistributionOptions::signing`].
#[derive(Clone, Debug)]
pub struct DistributionSigningConfig {
    /// Detached signature format (`.sig` or `.asc`).
    pub format: DistributionSignatureFormat,
    /// 32-byte Ed25519 signing seed.
    pub seed: [u8; 32],
    /// Human-readable signer label embedded in the exported verification public key.
    pub signer_label: String,
    /// SSHSIG signing namespace (e.g. `"file"`). Ignored for OpenPGP.
    pub namespace: String,
    /// Creation UNIX timestamp (seconds) for OpenPGP signatures/public keys.
    pub created_unix: u32,
    /// When `true`, only sign automatically if the resolved classification policy has
    /// `recommend_signature == true` (e.g. NCO `完全性2` / 要保全情報).
    pub only_when_recommended: bool,
}

/// Options controlling [`prepare_distribution_packages`].
#[derive(Clone, Debug)]
pub struct DistributionOptions {
    /// Run metadata/comment/hidden-data sanitization before distributing.
    pub sanitize: bool,
    /// Detailed OOXML sanitization options (used when `sanitize == true`).
    pub ooxml_sanitize: SanitizeOptions,
    /// Stamp a per-recipient diagonal forensic watermark (PDF and DOCX).
    pub watermark: bool,
    /// Prefix prepended to the watermark text (default `"CONFIDENTIAL"`).
    pub watermark_prefix: String,
    /// Encrypt each recipient's copy with a unique CSPRNG high-entropy password.
    pub encrypt: bool,
    /// Password entropy preset when `encrypt == true` (default `Standard128`).
    pub password_preset: PasswordPreset,
    /// Reader permissions applied to encrypted PDFs.
    pub pdf_permissions: Permissions,
    /// Caller-supplied UTC date/timestamp string (e.g. `"2026-12-06"`).
    pub timestamp_label: String,
    /// Optional classification profile name (e.g. `"nco-gov"`, `"corporate"`, `"tlp"`).
    pub classification_profile: Option<String>,
    /// Optional structured classification & handling restriction tags (e.g. `["機密性2", "完全性2", "複製禁止"]`).
    pub classification_tags: Vec<String>,
    /// Optional sensitivity classification name stamped into each copy (e.g. `"社外秘"`).
    pub sensitivity: Option<String>,
    /// Optional distribution purpose stamped into each copy & manifest (e.g. `"見積審査用"`).
    pub distribution_purpose: Option<String>,
    /// Optional handling notice stamped into each copy (e.g. `"再配布・外部AI入力禁止"`).
    pub handling_notice: Option<String>,
    /// Embed per-recipient classification metadata + visual label on each distributed copy.
    /// Automatically activated whenever `classification_tags`, `sensitivity`, `distribution_purpose`,
    /// `handling_notice`, or a recipient's `distribution_scope` is specified.
    pub embed_classification_label: bool,
    /// When `true`, abort distribution with an error if the resolved classification tag policy
    /// requires encryption (`require_encryption == true`) and `encrypt == false`.
    pub enforce_policy: bool,
    /// Optional detached signature configuration applied to each distributed copy.
    pub signing: Option<DistributionSigningConfig>,
    /// Optional caller-resolved taxonomy (e.g. loaded from `.sorane/classification-tags.yaml`).
    pub taxonomy: Option<crate::sensitivity::ClassificationTaxonomy>,
}

impl Default for DistributionOptions {
    fn default() -> Self {
        Self {
            sanitize: true,
            ooxml_sanitize: SanitizeOptions::default(),
            watermark: true,
            watermark_prefix: "CONFIDENTIAL".to_string(),
            encrypt: true,
            password_preset: PasswordPreset::Standard128,
            pdf_permissions: Permissions {
                print: true,
                modify: false,
                copy: false,
                annotate: false,
            },
            timestamp_label: String::new(),
            classification_profile: None,
            classification_tags: Vec::new(),
            sensitivity: None,
            distribution_purpose: None,
            handling_notice: None,
            embed_classification_label: false,
            enforce_policy: false,
            signing: None,
            taxonomy: None,
        }
    }
}

/// Password-free audit manifest entry for one distributed copy (safe to log/archive).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DistributionManifestEntry {
    pub recipient_id: String,
    pub display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipient_did: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distribution_scope: Option<String>,
    pub distribution_id: String,
    pub filename: String,
    pub bytes: usize,
    pub sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encryption: Option<String>,
    pub watermark_applied: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watermark_text: Option<String>,
    #[serde(default)]
    pub classification_label_applied: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_filename: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Password-free batch audit manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DistributionManifest {
    pub schema: String,
    pub source_filename: String,
    pub source_sha256: String,
    pub format: String,
    pub sanitized: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distribution_purpose: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sensitivity_label: Option<SensitivityLabel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_public_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub policy_warnings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ooxml_risks: Option<RiskReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pdf_risks: Option<PdfRiskReport>,
    pub entries: Vec<DistributionManifestEntry>,
}

/// Generated artifact for a single recipient, keeping the decryption secret separate
/// from [`DistributionManifest`].
pub struct DistributedArtifact {
    pub manifest_entry: DistributionManifestEntry,
    pub bytes: Vec<u8>,
    /// High-entropy password generated for this recipient (must travel out-of-band, never in the manifest).
    pub password: Option<String>,
    /// Optional detached signature sidecar bytes (`.sig` or `.asc`) covering `bytes`.
    pub signature_bytes: Option<Vec<u8>>,
}

/// Complete result of [`prepare_distribution_packages`].
pub struct DistributionBatch {
    pub manifest: DistributionManifest,
    pub artifacts: Vec<DistributedArtifact>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn generate_distribution_id(random: &mut dyn FnMut(&mut [u8])) -> String {
    let mut raw = [0u8; 6];
    random(&mut raw);
    let hex: String = raw.iter().map(|b| format!("{b:02X}")).collect();
    format!("DIST-{hex}")
}

fn sanitize_filename_token(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    out.truncate(48);
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "recipient".to_string()
    } else {
        trimmed.to_string()
    }
}

fn split_stem_ext(filename: &str) -> (String, String) {
    match filename.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem.to_string(), ext.to_ascii_lowercase()),
        _ => (filename.to_string(), String::new()),
    }
}

fn stamp_docx_watermark(docx_bytes: &[u8], text: &str) -> Result<Vec<u8>, String> {
    let mut opened = crate::open(docx_bytes.to_vec()).map_err(|e| e.to_string())?;
    let flow_arc = opened
        .presentation
        .flow
        .as_mut()
        .ok_or_else(|| "not a DOCX flow document".to_string())?;
    let flow = std::sync::Arc::make_mut(flow_arc);
    let has_any_header = !flow.linked[0]
        || !flow.linked[2]
        || !flow.linked[4]
        || flow.body.iter().any(|b| {
            matches!(
                b,
                ibis_doc_model::Block::Paragraph(p)
                    if p.section.as_ref().is_some_and(|s| {
                        s.parts[0].is_some() || s.parts[2].is_some() || s.parts[4].is_some()
                    })
            )
        });
    if !has_any_header {
        let style = flow
            .styles
            .paragraph_style_named("header")
            .map(str::to_string);
        let mut p = ibis_doc_model::FlowParagraph {
            id: flow.new_id(),
            style,
            ..ibis_doc_model::FlowParagraph::default()
        };
        p.resolve(&flow.styles);
        flow.header.push(ibis_doc_model::Block::Paragraph(p));
        flow.linked[0] = false;
    }
    let watermark = Watermark {
        text: text.to_string(),
        font: "BIZ UDPGothic".to_string(),
        color: Rgb(0xC0C0C0),
        semitransparent: true,
        rotation: 315,
        size: None,
    };
    for command in crate::markdown::watermark_commands(flow, Some(watermark)) {
        ibis_doc_model::flow_command::apply_to(flow, command).map_err(|e| e.to_string())?;
    }
    opened
        .source
        .save(&opened.presentation, crate::SaveOptions::default())
        .map_err(|e| e.to_string())
}

/// Inspect, sanitize, stamp per-recipient forensic watermarks, and encrypt copies
/// of `source_bytes` (`.pdf`, `.docx`, `.xlsx`, `.pptx`) for every recipient in `recipients`.
pub fn prepare_distribution_packages(
    source_bytes: &[u8],
    source_filename: &str,
    recipients: &[RecipientSpec],
    opts: &DistributionOptions,
    random: &mut dyn FnMut(&mut [u8]),
) -> Result<DistributionBatch, String> {
    if recipients.is_empty() {
        return Err("at least one recipient is required".to_string());
    }
    if recipients.len() > 256 {
        return Err("at most 256 recipients are supported per batch".to_string());
    }
    if crate::is_encrypted(source_bytes) {
        return Err("source document is already encrypted; decrypt before preparing distribution packages".to_string());
    }

    let source_sha256 = sha256_hex(source_bytes);
    let (stem, ext) = split_stem_ext(source_filename);
    let is_pdf = source_bytes.starts_with(b"%PDF-") || ext == "pdf";
    let is_ooxml = matches!(ext.as_str(), "docx" | "xlsx" | "pptx");
    let is_text_like = matches!(ext.as_str(), "md" | "markdown" | "txt" | "csv" | "json");
    let format = if is_pdf {
        "pdf".to_string()
    } else if is_ooxml || is_text_like {
        ext.clone()
    } else {
        return Err(format!(
            "unsupported distribution format {ext:?}; expected pdf, docx, xlsx, pptx, md, txt, csv, or json"
        ));
    };

    // 1. Pre-distribution risk & sensitivity inspection on source bytes.
    let (ooxml_risks, pdf_risks, sensitivity_label) = if is_pdf {
        let pdf_report = inspect_pdf_risks(source_bytes)?;
        if pdf_report.is_encrypted {
            return Err("source PDF is already encrypted; decrypt before preparing distribution packages".to_string());
        }
        let label = pdf_report.sensitivity_label.clone();
        (None, Some(pdf_report), label)
    } else if is_ooxml {
        let ooxml_report = inspect_ooxml_risks(source_bytes)?;
        let label = ooxml_report.sensitivity_label.clone();
        (Some(ooxml_report), None, label)
    } else {
        let label = crate::sensitivity::inspect_bytes_sensitivity(source_bytes, Some(source_filename));
        (None, None, label)
    };

    // 1b. Resolve effective classification policy before producing copies so
    // `enforce_policy` can abort early and `signing` knows whether signatures are recommended.
    let batch_taxonomy = opts.taxonomy.clone().unwrap_or_else(|| {
        crate::sensitivity::ClassificationTaxonomy::resolve_for_dir(
            None,
            opts.classification_profile
                .as_deref()
                .or_else(|| sensitivity_label.as_ref().and_then(|l| l.profile.as_deref())),
        )
    });
    let effective_batch_label: Option<SensitivityLabel> = if !opts.classification_tags.is_empty() {
        let mut lbl = SensitivityLabel::from_tags(
            opts.classification_tags.clone(),
            opts.classification_profile.as_deref(),
            Some(&batch_taxonomy),
        );
        if let Some(ref name) = opts.sensitivity {
            lbl.display_name = name.clone();
        }
        lbl.distribution_purpose = opts.distribution_purpose.clone();
        lbl.handling_notice = opts.handling_notice.clone();
        Some(lbl)
    } else if let Some(ref name) = opts.sensitivity {
        let mut lbl = SensitivityLabel::from_name(name);
        if let Some(ref prof) = opts.classification_profile {
            lbl.profile = Some(prof.clone());
        }
        lbl.distribution_purpose = opts.distribution_purpose.clone();
        lbl.handling_notice = opts.handling_notice.clone();
        lbl.resolve_with_taxonomy(&batch_taxonomy);
        Some(lbl)
    } else {
        sensitivity_label.clone().map(|mut l| {
            l.resolve_with_taxonomy(&batch_taxonomy);
            l
        })
    };

    let require_encryption = effective_batch_label
        .as_ref()
        .and_then(|l| l.effective_policy.as_ref())
        .is_some_and(|p| p.require_encryption);
    let recommend_signature = effective_batch_label
        .as_ref()
        .and_then(|l| l.effective_policy.as_ref())
        .is_some_and(|p| p.recommend_signature);

    if opts.enforce_policy && require_encryption && !opts.encrypt {
        let label_name = effective_batch_label
            .as_ref()
            .map(|l| l.display_name.as_str())
            .unwrap_or("classified document");
        return Err(format!(
            "distribution policy violation: {label_name:?} requires encryption (require_encryption=true), but encrypt=false was requested while enforce_policy=true"
        ));
    }

    let active_signing: Option<&DistributionSigningConfig> = opts
        .signing
        .as_ref()
        .filter(|cfg| !cfg.only_when_recommended || recommend_signature);

    let (signing_public_key, signing_fingerprint): (Option<String>, Option<String>) =
        if let Some(cfg) = active_signing {
            let (pk, fp) = match cfg.format {
                DistributionSignatureFormat::Sshsig => {
                    crate::detached_sig::export_ssh_ed25519_public_key(
                        &cfg.seed,
                        &cfg.signer_label,
                    )?
                }
                DistributionSignatureFormat::OpenPgpDetached => {
                    crate::detached_sig::export_openpgp_ed25519_public_key(
                        &cfg.seed,
                        &cfg.signer_label,
                        cfg.created_unix,
                    )?
                }
                DistributionSignatureFormat::MlDsa65Detached => {
                    crate::detached_sig::export_mldsa65_public_key(
                        &cfg.seed,
                        &cfg.signer_label,
                    )?
                }
                DistributionSignatureFormat::SlhDsaSha2_128fDetached => {
                    crate::detached_sig::export_slhdsa_sha2_128f_public_key(
                        &cfg.seed,
                        &cfg.signer_label,
                    )?
                }
                DistributionSignatureFormat::FnDsa512Detached => {
                    crate::detached_sig::export_fndsa512_public_key(
                        &cfg.seed,
                        &cfg.signer_label,
                    )?
                }
            };
            (Some(pk), Some(fp))
        } else {
            (None, None)
        };

    // 2. Sanitize shared base bytes once when requested.
    let base_bytes: Vec<u8> = if opts.sanitize {
        if is_pdf {
            let mut c = PdfContainer::from_bytes(source_bytes.to_vec()).map_err(|e| e.to_string())?;
            let page_count = ibis_pdf::scene::collect_pages(&mut c)
                .map_err(|e| e.to_string())?
                .len();
            let specs: Vec<page_ops::PageTransformSpec> = (1..=page_count)
                .map(|p| page_ops::PageTransformSpec {
                    page_1based: p,
                    rotate_delta_deg: 0,
                })
                .collect();
            page_ops::transform_pages(source_bytes, &specs, true).map_err(|e| e.to_string())?
        } else if is_ooxml {
            let (sanitized, _) = sanitize_ooxml(source_bytes, opts.ooxml_sanitize)?;
            sanitized
        } else {
            source_bytes.to_vec()
        }
    } else {
        source_bytes.to_vec()
    };

    // 3. Produce a unique watermarked + encrypted (+ optionally signed) copy per recipient.
    let mut artifacts = Vec::with_capacity(recipients.len());
    let mut entries = Vec::with_capacity(recipients.len());

    for recipient in recipients {
        let dist_id = generate_distribution_id(random);
        let safe_id = sanitize_filename_token(&recipient.id);
        let base_filename = format!("{stem}-{safe_id}-{dist_id}.{format}");

        let wm_primary = if opts.watermark_prefix.trim().is_empty() {
            format!("{} | {dist_id}", recipient.display_name)
        } else {
            format!("{} - {}", opts.watermark_prefix.trim(), recipient.display_name)
        };
        let wm_subtitle = if opts.timestamp_label.trim().is_empty() {
            dist_id.clone()
        } else {
            format!("{} | {dist_id}", opts.timestamp_label.trim())
        };

        let mut watermark_applied = false;
        let mut watermark_text = None;
        let mut note = None;

        let mut working = if opts.watermark {
            if is_pdf {
                let (stamped, report) = page_ops::apply_watermark(
                    &base_bytes,
                    &page_ops::WatermarkOptions {
                        text: wm_primary.clone(),
                        subtitle: Some(wm_subtitle.clone()),
                        forensic_id: Some(dist_id.clone()),
                        recipient_label: Some(recipient.display_name.clone()),
                        strip_existing_metadata: opts.sanitize,
                        ..Default::default()
                    },
                )
                .map_err(|e| e.to_string())?;
                watermark_applied = report.stamped_pages > 0;
                watermark_text = Some(format!("{} / {}", report.rendered_text, wm_subtitle));
                stamped
            } else if format == "docx" {
                let docx_wm = format!("{wm_primary} ({wm_subtitle})");
                let stamped = stamp_docx_watermark(&base_bytes, &docx_wm)?;
                watermark_applied = true;
                watermark_text = Some(docx_wm);
                stamped
            } else {
                note = Some(format!(
                    "visual watermark is supported for PDF and DOCX; {format} copy carries a unique distribution_id and per-recipient encryption"
                ));
                base_bytes.clone()
            }
        } else {
            base_bytes.clone()
        };

        let should_embed_label = opts.embed_classification_label
            || !opts.classification_tags.is_empty()
            || opts.sensitivity.is_some()
            || opts.distribution_purpose.is_some()
            || opts.handling_notice.is_some()
            || recipient.distribution_scope.is_some();
        let resolved_scope = recipient
            .distribution_scope
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| should_embed_label.then(|| recipient.display_name.clone()));
        let mut classification_label_applied = false;
        let can_stamp_label = is_pdf
            || is_ooxml
            || matches!(format.as_str(), "md" | "markdown");
        if should_embed_label && can_stamp_label {
            let mut per_recipient_label = if !opts.classification_tags.is_empty() {
                let mut lbl = SensitivityLabel::from_tags(
                    opts.classification_tags.clone(),
                    opts.classification_profile.as_deref(),
                    Some(&batch_taxonomy),
                );
                if let Some(ref name) = opts.sensitivity {
                    lbl.display_name = name.clone();
                }
                lbl
            } else if let Some(ref name) = opts.sensitivity {
                let mut lbl = SensitivityLabel::from_name(name);
                if let Some(ref prof) = opts.classification_profile {
                    lbl.profile = Some(prof.clone());
                }
                lbl.resolve_with_taxonomy(&batch_taxonomy);
                lbl
            } else if let Some(existing) = sensitivity_label.as_ref() {
                let mut lbl = existing.clone();
                lbl.resolve_with_taxonomy(&batch_taxonomy);
                lbl
            } else if !opts.watermark_prefix.trim().is_empty() {
                SensitivityLabel::from_name(&opts.watermark_prefix)
            } else {
                SensitivityLabel::from_name("社外秘")
            };
            if let Some(ref scope) = resolved_scope {
                per_recipient_label.distribution_scope = Some(scope.clone());
            }
            if let Some(ref purpose) = opts.distribution_purpose {
                per_recipient_label.distribution_purpose = Some(purpose.clone());
            }
            if let Some(ref notice) = opts.handling_notice {
                per_recipient_label.handling_notice = Some(notice.clone());
            }
            let (labeled, _) = crate::classification_stamp::apply_classification_label(
                &working,
                Some(&base_filename),
                &crate::classification_stamp::ApplyLabelOptions::new(per_recipient_label),
            )?;
            working = labeled;
            classification_label_applied = true;
        }

        let (filename, final_bytes, password, encryption) = if opts.encrypt {
            if !recipient.public_keys.is_empty() {
                let parsed_keys: Vec<crate::age_crypto::AgeRecipient> = recipient
                    .public_keys
                    .iter()
                    .map(|k| crate::age_crypto::parse_age_recipient(k))
                    .collect::<Result<Vec<_>, _>>()?;
                let sealed =
                    crate::age_crypto::encrypt_age(&working, &parsed_keys, false, random)?;
                let has_pq = parsed_keys.iter().any(|k| {
                    matches!(k, crate::age_crypto::AgeRecipient::MlKem768X25519 { .. })
                });
                let enc_label = if has_pq {
                    "age-v1-mlkem768x25519"
                } else {
                    "age-v1-public-key"
                };
                (
                    format!("{base_filename}.age"),
                    sealed,
                    None,
                    Some(enc_label.to_string()),
                )
            } else {
                let pw = generate_password(opts.password_preset, random);
                if is_pdf {
                    let sealed = PdfContainer::encrypt_bytes_aes256(
                        working,
                        &pw,
                        None,
                        opts.pdf_permissions,
                        true,
                        random,
                    )
                    .map_err(|e| e.to_string())?;
                    (base_filename, sealed, Some(pw), Some("PDF-AES-256-R6".to_string()))
                } else if is_ooxml {
                    let sealed = ibis_ooxml::encryption::encrypt(&working, &pw, random);
                    (
                        base_filename,
                        sealed,
                        Some(pw),
                        Some("OOXML-Agile-AES-256".to_string()),
                    )
                } else {
                    let sealed = crate::openpgp_sym::encrypt_openpgp_v6_password(
                        &working,
                        &pw,
                        &base_filename,
                        0,
                        false,
                        random,
                    )?;
                    (
                        format!("{base_filename}.gpg"),
                        sealed,
                        Some(pw),
                        Some("OpenPGP-v6-AES-256-GCM".to_string()),
                    )
                }
            }
        } else {
            (base_filename, working, None, None)
        };

        let (signature_bytes, signature_filename, signature_format, signature_fingerprint) =
            if let Some(cfg) = active_signing {
                match cfg.format {
                    DistributionSignatureFormat::Sshsig => {
                        let (sig_text, fp) = crate::detached_sig::sign_sshsig_ed25519(
                            &final_bytes,
                            &cfg.seed,
                            &cfg.namespace,
                        )?;
                        (
                            Some(sig_text.into_bytes()),
                            Some(format!("{filename}.sig")),
                            Some("sshsig".to_string()),
                            Some(fp),
                        )
                    }
                    DistributionSignatureFormat::OpenPgpDetached => {
                        let (sig_text, fp) =
                            crate::detached_sig::sign_openpgp_ed25519_detached(
                                &final_bytes,
                                &cfg.seed,
                                cfg.created_unix,
                            )?;
                        (
                            Some(sig_text.into_bytes()),
                            Some(format!("{filename}.asc")),
                            Some("openpgp_detached".to_string()),
                            Some(fp),
                        )
                    }
                    DistributionSignatureFormat::MlDsa65Detached => {
                        let (sig_text, fp) = crate::detached_sig::sign_mldsa65_detached(
                            &final_bytes,
                            &cfg.seed,
                            &cfg.namespace,
                        )?;
                        (
                            Some(sig_text.into_bytes()),
                            Some(format!("{filename}.mldsa.sig")),
                            Some("mldsa65_detached".to_string()),
                            Some(fp),
                        )
                    }
                    DistributionSignatureFormat::SlhDsaSha2_128fDetached => {
                        let (sig_text, fp) =
                            crate::detached_sig::sign_slhdsa_sha2_128f_detached(
                                &final_bytes,
                                &cfg.seed,
                                &cfg.namespace,
                            )?;
                        (
                            Some(sig_text.into_bytes()),
                            Some(format!("{filename}.slhdsa.sig")),
                            Some("slhdsa_sha2_128f_detached".to_string()),
                            Some(fp),
                        )
                    }
                    DistributionSignatureFormat::FnDsa512Detached => {
                        let (sig_text, fp) =
                            crate::detached_sig::sign_fndsa512_detached(
                                &final_bytes,
                                &cfg.seed,
                                &cfg.namespace,
                            )?;
                        (
                            Some(sig_text.into_bytes()),
                            Some(format!("{filename}.fndsa.sig")),
                            Some("fndsa512_detached".to_string()),
                            Some(fp),
                        )
                    }
                }
            } else {
                (None, None, None, None)
            };

        let sha256 = sha256_hex(&final_bytes);
        let entry = DistributionManifestEntry {
            recipient_id: recipient.id.clone(),
            display_name: recipient.display_name.clone(),
            recipient_did: recipient.recipient_did.clone(),
            distribution_scope: resolved_scope,
            distribution_id: dist_id,
            filename,
            bytes: final_bytes.len(),
            sha256,
            encryption,
            watermark_applied,
            watermark_text,
            classification_label_applied,
            signature_filename,
            signature_format,
            signature_fingerprint,
            note,
        };
        entries.push(entry.clone());
        artifacts.push(DistributedArtifact {
            manifest_entry: entry,
            bytes: final_bytes,
            password,
            signature_bytes,
        });
    }

    let mut policy_warnings = Vec::new();
    if require_encryption && !opts.encrypt {
        policy_warnings.push(
            "Classification tag policy requires encryption (require_encryption=true), but encrypt=false was requested."
                .to_string(),
        );
    }
    if recommend_signature && active_signing.is_none() {
        policy_warnings.push(
            "Classification tag policy recommends a tamper-evident digital signature or timestamp (e.g. app_apply_detached_signature)."
                .to_string(),
        );
    }

    let manifest = DistributionManifest {
        schema: "sorane.docs.distribution_manifest.v1".to_string(),
        source_filename: source_filename.to_string(),
        source_sha256,
        format,
        sanitized: opts.sanitize,
        distribution_purpose: opts.distribution_purpose.clone(),
        sensitivity_label: effective_batch_label,
        signing_public_key,
        signing_fingerprint,
        policy_warnings,
        ooxml_risks,
        pdf_risks,
        entries,
    };

    Ok(DistributionBatch {
        manifest,
        artifacts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lcg_random(seed: u64) -> impl FnMut(&mut [u8]) {
        let mut state = seed;
        move |buf: &mut [u8]| {
            for b in buf.iter_mut() {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                *b = (state >> 56) as u8;
            }
        }
    }

    fn minimal_pdf() -> Vec<u8> {
        let content = b"BT /F1 12 Tf 72 720 Td (RFP Confidential Draft) Tj ET";
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.7\n");
        let mut offsets = Vec::new();
        let objs: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_vec(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
            format!(
                "<< /Length {} >>\nstream\n{}\nendstream",
                content.len(),
                std::str::from_utf8(content).unwrap()
            )
            .into_bytes(),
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
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objs.len() + 1
            )
            .as_bytes(),
        );
        pdf
    }

    #[test]
    fn prepares_distinct_watermarked_and_encrypted_pdf_copies_per_recipient() {
        let mut rng = lcg_random(0xCAFE_1234);
        let recipients = vec![
            RecipientSpec {
                id: "alpha".to_string(),
                display_name: "Alpha Corp".to_string(),
                recipient_did: Some("did:key:z6MkAlpha".to_string()),
                alias: None,
                public_keys: Vec::new(),
                distribution_scope: None,
            },
            RecipientSpec {
                id: "beta".to_string(),
                display_name: "Beta Inc".to_string(),
                recipient_did: Some("did:key:z6MkBeta".to_string()),
                alias: None,
                public_keys: Vec::new(),
                distribution_scope: None,
            },
        ];
        let opts = DistributionOptions {
            timestamp_label: "2026-12-06".to_string(),
            ..Default::default()
        };
        let batch = prepare_distribution_packages(&minimal_pdf(), "rfp.pdf", &recipients, &opts, &mut rng)
            .expect("batch");

        assert_eq!(batch.artifacts.len(), 2);
        assert_eq!(batch.manifest.entries.len(), 2);
        // Distinct distribution IDs, distinct passwords, distinct ciphertexts!
        let a = &batch.artifacts[0];
        let b = &batch.artifacts[1];
        assert_ne!(a.manifest_entry.distribution_id, b.manifest_entry.distribution_id);
        assert_ne!(a.password, b.password);
        assert_ne!(a.manifest_entry.sha256, b.manifest_entry.sha256);
        assert!(a.manifest_entry.watermark_applied);
        assert!(b.manifest_entry.watermark_applied);

        // Manifest JSON must NEVER contain any recipient's password.
        let manifest_json = serde_json::to_string(&batch.manifest).unwrap();
        assert!(!manifest_json.contains(a.password.as_deref().unwrap()));
        assert!(!manifest_json.contains(b.password.as_deref().unwrap()));

        // Each PDF opens ONLY with its own password, not the other recipient's!
        let pw_a = a.password.as_deref().unwrap();
        let pw_b = b.password.as_deref().unwrap();
        assert!(PdfContainer::from_bytes_with_password(a.bytes.clone(), pw_a).is_ok());
        assert!(PdfContainer::from_bytes_with_password(a.bytes.clone(), pw_b).is_err());
        assert!(PdfContainer::from_bytes_with_password(b.bytes.clone(), pw_b).is_ok());
    }

    #[test]
    fn prepares_watermarked_and_encrypted_docx_copies_per_recipient() {
        let mut rng = lcg_random(0xBEEF_5678);
        let blank_docx = crate::blank_file(crate::Kind::Document).unwrap();
        let recipients = vec![RecipientSpec {
            id: "auditor".to_string(),
            display_name: "Audit Firm".to_string(),
            recipient_did: None,
            alias: Some("audit@example.com".to_string()),
            public_keys: Vec::new(),
            distribution_scope: Some("Audit Firm 担当者限り".to_string()),
        }];
        let batch = prepare_distribution_packages(
            &blank_docx,
            "memo.docx",
            &recipients,
            &DistributionOptions {
                timestamp_label: "2026-12-06".to_string(),
                sensitivity: Some("社外秘".to_string()),
                distribution_purpose: Some("外部監査提出用".to_string()),
                ..Default::default()
            },
            &mut rng,
        )
        .expect("docx batch");

        let art = &batch.artifacts[0];
        assert!(art.manifest_entry.watermark_applied);
        assert!(art.manifest_entry.classification_label_applied);
        assert_eq!(art.manifest_entry.distribution_scope.as_deref(), Some("Audit Firm 担当者限り"));
        assert_eq!(batch.manifest.distribution_purpose.as_deref(), Some("外部監査提出用"));
        assert_eq!(art.manifest_entry.encryption.as_deref(), Some("OOXML-Agile-AES-256"));
        let pw = art.password.as_deref().unwrap();
        let decrypted = crate::decrypt(&art.bytes, pw).expect("decrypt agile docx");
        let label = crate::sensitivity::inspect_ooxml_sensitivity(&decrypted)
            .unwrap()
            .expect("embedded classification metadata");
        assert_eq!(label.display_name, "社外秘");
        assert_eq!(label.distribution_scope.as_deref(), Some("Audit Firm 担当者限り"));
        assert_eq!(label.distribution_purpose.as_deref(), Some("外部監査提出用"));
        let reopened = crate::open(decrypted).expect("open decrypted docx");
        let wm = reopened
            .presentation
            .flow
            .as_ref()
            .and_then(|f| f.watermark.as_ref())
            .expect("docx watermark preserved");
        assert!(wm.text.contains("Audit Firm"));
        assert!(wm.text.contains(&art.manifest_entry.distribution_id));
    }

    #[test]
    fn prepares_markdown_copies_with_age_public_key_and_openpgp_v6_fallback() {
        let mut rng = lcg_random(0xABCD_EF01);
        let alice_id = crate::age_crypto::generate_age_identity(&mut rng);
        let md = b"---\nsensitivity: \xE7\xA4\xBE\xE5\xA4\x96\xE7\xA7\x98\n---\n\n# Architecture Plan\n";
        let recipients = vec![
            RecipientSpec {
                id: "alice".to_string(),
                display_name: "Alice".to_string(),
                recipient_did: None,
                alias: None,
                public_keys: vec![alice_id.public_key.clone()],
                distribution_scope: None,
            },
            RecipientSpec {
                id: "bob".to_string(),
                display_name: "Bob".to_string(),
                recipient_did: None,
                alias: None,
                public_keys: Vec::new(),
                distribution_scope: None,
            },
        ];

        let batch = prepare_distribution_packages(
            md,
            "plan.md",
            &recipients,
            &DistributionOptions::default(),
            &mut rng,
        )
        .expect("markdown batch");

        assert_eq!(batch.artifacts.len(), 2);
        // Alice got passwordless age public-key encryption.
        let a = &batch.artifacts[0];
        assert!(a.manifest_entry.filename.ends_with(".md.age"));
        assert_eq!(a.manifest_entry.encryption.as_deref(), Some("age-v1-public-key"));
        assert!(a.password.is_none());
        assert_eq!(
            crate::age_crypto::decrypt_age(&a.bytes, &alice_id.secret_key).unwrap(),
            md
        );

        // Bob got OpenPGP v6 AES-256-GCM password encryption.
        let b = &batch.artifacts[1];
        assert!(b.manifest_entry.filename.ends_with(".md.gpg"));
        assert_eq!(
            b.manifest_entry.encryption.as_deref(),
            Some("OpenPGP-v6-AES-256-GCM")
        );
        let bob_pw = b.password.as_deref().unwrap();
        let (pt, _) = crate::openpgp_sym::decrypt_openpgp_v6_password(&b.bytes, bob_pw).unwrap();
        assert_eq!(pt, md);
    }

    #[test]
    fn enforce_policy_blocks_unencrypted_nco_c2_distribution() {
        let mut rng = lcg_random(0x1122_3344);
        let recipients = vec![RecipientSpec {
            id: "partner".to_string(),
            display_name: "Partner".to_string(),
            recipient_did: None,
            alias: None,
            public_keys: Vec::new(),
            distribution_scope: None,
        }];
        let opts = DistributionOptions {
            encrypt: false,
            enforce_policy: true,
            classification_profile: Some("nco-gov".to_string()),
            classification_tags: vec!["機密性2".to_string()],
            ..Default::default()
        };
        let err = prepare_distribution_packages(
            &minimal_pdf(),
            "notice.pdf",
            &recipients,
            &opts,
            &mut rng,
        )
        .err()
        .expect("enforce_policy must reject unencrypted 機密性2");
        assert!(
            err.contains("require_encryption=true"),
            "unexpected error: {err}"
        );

        // When enforce_policy=false, it succeeds with a manifest policy_warning instead.
        let relaxed = DistributionOptions {
            enforce_policy: false,
            ..opts
        };
        let batch = prepare_distribution_packages(
            &minimal_pdf(),
            "notice.pdf",
            &recipients,
            &relaxed,
            &mut rng,
        )
        .expect("relaxed batch succeeds with warning");
        assert!(
            batch
                .manifest
                .policy_warnings
                .iter()
                .any(|w| w.contains("require_encryption=true"))
        );
    }

    #[test]
    fn auto_signs_when_nco_integrity2_recommends_signature() {
        let mut rng = lcg_random(0x5566_7788);
        let recipients = vec![RecipientSpec {
            id: "agency".to_string(),
            display_name: "Agency".to_string(),
            recipient_did: None,
            alias: None,
            public_keys: Vec::new(),
            distribution_scope: None,
        }];
        let signing_cfg = DistributionSigningConfig {
            format: DistributionSignatureFormat::Sshsig,
            seed: [0x42u8; 32],
            signer_label: "dist-signer@example.go.jp".to_string(),
            namespace: "file".to_string(),
            created_unix: 1_765_000_000,
            only_when_recommended: true,
        };

        // 1. Only 機密性1 (recommend_signature=false) with only_when_recommended=true -> NOT signed.
        let c1_batch = prepare_distribution_packages(
            &minimal_pdf(),
            "public.pdf",
            &recipients,
            &DistributionOptions {
                encrypt: false,
                classification_profile: Some("nco-gov".to_string()),
                classification_tags: vec!["機密性1".to_string()],
                signing: Some(signing_cfg.clone()),
                ..Default::default()
            },
            &mut rng,
        )
        .expect("c1 batch");
        assert!(c1_batch.manifest.signing_public_key.is_none());
        assert!(c1_batch.artifacts[0].signature_bytes.is_none());

        // 2. 機密性2 + 完全性2 (recommend_signature=true) -> auto-signed with SSHSIG & warning suppressed.
        let i2_batch = prepare_distribution_packages(
            &minimal_pdf(),
            "official.pdf",
            &recipients,
            &DistributionOptions {
                encrypt: true,
                enforce_policy: true,
                classification_profile: Some("nco-gov".to_string()),
                classification_tags: vec!["機密性2".to_string(), "完全性2".to_string()],
                signing: Some(signing_cfg),
                ..Default::default()
            },
            &mut rng,
        )
        .expect("i2 batch");

        let pk = i2_batch
            .manifest
            .signing_public_key
            .as_deref()
            .expect("public key recorded on manifest");
        assert!(i2_batch.manifest.signing_fingerprint.is_some());
        assert!(
            !i2_batch
                .manifest
                .policy_warnings
                .iter()
                .any(|w| w.contains("tamper-evident")),
            "signature recommendation warning should be cleared once signed"
        );
        let art = &i2_batch.artifacts[0];
        let sig_bytes = art
            .signature_bytes
            .as_deref()
            .expect("detached .sig bytes produced");
        assert!(
            art.manifest_entry
                .signature_filename
                .as_deref()
                .is_some_and(|f| f.ends_with(".pdf.sig"))
        );
        assert_eq!(art.manifest_entry.signature_format.as_deref(), Some("sshsig"));
        let verification = crate::detached_sig::verify_detached_signature(
            &art.bytes,
            sig_bytes,
            Some(pk.as_bytes()),
            Some("file"),
        );
        assert!(
            verification.verified && verification.crypto_valid,
            "SSHSIG sidecar must verify against encrypted artifact: {verification:?}"
        );
    }

    #[test]
    fn pqc_age_hybrid_and_detached_mldsa_slhdsa_distribution_roundtrips() {
        let mut rng = lcg_random(0x2026_D157);
        let pq_id = crate::age_crypto::generate_age_pq_identity(&mut rng);
        let recipients = vec![RecipientSpec {
            id: "pq-partner".to_string(),
            display_name: "PQ Partner".to_string(),
            recipient_did: None,
            alias: None,
            public_keys: vec![pq_id.public_key.clone()],
            distribution_scope: None,
        }];

        for (fmt, expected_fmt_str, expected_suffix) in [
            (
                DistributionSignatureFormat::MlDsa65Detached,
                "mldsa65_detached",
                ".age.mldsa.sig",
            ),
            (
                DistributionSignatureFormat::SlhDsaSha2_128fDetached,
                "slhdsa_sha2_128f_detached",
                ".age.slhdsa.sig",
            ),
            (
                DistributionSignatureFormat::FnDsa512Detached,
                "fndsa512_detached",
                ".age.fndsa.sig",
            ),
        ] {
            let opts = DistributionOptions {
                sanitize: false,
                watermark: false,
                encrypt: true,
                signing: Some(DistributionSigningConfig {
                    format: fmt,
                    seed: [0x55u8; 32],
                    signer_label: "Sorane PQC Issuer".to_string(),
                    namespace: "file".to_string(),
                    created_unix: 1_700_000_000,
                    only_when_recommended: false,
                }),
                ..Default::default()
            };
            let batch = prepare_distribution_packages(
                b"Confidential PQC distributed markdown",
                "plan.md",
                &recipients,
                &opts,
                &mut rng,
            )
            .unwrap();
            let art = &batch.artifacts[0];
            assert_eq!(
                art.manifest_entry.encryption.as_deref(),
                Some("age-v1-mlkem768x25519")
            );
            assert_eq!(
                art.manifest_entry.signature_format.as_deref(),
                Some(expected_fmt_str)
            );
            assert!(
                art.manifest_entry
                    .signature_filename
                    .as_deref()
                    .is_some_and(|f| f.ends_with(expected_suffix))
            );
            let decrypted = crate::age_crypto::decrypt_age(&art.bytes, &pq_id.secret_key).unwrap();
            assert_eq!(decrypted, b"Confidential PQC distributed markdown");

            let pk = batch.manifest.signing_public_key.as_deref().unwrap();
            let sig = art.signature_bytes.as_deref().unwrap();
            let ver = crate::detached_sig::verify_detached_signature(
                &art.bytes,
                sig,
                Some(pk.as_bytes()),
                Some("file"),
            );
            assert!(ver.verified && ver.crypto_valid, "failed for {expected_fmt_str}: {ver:?}");
        }
    }
}
