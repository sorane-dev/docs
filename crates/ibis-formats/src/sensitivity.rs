// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Document sensitivity label detection (Microsoft Purview / MIP unencrypted
//! OOXML labels, custom properties, Markdown frontmatter, PDF metadata) and
//! shared AI / export DLP guard policy evaluation.

use std::collections::BTreeMap;

use ibis_ooxml::package::Package;
use ibis_pdf::{CosObj, PdfContainer};
use serde::{Deserialize, Serialize};

/// Ordered confidentiality / sensitivity classification levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensitivityLevel {
    Public,
    Internal,
    Confidential,
    Restricted,
}

impl SensitivityLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Internal => "internal",
            Self::Confidential => "confidential",
            Self::Restricted => "restricted",
        }
    }

    pub fn requires_dlp_guard(self) -> bool {
        matches!(self, Self::Confidential | Self::Restricted)
    }
}

/// Where a sensitivity label was extracted from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensitivityLabelSource {
    MicrosoftPurview,
    CustomProperty,
    MarkdownFrontmatter,
    PdfMetadata,
}

/// Detected sensitivity label metadata on a document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SensitivityLabel {
    pub level: SensitivityLevel,
    pub display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set_date: Option<String>,
    pub source: SensitivityLabelSource,
}

impl SensitivityLabel {
    pub fn requires_dlp_guard(&self) -> bool {
        self.level.requires_dlp_guard()
    }
}

/// Reason why automatic external AI transmission is blocked by DLP policy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum AiDlpReason {
    PasswordProtected,
    SensitivityLabel {
        level: SensitivityLevel,
        display_name: String,
    },
    PasswordAndSensitivity {
        level: SensitivityLevel,
        display_name: String,
    },
}

/// Result of evaluating whether a document may be sent to an external AI assistant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AiDlpVerdict {
    Allowed,
    Blocked(AiDlpReason),
}

impl AiDlpVerdict {
    pub fn is_blocked(&self) -> bool {
        matches!(self, Self::Blocked(_))
    }
}

/// Shared DLP decision function used by desktop shell, web, and doc-service.
///
/// By default, password-protected documents and documents carrying a
/// `Confidential` or `Restricted` sensitivity label are blocked from being
/// dispatched to external AI models until the user explicitly enables a
/// per-document session override.
pub fn evaluate_ai_dlp(
    is_password_protected: bool,
    label: Option<&SensitivityLabel>,
    allow_override: bool,
) -> AiDlpVerdict {
    if allow_override {
        return AiDlpVerdict::Allowed;
    }
    let sensitive = label.filter(|l| l.requires_dlp_guard());
    match (is_password_protected, sensitive) {
        (false, None) => AiDlpVerdict::Allowed,
        (true, None) => AiDlpVerdict::Blocked(AiDlpReason::PasswordProtected),
        (false, Some(l)) => AiDlpVerdict::Blocked(AiDlpReason::SensitivityLabel {
            level: l.level,
            display_name: l.display_name.clone(),
        }),
        (true, Some(l)) => AiDlpVerdict::Blocked(AiDlpReason::PasswordAndSensitivity {
            level: l.level,
            display_name: l.display_name.clone(),
        }),
    }
}

