use std::collections::BTreeMap;
use std::fs;

use serde_json::{Value, json};
use sorane_egov_filing::{
    AttachmentEntry, DynamicFormSchema, FormEntry, PackageManifest, SignatureMode,
    fill_skeleton_xml, search_procedure_profiles,
};

use crate::paths;
use crate::service::Args;
use crate::{Service, ToolError};

pub(super) fn list_egov_procedures_tool(
    _service: &mut Service,
    args: &Value,
) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &["keyword", "category"])?;
    let keyword = args.opt_str("keyword")?;
    let category = args.opt_str("category")?;
    let results = search_procedure_profiles(keyword, category);
    Ok(json!({
        "count": results.len(),
        "procedures": results,
    }))
}

pub(super) fn inspect_etax_deduction_tool(
    service: &mut Service,
    args: &Value,
) -> Result<Value, ToolError> {
    crate::edit::only_known(
        args,
        &["path", "paths", "include_binding_payload", "crosswalk_preset"],
    )?;
    let include_binding_payload = args
        .get("include_binding_payload")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let crosswalk_preset = args.opt_str("crosswalk_preset")?;
    let mut raw_paths: Vec<String> = Vec::new();
    if let Some(p) = args.opt_str("path")? {
        raw_paths.push(p.to_string());
    }
    if let Some(arr) = args.get("paths") {
        let items = arr
            .as_array()
            .ok_or_else(|| ToolError::new("invalid_params", "'paths' must be an array"))?;
        for item in items {
            let s = item
                .as_str()
                .ok_or_else(|| ToolError::new("invalid_params", "each path must be a string"))?;
            raw_paths.push(s.to_string());
        }
    }
    if raw_paths.is_empty() {
        return Err(ToolError::new(
            "invalid_params",
            "provide 'path' or 'paths' with at least one deduction XML",
        ));
    }
    let mut buffers = Vec::with_capacity(raw_paths.len());
    for raw in &raw_paths {
        let resolved = paths::resolve(&service.allow_dirs, raw, &["xml"], true)?;
        let bytes = fs::read(&resolved).map_err(|e| {
            ToolError::new("io", format!("failed to read {}: {e}", paths::shown(&resolved)))
        })?;
        buffers.push(bytes);
    }
    let slices: Vec<&[u8]> = buffers.iter().map(Vec::as_slice).collect();
    let report = sorane_etax::inspect_etax_certificates(&slices)
        .map_err(|e| ToolError::invalid(format!("failed to parse deduction XML: {e}")))?;
    let mut val = serde_json::to_value(&report).map_err(|e| ToolError::invalid(e.to_string()))?;
    if (include_binding_payload || crosswalk_preset.is_some())
        && let Some(obj) = val.as_object_mut()
    {
        let payload = etax_report_to_binding_payload(&report, &raw_paths.join(", "));
        if include_binding_payload {
            obj.insert(
                "binding_payload".to_string(),
                serde_json::to_value(&payload).map_err(|e| ToolError::invalid(e.to_string()))?,
            );
        }
        if let Some(preset) = crosswalk_preset {
            let cw = match preset {
                "nta_insurance" => nta_insurance_deduction_crosswalk(),
                "nta_medical" => nta_medical_expense_crosswalk(),
                other => {
                    return Err(ToolError::new(
                        "invalid_params",
                        format!("unknown crosswalk_preset '{other}' (expected 'nta_insurance' or 'nta_medical')"),
                    ));
                }
            };
            let mapped = ibis_formats::binding_ir::apply_crosswalk(&payload, &cw);
            obj.insert(
                "crosswalk_payload".to_string(),
                serde_json::to_value(mapped).map_err(|e| ToolError::invalid(e.to_string()))?,
            );
        }
    }
    Ok(val)
}

pub fn nta_insurance_deduction_crosswalk() -> ibis_formats::binding_ir::Crosswalk {
    let mut mappings = BTreeMap::new();
    mappings.insert("salary.total_yen".to_string(), "income.salary_income_yen".to_string());
    mappings.insert(
        "social_insurance.total_yen".to_string(),
        "income.social_insurance_yen".to_string(),
    );
    mappings.insert(
        "life_insurance.total_yen".to_string(),
        "deductions.life_insurance_yen".to_string(),
    );
    mappings.insert(
        "earthquake_insurance.total_yen".to_string(),
        "deductions.earthquake_insurance_yen".to_string(),
    );
    ibis_formats::binding_ir::Crosswalk {
        id: "nta.insurance_deduction_sheet.v1".to_string(),
        mappings,
    }
}

