// SPDX-License-Identifier: AGPL-3.0-only
//! Portable two-period statement source and its Markdown, HTML, and Marp views.

use std::fmt::Write;

use pulldown_cmark::{Event, Options, Parser, html};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::statement::{Statement, StatementRow, read_statement};
use crate::Error;

const FORMAT: &str = "edinet-statement/1";

#[derive(Deserialize, Serialize)]
struct Source {
    format: String,
    disclosure_sha256: String,
    taxonomy_sha256: String,
    statement: Statement,
}

pub struct MarkdownReport {
    pub source_markdown: String,
    pub facts_json: String,
    pub report_markdown: String,
    pub report_html: String,
    pub slides_markdown: String,
    pub chart_summary: String,
}

/// Extract statement facts and generate portable views without creating an Office document.
pub fn statement_markdown(
    disclosure: &[u8],
    taxonomy: &[u8],
    role: &str,
    chart_concept: &str,
) -> Result<MarkdownReport, Error> {
    let source = Source {
        format: FORMAT.into(),
        disclosure_sha256: format!("{:x}", Sha256::digest(disclosure)),
        taxonomy_sha256: format!("{:x}", Sha256::digest(taxonomy)),
        statement: read_statement(disclosure, taxonomy, role)?,
    };
    let selector =
        serde_json::to_string(chart_concept).map_err(|error| Error::new(error.to_string()))?;
    let facts_json = encode_facts(&source)?;
    let facts_sha256 = facts_digest(&facts_json);
    let markdown = format!(
        "---\nx-ibis-format: edinet-statement\nchart_concept: {selector}\nfacts_sha256: \"{facts_sha256}\"\n---\n\n# EDINET 財務レポート\n"
    );
    render(&source, &markdown, facts_json)
}

/// Rebuild all views from the authoring Markdown and its portable facts file.
pub fn render_statement_markdown(
    source_markdown: &str,
    facts_json: &[u8],
) -> Result<MarkdownReport, Error> {
    let source = read_facts(facts_json)?;
    let facts_json = encode_facts(&source)?;
    render(&source, source_markdown, facts_json)
}

// Hash the same normalized v1 representation that we write to facts.json,
// so reformatting or reordering JSON keys does not change the pairing.
fn encode_facts(source: &Source) -> Result<String, Error> {
    serde_json::to_string_pretty(source)
        .map(|text| text + "\n")
        .map_err(|error| Error::new(error.to_string()))
}

fn facts_digest(facts_json: &str) -> String {
    format!("{:x}", Sha256::digest(facts_json.as_bytes()))
}

fn read_facts(facts_json: &[u8]) -> Result<Source, Error> {
    let source: Source = serde_json::from_slice(facts_json)
        .map_err(|error| Error::new(format!("Invalid statement facts: {error}")))?;
    if source.format != FORMAT {
        return Err(Error::new("Unsupported statement facts format"));
    }
    Ok(source)
}

/// Detect explicit EDINET sources and, for the original output filename, legacy sources.
pub fn is_statement_markdown(markdown: &str, allow_legacy: bool) -> bool {
    crate::markdown::roundtrip::frontmatter(markdown).is_some_and(|(yaml, _)| {
        crate::markdown::roundtrip::metadata_value(yaml, "x-ibis-format") == Some("edinet-statement")
            || (allow_legacy && serde_saphyr::from_str::<Settings>(yaml).is_ok())
    })
}

/// List chartable concepts with their labels so an author can select them by name.
pub fn statement_chart_concepts(
    facts_json: &[u8],
    limit: usize,
) -> Result<Vec<(String, String)>, Error> {
    Ok(read_facts(facts_json)?
        .statement
        .rows
        .into_iter()
        .filter(|row| chart_values(row).is_some())
        .take(limit)
        .map(|row| (format!("{}#{}", row.namespace, row.concept), row.label))
        .collect())
}

fn chart_values(row: &StatementRow) -> Option<[f64; 2]> {
    let [current, prior] = row.values.each_ref().map(|value| {
        value
            .as_ref()
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite())
    });
    if row.unit.is_empty() {
        return None;
    }
    Some([current?, prior?])
}

#[derive(Deserialize)]
struct Settings {
    chart_concept: String,
    // Reports generated before pairing was introduced have no digest.
    facts_sha256: Option<String>,
}

