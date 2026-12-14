// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Parsers, verifiers, and worksheet importers for existing `.sd-jwt` (RFC 9901)
//! and ISO/IEC 18013-5 `.mdoc` (CBOR / COSE_Sign1) credentials.

use std::collections::{BTreeMap, BTreeSet};

use ibis_doc_model::command::Command;
use ibis_doc_model::model::{Presentation, SlideId};
use crate::sd_jwt::{base64url_decode, base64url_encode, sha256, verify_es256};
use crate::sd_jwt_binding::{
    ClaimValue, abs_cell_ref, clear_sd_jwt_bindings_commands, slide_sheet_formula_prefix,
};
use ibis_doc_model::sheet::{CellStyle, CellValue};
use ibis_doc_model::sheet_command::{CellInput, PutCell, SheetCommand};

/// Source credential format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParsedCredentialFormat {
    SdJwt,
    Mdoc,
}

/// A single claim extracted from an `.sd-jwt` or `.mdoc` credential.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedClaim {
    pub mdoc_element: Option<(String, String)>,
    /// SD-JWT object member names, before joining them for worksheet display.
    pub sd_jwt_path: Option<Vec<String>>,
    pub path: String,
    pub value: ClaimValue,
    pub selective: bool,
    pub disclose: bool,
    pub digest_verified: Option<bool>,
}

/// Unified parsed credential ready for verification inspection and worksheet import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedCredential {
    pub format: ParsedCredentialFormat,
    pub vct_or_doctype: String,
    pub issuer: Option<String>,
    pub signature_valid: Option<bool>,
    pub kb_sd_hash_valid: Option<bool>,
    pub digests_verified: usize,
    pub digests_total: usize,
    /// Disclosures that no digest of the issuer-signed JWT refers to (RFC 9901 7.1: the SD-JWT must then be rejected).
    pub unreferenced_disclosures: usize,
    /// Disclosures given more than once (RFC 9901 7.1: rejected too).
    pub repeated_disclosures: usize,
    pub claims: Vec<ParsedClaim>,
}

impl ParsedCredential {
    /// Generates undoable worksheet commands to display and edit this credential on `slide_id`.
    /// Scaffolds `claim.vct`, `claim.iss` (when present), `sd.*` / `claim.*`, and `disclose.*` checkboxes.
    pub fn build_sheet_commands(
        &self,
        presentation: &Presentation,
        slide_id: SlideId,
    ) -> Vec<Command> {
        let date1904 = presentation.workbook.as_ref().is_some_and(|w| w.date1904);
        let sheet_prefix = slide_sheet_formula_prefix(presentation, slide_id);

        let mut header_style = CellStyle::default();
        header_style.bold = true;

        let mut date_style = CellStyle::default();
        date_style.number_format = "yyyy-mm-dd".to_string();

        let mut text_style = CellStyle::default();
        text_style.number_format = "@".to_string();

        let mut checkbox_style = CellStyle::default();
        checkbox_style.checkbox = true;

        let mut cells: Vec<PutCell> = Vec::new();
        let mut name_cmds = clear_sd_jwt_bindings_commands(presentation, slide_id);

        let put_text = |cells: &mut Vec<PutCell>, r: u32, c: u32, s: &str, style: Option<CellStyle>| {
            cells.push(PutCell {
                row: r,
                column: c,
                input: CellInput::Value(CellValue::Text(s.to_string())),
                style,
            });
        };

        let format_tag = match self.format {
            ParsedCredentialFormat::SdJwt => "SD-JWT",
            ParsedCredentialFormat::Mdoc => "mDOC (ISO 18013-5)",
        };
        put_text(
            &mut cells,
            0,
            0,
            &format!("Claim ({format_tag})"),
            Some(header_style.clone()),
        );
        put_text(&mut cells, 0, 1, "Value", Some(header_style.clone()));
        put_text(&mut cells, 0, 2, "Disclose", Some(header_style.clone()));
        put_text(&mut cells, 0, 3, "Verification", Some(header_style.clone()));

        let mut row: u32 = 1;

        // vct / docType
        put_text(&mut cells, row, 0, "vct", None);
        put_text(
            &mut cells,
            row,
            1,
            &self.vct_or_doctype,
            Some(text_style.clone()),
        );
        put_text(&mut cells, row, 2, "Always (claim.vct)", None);
        let sig_status = match self.signature_valid {
            Some(true) => "Signature OK",
            Some(false) => "Signature INVALID",
            None => "Signature unchecked",
        };
        put_text(&mut cells, row, 3, sig_status, None);
        name_cmds.push(Command::Sheet(SheetCommand::SetName {
            name: "claim.vct".into(),
            sheet: None,
            formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(1, row))),
        }));
        row += 1;

        if let Some(iss) = &self.issuer {
            put_text(&mut cells, row, 0, "iss", None);
            put_text(&mut cells, row, 1, iss, Some(text_style.clone()));
            put_text(&mut cells, row, 2, "Always (claim.iss)", None);
            put_text(&mut cells, row, 3, "Issuer", None);
            name_cmds.push(Command::Sheet(SheetCommand::SetName {
                name: "claim.iss".into(),
                sheet: None,
                formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(1, row))),
            }));
            row += 1;
        }

        for claim in &self.claims {
            if claim.path == "vct" || claim.path == "iss" {
                continue;
            }
            let verify_text = match claim.digest_verified {
                Some(true) => "Digest OK",
                Some(false) => "Digest MISMATCH",
                None => "Plain claim",
            };
            let prefix = if claim.selective { "sd" } else { "claim" };

            match &claim.value {
                ClaimValue::Array(items) if items.iter().all(|v| v.as_object().is_some()) && !items.is_empty() => {
                    // 2D object table
                    let mut col_keys: Vec<String> = Vec::new();
                    for item in items {
                        if let Some(obj) = item.as_object() {
                            for k in obj.keys() {
                                if !col_keys.contains(k) {
                                    col_keys.push(k.clone());
                                }
                            }
                        }
                    }
                    put_text(&mut cells, row, 0, &claim.path, Some(header_style.clone()));
                    if claim.selective {
                        cells.push(PutCell {
                            row,
                            column: 1,
                            input: CellInput::Value(CellValue::Bool(claim.disclose)),
                            style: Some(checkbox_style.clone()),
                        });
                        name_cmds.push(Command::Sheet(SheetCommand::SetName {
                            name: format!("disclose.{}", claim.path),
                            sheet: None,
                            formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(1, row))),
                        }));
                    } else {
                        put_text(&mut cells, row, 1, "Always", None);
                    }
                    put_text(&mut cells, row, 2, verify_text, None);
                    let header_row = row + 1;
                    for (ci, key) in col_keys.iter().enumerate() {
                        put_text(
                            &mut cells,
                            header_row,
                            ci as u32,
                            key,
                            Some(header_style.clone()),
                        );
                    }
                    let mut data_row = header_row + 1;
                    for item in items {
                        if let Some(obj) = item.as_object() {
                            for (ci, key) in col_keys.iter().enumerate() {
                                if let Some(val) = obj.get(key) {
                                    let (ci_val, st) =
                                        claim_to_cell_input(val, date1904, &date_style, &text_style);
                                    cells.push(PutCell {
                                        row: data_row,
                                        column: ci as u32,
                                        input: ci_val,
                                        style: st,
                                    });
                                }
                            }
                            data_row += 1;
                        }
                    }
                    let last_col = (col_keys.len().saturating_sub(1)) as u32;
                    let last_row = data_row.saturating_sub(1);
                    name_cmds.push(Command::Sheet(SheetCommand::SetName {
                        name: format!("{prefix}.{}", claim.path),
                        sheet: None,
                        formula: Some(format!(
                            "{sheet_prefix}{}:{}",
                            abs_cell_ref(0, header_row),
                            abs_cell_ref(last_col, last_row)
                        )),
                    }));
                    row = data_row;
                }
                ClaimValue::Array(items) if !items.is_empty() => {
                    // 1D primitive array
                    put_text(&mut cells, row, 0, &claim.path, None);
                    for (i, item) in items.iter().enumerate() {
                        let (ci_val, st) =
                            claim_to_cell_input(item, date1904, &date_style, &text_style);
                        cells.push(PutCell {
                            row,
                            column: 1 + i as u32,
                            input: ci_val,
                            style: st,
                        });
                    }
                    let last_col = 1 + (items.len().saturating_sub(1)) as u32;
                    name_cmds.push(Command::Sheet(SheetCommand::SetName {
                        name: format!("{prefix}.{}", claim.path),
                        sheet: None,
                        formula: Some(format!(
                            "{sheet_prefix}{}:{}",
                            abs_cell_ref(1, row),
                            abs_cell_ref(last_col, row)
                        )),
                    }));
                    if claim.selective {
                        let chk_col = last_col + 1;
                        cells.push(PutCell {
                            row,
                            column: chk_col,
                            input: CellInput::Value(CellValue::Bool(claim.disclose)),
                            style: Some(checkbox_style.clone()),
                        });
                        name_cmds.push(Command::Sheet(SheetCommand::SetName {
                            name: format!("disclose.{}", claim.path),
                            sheet: None,
                            formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(chk_col, row))),
                        }));
                        put_text(&mut cells, row, chk_col + 1, verify_text, None);
                    } else {
                        put_text(&mut cells, row, last_col + 1, verify_text, None);
                    }
                    row += 1;
                }
                _ => {
                    put_text(&mut cells, row, 0, &claim.path, None);
                    let (ci_val, st) =
                        claim_to_cell_input(&claim.value, date1904, &date_style, &text_style);
                    cells.push(PutCell {
                        row,
                        column: 1,
                        input: ci_val,
                        style: st,
                    });
                    name_cmds.push(Command::Sheet(SheetCommand::SetName {
                        name: format!("{prefix}.{}", claim.path),
                        sheet: None,
                        formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(1, row))),
                    }));
                    if claim.selective {
                        cells.push(PutCell {
                            row,
                            column: 2,
                            input: CellInput::Value(CellValue::Bool(claim.disclose)),
                            style: Some(checkbox_style.clone()),
                        });
                        name_cmds.push(Command::Sheet(SheetCommand::SetName {
                            name: format!("disclose.{}", claim.path),
                            sheet: None,
                            formula: Some(format!("{sheet_prefix}{}", abs_cell_ref(2, row))),
                        }));
                    } else {
                        put_text(&mut cells, row, 2, &format!("Always (claim.{})", claim.path), None);
                    }
                    put_text(&mut cells, row, 3, verify_text, None);
                    row += 1;
                }
            }
        }

        let mut cmds = vec![Command::Sheet(SheetCommand::PasteCells {
            sheet: slide_id,
            cells,
        })];
        cmds.extend(name_cmds);
        cmds
    }
}

