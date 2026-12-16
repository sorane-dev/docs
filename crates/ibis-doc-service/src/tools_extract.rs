// SPDX-License-Identifier: AGPL-3.0-only
//! Unified read-only Markdown extraction tool across Office, PDF, and legacy document formats.

use serde_json::{Value, json};

use crate::catalog::{Access, Tool, integer, object, string};
use crate::service::{Args, Service};
use crate::{ToolError, paths};



const CONVERTIBLE_INPUT_EXTENSIONS: &[&str] = &[
    "mpp", "mpx", "mspdi", "xml", "idml", "pub", "vsd", "pages", "numbers", "key",
    "jhd", "jhb", "hanako", "jsd", "jst", "sanshiro", "drawio", "dio", "dot", "xbrl",
    "wpd", "wp6", "hwp", "hwpx", "uot", "epub", "zip",
];

const OFFICE_OUTPUT_EXTENSIONS: &[&str] = &["docx", "xlsx", "pptx"];

const DEFAULT_MAX_CHARS: usize = 32_000;
const MAX_CHARS_LIMIT: usize = 120_000;

const TOOLS: &[Tool] = &[
    Tool {
        name: "app_get_document_markdown",
        description: "Extract readable Markdown/text from Office, PDF, Ichitaro (.jtd), HWP/HWPX, WordPerfect (.wpd), UOF (.uot), EPUB, ODF, CAD (.dxf/.sfc/.p21/.p2z/.sfz/.jww), BIM/GIS (.ifc/.gml/.geojson/.shp/.dbf/.kml/.kmz/.gpx and Shapefile, GSI, or GTFS ZIP), DTP (.idml/.pub/.vsd), MS Project (.mpp/.mpx), InfoPath (.xsn/.xml), e-Tax (.xtx), OneNote (.one/.onepkg), iWork (.pages/.numbers/.key), 3D (.stl/.obj/.glb), PIM/signatures (.ics/.vcf/.p7s), archives (.lzh/.7z), or emails (.eml/.dat) with character pagination.",
        access: Access::Read,
        returns_content: true,
        schema: &|| {
            object(
                &[
                    (
                        "path",
                        string("Path to a local document file under an allowed folder."),
                    ),
                    (
                        "offset",
                        integer("Starting character offset (default 0). Pass next_offset for the next page."),
                    ),
                    (
                        "max_chars",
                        integer("Maximum characters to return (default 32000, maximum 120000)."),
                    ),
                ],
                &["path"],
            )
        },
        run: extract_markdown,
    },
    Tool {
        name: "app_export_office_file",
        description: "Convert an extended format (EDINET ZIP or .mpp/.mpx/MSPDI .xml -> .xlsx, .idml/.pub/.vsd/.key -> .pptx, .numbers -> .xlsx, .pages -> .docx, etc.) into a native OOXML file.",
        access: Access::File,
        returns_content: false,
        schema: &|| {
            object(
                &[
                    (
                        "path",
                        string("Path to the source file under an allowed folder."),
                    ),
                    (
                        "output_path",
                        string("Destination path ending in .docx, .xlsx, or .pptx under an allowed folder."),
                    ),
                ],
                &["path", "output_path"],
            )
        },
        run: convert_to_office,
    },
    Tool {
        name: "app_get_document_structure",
        description: "Inspect a procurement or engineering file (IFC, MS Project, iWork, 3D mesh, or any extractable format) and return structured JSON metadata and items.",
        access: Access::Read,
        returns_content: true,
        schema: &|| {
            object(
                &[(
                    "path",
                    string("Path to a local file under an allowed folder."),
                )],
                &["path"],
            )
        },
        run: inspect_structured,
    },
];

pub(crate) fn tools() -> &'static [Tool] {
    TOOLS
}