pub fn nta_medical_expense_crosswalk() -> ibis_formats::binding_ir::Crosswalk {
    let mut mappings = BTreeMap::new();
    mappings.insert(
        "medical.total_paid_yen".to_string(),
        "deductions.medical_expense_yen".to_string(),
    );
    mappings.insert(
        "medical.deduction_yen".to_string(),
        "deductions.medical_deduction_yen".to_string(),
    );
    mappings.insert("medical.notices".to_string(), "medical_notices".to_string());
    ibis_formats::binding_ir::Crosswalk {
        id: "nta.medical_expense_sheet.v1".to_string(),
        mappings,
    }
}

pub fn etax_report_to_binding_payload(
    report: &sorane_etax::CertificateInspectionReport,
    source_id: &str,
) -> ibis_formats::binding_ir::DocumentPayload {
    use ibis_formats::binding_ir::{DocumentPayload, Provenance, TrustLevel};
    let data = json!({
        "income": {
            "salary_income_yen": report.salary_income_yen,
            "withheld_tax_yen": report.withheld_tax_yen,
            "social_insurance_yen": report.social_insurance_yen,
            "withholding_slips": report.withholding_slips,
        },
        "deductions": {
            "life_insurance_yen": report.life_insurance_yen,
            "earthquake_insurance_yen": report.earthquake_insurance_yen,
            "donation_yen": report.donation_yen,
            "medical_expense_yen": report.medical_expense_yen,
            "medical_deduction_yen": report.medical_deduction_yen,
            "other_yen": report.other_yen,
        },
        "tax_estimate": report.tax_estimate,
        "certificates": report.certificates,
        "medical_notices": report.medical_notices,
    });
    let mut provenance = BTreeMap::new();
    for (path, anchor) in [
        ("income.salary_income_yen", "withholding:SHIHARAI_KINGAKU"),
        ("income.withheld_tax_yen", "withholding:GENSEN_CHOSHU"),
        ("income.social_insurance_yen", "withholding:SHAKAI_HOKEN"),
        ("deductions.life_insurance_yen", "TEG800"),
        ("deductions.earthquake_insurance_yen", "TEG810"),
        ("deductions.donation_yen", "TEG700"),
        ("deductions.medical_expense_yen", "IRYO"),
        ("deductions.medical_deduction_yen", "IRYO:net_minus_100k"),
    ] {
        provenance.insert(
            path.to_string(),
            Provenance {
                source_id: source_id.to_string(),
                source_sha256: String::new(),
                anchor: anchor.to_string(),
                trust: TrustLevel::Extracted,
            },
        );
    }
    DocumentPayload {
        spec_id: "etax.certificates.v1".to_string(),
        data,
        provenance,
        diagnostics: Vec::new(),
    }
}