fn claim_to_cell_input(
    value: &ClaimValue,
    date1904: bool,
    date_style: &CellStyle,
    text_style: &CellStyle,
) -> (CellInput, Option<CellStyle>) {
    match value {
        ClaimValue::Bool(b) => (CellInput::Value(CellValue::Bool(*b)), None),
        ClaimValue::Int(n) => (CellInput::Value(CellValue::Number(*n as f64)), None),
        ClaimValue::Float(f) => (CellInput::Value(CellValue::Number(*f)), None),
        ClaimValue::String(s) => {
            if s.len() == 10
                && let Some((y, m, d)) = parse_ymd(s)
            {
                let serial = ibis_calc::eval::convert::serial_from_date(y, m, d, date1904) as f64;
                return (
                    CellInput::Value(CellValue::Number(serial)),
                    Some(date_style.clone()),
                );
            }
            (
                CellInput::Value(CellValue::Text(s.clone())),
                Some(text_style.clone()),
            )
        }
        ClaimValue::Null => (CellInput::Value(CellValue::Empty), None),
        other => (
            CellInput::Value(CellValue::Text(other.to_json())),
            Some(text_style.clone()),
        ),
    }
}

fn parse_ymd(s: &str) -> Option<(i64, i64, i64)> {
    let mut parts = s.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some((y, m, d))
}

pub(crate) fn parse_p256_public_coords_from_jwk(jwk_json: &str) -> Option<([u8; 32], [u8; 32])> {
    let val = ClaimValue::parse_json(jwk_json).ok()?;
    let obj = val.as_object()?;
    if obj.get("kty").and_then(ClaimValue::as_str) != Some("EC")
        || obj.get("crv").and_then(ClaimValue::as_str) != Some("P-256")
    {
        return None;
    }
    let x_b64 = obj.get("x").and_then(ClaimValue::as_str)?;
    let y_b64 = obj.get("y").and_then(ClaimValue::as_str)?;
    let x_vec = base64url_decode(x_b64)?;
    let y_vec = base64url_decode(y_b64)?;
    if x_vec.len() != 32 || y_vec.len() != 32 {
        return None;
    }
    let mut x = [0u8; 32];
    let mut y = [0u8; 32];
    x.copy_from_slice(&x_vec);
    y.copy_from_slice(&y_vec);
    Some((x, y))
}

// ============================================================================
// RFC 9901 SD-JWT Parser & Verifier
// ============================================================================