fn validate_extractable_zip(extension: Option<&str>, data: &[u8]) -> Result<(), ToolError> {
    if extension.is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        && !ibis_formats::format_registry::is_extractable_zip(data)
    {
        return Err(ToolError::new(
            "unsupported_format",
            "ZIP extraction supports Shapefile, JPGIS, GSI vector and elevation data, GTFS and PLATEAU CityGML",
        ));
    }
    Ok(())
}

fn extract_markdown(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &["path", "offset", "max_chars"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg("path")?, ibis_formats::format_registry::extractable_extensions(), true)?;
    let metadata = std::fs::metadata(&path)
        .map_err(|e| ToolError::new("io_error", e.to_string()))?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select a regular document file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Document exceeds the file size limit",
        ));
    }
    let offset = args
        .get("offset")
        .and_then(Value::as_u64)
        .map(|v| v as usize)
        .unwrap_or(0);
    let max_chars = args
        .get("max_chars")
        .and_then(Value::as_u64)
        .map(|v| (v as usize).clamp(1, MAX_CHARS_LIMIT))
        .unwrap_or(DEFAULT_MAX_CHARS);

    let data = std::fs::read(&path).map_err(|e| ToolError::new("io_error", e.to_string()))?;
    let ext = path.extension().and_then(|e| e.to_str());
    validate_extractable_zip(ext, &data)?;

    let (format, full_markdown, page_count) =
        if ext.is_some_and(|e| e.eq_ignore_ascii_case("pdf")) || data.starts_with(b"%PDF-") {
            let mut container = ibis_pdf::PdfContainer::from_bytes(std::sync::Arc::<[u8]>::from(data))
                .map_err(|e| ToolError::new("extract_error", e.to_string()))?;
            let mut page_count = 0usize;
            let mut out = String::new();
            ibis_pdf::interpret::visit_text_scenes(&mut container, |scene| {
                if page_count > 0 {
                    out.push_str("\n\n---\n\n");
                }
                let text = scene.text_index.plain_text();
                out.push_str(text.trim_end());
                page_count += 1;
                Ok(())
            })
            .map_err(|e| ToolError::new("extract_error", e.to_string()))?;
            ("pdf", out, Some(page_count))
        } else if ext.is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "odt" | "ott" | "ods" | "ots" | "odp" | "otp")) {
            let pres = ibis_odf::read(&data)
                .map_err(|e| ToolError::new("extract_error", e.to_string()))?;
            let md = ibis_formats::markdown::export_presentation_to_markdown(&pres)
                .map_err(|e| ToolError::new("extract_error", e.to_string()))?;
            ("odf", md, None)
        } else if ext.is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "jtd" | "jtt" | "jttc")) {
            let pres = ibis_jtd::read(&data)
                .map_err(|e| ToolError::new("extract_error", e.to_string()))?;
            let md = ibis_formats::markdown::export_presentation_to_markdown(&pres)
                .map_err(|e| ToolError::new("extract_error", e.to_string()))?;
            ("jtd", md, None)
        } else if let Some(md) = ibis_lawtext::path_input_to_markdown(&path, &data)
            .map_err(|e| ToolError::new("extract_error", e.to_string()))?
        {
            ("lawtext", md, None)
        } else {
            let extracted = ibis_formats::extract::extract_to_markdown(ext, &data)
                .map_err(|e| ToolError::new("extract_error", e.to_string()))?;
            (extracted.format, extracted.markdown, extracted.page_count)
        };

    let total_chars = full_markdown.chars().count();
    let slice: String = full_markdown
        .chars()
        .skip(offset)
        .take(max_chars)
        .collect();
    let returned_chars = slice.chars().count();
    let next_offset = offset.saturating_add(returned_chars);
    let truncated = next_offset < total_chars;

    let mut out = json!({
        "format": format,
        "total_chars": total_chars,
        "offset": offset,
        "next_offset": if truncated { Value::from(next_offset) } else { Value::Null },
        "truncated": truncated,
        "markdown": slice,
    });
    if let Some(pages) = page_count {
        out["page_count"] = json!(pages);
    }
    Ok(out)
}

