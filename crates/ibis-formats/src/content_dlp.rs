// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Pure-Rust Content DLP scanner, deterministic masker, and loopback local-LLM endpoint
//! classifier shared across `ibis-formats`, `ibis-doc-service` (MCP), and `ibis-office-shell`
//! (Desktop and Web/WASM).
//!
//! Security guarantee: findings never echo raw secret material or raw PII; only byte ranges,
//! category/severity labels, and deterministic `[REDACTED:...]` placeholders are stored.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::sanitize::is_valid_mynumber_12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentDlpCategory {
    PrivateKeyPem,
    CloudApiKey,
    JwtToken,
    CredentialAssignment,
    MyNumber,
    CreditCard,
    BankAccount,
    EmailAddress,
    JapanesePhone,
}

impl ContentDlpCategory {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PrivateKeyPem => "private_key_pem",
            Self::CloudApiKey => "cloud_api_key",
            Self::JwtToken => "jwt_token",
            Self::CredentialAssignment => "credential_assignment",
            Self::MyNumber => "my_number",
            Self::CreditCard => "credit_card",
            Self::BankAccount => "bank_account",
            Self::EmailAddress => "email_address",
            Self::JapanesePhone => "japanese_phone",
        }
    }

    pub const fn placeholder(self) -> &'static str {
        match self {
            Self::PrivateKeyPem => "[REDACTED:PRIVATE_KEY]",
            Self::CloudApiKey => "[REDACTED:CLOUD_API_KEY]",
            Self::JwtToken => "[REDACTED:JWT]",
            Self::CredentialAssignment => "[REDACTED:CREDENTIAL]",
            Self::MyNumber => "[REDACTED:MY_NUMBER]",
            Self::CreditCard => "[REDACTED:CREDIT_CARD]",
            Self::BankAccount => "[REDACTED:BANK_ACCOUNT]",
            Self::EmailAddress => "[REDACTED:EMAIL]",
            Self::JapanesePhone => "[REDACTED:PHONE]",
        }
    }

    pub const fn severity(self) -> ContentDlpSeverity {
        match self {
            Self::PrivateKeyPem | Self::CloudApiKey => ContentDlpSeverity::Critical,
            Self::JwtToken | Self::CredentialAssignment | Self::MyNumber | Self::CreditCard => {
                ContentDlpSeverity::High
            }
            Self::BankAccount | Self::EmailAddress | Self::JapanesePhone => {
                ContentDlpSeverity::Medium
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentDlpSeverity {
    Medium,
    High,
    Critical,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentDlpFinding {
    pub category: ContentDlpCategory,
    pub severity: ContentDlpSeverity,
    pub byte_start: usize,
    pub byte_end: usize,
    pub snippet_masked: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentDlpReport {
    pub findings: Vec<ContentDlpFinding>,
    pub counts_by_category: BTreeMap<String, usize>,
    pub has_critical: bool,
    pub has_high: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentDlpMaskResult {
    pub masked_text: String,
    pub report: ContentDlpReport,
    pub masked_count: usize,
}

/// Scan `text` for secret keys, credentials, and personal data without recording raw secrets.
pub fn scan_content_dlp(text: &str) -> ContentDlpReport {
    if text.is_empty() {
        return ContentDlpReport::default();
    }

    let mut candidates: Vec<(ContentDlpCategory, usize, usize)> = Vec::new();
    scan_pem_private_keys(text, &mut candidates);
    scan_cloud_api_keys(text, &mut candidates);
    scan_jwts(text, &mut candidates);
    scan_credential_assignments(text, &mut candidates);
    scan_my_numbers(text, &mut candidates);
    scan_credit_cards(text, &mut candidates);
    scan_japanese_phones(text, &mut candidates);
    scan_emails(text, &mut candidates);
    scan_bank_accounts(text, &mut candidates);

    // Filter invalid spans and ensure char boundaries before resolving overlaps.
    candidates.retain(|&(_, start, end)| {
        start < end && text.is_char_boundary(start) && text.is_char_boundary(end)
    });

    // Prefer higher severity, then longer span, then earlier start.
    candidates.sort_by(|a, b| {
        b.0.severity()
            .cmp(&a.0.severity())
            .then_with(|| (b.2 - b.1).cmp(&(a.2 - a.1)))
            .then_with(|| a.1.cmp(&b.1))
    });

    let mut chosen: Vec<(ContentDlpCategory, usize, usize)> = Vec::new();
    for cand in candidates {
        let overlaps = chosen
            .iter()
            .any(|&(_, s, e)| cand.1 < e && s < cand.2);
        if !overlaps {
            chosen.push(cand);
        }
    }

    chosen.sort_by_key(|c| (c.1, c.2));

    let mut counts_by_category: BTreeMap<String, usize> = BTreeMap::new();
    let mut has_critical = false;
    let mut has_high = false;
    let mut findings = Vec::with_capacity(chosen.len());

    for (category, byte_start, byte_end) in chosen {
        let severity = category.severity();
        if severity == ContentDlpSeverity::Critical {
            has_critical = true;
        }
        if severity >= ContentDlpSeverity::High {
            has_high = true;
        }
        *counts_by_category
            .entry(category.as_str().to_string())
            .or_insert(0) += 1;
        findings.push(ContentDlpFinding {
            category,
            severity,
            byte_start,
            byte_end,
            snippet_masked: category.placeholder().to_string(),
        });
    }

    ContentDlpReport {
        findings,
        counts_by_category,
        has_critical,
        has_high,
    }
}

/// Mask every detected sensitive span in `text` with its deterministic placeholder.
pub fn mask_content_dlp(text: &str) -> ContentDlpMaskResult {
    let report = scan_content_dlp(text);
    if report.findings.is_empty() {
        return ContentDlpMaskResult {
            masked_text: text.to_string(),
            report,
            masked_count: 0,
        };
    }
    let mut masked_text = text.to_string();
    for finding in report.findings.iter().rev() {
        masked_text.replace_range(
            finding.byte_start..finding.byte_end,
            finding.category.placeholder(),
        );
    }
    let masked_count = report.findings.len();
    ContentDlpMaskResult {
        masked_text,
        report,
        masked_count,
    }
}

/// Recursively scan and mask all content strings in a JSON value, skipping structural IDs/hashes.
pub fn mask_json_strings_dlp(value: &mut serde_json::Value) -> usize {
    mask_json_inner(value, None)
}

fn is_safe_metadata_key(key: &str) -> bool {
    matches!(
        key,
        "document_id"
            | "state"
            | "path"
            | "sha256"
            | "file_sha256"
            | "format"
            | "kind"
            | "mime_type"
            | "sensitivity_summary"
    )
}

fn mask_json_inner(value: &mut serde_json::Value, key: Option<&str>) -> usize {
    match value {
        serde_json::Value::String(s) => {
            if key.is_some_and(is_safe_metadata_key) {
                return 0;
            }
            let res = mask_content_dlp(s);
            if res.masked_count > 0 {
                *s = res.masked_text;
            }
            res.masked_count
        }
        serde_json::Value::Array(items) => {
            let mut total = 0;
            for item in items {
                total += mask_json_inner(item, None);
            }
            total
        }
        serde_json::Value::Object(map) => {
            let mut total = 0;
            for (k, v) in map.iter_mut() {
                total += mask_json_inner(v, Some(k.as_str()));
            }
            total
        }
        _ => 0,
    }
}

/// Return `true` ONLY when `base_url` unambiguously addresses the local loopback interface
/// (`localhost`, `*.localhost`, `127.0.0.0/8`, or `::1`).
pub fn is_local_llm_endpoint(base_url: &str) -> bool {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        return false;
    }
    let candidate = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let Ok(parsed) = url::Url::parse(&candidate) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https" | "ws" | "wss") {
        return false;
    }
    match parsed.host() {
        Some(url::Host::Domain(host)) => {
            let lower = host.trim_end_matches('.').to_ascii_lowercase();
            lower == "localhost" || lower.ends_with(".localhost")
        }
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
        None => false,
    }
}

#[inline]
fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[inline]
fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn scan_pem_private_keys(text: &str, out: &mut Vec<(ContentDlpCategory, usize, usize)>) {
    const BEGIN: &[u8] = b"-----BEGIN ";
    const END: &[u8] = b"-----END ";
    const KEY_SUFFIX: &[u8] = b"PRIVATE KEY-----";

    let bytes = text.as_bytes();
    let mut pos = 0usize;
    while let Some(rel) = find_bytes(&bytes[pos..], BEGIN) {
        let start = pos + rel;
        let header_body_start = start + BEGIN.len();
        let line_end = bytes[header_body_start..]
            .iter()
            .position(|&b| b == b'\n' || b == b'\r')
            .map_or(bytes.len(), |off| header_body_start + off);
        let header_slice = &bytes[header_body_start..line_end];
        if let Some(suffix_rel) = find_bytes(header_slice, KEY_SUFFIX) {
            let kind_slice = &header_slice[..suffix_rel];
            if kind_slice
                .iter()
                .all(|&b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b' ')
            {
                let after_header = header_body_start + suffix_rel + KEY_SUFFIX.len();
                let mut end = None;
                let mut search_from = after_header;
                while let Some(end_rel) = find_bytes(&bytes[search_from..], END) {
                    let end_tag_start = search_from + end_rel + END.len();
                    let end_line_end = bytes[end_tag_start..]
                        .iter()
                        .position(|&b| b == b'\n' || b == b'\r')
                        .map_or(bytes.len(), |off| end_tag_start + off);
                    if let Some(end_suf_rel) =
                        find_bytes(&bytes[end_tag_start..end_line_end], KEY_SUFFIX)
                    {
                        end = Some(end_tag_start + end_suf_rel + KEY_SUFFIX.len());
                        break;
                    }
                    search_from = end_tag_start;
                }
                let final_end = end.unwrap_or_else(|| {
                    // Truncated PEM: scan until end of line or end of text.
                    bytes[after_header..]
                        .iter()
                        .position(|&b| b == b'\n' || b == b'\r')
                        .map_or(bytes.len(), |off| after_header + off)
                });
                out.push((ContentDlpCategory::PrivateKeyPem, start, final_end));
                pos = final_end;
                continue;
            }
        }
        pos = header_body_start;
    }
}

fn scan_cloud_api_keys(text: &str, out: &mut Vec<(ContentDlpCategory, usize, usize)>) {
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    while i < n {
        let left_ok = i == 0 || !is_word_byte(bytes[i - 1]);
        if !left_ok {
            i += 1;
            continue;
        }
        let rest = &bytes[i..];
        let matched_end = if rest.starts_with(b"AKIA") || rest.starts_with(b"ASIA") {
            let k = scan_while(bytes, i + 4, |b| b.is_ascii_uppercase() || b.is_ascii_digit());
            (k - (i + 4) == 16 && (k == n || !is_token_byte(bytes[k]))).then_some(k)
        } else if rest.starts_with(b"github_pat_") {
            let k = scan_while(bytes, i + 11, is_word_byte);
            (k - (i + 11) >= 22).then_some(k)
        } else if rest.starts_with(b"ghp_") {
            let k = scan_while(bytes, i + 4, |b| b.is_ascii_alphanumeric());
            (k - (i + 4) >= 36 && (k == n || !is_token_byte(bytes[k]))).then_some(k)
        } else if rest.starts_with(b"sk-ant-") {
            let k = scan_while(bytes, i + 7, is_token_byte);
            (k - (i + 7) >= 20).then_some(k)
        } else if rest.starts_with(b"sk-") {
            let k = scan_while(bytes, i + 3, is_token_byte);
            let payload = &bytes[i + 3..k];
            let has_digit = payload.iter().any(|b| b.is_ascii_digit());
            let has_alpha = payload.iter().any(|b| b.is_ascii_alphabetic());
            (payload.len() >= 20 && has_alpha && (has_digit || payload.len() >= 32)).then_some(k)
        } else if rest.starts_with(b"AIza") {
            let k = scan_while(bytes, i + 4, is_token_byte);
            (k - (i + 4) == 35).then_some(k)
        } else if rest.starts_with(b"xox")
            && rest.len() >= 5
            && matches!(rest[3], b'b' | b'a' | b'p' | b'r' | b's')
            && rest[4] == b'-'
        {
            let k = scan_while(bytes, i + 5, is_token_byte);
            (k - (i + 5) >= 10).then_some(k)
        } else if rest.starts_with(b"glpat-") {
            let k = scan_while(bytes, i + 6, is_token_byte);
            (k - (i + 6) >= 20).then_some(k)
        } else {
            None
        };

        if let Some(end) = matched_end {
            out.push((ContentDlpCategory::CloudApiKey, i, end));
            i = end;
        } else {
            i += 1;
        }
    }
}

fn scan_jwts(text: &str, out: &mut Vec<(ContentDlpCategory, usize, usize)>) {
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    while i + 26 < n {
        if bytes[i..].starts_with(b"eyJ")
            && (i == 0 || !(is_token_byte(bytes[i - 1]) || bytes[i - 1] == b'.'))
        {
            let h_end = scan_while(bytes, i, is_token_byte);
            if h_end - i >= 8 && h_end < n && bytes[h_end] == b'.' {
                let p_start = h_end + 1;
                let p_end = scan_while(bytes, p_start, is_token_byte);
                if p_end - p_start >= 8 && p_end < n && bytes[p_end] == b'.' {
                    let s_start = p_end + 1;
                    let s_end = scan_while(bytes, s_start, is_token_byte);
                    let right_ok =
                        s_end == n || !(is_token_byte(bytes[s_end]) || bytes[s_end] == b'.');
                    if s_end - s_start >= 8 && right_ok {
                        out.push((ContentDlpCategory::JwtToken, i, s_end));
                        i = s_end;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
}

fn is_placeholder_secret(val: &str) -> bool {
    let trimmed = val.trim();
    trimmed.len() < 8
        || trimmed.contains("***")
        || trimmed.contains("...")
        || trimmed.starts_with('<')
        || trimmed.starts_with("${")
        || trimmed.starts_with("[REDACTED")
        || matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "changeme" | "password" | "placeholder" | "example" | "your_api_key" | "xxxxxxxx"
        )
}

fn scan_credential_assignments(text: &str, out: &mut Vec<(ContentDlpCategory, usize, usize)>) {
    const KEYS: &[&[u8]] = &[
        b"client_secret",
        b"access_token",
        b"private_key",
        b"password",
        b"api_key",
        b"apikey",
        b"passwd",
        b"secret",
        b"bearer",
    ];
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    while i < n {
        if !text.is_char_boundary(i) {
            i += 1;
            continue;
        }
        let left_ok = i == 0 || !is_word_byte(bytes[i - 1]);
        if !left_ok {
            i += 1;
            continue;
        }
        let mut matched: Option<&[u8]> = None;
        for &kw in KEYS {
            if bytes.len() - i >= kw.len()
                && bytes[i..i + kw.len()].eq_ignore_ascii_case(kw)
                && (i + kw.len() == n || !is_word_byte(bytes[i + kw.len()]))
            {
                matched = Some(kw);
                break;
            }
        }
        let Some(kw) = matched else {
            i += 1;
            continue;
        };

        let mut p = i + kw.len();
        // Allow closing quote right after key name in inline JSON/config strings like `"api_key": "..."`.
        if p < n && matches!(bytes[p], b'"' | b'\'') {
            p += 1;
        }
        let mut saw_sep = false;
        while p < n && matches!(bytes[p], b' ' | b'\t') {
            p += 1;
        }
        if p < n && matches!(bytes[p], b'=' | b':') {
            saw_sep = true;
            p += 1;
            while p < n && matches!(bytes[p], b' ' | b'\t') {
                p += 1;
            }
        } else if kw == b"bearer" && p > i + kw.len() {
            saw_sep = true;
        }
        if !saw_sep || p >= n {
            i += kw.len();
            continue;
        }

        if matches!(bytes[p], b'"' | b'\'') {
            let quote = bytes[p];
            let val_start = p + 1;
            let mut val_end = val_start;
            while val_end < n
                && bytes[val_end] != quote
                && !matches!(bytes[val_end], b'\n' | b'\r')
            {
                val_end += 1;
            }
            if val_end < n && bytes[val_end] == quote && text.is_char_boundary(val_start) && text.is_char_boundary(val_end) {
                let val_str = &text[val_start..val_end];
                if !val_str.contains(char::is_whitespace) && !is_placeholder_secret(val_str) {
                    out.push((ContentDlpCategory::CredentialAssignment, i, val_end + 1));
                    i = val_end + 1;
                    continue;
                }
            }
        } else {
            let val_start = p;
            let mut val_end = val_start;
            while val_end < n
                && !bytes[val_end].is_ascii_whitespace()
                && !matches!(bytes[val_end], b',' | b';' | b'"' | b'\'' | b')' | b']' | b'}' | b'>' | b'<')
            {
                val_end += 1;
            }
            while val_end > val_start && !text.is_char_boundary(val_end) {
                val_end -= 1;
            }
            if text.is_char_boundary(val_start) && text.is_char_boundary(val_end) {
                let val_str = &text[val_start..val_end];
                if !is_placeholder_secret(val_str) {
                    out.push((ContentDlpCategory::CredentialAssignment, i, val_end));
                    i = val_end;
                    continue;
                }
            }
        }
        i += kw.len();
    }
}

fn is_url_context(bytes: &[u8], start: usize) -> bool {
    let lookback_start = start.saturating_sub(96);
    let prefix = &bytes[lookback_start..start];
    // Walk back to nearest whitespace or delimiter to stay inside the current URL/token.
    let token_start = prefix
        .iter()
        .rposition(|&b| b.is_ascii_whitespace() || matches!(b, b'"' | b'\'' | b'<' | b'('))
        .map_or(0, |idx| idx + 1);
    let tok = &prefix[token_start..];
    tok.starts_with(b"http://")
        || tok.starts_with(b"https://")
        || tok.windows(7).any(|w| w.eq_ignore_ascii_case(b"http://"))
        || tok.windows(8).any(|w| w.eq_ignore_ascii_case(b"https://"))
}

fn scan_my_numbers(text: &str, out: &mut Vec<(ContentDlpCategory, usize, usize)>) {
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    while i < n {
        if !bytes[i].is_ascii_digit() || (i > 0 && bytes[i - 1].is_ascii_digit()) {
            i += 1;
            continue;
        }
        // Check 12 contiguous digits or 4-4-4 grouped with consistent `-` or `' '`.
        let matched = if i + 12 <= n
            && bytes[i..i + 12].iter().all(|b| b.is_ascii_digit())
            && (i + 12 == n || !bytes[i + 12].is_ascii_digit())
        {
            Some((i + 12, std::str::from_utf8(&bytes[i..i + 12]).ok().map(str::to_string)))
        } else if i + 14 <= n
            && matches!(bytes[i + 4], b'-' | b' ')
            && bytes[i + 9] == bytes[i + 4]
            && bytes[i..i + 4].iter().all(|b| b.is_ascii_digit())
            && bytes[i + 5..i + 9].iter().all(|b| b.is_ascii_digit())
            && bytes[i + 10..i + 14].iter().all(|b| b.is_ascii_digit())
            && (i + 14 == n || !bytes[i + 14].is_ascii_digit())
        {
            let mut d = String::with_capacity(12);
            d.push_str(std::str::from_utf8(&bytes[i..i + 4]).unwrap_or(""));
            d.push_str(std::str::from_utf8(&bytes[i + 5..i + 9]).unwrap_or(""));
            d.push_str(std::str::from_utf8(&bytes[i + 10..i + 14]).unwrap_or(""));
            Some((i + 14, Some(d)))
        } else {
            None
        };

        if let Some((end, Some(digits))) = matched {
            let all_equal = digits.as_bytes().windows(2).all(|w| w[0] == w[1]);
            if !all_equal
                && !is_url_context(bytes, i)
                && is_valid_mynumber_12(&digits)
            {
                out.push((ContentDlpCategory::MyNumber, i, end));
                i = end;
                continue;
            }
        }
        i += 1;
    }
}

fn luhn_valid(digits: &[u8]) -> bool {
    let mut sum = 0u32;
    let mut alt = false;
    for &b in digits.iter().rev() {
        let mut d = u32::from(b - b'0');
        if alt {
            d *= 2;
            if d > 9 {
                d -= 9;
            }
        }
        sum += d;
        alt = !alt;
    }
    sum % 10 == 0
}

fn has_valid_card_iin(digits: &[u8]) -> bool {
    if digits.len() < 13 || digits.len() > 19 {
        return false;
    }
    if digits[0] == b'4' {
        return matches!(digits.len(), 13 | 16 | 19);
    }
    if digits.len() == 15 && (digits.starts_with(b"34") || digits.starts_with(b"37")) {
        return true;
    }
    if let Ok(p2) = std::str::from_utf8(&digits[..2])
        && let Ok(n2) = p2.parse::<u32>()
        && (51..=55).contains(&n2)
        && digits.len() == 16
    {
        return true;
    }
    if let Ok(p4) = std::str::from_utf8(&digits[..4])
        && let Ok(n4) = p4.parse::<u32>()
        && ((2221..=2720).contains(&n4) || (3528..=3589).contains(&n4) || n4 == 6011)
        && (16..=19).contains(&digits.len())
    {
        return true;
    }
    if digits.starts_with(b"65") && (16..=19).contains(&digits.len()) {
        return true;
    }
    false
}

fn scan_credit_cards(text: &str, out: &mut Vec<(ContentDlpCategory, usize, usize)>) {
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    while i < n {
        if !bytes[i].is_ascii_digit()
            || (i > 0 && (bytes[i - 1].is_ascii_digit() || bytes[i - 1] == b'.'))
        {
            i += 1;
            continue;
        }
        let mut digits: Vec<u8> = Vec::with_capacity(19);
        let mut j = i;
        let mut last_sep = false;
        while j < n && digits.len() <= 19 {
            if bytes[j].is_ascii_digit() {
                digits.push(bytes[j]);
                last_sep = false;
                j += 1;
            } else if !last_sep
                && matches!(bytes[j], b'-' | b' ')
                && j + 1 < n
                && bytes[j + 1].is_ascii_digit()
            {
                last_sep = true;
                j += 1;
            } else {
                break;
            }
        }
        let right_ok = j == n || !(bytes[j].is_ascii_digit() || bytes[j] == b'.');
        if right_ok
            && (13..=19).contains(&digits.len())
            && !digits.windows(2).all(|w| w[0] == w[1])
            && has_valid_card_iin(&digits)
            && luhn_valid(&digits)
        {
            out.push((ContentDlpCategory::CreditCard, i, j));
            i = j;
            continue;
        }
        i += 1;
    }
}

fn scan_japanese_phones(text: &str, out: &mut Vec<(ContentDlpCategory, usize, usize)>) {
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    while i < n {
        if bytes[i] != b'0'
            || (i > 0 && (bytes[i - 1].is_ascii_digit() || bytes[i - 1] == b'-'))
        {
            i += 1;
            continue;
        }
        // Case A: hyphenated 0X{1,4}-X{1,4}-X{3,4} (10 or 11 total digits)
        let mut end_match = None;
        let p1 = scan_while(bytes, i + 1, |b| b.is_ascii_digit());
        let len1 = p1 - i;
        if (2..=5).contains(&len1)
            && bytes[i + 1] != b'0'
            && p1 < n
            && bytes[p1] == b'-'
        {
            let s2 = p1 + 1;
            let p2 = scan_while(bytes, s2, |b| b.is_ascii_digit());
            let len2 = p2 - s2;
            if (1..=4).contains(&len2) && p2 < n && bytes[p2] == b'-' {
                let s3 = p2 + 1;
                let p3 = scan_while(bytes, s3, |b| b.is_ascii_digit());
                let len3 = p3 - s3;
                let total_digits = len1 + len2 + len3;
                let right_ok = p3 == n || !(bytes[p3].is_ascii_digit() || bytes[p3] == b'-');
                if (3..=4).contains(&len3) && (10..=11).contains(&total_digits) && right_ok {
                    end_match = Some(p3);
                }
            }
        }
        // Case B: contiguous mobile / IP / toll-free
        if end_match.is_none() {
            let p_end = scan_while(bytes, i, |b| b.is_ascii_digit());
            let len = p_end - i;
            let right_ok = p_end == n || !(bytes[p_end].is_ascii_digit() || bytes[p_end] == b'-');
            if right_ok && !is_url_context(bytes, i) {
                let s = &bytes[i..p_end];
                let valid = (len == 11
                    && (s.starts_with(b"090")
                        || s.starts_with(b"080")
                        || s.starts_with(b"070")
                        || s.starts_with(b"050")
                        || s.starts_with(b"0800")))
                    || (len == 10 && s.starts_with(b"0120"));
                if valid {
                    end_match = Some(p_end);
                }
            }
        }
        if let Some(end) = end_match {
            out.push((ContentDlpCategory::JapanesePhone, i, end));
            i = end;
        } else {
            i += 1;
        }
    }
}

fn is_email_local_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-')
}

fn scan_emails(text: &str, out: &mut Vec<(ContentDlpCategory, usize, usize)>) {
    let bytes = text.as_bytes();
    let n = bytes.len();
    for (at_pos, &b) in bytes.iter().enumerate() {
        if b != b'@' || at_pos == 0 || at_pos + 3 >= n {
            continue;
        }
        let mut l_start = at_pos;
        while l_start > 0 && is_email_local_byte(bytes[l_start - 1]) {
            l_start -= 1;
        }
        if l_start == at_pos {
            continue;
        }
        let local = &bytes[l_start..at_pos];
        if local.first() == Some(&b'.')
            || local.last() == Some(&b'.')
            || local.windows(2).any(|w| w == b"..")
        {
            continue;
        }
        let mut d_end = at_pos + 1;
        while d_end < n
            && (bytes[d_end].is_ascii_alphanumeric() || matches!(bytes[d_end], b'.' | b'-'))
        {
            d_end += 1;
        }
        let domain = &bytes[at_pos + 1..d_end];
        if domain.is_empty()
            || domain.first() == Some(&b'.')
            || domain.last() == Some(&b'.')
            || !domain.contains(&b'.')
            || domain.windows(2).any(|w| w == b"..")
        {
            continue;
        }
        let valid_labels = domain.split(|&c| c == b'.').all(|label| {
            !label.is_empty() && label.first() != Some(&b'-') && label.last() != Some(&b'-')
        });
        let tld = domain.rsplit(|&c| c == b'.').next().unwrap_or(b"");
        let valid_tld = (2..=12).contains(&tld.len()) && tld.iter().all(|c| c.is_ascii_alphabetic());
        if !valid_labels || !valid_tld {
            continue;
        }
        if d_end < n && is_email_local_byte(bytes[d_end]) {
            continue;
        }
        out.push((ContentDlpCategory::EmailAddress, l_start, d_end));
    }
}

fn scan_bank_accounts(text: &str, out: &mut Vec<(ContentDlpCategory, usize, usize)>) {
    const KEYWORDS: &[&str] = &["口座番号", "普通口座", "当座口座", "銀行口座", "普通", "当座", "貯蓄"];
    for kw in KEYWORDS {
        let mut search = 0usize;
        while let Some(rel) = text[search..].find(kw) {
            let kw_end = search + rel + kw.len();
            // Examine up to 36 bytes after keyword on the same line for a 7-digit account number.
            let mut win_end = (kw_end + 36).min(text.len());
            while !text.is_char_boundary(win_end) {
                win_end -= 1;
            }
            let slice = &text[kw_end..win_end];
            let line_slice = slice.split(['\n', '\r']).next().unwrap_or(slice);
            let bytes = line_slice.as_bytes();
            let mut j = 0usize;
            while j < bytes.len() {
                if bytes[j].is_ascii_digit() && (j == 0 || !bytes[j - 1].is_ascii_digit()) {
                    let end_rel = scan_while(bytes, j, |b| b.is_ascii_digit());
                    if end_rel - j == 7 {
                        let abs_start = kw_end + j;
                        let abs_end = kw_end + end_rel;
                        if text.is_char_boundary(abs_start) && text.is_char_boundary(abs_end) {
                            out.push((ContentDlpCategory::BankAccount, abs_start, abs_end));
                            break;
                        }
                    }
                    j = end_rel;
                } else {
                    j += 1;
                }
            }
            search = kw_end;
        }
    }
}

fn scan_while(bytes: &[u8], mut i: usize, pred: fn(u8) -> bool) -> usize {
    while i < bytes.len() && pred(bytes[i]) {
        i += 1;
    }
    i
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detects_and_masks_all_sensitive_categories_without_leaking_raw_values() {
        // Test values assembled dynamically so repository scanners don't treat test literals as live tokens.
        let pem = format!(
            "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA{}\n-----END RSA PRIVATE KEY-----",
            "A".repeat(32)
        );
        let aws = format!("AKIA{}", "1234567890ABCDEF");
        let openai = format!("sk-proj-{}1234567890", "AbCdEfGhIjKlMnOpQr");
        let jwt = format!(
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3OCJ9.{}",
            "SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c"
        );
        let cred = format!("api_key={}", "myVerySecretToken999");
        let mynum = "123456789018"; // Valid check digit: see sanitize::tests::mynumber_check_digit_validation
        let card = format!("{}424242424242", "4242"); // Valid Luhn Visa test card
        let phone = "090-1234-5678";
        let email = "taro.yamada@example.go.jp";
        let bank = "普通口座 1234567";

        let combined = format!(
            "pem:\n{pem}\naws: {aws}\nopenai: {openai}\njwt: {jwt}\n{cred}\nmy: {mynum}\ncc: {card}\ntel: {phone}\nmail: {email}\nbank: {bank}"
        );

        let report = scan_content_dlp(&combined);
        assert!(report.has_critical);
        assert!(report.has_high);
        assert_eq!(report.counts_by_category.get("private_key_pem"), Some(&1));
        assert_eq!(report.counts_by_category.get("cloud_api_key"), Some(&2));
        assert_eq!(report.counts_by_category.get("jwt_token"), Some(&1));
        assert_eq!(report.counts_by_category.get("credential_assignment"), Some(&1));
        assert_eq!(report.counts_by_category.get("my_number"), Some(&1));
        assert_eq!(report.counts_by_category.get("credit_card"), Some(&1));
        assert_eq!(report.counts_by_category.get("japanese_phone"), Some(&1));
        assert_eq!(report.counts_by_category.get("email_address"), Some(&1));
        assert_eq!(report.counts_by_category.get("bank_account"), Some(&1));

        // Ensure findings never store raw secrets.
        let report_json = serde_json::to_string(&report).unwrap();
        for secret in [&aws, &openai, &jwt, "myVerySecretToken999", mynum, &card, phone, email, "1234567"] {
            assert!(!report_json.contains(secret), "finding leaked raw secret: {secret}");
        }

        let masked = mask_content_dlp(&combined);
        assert_eq!(masked.masked_count, 10);
        assert!(masked.masked_text.contains("[REDACTED:PRIVATE_KEY]"));
        assert!(masked.masked_text.contains("[REDACTED:CLOUD_API_KEY]"));
        assert!(masked.masked_text.contains("[REDACTED:JWT]"));
        assert!(masked.masked_text.contains("[REDACTED:CREDENTIAL]"));
        assert!(masked.masked_text.contains("[REDACTED:MY_NUMBER]"));
        assert!(masked.masked_text.contains("[REDACTED:CREDIT_CARD]"));
        assert!(masked.masked_text.contains("[REDACTED:PHONE]"));
        assert!(masked.masked_text.contains("[REDACTED:EMAIL]"));
        assert!(masked.masked_text.contains("[REDACTED:BANK_ACCOUNT]"));
        for secret in [&aws, &openai, &jwt, "myVerySecretToken999", mynum, &card, phone, email, "1234567"] {
            assert!(!masked.masked_text.contains(secret), "masked text still contains {secret}");
        }
    }

    #[test]
    fn rejects_invalid_my_number_luhn_and_url_digits() {
        // Invalid check digit (last digit changed from 8 to 7), invalid Luhn card, all-zero 12 digits, URL numeric segment
        let benign = "bad_my: 123456789017 zeros: 000000000000 url: https://example.com/123456789018/doc bad_cc: 4242424242424241 placeholder password=********";
        let report = scan_content_dlp(benign);
        assert!(report.findings.is_empty(), "expected no findings, got: {report:?}");
    }

    #[test]
    fn overlapping_cloud_key_inside_credential_prefers_critical_severity() {
        let token = format!("sk-ant-{}", "xYz1234567890AbCdEfGhIj");
        let text = format!("api_key={token}");
        let res = mask_content_dlp(&text);
        assert!(res.report.has_critical);
        assert!(!res.masked_text.contains(&token));
        assert!(res.masked_text.contains("[REDACTED:CLOUD_API_KEY]"));
    }

    #[test]
    fn mask_json_strings_dlp_masks_values_while_preserving_document_ids() {
        let mut payload = json!({
            "document_id": "d1234567890abcdef",
            "path": "/tmp/foo/secret.docx",
            "paragraphs": [
                { "text": "連絡先: hanako@example.co.jp / TEL 03-1234-5678 / 1234-5678-9018" }
            ]
        });
        let count = mask_json_strings_dlp(&mut payload);
        assert_eq!(count, 3);
        assert_eq!(payload["document_id"], "d1234567890abcdef");
        let text = payload["paragraphs"][0]["text"].as_str().unwrap();
        assert!(text.contains("[REDACTED:EMAIL]"));
        assert!(text.contains("[REDACTED:PHONE]"));
        assert!(text.contains("[REDACTED:MY_NUMBER]"));
        assert!(!text.contains("hanako@example.co.jp"));
    }

    #[test]
    fn classifies_local_loopback_vs_external_llm_endpoints() {
        assert!(is_local_llm_endpoint("http://127.0.0.1:11434/v1"));
        assert!(is_local_llm_endpoint("http://localhost:8080"));
        assert!(is_local_llm_endpoint("https://ollama.localhost:11434/v1"));
        assert!(is_local_llm_endpoint("http://[::1]:11434/v1"));
        assert!(is_local_llm_endpoint("127.0.0.1:11434"));

        assert!(!is_local_llm_endpoint("https://api.openai.com/v1"));
        assert!(!is_local_llm_endpoint("http://192.168.1.10:11434/v1"));
        assert!(!is_local_llm_endpoint("http://0.0.0.0:11434/v1"));
        assert!(!is_local_llm_endpoint("https://localhost.evil.com/v1"));
        assert!(!is_local_llm_endpoint("file:///tmp/model"));
        assert!(!is_local_llm_endpoint(""));
    }
}
