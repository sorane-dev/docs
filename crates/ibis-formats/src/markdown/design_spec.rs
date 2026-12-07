// SPDX-License-Identifier: AGPL-3.0-only

use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
};

use serde_json::{Map, Value};

use crate::format_util::{SvgCanvas, escape_xml};
use crate::structured_preview::{PreviewBlock, TableCellValue, ValueKind, notebook_schema};

pub(super) const MARKER: &str = "__design_spec__";
const MAX_SOURCE: usize = 1024 * 1024;
const MAX_LINES: usize = 52;

pub(super) fn is_spec(info: &str) -> bool {
    info.split_ascii_whitespace().next().is_some_and(|word| {
        word.eq_ignore_ascii_case("openapi") || word.eq_ignore_ascii_case("json-schema")
    })
}

pub(super) fn source_parts(alt: &ibis_doc_model::AltText) -> Option<(&str, &str)> {
    let (info, source) = alt.description.split_once('\n')?;
    (alt.title == MARKER && is_spec(info)).then_some((info, source))
}

pub(super) fn render(
    info: &str,
    source: &str,
    base_dir: Option<&Path>,
) -> Result<(String, u32, u32), String> {
    let mut options = info.split_ascii_whitespace();
    let openapi = options
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case("openapi"));
    let mut file = None;
    let mut operation = None;
    for option in options {
        match option.split_once('=') {
            Some(("src", value)) if !value.is_empty() && file.is_none() => file = Some(value),
            Some(("operation", value)) if openapi && !value.is_empty() && operation.is_none() => {
                operation = Some(value);
            }
            _ => return Err(format!("Unknown or duplicate option: {option}")),
        }
    }
    if file.is_some() && !source.trim().is_empty() {
        return Err("A src= fence must have an empty body".into());
    }

    let mut documents = Documents::new(base_dir);
    let name = match file {
        Some(file) => documents.path(None, file)?,
        None => PathBuf::new(),
    };
    let root = if file.is_some() {
        documents.read(&name)?.clone()
    } else {
        parse(source)?
    };
    let map = root.as_object().ok_or("Expected a YAML or JSON object")?;
    let (title, blocks) = if openapi {
        let version = root
            .get("openapi")
            .and_then(Value::as_str)
            .filter(|version| version.starts_with("3."))
            .ok_or("Expected an OpenAPI 3 document")?;
        let title = format!("OpenAPI {version}  {}", string(&root["info"]["title"]));
        if let Some(id) = operation {
            let view = operation_view(&mut documents, &name, &root, id)?;
            (title, view)
        } else {
            let (_, blocks) = notebook_schema::build_openapi_preview(map, 0, 0);
            (title, blocks)
        }
    } else {
        let (_, blocks) = notebook_schema::build_json_schema_preview(map, 0, 0);
        let title = format!("JSON Schema  {}", string(&root["title"]));
        (title, blocks)
    };
    Ok(draw(&title, &blocks))
}

fn parse(source: &str) -> Result<Value, String> {
    if source.len() > MAX_SOURCE {
        return Err("The specification exceeds 1 MiB".into());
    }
    let options = serde_saphyr::options! {
        duplicate_keys: serde_saphyr::options::DuplicateKeyPolicy::Error,
        reject_unsupported_tags: true,
        budget: serde_saphyr::budget! { max_documents: 1, max_depth: 40, max_aliases: 32 },
    };
    serde_saphyr::from_str_with_options(source.trim_start_matches('\u{feff}'), options)
        .map_err(|err| format!("Invalid YAML or JSON: {err}"))
}

struct Documents<'a> {
    base: Option<&'a Path>,
    files: std::collections::HashMap<PathBuf, Value>,
}

impl<'a> Documents<'a> {
    fn new(base: Option<&'a Path>) -> Self {
        Self {
            base,
            files: Default::default(),
        }
    }