/// Parses and verifies an RFC 9901 SD-JWT compact serialization (`<jwt>~<disc1>~...~[kb-jwt]`).
pub fn parse_sd_jwt(
    compact: &str,
    issuer_jwk_json: Option<&str>,
) -> Result<ParsedCredential, String> {
    let trimmed = compact.trim();
    if trimmed.is_empty() {
        return Err("empty SD-JWT input".to_string());
    }
    if !trimmed.contains('~') {
        return Err("SD-JWT must contain at least one '~' separator".to_string());
    }
    let parts: Vec<&str> = trimmed.split('~').collect();
    if parts.is_empty() || parts[0].is_empty() {
        return Err("missing issuer-signed JWT".to_string());
    }
    let issuer_jwt = parts[0];
    if issuer_jwt.contains(char::is_whitespace) {
        return Err("issuer JWT contains unexpected whitespace".to_string());
    }
    let jwt_segs: Vec<&str> = issuer_jwt.split('.').collect();
    if jwt_segs.len() != 3 {
        return Err("issuer JWT must have 3 dot-separated segments".to_string());
    }

    let header_bytes = base64url_decode(jwt_segs[0])
        .ok_or_else(|| "invalid base64url in JWT header".to_string())?;
    let payload_bytes = base64url_decode(jwt_segs[1])
        .ok_or_else(|| "invalid base64url in JWT payload".to_string())?;
    let sig_bytes = base64url_decode(jwt_segs[2])
        .ok_or_else(|| "invalid base64url in JWT signature".to_string())?;

    let header_str =
        std::str::from_utf8(&header_bytes).map_err(|_| "JWT header is not UTF-8".to_string())?;
    let payload_str =
        std::str::from_utf8(&payload_bytes).map_err(|_| "JWT payload is not UTF-8".to_string())?;

    let header_val = ClaimValue::parse_json(header_str)?;
    let header_obj = header_val
        .as_object()
        .ok_or_else(|| "JWT header must be a JSON object".to_string())?;
    let payload_val = ClaimValue::parse_json(payload_str)?;
    let payload_obj = payload_val
        .as_object()
        .ok_or_else(|| "JWT payload must be a JSON object".to_string())?;

    // Optional ES256 signature verification
    let signing_input = format!("{}.{}", jwt_segs[0], jwt_segs[1]);
    let signature_valid = match issuer_jwk_json {
        None => None,
        Some(jwk) => {
            if let Some((px, py)) = parse_p256_public_coords_from_jwk(jwk)
                && header_obj.get("alg").and_then(ClaimValue::as_str) == Some("ES256")
                && sig_bytes.len() == 64
            {
                let mut sig = [0u8; 64];
                sig.copy_from_slice(&sig_bytes);
                Some(verify_es256(&px, &py, signing_input.as_bytes(), &sig))
            } else {
                Some(false)
            }
        }
    };

    // Parse disclosures and optional trailing KB-JWT
    let mut disclosures_by_digest: BTreeMap<String, (Option<String>, ClaimValue)> = BTreeMap::new();
    let mut kb_sd_hash_valid: Option<bool> = None;
    let mut repeated_disclosures = 0usize;

    let trailing = &parts[1..];
    if trailing
        .last()
        .is_some_and(|last| !last.is_empty() && !last.contains('.'))
    {
        return Err("SD-JWT without Key Binding JWT must end with '~'".to_string());
    }
    for (idx, part) in trailing.iter().enumerate() {
        let p = *part;
        if p.contains(char::is_whitespace) {
            return Err(format!("disclosure #{idx} contains unexpected whitespace"));
        }
        if p.is_empty() {
            if idx + 1 == trailing.len() {
                continue;
            }
            return Err("empty disclosure segment in SD-JWT".to_string());
        }
        // Last non-empty part containing '.' is a Key Binding JWT
        if idx == trailing.len() - 1 && p.contains('.') {
            let kb_segs: Vec<&str> = p.split('.').collect();
            if kb_segs.len() == 3
                && let Some(kb_payload_bytes) = base64url_decode(kb_segs[1])
                && let Ok(kb_payload_str) = std::str::from_utf8(&kb_payload_bytes)
                && let Ok(kb_val) = ClaimValue::parse_json(kb_payload_str)
                && let Some(sd_hash) = kb_val
                    .as_object()
                    .and_then(|m| m.get("sd_hash"))
                    .and_then(ClaimValue::as_str)
            {
                let without_kb_end = trimmed.rfind('~').unwrap_or(trimmed.len());
                let sd_jwt_with_tilde = &trimmed[..=without_kb_end];
                let expected_hash = base64url_encode(&sha256(sd_jwt_with_tilde.as_bytes()));
                kb_sd_hash_valid = Some(sd_hash == expected_hash);
            } else {
                kb_sd_hash_valid = Some(false);
            }
            continue;
        }

        let disc_bytes = base64url_decode(p)
            .ok_or_else(|| format!("invalid base64url in disclosure #{idx}"))?;
        let disc_str = std::str::from_utf8(&disc_bytes)
            .map_err(|_| format!("disclosure #{idx} is not UTF-8"))?;
        let disc_val = ClaimValue::parse_json(disc_str)?;
        let arr = disc_val
            .as_array()
            .ok_or_else(|| format!("disclosure #{idx} must be a JSON array"))?;
        if arr.first().and_then(ClaimValue::as_str).is_none() {
            return Err(format!("disclosure #{idx} salt must be a string"));
        }
        let digest = base64url_encode(&sha256(p.as_bytes()));
        match arr.len() {
            3 => {
                let name = arr[1]
                    .as_str()
                    .ok_or_else(|| format!("disclosure #{idx} claim name must be a string"))?
                    .to_string();
                if name == "_sd" || name == "..." {
                    return Err(format!("disclosure #{idx} uses reserved claim name '{name}'"));
                }
                if disclosures_by_digest.insert(digest, (Some(name), arr[2].clone())).is_some() {
                    repeated_disclosures += 1;
                }
            }
            2 => {
                if disclosures_by_digest.insert(digest, (None, arr[1].clone())).is_some() {
                    repeated_disclosures += 1;
                }
            }
            _ => {
                return Err(format!(
                    "disclosure #{idx} must have 2 or 3 elements, got {}",
                    arr.len()
                ));
            }
        }
    }

    let vct_or_doctype = payload_obj
        .get("vct")
        .and_then(ClaimValue::as_str)
        .unwrap_or("urn:example:sd-jwt:1")
        .to_string();
    let issuer = payload_obj
        .get("iss")
        .and_then(ClaimValue::as_str)
        .map(str::to_string);

    let mut claims = Vec::new();
    let mut digests_verified = 0usize;
    let mut digests_total = 0usize;
    let mut seen_digests = BTreeSet::new();

    collect_sd_jwt_object(
        payload_obj,
        &[],
        &mut disclosures_by_digest,
        &mut seen_digests,
        &mut claims,
        &mut digests_verified,
        &mut digests_total,
    )?;

    Ok(ParsedCredential {
        format: ParsedCredentialFormat::SdJwt,
        vct_or_doctype,
        issuer,
        signature_valid,
        kb_sd_hash_valid,
        digests_verified,
        digests_total,
        unreferenced_disclosures: disclosures_by_digest.len(),
        repeated_disclosures,
        claims,
    })
}

fn contains_sd_markers(value: &ClaimValue, depth: usize) -> bool {
    if depth >= 64 {
        return false;
    }
    match value {
        ClaimValue::Object(map) => {
            map.contains_key("_sd")
                || map.contains_key("...")
                || map.values().any(|v| contains_sd_markers(v, depth + 1))
        }
        ClaimValue::Array(items) => items.iter().any(|v| contains_sd_markers(v, depth + 1)),
        _ => false,
    }
}

