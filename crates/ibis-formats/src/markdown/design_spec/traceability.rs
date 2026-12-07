// SPDX-License-Identifier: AGPL-3.0-only

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use pulldown_cmark::{Event, Options, Parser, Tag};
use serde::Deserialize;

use super::{Documents, MAX_SOURCE, PreviewBlock, parse, read_text, table};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Traceability {
    title: String,
    requirements: Vec<Requirement>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Requirement {
    id: String,
    title: String,
    #[serde(default)]
    decisions: Vec<String>,
    #[serde(default)]
    tests: Vec<String>,
}

pub(super) fn view(
    documents: &Documents<'_>,
    document: &Path,
    source: &str,
) -> Result<(String, Vec<PreviewBlock>), String> {
    let model: Traceability = serde_json::from_value(parse(source)?)
        .map_err(|err| format!("Invalid requirements: {err}"))?;
    if model.requirements.is_empty() || model.requirements.len() > 100 {
        return Err("A traceability view requires 1–100 requirements".into());
    }
    let mut ids = HashSet::new();
    let mut targets = HashMap::new();
    let mut rows = Vec::new();
    let mut missing = 0;
    for req in model.requirements {
        if req.id.trim().is_empty() || !ids.insert(req.id.clone()) {
            return Err(format!("Empty or duplicate requirement ID: {}", req.id));
        }
        missing += usize::from(req.tests.is_empty());
        let status = |targets: &mut HashMap<_, _>, references: &[String], extension| {
            if references.is_empty() {
                return "Missing".into();
            }
            references
                .iter()
                .take(12)
                .map(|link| {
                    let result = verify(documents, document, link, extension, targets)
                        .unwrap_or_else(|error| format!("Invalid: {error}"));
                    format!("{link}\n{result}")
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let decisions = status(&mut targets, &req.decisions, "md");
        let tests = status(&mut targets, &req.tests, "feature");
        rows.push(vec![
            format!("{} · {}", req.id, req.title),
            decisions,
            tests,
        ]);
    }
    let summary = format!(
        "{} requirements · {missing} without an acceptance test",
        rows.len()
    );
    Ok((
        model.title,
        vec![table(
            summary,
            &["Requirement", "ADR / design", "Acceptance test"],
            rows,
        )],
    ))
}

fn verify(
    documents: &Documents<'_>,
    document: &Path,
    link: &str,
    extension: &str,
    targets: &mut HashMap<PathBuf, Result<HashSet<String>, String>>,
) -> Result<String, String> {
    let (file, fragment) = link
        .split_once('#')
        .ok_or("Include a named fragment after #")?;
    let fragment = percent_encoding::percent_decode_str(fragment)
        .decode_utf8()
        .map_err(|_| "Invalid fragment")?;
    if file.is_empty() || fragment.is_empty() {
        return Err("Include a file and a named fragment".into());
    }
    if cfg!(target_family = "wasm") || documents.base.is_none() {
        return Ok("Unchecked in this environment".into());
    }
    let path = documents.path(Some(document), file)?;
    if !path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
    {
        return Err(format!("Expected a .{extension} file"));
    }
    if targets.len() >= 32 && !targets.contains_key(&path) {
        return Ok("Unchecked after 32 files".into());
    }
    let entries = targets
        .entry(path.clone())
        .or_insert_with(|| {
            let text = read_text(&path)?;
            if text.len() > MAX_SOURCE {
                return Err("Target exceeds 1 MiB".into());
            }
            let text = text.trim_start_matches('\u{feff}');
            if extension == "feature" {
                feature_tags(text)
            } else {
                Ok(markdown_ids(text))
            }
        })
        .as_ref()
        .map_err(Clone::clone)?;
    Ok(if entries.contains(fragment.trim_start_matches('@')) {
        "Found"
    } else {
        "Fragment not found"
    }
    .into())
}

fn markdown_ids(source: &str) -> HashSet<String> {
    let opts = Options::ENABLE_HEADING_ATTRIBUTES | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    Parser::new_ext(source, opts)
        .filter_map(|event| {
            if let Event::Start(Tag::Heading { id: Some(id), .. }) = event {
                Some(id.into_string())
            } else {
                None
            }
        })
        .collect()
}

fn feature_tags(source: &str) -> Result<HashSet<String>, String> {
    let feature = gherkin::Feature::parse(source, gherkin::GherkinEnv::default())
        .map_err(|err| err.to_string())?;
    let has_scenarios = !feature.scenarios.is_empty()
        || feature.rules.iter().any(|rule| !rule.scenarios.is_empty());
    let mut tags = HashSet::new();
    if has_scenarios {
        tags.extend(feature.tags);
    }
    for scenario in feature.scenarios {
        tags.extend(scenario.tags);
    }
    for rule in feature.rules {
        if !rule.scenarios.is_empty() {
            tags.extend(rule.tags);
        }
        for scenario in rule.scenarios {
            tags.extend(scenario.tags);
        }
    }
    Ok(tags)
}
