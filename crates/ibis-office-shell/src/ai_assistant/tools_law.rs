// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;

impl BaseEditor {
    pub(super) fn execute_law_tool(
        call: &ToolCall,
        turn: &AssistantTurn,
        baseline: &mut Option<(String, String)>,
    ) -> (String, Option<Command>, String) {
        let name = call.function.name.as_str();
        let args = call.function.arguments.as_str();
        match name {
            "export_active_lawtext" => {
                match ibis_lawtext::export_presentation_to_lawtext(turn.draft.presentation()) {
                    Ok(lt) => match ibis_lawtext::parse_lawtext(&lt) {
                        Ok(doc) => (
                            json!({
                                "law_title": doc.law_title,
                                "law_num": doc.law_num,
                                "lawtext": lt,
                            })
                            .to_string(),
                            None,
                            "✓ export_active_lawtext".to_string(),
                        ),
                        Err(e) => (
                            json!({ "error": e.to_string(), "lawtext": lt }).to_string(),
                            None,
                            format!("✗ export_active_lawtext: {e}"),
                        ),
                    },
                    Err(e) => (
                        json!({ "error": e.to_string() }).to_string(),
                        None,
                        format!("✗ export_active_lawtext: {e}"),
                    ),
                }
            }
            "generate_lawtext_5set" => {
                let parsed: Result<GenerateLawtext5SetArgs, _> = serde_json::from_str(args);
                match parsed {
                    Err(e) => (
                        json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                        None,
                        format!("✗ generate_lawtext_5set: {e}"),
                    ),
                    Ok(a) => {
                        let old_src = a
                            .old_lawtext
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .or_else(|| {
                                baseline.as_ref().map(|(_, s)| s.as_str())
                            });
                        let Some(old_str) = old_src else {
                            return (
                                json!({ "error": "old_lawtext が指定されていません。現行法令を取得するか、old_lawtext を渡してください。" }).to_string(),
                                None,
                                "✗ generate_lawtext_5set: missing old_lawtext".to_string(),
                            );
                        };
                        let new_doc = match a.new_lawtext.as_deref() {
                            Some(text) => parse_law_input_str(text),
                            None => presentation_law(turn.draft.presentation()),
                        };
                        let sources = a.reference_laws.as_deref().unwrap_or_default()
                            .iter()
                            .map(|text| parse_law_input_str(text))
                            .collect::<Result<Vec<_>, _>>();
                        match (parse_law_input_str(old_str), new_doc, sources) {
                            (Ok(old), Ok(new), Ok(sources)) => {
                                let opts = ibis_lawtext::ShinkyuOptions {
                                    new_on_left: !a.old_on_left.unwrap_or(false),
                                    ..Default::default()
                                };
                                let pkg = ibis_lawtext::build_5set_package_with_sources(
                                    &old,
                                    &new,
                                    a.policy_memo.as_deref().unwrap_or(""),
                                    &opts,
                                    &sources,
                                );
                                let exact = pkg.aratame_verification.is_exact_match;
                                (
                                    pkg.to_json_value().to_string(),
                                    None,
                                    format!("✓ generate_lawtext_5set (aratame_exact={exact})"),
                                )
                            }
                            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => (
                                json!({ "error": e }).to_string(),
                                None,
                                format!("✗ generate_lawtext_5set: {e}"),
                            ),
                        }
                    }
                }
            }
            "verify_lawtext_aratame" => {
                let parsed: Result<VerifyLawtextAratameArgs, _> = serde_json::from_str(args);
                match parsed {
                    Err(e) => (
                        json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                        None,
                        format!("✗ verify_lawtext_aratame: {e}"),
                    ),
                    Ok(a) => {
                        let old_src = a
                            .old_lawtext
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .or_else(|| {
                                baseline.as_ref().map(|(_, s)| s.as_str())
                            });
                        let Some(old_str) = old_src else {
                            return (
                                json!({ "error": "old_lawtext が指定されていません" }).to_string(),
                                None,
                                "✗ verify_lawtext_aratame: missing old_lawtext".to_string(),
                            );
                        };
                        match (
                        parse_law_input_str(old_str),
                        match a.expected_new_lawtext.as_deref() {
                            Some(s) => parse_law_input_str(s),
                            None => presentation_law(turn.draft.presentation()),
                        },
                    ) {
                        (Ok(old_doc), Ok(new_doc)) => {
                            let res = ibis_lawtext::verify_aratame(
                                &old_doc,
                                &a.aratame_text,
                                &new_doc,
                            );
                            let exact = res.is_exact_match;
                            (
                                res.to_json_value().to_string(),
                                None,
                                format!("✓ verify_lawtext_aratame (exact={exact})"),
                            )
                        }
                        (Err(e), _) | (_, Err(e)) => (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ verify_lawtext_aratame: {e}"),
                        ),
                    }
                    }
                }
            }
            "lint_lawtext" => {
                let parsed: Result<LintLawtextArgs, _> = serde_json::from_str(args);
                match parsed {
                    Err(e) => (
                        json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                        None,
                        format!("✗ lint_lawtext: {e}"),
                    ),
                    Ok(a) => {
                        let new_res = match a.new_lawtext.as_deref() {
                            Some(s) => parse_law_input_str(s),
                            None => presentation_law(turn.draft.presentation()),
                        };
                        let old_src = a
                            .old_lawtext
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .or_else(|| {
                                baseline.as_ref().map(|(_, s)| s.as_str())
                            });
                        let old_res = old_src.map(parse_law_input_str).transpose();
                        match (old_res, new_res) {
                            (Ok(old_opt), Ok(new_doc)) => {
                                let report = match old_opt.as_ref() {
                                    Some(old_doc) => {
                                        ibis_lawtext::lint_amendment(old_doc, &new_doc)
                                    }
                                    None => ibis_lawtext::lint_law(&new_doc),
                                };
                                let errs = report.error_count;
                                let warns = report.warning_count;
                                (
                                    json!({
                                        "report": report.to_json_value(),
                                        "markdown": report.to_markdown(),
                                    })
                                    .to_string(),
                                    None,
                                    format!("✓ lint_lawtext ({errs} errors, {warns} warnings)"),
                                )
                            }
                            (Err(e), _) | (_, Err(e)) => (
                                json!({ "error": e }).to_string(),
                                None,
                                format!("✗ lint_lawtext: {e}"),
                            ),
                        }
                    }
                }
            }
            "fetch_egov_law" => {
                let parsed: Result<FetchEgovLawArgs, _> = serde_json::from_str(args);
                match parsed {
                    Err(e) => (
                        json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                        None,
                        format!("✗ fetch_egov_law: {e}"),
                    ),
                    Ok(a) => match crate::egov_law_client::fetch_egov_law_xml(
                        a.law_title.as_deref(),
                        a.law_num.as_deref(),
                        a.law_revision_id.as_deref().or(a.law_id.as_deref()),
                    ) {
                        Ok(law) => match ibis_lawtext::parse_law_xml(&law.xml) {
                            Ok(doc) => {
                                let lt = ibis_lawtext::to_lawtext(&doc);
                                let set_baseline = a.set_as_baseline.unwrap_or(true);
                                if set_baseline {
                                    *baseline = Some((format!("{}.xml", doc.law_title), law.xml));
                                }
                                (
                                    json!({
                                        "law_id": law.law_id,
                                        "law_revision_id": law.revision,
                                        "source_url": law.source_url,
                                        "law_title": if doc.law_title.is_empty() { law.title } else { doc.law_title },
                                        "law_num": doc.law_num,
                                        "set_as_baseline": set_baseline,
                                        "lawtext": lt,
                                    })
                                    .to_string(),
                                    None,
                                    format!("✓ fetch_egov_law ({})", law.revision),
                                )
                            }
                            Err(e) => (
                                json!({ "error": e.to_string() }).to_string(),
                                None,
                                format!("✗ fetch_egov_law parse: {e}"),
                            ),
                        },
                        Err(e) => (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ fetch_egov_law: {e}"),
                        ),
                    },
                }
            }
            "egov_inspect_form" => {
                match serde_json::from_str::<EgovInspectFormArgs>(args) {
                    Err(e) => (
                        json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                        None,
                        format!("✗ egov_inspect_form: {e}"),
                    ),
                    Ok(a) => match crate::egov_form_assistant::inspect_egov_form(
                        &a.xml,
                        a.xsd.as_deref(),
                        a.proc_id.as_deref(),
                    ) {
                        Ok(val) => (val.to_string(), None, "✓ egov_inspect_form".to_string()),
                        Err(e) => (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ egov_inspect_form: {e}"),
                        ),
                    },
                }
            }
            "egov_fill_form" => {
                match serde_json::from_str::<EgovFillFormArgs>(args) {
                    Err(e) => (
                        json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                        None,
                        format!("✗ egov_fill_form: {e}"),
                    ),
                    Ok(a) => match crate::egov_form_assistant::fill_egov_form(
                        &a.xml,
                        a.xsd.as_deref(),
                        a.proc_id.as_deref(),
                        a.vc_claims.as_ref(),
                        a.values.as_ref(),
                    ) {
                        Ok(val) => (val.to_string(), None, "✓ egov_fill_form".to_string()),
                        Err(e) => (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ egov_fill_form: {e}"),
                        ),
                    },
                }
            }
            "etax_inspect_deduction" => {
                match serde_json::from_str::<EtaxInspectDeductionArgs>(args) {
                    Err(e) => (
                        json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                        None,
                        format!("✗ etax_inspect_deduction: {e}"),
                    ),
                    Ok(a) => match crate::egov_form_assistant::inspect_etax_deduction(&a.xml_docs) {
                        Ok(val) => (val.to_string(), None, "✓ etax_inspect_deduction".to_string()),
                        Err(e) => (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ etax_inspect_deduction: {e}"),
                        ),
                    },
                }
            }
            "etax_build_xtx" => {
                match serde_json::from_str::<EtaxBuildXtxArgs>(args) {
                    Err(e) => (
                        json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                        None,
                        format!("✗ etax_build_xtx: {e}"),
                    ),
                    Ok(a) => {
                        let forms = a.forms.into_iter().map(|f| (f.form_id, f.xml)).collect();
                        match crate::egov_form_assistant::build_etax_xtx(
                            a.domain.as_deref(),
                            a.vc_claims.as_ref(),
                            a.header,
                            forms,
                            a.drafts,
                            a.auto_koa110_year,
                            a.certificate_xmls.as_deref(),
                        ) {
                            Ok(val) => (val.to_string(), None, "✓ etax_build_xtx".to_string()),
                            Err(e) => (
                                json!({ "error": e }).to_string(),
                                None,
                                format!("✗ etax_build_xtx: {e}"),
                            ),
                        }
                    }
                }
            }
            "jpo_build_patent" => {
                match serde_json::from_str::<crate::ai_tools::JpoBuildPatentArgs>(args) {
                    Err(e) => (
                        json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                        None,
                        format!("✗ jpo_build_patent: {e}"),
                    ),
                    Ok(a) => match crate::egov_form_assistant::jpo_build_patent(
                        &a.title,
                        &a.applicant_name,
                        &a.markdown,
                    ) {
                        Ok(val) => (val.to_string(), None, "✓ jpo_build_patent".to_string()),
                        Err(e) => (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ jpo_build_patent: {e}"),
                        ),
                    },
                }
            }
            "cals_build_delivery" => {
                match serde_json::from_str::<crate::ai_tools::CalsBuildDeliveryArgs>(args) {
                    Err(e) => (
                        json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                        None,
                        format!("✗ cals_build_delivery: {e}"),
                    ),
                    Ok(a) => match crate::egov_form_assistant::cals_build_delivery(
                        a.meta,
                        a.drawings,
                        a.photos,
                        a.reports,
                    ) {
                        Ok(val) => (val.to_string(), None, "✓ cals_build_delivery".to_string()),
                        Err(e) => (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ cals_build_delivery: {e}"),
                        ),
                    },
                }
            }
            "pmda_build_filing" => {
                match serde_json::from_str::<crate::ai_tools::PmdaBuildFilingArgs>(args) {
                    Err(e) => (
                        json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                        None,
                        format!("✗ pmda_build_filing: {e}"),
                    ),
                    Ok(a) => match crate::egov_form_assistant::pmda_build_filing(a.fd, a.ectd) {
                        Ok(val) => (val.to_string(), None, "✓ pmda_build_filing".to_string()),
                        Err(e) => (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ pmda_build_filing: {e}"),
                        ),
                    },
                }
            }
            "moj_build_registration" => {
                match serde_json::from_str::<crate::ai_tools::MojBuildRegistrationArgs>(args) {
                    Err(e) => (
                        json!({ "error": format!("invalid arguments: {e}") }).to_string(),
                        None,
                        format!("✗ moj_build_registration: {e}"),
                    ),
                    Ok(a) => match crate::egov_form_assistant::moj_build_registration(a.draft) {
                        Ok(val) => (val.to_string(), None, "✓ moj_build_registration".to_string()),
                        Err(e) => (
                            json!({ "error": e }).to_string(),
                            None,
                            format!("✗ moj_build_registration: {e}"),
                        ),
                    },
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
