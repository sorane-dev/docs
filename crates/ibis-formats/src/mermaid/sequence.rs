// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! `sequenceDiagram`.

use super::*;

#[derive(Debug, Clone)]
pub(super) struct SeqParticipant {
    pub(super) _id: String,
    pub(super) label: String,
    pub(super) is_actor: bool,
    /// `participant A@{ "type": "database" }`.
    pub(super) kind: Option<SeqKind>,
    /// Titles from `link` / `links` (URLs are not followed).
    pub(super) links: Vec<String>,
}

/// mermaid's participant types (`@{ "type": … }`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SeqKind {
    Boundary,
    Control,
    Entity,
    Database,
    Collections,
    Queue,
}

impl SeqKind {
    pub(super) fn from_name(name: &str) -> Option<SeqKind> {
        match name.trim().to_ascii_lowercase().as_str() {
            "boundary" => Some(SeqKind::Boundary),
            "control" => Some(SeqKind::Control),
            "entity" => Some(SeqKind::Entity),
            "database" => Some(SeqKind::Database),
            "collections" => Some(SeqKind::Collections),
            "queue" => Some(SeqKind::Queue),
            _ => None,
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            SeqKind::Boundary => "boundary",
            SeqKind::Control => "control",
            SeqKind::Entity => "entity",
            SeqKind::Database => "database",
            SeqKind::Collections => "collections",
            SeqKind::Queue => "queue",
        }
    }
}

/// `Id`, `Id as Label`, `Id@{ "type": "database", "alias": "Label" } [as Label]` → (id, label, type).
/// `as` wins over `alias`; `actor`/`participant` keywords are already stripped.
pub(super) fn seq_declaration(rest: &str) -> (&str, Option<String>, Option<SeqKind>) {
    if let Some(at) = rest.find("@{")
        && let Some(close) = find_unquoted(&rest[at..], '}')
    {
        let id = rest[..at].trim();
        let attrs = parse_brace_attrs(&rest[at + 2..at + close]);
        let after = rest[at + close + 1..].trim();
        let get = |key: &str| attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
        let kind = get("type").and_then(|t| SeqKind::from_name(&t));
        let label = after
            .strip_prefix("as ")
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .or_else(|| get("alias").filter(|a| !a.is_empty()));
        return (id, label, kind);
    }
    let (id, label) = split_alias(rest);
    (id, label.map(str::to_string), None)
}

pub(super) struct SeqBox {
    pub(super) title: String,
    pub(super) members: Vec<usize>,
}

