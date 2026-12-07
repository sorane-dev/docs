// SPDX-License-Identifier: AGPL-3.0-only

use gherkin::{Feature, GherkinEnv, Scenario, Step};
use serde::Deserialize;

use super::{PreviewBlock, parse, table};

pub(super) fn view(
    kind: &str,
    source: &str,
    selection: Option<&str>,
) -> Result<(String, Vec<PreviewBlock>), String> {
    match kind {
        "gherkin" => gherkin_view(source, selection),
        "dmn" => dmn_view(source, selection),
        "decision-table" => decision_view(source),
        _ => Err("Unknown rule format".into()),
    }
}

fn tags(tags: &[String]) -> String {
    tags.iter()
        .map(|tag| format!("@{tag}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn steps(title: String, steps: &[Step]) -> Vec<PreviewBlock> {
    let mut result = vec![table(
        title,
        &["Step", "Description"],
        steps
            .iter()
            .map(|step| {
                let text = match &step.docstring {
                    Some(body) => format!("{}\n{body}", step.value),
                    None => step.value.clone(),
                };
                vec![step.keyword.trim().into(), text]
            })
            .collect(),
    )];
    for step in steps {
        if let Some(data) = &step.table {
            result.push(gherkin_table(step.value.clone(), data));
        }
    }
    result
}

fn gherkin_table(title: String, data: &gherkin::Table) -> PreviewBlock {
    let (headers, rows) = data
        .rows
        .split_first()
        .map_or((&[][..], &[][..]), |(head, rows)| (head.as_slice(), rows));
    table(
        title,
        &headers.iter().map(String::as_str).collect::<Vec<_>>(),
        rows.to_vec(),
    )
}

fn scenarios(
    output: &mut Vec<PreviewBlock>,
    items: &[Scenario],
    inherited_tags: &[String],
    selection: Option<&str>,
) -> bool {
    let mut matched = false;
    for scenario in items {
        if selection.is_some_and(|tag| {
            !scenario
                .tags
                .iter()
                .chain(inherited_tags)
                .any(|value| value == tag)
        }) {
            continue;
        }
        matched = true;
        let title = format!(
            "{}  {}  {}",
            scenario.keyword,
            scenario.name,
            tags(&scenario.tags)
        );
        output.extend(steps(title, &scenario.steps));
        for examples in &scenario.examples {
            if let Some(data) = &examples.table {
                let name = examples.name.as_deref().unwrap_or_default();
                output.push(gherkin_table(format!("{}  {name}", examples.keyword), data));
            }
        }
    }
    matched
}

fn gherkin_view(
    source: &str,
    selection: Option<&str>,
) -> Result<(String, Vec<PreviewBlock>), String> {
    let feature = Feature::parse(source, GherkinEnv::default()).map_err(|err| err.to_string())?;
    let selection = selection.map(|tag| tag.trim_start_matches('@'));
    let mut result = feature
        .background
        .as_ref()
        .map(|bg| steps(format!("{}  {}", bg.keyword, bg.name), &bg.steps))
        .unwrap_or_default();
    let mut matched = scenarios(&mut result, &feature.scenarios, &feature.tags, selection);
    for rule in &feature.rules {
        let inherited = [feature.tags.as_slice(), rule.tags.as_slice()].concat();
        let mut blocks = Vec::new();
        if !scenarios(&mut blocks, &rule.scenarios, &inherited, selection) {
            continue;
        }
        matched = true;
        result.push(table(
            format!("{}  {}  {}", rule.keyword, rule.name, tags(&rule.tags)),
            &[],
            Vec::new(),
        ));
        if let Some(bg) = &rule.background {
            result.extend(steps(format!("{}  {}", bg.keyword, bg.name), &bg.steps));
        }
        result.extend(blocks);
    }
    if !matched && let Some(tag) = selection {
        return Err(format!("No scenario is tagged @{tag}"));
    }
    Ok((
        format!(
            "{}  {}  {}",
            feature.keyword,
            feature.name,
            tags(&feature.tags)
        ),
        result,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionTable {
    title: String,
    hit_policy: String,
    inputs: Vec<String>,
    outputs: Vec<String>,
    rules: Vec<Rule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    when: Vec<String>,
    then: Vec<String>,
}

fn decision_view(source: &str) -> Result<(String, Vec<PreviewBlock>), String> {
    let decision: DecisionTable = serde_json::from_value(parse(source)?)
        .map_err(|err| format!("Invalid decision table: {err}"))?;
    if decision.inputs.is_empty() || decision.outputs.is_empty() {
        return Err("A decision table requires at least one input and output".into());
    }
    if !matches!(
        decision.hit_policy.as_str(),
        "UNIQUE" | "FIRST" | "ANY" | "PRIORITY" | "COLLECT" | "RULE ORDER" | "OUTPUT ORDER"
    ) {
        return Err(format!("Unknown hit policy: {}", decision.hit_policy));
    }
    let rows = decision
        .rules
        .into_iter()
        .enumerate()
        .map(|(index, rule)| {
            if rule.when.len() != decision.inputs.len() || rule.then.len() != decision.outputs.len()
            {
                return Err(format!(
                    "Rule {} must contain one value for every input and output",
                    index + 1
                ));
            }
            Ok(rule.when.into_iter().chain(rule.then).collect())
        })
        .collect::<Result<Vec<_>, String>>()?;
    let columns = decision
        .inputs
        .iter()
        .chain(&decision.outputs)
        .map(String::as_str)
        .collect::<Vec<_>>();
    Ok((
        decision.title,
        vec![table(
            format!("Hit policy  {}", decision.hit_policy),
            &columns,
            rows,
        )],
    ))
}

fn dmn_view(source: &str, selection: Option<&str>) -> Result<(String, Vec<PreviewBlock>), String> {
    let definitions =
        bpmnkit_dmn::parse_dmn(source).map_err(|err| format!("Invalid DMN: {err}"))?;
    let tables = definitions
        .decisions
        .into_iter()
        .filter_map(|decision| {
            let id = decision.id;
            if selection.is_some_and(|selected| selected != id) {
                return None;
            }
            let grid = decision.decision_table?;
            let name = decision.name.as_deref().unwrap_or(&id);
            let mut policy = grid.hit_policy.unwrap_or_else(|| "UNIQUE".into());
            if let Some(aggregation) = grid.aggregation {
                policy.push_str(&format!(" · {aggregation}"));
            }
            let columns = grid
                .inputs
                .iter()
                .map(|input| {
                    input
                        .label
                        .as_deref()
                        .or(input.input_expression.text.as_deref())
                        .unwrap_or(&input.id)
                })
                .chain(grid.outputs.iter().map(|output| {
                    output
                        .label
                        .as_deref()
                        .or(output.name.as_deref())
                        .unwrap_or(&output.id)
                }))
                .collect::<Vec<_>>();
            let rows = grid
                .rules
                .into_iter()
                .map(|rule| {
                    rule.input_entries
                        .into_iter()
                        .chain(rule.output_entries)
                        .map(|entry| entry.text)
                        .collect()
                })
                .collect();
            Some(table(
                format!("{name}  ·  Hit policy {policy}"),
                &columns,
                rows,
            ))
        })
        .collect::<Vec<_>>();
    if tables.is_empty() {
        return Err(
            selection.map_or("No decision tables in the DMN model".into(), |id| {
                format!("No decision table for {id}")
            }),
        );
    }
    Ok((format!("DMN  {}", definitions.name), tables))
}
