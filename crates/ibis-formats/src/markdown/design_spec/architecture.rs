// SPDX-License-Identifier: AGPL-3.0-only

use std::{collections::HashMap, fmt::Write as _};

use serde_json::Value;
use wavedrom::wavejson::{SignalGroupItem, SignalItem, WaveJson};

use crate::mermaid::{MermaidOutput, render_mermaid};

const C4_VIEWS: &[&str] = &[
    "systemLandscapeViews",
    "systemContextViews",
    "containerViews",
    "componentViews",
];

pub(super) fn structurizr(source: &str, key: Option<&str>) -> Result<(String, u32, u32), String> {
    let workspace: Value = serde_json::from_str(source)
        .map_err(|err| format!("Expected a Structurizr workspace JSON export: {err}"))?;
    let views: Vec<_> = C4_VIEWS
        .iter()
        .flat_map(|kind| entries(&workspace["views"][*kind]))
        .collect();
    let view = match key {
        Some(key) => views
            .iter()
            .find(|view| view["key"].as_str() == Some(key))
            .copied()
            .ok_or_else(|| format!("C4 view not found: {key}"))?,
        None => match views.as_slice() {
            [view] => *view,
            [] => return Err("No supported C4 views found".into()),
            _ => return Err("Choose a C4 view with view=<key>".into()),
        },
    };
    let visible = entries(&view["elements"]);
    let links = entries(&view["relationships"]);
    if visible.is_empty() || visible.len() > 60 || links.len() > 150 {
        return Err("A C4 view must have 1–60 elements and at most 150 relationships".into());
    }

    let model = &workspace["model"];
    let mut elements = HashMap::new();
    for person in entries(&model["people"]) {
        insert_element(&mut elements, person, "Person", None)?;
    }
    for system in entries(&model["softwareSystems"]) {
        let system_id = insert_element(&mut elements, system, "Software system", None)?;
        for container in entries(&system["containers"]) {
            let container_id =
                insert_element(&mut elements, container, "Container", Some(system_id))?;
            for component in entries(&container["components"]) {
                insert_element(&mut elements, component, "Component", Some(container_id))?;
            }
        }
    }
    let relationships: HashMap<_, _> = elements
        .values()
        .flat_map(|(element, _, _)| entries(&element["relationships"]))
        .filter_map(|relationship| relationship["id"].as_str().map(|id| (id, relationship)))
        .collect();
    let scope = view["containerId"].as_str().or_else(|| {
        // A system context view contains the system itself. A container view contains its children.
        view["softwareSystemId"].as_str().filter(|scope| {
            !visible
                .iter()
                .any(|member| member["id"].as_str() == Some(scope))
        })
    });
    let mut graph = String::from("flowchart LR\n");
    let mut scoped_nodes = String::new();
    let mut ids = HashMap::new();
    for (index, member) in visible.iter().enumerate() {
        let id = member["id"].as_str().ok_or("Missing C4 view element ID")?;
        let (element, category, parent) = elements
            .get(id)
            .ok_or_else(|| format!("C4 view references unknown element: {id}"))?;
        if ids.insert(id, index).is_some() {
            return Err(format!("Duplicate C4 view element: {id}"));
        }
        let name = element["name"].as_str().ok_or("Missing C4 element name")?;
        let technology = element["technology"]
            .as_str()
            .filter(|text| !text.is_empty());
        let category = match technology {
            Some(technology) => format!("{category} · {}", label(technology)),
            None => (*category).into(),
        };
        let target = if scope.is_some() && scope == *parent {
            &mut scoped_nodes
        } else {
            &mut graph
        };
        let _ = writeln!(target, "n{index}[\"{}<br/>[{category}]\"]", label(name));
    }
    if !scoped_nodes.is_empty() {
        let name = scope
            .and_then(|id| elements.get(id))
            .and_then(|(element, _, _)| element["name"].as_str())
            .ok_or("Missing C4 view scope")?;
        let _ = writeln!(
            graph,
            "subgraph c4scope[\"{}\"]\n{scoped_nodes}end",
            label(name)
        );
    }
    for link in links {
        let id = link["id"].as_str().ok_or("Missing C4 relationship ID")?;
        let relationship = relationships
            .get(id)
            .ok_or_else(|| format!("Unknown C4 relationship: {id}"))?;
        let endpoint = |field: &str| {
            relationship[field]
                .as_str()
                .and_then(|id| ids.get(id))
                .ok_or_else(|| format!("Relationship {id} refers to an element outside the view"))
        };
        let (from, to) = (endpoint("sourceId")?, endpoint("destinationId")?);
        let description = relationship["description"].as_str().unwrap_or_default();
        let technology = relationship["technology"].as_str().unwrap_or_default();
        let text = [description, technology]
            .into_iter()
            .filter(|text| !text.is_empty())
            .map(label)
            .collect::<Vec<_>>()
            .join(" · ");
        if text.is_empty() {
            let _ = writeln!(graph, "n{from} --> n{to}");
        } else {
            let _ = writeln!(graph, "n{from} -->|\"{text}\"| n{to}");
        }
    }
    let Some(MermaidOutput::Svg {
        bytes,
        width_px,
        height_px,
    }) = render_mermaid(&graph)
    else {
        return Err("Could not lay out the C4 view".into());
    };
    let svg = String::from_utf8(bytes).map_err(|err| err.to_string())?;
    Ok((svg, width_px, height_px))
}

