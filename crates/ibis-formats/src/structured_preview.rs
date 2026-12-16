// SPDX-License-Identifier: AGPL-3.0-only
//! Read-only inspection of foreign structured data. Values are never evaluated.

use std::collections::BTreeMap;

use sorane_vc::sd_jwt_import::{
    ParsedCredential, parse_sd_jwt, parse_single_mdoc_bytes, parse_single_mdoc_text,
};
use serde_json::Value;

pub mod ai_datasets;
pub mod cloud_iac;
pub mod code_tree;
pub mod columnar_sql;
pub mod notebook_schema;
pub mod ontology;
pub mod personas_evals;
pub mod visual;
pub mod workbook;
pub mod xml_references;
pub mod xml_view;

pub use visual::{CalloutTone, PreviewBlock, PreviewSummary, TableCellValue, ValueKind};
pub use workbook::{open_as_workbook, preview_to_workbook, sheet_to_json, sheet_to_xml};

const MAX_BYTES: usize = 1024 * 1024;
pub const SIZE_LIMIT_ERROR: &str = "Structured preview accepts files up to 1 MiB";
const MAX_FIELDS: usize = 1_000;
const MAX_DEPTH: usize = 32;

pub struct Field {
    pub name: String,
    pub path: String,
    pub value: String,
}

pub struct Preview {
    pub format: &'static str,
    pub fields: Vec<Field>,
    pub credential: Option<CredentialDetails>,
    pub summary: PreviewSummary,
    pub blocks: Vec<PreviewBlock>,
}

pub struct CredentialDetails {
    pub credential_type: Option<String>,
    pub issuer: Option<String>,
    pub matching_digests: usize,
}

pub fn supports_extension(extension: &str) -> bool {
    [
        "json", "jsonld", "jsonl", "ndjson", "yaml", "yml", "toml", "ipynb", "xml", "rdf", "owl",
        "ttl", "nt", "nq", "trig", "parquet", "arrow", "ipc", "feather", "sql", "sd-jwt", "mdoc",
        "sarif", "tf", "tfvars",
    ]
    .iter()
    .any(|candidate| extension.eq_ignore_ascii_case(candidate))
}