pub(super) fn build_etax_xtx_tool(
    service: &mut Service,
    args: &Value,
) -> Result<Value, ToolError> {
    crate::edit::only_known(
        args,
        &["domain", "header", "vc_claims", "forms", "drafts", "auto_koa110", "output_path"],
    )?;
    let domain_str = args.opt_str("domain")?.unwrap_or("shotoku");
    let is_eltax = domain_str == "eltax";
    let domain = match domain_str {
        "shotoku" | "eltax" => sorane_etax::TaxDomain::Shotoku,
        "hojin" => sorane_etax::TaxDomain::Hojin,
        "shohi" => sorane_etax::TaxDomain::Shohi,
        "shinsei" => sorane_etax::TaxDomain::Shinsei,
        "kyotsu" => sorane_etax::TaxDomain::Kyotsu,
        other => {
            return Err(ToolError::new(
                "invalid_params",
                format!("invalid e-Tax/eLTAX domain '{other}'"),
            ));
        }
    };

    let header: sorane_etax::EtaxHeader = if let Some(h) = args.get("header") {
        serde_json::from_value(h.clone())
            .map_err(|e| ToolError::new("invalid_params", format!("invalid 'header': {e}")))?
    } else if let Some(vc_obj) = args.get("vc_claims").and_then(Value::as_object) {
        let mut claims = BTreeMap::new();
        for (k, v) in vc_obj {
            let s = v.as_str().ok_or_else(|| {
                ToolError::new("invalid_params", format!("vc_claims['{k}'] must be a string"))
            })?;
            claims.insert(k.clone(), s.to_string());
        }
        sorane_etax::EtaxHeader::from_vc_claims(&claims)
    } else {
        return Err(ToolError::new(
            "invalid_params",
            "provide either 'header' or 'vc_claims'",
        ));
    };

    let mut forms = Vec::new();
    if let Some(auto) = args.get("auto_koa110") {
        let obj = auto
            .as_object()
            .ok_or_else(|| ToolError::new("invalid_params", "'auto_koa110' must be an object"))?;
        let tax_year = obj
            .get("tax_year")
            .and_then(Value::as_u64)
            .and_then(|y| u16::try_from(y).ok())
            .ok_or_else(|| ToolError::new("invalid_params", "auto_koa110 missing valid 'tax_year'"))?;
        let cert_paths = obj
            .get("certificate_paths")
            .and_then(Value::as_array)
            .ok_or_else(|| ToolError::new("invalid_params", "auto_koa110 missing 'certificate_paths'"))?;
        let mut cert_bufs = Vec::with_capacity(cert_paths.len());
        for item in cert_paths {
            let raw = item
                .as_str()
                .ok_or_else(|| ToolError::new("invalid_params", "certificate_path must be a string"))?;
            let resolved = paths::resolve(&service.allow_dirs, raw, &["xml"], true)?;
            let bytes = fs::read(&resolved).map_err(|e| {
                ToolError::new("io", format!("failed to read {}: {e}", paths::shown(&resolved)))
            })?;
            cert_bufs.push(bytes);
        }
        let cert_slices: Vec<&[u8]> = cert_bufs.iter().map(Vec::as_slice).collect();
        let draft = sorane_etax::IncomeTaxDraft::from_mixed_xmls(tax_year, &cert_slices)
            .map_err(|e| ToolError::invalid(format!("failed to build KOA110 draft: {e}")))?;
        forms.push(sorane_etax::XtxContentForm {
            form_id: "KOA110".to_string(),
            xml_fragment: draft.build_koa110_fragment(),
        });
    }

    if let Some(drafts_val) = args.get("drafts") {
        let drafts: Vec<sorane_etax::EtaxFormDraft> = serde_json::from_value(drafts_val.clone())
            .map_err(|e| ToolError::new("invalid_params", format!("invalid 'drafts': {e}")))?;
        for draft in drafts {
            forms.push(draft.to_xtx_content_form());
        }
    }

    if let Some(forms_val) = args.get("forms") {
        let forms_arr = forms_val
            .as_array()
            .ok_or_else(|| ToolError::new("invalid_params", "'forms' must be an array"))?;
        for item in forms_arr {
            let obj = item
                .as_object()
                .ok_or_else(|| ToolError::new("invalid_params", "each form must be an object"))?;
            let form_id = obj
                .get("form_id")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError::new("invalid_params", "form missing 'form_id'"))?
                .to_string();
            let raw_path = obj
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError::new("invalid_params", "form missing 'path'"))?;
            let resolved = paths::resolve(&service.allow_dirs, raw_path, &["xml"], true)?;
            let xml_fragment = fs::read_to_string(&resolved).map_err(|e| {
                ToolError::new("io", format!("failed to read {}: {e}", paths::shown(&resolved)))
            })?;
            forms.push(sorane_etax::XtxContentForm {
                form_id,
                xml_fragment,
            });
        }
    }

    if forms.is_empty() {
        return Err(ToolError::new(
            "invalid_params",
            "provide 'forms', 'drafts', or 'auto_koa110'",
        ));
    }

    let (xtx_bytes, validation) = if is_eltax {
        let pkg = sorane_etax::EltaxPackage {
            header: sorane_etax::EltaxHeader::from_etax_header(&header),
            forms,
        };
        let bytes = pkg
            .build_unsigned_xml()
            .map_err(|e| ToolError::invalid(format!("failed to build eLTAX XML: {e}")))?;
        let val = sorane_etax::validate_eltax_xml(&bytes)
            .map_err(|e| ToolError::invalid(format!("failed to validate eLTAX XML: {e}")))?;
        (bytes, val)
    } else {
        let pkg = sorane_etax::XtxPackage {
            domain,
            header,
            forms,
        };
        let bytes = pkg
            .build_unsigned_xml()
            .map_err(|e| ToolError::invalid(format!("failed to build .xtx: {e}")))?;
        let val = sorane_etax::validate_xtx_xml(&bytes)
            .map_err(|e| ToolError::invalid(format!("failed to validate .xtx: {e}")))?;
        (bytes, val)
    };

    let out_path =
        paths::resolve(&service.allow_dirs, args.str_arg("output_path")?, &["xtx", "xml"], false)?;
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| ToolError::new("io", format!("failed to create parent dir: {e}")))?;
    }
    fs::write(&out_path, &xtx_bytes)
        .map_err(|e| ToolError::new("io", format!("failed to write {}: {e}", paths::shown(&out_path))))?;

    Ok(json!({
        "output_path": paths::shown(&out_path),
        "bytes": xtx_bytes.len(),
        "validation": validation,
    }))
}

