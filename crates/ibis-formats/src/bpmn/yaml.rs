// SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{HashMap, HashSet};

use bpmnkit_bpmn::{
    BpmnActivity, BpmnConditionExpression, BpmnDefinitions, BpmnEvent, BpmnFlowElement,
    BpmnFlowNodeBase, BpmnGateway, BpmnLane, BpmnLaneSet, BpmnProcess, BpmnProcessContents,
    BpmnSequenceFlow, BpmnStartEvent, serialize_bpmn,
};
use bpmnkit_layout::{LayoutEngine, apply_auto_layout_owned};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use serde::Deserialize;
use serde_saphyr::options::{DuplicateKeyPolicy, MergeKeyPolicy};

use super::{BPMN_DI, DC, DI, MODEL};
use crate::Error;

const MAX_SOURCE_BYTES: usize = 64 * 1024;
const MAX_NODES: usize = 128;
const MAX_FLOWS: usize = 256;
const MAX_LANES: usize = 24;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Diagram {
    process: NamedElement,
    #[serde(default)]
    lanes: Vec<NamedElement>,
    nodes: Vec<Node>,
    #[serde(default)]
    flows: Vec<Flow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NamedElement {
    id: String,
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Node {
    id: String,
    #[serde(rename = "type")]
    kind: NodeType,
    name: Option<String>,
    lane: Option<String>,
    default: Option<String>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum NodeType {
    StartEvent,
    EndEvent,
    Task,
    UserTask,
    ManualTask,
    ServiceTask,
    ExclusiveGateway,
    ParallelGateway,
}

impl NodeType {
    fn build(self, base: BpmnFlowNodeBase, default: Option<String>) -> BpmnFlowElement {
        use BpmnFlowElement as Bpmn;
        let task = |base| BpmnActivity {
            base,
            ..Default::default()
        };
        match self {
            Self::StartEvent => Bpmn::StartEvent(BpmnStartEvent {
                base,
                ..Default::default()
            }),
            Self::EndEvent => Bpmn::EndEvent(BpmnEvent {
                base,
                ..Default::default()
            }),
            Self::Task => Bpmn::Task(task(base)),
            Self::UserTask => Bpmn::UserTask(task(base)),
            Self::ManualTask => Bpmn::ManualTask(task(base)),
            Self::ServiceTask => Bpmn::ServiceTask(task(base)),
            Self::ExclusiveGateway => Bpmn::ExclusiveGateway(BpmnGateway { base, default }),
            Self::ParallelGateway => Bpmn::ParallelGateway(base),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Flow {
    id: Option<String>,
    from: String,
    to: String,
    name: Option<String>,
    condition: Option<String>,
}

fn register_id(ids: &mut HashSet<String>, id: &str) -> Result<(), Error> {
    let valid = id.len() <= 128
        && id
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
    if !valid {
        return Err(Error::new(format!("Invalid BPMN identifier: {id:?}")));
    }
    if !ids.insert(id.to_owned()) {
        return Err(Error::new(format!("Duplicate BPMN identifier: {id}")));
    }
    Ok(())
}

fn generated_id(ids: &mut HashSet<String>, stem: &str) -> String {
    let mut id = stem.to_owned();
    let mut suffix = 2;
    while !ids.insert(id.clone()) {
        id = format!("{stem}_{suffix}");
        suffix += 1;
    }
    id
}

fn validate_text(value: Option<&str>) -> Result<(), Error> {
    if value.is_some_and(|text| {
        text.chars().any(|ch| matches!(ch, '\0'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}'))
    }) {
        return Err(Error::new("BPMN labels and conditions must contain valid XML characters"));
    }
    Ok(())
}

impl Diagram {
    fn to_xml(self) -> Result<String, Error> {
        if self.nodes.is_empty()
            || self.nodes.len() > MAX_NODES
            || self.flows.len() > MAX_FLOWS
            || self.lanes.len() > MAX_LANES
        {
            return Err(Error::new(format!(
                "BPMN YAML requires 1–{MAX_NODES} nodes and allows at most {MAX_FLOWS} flows and {MAX_LANES} lanes"
            )));
        }

        let mut ids = HashSet::new();
        register_id(&mut ids, &self.process.id)?;
        validate_text(self.process.name.as_deref())?;
        let mut lanes = Vec::new();
        let mut lane_indices = HashMap::new();
        for lane in &self.lanes {
            register_id(&mut ids, &lane.id)?;
            validate_text(lane.name.as_deref())?;
            lane_indices.insert(lane.id.as_str(), lanes.len());
            lanes.push(BpmnLane {
                id: lane.id.clone(),
                name: lane.name.clone(),
                ..Default::default()
            });
        }

        let mut nodes = Vec::new();
        let mut node_indices = HashMap::new();
        for node in &self.nodes {
            register_id(&mut ids, &node.id)?;
            validate_text(node.name.as_deref())?;
            if let Some(lane) = node.lane.as_deref() {
                let index = lane_indices.get(lane).ok_or_else(|| {
                    Error::new(format!("Unknown BPMN lane {lane:?} for node {}", node.id))
                })?;
                lanes[*index].flow_node_refs.push(node.id.clone());
            }
            if node.default.is_some() && node.kind != NodeType::ExclusiveGateway {
                return Err(Error::new(format!(
                    "Only an exclusive gateway may have a default flow: {}",
                    node.id
                )));
            }
            node_indices.insert(node.id.as_str(), nodes.len());
            nodes.push(BpmnFlowNodeBase {
                id: node.id.clone(),
                name: node.name.clone(),
                ..Default::default()
            });
        }

        let mut named_flows = HashMap::new();
        for flow in &self.flows {
            if let Some(id) = &flow.id {
                register_id(&mut ids, id)?;
                named_flows.insert(id.as_str(), flow);
            }
        }
        for node in &self.nodes {
            if let Some(id) = node.default.as_deref()
                && !named_flows
                    .get(id)
                    .is_some_and(|flow| flow.from == node.id && flow.condition.is_none())
            {
                return Err(Error::new(format!(
                    "Default flow {id:?} must be a named, unconditional outgoing flow of {}",
                    node.id
                )));
            }
        }

        let mut flows = Vec::new();
        for (index, flow) in self.flows.iter().enumerate() {
            let (Some(&from), Some(&to)) = (
                node_indices.get(flow.from.as_str()),
                node_indices.get(flow.to.as_str()),
            ) else {
                return Err(Error::new(format!(
                    "Unknown BPMN flow endpoint: {} → {}",
                    flow.from, flow.to
                )));
            };
            let source_kind = self.nodes[from].kind;
            if source_kind == NodeType::EndEvent || self.nodes[to].kind == NodeType::StartEvent {
                return Err(Error::new(format!(
                    "BPMN flow cannot leave an end event or enter a start event: {} → {}",
                    flow.from, flow.to
                )));
            }
            if flow.condition.as_ref().is_some_and(|text| {
                source_kind != NodeType::ExclusiveGateway || text.trim().is_empty()
            }) {
                return Err(Error::new(format!(
                    "A BPMN condition must be nonempty and leave an exclusive gateway: {} → {}",
                    flow.from, flow.to
                )));
            }
            validate_text(flow.name.as_deref())?;
            validate_text(flow.condition.as_deref())?;
            let id = flow
                .id
                .clone()
                .unwrap_or_else(|| generated_id(&mut ids, &format!("Flow_{}", index + 1)));
            nodes[from].outgoing.push(id.clone());
            nodes[to].incoming.push(id.clone());
            flows.push(BpmnSequenceFlow {
                id,
                source_ref: flow.from.clone(),
                target_ref: flow.to.clone(),
                name: flow.name.clone(),
                condition_expression: flow.condition.as_ref().map(|text| BpmnConditionExpression {
                    text: text.clone(),
                    attributes: [("xsi:type".into(), "bpmn:tFormalExpression".into())].into(),
                }),
                ..Default::default()
            });
        }

        let process = BpmnProcess {
            id: self.process.id,
            name: self.process.name.clone(),
            is_executable: Some(false),
            contents: BpmnProcessContents {
                flow_elements: nodes
                    .into_iter()
                    .zip(self.nodes)
                    .map(|(base, node)| node.kind.build(base, node.default))
                    .collect(),
                sequence_flows: flows,
                ..Default::default()
            },
            lane_set: (!lanes.is_empty()).then_some(BpmnLaneSet {
                lanes,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut model = apply_auto_layout_owned(
            BpmnDefinitions {
                target_namespace: "urn:sorane:docs:bpmn".to_owned(),
                namespaces: [
                    ("bpmn", MODEL),
                    ("bpmndi", BPMN_DI),
                    ("di", DI),
                    ("dc", DC),
                    ("xsi", "http://www.w3.org/2001/XMLSchema-instance"),
                ]
                .into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
                processes: vec![process],
                ..Default::default()
            },
            LayoutEngine::Semantic,
            None,
        );

        let [diagram] = model.diagrams.as_mut_slice() else {
            return Err(Error::new("Could not lay out BPMN YAML"));
        };
        if diagram.plane.shapes.len()
            != model.processes[0].contents.flow_elements.len() + self.lanes.len()
            || diagram.plane.edges.len() != self.flows.len()
        {
            return Err(Error::new("BPMN layout omitted a node, lane or flow"));
        }
        if let Some(name) = self.process.name {
            diagram
                .unknown_attributes
                .get_or_insert_default()
                .insert("name".into(), name);
        }
        super::layout::refine(&mut diagram.plane, &model.processes[0].contents, |id| {
            lane_indices.contains_key(id)
        });
        // The layout library's generated DI IDs can collide with authored IDs.
        diagram.id = generated_id(&mut ids, &diagram.id);
        diagram.plane.id = generated_id(&mut ids, &diagram.plane.id);
        for shape in &mut diagram.plane.shapes {
            shape.id = generated_id(&mut ids, &shape.id);
        }
        for edge in &mut diagram.plane.edges {
            edge.id = generated_id(&mut ids, &edge.id);
        }
        Ok(serialize_bpmn(&model))
    }
}

/// Compile the contents of a `bpmn-yaml` fence to BPMN 2.0 XML with diagram interchange.
pub fn yaml_to_xml(source: &str) -> Result<String, Error> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(Error::new("BPMN YAML exceeds 64 KiB"));
    }
    let options = serde_saphyr::options! {
        duplicate_keys: DuplicateKeyPolicy::Error,
        merge_keys: MergeKeyPolicy::Error,
        reject_unsupported_tags: true,
        budget: serde_saphyr::budget! { max_documents: 1, max_depth: 8, max_aliases: 0 },
    };
    let diagram: Diagram = serde_saphyr::from_str_with_options(source, options)
        .map_err(|error| Error::new(format!("Invalid BPMN YAML: {error}")))?;
    diagram.to_xml()
}

/// Export the single `bpmn-yaml` fence in a Markdown document as a `.bpmn` file.
pub fn yaml_markdown_to_xml(markdown: &str) -> Result<String, Error> {
    let mut found = None;
    let mut in_fence = false;
    let markdown = markdown.trim_start_matches('\u{feff}');
    for event in Parser::new_ext(markdown, Options::ENABLE_YAML_STYLE_METADATA_BLOCKS) {
        match event {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info)))
                if info
                    .split_whitespace()
                    .next()
                    .is_some_and(|language| language.eq_ignore_ascii_case("bpmn-yaml")) =>
            {
                if found.is_some() {
                    return Err(Error::new(
                        "BPMN export requires exactly one bpmn-yaml fence",
                    ));
                }
                found = Some(String::new());
                in_fence = true;
            }
            Event::Text(text) if in_fence => {
                if let Some(source) = found.as_mut() {
                    if source.len() + text.len() > MAX_SOURCE_BYTES {
                        return Err(Error::new("BPMN YAML exceeds 64 KiB"));
                    }
                    source.push_str(&text);
                }
            }
            Event::End(TagEnd::CodeBlock) => in_fence = false,
            _ => {}
        }
    }
    let source =
        found.ok_or_else(|| Error::new("BPMN export requires exactly one bpmn-yaml fence"))?;
    yaml_to_xml(&source)
}
