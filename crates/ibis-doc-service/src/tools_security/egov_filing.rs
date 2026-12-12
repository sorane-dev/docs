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

pub(super) fn extract_egov_skeleton_schema(
    service: &mut Service,
    args: &Value,
) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &["path", "xml", "xsd_path", "proc_id"])?;
    let bytes = load_xml_input(service, args)?;
    let mut schema = DynamicFormSchema::from_skeleton_xml(&bytes)
        .map_err(|e| ToolError::invalid(format!("failed to parse skeleton XML: {e}")))?;
    if let Some(pid) = args.opt_str("proc_id")?
        && !pid.trim().is_empty()
    {
        schema.apply_procedure_profile(pid);
    }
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
    if let Some(pid) = args.opt_str("proc_id")?
        && !pid.trim().is_empty()
    {
        schema.apply_procedure_profile(pid);
    }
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
