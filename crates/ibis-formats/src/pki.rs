// SPDX-License-Identifier: AGPL-3.0-only
//! Structured-preview adapter and re-exports for [`sorane_pki`].

pub use sorane_pki::*;

use crate::structured_preview::{
    CalloutTone, Preview, PreviewBlock, PreviewSummary, TableCellValue, ValueKind,
};

pub fn preview(inspection: &Inspection, notice: String, tree_heading: String) -> Preview {
    let format = inspection
        .objects
        .first()
        .map_or(Kind::Asn1, |o| o.kind)
        .label();
    let mut blocks = vec![PreviewBlock::Callout {
        tone: CalloutTone::Info,
        title: format.into(),
        body: notice,
    }];
    for warning in &inspection.warnings {
        blocks.push(PreviewBlock::Callout {
            tone: CalloutTone::Warning,
            title: format.into(),
            body: warning.clone(),
        });
    }
    for object in &inspection.objects {
        append_preview(object, 0, &tree_heading, &mut blocks);
    }
    let field_count = blocks
        .iter()
        .filter(|b| matches!(b, PreviewBlock::KeyValue { .. }))
        .count();
    let table_count = blocks
        .iter()
        .filter(|b| matches!(b, PreviewBlock::Table { .. }))
        .count();
    Preview {
        format,
        fields: Vec::new(),
        credential: None,
        summary: PreviewSummary {
            byte_size: inspection.byte_size,
            field_count,
            table_count,
            ..PreviewSummary::default()
        },
        blocks,
    }
}

fn append_preview(
    object: &Object,
    depth: usize,
    tree_heading: &str,
    blocks: &mut Vec<PreviewBlock>,
) {
    blocks.push(PreviewBlock::Section {
        title: object.kind.label().into(),
        badge: Some(object.source.clone()),
        depth,
    });
    if !object.trust_paths.is_empty() {
        blocks.push(PreviewBlock::Section {
            title: "Declared relationships".into(),
            badge: Some(format!(
                "{} / {} paths",
                object.trust_paths.len().min(12),
                object.trust_paths.len()
            )),
            depth: depth + 1,
        });
        let mut previous: &[String] = &[];
        for path in object.trust_paths.iter().take(12) {
            let shared = previous
                .iter()
                .zip(&path.steps)
                .take_while(|(old, new)| old == new)
                .count();
            for (index, title) in path.steps.iter().enumerate().skip(shared) {
                blocks.push(PreviewBlock::Section {
                    title: title.clone(),
                    badge: None,
                    depth: depth + index + 2,
                });
            }
            for cert in &path.certificates {
                blocks.push(PreviewBlock::KeyValue {
                    depth: depth + path.steps.len() + 2,
                    key: cert.subject.clone(),
                    path: "SHA-256".into(),
                    value: cert.sha256.clone(),
                    kind: ValueKind::String,
                });
            }
            previous = &path.steps;
        }
    }
    for (key, value) in &object.fields {
        blocks.push(PreviewBlock::KeyValue {
            depth: depth + 1,
            key: key.clone(),
            path: String::new(),
            value: value.clone(),
            kind: ValueKind::String,
        });
    }
    for table in &object.tables {
        blocks.push(PreviewBlock::Table {
            title: Some(format!(
                "{} ({}/{})",
                table.title,
                table.rows.len(),
                table.total
            )),
            depth: depth + 1,
            headers: table.headers.iter().map(|s| (*s).to_string()).collect(),
            rows: table
                .rows
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|value| TableCellValue {
                            text: sorane_pki::short(value),
                            kind: ValueKind::String,
                        })
                        .collect()
                })
                .collect(),
        });
    }
    for warning in &object.warnings {
        blocks.push(PreviewBlock::Callout {
            tone: CalloutTone::Warning,
            title: object.kind.label().into(),
            body: warning.clone(),
        });
    }
    if let Some(tree) = &object.asn1 {
        if let Some(issue) = &tree.issue {
            blocks.push(PreviewBlock::Callout {
                tone: CalloutTone::Warning,
                title: format!("ASN.1 @ 0x{:X}", issue.offset),
                body: issue.message.into(),
            });
        }
        blocks.push(PreviewBlock::Table {
            title: Some(format!(
                "{tree_heading} ({}/{})",
                tree.nodes.len(),
                tree.node_count
            )),
            depth: depth + 1,
            headers: ["Offset", "ASN.1 tag", "Length", "Value"]
                .map(str::to_string)
                .to_vec(),
            rows: tree
                .nodes
                .iter()
                .map(|node| {
                    [
                        format!("0x{:X}", node.offset),
                        format!(
                            "{}{} [{} {}]",
                            "· ".repeat(node.depth),
                            node.name,
                            node.class,
                            node.tag
                        ),
                        if node.indefinite_length {
                            format!("{} (BER)", node.value_length)
                        } else {
                            node.value_length.to_string()
                        },
                        node.value.clone().unwrap_or_default(),
                    ]
                    .into_iter()
                    .map(|text| TableCellValue {
                        text,
                        kind: ValueKind::String,
                    })
                    .collect()
                })
                .collect(),
        });
    }
    if object.trust_paths.is_empty() {
        for child in &object.embedded {
            append_preview(child, depth + 1, tree_heading, blocks);
        }
    }
}
