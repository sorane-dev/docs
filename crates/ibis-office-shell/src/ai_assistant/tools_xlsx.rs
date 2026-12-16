// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

impl BaseEditor {
    pub(super) fn execute_xlsx_tool(
        call: &ToolCall,
        turn: &mut AssistantTurn,
    ) -> (String, Option<Command>, String) {
        let name = call.function.name.as_str();
        let args = call.function.arguments.as_str();
        match name {
            "get_workbook_context" => {
                let context = Self::assistant_document_context(turn);
                (json!({ "active_sheet": context["active_name"], "selection": context["selection"], "table_comparison":context["table_comparison"] }).to_string(), None, "✓ get_workbook_context".into())
            }
            "select_range" => {
                let slide = match Self::resolve_ai_target_slide(turn, args) {
                    Ok(s) => s,
                    Err(e) => {
                        return (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ select_range: {e}"),
                        );
                    }
                };
                match parse_range_arg(args) {
                    Err(e) => (
                        json!({ "error": e }).to_string(),
                        None,
                        format!("✗ select_range: {e}"),
                    ),
                    Ok(range) => {
                        turn.active = slide;
                        turn.selection = Some(range);
                        turn.navigate = true;
                        let label = format_range(&range);
                        (
                            json!({ "ok": true, "selection": label }).to_string(),
                            None,
                            format!("✓ select_range ({label})"),
                        )
                    }
                }
            }
            "switch_sheet" => match parse_switch_sheet_arg(args) {
                Err(e) => (
                    json!({ "error": e }).to_string(),
                    None,
                    format!("✗ switch_sheet: {e}"),
                ),
                Ok(sheet_name) => {
                    let target = turn.draft
                        .presentation()
                        .workbook
                        .as_ref()
                        .and_then(|wb| {
                            resolve_sheet_slide(wb, Some(&sheet_name), turn.active).ok()
                        });
                    let Some(slide) = target else {
                        return (
                            json!({ "error": format!("sheet '{sheet_name}' not found") })
                                .to_string(),
                            None,
                            format!("✗ switch_sheet: '{sheet_name}' not found"),
                        );
                    };
                    turn.active = slide;
                    turn.selection = None;
                    turn.navigate = true;
                    (
                        json!({ "ok": true, "active_sheet": sheet_name }).to_string(),
                        None,
                        format!("✓ switch_sheet ({sheet_name})"),
                    )
                }
            },
            "insert_rows_or_cols" => {
                let slide = match Self::resolve_ai_target_slide(turn, args) {
                    Ok(s) => s,
                    Err(e) => {
                        return (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ insert_rows_or_cols: {e}"),
                        );
                    }
                };
                match parse_insert_axis_command(slide, args) {
                    Err(e) => (
                        json!({ "error": e }).to_string(),
                        None,
                        format!("✗ insert_rows_or_cols: {e}"),
                    ),
                    Ok(cmd) => (
                        json!({ "ok": true }).to_string(),
                        Some(cmd),
                        workbook_edit_label(turn, slide, args, "行または列を挿入"),
                    ),
                }
            }
            "delete_rows_or_cols" => {
                let slide = match Self::resolve_ai_target_slide(turn, args) {
                    Ok(s) => s,
                    Err(e) => {
                        return (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ delete_rows_or_cols: {e}"),
                        );
                    }
                };
                match parse_delete_axis_command(slide, args) {
                    Err(e) => (
                        json!({ "error": e }).to_string(),
                        None,
                        format!("✗ delete_rows_or_cols: {e}"),
                    ),
                    Ok(cmd) => (
                        json!({ "ok": true }).to_string(),
                        Some(cmd),
                        workbook_edit_label(turn, slide, args, "行または列を削除"),
                    ),
                }
            }
            "merge_cells" => {
                let slide = match Self::resolve_ai_target_slide(turn, args) {
                    Ok(s) => s,
                    Err(e) => {
                        return (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ merge_cells: {e}"),
                        );
                    }
                };
                match parse_merge_cells_command(slide, args) {
                    Err(e) => (
                        json!({ "error": e }).to_string(),
                        None,
                        format!("✗ merge_cells: {e}"),
                    ),
                    Ok(cmd) => (
                        json!({ "ok": true }).to_string(),
                        Some(cmd),
                        workbook_edit_label(turn, slide, args, "セルの結合を変更"),
                    ),
                }
            }
            "audit_formulas" => {
                let filter_sheet = match parse_sheet_arg(args) {
                    Ok(s) => s,
                    Err(e) => {
                        return (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ audit_formulas: {e}"),
                        );
                    }
                };
                let mut errors = Vec::new();
                for (index, slide) in turn.draft.presentation().slides.iter().enumerate() {
                    let Some(sheet) = sheet_of_slide(slide) else {
                        continue;
                    };
                    let sheet_name = slide
                        .name
                        .clone()
                        .unwrap_or_else(|| format!("Sheet{}", index + 1));
                    if let Some(ref target) = filter_sheet
                        && &sheet_name != target
                    {
                        continue;
                    }
                    for c in audit_sheet_errors(sheet, MAX_READ_CELLS) {
                        errors.push(json!({
                            "sheet": sheet_name,
                            "address": c.cell,
                            "value": c.text,
                            "formula": c.formula,
                        }));
                    }
                }
                let count = errors.len();
                (
                    json!({ "count": count, "errors": errors }).to_string(),
                    None,
                    format!("✓ audit_formulas ({count} errors)"),
                )
            }
            "set_axis_size" => {
                let slide = match Self::resolve_ai_target_slide(turn, args) {
                    Ok(s) => s,
                    Err(e) => {
                        return (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ set_axis_size: {e}"),
                        );
                    }
                };
                match parse_set_axis_size_command(slide, args) {
                    Err(e) => (
                        json!({ "error": e }).to_string(),
                        None,
                        format!("✗ set_axis_size: {e}"),
                    ),
                    Ok(cmd) => (
                        json!({ "ok": true }).to_string(),
                        Some(cmd),
                        workbook_edit_label(turn, slide, args, "行の高さまたは列の幅を変更"),
                    ),
                }
            }
            "set_cell_comment" => {
                let slide = match Self::resolve_ai_target_slide(turn, args) {
                    Ok(s) => s,
                    Err(e) => {
                        return (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ set_cell_comment: {e}"),
                        );
                    }
                };
                match parse_set_cell_comment_command(slide, args) {
                    Err(e) => (
                        json!({ "error": e }).to_string(),
                        None,
                        format!("✗ set_cell_comment: {e}"),
                    ),
                    Ok(cmd) => (
                        json!({ "ok": true }).to_string(),
                        Some(cmd),
                        workbook_edit_label(turn, slide, args, "セルのコメントを更新"),
                    ),
                }
            }
            "inspect_vc_bindings" => {
                let slide = match Self::resolve_ai_target_slide(turn, args) {
                    Ok(s) => s,
                    Err(e) => {
                        return (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ inspect_vc_bindings: {e}"),
                        );
                    }
                };
                match extract_sheet_claims(turn.draft.presentation(), slide) {
                    None => (
                        json!({
                            "bound": false,
                            "claims": [],
                            "disclosures": [],
                            "hint": "No SD-JWT bindings found. Use apply_vc_template, infer_vc_schema, or bind_vc_claim to set up VC bindings."
                        })
                        .to_string(),
                        None,
                        "✓ inspect_vc_bindings (0 claims)".to_string(),
                    ),
                    Some(bindings) => {
                        let claims: Vec<_> = bindings
                            .claims
                            .iter()
                            .map(|c| {
                                let source = match c.source {
                                    BindingSource::Cell { row, column } => {
                                        format!("cell:{}{}", column_letters(column), row + 1)
                                    }
                                    BindingSource::Control { shape } => {
                                        format!("control:{}", shape.0)
                                    }
                                };
                                json!({
                                    "path": c.path_str,
                                    "selective": c.selective,
                                    "disclose": c.disclose,
                                    "value": claim_value_to_json(&c.value),
                                    "source": source,
                                })
                            })
                            .collect();
                        let count = claims.len();
                        let has_vct = bindings.claims.iter().any(|c| c.path_str == "vct");
                        let has_iss = bindings.claims.iter().any(|c| c.path_str == "iss");
                        (
                            json!({
                                "bound": true,
                                "claim_count": count,
                                "has_vct": has_vct,
                                "has_iss": has_iss,
                                "claims": claims,
                            })
                            .to_string(),
                            None,
                            format!("✓ inspect_vc_bindings ({count} claims)"),
                        )
                    }
                }
            }
            "apply_vc_template" => {
                let parsed: Result<ApplyVcTemplateArgs, _> = serde_json::from_str(args);
                let kind = match parsed.map_err(|e| format!("invalid arguments: {e}")).and_then(|a| {
                    parse_vc_template_kind(&a.template).map(|k| (a.template, k))
                }) {
                    Ok(v) => v,
                    Err(e) => {
                        return (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ apply_vc_template: {e}"),
                        );
                    }
                };
                let slide = match Self::resolve_ai_target_slide(turn, args) {
                    Ok(s) => s,
                    Err(e) => {
                        return (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ apply_vc_template: {e}"),
                        );
                    }
                };
                let cmds = build_sd_jwt_template_commands(turn.draft.presentation(), slide, kind.1);
                (
                    json!({ "ok": true, "template": kind.0, "command_count": cmds.len() })
                        .to_string(),
                    Some(Command::Batch(cmds)),
                    format!("✓ apply_vc_template ({})", kind.0),
                )
            }
            "infer_vc_schema" => {
                let parsed: Result<InferVcSchemaArgs, _> = if args.trim().is_empty() {
                    Ok(InferVcSchemaArgs {
                        vct: None,
                        apply: false,
                    })
                } else {
                    serde_json::from_str(args)
                };
                let arg = match parsed {
                    Ok(a) => a,
                    Err(e) => {
                        return (
                            json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                            None,
                            format!("✗ infer_vc_schema: {e}"),
                        );
                    }
                };
                let slide = match Self::resolve_ai_target_slide(turn, args) {
                    Ok(s) => s,
                    Err(e) => {
                        return (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ infer_vc_schema: {e}"),
                        );
                    }
                };
                match SdJwtSchema::infer_from_sheet(turn.draft.presentation(), slide, arg.vct.as_deref())
                {
                    None => (
                        json!({ "error": "could not infer VC schema from this worksheet (ensure key-value labels/values or tables exist)" }).to_string(),
                        None,
                        "✗ infer_vc_schema: no inferable layout".to_string(),
                    ),
                    Some(schema) => {
                        let schema_json = schema.to_json_pretty();
                        let claim_count = schema.claims.len();
                        let cmd = if arg.apply {
                            let cmds = schema.build_sheet_commands(turn.draft.presentation(), slide);
                            Some(Command::Batch(cmds))
                        } else {
                            None
                        };
                        (
                            json!({
                                "ok": true,
                                "applied": arg.apply,
                                "claim_count": claim_count,
                                "schema_json": schema_json,
                            })
                            .to_string(),
                            cmd,
                            format!("✓ infer_vc_schema ({claim_count} claims, applied={})", arg.apply),
                        )
                    }
                }
            }
            "bind_vc_claim" => {
                let parsed: Result<BindVcClaimArgs, _> = serde_json::from_str(args);
                let arg = match parsed {
                    Ok(a) => a,
                    Err(e) => {
                        return (
                            json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                            None,
                            format!("✗ bind_vc_claim: {e}"),
                        );
                    }
                };
                let slide = match Self::resolve_ai_target_slide(turn, args) {
                    Ok(s) => s,
                    Err(e) => {
                        return (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ bind_vc_claim: {e}"),
                        );
                    }
                };
                let Some(range) = parse_cell_range(&arg.range) else {
                    return (
                        json!({ "error": format!("invalid cell range: {}", arg.range) }).to_string(),
                        None,
                        format!("✗ bind_vc_claim: invalid range {}", arg.range),
                    );
                };
                match bind_range_as_sd_claim_commands(
                    turn.draft.presentation(),
                    slide,
                    range,
                    &arg.claim_path,
                    arg.selective,
                ) {
                    None => (
                        json!({ "error": "invalid claim_path" }).to_string(),
                        None,
                        "✗ bind_vc_claim: invalid claim_path".to_string(),
                    ),
                    Some((full_name, cmds)) => (
                        json!({ "ok": true, "binding": full_name, "selective": arg.selective })
                            .to_string(),
                        Some(Command::Batch(cmds)),
                        format!("✓ bind_vc_claim ({full_name})"),
                    ),
                }
            }
            "issue_vc_preview" => {
                let parsed: Result<IssueVcPreviewArgs, _> = if args.trim().is_empty() {
                    Ok(IssueVcPreviewArgs {
                        format: None,
                        disclose_paths: None,
                        vct: None,
                        iss: None,
                        name_space: None,
                    })
                } else {
                    serde_json::from_str(args)
                };
                let arg = match parsed {
                    Ok(a) => a,
                    Err(e) => {
                        return (
                            json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                            None,
                            format!("✗ issue_vc_preview: {e}"),
                        );
                    }
                };
                let slide = match Self::resolve_ai_target_slide(turn, args) {
                    Ok(s) => s,
                    Err(e) => {
                        return (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ issue_vc_preview: {e}"),
                        );
                    }
                };
                let Some(mut bindings) = extract_sheet_claims(turn.draft.presentation(), slide) else {
                    return (
                        json!({ "error": "no SD-JWT bindings found on this worksheet" }).to_string(),
                        None,
                        "✗ issue_vc_preview: no bindings".to_string(),
                    );
                };
                if let Some(ref paths) = arg.disclose_paths {
                    let wanted: std::collections::BTreeSet<&str> =
                        paths.iter().map(String::as_str).collect();
                    for claim in &mut bindings.claims {
                        if claim.selective {
                            claim.disclose = wanted.contains(claim.path_str.as_str());
                        }
                    }
                }
                let disclosed_paths: Vec<_> = bindings
                    .claims
                    .iter()
                    .filter(|c| !c.selective || c.disclose)
                    .map(|c| c.path_str.clone())
                    .collect();
                let hidden_paths: Vec<_> = bindings
                    .claims
                    .iter()
                    .filter(|c| c.selective && !c.disclose)
                    .map(|c| c.path_str.clone())
                    .collect();

                let format = arg
                    .format
                    .as_deref()
                    .unwrap_or("sd-jwt")
                    .trim()
                    .to_ascii_lowercase();
                if format == "mdoc" {
                    let mut mdoc_opts = MdocOptions::default();
                    if let Some(vct) = arg.vct.filter(|s| !s.trim().is_empty()) {
                        mdoc_opts.doc_type = vct;
                    }
                    if let Some(ns) = arg.name_space.filter(|s| !s.trim().is_empty()) {
                        mdoc_opts.name_space = ns;
                    }
                    let (issuer_key, _) = match resolve_vc_issuer_key() {
                        Ok(pair) => pair,
                        Err(err) => {
                            return (
                                json!({ "ok": false, "error": err }).to_string(),
                                None,
                                format!("✗ issue_vc_preview: {err}"),
                            );
                        }
                    };
                    let mdoc = issue_mdoc(&bindings, &mdoc_opts, &issuer_key);
                    return (
                        json!({
                            "ok": true,
                            "format": "mdoc",
                            "doc_type": mdoc.doc_type,
                            "name_space": mdoc.name_space,
                            "total_items": mdoc.total_items,
                            "disclosed_items": mdoc.disclosed_items,
                            "disclosed_paths": disclosed_paths,
                            "hidden_paths": hidden_paths,
                            "mdoc_base64url_presentation": mdoc.base64url_presentation,
                            "mdoc_hex_presentation": mdoc.hex_presentation,
                            "mdoc_base64url_all_length": mdoc.base64url_all.len(),
                        })
                        .to_string(),
                        None,
                        format!("✓ issue_vc_preview (mdoc, {}/{} items)", mdoc.disclosed_items, mdoc.total_items),
                    );
                }

                let mut options = SdJwtOptions::default();
                if let Some(vct) = arg.vct.filter(|s| !s.trim().is_empty()) {
                    options.default_vct = Some(vct);
                }
                if let Some(iss) = arg.iss.filter(|s| !s.trim().is_empty()) {
                    options.default_iss = Some(iss);
                }
                let (issuer_key, _) = match resolve_vc_issuer_key() {
                    Ok(pair) => pair,
                    Err(err) => {
                        return (
                            json!({ "ok": false, "error": err }).to_string(),
                            None,
                            format!("✗ issue_vc_preview: {err}"),
                        );
                    }
                };
                let output = issue_sd_jwt(&bindings, &options, &issuer_key);
                let disc_count = output.disclosures.len();
                (
                    json!({
                        "ok": true,
                        "format": "sd-jwt",
                        "disclosures_total": disc_count,
                        "disclosed_paths": disclosed_paths,
                        "hidden_paths": hidden_paths,
                        "disclosed_claims": claim_value_to_json(&output.disclosed_claims),
                        "sd_jwt_presentation": output.sd_jwt_presentation,
                        "sd_jwt_all_length": output.sd_jwt_all.len(),
                    })
                    .to_string(),
                    None,
                    format!("✓ issue_vc_preview ({disc_count} disclosures)"),
                )
            }
            "parse_vc_token" => {
                let parsed: Result<ParseVcTokenArgs, _> = serde_json::from_str(args);
                let arg = match parsed {
                    Ok(a) => a,
                    Err(e) => {
                        return (
                            json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                            None,
                            format!("✗ parse_vc_token: {e}"),
                        );
                    }
                };
                let raw = arg.token.trim();
                let cred = if raw.contains('~') || raw.contains('.') {
                    parse_sd_jwt(raw, arg.issuer_jwk_json.as_deref())
                } else {
                    parse_mdoc_text(raw, arg.issuer_jwk_json.as_deref())
                };
                match cred {
                    Err(e) => (
                        json!({ "error": e }).to_string(),
                        None,
                        format!("✗ parse_vc_token: {e}"),
                    ),
                    Ok(parsed_cred) => {
                        let format = match parsed_cred.format {
                            ParsedCredentialFormat::SdJwt => "SD-JWT",
                            ParsedCredentialFormat::Mdoc => "mdoc",
                        };
                        let claims: Vec<_> = parsed_cred
                            .claims
                            .iter()
                            .map(|c| {
                                json!({
                                    "path": c.path,
                                    "value": claim_value_to_json(&c.value),
                                    "selective": c.selective,
                                    "disclose": c.disclose,
                                    "digest_verified": c.digest_verified,
                                })
                            })
                            .collect();
                        let cmd = if arg.import_to_sheet {
                            match Self::resolve_ai_target_slide(turn, args) {
                                Ok(slide) => {
                                    let cmds =
                                        parsed_cred.build_sheet_commands(turn.draft.presentation(), slide);
                                    Some(Command::Batch(cmds))
                                }
                                Err(e) => {
                                    return (
                                        json!({ "error": e }).to_string(),
                                        None,
                                        format!("✗ parse_vc_token: {e}"),
                                    );
                                }
                            }
                        } else {
                            None
                        };
                        let count = claims.len();
                        (
                            json!({
                                "ok": true,
                                "format": format,
                                "vct_or_doctype": parsed_cred.vct_or_doctype,
                                "issuer": parsed_cred.issuer,
                                "signature_valid": parsed_cred.signature_valid,
                                "kb_sd_hash_valid": parsed_cred.kb_sd_hash_valid,
                                "digests_verified": parsed_cred.digests_verified,
                                "digests_total": parsed_cred.digests_total,
                                "imported": arg.import_to_sheet,
                                "claims": claims,
                            })
                            .to_string(),
                            cmd,
                            format!("✓ parse_vc_token ({format}, {count} claims)"),
                        )
                    }
                }
            }
            "prepare_oid4vp_presentation" => {
                let parsed: Result<PrepareOid4vpArgs, _> = serde_json::from_str(args);
                let arg = match parsed {
                    Ok(a) => a,
                    Err(e) => {
                        return (
                            json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                            None,
                            format!("✗ prepare_oid4vp_presentation: {e}"),
                        );
                    }
                };
                let Some(req) = Oid4vpRequest::parse(&arg.request) else {
                    return (
                        json!({ "error": "invalid OID4VP request (expected openid4vp:// URL or JSON with client_id/nonce)" }).to_string(),
                        None,
                        "✗ prepare_oid4vp_presentation: invalid request".to_string(),
                    );
                };
                let slide = match Self::resolve_ai_target_slide(turn, args) {
                    Ok(s) => s,
                    Err(e) => {
                        return (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ prepare_oid4vp_presentation: {e}"),
                        );
                    }
                };
                let Some(mut bindings) = extract_sheet_claims(turn.draft.presentation(), slide) else {
                    return (
                        json!({ "error": "no SD-JWT bindings found on this worksheet" }).to_string(),
                        None,
                        "✗ prepare_oid4vp_presentation: no bindings".to_string(),
                    );
                };

                let available_paths: std::collections::BTreeSet<String> =
                    bindings.claims.iter().map(|c| c.path_str.clone()).collect();
                let mut matched_claims = Vec::new();
                let mut missing_claims = Vec::new();
                for req_path in &req.requested_claims {
                    if available_paths.contains(req_path) {
                        matched_claims.push(req_path.clone());
                    } else {
                        missing_claims.push(req_path.clone());
                    }
                }

                let cmd = if arg.apply_to_sheet && !req.requested_claims.is_empty() {
                    let req_refs: Vec<&str> =
                        req.requested_claims.iter().map(String::as_str).collect();
                    let cmds = bindings.set_disclose_commands(turn.draft.presentation(), &req_refs, true);
                    if cmds.is_empty() {
                        None
                    } else {
                        Some(Command::Batch(cmds))
                    }
                } else {
                    None
                };

                if !req.requested_claims.is_empty() {
                    let wanted: std::collections::BTreeSet<&str> =
                        req.requested_claims.iter().map(String::as_str).collect();
                    for claim in &mut bindings.claims {
                        if claim.selective {
                            claim.disclose = wanted.contains(claim.path_str.as_str());
                        }
                    }
                }

                let use_mdoc = match arg
                    .format
                    .as_deref()
                    .map(|s| s.trim().to_ascii_lowercase())
                    .as_deref()
                {
                    Some("mdoc" | "mso_mdoc") => true,
                    Some("sd-jwt" | "sd_jwt" | "vc+sd-jwt" | "dc+sd-jwt") => false,
                    Some(other) => {
                        return (
                            json!({ "error": format!("unsupported OID4VP format '{other}' (expected 'sd-jwt' or 'mdoc')") }).to_string(),
                            None,
                            format!("✗ prepare_oid4vp_presentation: unsupported format {other}"),
                        );
                    }
                    None => {
                        let lower = arg.request.to_ascii_lowercase();
                        lower.contains("mso_mdoc") || lower.contains("org.iso.18013")
                    }
                };

                let disclosed_paths: Vec<_> = bindings
                    .claims
                    .iter()
                    .filter(|c| !c.selective || c.disclose)
                    .map(|c| c.path_str.clone())
                    .collect();
                let hidden_paths: Vec<_> = bindings
                    .claims
                    .iter()
                    .filter(|c| c.selective && !c.disclose)
                    .map(|c| c.path_str.clone())
                    .collect();
                let req_count = req.requested_claims.len();
                let (issuer_key, _) = match resolve_vc_issuer_key() {
                    Ok(pair) => pair,
                    Err(err) => {
                        return (
                            json!({ "ok": false, "error": err }).to_string(),
                            None,
                            format!("✗ prepare_oid4vp_presentation: {err}"),
                        );
                    }
                };

                if use_mdoc {
                    let mut mdoc_opts = MdocOptions::default();
                    if let Some(vct) = bindings
                        .claim("vct")
                        .and_then(|c| c.value.as_str())
                        .filter(|s| !s.trim().is_empty())
                    {
                        mdoc_opts.doc_type = vct.to_string();
                    }
                    if let Some(ns) = arg.name_space.filter(|s| !s.trim().is_empty()) {
                        mdoc_opts.name_space = ns;
                    }
                    let mdoc = issue_mdoc(&bindings, &mdoc_opts, &issuer_key);
                    return (
                        json!({
                            "ok": true,
                            "format": "mso_mdoc",
                            "doc_type": mdoc.doc_type,
                            "name_space": mdoc.name_space,
                            "client_id": req.client_id,
                            "nonce": req.nonce,
                            "response_uri": req.response_uri,
                            "requested_claims": req.requested_claims,
                            "matched_claims": matched_claims,
                            "missing_claims": missing_claims,
                            "disclosed_paths": disclosed_paths,
                            "hidden_paths": hidden_paths,
                            "applied_to_sheet": cmd.is_some(),
                            "disclosed_items": mdoc.disclosed_items,
                            "total_items": mdoc.total_items,
                            "vp_token": mdoc.base64url_presentation,
                            "device_response_base64url": mdoc.base64url_presentation,
                            "device_response_hex": mdoc.hex_presentation,
                        })
                        .to_string(),
                        cmd,
                        format!(
                            "✓ prepare_oid4vp_presentation (mso_mdoc, aud={}, {req_count} requested)",
                            req.client_id
                        ),
                    );
                }

                let (holder_key, _) = match resolve_vc_holder_key() {
                    Ok(pair) => pair,
                    Err(err) => {
                        return (
                            json!({ "ok": false, "error": err }).to_string(),
                            None,
                            format!("✗ prepare_oid4vp_presentation: {err}"),
                        );
                    }
                };
                let mut options = SdJwtOptions::default();
                options.holder_public_jwk = Some(holder_key.to_public_jwk());
                let output = issue_sd_jwt(&bindings, &options, &issuer_key);
                let issued_at = (crate::clock::unix_millis() / 1000) as i64;
                let kb = output.attach_key_binding(&req.client_id, &req.nonce, issued_at, &holder_key);

                (
                    json!({
                        "ok": true,
                        "format": "vc+sd-jwt",
                        "client_id": req.client_id,
                        "nonce": req.nonce,
                        "response_uri": req.response_uri,
                        "requested_claims": req.requested_claims,
                        "matched_claims": matched_claims,
                        "missing_claims": missing_claims,
                        "disclosed_paths": disclosed_paths,
                        "hidden_paths": hidden_paths,
                        "applied_to_sheet": cmd.is_some(),
                        "sd_hash": kb.sd_hash,
                        "vp_token": kb.vp_token,
                    })
                    .to_string(),
                    cmd,
                    format!(
                        "✓ prepare_oid4vp_presentation (sd-jwt, aud={}, {req_count} requested)",
                        req.client_id
                    ),
                )
            }
            "get_vc_public_keys" => {
                let which = serde_json::from_str::<GetVcPublicKeysArgs>(args)
                    .ok()
                    .and_then(|a| a.which)
                    .unwrap_or_else(|| "all".to_string());
                match vc_public_keys_json(&which) {
                    Ok(payload) => (
                        payload.to_string(),
                        None,
                        format!("✓ get_vc_public_keys ({which})"),
                    ),
                    Err(e) => (
                        json!({ "error": e }).to_string(),
                        None,
                        format!("✗ get_vc_public_keys: {e}"),
                    ),
                }
            }
            other => (
                json!({ "error": format!("unknown tool: {other}") }).to_string(),
                None,
                format!("✗ {other}: unknown tool"),
            ),
        }
    }
}