    fn path(&self, document: Option<&Path>, relative: &str) -> Result<PathBuf, String> {
        let decoded = percent_encoding::percent_decode_str(relative)
            .decode_utf8()
            .map_err(|_| "Invalid UTF-8 in the file reference")?;
        if decoded.starts_with(['/', '\\']) || decoded.contains([':', '\\', '?', '#']) {
            return Err("Use a relative file in the Markdown document folder".into());
        }
        self.confined_path(document, &decoded)
    }

    #[cfg(not(target_family = "wasm"))]
    fn confined_path(&self, document: Option<&Path>, relative: &str) -> Result<PathBuf, String> {
        let base = self
            .base
            .and_then(|base| std::fs::canonicalize(base).ok())
            .ok_or(
                "Open the Markdown file from a folder to resolve src= and external references",
            )?;
        let directory = document
            .and_then(Path::parent)
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(&base);
        super::resolve_confined_file(&directory.join(relative), &base).ok_or_else(|| {
            format!("File is missing or outside the Markdown document folder: {relative}")
        })
    }

    #[cfg(target_family = "wasm")]
    fn confined_path(&self, _document: Option<&Path>, _relative: &str) -> Result<PathBuf, String> {
        let _ = self.base;
        Err("Use an inline specification in this environment".into())
    }

    #[cfg(not(target_family = "wasm"))]
    fn read(&mut self, path: &Path) -> Result<&Value, String> {
        use std::collections::hash_map::Entry;
        use std::io::Read as _;
        if self.files.len() >= 8 && !self.files.contains_key(path) {
            return Err("The preview can load at most eight specification files".into());
        }
        Ok(match self.files.entry(path.to_owned()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let mut source = String::new();
                std::fs::File::open(path)
                    .and_then(|file| file.take(MAX_SOURCE as u64 + 1).read_to_string(&mut source))
                    .map_err(|_| {
                        format!(
                            "Could not read {}",
                            path.file_name().unwrap_or_default().to_string_lossy()
                        )
                    })?;
                entry.insert(parse(&source)?)
            }
        })
    }

    #[cfg(target_family = "wasm")]
    fn read(&mut self, _path: &Path) -> Result<&Value, String> {
        let _ = &self.files;
        Err("Use an inline specification in this environment".into())
    }

    fn resolve(
        &mut self,
        mut path: PathBuf,
        root: &Value,
        mut value: Value,
    ) -> Result<(PathBuf, Value), String> {
        for _ in 0..16 {
            let Some(reference) = value.get("$ref").and_then(Value::as_str) else {
                return Ok((path, value));
            };
            let (file, fragment) = reference.split_once('#').unwrap_or((reference, ""));
            let pointer = percent_encoding::percent_decode_str(fragment)
                .decode_utf8()
                .map_err(|_| "Invalid UTF-8 in the reference fragment")?;
            if !file.is_empty() {
                path = self.path(Some(&path), file)?;
            }
            let document = if path.as_os_str().is_empty() {
                root
            } else {
                self.read(&path)?
            };
            value = document
                .pointer(&pointer)
                .cloned()
                .ok_or_else(|| format!("Unresolved reference: {reference}"))?;
        }
        Err("Reference chain exceeds 16 links or contains a cycle".into())
    }
}

