// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Thin AI-assistant adapter over [`sorane_egov_filing`] for inspecting and filling
//! e-Gov skeleton XML forms on both desktop and WASM.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use sorane_egov_filing::{DynamicFormSchema, fill_skeleton_xml};

pub(crate) fn inspect_egov_form(
    xml: &str,
    xsd: Option<&str>,
    proc_id: Option<&str>,
) -> Result<Value, String> {
    let mut schema =
        DynamicFormSchema::from_skeleton_xml(xml.as_bytes()).map_err(|e| e.to_string())?;
    let matched_proc_id = schema.apply_matching_procedure_profile(proc_id);
    if let Some(xsd_str) = xsd
        && !xsd_str.trim().is_empty()
    {
        schema
            .apply_xsd_bytes(xsd_str.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let markdown_summary = schema.to_markdown_summary(&BTreeMap::new());
    Ok(json!({
        "root_name": schema.root_name,
        "matched_proc_id": matched_proc_id,
        "field_count": schema.fields.len(),
        "repeatable_groups": schema.repeatable_groups,
        "fields": schema.fields,
        "markdown_summary": markdown_summary,
    }))
}

pub(crate) fn fill_egov_form(
    xml: &str,
    xsd: Option<&str>,
    proc_id: Option<&str>,
    vc_claims: Option<&BTreeMap<String, String>>,
    values: Option<&BTreeMap<String, String>>,
) -> Result<Value, String> {
    let mut schema =
        DynamicFormSchema::from_skeleton_xml(xml.as_bytes()).map_err(|e| e.to_string())?;
    schema.apply_matching_procedure_profile(proc_id);
    if let Some(xsd_str) = xsd
        && !xsd_str.trim().is_empty()
    {
        schema
            .apply_xsd_bytes(xsd_str.as_bytes())
            .map_err(|e| e.to_string())?;
    }

    let mut merged = BTreeMap::new();
    if let Some(claims) = vc_claims {
        merged.extend(schema.bind_vc_claims(claims));
    }
    if let Some(explicit) = values {
        for (k, v) in explicit {
            merged.insert(k.clone(), v.clone());
        }
    }

    let validation_issues = schema.validate_values(&merged);
    let markdown_summary = schema.to_markdown_summary(&merged);
    let filled_bytes = fill_skeleton_xml(xml.as_bytes(), &merged).map_err(|e| e.to_string())?;
    let filled_xml = String::from_utf8(filled_bytes).map_err(|e| e.to_string())?;

    Ok(json!({
        "filled_xml": filled_xml,
        "validation_issues": validation_issues,
        "markdown_summary": markdown_summary,
    }))
}

pub(crate) fn inspect_etax_deduction(xml_docs: &[String]) -> Result<Value, String> {
    if xml_docs.is_empty() {
        return Err("provide at least one deduction XML string".into());
    }
    let slices: Vec<&[u8]> = xml_docs.iter().map(|s| s.as_bytes()).collect();
    let report = sorane_etax::inspect_etax_certificates(&slices).map_err(|e| e.to_string())?;
    serde_json::to_value(report).map_err(|e| e.to_string())
}

pub(crate) fn build_etax_xtx(
    domain: Option<&str>,
    vc_claims: Option<&BTreeMap<String, String>>,
    header: Option<sorane_etax::EtaxHeader>,
    forms: Vec<(String, String)>,
    drafts: Option<Vec<sorane_etax::EtaxFormDraft>>,
    auto_koa110_year: Option<u16>,
    certificate_xmls: Option<&[String]>,
) -> Result<Value, String> {
    let domain_str = domain.unwrap_or("shotoku");
    let is_eltax = domain_str == "eltax";
    let dom = match domain_str {
        "shotoku" | "eltax" => sorane_etax::TaxDomain::Shotoku,
        "hojin" => sorane_etax::TaxDomain::Hojin,
        "shohi" => sorane_etax::TaxDomain::Shohi,
        "shinsei" => sorane_etax::TaxDomain::Shinsei,
        "kyotsu" => sorane_etax::TaxDomain::Kyotsu,
        other => return Err(format!("invalid e-Tax/eLTAX domain: {other}")),
    };
    let resolved_header = if let Some(h) = header {
        h
    } else if let Some(claims) = vc_claims {
        sorane_etax::EtaxHeader::from_vc_claims(claims)
    } else {
        return Err("provide either 'header' or 'vc_claims'".into());
    };
    let mut content_forms = Vec::new();
    if let Some(tax_year) = auto_koa110_year {
        let cert_slices: Vec<&[u8]> = certificate_xmls
            .unwrap_or(&[])
            .iter()
            .map(String::as_bytes)
            .collect();
        let draft = sorane_etax::IncomeTaxDraft::from_mixed_xmls(tax_year, &cert_slices)
            .map_err(|e| e.to_string())?;
        content_forms.push(sorane_etax::XtxContentForm {
            form_id: "KOA110".to_string(),
            xml_fragment: draft.build_koa110_fragment(),
        });
    }
    if let Some(draft_list) = drafts {
        for d in draft_list {
            content_forms.push(d.to_xtx_content_form());
        }
    }
    for (form_id, xml_fragment) in forms {
        content_forms.push(sorane_etax::XtxContentForm {
            form_id,
            xml_fragment,
        });
    }
    if content_forms.is_empty() {
        return Err("provide at least one of 'forms', 'drafts', or 'auto_koa110_year'".into());
    }
    let (xtx_bytes, validation, handoff) = if is_eltax {
        let pkg = sorane_etax::EltaxPackage {
            header: sorane_etax::EltaxHeader::from_etax_header(&resolved_header),
            forms: content_forms,
        };
        let bytes = pkg.build_unsigned_xml().map_err(|e| e.to_string())?;
        let val = sorane_etax::validate_eltax_xml(&bytes).map_err(|e| e.to_string())?;
        (
            bytes,
            val,
            "PCdesk（WEB 版）の外部データ取り込みから生成した eLTAX XML を読み込んで提出できます。",
        )
    } else {
        let pkg = sorane_etax::XtxPackage {
            domain: dom,
            header: resolved_header,
            forms: content_forms,
        };
        let bytes = pkg.build_unsigned_xml().map_err(|e| e.to_string())?;
        let val = sorane_etax::validate_xtx_xml(&bytes).map_err(|e| e.to_string())?;
        (
            bytes,
            val,
            "e-Tax ソフト（WEB 版）の「作成済みデータの送信」から生成した .xtx ファイルを読み込んで送信できます（未署名の場合は WEB 版上または sorane-card etax-build --sign で JPKI 署名を付与してください）。",
        )
    };
    let markdown_preview = ibis_formats::etax::to_markdown(&xtx_bytes).ok();
    let xtx_xml = String::from_utf8(xtx_bytes).map_err(|e| e.to_string())?;
    Ok(json!({
        "xtx_xml": xtx_xml,
        "validation": validation,
        "markdown_preview": markdown_preview,
        "handoff": handoff,
    }))
}

pub(crate) fn jpo_build_patent(
    title: &str,
    applicant_name: &str,
    markdown: &str,
) -> Result<Value, String> {
    let draft = sorane_egov_filing::JpoPatentDraft::from_markdown(title, applicant_name, markdown);
    let issues = draft.validate();
    let st96_bytes = draft.build_st96_xml().map_err(|e| e.to_string())?;
    let markdown_preview = ibis_formats::jpo_xml::to_markdown(&st96_bytes).ok();
    let st96_xml = String::from_utf8(st96_bytes).map_err(|e| e.to_string())?;
    let internet_shutsugan_html = draft.build_internet_shutsugan_html();
    Ok(json!({
        "st96_xml": st96_xml,
        "internet_shutsugan_html": internet_shutsugan_html,
        "issues": issues,
        "markdown_preview": markdown_preview,
    }))
}

pub(crate) fn cals_build_delivery(
    meta: sorane_egov_filing::CalsProjectMeta,
    drawings: Vec<sorane_egov_filing::CalsDrawingEntry>,
    photos: Vec<sorane_egov_filing::CalsPhotoEntry>,
    reports: Vec<sorane_egov_filing::CalsReportEntry>,
) -> Result<Value, String> {
    let pkg = sorane_egov_filing::CalsDeliveryPackage {
        meta,
        drawings,
        photos,
        reports,
    };
    let preflight = pkg.preflight();
    let index_c_xml = pkg.build_index_c_xml();
    let drawing_xml = pkg.build_drawing_xml();
    let photo_xml = pkg.build_photo_xml();
    let markdown_preview = ibis_formats::cals_xml::to_markdown(index_c_xml.as_bytes()).ok();
    Ok(json!({
        "preflight": preflight,
        "index_c_xml": index_c_xml,
        "drawing_xml": drawing_xml,
        "photo_xml": photo_xml,
        "markdown_preview": markdown_preview,
    }))
}

pub(crate) fn pmda_build_filing(
    fd: Option<sorane_egov_filing::FdApplicationDraft>,
    ectd: Option<sorane_egov_filing::EctdSequencePackage>,
) -> Result<Value, String> {
    if fd.is_none() && ectd.is_none() {
        return Err("provide at least one of 'fd' or 'ectd'".into());
    }
    let fd_result = if let Some(f) = fd {
        let issues = f.validate();
        let xml = String::from_utf8(f.build_fd_xml().map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        Some(json!({ "xml": xml, "issues": issues }))
    } else {
        None
    };
    let ectd_result = ectd.map(|pkg| {
        let preflight = pkg.preflight();
        let index_xml = pkg.build_index_xml();
        let jp_regional_xml = pkg.build_jp_regional_xml();
        json!({
            "preflight": preflight,
            "index_xml": index_xml,
            "jp_regional_xml": jp_regional_xml,
        })
    });
    Ok(json!({
        "fd": fd_result,
        "ectd": ectd_result,
    }))
}

pub(crate) fn moj_build_registration(
    draft: sorane_egov_filing::MojRegistrationDraft,
) -> Result<Value, String> {
    let preflight = draft.preflight();
    let xml = String::from_utf8(draft.build_registration_xml().map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "preflight": preflight,
        "registration_xml": xml,
        "handoff": "法務局「登記・供託オンライン申請システム（申請用総合ソフト）」へ XML と署名済み添付 PDF を読み込んで提出できます。",
    }))
}