fn collect_sd_jwt_object(
    obj: &BTreeMap<String, ClaimValue>,
    prefix: &[String],
    disclosures: &mut BTreeMap<String, (Option<String>, ClaimValue)>,
    seen_digests: &mut BTreeSet<String>,
    out: &mut Vec<ParsedClaim>,
    digests_verified: &mut usize,
    digests_total: &mut usize,
) -> Result<(), String> {
    if prefix.len() >= 64 {
        return Err("SD-JWT claim nesting limit exceeded".into());
    }
    if obj.contains_key("...") {
        return Err("reserved '...' key is only valid inside array element objects".into());
    }
    let mut object_keys: BTreeSet<String> = obj
        .keys()
        .filter(|k| *k != "_sd" && *k != "_sd_alg")
        .cloned()
        .collect();

    // 1. Plain claims (skip metadata fields at root)
    for (k, v) in obj {
        if k == "_sd" || k == "_sd_alg" {
            continue;
        }
        if prefix.is_empty() && matches!(k.as_str(), "cnf" | "iat" | "exp" | "nbf" | "jti") {
            continue;
        }
        let mut path = prefix.to_vec();
        path.push(k.clone());
        match v {
            ClaimValue::Object(child) if child.contains_key("_sd") || !child.is_empty() => {
                collect_sd_jwt_object(
                    child,
                    &path,
                    disclosures,
                    seen_digests,
                    out,
                    digests_verified,
                    digests_total,
                )?;
            }
            ClaimValue::Array(items) => {
                let resolved = resolve_sd_jwt_array(
                    items,
                    disclosures,
                    seen_digests,
                    digests_verified,
                    digests_total,
                    prefix.len() + 1,
                )?;
                out.push(ParsedClaim {
                    mdoc_element: None,
                    path: path.join("."),
                    sd_jwt_path: Some(path),
                    value: ClaimValue::Array(resolved),
                    selective: false,
                    disclose: true,
                    digest_verified: None,
                });
            }
            other => {
                out.push(ParsedClaim {
                    mdoc_element: None,
                    path: path.join("."),
                    sd_jwt_path: Some(path),
                    value: other.clone(),
                    selective: false,
                    disclose: true,
                    digest_verified: None,
                });
            }
        }
    }

    // 2. Selectively disclosable claims referenced by `_sd`
    if let Some(sd_val) = obj.get("_sd") {
        let sd_digests = sd_val
            .as_array()
            .ok_or_else(|| "SD-JWT '_sd' field must be a JSON array".to_string())?;
        for d_val in sd_digests {
            let digest = d_val
                .as_str()
                .ok_or_else(|| "SD-JWT '_sd' digest entries must be strings".to_string())?;
            if !seen_digests.insert(digest.to_string()) {
                return Err(format!("duplicate SD-JWT disclosure digest '{digest}'"));
            }
            *digests_total += 1;
            match disclosures.remove(digest) {
                Some((Some(claim_name), claim_val)) => {
                    if !object_keys.insert(claim_name.clone()) {
                        return Err(format!(
                            "disclosed SD-JWT claim '{claim_name}' collides with existing claim"
                        ));
                    }
                    *digests_verified += 1;
                    let mut path = prefix.to_vec();
                    path.push(claim_name);
                    match claim_val {
                        ClaimValue::Object(ref child) if contains_sd_markers(&claim_val, 0) => {
                            collect_sd_jwt_object(
                                child,
                                &path,
                                disclosures,
                                seen_digests,
                                out,
                                digests_verified,
                                digests_total,
                            )?;
                        }
                        ClaimValue::Array(items) => {
                            let resolved = resolve_sd_jwt_array(
                                &items,
                                disclosures,
                                seen_digests,
                                digests_verified,
                                digests_total,
                                prefix.len() + 1,
                            )?;
                            out.push(ParsedClaim {
                                mdoc_element: None,
                                path: path.join("."),
                                sd_jwt_path: Some(path),
                                value: ClaimValue::Array(resolved),
                                selective: true,
                                disclose: true,
                                digest_verified: Some(true),
                            });
                        }
                        other => {
                            out.push(ParsedClaim {
                                mdoc_element: None,
                                path: path.join("."),
                                sd_jwt_path: Some(path),
                                value: other,
                                selective: true,
                                disclose: true,
                                digest_verified: Some(true),
                            });
                        }
                    }
                }
                Some((None, _)) => {
                    return Err(
                        "array-element disclosure cannot be referenced by object '_sd'".to_string(),
                    );
                }
                None => {}
            }
        }
    }
    Ok(())
}

fn resolve_sd_jwt_value(
    val: &ClaimValue,
    disclosures: &mut BTreeMap<String, (Option<String>, ClaimValue)>,
    seen_digests: &mut BTreeSet<String>,
    digests_verified: &mut usize,
    digests_total: &mut usize,
    depth: usize,
) -> Result<ClaimValue, String> {
    if depth >= 64 {
        return Err("SD-JWT claim nesting limit exceeded".into());
    }
    match val {
        ClaimValue::Array(items) => Ok(ClaimValue::Array(resolve_sd_jwt_array(
            items,
            disclosures,
            seen_digests,
            digests_verified,
            digests_total,
            depth + 1,
        )?)),
        ClaimValue::Object(map) => {
            if map.contains_key("...") {
                return Err(
                    "reserved '...' key is only valid inside array element objects".into(),
                );
            }
            let mut out_map = BTreeMap::new();
            let mut object_keys: BTreeSet<String> = map
                .keys()
                .filter(|k| *k != "_sd" && *k != "_sd_alg")
                .cloned()
                .collect();
            for (k, v) in map {
                if k == "_sd" || k == "_sd_alg" {
                    continue;
                }
                let resolved_v = resolve_sd_jwt_value(
                    v,
                    disclosures,
                    seen_digests,
                    digests_verified,
                    digests_total,
                    depth + 1,
                )?;
                out_map.insert(k.clone(), resolved_v);
            }
            if let Some(sd_val) = map.get("_sd") {
                let sd_digests = sd_val
                    .as_array()
                    .ok_or_else(|| "SD-JWT '_sd' field must be a JSON array".to_string())?;
                for d_val in sd_digests {
                    let digest = d_val
                        .as_str()
                        .ok_or_else(|| "SD-JWT '_sd' digest entries must be strings".to_string())?;
                    if !seen_digests.insert(digest.to_string()) {
                        return Err(format!("duplicate SD-JWT disclosure digest '{digest}'"));
                    }
                    *digests_total += 1;
                    match disclosures.remove(digest) {
                        Some((Some(claim_name), claim_val)) => {
                            if !object_keys.insert(claim_name.clone()) {
                                return Err(format!(
                                    "disclosed SD-JWT claim '{claim_name}' collides with existing claim"
                                ));
                            }
                            *digests_verified += 1;
                            let resolved_val = resolve_sd_jwt_value(
                                &claim_val,
                                disclosures,
                                seen_digests,
                                digests_verified,
                                digests_total,
                                depth + 1,
                            )?;
                            out_map.insert(claim_name, resolved_val);
                        }
                        Some((None, _)) => {
                            return Err(
                                "array-element disclosure cannot be referenced by object '_sd'"
                                    .to_string(),
                            );
                        }
                        None => {}
                    }
                }
            }
            Ok(ClaimValue::Object(out_map))
        }
        other => Ok(other.clone()),
    }
}