/// Classify a human-readable label string (English or Japanese) into a [`SensitivityLevel`].
pub fn classify_label_name(name: &str) -> SensitivityLevel {
    let trimmed = name.trim();
    let lower = trimmed.to_ascii_lowercase();

    // Restricted / Highly Confidential (check before Confidential since "highly confidential" contains "confidential").
    if lower.contains("highly confidential")
        || lower.contains("top secret")
        || lower.contains("strictly confidential")
        || lower.contains("restricted")
        || lower.contains("secret")
        || trimmed.contains("極秘")
        || trimmed.contains("厳秘")
        || trimmed.contains("機密")
        || trimmed == "秘"
    {
        return SensitivityLevel::Restricted;
    }

    // Confidential
    if lower.contains("confidential")
        || lower.contains("private")
        || lower.contains("sensitive")
        || trimmed.contains("社外秘")
        || trimmed.contains("関係者限り")
        || trimmed.contains("取扱注意")
        || trimmed.contains("部外秘")
    {
        return SensitivityLevel::Confidential;
    }

    // Internal
    if lower.contains("internal")
        || lower.contains("general")
        || lower.contains("company")
        || trimmed.contains("社内")
        || trimmed.contains("庁内")
        || trimmed.contains("組織内")
    {
        return SensitivityLevel::Internal;
    }

    // Public
    if lower.contains("public")
        || lower.contains("non-business")
        || trimmed.contains("公開")
    {
        return SensitivityLevel::Public;
    }

    // Unknown custom labels default conservatively to Internal unless clearly marked.
    SensitivityLevel::Internal
}

/// Inspect an unencrypted OOXML package (`.docx`, `.xlsx`, `.pptx`) for
/// Microsoft Purview (`MSIP_Label_*`) or generic custom sensitivity labels.
pub fn inspect_ooxml_sensitivity(bytes: &[u8]) -> Result<Option<SensitivityLabel>, String> {
    let pkg = Package::open(bytes.to_vec()).map_err(|e| e.to_string())?;
    inspect_ooxml_package_sensitivity(&pkg)
}

/// Inspect an already-opened OOXML [`Package`] for sensitivity labels.
pub fn inspect_ooxml_package_sensitivity(pkg: &Package) -> Result<Option<SensitivityLabel>, String> {
    if pkg.contains("docProps/custom.xml")
        && let Ok(doc) = pkg.xml("docProps/custom.xml")
        && let Some(root) = doc.root_element()
    {
        let mut props: BTreeMap<String, String> = BTreeMap::new();
        for prop in doc.children_named(root, "property") {
            if let Some(name) = doc.attr(prop, "name") {
                let value = doc.text(prop).trim().to_string();
                if !value.is_empty() {
                    props.insert(name.to_string(), value);
                }
            }
        }
        if let Some(label) = extract_from_property_map(&props, SensitivityLabelSource::MicrosoftPurview, SensitivityLabelSource::CustomProperty) {
            return Ok(Some(label));
        }
    }

    // Fallback: check docProps/core.xml <cp:category> for explicit confidentiality terms.
    if pkg.contains("docProps/core.xml")
        && let Ok(doc) = pkg.xml("docProps/core.xml")
        && let Some(root) = doc.root_element()
        && let Some(cat_node) = doc.children_named(root, "category").next()
    {
        let cat = doc.text(cat_node).trim().to_string();
        if !cat.is_empty() && is_explicit_classification_text(&cat) {
            return Ok(Some(SensitivityLabel {
                level: classify_label_name(&cat),
                display_name: cat,
                label_id: None,
                site_id: None,
                set_date: None,
                source: SensitivityLabelSource::CustomProperty,
            }));
        }
    }

    Ok(None)
}

fn is_explicit_classification_text(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower.contains("confidential")
        || lower.contains("restricted")
        || lower.contains("secret")
        || lower.contains("internal")
        || s.contains("社外秘")
        || s.contains("極秘")
        || s.contains("厳秘")
        || s.contains("機密")
        || s.contains("関係者限り")
        || s.contains("部外秘")
        || s.contains("社内限り")
}

#[derive(Default)]
struct PurviewAccumulator {
    enabled: Option<bool>,
    name: Option<String>,
    site_id: Option<String>,
    set_date: Option<String>,
}