pub(super) fn extract_egov_skeleton_schema(
    service: &mut Service,
    args: &Value,
) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &["path", "xml", "xsd_path", "proc_id"])?;
    let bytes = load_xml_input(service, args)?;
    let mut schema = DynamicFormSchema::from_skeleton_xml(&bytes)
        .map_err(|e| ToolError::invalid(format!("failed to parse skeleton XML: {e}")))?;
    let matched_proc_id = schema.apply_matching_procedure_profile(args.opt_str("proc_id")?);
    if let Some(raw_xsd) = args.opt_str("xsd_path")? {
        let resolved_xsd = paths::resolve(&service.allow_dirs, raw_xsd, &["xsd"], true)?;
        let xsd_bytes = fs::read(&resolved_xsd).map_err(|e| {
            ToolError::new("io", format!("failed to read {}: {e}", paths::shown(&resolved_xsd)))
        })?;
        schema
            .apply_xsd_bytes(&xsd_bytes)
            .map_err(|e| ToolError::invalid(format!("failed to parse XSD: {e}")))?;
    }
    Ok(json!({
        "root_name": schema.root_name,
        "matched_proc_id": matched_proc_id,
        "field_count": schema.fields.len(),
        "repeatable_groups": schema.repeatable_groups,
        "fields": schema.fields,
    }))
}