fn resolve_sd_jwt_array(
    items: &[ClaimValue],
    disclosures: &mut BTreeMap<String, (Option<String>, ClaimValue)>,
    seen_digests: &mut BTreeSet<String>,
    digests_verified: &mut usize,
    digests_total: &mut usize,
    depth: usize,
) -> Result<Vec<ClaimValue>, String> {
    if depth >= 64 {
        return Err("SD-JWT claim nesting limit exceeded".into());
    }
    let mut resolved = Vec::new();
    for item in items {
        if let Some(obj) = item.as_object()
            && obj.contains_key("...")
        {
            if obj.len() != 1 {
                return Err("array disclosure object '...' must not contain extra keys".into());
            }
            let digest = obj
                .get("...")
                .and_then(ClaimValue::as_str)
                .ok_or_else(|| "array disclosure '...' digest must be a string".to_string())?;
            if !seen_digests.insert(digest.to_string()) {
                return Err(format!("duplicate SD-JWT disclosure digest '{digest}'"));
            }
            *digests_total += 1;
            match disclosures.remove(digest) {
                Some((None, elem_val)) => {
                    *digests_verified += 1;
                    resolved.push(resolve_sd_jwt_value(
                        &elem_val,
                        disclosures,
                        seen_digests,
                        digests_verified,
                        digests_total,
                        depth + 1,
                    )?);
                }
                Some((Some(_), _)) => {
                    return Err(
                        "object-property disclosure cannot be referenced in array '...'"
                            .to_string(),
                    );
                }
                None => {}
            }
        } else {
            resolved.push(resolve_sd_jwt_value(
                item,
                disclosures,
                seen_digests,
                digests_verified,
                digests_total,
                depth + 1,
            )?);
        }
    }
    Ok(resolved)
}

// ============================================================================
// RFC 8949 CBOR Codec + ISO/IEC 18013-5 mDOC Parser & Verifier
// ============================================================================

/// Minimal RFC 8949 CBOR value representation.
#[derive(Clone, Debug, PartialEq)]
pub enum CborValue {
    Unsigned(u64),
    Negative(i128),
    Bytes(Vec<u8>),
    Text(String),
    Array(Vec<CborValue>),
    Map(Vec<(CborValue, CborValue)>),
    Tag(u64, Box<CborValue>),
    Bool(bool),
    Null,
    Float(f64),
}

impl CborValue {
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s.as_str()),
            Self::Tag(_, inner) => inner.as_text(),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(b) => Some(b.as_slice()),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[CborValue]> {
        match self {
            Self::Array(a) => Some(a.as_slice()),
            _ => None,
        }
    }

    pub fn map_get(&self, key: &str) -> Option<&CborValue> {
        let Self::Map(entries) = self else {
            return None;
        };
        entries
            .iter()
            .find(|(k, _)| k.as_text() == Some(key))
            .map(|(_, v)| v)
    }

    pub fn map_get_int(&self, key: i128) -> Option<&CborValue> {
        let Self::Map(entries) = self else {
            return None;
        };
        entries
            .iter()
            .find(|(k, _)| match k {
                Self::Unsigned(u) => *u as i128 == key,
                Self::Negative(n) => *n == key,
                _ => false,
            })
            .map(|(_, v)| v)
    }

    pub fn to_claim_value(&self) -> ClaimValue {
        match self {
            Self::Unsigned(u) => {
                if let Ok(i) = i64::try_from(*u) {
                    ClaimValue::Int(i)
                } else {
                    ClaimValue::Float(*u as f64)
                }
            }
            Self::Negative(n) => {
                if let Ok(i) = i64::try_from(*n) {
                    ClaimValue::Int(i)
                } else {
                    ClaimValue::Float(*n as f64)
                }
            }
            Self::Bytes(b) => ClaimValue::String(base64url_encode(b)),
            Self::Text(s) => ClaimValue::String(s.clone()),
            Self::Array(items) => {
                ClaimValue::Array(items.iter().map(CborValue::to_claim_value).collect())
            }
            Self::Map(entries) => {
                let mut map = BTreeMap::new();
                for (k, v) in entries {
                    let key_str = match k {
                        CborValue::Text(s) => s.clone(),
                        CborValue::Unsigned(u) => u.to_string(),
                        CborValue::Negative(n) => n.to_string(),
                        other => format!("{other:?}"),
                    };
                    map.insert(key_str, v.to_claim_value());
                }
                ClaimValue::Object(map)
            }
            Self::Tag(_, inner) => inner.to_claim_value(),
            Self::Bool(b) => ClaimValue::Bool(*b),
            Self::Null => ClaimValue::Null,
            Self::Float(f) => ClaimValue::Float(*f),
        }
    }
}

/// Decodes a single RFC 8949 CBOR item from `bytes`.
pub fn decode_cbor(bytes: &[u8]) -> Result<CborValue, String> {
    let mut pos = 0usize;
    let value = decode_cbor_at(bytes, &mut pos, 0)?;
    if pos != bytes.len() {
        return Err(format!("trailing {} CBOR byte(s)", bytes.len() - pos));
    }
    Ok(value)
}

fn read_cbor_arg(bytes: &[u8], pos: &mut usize, ai: u8) -> Result<u64, String> {
    match ai {
        0..=23 => Ok(ai as u64),
        24 => {
            let b = *bytes
                .get(*pos)
                .ok_or_else(|| "unexpected EOF reading 1-byte CBOR arg".to_string())?;
            *pos += 1;
            Ok(b as u64)
        }
        25 => {
            let slice = bytes
                .get(*pos..*pos + 2)
                .ok_or_else(|| "unexpected EOF reading 2-byte CBOR arg".to_string())?;
            *pos += 2;
            Ok(u16::from_be_bytes(slice.try_into().unwrap()) as u64)
        }
        26 => {
            let slice = bytes
                .get(*pos..*pos + 4)
                .ok_or_else(|| "unexpected EOF reading 4-byte CBOR arg".to_string())?;
            *pos += 4;
            Ok(u32::from_be_bytes(slice.try_into().unwrap()) as u64)
        }
        27 => {
            let slice = bytes
                .get(*pos..*pos + 8)
                .ok_or_else(|| "unexpected EOF reading 8-byte CBOR arg".to_string())?;
            *pos += 8;
            Ok(u64::from_be_bytes(slice.try_into().unwrap()))
        }
        _ => Err(format!("unsupported CBOR additional info {ai}")),
    }
}