fn extract_from_property_map(
    props: &BTreeMap<String, String>,
    purview_source: SensitivityLabelSource,
    custom_source: SensitivityLabelSource,
) -> Option<SensitivityLabel> {
    // 1. Parse Microsoft Purview / MIP labels: `MSIP_Label_<guid>_<Field>`
    let mut purview_by_guid: BTreeMap<String, PurviewAccumulator> = BTreeMap::new();
    for (k, v) in props {
        if let Some(rest) = k.strip_prefix("MSIP_Label_")
            && let Some((guid, field)) = rest.rsplit_once('_')
            && !guid.is_empty()
        {
            let entry = purview_by_guid.entry(guid.to_string()).or_default();
            match field {
                "Enabled" => entry.enabled = Some(v.eq_ignore_ascii_case("true")),
                "Name" => entry.name = Some(v.clone()),
                "SiteId" => entry.site_id = Some(v.clone()),
                "SetDate" => entry.set_date = Some(v.clone()),
                _ => {}
            }
        }
    }

    // Pick highest-sensitivity enabled Purview label.
    let mut best_purview: Option<SensitivityLabel> = None;
    for (guid, acc) in purview_by_guid {
        if acc.enabled == Some(false) {
            continue;
        }
        let Some(name) = acc.name else { continue };
        let candidate = SensitivityLabel {
            level: classify_label_name(&name),
            display_name: name,
            label_id: Some(guid),
            site_id: acc.site_id,
            set_date: acc.set_date,
            source: purview_source,
        };
        if best_purview.as_ref().is_none_or(|b| candidate.level > b.level) {
            best_purview = Some(candidate);
        }
    }
    if best_purview.is_some() {
        return best_purview;
    }

    // 2. Generic custom properties (case-insensitive English + Japanese keys).
    for (k, v) in props {
        let kl = k.trim().to_ascii_lowercase();
        let is_label_key = matches!(
            kl.as_str(),
            "sensitivity" | "confidentiality" | "classification" | "security_classification" | "securityclassification"
        ) || matches!(k.trim(), "機密区分" | "秘密度" | "機密レベル" | "分類");
        if is_label_key && !v.trim().is_empty() {
            return Some(SensitivityLabel {
                level: classify_label_name(v),
                display_name: v.trim().to_string(),
                label_id: None,
                site_id: None,
                set_date: None,
                source: custom_source,
            });
        }
    }

    None
}

/// Inspect Markdown YAML frontmatter (`--- ... ---`) for sensitivity classification keys.
pub fn inspect_markdown_sensitivity(text: &str) -> Option<SensitivityLabel> {
    let trimmed = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rest = trimmed
        .strip_prefix("---\n")
        .or_else(|| trimmed.strip_prefix("---\r\n"))?;
    let mut props = BTreeMap::new();
    for line in rest.lines() {
        let line_trimmed = line.trim();
        if line_trimmed == "---" || line_trimmed == "..." {
            break;
        }
        if let Some((k, v)) = line_trimmed.split_once(':') {
            let key = k.trim();
            let val = v.trim().trim_matches(['"', '\'']).trim();
            if !key.is_empty() && !val.is_empty() {
                props.insert(key.to_string(), val.to_string());
            }
        }
    }
    extract_from_property_map(
        &props,
        SensitivityLabelSource::MarkdownFrontmatter,
        SensitivityLabelSource::MarkdownFrontmatter,
    )
}