pub(super) fn fill_egov_skeleton_xml_tool(
    service: &mut Service,
    args: &Value,
) -> Result<Value, ToolError> {
    crate::edit::only_known(
        args,
        &["path", "xml", "xsd_path", "proc_id", "vc_claims", "values", "output_path"],
    )?;
    let bytes = load_xml_input(service, args)?;
    let mut schema = DynamicFormSchema::from_skeleton_xml(&bytes)
        .map_err(|e| ToolError::invalid(format!("failed to parse skeleton XML: {e}")))?;
    schema.apply_matching_procedure_profile(args.opt_str("proc_id")?);
    if let Some(raw_xsd) = args.opt_str("xsd_path")? {
        let resolved_xsd = paths::resolve(&service.allow_dirs, raw_xsd, &["xsd"], true)?;
        let xsd_bytes = fs::read(&resolved_xsd).map_err(|e| {
            ToolError::new("io", format!("failed to read {}: {e}", paths::shown(&resolved_xsd)))
        })?;
        schema
            .apply_xsd_bytes(&xsd_bytes)
            .map_err(|e| ToolError::invalid(format!("failed to parse XSD: {e}")))?;
    }

    let mut values = BTreeMap::new();
    if let Some(vc_obj) = args.get("vc_claims") {
        let map = vc_obj.as_object().ok_or_else(|| {
            ToolError::new("invalid_params", "'vc_claims' must be an object mapping claim_key to string")
        })?;
        let mut claims = BTreeMap::new();
        for (k, v) in map {
            let s = v.as_str().ok_or_else(|| {
                ToolError::new("invalid_params", format!("vc_claims['{k}'] must be a string"))
            })?;
            claims.insert(k.clone(), s.to_string());
        }
        values.extend(schema.bind_vc_claims(&claims));
    }

    if let Some(val_obj) = args.get("values") {
        let map = val_obj.as_object().ok_or_else(|| {
            ToolError::new("invalid_params", "'values' must be an object mapping XPath to string")
        })?;
        for (k, v) in map {
            let s = v.as_str().ok_or_else(|| {
                ToolError::new("invalid_params", format!("value for XPath '{k}' must be a string"))
            })?;
            values.insert(k.clone(), s.to_string());
        }
    }

    let validation_issues = schema.validate_values(&values);
    let filled = fill_skeleton_xml(&bytes, &values)
        .map_err(|e| ToolError::invalid(format!("failed to fill skeleton XML: {e}")))?;
    let out_path = paths::resolve(&service.allow_dirs, args.str_arg("output_path")?, &["xml"], false)?;
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| ToolError::new("io", format!("failed to create parent dir: {e}")))?;
    }
    fs::write(&out_path, &filled)
        .map_err(|e| ToolError::new("io", format!("failed to write {}: {e}", paths::shown(&out_path))))?;

    Ok(json!({
        "output_path": paths::shown(&out_path),
        "bytes": filled.len(),
        "validation_issues": validation_issues,
    }))
}

pub(super) fn build_egov_package_tool(
    service: &mut Service,
    args: &Value,
) -> Result<Value, ToolError> {
    crate::edit::only_known(
        args,
        &[
            "procedure_id",
            "procedure_name",
            "applicant_name",
            "signature_mode",
            "forms",
            "attachments",
            "output_path",
        ],
    )?;

    let procedure_id = args.str_arg("procedure_id")?.to_string();
    let procedure_name = args.str_arg("procedure_name")?.to_string();
    let applicant_name = args.opt_str("applicant_name")?.map(str::to_string);
    let signature_mode = match args.opt_str("signature_mode")?.unwrap_or("standard") {
        "standard" => SignatureMode::Standard,
        "individual" => SignatureMode::IndividualFile,
        other => {
            return Err(ToolError::new(
                "invalid_params",
                format!("invalid signature_mode '{other}' (expected 'standard' or 'individual')"),
            ));
        }
    };

    let forms_arr = args
        .get("forms")
        .and_then(Value::as_array)
        .ok_or_else(|| ToolError::new("invalid_params", "'forms' must be an array"))?;
    let mut forms = Vec::with_capacity(forms_arr.len());
    for item in forms_arr {
        let obj = item
            .as_object()
            .ok_or_else(|| ToolError::new("invalid_params", "each form entry must be an object"))?;
        let file_name = obj
            .get("file_name")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::new("invalid_params", "form entry missing 'file_name'"))?
            .to_string();
        let form_id = obj
            .get("form_id")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::new("invalid_params", "form entry missing 'form_id'"))?
            .to_string();
        let raw_path = obj
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::new("invalid_params", "form entry missing 'path'"))?;
        let resolved = paths::resolve(&service.allow_dirs, raw_path, &["xml"], true)?;
        let xml_bytes = fs::read(&resolved).map_err(|e| {
            ToolError::new("io", format!("failed to read {}: {e}", paths::shown(&resolved)))
        })?;
        forms.push(FormEntry {
            file_name,
            form_id,
            xml_bytes,
        });
    }

    let mut attachments = Vec::new();
    if let Some(att_val) = args.get("attachments") {
        let att_arr = att_val
            .as_array()
            .ok_or_else(|| ToolError::new("invalid_params", "'attachments' must be an array"))?;
        for item in att_arr {
            let obj = item.as_object().ok_or_else(|| {
                ToolError::new("invalid_params", "each attachment entry must be an object")
            })?;
            let file_name = obj
                .get("file_name")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    ToolError::new("invalid_params", "attachment entry missing 'file_name'")
                })?
                .to_string();
            let mime_type = obj
                .get("mime_type")
                .and_then(Value::as_str)
                .unwrap_or("application/octet-stream")
                .to_string();
            let description = obj
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let raw_path = obj
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    ToolError::new("invalid_params", "attachment entry missing 'path'")
                })?;
            let resolved = paths::resolve(&service.allow_dirs, raw_path, &[], true)?;
            let bytes = fs::read(&resolved).map_err(|e| {
                ToolError::new("io", format!("failed to read {}: {e}", paths::shown(&resolved)))
            })?;
            attachments.push(AttachmentEntry {
                file_name,
                mime_type,
                description,
                bytes,
            });
        }
    }

    let out_path = paths::resolve(&service.allow_dirs, args.str_arg("output_path")?, &["zip"], false)?;
    let base_name = out_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("egov_submission");

    let manifest = PackageManifest {
        procedure_id,
        procedure_name,
        applicant_name,
        signature_mode,
        forms,
        attachments,
    };

    let built = manifest
        .build_package(base_name, None)
        .map_err(|e| ToolError::invalid(format!("failed to build e-Gov package: {e}")))?;

    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| ToolError::new("io", format!("failed to create parent dir: {e}")))?;
    }
    fs::write(&out_path, &built.zip_bytes)
        .map_err(|e| ToolError::new("io", format!("failed to write {}: {e}", paths::shown(&out_path))))?;

    Ok(json!({
        "output_path": paths::shown(&out_path),
        "zip_bytes": built.zip_bytes.len(),
        "manifest_xml": String::from_utf8_lossy(&built.manifest_xml),
    }))
}