pub fn read(extension: &str, bytes: &[u8]) -> Result<Preview, String> {
    let raw_len = bytes.len();
    if raw_len > MAX_BYTES {
        return Err(SIZE_LIMIT_ERROR.into());
    }
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let text =
        || std::str::from_utf8(bytes).map_err(|_| "The preview requires UTF-8 text".to_string());
    let mut fields = Vec::new();
    let mut blocks = Vec::new();
    let mut ai_override: Option<(PreviewSummary, Vec<PreviewBlock>)> = None;
    let format = match extension.to_ascii_lowercase().as_str() {
        "json" => {
            let data: Value = serde_json::from_slice(bytes).map_err(|_| "Invalid JSON")?;
            json_fields(&data, "", "/", 0, &mut fields)?;
            ai_override = notebook_schema::try_build_schema_or_openapi_blocks(
                &data,
                raw_len,
                &fields,
            )
            .or_else(|| cloud_iac::try_build_sarif_blocks(&data, raw_len, &fields))
            .or_else(|| cloud_iac::try_build_tfplan_blocks(&data, raw_len, &fields))
            .or_else(|| ontology::try_build_jsonld_blocks(&data, raw_len, &fields))
            .or_else(|| ai_datasets::try_build_ai_blocks_from_value(&data, raw_len, &fields));
            if ai_override.is_none() {
                visual::build_json_blocks(&data, "", "", 0, &mut blocks)?;
            }
            "JSON"
        }
        "sarif" => {
            let (s_fields, summary, s_blocks) = cloud_iac::read_sarif(bytes, raw_len)?;
            return Ok(Preview {
                format: "SARIF",
                fields: s_fields,
                credential: None,
                summary,
                blocks: s_blocks,
            });
        }
        "tf" | "tfvars" => {
            let src = text()?;
            let is_tfvars = extension.eq_ignore_ascii_case("tfvars");
            let (h_fields, summary, h_blocks) = cloud_iac::read_hcl(src, raw_len, is_tfvars)?;
            return Ok(Preview {
                format: if is_tfvars { "Terraform Vars" } else { "Terraform HCL" },
                fields: h_fields,
                credential: None,
                summary,
                blocks: h_blocks,
            });
        }
        "jsonld" => {
            let (ld_fields, summary, ld_blocks) = ontology::read_jsonld(bytes, raw_len)?;
            return Ok(Preview {
                format: "JSON-LD",
                fields: ld_fields,
                credential: None,
                summary,
                blocks: ld_blocks,
            });
        }
        "ipynb" => {
            let (nb_fields, summary, nb_blocks) = notebook_schema::read_ipynb(bytes, raw_len)?;
            return Ok(Preview {
                format: "Jupyter Notebook",
                fields: nb_fields,
                credential: None,
                summary,
                blocks: nb_blocks,
            });
        }
        "jsonl" | "ndjson" => {
            let src = text()?;
            let (j_fields, summary, j_blocks) = ai_datasets::read_jsonl(src, raw_len)?;
            return Ok(Preview {
                format: "JSONL",
                fields: j_fields,
                credential: None,
                summary,
                blocks: j_blocks,
            });
        }
        "yaml" | "yml" => {
            let src = text()?;
            let data: Value = serde_saphyr::from_str(src).map_err(|_| "Invalid YAML")?;
            json_fields(&data, "", "/", 0, &mut fields)?;
            ai_override = notebook_schema::try_build_schema_or_openapi_blocks(
                &data,
                raw_len,
                &fields,
            )
            .or_else(|| ai_datasets::try_build_ai_blocks_from_value(&data, raw_len, &fields));
            if ai_override.is_none() {
                visual::build_json_blocks(&data, "", "", 0, &mut blocks)?;
            }
            "YAML"
        }
        "toml" => {
            let src = text()?;
            let data = notebook_schema::parse_toml_to_value(src)?;
            json_fields(&data, "", "/", 0, &mut fields)?;
            visual::build_json_blocks(&data, "", "", 0, &mut blocks)?;
            "TOML"
        }
        "xml" => {
            let doc = parse_xml(bytes)?;
            let root = doc.root_element();
            let root_path = format!(
                "/{}",
                xml_name(root.tag_name().namespace(), root.tag_name().name())
            );
            xml_fields(root, &root_path, 0, &mut fields)?;
            ai_override = ontology::try_build_rdf_xml_blocks(&doc, raw_len, &fields);
            if ai_override.is_none() {
                visual::build_xml_blocks(root, &root_path, 0, &mut blocks)?;
            }
            "XML"
        }
        "rdf" | "owl" => {
            let (r_fields, summary, r_blocks) = ontology::read_rdf_xml(bytes, raw_len)?;
            return Ok(Preview {
                format: if extension.eq_ignore_ascii_case("owl") {
                    "OWL"
                } else {
                    "RDF/XML"
                },
                fields: r_fields,
                credential: None,
                summary,
                blocks: r_blocks,
            });
        }
        "ttl" | "nt" | "nq" | "trig" => {
            let src = text()?;
            let (t_fields, summary, t_blocks) =
                ontology::read_turtle_family(extension, src, raw_len)?;
            let fmt = match extension.to_ascii_lowercase().as_str() {
                "nt" => "N-Triples",
                "nq" => "N-Quads",
                "trig" => "TriG",
                _ => "Turtle",
            };
            return Ok(Preview {
                format: fmt,
                fields: t_fields,
                credential: None,
                summary,
                blocks: t_blocks,
            });
        }
        "parquet" => {
            let (p_fields, summary, p_blocks) = columnar_sql::read_parquet(bytes, raw_len)?;
            return Ok(Preview {
                format: "Parquet",
                fields: p_fields,
                credential: None,
                summary,
                blocks: p_blocks,
            });
        }
        "arrow" | "ipc" | "feather" => {
            let (a_fields, summary, a_blocks) = columnar_sql::read_arrow_ipc(bytes, raw_len)?;
            return Ok(Preview {
                format: "Arrow IPC",
                fields: a_fields,
                credential: None,
                summary,
                blocks: a_blocks,
            });
        }
        "sql" => {
            let src = text()?;
            let (s_fields, summary, s_blocks) = columnar_sql::read_sql(src, raw_len)?;
            return Ok(Preview {
                format: "SQL",
                fields: s_fields,
                credential: None,
                summary,
                blocks: s_blocks,
            });
        }
        "sd-jwt" => return credential("SD-JWT", raw_len, parse_sd_jwt(text()?, None)),
        "mdoc" => {
            return credential(
                "mdoc",
                raw_len,
                match std::str::from_utf8(bytes) {
                    Ok(text)
                        if text
                            .trim()
                            .bytes()
                            .all(|b| b.is_ascii_graphic() || b.is_ascii_whitespace()) =>
                    {
                        parse_single_mdoc_text(text, None)
                    }
                    _ => parse_single_mdoc_bytes(bytes, None),
                },
            );
        }
        _ => return Err("Unsupported structured preview format".into()),
    };
    let (summary, blocks) = match ai_override {
        Some((s, b)) => (s, b),
        None => (
            visual::summarize_blocks(raw_len, fields.len(), &blocks, None, Vec::new()),
            blocks,
        ),
    };
    Ok(Preview {
        format,
        fields,
        credential: None,
        summary,
        blocks,
    })
}