/// Inspect a PDF's `/Info` dictionary and unencrypted XMP `/Metadata` stream for
/// Microsoft Purview or custom sensitivity labels.
pub fn inspect_pdf_sensitivity(bytes: &[u8]) -> Result<Option<SensitivityLabel>, String> {
    let mut container = PdfContainer::from_bytes(bytes.to_vec()).map_err(|e| e.to_string())?;
    let latest = container.revisions()[container.latest_revision_index()].trailer.clone();
    let mut props = BTreeMap::new();

    if let Some(info_ref) = latest.get(b"Info").cloned()
        && let Ok(info_obj) = container.deref(&info_ref)
        && let Some(info_dict) = info_obj.as_dict()
    {
        for (k, v) in info_dict.entries() {
            if let CosObj::Str(s) = v {
                let key = String::from_utf8_lossy(k).into_owned();
                let val = decode_pdf_text_string(s.as_bytes());
                if !val.trim().is_empty() {
                    props.insert(key, val.trim().to_string());
                }
            }
        }
    }

    if let Some(label) = extract_from_property_map(
        &props,
        SensitivityLabelSource::MicrosoftPurview,
        SensitivityLabelSource::PdfMetadata,
    ) {
        return Ok(Some(label));
    }

    // Fallback: inspect PDF /Info Keywords or Subject for explicit classification tags.
    for key in ["Keywords", "Subject"] {
        if let Some(val) = props.get(key)
            && is_explicit_classification_text(val)
        {
            return Ok(Some(SensitivityLabel {
                level: classify_label_name(val),
                display_name: val.clone(),
                label_id: None,
                site_id: None,
                set_date: None,
                source: SensitivityLabelSource::PdfMetadata,
            }));
        }
    }

    // Fallback: inspect XMP /Metadata stream on /Root for MSIP_Label_* attributes/elements.
    if let Some(root_ref) = latest.get(b"Root").cloned()
        && let Ok(root_obj) = container.deref(&root_ref)
        && let Some(root_dict) = root_obj.as_dict()
        && let Some(meta_ref) = root_dict.get(b"Metadata").cloned()
        && let Ok(CosObj::Stream { dict, data }) = container.deref(&meta_ref)
        && let Ok(raw_xmp) = container.decode_stream(&dict, &data)
    {
        let xmp_str = String::from_utf8_lossy(&raw_xmp);
        if let Some(label) = inspect_xmp_sensitivity(&xmp_str) {
            return Ok(Some(label));
        }
    }

    Ok(None)
}

fn inspect_xmp_sensitivity(xmp: &str) -> Option<SensitivityLabel> {
    let doc = roxmltree::Document::parse(xmp).ok()?;
    let mut props = BTreeMap::new();
    for node in doc.descendants() {
        if !node.is_element() {
            continue;
        }
        let local = node.tag_name().name();
        if local.starts_with("MSIP_Label_")
            && let Some(text) = node.text()
            && !text.trim().is_empty()
        {
            props.insert(local.to_string(), text.trim().to_string());
        }
        for attr in node.attributes() {
            if attr.name().starts_with("MSIP_Label_") && !attr.value().trim().is_empty() {
                props.insert(attr.name().to_string(), attr.value().trim().to_string());
            }
        }
    }
    extract_from_property_map(
        &props,
        SensitivityLabelSource::MicrosoftPurview,
        SensitivityLabelSource::PdfMetadata,
    )
}