fn load_xml_input(service: &Service, args: &Value) -> Result<Vec<u8>, ToolError> {
    if let Some(xml) = args.opt_str("xml")? {
        return Ok(xml.as_bytes().to_vec());
    }
    if let Some(raw_path) = args.opt_str("path")? {
        let resolved = paths::resolve(&service.allow_dirs, raw_path, &["xml"], true)?;
        return fs::read(&resolved).map_err(|e| {
            ToolError::new("io", format!("failed to read {}: {e}", paths::shown(&resolved)))
        });
    }
    Err(ToolError::new(
        "invalid_params",
        "provide either 'path' or 'xml'",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::Limits;

    #[test]
    fn mcp_extract_fill_and_build_egov_package_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let skeleton_path = dir.path().join("skeleton.xml");
        fs::write(
            &skeleton_path,
            "<届書><申請者><氏名 required=\"true\"/></申請者></届書>",
        )
        .unwrap();

        let mut svc = Service::new(&[dir.path().to_path_buf()], false, Limits::default());

        let schema = svc
            .call(
                "app_extract_egov_skeleton_schema",
                &json!({ "path": skeleton_path.to_string_lossy() }),
            )
            .unwrap();
        assert_eq!(schema["root_name"], "届書");
        assert_eq!(schema["field_count"], 1);
        assert_eq!(schema["fields"][0]["xpath"], "/届書/申請者/氏名");

        let filled_path = dir.path().join("filled.xml");
        svc.call(
            "app_fill_egov_skeleton_xml",
            &json!({
                "path": skeleton_path.to_string_lossy(),
                "values": { "/届書/申請者/氏名": "空音 太郎" },
                "output_path": filled_path.to_string_lossy(),
            }),
        )
        .unwrap();
        let filled_xml = fs::read_to_string(&filled_path).unwrap();
        assert!(filled_xml.contains("<氏名 required=\"true\">空音 太郎</氏名>"));

        let zip_path = dir.path().join("submission.zip");
        let built = svc
            .call(
                "app_build_egov_package",
                &json!({
                    "procedure_id": "4950086801020000",
                    "procedure_name": "雇用保険被保険者資格取得届",
                    "forms": [{
                        "file_name": "forms/4950086801020000.xml",
                        "form_id": "F001",
                        "path": filled_path.to_string_lossy(),
                    }],
                    "output_path": zip_path.to_string_lossy(),
                }),
            )
            .unwrap();
        assert!(built["zip_bytes"].as_u64().unwrap() > 0);
        assert!(zip_path.exists());
    }
}