fn credential(
    format: &'static str,
    byte_size: usize,
    parsed: Result<ParsedCredential, String>,
) -> Result<Preview, String> {
    let parsed = parsed.map_err(|_| "Invalid or unsupported credential data")?;
    let mut fields = Vec::new();
    for claim in parsed.claims {
        if format == "SD-JWT" && matches!(claim.path.as_str(), "iss" | "vct") {
            continue;
        }
        let (name, path) = if let Some((namespace, element)) = claim.mdoc_element {
            let path = format!(
                "/{}/{}",
                pointer_segment(&namespace),
                pointer_segment(&element)
            );
            (element, path)
        } else {
            let name = claim
                .path
                .rsplit('.')
                .next()
                .unwrap_or(&claim.path)
                .to_owned();
            (name, claim.path)
        };
        push(&mut fields, &path, &name, claim.value.to_json())?;
    }
    let blocks = visual::blocks_from_fields(&fields);
    let summary = visual::summarize_blocks(byte_size, fields.len(), &blocks, None, Vec::new());
    Ok(Preview {
        format,
        fields,
        credential: Some(CredentialDetails {
            credential_type: match format {
                "SD-JWT" if parsed.vct_or_doctype == "urn:example:sd-jwt:1" => None,
                _ => Some(parsed.vct_or_doctype),
            },
            issuer: parsed.issuer,
            matching_digests: parsed.digests_verified,
        }),
        summary,
        blocks,
    })
}

fn pointer_segment(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

fn push(fields: &mut Vec<Field>, path: &str, name: &str, value: String) -> Result<(), String> {
    if fields.len() == MAX_FIELDS || path.len() > 4_096 {
        return Err("Structured preview is limited to 1,000 fields and 4 KiB paths".into());
    }
    fields.push(Field {
        name: name.into(),
        path: if path.is_empty() {
            "/".into()
        } else {
            path.into()
        },
        value,
    });
    Ok(())
}

fn check_depth(depth: usize) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("Structured preview is limited to 32 levels".into());
    }
    Ok(())
}

fn json_fields(
    value: &Value,
    path: &str,
    name: &str,
    depth: usize,
    fields: &mut Vec<Field>,
) -> Result<(), String> {
    check_depth(depth)?;
    match value {
        Value::Object(map) if !map.is_empty() => {
            for (key, value) in map {
                json_fields(
                    value,
                    &format!("{path}/{}", pointer_segment(key)),
                    key,
                    depth + 1,
                    fields,
                )?;
            }
        }
        Value::Array(list) if !list.is_empty() => {
            for (index, value) in list.iter().enumerate() {
                json_fields(
                    value,
                    &format!("{path}/{index}"),
                    &format!("[{index}]"),
                    depth + 1,
                    fields,
                )?;
            }
        }
        value => push(fields, path, name, value.to_string())?,
    }
    Ok(())
}