pub(super) enum SeqOpen {
    Fragment,
    Box,
    /// `rect rgb(...)` background highlight.
    Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum SeqNoteShape {
    #[default]
    Rect,
    Hexagon,
    Box,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SeqAutonumberOp {
    Start { start: usize, step: usize },
    Stop,
    Resume,
}

#[derive(Debug, Clone)]
pub(super) enum SeqItem {
    Message {
        from: usize,
        to: usize,
        label: String,
        dashed: bool,
        open_arrow: bool,
        cross_end: bool,
        bidirectional: bool,
        circle_from: bool,
        circle_to: bool,
        activate_from: bool,
        deactivate_from: bool,
        activate_to: bool,
        deactivate_to: bool,
    },
    Note {
        from: usize,
        to: usize,
        pos: SeqNotePos,
        text: String,
        shape: SeqNoteShape,
        color: Option<String>,
    },
    BlockStart {
        kind: String,
        label: String,
        color: Option<String>,
    },
    BlockElse {
        label: String,
    },
    BlockEnd,
    Activate(usize),
    Deactivate(usize),
    /// `rect <color>` opens a highlighted background band.
    RectStart {
        color: String,
    },
    RectEnd,
    /// PlantUML `== label ==` section divider.
    Divider {
        label: String,
    },
    /// PlantUML `... [label] ...` delay break.
    Delay {
        label: String,
    },
    /// PlantUML `ref over A, B : label` interaction-use frame.
    Ref {
        from: usize,
        to: usize,
        label: String,
    },
    /// PlantUML incoming/outgoing boundary gate arrow (`[-> A`, `A ->]`).
    Gate {
        target: usize,
        incoming: bool,
        from_left: bool,
        label: String,
        dashed: bool,
        open_arrow: bool,
        cross_end: bool,
    },
    /// PlantUML `autonumber [start] [step]` / `stop` / `resume`.
    Autonumber(SeqAutonumberOp),
}

pub(super) struct SeqDiagram {
    pub(super) participants: Vec<SeqParticipant>,
    pub(super) items: Vec<SeqItem>,
    pub(super) autonumber: bool,
    pub(super) mirror_actors: bool,
    pub(super) max_message_width: Option<f32>,
    pub(super) boxes: Vec<SeqBox>,
    pub(super) title: Option<String>,
    pub(super) created_at: HashMap<usize, usize>,
    pub(super) destroyed_at: HashMap<usize, usize>,
}

impl SeqDiagram {
    pub(super) fn smallest_font_px(&self) -> f32 {
        let mut size = if self.autonumber { 10.0f32 } else { PARTICIPANT_FONT };
        if self.boxes.iter().any(|b| !b.title.is_empty()) || self.participants.iter().any(|p| !p.links.is_empty()) {
            size = size.min(11.0);
        }
        for item in &self.items {
            let font = match item {
                SeqItem::Autonumber(SeqAutonumberOp::Start { .. } | SeqAutonumberOp::Resume) => 10.0,
                SeqItem::Ref { .. } => 10.5,
                SeqItem::BlockStart { .. } | SeqItem::BlockElse { .. } => 11.0,
                SeqItem::Note { .. } | SeqItem::Divider { .. } | SeqItem::Delay { .. } => NOTE_FONT,
                SeqItem::Message { .. } | SeqItem::Gate { .. } => MESSAGE_FONT,
                _ => continue,
            };
            size = size.min(font);
        }
        size
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SeqNotePos {
    Left,
    Right,
    Over,
}


fn push_seq_autonumber(svg: &mut String, x: f32, y: f32, num: usize) {
    svg.push_str(&format!(
        r##"<circle cx="{x:.1}" cy="{y:.1}" r="8" fill="#ffffff" stroke="#334155" stroke-width="1" data-role="seq-autonumber"/><text x="{x:.1}" y="{:.1}" text-anchor="middle" font-size="10" fill="#334155" data-role="seq-autonumber">{num}</text>"##,
        y + 3.5
    ));
}

pub(super) fn render_sequence_svg(source: &str) -> Option<(Vec<u8>, u32, u32)> {
    let diagram = parse_mermaid_sequence(source)?;
    render_seq_diagram_svg(&diagram, None)
}

fn parse_mermaid_sequence(source: &str) -> Option<SeqDiagram> {
    let mut participants: Vec<SeqParticipant> = Vec::new();
    let mut part_map: HashMap<String, usize> = HashMap::new();
    let mut items: Vec<SeqItem> = Vec::new();
    let mut autonumber = false;
    let mut boxes: Vec<SeqBox> = Vec::new();
    let mut open: Vec<SeqOpen> = Vec::new();
    let mut title: Option<String> = None;
    // `create` / `destroy` wait for the next message that involves the participant.
    let mut pending_create: Vec<usize> = Vec::new();
    let mut pending_destroy: Vec<usize> = Vec::new();
    let mut created_at: HashMap<usize, usize> = HashMap::new();
    let mut destroyed_at: HashMap<usize, usize> = HashMap::new();

    let ensure_participant = |id: &str,
                              label: Option<&str>,
                              is_actor: bool,
                              participants: &mut Vec<SeqParticipant>,
                              part_map: &mut HashMap<String, usize>|
     -> usize {
        if let Some(&idx) = part_map.get(id) {
            if let Some(lbl) = label {
                participants[idx].label = lbl.to_string();
            }
            if is_actor {
                participants[idx].is_actor = true;
            }
            return idx;
        }
        let idx = participants.len();
        participants.push(SeqParticipant {
            _id: id.to_string(),
            label: label.unwrap_or(id).to_string(),
            is_actor,
            kind: None,
            links: Vec::new(),
        });
        part_map.insert(id.to_string(), idx);
        idx
    };

    for raw_line in source.lines().skip(1) {
        let l = raw_line.trim();
        if l.is_empty() || l.starts_with("%%") {
            continue;
        }
        if l == "autonumber" || l.starts_with("autonumber ") {
            autonumber = true;
            continue;
        }
        if let Some(rest) = l.strip_prefix("title ").or_else(|| l.strip_prefix("title:")) {
            let t = unquote(rest.trim());
            title = (!t.is_empty()).then_some(t);
            continue;
        }
        if l.starts_with("accTitle") || l.starts_with("accDescr") {
            continue;
        }
        if let Some(rest) = l.strip_prefix("link ") {
            if let Some((who, rest)) = rest.split_once(':') {
                let title = rest.split_once(" @ ").or_else(|| rest.split_once('@')).map(|(t, _)| t).unwrap_or(rest);
                let idx = ensure_participant(who.trim(), None, false, &mut participants, &mut part_map);
                let title = unquote(title.trim());
                if !title.is_empty() {
                    participants[idx].links.push(title);
                }
            }
            continue;
        }
        if let Some(rest) = l.strip_prefix("links ") {
            if let Some((who, spec)) = rest.split_once(':') {
                let idx = ensure_participant(who.trim(), None, false, &mut participants, &mut part_map);
                let body = spec.trim().trim_start_matches('{').trim_end_matches('}');
                let mut start = 0usize;
                let mut depth = 0i32;
                let mut quote = false;
                let chars: Vec<(usize, char)> = body.char_indices().collect();
                let mut ends = Vec::new();
                for (i, ch) in chars {
                    match ch {
                        '"' => quote = !quote,
                        '{' | '[' if !quote => depth += 1,
                        '}' | ']' if !quote => depth -= 1,
                        ',' if !quote && depth == 0 => {
                            ends.push((start, i));
                            start = i + 1;
                        }
                        _ => {}
                    }
                }
                ends.push((start, body.len()));
                for (a, b) in ends {
                    let entry = body[a..b].trim();
                    let Some(colon) = find_unquoted(entry, ':') else { continue };
                    let title = unquote(entry[..colon].trim());
                    if !title.is_empty() {
                        participants[idx].links.push(title);
                    }
                }
            }
            continue;
        }
        if let Some(rest) = l.strip_prefix("create ") {
            let rest = rest.trim();
            let (is_actor, decl) = match (rest.strip_prefix("actor "), rest.strip_prefix("participant ")) {
                (Some(decl), _) => (true, decl),
                (None, Some(decl)) => (false, decl),
                (None, None) => (false, rest),
            };
            let (id, lbl, kind) = seq_declaration(decl);
            let idx = ensure_participant(id, lbl.as_deref(), is_actor, &mut participants, &mut part_map);
            participants[idx].kind = kind.or(participants[idx].kind);
            note_seq_box(open.last(), &mut boxes, idx);
            pending_create.push(idx);
            continue;
        }
        if let Some(rest) = l.strip_prefix("destroy ") {
            let id = rest.trim();
            let idx = ensure_participant(id, None, false, &mut participants, &mut part_map);
            pending_destroy.push(idx);
            continue;
        }
        if let Some(rest) = l.strip_prefix("rect ") {
            items.push(SeqItem::RectStart { color: rest.trim().to_string() });
            open.push(SeqOpen::Rect);
            continue;
        }
        if let Some(rest) = l.strip_prefix("and ").or_else(|| l.strip_prefix("option ")).or(if l == "and" { Some("") } else { None })
            && matches!(open.last(), Some(SeqOpen::Fragment))
        {
            items.push(SeqItem::BlockElse { label: rest.trim().to_string() });
            continue;
        }
        let declared = l.strip_prefix("participant ").map(|r| (r, false)).or_else(|| l.strip_prefix("actor ").map(|r| (r, true)));
        if let Some((rest, is_actor)) = declared {
            let (id, lbl, kind) = seq_declaration(rest);
            let idx = ensure_participant(id, lbl.as_deref(), is_actor, &mut participants, &mut part_map);
            participants[idx].kind = kind.or(participants[idx].kind);
            note_seq_box(open.last(), &mut boxes, idx);
            continue;
        }
        if l == "end" {
            match open.pop() {
                Some(SeqOpen::Box) => {}
                Some(SeqOpen::Rect) => items.push(SeqItem::RectEnd),
                Some(SeqOpen::Fragment) | None => items.push(SeqItem::BlockEnd),
            }
            continue;
        }
        if let Some(rest) = l.strip_prefix("box ") {
            boxes.push(SeqBox { title: seq_box_title(rest), members: Vec::new() });
            open.push(SeqOpen::Box);
            continue;
        }
        if let Some(rest) = l.strip_prefix("activate ") {
            let id = rest.split_whitespace().next().unwrap_or("");
            let idx = ensure_participant(id, None, false, &mut participants, &mut part_map);
            note_seq_box(open.last(), &mut boxes, idx);
            items.push(SeqItem::Activate(idx));
            continue;
        }
        if let Some(rest) = l.strip_prefix("deactivate ") {
            let id = rest.split_whitespace().next().unwrap_or("");
            let idx = ensure_participant(id, None, false, &mut participants, &mut part_map);
            note_seq_box(open.last(), &mut boxes, idx);
            items.push(SeqItem::Deactivate(idx));
            continue;
        }
        if let Some(rest) = l.strip_prefix("else") {
            items.push(SeqItem::BlockElse {
                label: rest.trim().to_string(),
            });
            continue;
        }
        for kw in ["loop ", "alt ", "opt ", "par ", "critical ", "break "] {
            if let Some(rest) = l.strip_prefix(kw) {
                items.push(SeqItem::BlockStart {
                    kind: kw.trim().to_string(),
                    label: rest.trim().to_string(),
                    color: None,
                });
                open.push(SeqOpen::Fragment);
                break;
            }
        }
        if matches!(items.last(), Some(SeqItem::BlockStart { .. })) && l.starts_with(|c: char| c.is_ascii_alphabetic())
            && ["loop ", "alt ", "opt ", "par ", "critical ", "break "].iter().any(|kw| l.starts_with(kw))
        {
            continue;
        }
        if let Some(note_item) = parse_seq_note(l, &mut participants, &mut part_map, &ensure_participant) {
            items.push(note_item);
            continue;
        }
        if let Some(msg_item) = parse_seq_message(l, &mut participants, &mut part_map, &ensure_participant) {
            if let SeqItem::Message { from, to, .. } = &msg_item {
                note_seq_box(open.last(), &mut boxes, *from);
                note_seq_box(open.last(), &mut boxes, *to);
                for who in [*to, *from] {
                    if let Some(pos) = pending_create.iter().position(|p| *p == who) {
                        pending_create.remove(pos);
                        created_at.insert(who, items.len());
                        break;
                    }
                }
                for who in [*from, *to] {
                    if let Some(pos) = pending_destroy.iter().position(|p| *p == who) {
                        pending_destroy.remove(pos);
                        destroyed_at.insert(who, items.len());
                    }
                }
            }
            items.push(msg_item);
            continue;
        }
    }

    if participants.is_empty() {
        return None;
    }

    Some(SeqDiagram {
        participants,
        items,
        autonumber,
        mirror_actors: true,
        max_message_width: None,
        boxes,
        title,
        created_at,
        destroyed_at,
    })
}

const MESSAGE_FONT: f32 = 12.0;
const NOTE_FONT: f32 = 11.5;
const PARTICIPANT_FONT: f32 = 13.0;
const SELF_LOOP_WIDTH: f32 = 38.0;
const PROTECTED_MARGIN: f32 = 8.0;

struct SeqLabel {
    lines: Vec<String>,
    width: f32,
    font: f32,
}

impl SeqLabel {
    fn new(source: &str, font: f32, max_width: f32) -> Self {
        let mut lines = Vec::new();
        let mut width = 0.0f32;
        if source.is_empty() {
            return Self { lines, width, font };
        }
        for line in break_label(source).split('\n') {
            let mut start = 0;
            let mut previous = 0;
            let mut used = 0.0;
            for (end, _) in unicode_linebreak::linebreaks(line) {
                // Keep identifiers such as ML-DSA-65 together.
                if line[..end].ends_with('-')
                    && line.as_bytes().get(end).is_some_and(u8::is_ascii_alphanumeric)
                {
                    continue;
                }
                let segment = &line[previous..end];
                if previous > start && used + estimate_text_width(segment.trim_end(), font) > max_width {
                    let piece = line[start..previous].trim();
                    width = width.max(estimate_text_width(piece, font));
                    lines.push(piece.to_owned());
                    start = previous;
                    used = 0.0;
                }
                used += estimate_text_width(segment, font);
                previous = end;
            }
            let piece = line[start..].trim();
            width = width.max(estimate_text_width(piece, font));
            lines.push(piece.to_owned());
        }
        Self { lines, width, font }
    }

    fn extra_height(&self) -> f32 {
        self.lines.len().saturating_sub(1) as f32 * self.font * 1.25
    }

    fn draw(&self, svg: &mut String, x: f32, baseline: f32, attrs: &str) {
        for (i, line) in self.lines.iter().enumerate() {
            let y = baseline + i as f32 * self.font * 1.25;
            svg.push_str(&format!(
                r##"<text x="{x:.1}" y="{y:.1}" font-size="{}"{attrs}>{}</text>"##,
                self.font,
                escape_xml(line),
            ));
        }
    }
}

struct SequenceLayout {
    columns: Vec<f32>,
    centers: Vec<f32>,
    participants: Vec<SeqLabel>,
    labels: Vec<SeqLabel>,
    box_titles: Vec<SeqLabel>,
    title: Option<SeqLabel>,
    width: u32,
}

impl SequenceLayout {
    fn new(diagram: &SeqDiagram, target_width: Option<f32>) -> Self {
        let compact = target_width.is_some();
        let budget = target_width.unwrap_or(f32::INFINITY);
        let (padding, gap, margin, min_column) = if compact {
            (18.0, 22.0, 16.0, 48.0)
        } else {
            (32.0, 56.0, 32.0, 96.0)
        };
        let count = diagram.participants.len();
        let gap_count = count.saturating_sub(1);
        let column_budget = (budget - 2.0 * margin - gap_count as f32 * gap) / count as f32;
        let participants: Vec<_> = diagram.participants.iter().map(|p| {
            let inset = if p.kind.is_some() { padding + 24.0 } else { padding };
            SeqLabel::new(&p.label, PARTICIPANT_FONT, (column_budget - inset).max(28.0))
        }).collect();
        let columns: Vec<_> = diagram.participants.iter().zip(&participants).map(|(p, label)| {
            (label.width + padding + if p.kind.is_some() { 24.0 } else { 0.0 }).max(min_column)
        }).collect();

        let mut centers = Vec::with_capacity(count);
        let mut cursor = margin;
        for &width in &columns {
            centers.push(cursor + width / 2.0);
            cursor += width + gap;
        }
        let base_width = cursor - gap + margin;
        let extra_gap = if compact {
            (budget - base_width).max(0.0) / gap_count.max(1) as f32
        } else {
            f32::INFINITY
        };
        let mut gap_growth = vec![0.0f32; gap_count];
        let mut labels = Vec::with_capacity(diagram.items.len());
        let outside_budget = (budget * 0.22).max(60.0);
        for (index, item) in diagram.items.iter().enumerate() {
            let label = match item {
                SeqItem::Message { from, to, label, .. } if from != to => {
                    let lo = (*from).min(*to);
                    let hi = (*from).max(*to);
                    let distance = centers[hi] - centers[lo];
                    let shortening = if diagram.created_at.get(to) == Some(&index) {
                        columns[*to] / 2.0
                    } else {
                        0.0
                    };
                    let clearance = (if compact { 18.0 } else { 28.0 }) + shortening;
                    let width = (distance + extra_gap * (hi - lo) as f32 - clearance).max(36.0);
                    let label = SeqLabel::new(label, MESSAGE_FONT, width.min(diagram.max_message_width.unwrap_or(f32::INFINITY)));
                    let grow = (label.width + clearance - distance).max(0.0) / (hi - lo) as f32;
                    for g in &mut gap_growth[lo..hi] {
                        *g = g.max(grow);
                    }
                    label
                }
                SeqItem::Message { label, .. } | SeqItem::Gate { label, .. } => {
                    SeqLabel::new(label, MESSAGE_FONT, outside_budget.min(diagram.max_message_width.unwrap_or(f32::INFINITY)))
                }
                SeqItem::Note { text, pos, .. } => {
                    let width = if *pos == SeqNotePos::Over { budget * 0.55 } else { outside_budget };
                    SeqLabel::new(text, NOTE_FONT, width)
                }
                SeqItem::Ref { label, .. } => SeqLabel::new(label, MESSAGE_FONT, (budget - 72.0).max(60.0)),
                SeqItem::Divider { label } => SeqLabel::new(label, NOTE_FONT, (budget - 60.0).max(60.0)),
                SeqItem::Delay { label } => SeqLabel::new(if label.is_empty() { "..." } else { label }, NOTE_FONT, (budget - 48.0).max(60.0)),
                SeqItem::BlockStart { label, .. } | SeqItem::BlockElse { label } => {
                    let text = if label.is_empty() { String::new() } else { format!("[{label}]") };
                    SeqLabel::new(&text, 11.0, (budget - 126.0).max(60.0))
                }
                _ => SeqLabel::new("", MESSAGE_FONT, f32::INFINITY),
            };
            labels.push(label);
        }
        let mut growth = 0.0;
        for (index, center) in centers.iter_mut().enumerate() {
            *center += growth;
            growth += gap_growth.get(index).copied().unwrap_or_default();
        }

        let mut left = 0.0f32;
        let mut right = base_width + growth;
        let mut centered_width = 0.0f32;
        let mut depth = 0usize;
        for (item, label) in diagram.items.iter().zip(&labels) {
            match item {
                SeqItem::Note { from, to, pos, .. } => {
                    let (x, width) = note_extent(&centers, *from, *to, *pos, label);
                    left = left.min(x - PROTECTED_MARGIN);
                    right = right.max(x + width + PROTECTED_MARGIN);
                }
                SeqItem::Message { from, to, .. } if from == to => {
                    let x = centers[*from];
                    if compact {
                        let mid = x + SELF_LOOP_WIDTH / 2.0;
                        left = left.min(mid - label.width / 2.0 - PROTECTED_MARGIN);
                        right = right.max(mid + label.width / 2.0 + PROTECTED_MARGIN);
                    } else {
                        right = right.max(x + SELF_LOOP_WIDTH + 6.0 + label.width + PROTECTED_MARGIN);
                    }
                    right = right.max(x + SELF_LOOP_WIDTH + 10.0);
                }
                SeqItem::Ref { from, to, .. } => {
                    let (x, width) = ref_extent(&centers, &columns, *from, *to, label);
                    left = left.min(x - PROTECTED_MARGIN);
                    right = right.max(x + width + PROTECTED_MARGIN);
                }
                SeqItem::Gate { target, from_left, .. } => {
                    let span = (label.width + 28.0).max(48.0);
                    if *from_left {
                        left = left.min(centers[*target] - span - 14.0);
                    } else {
                        right = right.max(centers[*target] + span + 14.0);
                    }
                }
                SeqItem::Divider { .. } | SeqItem::Delay { .. } => {
                    centered_width = centered_width.max(label.width + 48.0);
                }
                SeqItem::BlockStart { kind, .. } => {
                    centered_width = centered_width.max(fragment_tag_width(kind) + label.width + 48.0 + depth as f32 * 16.0);
                    depth += 1;
                }
                SeqItem::BlockEnd => depth = depth.saturating_sub(1),
                SeqItem::BlockElse { .. } => centered_width = centered_width.max(label.width + 52.0),
                _ => {}
            }
        }
        let box_titles: Vec<_> = diagram.boxes.iter().map(|group| {
            SeqLabel::new(&group.title, 11.0, (budget - 48.0).max(60.0))
        }).collect();
        for (group, title) in diagram.boxes.iter().zip(&box_titles) {
            if let Some(&first) = group.members.iter().min() {
                let text_start = centers[first] - columns[first] / 2.0 - 2.0;
                right = right.max(text_start + title.width + PROTECTED_MARGIN);
            }
        }
        for (i, participant) in diagram.participants.iter().enumerate() {
            for title in &participant.links {
                let text_start = centers[i] + columns[i] / 2.0 + 6.0;
                right = right.max(text_start + estimate_text_width(title, 11.0) + PROTECTED_MARGIN);
            }
        }
        let title = diagram.title.as_ref().map(|title| SeqLabel::new(title, 16.0, (budget - 32.0).max(60.0)));
        if let Some(title) = &title {
            centered_width = centered_width.max(title.width + 32.0);
        }
        let extra = (centered_width - (right - left)).max(0.0);
        let shift = -left + extra / 2.0;
        for x in &mut centers {
            *x += shift;
        }
        Self { columns, centers, participants, labels, box_titles, title, width: (right - left + extra).ceil() as u32 }
    }
}

fn fragment_tag_width(kind: &str) -> f32 {
    (estimate_text_width(kind, 11.0) + 18.0).max(46.0)
}

fn note_extent(centers: &[f32], from: usize, to: usize, pos: SeqNotePos, label: &SeqLabel) -> (f32, f32) {
    let width = (label.width + 24.0).max(64.0);
    let x = match pos {
        SeqNotePos::Left => centers[from] - width - 12.0,
        SeqNotePos::Right => centers[from] + 12.0,
        SeqNotePos::Over => (centers[from] + centers[to]) / 2.0 - width / 2.0,
    };
    (x, width)
}

fn ref_extent(centers: &[f32], columns: &[f32], from: usize, to: usize, label: &SeqLabel) -> (f32, f32) {
    let lo = from.min(to);
    let hi = from.max(to);
    let min_x = centers[lo] - columns[lo] / 2.0;
    let max_x = centers[hi] + columns[hi] / 2.0;
    let width = (max_x - min_x).max(label.width + 24.0).max(110.0);
    ((min_x + max_x - width) / 2.0, width)
}

pub(super) fn render_seq_diagram_svg(diagram: &SeqDiagram, target: Option<(u32, u32)>) -> Option<(Vec<u8>, u32, u32)> {
    if diagram.participants.is_empty() {
        return None;
    }
    let natural = draw_sequence(diagram, SequenceLayout::new(diagram, None), false);
    let Some((width, height)) = target else {
        return Some(natural);
    };
    if natural.1 <= width && natural.2 <= height {
        return Some(natural);
    }
    let compact = draw_sequence(diagram, SequenceLayout::new(diagram, Some(width as f32)), true);
    let scale = |w, h| sequence_fit_scale((w, h), (width, height));
    Some(if scale(compact.1, compact.2) >= scale(natural.1, natural.2) { compact } else { natural })
}

pub(super) fn sequence_fit_scale((width, height): (u32, u32), (max_width, max_height): (u32, u32)) -> f32 {
    (max_width as f32 / width.max(1) as f32)
        .min(max_height as f32 / height.max(1) as f32)
        .min(1.0)
}

fn draw_sequence(diagram: &SeqDiagram, layout: SequenceLayout, compact: bool) -> (Vec<u8>, u32, u32) {
    let participants = &diagram.participants;
    let items = &diagram.items;
    let boxes = &diagram.boxes;
    let created_at = &diagram.created_at;
    let destroyed_at = &diagram.destroyed_at;
    let SequenceLayout { columns: col_widths, centers, participants: names, labels, box_titles, title, width: total_w } = layout;
    let title_band = title.as_ref().map_or(0.0, |title| 40.0 + title.extra_height());
    let box_title_extra = box_titles.iter().map(SeqLabel::extra_height).fold(0.0, f32::max);
    let top_y = 24.0 + title_band + box_title_extra;
    let box_h = 38.0 + names.iter().map(SeqLabel::extra_height).fold(0.0, f32::max);

    let mut y = top_y + box_h + 28.0;
    let row_step = if compact { 32.0 } else { 44.0 };
    let self_step = if compact { 52.0 } else { 54.0 };
    let mut numbered = diagram.autonumber;
    let mut item_y = Vec::with_capacity(items.len());
    let mut block_stack: Vec<(usize, f32)> = Vec::new();
    let mut block_boxes: Vec<(usize, f32, f32, usize)> = Vec::new();
    let mut rect_stack: Vec<(usize, f32)> = Vec::new();
    // (color, first item, last item, top, bottom, depth)
    let mut rect_boxes: Vec<(String, usize, usize, f32, f32, usize)> = Vec::new();
    let creating: Vec<usize> = created_at.values().copied().collect();

    for (idx, item) in items.iter().enumerate() {
        let extra = labels[idx].extra_height();
        match item {
            SeqItem::Message { from, to, .. } => {
                // A message that creates its participant draws the participant's box on the arrow.
                let creates = creating.contains(&idx);
                if creates {
                    y += box_h / 2.0;
                }
                if from != to || compact {
                    y += extra + if numbered { 14.0 } else { 0.0 };
                }
                item_y.push(y);
                y += if from == to { self_step + if compact { 0.0 } else { extra } } else { row_step };
                if creates {
                    y += box_h / 2.0;
                }
            }
            SeqItem::Gate { .. } => {
                y += extra + if numbered { 14.0 } else { 0.0 };
                item_y.push(y);
                y += row_step;
            }
            SeqItem::RectStart { .. } => {
                item_y.push(y);
                rect_stack.push((idx, y - 22.0));
                y += 4.0;
            }
            SeqItem::RectEnd => {
                item_y.push(y);
                if let Some((start_idx, start_y)) = rect_stack.pop()
                    && let SeqItem::RectStart { color } = &items[start_idx]
                {
                    rect_boxes.push((color.clone(), start_idx, idx, start_y, y - 4.0, rect_stack.len()));
                }
                y += 24.0;
            }
            SeqItem::Activate(_) | SeqItem::Deactivate(_) => {
                item_y.push(y);
                y += 8.0;
            }
            SeqItem::Autonumber(op) => {
                numbered = !matches!(op, SeqAutonumberOp::Stop);
                item_y.push(y);
            }
            SeqItem::Note { .. } => {
                item_y.push(y);
                y += 42.0 + extra;
            }
            SeqItem::Divider { .. } => {
                item_y.push(y);
                y += 38.0 + extra;
            }
            SeqItem::Delay { .. } => {
                item_y.push(y);
                y += 36.0 + extra;
            }
            SeqItem::Ref { .. } => {
                item_y.push(y);
                y += 48.0 + extra;
            }
            SeqItem::BlockStart { .. } => {
                item_y.push(y);
                block_stack.push((idx, y - 14.0));
                y += 28.0 + extra;
            }
            SeqItem::BlockElse { .. } => {
                item_y.push(y);
                y += 26.0 + extra;
            }
            SeqItem::BlockEnd => {
                item_y.push(y);
                if let Some((start_idx, start_y)) = block_stack.pop() {
                    block_boxes.push((start_idx, start_y, y + 6.0, block_stack.len()));
                }
                y += 22.0;
            }
        }
    }

    let bottom_box_y = y + 12.0;
    let total_h = if diagram.mirror_actors {
        (bottom_box_y + box_h + 24.0).ceil() as u32
    } else {
        (bottom_box_y + 16.0).ceil() as u32
    };

    let mut svg = String::new();
    svg.push_str(&format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{total_w}" height="{total_h}" viewBox="0 0 {total_w} {total_h}" font-family="sans-serif">"##
    ));
    svg.push_str(
        r##"<defs>
  <marker id="seq-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
    <path d="M 0 1 L 10 5 L 0 9 z" fill="#334155"/>
  </marker>
  <marker id="seq-open" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
    <path d="M 1 1 L 9 5 L 1 9" fill="none" stroke="#334155" stroke-width="1.6"/>
  </marker>
</defs>"##,
    );
    svg.push_str(&format!(
        r##"<rect width="{total_w}" height="{total_h}" fill="#ffffff"/>"##
    ));

    if let Some(title) = &title {
        title.draw(&mut svg, total_w as f32 / 2.0, 27.0, r##" text-anchor="middle" font-weight="bold" fill="#0f172a" data-role="diagram-title""##);
    }

    for (seq_box, title) in boxes.iter().zip(&box_titles) {
        if seq_box.members.is_empty() {
            continue;
        }
        let min_i = *seq_box.members.iter().min().unwrap_or(&0);
        let max_i = *seq_box.members.iter().max().unwrap_or(&0);
        let x = centers[min_i] - col_widths[min_i] / 2.0 - 10.0;
        let right = centers[max_i] + col_widths[max_i] / 2.0 + 10.0;
        let y = (top_y - 22.0 - box_title_extra).max(4.0 + title_band);
        let bottom_extent = if diagram.mirror_actors { bottom_box_y + box_h } else { bottom_box_y };
        let height = bottom_extent - y + 8.0;
        svg.push_str(&format!(
            r##"<rect x="{x:.1}" y="{y:.1}" width="{:.1}" height="{height:.1}" rx="8" fill="#f8fafc" stroke="#94a3b8" stroke-width="1.2" data-shape="seq-box"/>"##,
            right - x
        ));
        if !seq_box.title.is_empty() {
            title.draw(&mut svg, x + 8.0, y + 14.0, r##" font-weight="600" fill="#475569""##);
        }
    }

    // `rect` highlights: behind everything else, across the participants they involve.
    // Outer bands first, so a nested band stays visible on top of its parent.
    rect_boxes.sort_by_key(|band| band.5);
    for (color, first, last, sy, ey, depth) in &rect_boxes {
        let mut lo = usize::MAX;
        let mut hi = 0usize;
        for item in &items[*first..=*last] {
            let (a, b) = match item {
                SeqItem::Message { from, to, .. }
                | SeqItem::Note { from, to, .. }
                | SeqItem::Ref { from, to, .. } => (*from, *to),
                SeqItem::Activate(who) | SeqItem::Deactivate(who) | SeqItem::Gate { target: who, .. } => (*who, *who),
                _ => continue,
            };
            lo = lo.min(a.min(b));
            hi = hi.max(a.max(b));
        }
        let inset = *depth as f32 * 6.0;
        let (x, right) = if lo <= hi {
            (centers[lo] - col_widths[lo] / 2.0 - 6.0 + inset, centers[hi] + col_widths[hi] / 2.0 + 6.0 - inset)
        } else {
            (10.0 + inset, total_w as f32 - 10.0 - inset)
        };
        let (fill, opacity) = seq_rect_paint(color);
        svg.push_str(&format!(
            r##"<rect x="{x:.1}" y="{sy:.1}" width="{:.1}" height="{:.1}" fill="{fill}" fill-opacity="{opacity:.2}" data-shape="seq-rect"/>"##,
            (right - x).max(4.0),
            (ey - sy).max(8.0)
        ));
    }

    // Lifelines: a created participant's starts at its box, a destroyed one's ends at its cross.
    for (idx, &cx) in centers.iter().enumerate() {
        let start = created_at.get(&idx).map_or(top_y + box_h, |&item| item_y[item] + box_h / 2.0);
        let end = destroyed_at.get(&idx).map_or(bottom_box_y, |&item| item_y[item]);
        svg.push_str(&format!(
            r##"<line x1="{cx:.1}" y1="{start:.1}" x2="{cx:.1}" y2="{end:.1}" stroke="#94a3b8" stroke-width="1.2" stroke-dasharray="5,4"/>"##
        ));
    }

    // Combined fragment frames (`alt`, `loop`, `group`, etc.)
    for (index, sy, ey, depth) in block_boxes {
        let SeqItem::BlockStart { kind, label, color } = &items[index] else { continue };
        let inset = depth as f32 * 8.0;
        let bx = 14.0 + inset;
        let bw = (total_w as f32) - 28.0 - inset * 2.0;
        let bh = (ey - sy).max(28.0);
        let (fill, opacity) = match color.as_deref() {
            Some(c) => {
                let (paint, op) = seq_rect_paint(c);
                (paint, (op * 0.25).clamp(0.10, 0.45))
            }
            None => ("#f8fafc".to_string(), 0.55),
        };
        svg.push_str(&format!(
            r##"<rect x="{bx:.1}" y="{sy:.1}" width="{bw:.1}" height="{bh:.1}" rx="4" fill="{fill}" fill-opacity="{opacity:.2}" stroke="#64748b" stroke-width="1.2"/>"##
        ));
        let tag_w = fragment_tag_width(kind);
        svg.push_str(&format!(
            r##"<path d="M {bx:.1} {sy:.1} H {:.1} V {:.1} L {:.1} {:.1} H {bx:.1} Z" fill="#e2e8f0" stroke="#64748b" stroke-width="1"/>"##,
            bx + tag_w,
            sy + 14.0,
            bx + tag_w - 6.0,
            sy + 20.0
        ));
        svg.push_str(&format!(
            r##"<text x="{:.1}" y="{:.1}" font-size="11" font-weight="bold" fill="#1e293b">{}</text>"##,
            bx + 8.0,
            sy + 14.0,
            escape_xml(kind)
        ));
        if !label.is_empty() {
            labels[index].draw(&mut svg, bx + tag_w + 8.0, sy + 14.0, r##" fill="#334155""##);
        }
    }

    // Messages, notes, dividers, delays, refs, gates, else dividers
    let mut autonumber_active = diagram.autonumber;
    let mut msg_num = 1usize;
    let mut msg_step = 1usize;
    for (idx, item) in items.iter().enumerate() {
        let y = item_y[idx];
        let text = &labels[idx];
        let extra = text.extra_height();
        match item {
            SeqItem::Autonumber(op) => match *op {
                SeqAutonumberOp::Start { start, step } => {
                    autonumber_active = true;
                    msg_num = start;
                    msg_step = step.max(1);
                }
                SeqAutonumberOp::Stop => {
                    autonumber_active = false;
                }
                SeqAutonumberOp::Resume => {
                    autonumber_active = true;
                }
            },
            SeqItem::Divider { label } => {
                let x1 = 16.0f32;
                let x2 = total_w as f32 - 16.0;
                svg.push_str(&format!(
                    r##"<line x1="{x1:.1}" y1="{:.1}" x2="{x2:.1}" y2="{:.1}" stroke="#64748b" stroke-width="1.2" data-shape="seq-divider"/><line x1="{x1:.1}" y1="{:.1}" x2="{x2:.1}" y2="{:.1}" stroke="#64748b" stroke-width="1.2"/>"##,
                    y - 2.0,
                    y - 2.0,
                    y + 2.0,
                    y + 2.0
                ));
                if !label.is_empty() {
                    let pw = (text.width + 24.0).max(72.0);
                    let px = total_w as f32 / 2.0 - pw / 2.0;
                    let h = 22.0 + extra;
                    svg.push_str(&format!(
                        r##"<rect x="{px:.1}" y="{:.1}" width="{pw:.1}" height="{h:.1}" rx="4" fill="#e2e8f0" stroke="#64748b" stroke-width="1"/>"##,
                        y - 11.0
                    ));
                    text.draw(&mut svg, total_w as f32 / 2.0, y + 4.0, r##" text-anchor="middle" font-weight="600" fill="#1e293b""##);
                }
            }
            SeqItem::Delay { .. } => {
                let h = 22.0 + extra;
                svg.push_str(&format!(
                    r##"<rect x="12" y="{:.1}" width="{:.1}" height="{h:.1}" fill="#ffffff" data-shape="seq-delay"/>"##,
                    y - 11.0,
                    total_w as f32 - 24.0
                ));
                for &cx in &centers {
                    svg.push_str(&format!(
                        r##"<line x1="{cx:.1}" y1="{:.1}" x2="{cx:.1}" y2="{:.1}" stroke="#94a3b8" stroke-width="1.4" stroke-dasharray="2,4"/>"##,
                        y - 10.0,
                        y + 10.0 + extra
                    ));
                }
                text.draw(&mut svg, total_w as f32 / 2.0, y + 4.0, r##" text-anchor="middle" font-style="italic" fill="#475569""##);
            }
            SeqItem::Ref { from, to, .. } => {
                let (rx, rw) = ref_extent(&centers, &col_widths, *from, *to, text);
                let ry = y - 16.0;
                let rh = 36.0 + extra;
                svg.push_str(&format!(
                    r##"<rect x="{rx:.1}" y="{ry:.1}" width="{rw:.1}" height="{rh:.1}" rx="4" fill="#f8fafc" stroke="#475569" stroke-width="1.2" data-shape="seq-ref"/>"##
                ));
                let tag_w = 36.0f32;
                svg.push_str(&format!(
                    r##"<path d="M {rx:.1} {ry:.1} H {:.1} V {:.1} L {:.1} {:.1} H {rx:.1} Z" fill="#e2e8f0" stroke="#475569" stroke-width="1"/>"##,
                    rx + tag_w,
                    ry + 12.0,
                    rx + tag_w - 5.0,
                    ry + 17.0
                ));
                svg.push_str(&format!(
                    r##"<text x="{:.1}" y="{:.1}" font-size="10.5" font-weight="bold" fill="#1e293b">ref</text>"##,
                    rx + 8.0,
                    ry + 12.0
                ));
                text.draw(&mut svg, rx + rw / 2.0, ry + 25.0, r##" text-anchor="middle" fill="#0f172a""##);
            }
            SeqItem::Gate {
                target,
                incoming,
                from_left,
                label,
                dashed,
                open_arrow,
                cross_end,
            } => {
                let edge_x = if *from_left { 14.0f32 } else { total_w as f32 - 14.0 };
                let target_x = centers[*target];
                let (x1, x2) = if *incoming {
                    (edge_x, target_x)
                } else {
                    (target_x, edge_x)
                };
                let dash_attr = if *dashed { r##" stroke-dasharray="6,4""## } else { "" };
                let marker_attr = if *cross_end {
                    ""
                } else if *open_arrow {
                    r##" marker-end="url(#seq-open)""##
                } else {
                    r##" marker-end="url(#seq-arrow)""##
                };
                svg.push_str(&format!(
                    r##"<line x1="{x1:.1}" y1="{y:.1}" x2="{x2:.1}" y2="{y:.1}" stroke="#334155" stroke-width="1.4"{dash_attr}{marker_attr} data-role="message" data-shape="seq-gate"/>"##
                ));
                if *cross_end {
                    svg.push_str(&format!(
                        r##"<path d="M {:.1} {:.1} L {:.1} {:.1} M {:.1} {:.1} L {:.1} {:.1}" stroke="#dc2626" stroke-width="1.6"/>"##,
                        x2 - 5.0, y - 5.0, x2 + 5.0, y + 5.0, x2 + 5.0, y - 5.0, x2 - 5.0, y + 5.0
                    ));
                }
                let mid_x = (x1 + x2) / 2.0;
                if !label.is_empty() {
                    draw_message_label(&mut svg, text, mid_x, y);
                }
                if autonumber_active {
                    push_seq_autonumber(&mut svg, mid_x, y - 24.0 - extra, msg_num);
                    msg_num += msg_step;
                }
            }
            SeqItem::BlockElse { label } => {
                svg.push_str(&format!(
                    r##"<line x1="18" y1="{y:.1}" x2="{:.1}" y2="{y:.1}" stroke="#64748b" stroke-width="1" stroke-dasharray="4,4"/>"##,
                    total_w as f32 - 18.0
                ));
                if !label.is_empty() {
                    text.draw(&mut svg, 28.0, y + 14.0, r##" fill="#475569""##);
                }
            }
            SeqItem::Note { from, to, pos, shape, color, .. } => {
                let (nx, nw) = note_extent(&centers, *from, *to, *pos, text);
                let nh = 28.0 + extra;
                let fill = match color.as_deref() {
                    Some(c) => seq_rect_paint(c).0,
                    None => "#fef9c3".to_string(),
                };
                match shape {
                    SeqNoteShape::Rect => {
                        svg.push_str(&format!(
                            r##"<rect x="{nx:.1}" y="{:.1}" width="{nw:.1}" height="{nh:.1}" rx="3" fill="{fill}" stroke="#ca8a04" stroke-width="1.1"/>"##,
                            y - 14.0
                        ));
                    }
                    SeqNoteShape::Box => {
                        svg.push_str(&format!(
                            r##"<rect x="{nx:.1}" y="{:.1}" width="{nw:.1}" height="{nh:.1}" rx="0" fill="{fill}" stroke="#ca8a04" stroke-width="1.1" data-shape="seq-rnote"/>"##,
                            y - 14.0
                        ));
                    }
                    SeqNoteShape::Hexagon => {
                        let top = y - 14.0;
                        let bot = top + nh;
                        let y = (top + bot) / 2.0;
                        let inset = 8.0f32;
                        svg.push_str(&format!(
                            r##"<polygon points="{:.1},{top:.1} {:.1},{top:.1} {:.1},{y:.1} {:.1},{bot:.1} {:.1},{bot:.1} {nx:.1},{y:.1}" fill="{fill}" stroke="#ca8a04" stroke-width="1.1" data-shape="seq-hnote"/>"##,
                            nx + inset,
                            nx + nw - inset,
                            nx + nw,
                            nx + nw - inset,
                            nx + inset
                        ));
                    }
                }
                text.draw(&mut svg, nx + nw / 2.0, y + 4.0, r##" text-anchor="middle" fill="#713f12""##);
            }
            SeqItem::Message {
                from,
                to,
                label: _,
                dashed,
                open_arrow,
                cross_end,
                bidirectional,
                circle_from,
                circle_to,
                activate_from: _,
                deactivate_from: _,
                activate_to: _,
                deactivate_to: _,
            } => {
                let current_num = if autonumber_active {
                    let n = msg_num;
                    msg_num += msg_step;
                    Some(n)
                } else {
                    None
                };
                let x1 = centers[*from];
                let mut x2 = centers[*to];
                // The creating message ends at the new participant's box.
                if created_at.get(to) == Some(&idx) && from != to {
                    x2 += if x2 > x1 { -col_widths[*to] / 2.0 } else { col_widths[*to] / 2.0 };
                }
                let dash_attr = if *dashed { r##" stroke-dasharray="6,4""## } else { "" };
                let marker_attr = if *cross_end {
                    ""
                } else if *open_arrow {
                    r##" marker-end="url(#seq-open)""##
                } else {
                    r##" marker-end="url(#seq-arrow)""##
                };

                let start_marker = if *bidirectional { r##" marker-start="url(#seq-arrow)""## } else { "" };
                if from == to {
                    let loop_w = SELF_LOOP_WIDTH;
                    let loop_h = 24.0;
                    svg.push_str(&format!(
                        r##"<path d="M {x1:.1} {y:.1} H {:.1} V {:.1} H {x1:.1}" fill="none" stroke="#334155" stroke-width="1.4"{dash_attr}{start_marker}{marker_attr} data-role="message"/>"##,
                        x1 + loop_w,
                        y + loop_h
                    ));
                    if compact {
                        let mid = x1 + loop_w / 2.0;
                        draw_message_label(&mut svg, text, mid, y);
                        if let Some(num) = current_num {
                            push_seq_autonumber(&mut svg, mid, y - 24.0 - extra, num);
                        }
                    } else {
                        text.draw(&mut svg, x1 + loop_w + 6.0, y + loop_h / 2.0 + 4.0, r##" fill="#0f172a""##);
                        if let Some(num) = current_num {
                            push_seq_autonumber(&mut svg, x1 + loop_w, y - 2.0, num);
                        }
                    }
                } else {
                    svg.push_str(&format!(
                        r##"<line x1="{x1:.1}" y1="{y:.1}" x2="{x2:.1}" y2="{y:.1}" stroke="#334155" stroke-width="1.4"{dash_attr}{start_marker}{marker_attr} data-role="message"/>"##
                    ));
                    if *cross_end {
                        svg.push_str(&format!(
                            r##"<path d="M {:.1} {:.1} L {:.1} {:.1} M {:.1} {:.1} L {:.1} {:.1}" stroke="#dc2626" stroke-width="1.6"/>"##,
                            x2 - 5.0, y - 5.0, x2 + 5.0, y + 5.0, x2 + 5.0, y - 5.0, x2 - 5.0, y + 5.0
                        ));
                    }
                    let mid_x = (x1 + x2) / 2.0;
                    draw_message_label(&mut svg, text, mid_x, y);
                    if let Some(num) = current_num {
                        push_seq_autonumber(&mut svg, mid_x, y - 24.0 - extra, num);
                    }
                }
                // Mermaid's () markers sit on the participants, not in their names.
                for (enabled, cx, cy) in [(*circle_from, x1, y), (*circle_to, x2, if from == to { y + 24.0 } else { y })] {
                    if enabled {
                        svg.push_str(&format!(r##"<circle cx="{cx:.1}" cy="{cy:.1}" r="4" fill="#334155" data-role="message-circle"/>"##));
                    }
                }
            }
            SeqItem::BlockStart { .. }
            | SeqItem::BlockEnd
            | SeqItem::Activate(_)
            | SeqItem::Deactivate(_)
            | SeqItem::RectStart { .. }
            | SeqItem::RectEnd => {}
        }
    }

    // Activation bars sit on the lifeline from `+` / `activate` until `-` / `deactivate`.
    for (who, y1, y2, depth) in seq_activations(items, &item_y, bottom_box_y) {
        let width = 10.0f32;
        let x = centers[who] - width / 2.0 + depth as f32 * 5.0;
        let top = y1.min(y2);
        let height = (y1 - y2).abs().max(12.0);
        svg.push_str(&format!(
            r##"<rect x="{x:.1}" y="{top:.1}" width="{width:.1}" height="{height:.1}" rx="2" fill="#bfdbfe" stroke="#2563eb" stroke-width="1.1" data-shape="activation"/>"##
        ));
    }

    // Participant boxes (top & bottom). A created participant's top box sits on its creating
    // message; a destroyed one has a cross where its lifeline ends and no bottom box.
    for (idx, p) in participants.iter().enumerate() {
        let cx = centers[idx];
        let w = col_widths[idx];
        let top = created_at.get(&idx).map_or(top_y, |&item| item_y[item] - box_h / 2.0);
        let mut rows = vec![top];
        if let Some(&item) = destroyed_at.get(&idx) {
            let dy = item_y[item];
            svg.push_str(&format!(
                r##"<path d="M {:.1} {:.1} L {:.1} {:.1} M {:.1} {:.1} L {:.1} {:.1}" stroke="#dc2626" stroke-width="2" data-shape="seq-destroy"/>"##,
                cx - 8.0, dy - 8.0, cx + 8.0, dy + 8.0, cx + 8.0, dy - 8.0, cx - 8.0, dy + 8.0
            ));
        } else if diagram.mirror_actors {
            rows.push(bottom_box_y);
        }
        for (row_i, by) in rows.iter().copied().enumerate() {
            let bx = cx - w / 2.0;
            let fill = if p.is_actor { "#eff6ff" } else { "#f1f5f9" };
            let stroke = if p.is_actor { "#2563eb" } else { "#475569" };
            let actor_attr = if row_i == 0 { r#" data-kind="actor""# } else { r#" data-role="actor-bottom""# };
            let text_x = match p.kind {
                Some(kind) => {
                    push_seq_kind_box(&mut svg, kind, bx, by, w, box_h, fill, stroke, actor_attr);
                    cx + 10.0
                }
                None => {
                    svg.push_str(&format!(
                        r##"<rect x="{bx:.1}" y="{by:.1}" width="{w:.1}" height="{box_h:.1}" rx="6" fill="{fill}" stroke="{stroke}" stroke-width="1.4"{actor_attr}/>"##
                    ));
                    cx
                }
            };
            let label = &names[idx];
            let baseline = by + (box_h - label.extra_height()) / 2.0 + 4.5;
            label.draw(&mut svg, text_x, baseline, r##" text-anchor="middle" font-weight="600" fill="#0f172a""##);
            // mermaid.js draws `link` / `links` titles as a menu beside the actor.
            if row_i == 0 {
                for (li, title) in p.links.iter().enumerate() {
                    svg.push_str(&format!(
                        r##"<text x="{:.1}" y="{:.1}" font-size="11" fill="#2563eb" text-decoration="underline" data-role="seq-link">{}</text>"##,
                        bx + w + 6.0,
                        by + 14.0 + li as f32 * 14.0,
                        escape_xml(title)
                    ));
                }
            }
        }
    }

    svg.push_str("</svg>");
    (svg.into_bytes(), total_w, total_h)
}

fn draw_message_label(svg: &mut String, label: &SeqLabel, mid_x: f32, arrow_y: f32) {
    let width = label.width + 8.0;
    let height = 16.0 + label.extra_height();
    svg.push_str(&format!(
        r##"<rect x="{:.1}" y="{:.1}" width="{width:.1}" height="{height:.1}" fill="#ffffff" fill-opacity="0.88"/>"##,
        mid_x - width / 2.0,
        arrow_y - height - 3.0,
    ));
    label.draw(svg, mid_x, arrow_y - 7.0 - label.extra_height(), r##" text-anchor="middle" fill="#0f172a""##);
}

/// A participant of a mermaid type: databases, queues and collections change the box itself;
/// boundary, control and entity keep the box and carry their UML symbol at its left.
#[allow(clippy::too_many_arguments)]
pub(super) fn push_seq_kind_box(svg: &mut String, kind: SeqKind, x: f32, y: f32, w: f32, h: f32, fill: &str, stroke: &str, extra: &str) {
    let name = kind.name();
    let attrs = format!(r##"fill="{fill}" stroke="{stroke}" stroke-width="1.4"{extra}"##);
    match kind {
        SeqKind::Database => {
            let ry = 5.0f32;
            svg.push_str(&format!(
                r##"<path d="M {x:.1} {:.1} L {x:.1} {:.1} A {:.1} {ry} 0 0 0 {:.1} {:.1} L {:.1} {:.1}" {attrs} data-shape="seq-{name}"/>"##,
                y + ry,
                y + h - ry,
                w / 2.0,
                x + w,
                y + h - ry,
                x + w,
                y + ry
            ));
            svg.push_str(&format!(
                r##"<ellipse cx="{:.1}" cy="{:.1}" rx="{:.1}" ry="{ry}" {attrs}/>"##,
                x + w / 2.0,
                y + ry,
                w / 2.0
            ));
        }
        SeqKind::Queue => {
            let r = 7.0f32;
            svg.push_str(&format!(
                r##"<path d="M {:.1} {y:.1} L {:.1} {y:.1} A {r} {:.1} 0 0 1 {:.1} {:.1} L {:.1} {:.1} A {r} {:.1} 0 0 1 {:.1} {y:.1} Z" {attrs} data-shape="seq-{name}"/>"##,
                x + r,
                x + w - r,
                h / 2.0,
                x + w - r,
                y + h,
                x + r,
                y + h,
                h / 2.0,
                x + r
            ));
            svg.push_str(&format!(
                r##"<path d="M {:.1} {y:.1} A {r} {:.1} 0 0 0 {:.1} {:.1}" fill="none" stroke="{stroke}" stroke-width="1.2"/>"##,
                x + w - r,
                h / 2.0,
                x + w - r,
                y + h
            ));
        }
        SeqKind::Collections => {
            svg.push_str(&format!(
                r##"<rect x="{:.1}" y="{:.1}" width="{w:.1}" height="{h:.1}" rx="4" {attrs}/>"##,
                x + 4.0,
                y - 4.0
            ));
            svg.push_str(&format!(
                r##"<rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="4" {attrs} data-shape="seq-{name}"/>"##
            ));
        }
        SeqKind::Boundary | SeqKind::Control | SeqKind::Entity => {
            svg.push_str(&format!(
                r##"<rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="6" {attrs} data-shape="seq-{name}"/>"##
            ));
            let (ix, iy, r) = (x + 22.0, y + h / 2.0, 7.0f32);
            svg.push_str(&format!(
                r##"<circle cx="{ix:.1}" cy="{iy:.1}" r="{r}" fill="#ffffff" stroke="{stroke}" stroke-width="1.3"/>"##
            ));
            let mark = match kind {
                SeqKind::Boundary => format!(
                    "M {:.1} {:.1} L {:.1} {:.1} M {:.1} {iy:.1} L {:.1} {iy:.1}",
                    ix - 12.0,
                    iy - 7.0,
                    ix - 12.0,
                    iy + 7.0,
                    ix - 12.0,
                    ix - r
                ),
                SeqKind::Control => format!("M {:.1} {:.1} L {:.1} {:.1} L {:.1} {:.1}", ix - 1.0, iy - r - 3.0, ix + 3.0, iy - r, ix - 1.0, iy - r + 3.0),
                _ => format!("M {:.1} {:.1} L {:.1} {:.1}", ix - r, iy + r + 2.0, ix + r, iy + r + 2.0),
            };
            svg.push_str(&format!(r##"<path d="{mark}" fill="none" stroke="{stroke}" stroke-width="1.3"/>"##));
        }
    }
}

/// `rect` colour: `rgb(r, g, b)`, `rgba(r, g, b, a)`, `#hex` or a CSS name, as an SVG fill and opacity.
/// Anything else falls back to mermaid's default pale highlight.
pub(super) fn seq_rect_paint(color: &str) -> (String, f32) {
    let color = color.trim();
    let nums = |inner: &str| -> Vec<f32> { inner.split(',').filter_map(|n| n.trim().parse::<f32>().ok()).collect() };
    if let Some(inner) = color.strip_prefix("rgba(").and_then(|r| r.strip_suffix(')')) {
        let v = nums(inner);
        if v.len() == 4 {
            return (format!("rgb({},{},{})", v[0].clamp(0.0, 255.0), v[1].clamp(0.0, 255.0), v[2].clamp(0.0, 255.0)), v[3].clamp(0.0, 1.0));
        }
    }
    if let Some(inner) = color.strip_prefix("rgb(").and_then(|r| r.strip_suffix(')')) {
        let v = nums(inner);
        if v.len() == 3 {
            return (format!("rgb({},{},{})", v[0].clamp(0.0, 255.0), v[1].clamp(0.0, 255.0), v[2].clamp(0.0, 255.0)), 1.0);
        }
    }
    let hex = color.strip_prefix('#').is_some_and(|h| matches!(h.len(), 3 | 6) && h.chars().all(|c| c.is_ascii_hexdigit()));
    if hex || (!color.is_empty() && color.len() <= 20 && color.chars().all(|c| c.is_ascii_alphabetic())) {
        return (color.to_string(), 1.0);
    }
    ("rgb(200,200,255)".to_string(), 0.35)
}

pub(super) fn note_seq_box(open: Option<&SeqOpen>, boxes: &mut [SeqBox], idx: usize) {
    if !matches!(open, Some(SeqOpen::Box)) {
        return;
    }
    if let Some(seq_box) = boxes.last_mut()
        && !seq_box.members.contains(&idx)
    {
        seq_box.members.push(idx);
    }
}

pub(super) fn seq_box_title(rest: &str) -> String {
    let rest = rest.trim();
    if let Some(after) = rest.strip_prefix("rgb(").or_else(|| rest.strip_prefix("rgba("))
        && let Some(end) = after.find(')')
    {
        return after[end + 1..].trim().to_string();
    }
    if let Some((first, title)) = rest.split_once(char::is_whitespace) {
        let title = title.trim();
        if seq_looks_like_color(first) && !title.is_empty() {
            return title.to_string();
        }
    }
    rest.to_string()
}

/// A CSS colour word or hex used as the optional first token of `box <color> Title`.
fn seq_looks_like_color(s: &str) -> bool {
    let s = s.trim();
    if s.len() >= 4 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit()) && matches!(s.len() - 1, 3 | 4 | 6 | 8) {
        return true;
    }
    if s.eq_ignore_ascii_case("transparent") || s.eq_ignore_ascii_case("currentColor") {
        return true;
    }
    // Common CSS colour names (mermaid `box Purple Alice`).
    matches!(
        s.to_ascii_lowercase().as_str(),
        "aliceblue" | "antiquewhite" | "aqua" | "aquamarine" | "azure" | "beige" | "bisque" | "black"
            | "blanchedalmond" | "blue" | "blueviolet" | "brown" | "burlywood" | "cadetblue" | "chartreuse"
            | "chocolate" | "coral" | "cornflowerblue" | "cornsilk" | "crimson" | "cyan" | "darkblue" | "darkcyan"
            | "darkgoldenrod" | "darkgray" | "darkgreen" | "darkgrey" | "darkkhaki" | "darkmagenta" | "darkolivegreen"
            | "darkorange" | "darkorchid" | "darkred" | "darksalmon" | "darkseagreen" | "darkslateblue" | "darkslategray"
            | "darkslategrey" | "darkturquoise" | "darkviolet" | "deeppink" | "deepskyblue" | "dimgray" | "dimgrey"
            | "dodgerblue" | "firebrick" | "floralwhite" | "forestgreen" | "fuchsia" | "gainsboro" | "ghostwhite"
            | "gold" | "goldenrod" | "gray" | "green" | "greenyellow" | "grey" | "honeydew" | "hotpink" | "indianred"
            | "indigo" | "ivory" | "khaki" | "lavender" | "lavenderblush" | "lawngreen" | "lemonchiffon" | "lightblue"
            | "lightcoral" | "lightcyan" | "lightgoldenrodyellow" | "lightgray" | "lightgreen" | "lightgrey"
            | "lightpink" | "lightsalmon" | "lightseagreen" | "lightskyblue" | "lightslategray" | "lightslategrey"
            | "lightsteelblue" | "lightyellow" | "lime" | "limegreen" | "linen" | "magenta" | "maroon"
            | "mediumaquamarine" | "mediumblue" | "mediumorchid" | "mediumpurple" | "mediumseagreen" | "mediumslateblue"
            | "mediumspringgreen" | "mediumturquoise" | "mediumvioletred" | "midnightblue" | "mintcream" | "mistyrose"
            | "moccasin" | "navajowhite" | "navy" | "oldlace" | "olive" | "olivedrab" | "orange" | "orangered"
            | "orchid" | "palegoldenrod" | "palegreen" | "paleturquoise" | "palevioletred" | "papayawhip" | "peachpuff"
            | "peru" | "pink" | "plum" | "powderblue" | "purple" | "rebeccapurple" | "red" | "rosybrown" | "royalblue"
            | "saddlebrown" | "salmon" | "sandybrown" | "seagreen" | "seashell" | "sienna" | "silver" | "skyblue"
            | "slateblue" | "slategray" | "slategrey" | "snow" | "springgreen" | "steelblue" | "tan" | "teal"
            | "thistle" | "tomato" | "turquoise" | "violet" | "wheat" | "white" | "whitesmoke" | "yellow" | "yellowgreen"
    )
}

pub(super) fn seq_actor_token(raw: &str) -> (&str, bool, bool) {
    let token = raw.trim();
    let activate = token.starts_with('+') || token.ends_with('+');
    let deactivate = token.starts_with('-') || token.ends_with('-');
    (token.trim_matches(['+', '-']).trim(), activate, deactivate)
}

pub(super) fn seq_activations(items: &[SeqItem], item_y: &[f32], bottom: f32) -> Vec<(usize, f32, f32, usize)> {
    let mut open: Vec<(usize, f32, usize)> = Vec::new();
    let mut bars = Vec::new();
    let mut depth = vec![0usize; 64];
    let depth_of = |depth: &mut Vec<usize>, who: usize| -> usize {
        if who >= depth.len() {
            depth.resize(who + 1, 0);
        }
        depth[who]
    };
    for (idx, item) in items.iter().enumerate() {
        let y = item_y.get(idx).copied().unwrap_or(bottom);
        let mut turn_on = Vec::new();
        let mut turn_off = Vec::new();
        match item {
            SeqItem::Activate(who) => turn_on.push(*who),
            SeqItem::Deactivate(who) => turn_off.push(*who),
            SeqItem::Message {
                from,
                to,
                activate_from,
                deactivate_from,
                activate_to,
                deactivate_to,
                ..
            } => {
                if *deactivate_from {
                    turn_off.push(*from);
                }
                if *deactivate_to {
                    turn_off.push(*to);
                }
                if *activate_from {
                    turn_on.push(*from);
                }
                if *activate_to {
                    turn_on.push(*to);
                }
            }
            _ => {}
        }
        for who in turn_off {
            if let Some(pos) = open.iter().rposition(|(id, _, _)| *id == who) {
                let (_, start, level) = open.remove(pos);
                bars.push((who, start, y, level));
                if who < depth.len() && depth[who] > 0 {
                    depth[who] -= 1;
                }
            }
        }
        for who in turn_on {
            let level = depth_of(&mut depth, who);
            open.push((who, y, level));
            depth[who] += 1;
        }
    }
    for (who, start, level) in open {
        bars.push((who, start, bottom, level));
    }
    bars
}

pub(super) fn split_alias(rest: &str) -> (&str, Option<&str>) {
    if let Some((id, lbl)) = rest.split_once(" as ") {
        (id.trim(), Some(lbl.trim()))
    } else {
        (rest.trim(), None)
    }
}

pub(super) fn parse_seq_note(
    l: &str,
    participants: &mut Vec<SeqParticipant>,
    part_map: &mut HashMap<String, usize>,
    ensure: &impl Fn(&str, Option<&str>, bool, &mut Vec<SeqParticipant>, &mut HashMap<String, usize>) -> usize,
) -> Option<SeqItem> {
    let rest = l.strip_prefix("Note ").or_else(|| l.strip_prefix("note "))?.trim();
    let (target_part, text) = rest.split_once(':')?;
    let text = text.trim().to_string();
    let target_part = target_part.trim();
    let (pos, who) = if let Some(w) = target_part.strip_prefix("right of ") {
        (SeqNotePos::Right, w.trim())
    } else if let Some(w) = target_part.strip_prefix("left of ") {
        (SeqNotePos::Left, w.trim())
    } else if let Some(w) = target_part.strip_prefix("over ") {
        (SeqNotePos::Over, w.trim())
    } else {
        return None;
    };
    if let Some((a, b)) = who.split_once(',') {
        let from = ensure(a.trim(), None, false, participants, part_map);
        let to = ensure(b.trim(), None, false, participants, part_map);
        Some(SeqItem::Note {
            from,
            to,
            pos,
            text,
            shape: SeqNoteShape::Rect,
            color: None,
        })
    } else {
        let idx = ensure(who, None, false, participants, part_map);
        Some(SeqItem::Note {
            from: idx,
            to: idx,
            pos,
            text,
            shape: SeqNoteShape::Rect,
            color: None,
        })
    }
}

pub(super) fn parse_seq_message(
    l: &str,
    participants: &mut Vec<SeqParticipant>,
    part_map: &mut HashMap<String, usize>,
    ensure: &impl Fn(&str, Option<&str>, bool, &mut Vec<SeqParticipant>, &mut HashMap<String, usize>) -> usize,
) -> Option<SeqItem> {
    let (lhs, label) = l.split_once(':')?;
    let arrows = [
        ("<<-->>", true, false, false),
        ("<<->>", false, false, false),
        ("-->>", true, false, false),
        ("->>", false, false, false),
        ("-->", true, true, false),
        ("->", false, true, false),
        ("--x", true, false, true),
        ("-x", false, false, true),
        ("--)", true, true, false),
        ("-)", false, true, false),
    ];
    for (arrow, dashed, open_arrow, cross_end) in arrows {
        if let Some((from_raw, to_raw)) = lhs.split_once(arrow) {
            let from_raw = from_raw.trim();
            let to_raw = to_raw.trim();
            let circle_from = from_raw.ends_with("()");
            let circle_to = to_raw.starts_with("()");
            let from_raw = from_raw.strip_suffix("()").unwrap_or(from_raw);
            let to_raw = to_raw.strip_prefix("()").unwrap_or(to_raw);
            let (from_id, activate_from, deactivate_from) = seq_actor_token(from_raw);
            let (to_id, activate_to, deactivate_to) = seq_actor_token(to_raw);
            if from_id.is_empty() || to_id.is_empty() {
                return None;
            }
            let from = ensure(from_id, None, false, participants, part_map);
            let to = ensure(to_id, None, false, participants, part_map);
            return Some(SeqItem::Message {
                from,
                to,
                label: label.trim().to_string(),
                dashed,
                open_arrow,
                cross_end,
                bidirectional: arrow.starts_with("<<"),
                circle_from,
                circle_to,
                activate_from,
                deactivate_from,
                activate_to,
                deactivate_to,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mermaid::test_support::*;

    #[test]
    fn sequence_bidirectional_messages_draw_both_arrowheads() {
        let svg = svg_of("sequenceDiagram\nAlice<<->>Bob: Request\nBob<<-->>Alice: Reply\n");
        let messages = tag_with(&svg, r#"data-role="message""#);
        assert_eq!(messages.len(), 2);
        for message in &messages {
            assert!(message.contains("marker-start=") && message.contains("marker-end="));
        }
        assert!(messages[1].contains("stroke-dasharray="));
        assert!(!svg.contains("Alice&lt;&lt;"));
    }

    #[test]
    fn sequence_circle_endpoints_keep_the_original_participants() {
        let svg = svg_of("sequenceDiagram\n  participant Alice\n  participant John\n  Alice->>()John: Hello\n  Alice()->>John: How are you?\n  John()->>()Alice: Great!\n");
        assert_eq!(svg.matches("data-role=\"message-circle\"").count(), 4, "{svg}");
        assert_eq!(svg.matches("data-role=\"message\"").count(), 3, "{svg}");
        assert!(!svg.contains(">()John<") && !svg.contains(">Alice()<") && !svg.contains(">John()<") && !svg.contains(">()Alice<"), "{svg}");
    }

    #[test]
    fn renders_sequence_diagram_svg() {
        let seq = "\
sequenceDiagram
  autonumber
  actor U as ユーザー
  participant API as バックエンドAPI
  U->>API: リクエスト送信
  alt 成功時
    API-->>U: 200 OK
  else エラー時
    API--xU: 500 Error
  end
  Note over U,API: 完了
";
        let Some(MermaidOutput::Svg {
            bytes,
            width_px,
            height_px,
        }) = render_mermaid(seq)
        else {
            panic!("expected svg for sequenceDiagram");
        };
        assert!(width_px > 200 && height_px > 200);
        let svg = std::str::from_utf8(&bytes).unwrap();
        assert!(svg.contains(r#"data-kind="actor""#), "{svg}");
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("ユーザー"));
        assert!(svg.contains("バックエンドAPI"));
        assert!(svg.contains(">リクエスト送信<") && svg.contains(r#"data-role="seq-autonumber">1</text>"#), "{svg}");
        assert!(svg.contains("200 OK"));
        assert!(svg.contains("alt"));
    }

    #[test]
    fn sequence_activation_and_box() {
        let src = "\
sequenceDiagram
  box rgb(200,220,240) 利用者
    actor U as ユーザー
    participant API as API
  end
  U->>+API: 依頼
  API-->>-U: 応答
";
        let svg = svg_of(src);
        assert!(svg.contains("data-shape=\"activation\""), "{svg}");
        assert!(svg.contains("data-shape=\"seq-box\""), "{svg}");
        assert!(svg.contains("利用者"));
        assert!(svg.contains("依頼"));
        assert_eq!(seq_box_title("Purple Alice & John"), "Alice & John");
        assert_eq!(seq_box_title("Another Group"), "Another Group");
        assert_eq!(seq_box_title("rgb(200,220,240) 利用者"), "利用者");
        let nested = svg_of(
            "sequenceDiagram
    box Purple Alice & John
    participant A
    participant J
    end
    box Another Group
    participant B
    participant C
    end
    A->>J: Hello John, how are you?
",
        );
        assert!(nested.contains(">Another Group<"), "{nested}");
        assert!(nested.contains(">Alice &amp; John<") || nested.contains(">Alice & John<"), "{nested}");

        let linked = svg_of(
            "sequenceDiagram
    participant Alice
    link Alice: Dashboard @ https://example.com/dash
    links Alice: {\"Wiki\": \"https://example.com/wiki\"}
    Alice->>Alice: hi
",
        );
        assert!(linked.contains(">Dashboard<") && linked.contains(">Wiki<"), "{linked}");
    }

    #[test]
    fn sequence_rect_create_destroy_title_and_dividers() {
        let svg = svg_of(
            "sequenceDiagram
  title 予約の流れ
  participant Alice
  rect rgba(0, 0, 255, 0.1)
    Alice->>Bob: Hello
    rect rgb(200, 150, 255)
      Bob-->>Alice: Hi
    end
  end
  create participant Carl
  Alice->>Carl: Hi Carl
  par Alice to Bob
    Alice->>Bob: one
  and Alice to Carl
    Alice->>Carl: two
  end
  destroy Carl
  Alice-xCarl: bye
  note over Alice: done
",
        );
        assert!(svg.contains(r#"data-role="diagram-title">予約の流れ</text>"#), "{svg}");
        assert_eq!(svg.matches(r#"data-shape="seq-rect""#).count(), 2);
        assert!(svg.contains(r#"fill="rgb(0,0,255)" fill-opacity="0.10""#), "{svg}");
        assert!(svg.contains(r#"fill="rgb(200,150,255)" fill-opacity="1.00""#));
        // Nested band drawn after (on top of) its parent.
        assert!(svg.find("rgb(0,0,255)").unwrap() < svg.find("rgb(200,150,255)").unwrap());
        // `rect ... end` does not close a fragment: one `par` frame, with an `and` divider.
        assert!(svg.contains(">par<"), "{svg}");
        assert!(svg.contains(">[Alice to Carl]<"));
        // Carl's top box sits on the creating message, below Alice's; Carl has no bottom box.
        let alice_boxes = svg.matches(">Alice</text>").count();
        let carl_boxes = svg.matches(">Carl</text>").count();
        assert_eq!(alice_boxes, 2);
        assert_eq!(carl_boxes, 1, "{svg}");
        assert!(text_y(&svg, "Carl") > text_y(&svg, "Alice") + 60.0);
        assert!(svg.contains(r#"data-shape="seq-destroy""#));
        assert!(svg.contains(">done<"), "lower-case note");
        assert!(roxmltree::Document::parse(&svg).is_ok());

        assert_eq!(seq_rect_paint("rgb(1,2,3)"), ("rgb(1,2,3)".to_string(), 1.0));
        assert_eq!(seq_rect_paint("#abc"), ("#abc".to_string(), 1.0));
        assert_eq!(seq_rect_paint("aqua"), ("aqua".to_string(), 1.0));
        assert_eq!(seq_rect_paint("url(javascript:x)").0, "rgb(200,200,255)");
    }

    #[test]
    fn sequence_participant_types_and_aliases() {
        let (id, label, kind) = seq_declaration(r#"Q@{ "type" : "queue", "alias": "Jobs" }"#);
        assert_eq!((id, label.as_deref()), ("Q", Some("Jobs")));
        assert!(matches!(kind, Some(SeqKind::Queue)));
        // `as` wins over `alias`.
        let (id, label, kind) = seq_declaration(r#"C@{ "type": "control", "alias": "X" } as Ctl"#);
        assert_eq!((id, label.as_deref()), ("C", Some("Ctl")));
        assert!(matches!(kind, Some(SeqKind::Control)));
        assert!(seq_declaration("Plain").2.is_none());

        let svg = svg_of(
            r#"sequenceDiagram
    participant A@{ "type": "database" }
    participant Q@{ "type": "queue", "alias": "Jobs" }
    participant C@{ "type": "control" } as Ctl
    actor E@{ "type": "entity" }
    participant B@{ "type": "boundary" }
    participant L@{ "type": "collections" }
    A->>Q: put
    Q->>C: take
"#,
        );
        for shape in ["database", "queue", "control", "entity", "boundary", "collections"] {
            assert!(svg.contains(&format!(r#"data-shape="seq-{shape}""#)), "{shape}: {svg}");
        }
        assert!(svg.contains(">Jobs<") && svg.contains(">Ctl<"), "{svg}");
        assert!(!svg.contains("@{"), "{svg}");
    }
}