fn decode_pdf_text_string(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(rest).into_owned()
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Best-effort sensitivity label detector for arbitrary document bytes (OOXML, PDF, or Markdown).
pub fn inspect_bytes_sensitivity(bytes: &[u8], filename: Option<&str>) -> Option<SensitivityLabel> {
    if bytes.starts_with(b"PK\x03\x04") {
        return inspect_ooxml_sensitivity(bytes).ok().flatten();
    }
    if bytes.starts_with(b"%PDF-") {
        return inspect_pdf_sensitivity(bytes).ok().flatten();
    }
    let is_markdown = filename.is_some_and(|n| {
        let lower = n.to_ascii_lowercase();
        lower.ends_with(".md") || lower.ends_with(".markdown")
    });
    if (is_markdown || bytes.starts_with(b"---\n") || bytes.starts_with(b"---\r\n"))
        && let Ok(text) = std::str::from_utf8(bytes)
    {
        return inspect_markdown_sensitivity(text);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_ooxml::zip::{EntryMeta, Writer};

    fn ooxml_with_custom_xml(custom_xml: &str) -> Vec<u8> {
        let mut w = Writer::new();
        w.add(
            "[Content_Types].xml",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="xml" ContentType="application/xml"/>
</Types>"#,
        )
        .unwrap();
        w.add("word/document.xml", EntryMeta::new(), b"<document/>").unwrap();
        w.add("docProps/custom.xml", EntryMeta::new(), custom_xml.as_bytes()).unwrap();
        w.finish().unwrap()
    }

    #[test]
    fn parses_microsoft_purview_msip_label_from_ooxml() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"
            xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes">
  <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="2" name="MSIP_Label_11111111-2222-3333-4444-555555555555_Enabled"><vt:lpwstr>true</vt:lpwstr></property>
  <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="3" name="MSIP_Label_11111111-2222-3333-4444-555555555555_Name"><vt:lpwstr>Highly Confidential \ 社外秘</vt:lpwstr></property>
  <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="4" name="MSIP_Label_11111111-2222-3333-4444-555555555555_SiteId"><vt:lpwstr>aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee</vt:lpwstr></property>
  <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="5" name="MSIP_Label_11111111-2222-3333-4444-555555555555_SetDate"><vt:lpwstr>2026-12-01T00:00:00Z</vt:lpwstr></property>
</Properties>"#;
        let bytes = ooxml_with_custom_xml(xml);
        let label = inspect_ooxml_sensitivity(&bytes).unwrap().expect("label");
        assert_eq!(label.level, SensitivityLevel::Restricted);
        assert_eq!(label.source, SensitivityLabelSource::MicrosoftPurview);
        assert_eq!(label.label_id.as_deref(), Some("11111111-2222-3333-4444-555555555555"));
        assert_eq!(label.site_id.as_deref(), Some("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"));
        assert!(label.requires_dlp_guard());
    }

    #[test]
    fn parses_japanese_custom_property_and_markdown_frontmatter() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"
            xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes">
  <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="2" name="機密区分"><vt:lpwstr>社外秘</vt:lpwstr></property>
</Properties>"#;
        let label = inspect_ooxml_sensitivity(&ooxml_with_custom_xml(xml)).unwrap().unwrap();
        assert_eq!(label.level, SensitivityLevel::Confidential);
        assert_eq!(label.source, SensitivityLabelSource::CustomProperty);

        let md = "---\ntitle: Board Memo\nsensitivity: \"関係者限り\"\n---\n\n# Memo\n";
        let md_label = inspect_markdown_sensitivity(md).unwrap();
        assert_eq!(md_label.level, SensitivityLevel::Confidential);
        assert_eq!(md_label.display_name, "関係者限り");
        assert_eq!(md_label.source, SensitivityLabelSource::MarkdownFrontmatter);
    }

    #[test]
    fn evaluates_ai_dlp_guard_consistently() {
        let confidential = SensitivityLabel {
            level: SensitivityLevel::Confidential,
            display_name: "社外秘".to_string(),
            label_id: None,
            site_id: None,
            set_date: None,
            source: SensitivityLabelSource::CustomProperty,
        };
        let internal = SensitivityLabel {
            level: SensitivityLevel::Internal,
            display_name: "社内限り".to_string(),
            label_id: None,
            site_id: None,
            set_date: None,
            source: SensitivityLabelSource::CustomProperty,
        };

        assert_eq!(evaluate_ai_dlp(false, None, false), AiDlpVerdict::Allowed);
        assert_eq!(evaluate_ai_dlp(false, Some(&internal), false), AiDlpVerdict::Allowed);
        assert!(evaluate_ai_dlp(true, None, false).is_blocked());
        assert!(evaluate_ai_dlp(false, Some(&confidential), false).is_blocked());
        assert_eq!(
            evaluate_ai_dlp(true, Some(&confidential), false),
            AiDlpVerdict::Blocked(AiDlpReason::PasswordAndSensitivity {
                level: SensitivityLevel::Confidential,
                display_name: "社外秘".to_string(),
            })
        );
        // Explicit per-document session override permits dispatch.
        assert_eq!(evaluate_ai_dlp(true, Some(&confidential), true), AiDlpVerdict::Allowed);
    }
}