fn decode_cbor_at(bytes: &[u8], pos: &mut usize, depth: usize) -> Result<CborValue, String> {
    if depth >= 64 {
        return Err("CBOR nesting limit exceeded".into());
    }
    let initial = *bytes
        .get(*pos)
        .ok_or_else(|| "unexpected end of CBOR input".to_string())?;
    *pos += 1;
    let major = initial >> 5;
    let ai = initial & 0x1F;

    match major {
        0 => Ok(CborValue::Unsigned(read_cbor_arg(bytes, pos, ai)?)),
        1 => {
            let arg = read_cbor_arg(bytes, pos, ai)?;
            Ok(CborValue::Negative(-1 - (arg as i128)))
        }
        2 => {
            let len = usize::try_from(read_cbor_arg(bytes, pos, ai)?)
                .map_err(|_| "CBOR length exceeds address space".to_string())?;
            let slice = bytes
                .get(*pos..).and_then(|tail| tail.get(..len))
                .ok_or_else(|| "CBOR byte string exceeds input".to_string())?;
            *pos += len;
            Ok(CborValue::Bytes(slice.to_vec()))
        }
        3 => {
            let len = usize::try_from(read_cbor_arg(bytes, pos, ai)?)
                .map_err(|_| "CBOR length exceeds address space".to_string())?;
            let slice = bytes
                .get(*pos..).and_then(|tail| tail.get(..len))
                .ok_or_else(|| "CBOR text string exceeds input".to_string())?;
            *pos += len;
            let s = std::str::from_utf8(slice)
                .map_err(|_| "invalid UTF-8 in CBOR text string".to_string())?;
            Ok(CborValue::Text(s.to_string()))
        }
        4 => {
            let len = usize::try_from(read_cbor_arg(bytes, pos, ai)?)
                .map_err(|_| "CBOR length exceeds address space".to_string())?;
            let mut items = Vec::with_capacity(len.min(1024));
            for _ in 0..len {
                items.push(decode_cbor_at(bytes, pos, depth + 1)?);
            }
            Ok(CborValue::Array(items))
        }
        5 => {
            let len = usize::try_from(read_cbor_arg(bytes, pos, ai)?)
                .map_err(|_| "CBOR length exceeds address space".to_string())?;
            let mut entries = Vec::with_capacity(len.min(1024));
            let mut seen_keys = BTreeSet::new();
            for _ in 0..len {
                let k = decode_cbor_at(bytes, pos, depth + 1)?;
                let v = decode_cbor_at(bytes, pos, depth + 1)?;
                if !seen_keys.insert(encode_cbor(&k)) {
                    return Err("duplicate key in CBOR map".into());
                }
                entries.push((k, v));
            }
            Ok(CborValue::Map(entries))
        }
        6 => {
            let tag = read_cbor_arg(bytes, pos, ai)?;
            let inner = decode_cbor_at(bytes, pos, depth + 1)?;
            Ok(CborValue::Tag(tag, Box::new(inner)))
        }
        7 => match ai {
            20 => Ok(CborValue::Bool(false)),
            21 => Ok(CborValue::Bool(true)),
            22 | 23 => Ok(CborValue::Null),
            27 => {
                let slice = bytes
                    .get(*pos..*pos + 8)
                    .ok_or_else(|| "unexpected EOF reading CBOR f64".to_string())?;
                *pos += 8;
                let f = f64::from_be_bytes(slice.try_into().unwrap());
                Ok(CborValue::Float(f))
            }
            _ => Err(format!("unsupported CBOR simple/float value ai={ai}")),
        },
        _ => unreachable!(),
    }
}

/// Encodes a `CborValue` into canonical RFC 8949 CBOR bytes.
pub fn encode_cbor(val: &CborValue) -> Vec<u8> {
    let mut out = Vec::new();
    encode_cbor_into(val, &mut out);
    out
}

fn write_cbor_head(out: &mut Vec<u8>, major: u8, arg: u64) {
    let m = major << 5;
    if arg <= 23 {
        out.push(m | (arg as u8));
    } else if arg <= u8::MAX as u64 {
        out.push(m | 24);
        out.push(arg as u8);
    } else if arg <= u16::MAX as u64 {
        out.push(m | 25);
        out.extend_from_slice(&(arg as u16).to_be_bytes());
    } else if arg <= u32::MAX as u64 {
        out.push(m | 26);
        out.extend_from_slice(&(arg as u32).to_be_bytes());
    } else {
        out.push(m | 27);
        out.extend_from_slice(&arg.to_be_bytes());
    }
}

// limit-ok: walks a claim whose nest is bounded by what made it: ClaimValue::parse_json and decode_cbor stop at 64 levels, a sheet path is a defined name (255 characters at most)
fn encode_cbor_into(val: &CborValue, out: &mut Vec<u8>) {
    match val {
        CborValue::Unsigned(u) => write_cbor_head(out, 0, *u),
        CborValue::Negative(n) => {
            let arg = (-1 - *n) as u64;
            write_cbor_head(out, 1, arg);
        }
        CborValue::Bytes(b) => {
            write_cbor_head(out, 2, b.len() as u64);
            out.extend_from_slice(b);
        }
        CborValue::Text(s) => {
            write_cbor_head(out, 3, s.len() as u64);
            out.extend_from_slice(s.as_bytes());
        }
        CborValue::Array(items) => {
            write_cbor_head(out, 4, items.len() as u64);
            for item in items {
                encode_cbor_into(item, out);
            }
        }
        CborValue::Map(entries) => {
            write_cbor_head(out, 5, entries.len() as u64);
            for (k, v) in entries {
                encode_cbor_into(k, out);
                encode_cbor_into(v, out);
            }
        }
        CborValue::Tag(tag, inner) => {
            write_cbor_head(out, 6, *tag);
            encode_cbor_into(inner, out);
        }
        CborValue::Bool(false) => out.push(0xF4),
        CborValue::Bool(true) => out.push(0xF5),
        CborValue::Null => out.push(0xF6),
        CborValue::Float(f) => {
            out.push(0xFB);
            out.extend_from_slice(&f.to_be_bytes());
        }
    }
}

/// Parses an ISO/IEC 18013-5 `.mdoc` credential from hex or base64/base64url text.
pub fn parse_mdoc_text(
    input: &str,
    issuer_jwk_json: Option<&str>,
) -> Result<ParsedCredential, String> {
    parse_mdoc_bytes(&decode_mdoc_text(input)?, issuer_jwk_json)
}

/// Reads a single mdoc or single-document DeviceResponse for diagnostic comparisons.
pub fn parse_single_mdoc_text(
    input: &str,
    issuer_jwk_json: Option<&str>,
) -> Result<ParsedCredential, String> {
    parse_single_mdoc_bytes(&decode_mdoc_text(input)?, issuer_jwk_json)
}

/// Reads one binary mdoc without silently ignoring further presented documents.
pub fn parse_single_mdoc_bytes(
    bytes: &[u8],
    issuer_jwk_json: Option<&str>,
) -> Result<ParsedCredential, String> {
    let root = decode_cbor(bytes)?;
    if let Some(documents) = root.map_get("documents")
        && !documents.as_array().is_some_and(|docs| docs.len() == 1)
    {
        return Err("expected exactly one mDOC document".into());
    }
    let document = root.map_get("documents").and_then(CborValue::as_array)
        .map_or(&root, |docs| &docs[0]);
    if document.map_get("docType").and_then(CborValue::as_text).is_none() {
        return Err("missing mDOC docType".into());
    }
    parse_mdoc_document(&root, issuer_jwk_json, None)
}