fn md_cell(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars().take(512) {
        match ch {
            '|' => out.push_str("&#124;"),
            '\\' => out.push_str("&#92;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            c if c.is_control() => out.push(' '),
            _ => out.push(ch),
        }
    }
    out
}

pub fn preview_to_markdown(preview: &Preview) -> String {
    use std::fmt::Write as _;

    let mut out = format!("# {} プレビュー\n\n", preview.format);
    if let Some(schema) = &preview.summary.detected_schema {
        let _ = writeln!(out, "- 種別: {}", md_cell(schema));
    }
    let _ = writeln!(
        out,
        "- サイズ: {} B · 項目数: {} · 最大深さ: {} · 表数: {}",
        preview.summary.byte_size,
        preview.summary.field_count,
        preview.summary.max_depth,
        preview.summary.table_count
    );
    for warning in &preview.summary.warnings {
        let _ = writeln!(out, "- 注意: {}", md_cell(warning));
    }
    if !preview.fields.is_empty() {
        out.push_str("\n| パス | 項目 | 値 |\n| --- | --- | --- |\n");
        for field in &preview.fields {
            let _ = writeln!(
                out,
                "| {} | {} | {} |",
                md_cell(&field.path),
                md_cell(&field.name),
                md_cell(&field.value)
            );
        }
    }
    out.push_str("\n読み取り専用の構造プレビューです（上限: 1 MiB、1,000 項目、深さ 32）。\n");
    out
}

pub fn to_markdown(extension: &str, bytes: &[u8]) -> Result<String, crate::Error> {
    let preview = read(extension, bytes).map_err(crate::Error::new)?;
    Ok(preview_to_markdown(&preview))
}

fn parse_xml(bytes: &[u8]) -> Result<roxmltree::Document<'_>, String> {
    if ibis_ooxml::nesting::element_nesting_exceeds(bytes, ibis_ooxml::nesting::MAX_ELEMENT_NESTING)
    {
        return Err("XML の要素の入れ子が深すぎます".into());
    }
    crate::xml::parse(bytes, 8_000).map_err(|error| match error {
        crate::xml::ParseError::Encoding => "The preview requires UTF-8 text".into(),
        crate::xml::ParseError::Xml(_) => "Invalid or unsupported XML".into(),
    })
}

fn xml_name(namespace: Option<&str>, local: &str) -> String {
    namespace.map_or_else(|| local.to_owned(), |ns| format!("{{{ns}}}{local}"))
}

fn xml_fields(
    node: roxmltree::Node<'_, '_>,
    path: &str,
    depth: usize,
    fields: &mut Vec<Field>,
) -> Result<(), String> {
    check_depth(depth)?;
    for attr in node.attributes() {
        let name = xml_name(attr.namespace(), attr.name());
        push(
            fields,
            &format!("{path}/@{name}"),
            attr.name(),
            attr.value().into(),
        )?;
    }
    let mut siblings = BTreeMap::<String, usize>::new();
    let mut text_index = 0;
    let mut has_elements = false;
    for child in node.children() {
        if child.is_element() {
            has_elements = true;
            let name = xml_name(child.tag_name().namespace(), child.tag_name().name());
            let index = siblings.entry(name.clone()).or_default();
            *index += 1;
            xml_fields(child, &format!("{path}/{name}[{index}]"), depth + 1, fields)?;
        } else if let Some(text) = child
            .text()
            .filter(|text| child.is_text() && !text.trim().is_empty())
        {
            text_index += 1;
            push(
                fields,
                &format!("{path}/#text[{text_index}]"),
                node.tag_name().name(),
                text.into(),
            )?;
        }
    }
    if !has_elements && text_index == 0 {
        push(fields, path, node.tag_name().name(), String::new())?;
    }
    Ok(())
}