fn convert_to_office(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &["path", "output_path", "expected_revision"])?;
    let src_path = paths::resolve(&service.allow_dirs, args.str_arg("path")?, CONVERTIBLE_INPUT_EXTENSIONS, true)?;
    let out_path = paths::resolve(&service.allow_dirs, args.str_arg("output_path")?, OFFICE_OUTPUT_EXTENSIONS, false)?;
    let metadata = std::fs::metadata(&src_path)
        .map_err(|e| ToolError::new("io_error", e.to_string()))?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select a regular source file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new(
            "file_too_large",
            "Document exceeds the file size limit",
        ));
    }

    let src_ext = src_path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let data = std::fs::read(&src_path).map_err(|e| ToolError::new("io_error", e.to_string()))?;
    let edinet = if src_ext == "zip" {
        ibis_formats::xbrl::edinet::open_workbook(&data)
            .map_err(|e| ToolError::new("convert_error", e.to_string()))?
    } else {
        None
    };
    let opened = if let Some(workbook) = edinet {
        Ok(workbook)
    } else if src_ext == "zip" {
        ibis_formats::mlit_gis::open_workbook(&data, None, None)
    } else if ibis_formats::ms_project::is_ms_project(&data) {
        ibis_formats::ms_project::open_workbook(&data)
    } else if ibis_formats::idml::is_idml(&data) {
        ibis_formats::idml::open_presentation(&data)
    } else if ibis_formats::publisher::is_publisher(&data) {
        ibis_formats::publisher::open_presentation(&data)
    } else if ibis_formats::vsd::is_vsd(&data) {
        ibis_formats::vsd::open_presentation(&data)
    } else if ibis_formats::diagram::is_diagram(&data) {
        ibis_formats::diagram::open_presentation(&data)
    } else if ibis_formats::xbrl::is_xbrl(&data) {
        ibis_formats::xbrl::open_named_workbook(
            src_path.file_name().and_then(|name| name.to_str()).unwrap_or("instance.xbrl"),
            &data,
        )
    } else if ibis_formats::iwork::is_iwork(&data) {
        ibis_formats::iwork::open_iwork(&data)
    } else if src_ext == "hwp" {
        ibis_formats::hwp::open(&data)
    } else if src_ext == "hwpx" {
        ibis_formats::hwpx::open(&data)
    } else if matches!(src_ext.as_str(), "wpd" | "wp6") {
        ibis_formats::wpd::open(&data)
    } else if src_ext == "uot" || ibis_formats::uot::is_uot(&data) {
        ibis_formats::uot::open(&data)
    } else if src_ext == "epub" || ibis_formats::epub::is_epub(&data) {
        ibis_formats::epub::open(&data)
    } else if matches!(src_ext.as_str(), "jhd" | "jhb" | "hanako") {
        ibis_formats::just_legacy::open_hanako(&data)
    } else if matches!(src_ext.as_str(), "jsd" | "jst" | "sanshiro") {
        ibis_formats::just_legacy::open_sanshiro(&data)
    } else {
        ibis_formats::open(data)
    }
    .map_err(|e| ToolError::new("convert_error", e.to_string()))?;
    let kind = ibis_formats::Kind::of(&opened.presentation);
    let expected_ext = match kind {
        ibis_formats::Kind::Document => "docx",
        ibis_formats::Kind::Workbook => "xlsx",
        ibis_formats::Kind::Presentation => "pptx",
        ibis_formats::Kind::Pdf => {
            return Err(ToolError::new(
                "unsupported_operation",
                "cannot convert PDF source directly to OOXML",
            ));
        }
        ibis_formats::Kind::Diagram => {
            return Err(ToolError::new(
                "unsupported_operation",
                "cannot convert diagram source directly to OOXML",
            ));
        }
    };
    let out_ext = out_path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if out_ext != expected_ext {
        return Err(ToolError::invalid(format!(
            "source converts to .{expected_ext}, but output_path has .{out_ext}"
        )));
    }
    let bytes = opened
        .source
        .save(&opened.presentation, ibis_formats::SaveOptions::default())
        .map_err(|e| ToolError::new("convert_error", e.to_string()))?;
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| ToolError::new("io_error", e.to_string()))?;
    }
    std::fs::write(&out_path, &bytes).map_err(|e| ToolError::new("io_error", e.to_string()))?;

    Ok(json!({
        "source": src_path.display().to_string(),
        "output": out_path.display().to_string(),
        "target_format": expected_ext,
        "bytes": bytes.len(),
    }))
}