pub(crate) fn decode_mdoc_text(input: &str) -> Result<Vec<u8>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("empty mDOC input".to_string());
    }
    if trimmed.bytes().all(|b| b.is_ascii_hexdigit() || b.is_ascii_whitespace()) {
        let hex_clean: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
        decode_hex(&hex_clean).ok_or_else(|| "invalid hex in mDOC input".to_string())
    } else {
        base64url_decode(trimmed)
            .or_else(|| base64_std_decode(trimmed))
            .ok_or_else(|| "mDOC input must be hex or base64/base64url".to_string())
    }
}

fn decode_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    let bytes = s.as_bytes();
    // limit-ok: sized from data already in memory (the string or bytes given), not from a number read from a file
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let hi = (pair[0] as char).to_digit(16)? as u8;
        let lo = (pair[1] as char).to_digit(16)? as u8;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn base64_std_decode(input: &str) -> Option<Vec<u8>> {
    let normalized = input
        .trim()
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_string();
    base64url_decode(&normalized)
}

/// Parses and verifies an ISO/IEC 18013-5 `.mdoc` (`DeviceResponse` or `Document`) from raw CBOR bytes.
/// The bytes a COSE_Sign1 signs: the `Sig_structure` `["Signature1", protected, external_aad, payload]` (RFC 9052 section 4.4).
pub fn cose_sign1_to_be_signed(protected: &[u8], external_aad: &[u8], payload: &[u8]) -> Vec<u8> {
    encode_cbor(&CborValue::Array(vec![
        CborValue::Text("Signature1".into()),
        CborValue::Bytes(protected.to_vec()),
        CborValue::Bytes(external_aad.to_vec()),
        CborValue::Bytes(payload.to_vec()),
    ]))
}

/// Unwraps a COSE_Sign1 CBOR value — either CBOR Tag 18 (`COSE_Sign1_Tagged`) or a bare
/// 4-element array — into its `[protected, unprotected, payload, signature]` slice.
pub fn unwrap_cose_sign1_array(cose: &CborValue) -> Option<&[CborValue]> {
    let inner = match cose {
        CborValue::Tag(18, inner) => inner.as_ref(),
        other => other,
    };
    inner.as_array().filter(|arr| arr.len() == 4)
}

/// Checks a COSE_Sign1 (tag 18 or bare) against a P-256 public JWK: `Some(true)` when it is ES256 (`alg` -7 in the protected header) and the
/// signature matches, `Some(false)` when it does not match, `None` when it is not an ES256 COSE_Sign1 with an attached payload.
pub fn verify_cose_sign1(cose: &CborValue, external_aad: &[u8], jwk_json: &str) -> Option<bool> {
    let [protected, _unprotected, payload, signature] = unwrap_cose_sign1_array(cose)? else {
        return None;
    };
    let protected = protected.as_bytes()?;
    let alg = decode_cbor(protected).ok()?.map_get_int(1).cloned();
    if alg != Some(CborValue::Negative(-7)) {
        return None;
    }
    let (payload, signature) = (payload.as_bytes()?, signature.as_bytes()?);
    let Ok(signature) = <[u8; 64]>::try_from(signature) else {
        return Some(false);
    };
    let (x, y) = parse_p256_public_coords_from_jwk(jwk_json)?;
    Some(verify_es256(&x, &y, &cose_sign1_to_be_signed(protected, external_aad, payload), &signature))
}

pub fn parse_mdoc_bytes(
    cbor_bytes: &[u8],
    issuer_jwk_json: Option<&str>,
) -> Result<ParsedCredential, String> {
    parse_mdoc_document(&decode_cbor(cbor_bytes)?, issuer_jwk_json, None)
}