fn render(
    source: &Source,
    source_markdown: &str,
    facts_json: String,
) -> Result<MarkdownReport, Error> {
    let (frontmatter, authored) = crate::markdown::roundtrip::frontmatter(source_markdown)
        .ok_or_else(|| Error::new("Expected YAML front matter in the EDINET Markdown source"))?;
    let settings: Settings = serde_saphyr::from_str(frontmatter)
        .map_err(|error| Error::new(format!("Invalid EDINET Markdown settings: {error}")))?;
    if settings
        .facts_sha256
        .is_some_and(|expected| expected != facts_digest(&facts_json))
    {
        return Err(Error::new(
            "EDINET facts.json does not match its Markdown source; restore the original pair",
        ));
    }
    let (heading, intro) = authored
        .trim()
        .split_once('\n')
        .unwrap_or((authored.trim(), ""));
    let title = heading
        .strip_prefix("# ")
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .ok_or_else(|| {
            Error::new("The EDINET Markdown source must start with a level-one heading")
        })?;
    let title = text(title);
    let intro = intro.trim();
    let selector = settings.chart_concept.as_str();
    let statement = &source.statement;
    let mut candidates = statement.rows.iter().filter(|row| {
        selector
            .rsplit_once('#')
            .map_or(row.concept == selector, |(namespace, tag)| {
                row.namespace == namespace && row.concept == tag
            })
    });
    let selected = candidates
        .next()
        .ok_or_else(|| Error::new("Chart concept was not found"))?;
    if candidates.next().is_some() {
        return Err(Error::new("Chart concept is ambiguous in this statement"));
    }
    if selected.unit.is_empty() {
        return Err(Error::new("Chart concept requires a unit"));
    }
    let [current, prior] = chart_values(selected).ok_or_else(|| {
        Error::new("Chart concept requires finite numeric values for both periods")
    })?;

    let [current_period, prior_period] = &statement.periods;
    let period = |start: &str, end: &str| format!("{} 〜 {}", text(start), text(end));
    let current_dates = period(&current_period.start, &current_period.end);
    let prior_dates = period(&prior_period.start, &prior_period.end);
    let label = text(&selected.label);
    let unit = text(&selected.unit);
    let selected_values = format!(
        "{label}のXBRL記録値は、当期 **{}**、前期 **{}** です。単位は {unit} です。",
        value(selected, 0),
        value(selected, 1),
    );
    let [current_value, prior_value] = selected
        .values
        .each_ref()
        .map(|value| value.as_deref().unwrap_or_default());
    let chart_summary = format!(
        "{}（{}）\n当期 {}\n前期 {}",
        selected.label, selected.unit, current_value, prior_value,
    );
    let mut provenance = String::new();
    writeln!(provenance, "- インスタンス · {}", text(&statement.instance)).unwrap();
    writeln!(
        provenance,
        "- 概念 · {}#{}",
        text(&selected.namespace),
        text(&selected.concept)
    )
    .unwrap();
    writeln!(
        provenance,
        "- コンテキスト · {} / {}",
        text(&current_period.context),
        text(&prior_period.context)
    )
    .unwrap();
    provenance.push_str("- [ファクトと入力の照合情報](facts.json)\n");

    let table_header = "| 科目 | 当期 | 前期 | 単位 |\n| --- | ---: | ---: | --- |\n";
    let selected_row = table_row(selected);
    let mut report_markdown = format!(
        "# {title}\n\n{intro}\n\n- 当期 · {current_dates}\n- 前期 · {prior_dates}\n\n{selected_values}\n\n## 財務諸表\n\n{table_header}"
    );
    for row in &statement.rows {
        report_markdown.push_str(&table_row(row));
    }
    write!(
        report_markdown,
        "\n## 出典\n\n{provenance}\n表示ロール · {}\n",
        text(&statement.role)
    )
    .unwrap();

    let mut report_html = format!(
        concat!(
            "<!doctype html>\n<html lang=\"ja\"><head><meta charset=\"utf-8\">",
            "<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">",
            "<meta http-equiv=\"Content-Security-Policy\" content=\"script-src 'none'; object-src 'none'; base-uri 'none'\">",
            "<title>{}</title>",
            "<style>body{{font:16px/1.65 system-ui,sans-serif;max-width:68rem;margin:2rem auto;padding:0 1rem}}",
            "table{{border-collapse:collapse;width:100%}}td,th{{border-bottom:1px solid #ddd;padding:.4rem}}",
            "thead{{background:#eef3f7}}</style></head><body><main>\n",
        ),
        title
    );
    html::push_html(
        &mut report_html,
        Parser::new_ext(&report_markdown, Options::ENABLE_TABLES).map(|event| match event {
            Event::Html(value) | Event::InlineHtml(value) => Event::Text(value),
            other => other,
        }),
    );
    report_html.push_str("</main></body></html>\n");

    // Every numeric view comes from the same selected row. The graph is a
    // floating-point projection. The table, narrative and JSON keep exact text.
    let slides_markdown = format!(
        "---\nmarp: true\nsize: 16:9\ntransition: fade 300ms\npaginate: true\n---\n\n\
         <!-- _backgroundColor: '#123248' -->\n<!-- _color: '#FFFFFF' -->\n\
         # {title}\n\n当期 {current_dates}\n\n前期 {prior_dates}\n\n---\n\n\
         # {label}\n\n{selected_values}\n\n{table_header}{selected_row}\n---\n\n\
         # 前期との比較\n\n{label}\n\n単位 · {unit}\n\n\
         ```chart\ntype: column\ntitle: 前期と当期のXBRL記録値\ncategories: [前期, 当期]\nseries:\n- 記録値: [{prior:.15e}, {current:.15e}]\n```\n\n---\n\n\
         # 出典\n\n{provenance}"
    );
    Ok(MarkdownReport {
        source_markdown: source_markdown.to_owned(),
        facts_json,
        report_markdown,
        report_html,
        slides_markdown,
        chart_summary,
    })
}

fn table_row(row: &StatementRow) -> String {
    format!(
        "| {} | {} | {} | {} |\n",
        text(&row.label),
        value(row, 0),
        value(row, 1),
        text(&row.unit)
    )
}

fn value(row: &StatementRow, period: usize) -> String {
    row.values[period]
        .as_deref()
        .map_or_else(|| "—".into(), text)
}

fn text(raw: &str) -> String {
    let mut escaped = String::new();
    for ch in raw.chars() {
        match ch {
            '\n' | '\r' | '\t' => escaped.push(' '),
            '&' | '<' | '>' | '|' | '#' | '`' | '*' | '_' | '[' | ']' | '\\' | '~' => {
                write!(escaped, "&#{};", u32::from(ch)).unwrap();
            }
            _ => escaped.push(ch),
        }
    }
    escaped
}