fn inspect_structured(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    crate::edit::only_known(args, &["path"])?;
    let path = paths::resolve(&service.allow_dirs, args.str_arg("path")?, ibis_formats::format_registry::extractable_extensions(), true)?;
    let metadata = std::fs::metadata(&path).map_err(|e| ToolError::new("io_error", e.to_string()))?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("select a regular document file"));
    }
    if metadata.len() > service.limits.max_file_size {
        return Err(ToolError::new("file_too_large", "Document exceeds the file size limit"));
    }
    let data = std::fs::read(&path).map_err(|e| ToolError::new("io_error", e.to_string()))?;
    let ext = path.extension().and_then(|e| e.to_str());
    validate_extractable_zip(ext, &data)?;

    if ibis_formats::mlit_gis::is_package(&data) {
        let layers = ibis_formats::mlit_gis::inspect(&data)
            .map_err(|e| ToolError::new("inspect_error", e.to_string()))?;
        return Ok(json!({
            "format": "mlit-shapefile",
            "source": ibis_formats::mlit_gis::SOURCE_URL,
            "layers": layers,
        }));
    }
    if ibis_formats::ifc::is_ifc(&data) {
        let s = ibis_formats::ifc::inspect_ifc(&data)
            .map_err(|e| ToolError::new("inspect_error", e.to_string()))?;
        return Ok(json!({
            "format": "ifc",
            "schema": s.schema,
            "file_name": s.file_name,
            "originating_system": s.originating_system,
            "total_entities": s.total_entities,
            "projects": s.projects,
            "sites": s.sites,
            "buildings": s.buildings,
            "storeys": s.storeys,
            "storey_elements": s.storey_elements,
            "entity_counts": s.entity_counts,
        }));
    }
    if ibis_formats::citygml::is_citygml(&data) {
        let s = ibis_formats::citygml::inspect_citygml(&data)
            .map_err(|e| ToolError::new("inspect_error", e.to_string()))?;
        return Ok(json!({
            "format": "citygml",
            "is_plateau": s.is_plateau,
            "model_name": s.model_name,
            "srs_name": s.srs_name,
            "lower_corner": s.lower_corner,
            "upper_corner": s.upper_corner,
            "feature_counts": s.feature_counts,
            "footprint_count": s.footprints.len(),
        }));
    }
    if ibis_formats::etax::is_etax(&data) {
        let s = ibis_formats::etax::inspect_etax(&data)
            .map_err(|e| ToolError::new("inspect_error", e.to_string()))?;
        return Ok(json!({
            "format": "etax",
            "system_name": s.system_name,
            "root_tag": s.root_tag,
            "version": s.version,
            "software": s.software,
            "author": s.author,
            "forms": s.forms,
        }));
    }
    if ibis_formats::ms_project::is_ms_project(&data) {
        let s = ibis_formats::ms_project::inspect_ms_project(&data)
            .map_err(|e| ToolError::new("inspect_error", e.to_string()))?;
        if s.is_binary_preview() {
            return Ok(json!({
                "format": "msproject",
                "format_label": s.format_label,
                "title": s.title,
                "preview_only": true,
                "text_candidates": s.extracted_notes,
            }));
        }
        let tasks: Vec<Value> = s
            .tasks
            .iter()
            .take(200)
            .map(|t| {
                json!({
                    "id": t.id,
                    "name": t.name,
                    "start": t.start,
                    "finish": t.finish,
                    "percent_complete": t.percent_complete,
                    "milestone": t.milestone,
                    "summary": t.summary,
                })
            })
            .collect();
        return Ok(json!({
            "format": "msproject",
            "format_label": s.format_label,
            "title": s.title,
            "author": s.author,
            "task_count": s.tasks.len(),
            "resource_count": s.resources.len(),
            "tasks": tasks,
        }));
    }
    if ibis_formats::iwork::is_iwork(&data) {
        let s = ibis_formats::iwork::inspect_iwork(&data)
            .map_err(|e| ToolError::new("inspect_error", e.to_string()))?;
        return Ok(json!({
            "format": "iwork",
            "app_kind": s.app_kind,
            "has_preview_pdf": s.has_preview_pdf,
            "entry_count": s.entry_count,
            "extracted_texts": s.extracted_texts,
        }));
    }
    if ibis_formats::model3d::is_model3d(&data) {
        let s = ibis_formats::model3d::inspect_model3d(&data)
            .map_err(|e| ToolError::new("inspect_error", e.to_string()))?;
        return Ok(json!({
            "format": "model3d",
            "format_label": s.format_label,
            "vertex_count": s.vertex_count,
            "face_count": s.face_count,
            "min_xyz": s.min_xyz,
            "max_xyz": s.max_xyz,
            "object_names": s.object_names,
        }));
    }

    if let Some(md) = ibis_lawtext::path_input_to_markdown(&path, &data)
        .map_err(|e| ToolError::new("inspect_error", e.to_string()))?
    {
        return Ok(json!({
            "format": "lawtext",
            "page_count": Value::Null,
            "markdown": md.chars().take(32_000).collect::<String>(),
        }));
    }

    let extracted = ibis_formats::extract::extract_to_markdown(ext, &data)
        .map_err(|e| ToolError::new("inspect_error", e.to_string()))?;
    Ok(json!({
        "format": extracted.format,
        "page_count": extracted.page_count,
        "markdown": extracted.markdown.chars().take(32_000).collect::<String>(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_cad_and_gis_through_public_tools() {
        let dir = tempfile::tempdir().unwrap();
        let mut service = Service::new(&[dir.path().to_path_buf()], false, crate::Limits::default());
        let cases: &[(&str, &[u8], &str, &str)] = &[
            ("plan.dxf", b"0\nSECTION\n2\nENTITIES\n0\nLINE\n8\nWALL\n10\n0\n20\n0\n11\n100\n21\n0\n0\nENDSEC\n", "cad", "WALL"),
            ("plan.sfc", b"SXF\nline_feature('WALL',1,1,1,0,0,100,0);", "cad", "WALL"),
            ("plan.p21", b"ISO-10303-21;\nHEADER;\nFILE_NAME('SXF drawing');\nENDSEC;", "cad", "SXF drawing"),
            ("points.geojson", br#"{"type":"Feature","properties":{"name":"Station"},"geometry":{"type":"Point","coordinates":[139,35]}}"#, "geo", "Station"),
        ];
        for (filename, content, format, expected) in cases {
            let path = dir.path().join(filename);
            std::fs::write(&path, content).unwrap();
            for tool in ["app_get_document_markdown", "app_get_document_structure"] {
                let result = service.call(tool, &json!({ "path": path })).unwrap();
                assert_eq!(result["format"], *format);
                assert!(result["markdown"].as_str().unwrap().contains(expected), "{filename}");
            }
        }
        let unrelated = dir.path().join("generic.zip");
        std::fs::write(&unrelated, b"not a Shapefile ZIP").unwrap();
        for tool in ["app_get_document_markdown", "app_get_document_structure"] {
            let error = service.call(tool, &json!({ "path": unrelated })).unwrap_err();
            assert_eq!(error.code, "unsupported_format");
        }
    }

    #[test]
    fn mcp_treats_gis_and_sxf_archives_consistently() {
        let dir = tempfile::tempdir().unwrap();
        let mut service = Service::new(&[dir.path().to_path_buf()], false, crate::Limits::default());
        let fgd = br#"<Dataset xmlns="http://fgd.gsi.go.jp/spec/2008/FGD_GMLSchema" xmlns:gml="http://www.opengis.net/gml/3.2">
<ElevPt gml:id="p"><fid>sample-point</fid><pos><gml:Point srsName="fguuid:jgd2024.bl"><gml:pos>35.5 139.5</gml:pos></gml:Point></pos><alti>10.3</alti></ElevPt></Dataset>"#;
        let cases: &[(&str, &str, &[u8], &str, &str)] = &[
            ("map.ZIP", "FG-GML-544022-ElevPt-20240101-0001.xml", fgd, "fgd-gml", "sample-point"),
            ("sheet.sfz", "sheet.sfc", b"SXF\nline_feature('WALL',1,1,1,0,0,100,0);", "cad", "WALL"),
            ("sheet.p2z", "sheet.p21", b"ISO-10303-21;\nHEADER;\nFILE_NAME('SXF drawing');\nENDSEC;", "cad", "SXF drawing"),
        ];
        for &(name, member, bytes, format, expected) in cases {
            let mut writer = ibis_ooxml::zip::Writer::new();
            writer.add(member, ibis_ooxml::zip::EntryMeta::new(), bytes).unwrap();
            let path = dir.path().join(name);
            std::fs::write(&path, writer.finish().unwrap()).unwrap();
            let md = service.call("app_get_document_markdown", &json!({ "path": path })).unwrap();
            let structure = service.call("app_get_document_structure", &json!({ "path": path })).unwrap();
            assert_eq!(md["format"], format);
            assert_eq!(structure["format"], format);
            assert_eq!(md["markdown"], structure["markdown"]);
            assert!(md["markdown"].as_str().unwrap().contains(expected), "{name}");
        }
    }

    #[test]
    fn binary_mpp_reports_text_candidates_without_schedule_data() {
        use ibis_ooxml::cfb;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plan.mpp");
        let name: Vec<u8> = "基本設計\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        std::fs::write(
            &path,
            cfb::write(&[
                cfb::Item::storage("TBkndTask"),
                cfb::Item::stream("TBkndTask/Var2Data", name),
            ]),
        )
        .unwrap();

        let mut service = Service::new(&[dir.path().to_path_buf()], false, crate::Limits::default());
        let args = json!({ "path": path });
        let report = service.call("app_get_document_structure", &args).unwrap();
        assert_eq!(report["preview_only"], true);
        assert_eq!(report["text_candidates"], json!(["基本設計"]));
        assert!(report.get("tasks").is_none());

        let report = service.call("app_get_document_markdown", &args).unwrap();
        assert!(report["markdown"].as_str().unwrap().contains("抽出した文字列の候補"));
        let output_path = dir.path().join("plan.xlsx");
        assert!(service.call("app_export_office_file", &json!({
            "path": path, "output_path": output_path,
        })).is_err());
        assert!(!output_path.exists());
    }

    #[test]
    fn extract_and_convert_extended_formats() {
        let dir = tempfile::tempdir().unwrap();
        let ifc_path = dir.path().join("model.ifc");
        std::fs::write(
            &ifc_path,
            "ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\n#1=IFCPROJECT('0',$,'MCP Tower',$,$,$,$,$,$);\nENDSEC;\nEND-ISO-10303-21;\n",
        )
        .unwrap();

        let mspdi_path = dir.path().join("plan.xml");
        std::fs::write(
            &mspdi_path,
            r#"<?xml version="1.0" encoding="UTF-8"?>
<Project xmlns="http://schemas.microsoft.com/project">
  <Title>MCP Schedule</Title>
  <Tasks>
    <Task><UID>1</UID><ID>1</ID><Name>Design</Name><Start>2026-05-01T09:00:00</Start><Finish>2026-05-03T18:00:00</Finish><PercentComplete>50</PercentComplete></Task>
  </Tasks>
</Project>"#,
        )
        .unwrap();

        let xlsx_out = dir.path().join("plan.xlsx");

        let mut service = Service::new(&[dir.path().to_path_buf()], false, crate::Limits::default());
        let extracted = service
            .call(
                "app_get_document_markdown",
                &json!({ "path": ifc_path.to_str().unwrap() }),
            )
            .unwrap();
        assert_eq!(extracted["format"], "ifc");
        assert!(extracted["markdown"].as_str().unwrap().contains("MCP Tower"));

        let ifc_struct = service
            .call(
                "app_get_document_structure",
                &json!({ "path": ifc_path.to_str().unwrap() }),
            )
            .unwrap();
        assert_eq!(ifc_struct["format"], "ifc");
        assert_eq!(ifc_struct["projects"][0], "MCP Tower");

        let proj_struct = service
            .call(
                "app_get_document_structure",
                &json!({ "path": mspdi_path.to_str().unwrap() }),
            )
            .unwrap();
        assert_eq!(proj_struct["format"], "msproject");
        assert_eq!(proj_struct["tasks"][0]["name"], "Design");

        let converted = service
            .call(
                "app_export_office_file",
                &json!({
                    "path": mspdi_path.to_str().unwrap(),
                    "output_path": xlsx_out.to_str().unwrap(),
                }),
            )
            .unwrap();
        assert_eq!(converted["target_format"], "xlsx");
        assert!(xlsx_out.is_file());
        let opened = ibis_formats::open(std::fs::read(&xlsx_out).unwrap()).unwrap();
        assert_eq!(ibis_formats::Kind::of(&opened.presentation), ibis_formats::Kind::Workbook);
    }

    #[test]
    fn extracts_representative_hdf5_geopackage_geotiff_and_xml_through_public_tools() {
        const SYNTHETIC_HDF5: [u8; 398] = [
            137, 72, 68, 70, 13, 10, 26, 10, 3, 8, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255,
            255, 255, 255, 255, 142, 1, 0, 0, 0, 0, 0, 0, 48, 0, 0, 0, 0, 0, 0, 0, 26, 12, 107, 104,
            79, 72, 68, 82, 2, 0, 115, 2, 18, 0, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255,
            255, 255, 255, 255, 255, 255, 255, 10, 2, 0, 0, 0, 0, 6, 21, 0, 0, 1, 0, 10, 73, 109, 97,
            103, 101, 95, 100, 97, 116, 97, 174, 0, 0, 0, 0, 0, 0, 0, 21, 18, 0, 0, 0, 0, 255, 255,
            255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 12, 36, 0, 0, 2, 0,
            10, 0, 8, 0, 4, 0, 83, 97, 116, 101, 108, 108, 105, 116, 101, 0, 19, 17, 0, 0, 6, 0, 0,
            0, 2, 0, 0, 0, 71, 67, 79, 77, 45, 67, 32, 135, 147, 200, 79, 72, 68, 82, 2, 0, 46, 2,
            18, 0, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
            255, 10, 2, 0, 0, 0, 0, 6, 14, 0, 0, 1, 0, 3, 83, 83, 84, 231, 0, 0, 0, 0, 0, 0, 0, 103,
            116, 46, 140, 79, 72, 68, 82, 2, 0, 140, 3, 12, 0, 1, 16, 8, 0, 0, 4, 0, 0, 0, 0, 0, 32,
            0, 1, 20, 0, 0, 2, 2, 0, 1, 2, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 5, 2, 0, 1,
            3, 10, 8, 18, 0, 0, 4, 1, 126, 1, 0, 0, 0, 0, 0, 0, 16, 0, 0, 0, 0, 0, 0, 0, 21, 18, 0,
            0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
            12, 46, 0, 0, 2, 0, 6, 0, 20, 0, 4, 0, 83, 108, 111, 112, 101, 0, 17, 32, 63, 0, 8, 0, 0,
            0, 0, 0, 64, 0, 52, 11, 0, 52, 255, 3, 0, 0, 2, 0, 0, 0, 123, 20, 174, 71, 225, 122, 132,
            63, 134, 191, 100, 14, 100, 0, 0, 0, 200, 0, 0, 0, 44, 1, 0, 0, 144, 1, 0, 0,
        ];
        const MINIMAL_GEOTIFF: [u8; 250] = [
            73, 73, 42, 0, 8, 0, 0, 0, 12, 0, 0, 1, 4, 0, 1, 0, 0, 0, 2, 0, 0, 0, 1, 1, 4, 0, 1, 0,
            0, 0, 2, 0, 0, 0, 2, 1, 3, 0, 1, 0, 0, 0, 8, 0, 0, 0, 3, 1, 3, 0, 1, 0, 0, 0, 1, 0, 0, 0,
            6, 1, 3, 0, 1, 0, 0, 0, 1, 0, 0, 0, 17, 1, 4, 0, 1, 0, 0, 0, 246, 0, 0, 0, 21, 1, 3, 0,
            1, 0, 0, 0, 1, 0, 0, 0, 22, 1, 4, 0, 1, 0, 0, 0, 2, 0, 0, 0, 23, 1, 4, 0, 1, 0, 0, 0, 4,
            0, 0, 0, 14, 131, 12, 0, 3, 0, 0, 0, 158, 0, 0, 0, 130, 132, 12, 0, 6, 0, 0, 0, 182, 0,
            0, 0, 175, 135, 3, 0, 8, 0, 0, 0, 230, 0, 0, 0, 0, 0, 0, 0, 252, 169, 241, 210, 77, 98,
            80, 63, 252, 169, 241, 210, 77, 98, 80, 63, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 96, 97, 64, 0, 0, 0, 0,
            0, 128, 65, 64, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 0, 0, 1, 0, 0, 8, 0, 0, 1, 0, 230,
            16, 10, 80, 160, 240,
        ];
        let gpkg: &[u8] = include_bytes!("../../ibis-formats/tests/data/preview.gpkg");
        let law_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Law Era="Reiwa" Year="1" Num="1"><LawNum>令和元年法律第一号</LawNum><LawBody><LawTitle>試験法</LawTitle><MainProvision><Article Num="1"><ArticleTitle>第一条</ArticleTitle><Paragraph Num="1"><ParagraphNum/><ParagraphSentence><Sentence>目的を定める。</Sentence></ParagraphSentence></Paragraph></Article></MainProvision></LawBody></Law>"#.as_bytes();

        let dir = tempfile::tempdir().unwrap();
        let mut service = Service::new(&[dir.path().to_path_buf()], false, crate::Limits::default());
        let cases: &[(&str, &[u8], &str, &str)] = &[
            ("obs.h5", &SYNTHETIC_HDF5, "hdf5", "/Image\\_data/SST"),
            ("roads.gpkg", gpkg, "geopackage", "Road &#124; lines"),
            ("ortho.tif", &MINIMAL_GEOTIFF, "geotiff", "EPSG:4326"),
            ("note.xml", br#"<?xml version="1.0"?><note><title>Greeting</title></note>"#, "xml", "Greeting"),
            ("statute.xml", law_xml, "lawtext", "第一条"),
        ];
        for (filename, content, format, expected) in cases {
            let path = dir.path().join(filename);
            std::fs::write(&path, content).unwrap();
            for tool in ["app_get_document_markdown", "app_get_document_structure"] {
                let result = service.call(tool, &json!({ "path": path })).unwrap();
                assert_eq!(result["format"], *format, "{filename} via {tool}");
                assert!(
                    result["markdown"].as_str().unwrap().contains(expected),
                    "{filename} via {tool} missing {expected}"
                );
            }
        }
    }
}