fn parse_mdoc_document(
    root: &CborValue,
    issuer_jwk_json: Option<&str>,
    verifier: Option<&dyn crate::sd_jwt_mdoc::CoseDeviceVerifier>,
) -> Result<ParsedCredential, String> {
    let doc = if let Some(docs) = root.map_get("documents").and_then(CborValue::as_array) {
        docs.first()
            .ok_or_else(|| "mDOC DeviceResponse contains no documents".to_string())?
    } else {
        root
    };

    let outer_doc_type = doc.map_get("docType").and_then(CborValue::as_text);
    let mut doc_type = outer_doc_type
        .unwrap_or("org.iso.18013.5.1.mDL")
        .to_string();

    let issuer_signed = doc
        .map_get("issuerSigned")
        .ok_or_else(|| "missing issuerSigned in mDOC document".to_string())?;

    // Extract MSO valueDigests and verify COSE_Sign1 issuerAuth if present
    let mut mso_digests: BTreeMap<String, BTreeMap<i128, Vec<u8>>> = BTreeMap::new();
    let mut signature_valid: Option<bool> = None;

    if let Some(issuer_auth_val) = issuer_signed.map_get("issuerAuth") {
        let issuer_auth = unwrap_cose_sign1_array(issuer_auth_val)
            .ok_or_else(|| "mDOC issuerAuth must be a 4-element COSE_Sign1 array".to_string())?;
        let pb = issuer_auth[2]
            .as_bytes()
            .ok_or_else(|| "mDOC issuerAuth payload must be CBOR bytes".to_string())?;
        // MSO may be directly CBOR-encoded or wrapped in Tag(24, Bytes)
        let mso_raw = decode_cbor(pb)?;
        let mso = match mso_raw {
            CborValue::Tag(24, inner) => {
                let inner_bytes = inner
                    .as_bytes()
                    .ok_or_else(|| "mDOC MSO Tag(24) must wrap CBOR bytes".to_string())?;
                decode_cbor(inner_bytes)?
            }
            other => other,
        };
        match mso.map_get("digestAlgorithm").and_then(CborValue::as_text) {
            Some("SHA-256") => {}
            Some(other) => return Err(format!("unsupported mDOC MSO digestAlgorithm: {other}")),
            None => return Err("mDOC MSO missing digestAlgorithm".to_string()),
        }
        let mso_doc_type = mso
            .map_get("docType")
            .and_then(CborValue::as_text)
            .ok_or_else(|| "mDOC MSO missing docType".to_string())?;
        if let Some(outer) = outer_doc_type
            && outer != mso_doc_type
        {
            return Err(format!(
                "mDOC docType mismatch: document '{outer}' != MSO '{mso_doc_type}'"
            ));
        }
        doc_type = mso_doc_type.to_string();
        if let Some(CborValue::Map(ns_digests)) = mso.map_get("valueDigests") {
            for (ns_k, ns_v) in ns_digests {
                let ns_name = ns_k
                    .as_text()
                    .ok_or_else(|| "mDOC MSO valueDigests key must be text".to_string())?;
                let CborValue::Map(id_map) = ns_v else {
                    return Err("mDOC MSO valueDigests entry must be a CBOR map".to_string());
                };
                let mut inner_map = BTreeMap::new();
                for (id_k, digest_v) in id_map {
                    let id = match id_k {
                        CborValue::Unsigned(u) => *u as i128,
                        CborValue::Negative(n) => *n,
                        _ => {
                            return Err("mDOC MSO digestID key must be a CBOR integer".to_string());
                        }
                    };
                    let db = digest_v
                        .as_bytes()
                        .ok_or_else(|| "mDOC MSO digest value must be CBOR bytes".to_string())?;
                    inner_map.insert(id, db.to_vec());
                }
                mso_digests.insert(ns_name.to_string(), inner_map);
            }
        }

        // No issuer key given: the signature is not checked (K0072 D6-B).
        if let Some(v) = verifier {
            signature_valid = Some(verify_cose_sign1_with_verifier(issuer_auth_val, &[], v) == Some(true));
        } else if let Some(jwk) = issuer_jwk_json {
            signature_valid = Some(verify_cose_sign1(issuer_auth_val, &[], jwk) == Some(true));
        }
    } else if issuer_jwk_json.is_some() || verifier.is_some() {
        signature_valid = Some(false);
    }

    let name_spaces = issuer_signed
        .map_get("nameSpaces")
        .ok_or_else(|| "missing nameSpaces in mDOC issuerSigned".to_string())?;
    let CborValue::Map(ns_entries) = name_spaces else {
        return Err("mDOC nameSpaces must be a CBOR map".to_string());
    };

    let mut claims = Vec::new();
    let mut digests_verified = 0usize;
    let mut digests_total = 0usize;
    let mut seen_ids: BTreeSet<String> = BTreeSet::new();
    let mut seen_digests: BTreeSet<(String, i128)> = BTreeSet::new();

    for (ns_key, items_val) in ns_entries {
        let ns_name = ns_key
            .as_text()
            .ok_or_else(|| "mDOC nameSpaces key must be text".to_string())?;
        let items = items_val
            .as_array()
            .ok_or_else(|| "mDOC nameSpaces items must be a CBOR array".to_string())?;
        for tagged_item in items {
            let CborValue::Tag(24, inner) = tagged_item else {
                return Err("mDOC IssuerSignedItem must be wrapped in Tag(24)".to_string());
            };
            let raw = inner
                .as_bytes()
                .ok_or_else(|| "Tag(24) IssuerSignedItem must wrap bytes".to_string())?;
            let item_cbor = decode_cbor(raw)?;
            let item_bytes_for_hash = encode_cbor(tagged_item);

            let elem_id = item_cbor
                .map_get("elementIdentifier")
                .and_then(CborValue::as_text)
                .ok_or_else(|| "IssuerSignedItem missing elementIdentifier".to_string())?;
            let elem_val = item_cbor
                .map_get("elementValue")
                .ok_or_else(|| "IssuerSignedItem missing elementValue".to_string())?;

            let digest_id = item_cbor.map_get("digestID").and_then(|v| match v {
                CborValue::Unsigned(u) => Some(*u as i128),
                CborValue::Negative(n) => Some(*n),
                _ => None,
            });
            digests_total += 1;
            let digest_verified = if let Some(id) = digest_id
                && seen_digests.insert((ns_name.to_string(), id))
                && let Some(ns_map) = mso_digests.get(ns_name)
                && let Some(expected_digest) = ns_map.get(&id)
            {
                let actual = sha256(&item_bytes_for_hash);
                let ok = actual.as_slice() == expected_digest.as_slice();
                if ok {
                    digests_verified += 1;
                }
                Some(ok)
            } else {
                Some(false)
            };

            // Use clean elementIdentifier when unique across namespaces; prefix namespace if collision occurs
            let path = if seen_ids.insert(elem_id.to_string()) {
                elem_id.to_string()
            } else {
                format!("{ns_name}.{elem_id}")
            };

            claims.push(ParsedClaim {
                mdoc_element: Some((ns_name.to_string(), elem_id.to_string())),
                sd_jwt_path: None,
                path,
                value: elem_val.to_claim_value(),
                selective: true,
                disclose: true,
                digest_verified,
            });
        }
    }

    Ok(ParsedCredential {
        format: ParsedCredentialFormat::Mdoc,
        vct_or_doctype: doc_type,
        issuer: None,
        signature_valid,
        kb_sd_hash_valid: None,
        digests_verified,
        digests_total,
        unreferenced_disclosures: 0,
        repeated_disclosures: 0,
        claims,
    })
}

/// Verifies a `COSE_Sign1` structure using an arbitrary [`crate::sd_jwt_mdoc::CoseDeviceVerifier`].
fn verify_cose_sign1_with_verifier(
    cose: &CborValue,
    external_aad: &[u8],
    verifier: &dyn crate::sd_jwt_mdoc::CoseDeviceVerifier,
) -> Option<bool> {
    let fields = unwrap_cose_sign1_array(cose)?;
    let protected_bytes = fields[0].as_bytes()?;
    let protected_map = decode_cbor(protected_bytes).ok()?;
    let alg = protected_map
        .map_get_int(1)
        .and_then(crate::sd_jwt_mdoc::cose_int)?;
    if alg != verifier.cose_alg() {
        return Some(false);
    }
    let payload_bytes = fields[2].as_bytes()?;
    let sig_bytes = fields[3].as_bytes()?;
    let tbs = cose_sign1_to_be_signed(protected_bytes, external_aad, payload_bytes);
    Some(verifier.verify_cose_sig_structure(&tbs, sig_bytes))
}

/// Algorithm-agile variant of [`parse_mdoc_text`] accepting any [`crate::sd_jwt_mdoc::CoseDeviceVerifier`].
pub fn parse_mdoc_text_with_verifier(
    input: &str,
    verifier: Option<&dyn crate::sd_jwt_mdoc::CoseDeviceVerifier>,
) -> Result<ParsedCredential, String> {
    parse_mdoc_bytes_with_verifier(&decode_mdoc_text(input)?, verifier)
}

/// Algorithm-agile variant of [`parse_single_mdoc_bytes`] accepting an optional [`crate::sd_jwt_mdoc::CoseDeviceVerifier`].
pub fn parse_single_mdoc_bytes_with_verifier(
    bytes: &[u8],
    issuer_jwk_json: Option<&str>,
    verifier: Option<&dyn crate::sd_jwt_mdoc::CoseDeviceVerifier>,
) -> Result<ParsedCredential, String> {
    let root = decode_cbor(bytes)?;
    if let Some(documents) = root.map_get("documents")
        && !documents.as_array().is_some_and(|docs| docs.len() == 1)
    {
        return Err("expected exactly one mDOC document".into());
    }
    let document = root
        .map_get("documents")
        .and_then(CborValue::as_array)
        .map_or(&root, |docs| &docs[0]);
    if document.map_get("docType").and_then(CborValue::as_text).is_none() {
        return Err("missing mDOC docType".into());
    }
    parse_mdoc_document(&root, issuer_jwk_json, verifier)
}

/// Algorithm-agile variant of [`parse_mdoc_bytes`] accepting any [`crate::sd_jwt_mdoc::CoseDeviceVerifier`].
pub fn parse_mdoc_bytes_with_verifier(
    bytes: &[u8],
    verifier: Option<&dyn crate::sd_jwt_mdoc::CoseDeviceVerifier>,
) -> Result<ParsedCredential, String> {
    parse_mdoc_document(&decode_cbor(bytes)?, None, verifier)
}