const METHODS: &[&str] = &[
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

fn operation_view(
    documents: &mut Documents<'_>,
    name: &Path,
    root: &Value,
    id: &str,
) -> Result<Vec<PreviewBlock>, String> {
    let paths = root["paths"]
        .as_object()
        .ok_or("No paths in the OpenAPI document")?;
    let mut selected = None;
    for (path, item) in paths {
        let (location, item) = documents.resolve(name.to_owned(), root, item.clone())?;
        for &method in METHODS {
            if item[method]["operationId"].as_str() == Some(id) {
                if selected.is_some() {
                    return Err(format!("Duplicate operationId: {id}"));
                }
                selected = Some((path, method, location.clone(), item.clone()));
            }
        }
    }
    let (path, method, location, item) =
        selected.ok_or_else(|| format!("Unknown operationId: {id}"))?;
    let op = &item[method];
    let security = op.get("security").or_else(|| root.get("security"));
    let security = security
        .and_then(Value::as_array)
        .map(|alternatives| {
            if alternatives.is_empty() {
                return "None required".to_owned();
            }
            alternatives
                .iter()
                .map(|set| {
                    let names = set
                        .as_object()
                        .map(|set| set.keys().cloned().collect::<Vec<_>>().join(" + "));
                    names
                        .filter(|value| !value.is_empty())
                        .unwrap_or_else(|| "Anonymous".into())
                })
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .unwrap_or_else(|| "Unspecified".into());
    let mut blocks = vec![table(
        format!("{} {path}", method.to_ascii_uppercase()),
        &["Item", "Value"],
        vec![
            vec!["Operation".into(), id.into()],
            vec!["Summary".into(), string(&op["summary"]).into()],
            vec!["Security".into(), security],
        ],
    )];

    let mut parameters = Map::new();
    for entry in [item.get("parameters"), op.get("parameters")]
        .into_iter()
        .flatten()
        .filter_map(Value::as_array)
        .flatten()
    {
        let (path, parameter) = documents.resolve(location.clone(), root, entry.clone())?;
        let schema = schema_text(documents, path, root, &parameter["schema"])?;
        let key = format!(
            "{} {}",
            string(&parameter["in"]),
            string(&parameter["name"])
        );
        let required = if parameter["required"] == true {
            "required"
        } else {
            "optional"
        };
        let detail = [schema.as_str(), required, string(&parameter["description"])]
            .into_iter()
            .filter(|value| !value.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        parameters.insert(key, Value::String(detail));
    }
    if !parameters.is_empty() {
        blocks.push(table(
            "Parameters".into(),
            &["Location and name", "Schema"],
            parameters
                .into_iter()
                .map(|(key, v)| vec![key, string(&v).into()])
                .collect(),
        ));
    }
    if let Some(body) = op.get("requestBody") {
        let (path, body) = documents.resolve(location.clone(), root, body.clone())?;
        let rows = content_rows(documents, &path, root, &body)?;
        let title = if body["required"] == true {
            "Request body (required)"
        } else {
            "Request body"
        };
        blocks.push(table(
            title.into(),
            &["Media type", "Schema and example"],
            rows,
        ));
    }
    if let Some(responses) = op.get("responses").and_then(Value::as_object) {
        let mut rows = Vec::new();
        for (status, response) in responses {
            let (path, response) = documents.resolve(location.clone(), root, response.clone())?;
            let description = string(&response["description"]);
            let media = content_rows(documents, &path, root, &response)?;
            let detail = std::iter::once(description.to_owned())
                .chain(media.into_iter().map(|row| row.join(" · ")))
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            rows.push(vec![status.clone(), detail]);
        }
        blocks.push(table("Responses".into(), &["Status", "Result"], rows));
    }
    Ok(blocks)
}

fn content_rows(
    documents: &mut Documents<'_>,
    path: &Path,
    root: &Value,
    entity: &Value,
) -> Result<Vec<Vec<String>>, String> {
    let mut rows = Vec::new();
    for (kind, content) in entity["content"].as_object().into_iter().flatten() {
        let schema = schema_text(documents, path.to_owned(), root, &content["schema"])?;
        let example = content
            .get("example")
            .or_else(|| content["schema"].get("example"))
            .map(|example| format!("Example  {example}"))
            .unwrap_or_default();
        let detail = [schema, example]
            .into_iter()
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        rows.push(vec![kind.clone(), detail]);
    }
    Ok(rows)
}

fn schema_text(
    documents: &mut Documents<'_>,
    path: PathBuf,
    root: &Value,
    schema: &Value,
) -> Result<String, String> {
    let (_, schema) = documents.resolve(path, root, schema.clone())?;
    let kind = schema
        .get("type")
        .map(|t| {
            t.as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| t.to_string())
        })
        .unwrap_or_default();
    if let Some(properties) = schema["properties"].as_object() {
        let required = schema["required"].as_array();
        let fields = properties
            .iter()
            .take(24)
            .map(|(name, prop)| {
                let field_type = string(&prop["type"]);
                let flag = if required
                    .is_some_and(|keys| keys.iter().any(|key| key.as_str() == Some(name)))
                {
                    " (required)"
                } else {
                    ""
                };
                if field_type.is_empty() {
                    format!("{name}{flag}")
                } else {
                    format!("{name}: {field_type}{flag}")
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        return Ok(format!(
            "{}{}{}",
            if kind.is_empty() { "object" } else { &kind },
            if fields.is_empty() { "" } else { " · " },
            fields
        ));
    }
    Ok(kind)
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn table(title: String, headers: &[&str], rows: Vec<Vec<String>>) -> PreviewBlock {
    PreviewBlock::Table {
        title: Some(title),
        depth: 0,
        headers: headers.iter().map(|s| (*s).into()).collect(),
        rows: rows
            .into_iter()
            .map(|row| {
                row.into_iter()
                    .map(|text| TableCellValue {
                        text,
                        kind: ValueKind::String,
                    })
                    .collect()
            })
            .collect(),
    }
}

pub(super) fn diagnostic(error: &str) -> (String, u32, u32) {
    draw(
        "Specification preview unavailable",
        &[table(
            "Check the source".into(),
            &["Message"],
            vec![vec![error.chars().take(700).collect()]],
        )],
    )
}

fn draw(title: &str, blocks: &[PreviewBlock]) -> (String, u32, u32) {
    const WIDTH: u32 = 940;
    let mut lines = Vec::new();
    for block in blocks {
        let PreviewBlock::Table {
            title,
            headers,
            rows,
            ..
        } = block
        else {
            continue;
        };
        if let Some(title) = title {
            lines.push((title.clone(), true));
        }
        for row in rows {
            let fields = row
                .iter()
                .enumerate()
                .filter(|(_, cell)| !cell.text.is_empty())
                .map(|(column, cell)| {
                    let label = if headers.len() > 2 && column != 0 {
                        headers.get(column).map(String::as_str).unwrap_or_default()
                    } else {
                        ""
                    };
                    if label.is_empty() {
                        cell.text.clone()
                    } else {
                        format!("{label}  {}", cell.text)
                    }
                })
                .collect::<Vec<_>>()
                .join("  ·  ");
            if !fields.is_empty() {
                lines.extend(
                    fields
                        .lines()
                        .flat_map(|s| crate::mermaid::wrap_piece(s, (WIDTH - 54) as f32, 19.0))
                        .map(|line| (line, false)),
                );
            }
            if lines.len() > MAX_LINES {
                break;
            }
        }
        if lines.len() > MAX_LINES {
            break;
        }
    }
    if lines.len() > MAX_LINES {
        lines.truncate(MAX_LINES);
        lines.push(("More entries in the source".into(), false));
    }
    let height = 66 + 28 * lines.len() as u32 + 18;
    let title = crate::mermaid::wrap_piece(title.trim(), 890.0, 24.0);
    let title = title.first().map_or("", String::as_str);
    let mut svg = SvgCanvas::new(f64::from(WIDTH), f64::from(height), "#f8fafc");
    let _ = write!(
        svg.body_mut(),
        r##"<rect width="940" height="58" fill="#12344d"/><text x="24" y="37" fill="white" font-family="sans-serif" font-weight="bold" font-size="24">{}</text>"##,
        escape_xml(title)
    );
    for (index, (line, heading)) in lines.into_iter().enumerate() {
        let y = 84 + 28 * index;
        if heading {
            let _ = write!(
                svg.body_mut(),
                r##"<rect x="0" y="{}" width="940" height="26" fill="#e0edf5"/>"##,
                y - 19
            );
        }
        let weight = if heading { "bold" } else { "normal" };
        let _ = write!(
            svg.body_mut(),
            r##"<text x="24" y="{y}" fill="#172d42" font-family="sans-serif" font-weight="{weight}" font-size="19">{}</text>"##,
            escape_xml(&line)
        );
    }
    (svg.finish(), WIDTH, height)
}