fn entries(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

type C4Element<'a> = (&'a Value, &'static str, Option<&'a str>);

fn insert_element<'a>(
    model: &mut HashMap<&'a str, C4Element<'a>>,
    element: &'a Value,
    category: &'static str,
    parent: Option<&'a str>,
) -> Result<&'a str, String> {
    let id = element["id"]
        .as_str()
        .ok_or("Missing C4 model element ID")?;
    if model.insert(id, (element, category, parent)).is_some() {
        return Err(format!("Duplicate C4 element ID: {id}"));
    }
    Ok(id)
}

fn label(raw: &str) -> String {
    let mut label = String::new();
    let mut chars = raw
        .chars()
        .filter(|ch| !ch.is_control() || ch.is_whitespace());
    for ch in chars.by_ref().take(140) {
        if ch.is_whitespace() {
            label.push(' ');
        } else if ch.is_ascii_punctuation() {
            let _ = write!(label, "#{};", u32::from(ch));
        } else {
            label.push(ch);
        }
    }
    if chars.next().is_some() {
        label.push('…');
    }
    label
}

pub(super) fn waveform(source: &str) -> Result<(String, u32, u32), String> {
    if !check_json5_size(source) {
        return Err("WaveJSON is limited to 64 KiB and 16 nested objects or arrays".into());
    }
    let input: WaveJson =
        json5::from_str(source).map_err(|err| format!("Invalid WaveJSON: {err}"))?;
    let mut signal_count = 0;
    let mut pending = input.signal.iter().collect::<Vec<_>>();
    while let Some(item) = pending.pop() {
        match item {
            SignalItem::Group(items) => {
                pending.extend(items.iter().filter_map(|item| match item {
                    SignalGroupItem::Item(item) => Some(item),
                    SignalGroupItem::String(_) => None,
                }))
            }
            SignalItem::Item(signal) => {
                signal_count += 1;
                let period = signal.period.unwrap_or(1.0);
                let phase = signal.phase.unwrap_or(0.0);
                let cycles = signal.wave.as_ref().map_or(0, |wave| wave.chars().count());
                if !(0.0..=16.0).contains(&period)
                    || !(0.0..=128.0).contains(&phase)
                    || cycles as f32 * period.ceil().max(1.0) + phase > 256.0
                {
                    return Err(
                        "WaveJSON signal exceeds the supported period, phase or 256-cycle limit"
                            .into(),
                    );
                }
            }
        }
    }
    let head = input.head.as_ref();
    let foot = input.foot.as_ref();
    if !(1..=64).contains(&signal_count)
        || input.edge.as_ref().is_some_and(|edges| edges.len() > 128)
        || input
            .config
            .as_ref()
            .and_then(|config| config.hscale)
            .is_some_and(|scale| !(1..=8).contains(&scale))
        || head.and_then(|head| head.every) == Some(0)
        || foot.and_then(|foot| foot.every) == Some(0)
        || head
            .and_then(|head| head.tick)
            .is_some_and(|tick| tick > u32::MAX - 512)
        || foot
            .and_then(|foot| foot.tock)
            .is_some_and(|tick| tick > u32::MAX - 512)
    {
        return Err(
            "WaveJSON exceeds the preview limits for signals, edges, scaling or tick markers"
                .into(),
        );
    }
    let mut svg = Vec::new();
    wavedrom::Figure::from(input)
        .assemble()
        .write_svg(&mut svg)
        .map_err(|err| format!("Could not draw WaveJSON: {err}"))?;
    let svg = String::from_utf8(svg).map_err(|err| err.to_string())?;
    let document = roxmltree::Document::parse(&svg)
        .map_err(|err| format!("Invalid waveform graphic: {err}"))?;
    let image = document.root_element();
    let dimension = |name| {
        image
            .attribute(name)
            .and_then(|value| value.parse::<u32>().ok())
            .filter(|&value| value > 0)
            .ok_or("Missing waveform dimensions")
    };
    let (width, height) = (dimension("width")?, dimension("height")?);
    Ok((svg, width, height))
}

// Bound parser recursion before handing the text to the JSON5 parser. Quoted strings and
// comments may contain brackets, so they are skipped here. Syntax checking is left to JSON5.
fn check_json5_size(source: &str) -> bool {
    if source.len() > 64 * 1024 {
        return false;
    }
    let mut chars = source.chars().peekable();
    let mut depth = 0_u8;
    while let Some(character) = chars.next() {
        match character {
            '\'' | '"' => {
                while let Some(ch) = chars.next() {
                    if ch == character {
                        break;
                    }
                    if ch == '\\' {
                        chars.next();
                    }
                }
            }
            '/' if chars.next_if_eq(&'/').is_some() => {
                for ch in chars.by_ref() {
                    if matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
                        break;
                    }
                }
            }
            '/' if chars.next_if_eq(&'*').is_some() => {
                while let Some(ch) = chars.next() {
                    if ch == '*' && chars.next_if_eq(&'/').is_some() {
                        break;
                    }
                }
            }
            '[' | '{' => {
                depth += 1;
                if depth > 16 {
                    return false;
                }
            }
            ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    true
}
