// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Document structure tree (`TagTree`), reading-order MCID classification, artifact
//! segmentation, and PDF outline generation for built-in Tagged PDF / PDF/UA-1 export.

use std::collections::{HashMap, VecDeque};
use std::num::NonZeroU16;
use std::sync::Arc;

use ibis_doc_model::flow::{Block, FlowDocument, FlowParagraph, FlowRunKind, FlowTable};
use ibis_doc_model::{EMU_PER_POINT, MediaId, Presentation, ShapeKind};
use ibis_office_shell::a11y_canvas::{
    is_shape_decorative, is_title_placeholder, shape_alt_text, shape_display_name, shape_plain_text,
};
use krilla::destination::XyzDestination;
use krilla::geom::Point;
use krilla::outline::{Outline, OutlineNode};
use krilla::tagging::{
    ArtifactType, ContentTag, Identifier, Node, SpanTag, TableHeaderScope, Tag, TagGroup,
    TagKind, TagTree,
};

use crate::docx::flow_layout::{Item as FlowItem, pages as layout_pages};
use crate::render::shape_view::Resources;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SlotId(usize);

#[derive(Clone, Debug)]
pub enum RecordTagTarget {
    Slot(SlotId, ContentTag<'static>),
    Artifact(ArtifactType),
}

#[derive(Clone, Debug)]
struct HitRegion {
    rect: (f32, f32, f32, f32),
    slot: SlotId,
    /// Smaller priority value wins when areas are similar (`0` = text line, `1` = cell/box).
    priority: u8,
}

#[derive(Clone, Debug)]
struct ArtifactRegion {
    rect: (f32, f32, f32, f32),
    kind: ArtifactType,
}

#[derive(Clone, Debug)]
struct PlannedOutline {
    level: u8,
    text: String,
    page_index: usize,
    x_pt: f32,
    y_pt: f32,
}

struct TagSlot {
    tag: TagKind,
    child_slots: Vec<SlotId>,
    leaves: Vec<Node>,
}

#[derive(Default)]
struct PageRegions {
    text_regions: Vec<HitRegion>,
    figure_regions: Vec<HitRegion>,
    artifact_regions: Vec<ArtifactRegion>,
}

/// Logical tag tree, per-page geometric slot table, and bookmark plan for one PDF/UA-1 export.
pub struct DocumentTagPlan {
    pub title: String,
    pub lang: String,
    slots: Vec<TagSlot>,
    root_slots: Vec<SlotId>,
    pages: HashMap<usize, PageRegions>,
    page_part_slots: HashMap<usize, SlotId>,
    page_fallback_slots: HashMap<usize, SlotId>,
    outlines: Vec<PlannedOutline>,
}

impl DocumentTagPlan {
    /// Build a semantic tag hierarchy and geometric hit-test map for the exported pages.
    pub fn build(
        presentation: &Presentation,
        resources: &Resources,
        numbers: &[usize],
        fallback_title: &str,
    ) -> Self {
        let mut plan = Self {
            title: resolve_document_title(presentation, fallback_title),
            lang: detect_document_lang(presentation),
            slots: Vec::new(),
            root_slots: Vec::new(),
            pages: HashMap::new(),
            page_part_slots: HashMap::new(),
            page_fallback_slots: HashMap::new(),
            outlines: Vec::new(),
        };

        if let Some(doc) = &presentation.flow {
            plan.populate_flow_document(doc, resources, numbers);
        } else if presentation.workbook.is_some() {
            plan.populate_workbook(presentation, numbers);
        } else {
            plan.populate_presentation(presentation, numbers);
        }

        plan
    }

    fn alloc_root_slot(&mut self, tag: impl Into<TagKind>) -> SlotId {
        let id = SlotId(self.slots.len());
        self.slots.push(TagSlot {
            tag: tag.into(),
            child_slots: Vec::new(),
            leaves: Vec::new(),
        });
        self.root_slots.push(id);
        id
    }

    fn alloc_child_slot(&mut self, parent: SlotId, tag: impl Into<TagKind>) -> SlotId {
        let id = SlotId(self.slots.len());
        self.slots.push(TagSlot {
            tag: tag.into(),
            child_slots: Vec::new(),
            leaves: Vec::new(),
        });
        self.slots[parent.0].child_slots.push(id);
        id
    }

    fn page_fallback_p(&mut self, page_index: usize) -> SlotId {
        if let Some(&slot) = self.page_fallback_slots.get(&page_index) {
            return slot;
        }
        let part = if let Some(&existing) = self.page_part_slots.get(&page_index) {
            existing
        } else {
            let p = self.alloc_root_slot(Tag::Part);
            self.page_part_slots.insert(page_index, p);
            p
        };
        let p_slot = self.alloc_child_slot(part, Tag::P);
        self.page_fallback_slots.insert(page_index, p_slot);
        p_slot
    }

    /// Classify a painted glyph run (`rect_pt` in top-left page points) into an MCID slot or artifact.
    pub fn classify_glyph(&mut self, page_index: usize, rect_pt: (f32, f32, f32, f32)) -> RecordTagTarget {
        let (cx, cy) = rect_center(rect_pt);
        if let Some(page) = self.pages.get(&page_index) {
            if let Some(art) = find_artifact(&page.artifact_regions, cx, cy, 1.0) {
                return RecordTagTarget::Artifact(art);
            }
            if let Some(slot) = find_best_hit(&page.text_regions, cx, cy, 2.5) {
                return RecordTagTarget::Slot(slot, ContentTag::Span(SpanTag::empty()));
            }
            if let Some(slot) = find_best_hit(&page.figure_regions, cx, cy, 2.5) {
                return RecordTagTarget::Slot(slot, ContentTag::Span(SpanTag::empty()));
            }
        }
        let slot = self.page_fallback_p(page_index);
        RecordTagTarget::Slot(slot, ContentTag::Span(SpanTag::empty()))
    }

    /// Classify a painted raster/vector image (`rect_pt` in top-left page points) into a `Figure` slot or artifact.
    pub fn classify_image(&mut self, page_index: usize, rect_pt: (f32, f32, f32, f32)) -> RecordTagTarget {
        let (cx, cy) = rect_center(rect_pt);
        if let Some(page) = self.pages.get(&page_index) {
            if let Some(art) = find_artifact(&page.artifact_regions, cx, cy, 1.0) {
                return RecordTagTarget::Artifact(art);
            }
            if let Some(slot) = find_best_overlapping_hit(&page.figure_regions, rect_pt, 4.0) {
                return RecordTagTarget::Slot(slot, ContentTag::Other);
            }
        }
        RecordTagTarget::Artifact(ArtifactType::Layout)
    }

    /// Attach a content MCID `Identifier` (returned by `Surface::start_tagged`) to its assigned slot.
    pub fn record_mcid(&mut self, slot: SlotId, id: Identifier) {
        if let Some(entry) = self.slots.get_mut(slot.0) {
            entry.leaves.push(Node::Leaf(id));
        }
    }

    /// Wrap a tagged link annotation `Identifier` inside a `<Link>` tag group attached to its enclosing slot.
    pub fn record_link_annotation(
        &mut self,
        page_index: usize,
        rect_pt: (f32, f32, f32, f32),
        id: Identifier,
    ) {
        let (cx, cy) = rect_center(rect_pt);
        let target_slot = self
            .pages
            .get(&page_index)
            .and_then(|page| find_best_hit(&page.text_regions, cx, cy, 4.0))
            .unwrap_or_else(|| self.page_fallback_p(page_index));
        let link_group = TagGroup::with_children(Tag::Link, vec![Node::Leaf(id)]);
        self.slots[target_slot.0].leaves.push(Node::Group(link_group));
    }

    /// Materialize the pruned `krilla::tagging::TagTree` and optional bookmark `Outline`.
    pub fn finish(self, page_count: usize) -> (TagTree, Option<Outline>) {
        let mut slots = self.slots;
        let mut root_children = Vec::new();
        for root_id in self.root_slots {
            if let Some(node) = materialize_slot(root_id, &mut slots) {
                root_children.push(node);
            }
        }

        let mut tree = TagTree::from(root_children).with_lang(Some(self.lang.clone()));
        if tree.children.is_empty() {
            // Keep TagTree valid even for completely blank documents.
            let _ = &mut tree;
        }

        let valid_outlines: Vec<PlannedOutline> = self
            .outlines
            .into_iter()
            .filter(|o| o.page_index < page_count && !o.text.trim().is_empty())
            .collect();
        let outline = build_outline(&valid_outlines);
        (tree, outline)
    }

    fn populate_flow_document(
        &mut self,
        doc: &Arc<FlowDocument>,
        resources: &Resources,
        numbers: &[usize],
    ) {
        let mut para_slots: HashMap<u32, SlotId> = HashMap::new();
        let mut cell_slots: HashMap<(u32, u32, u32), SlotId> = HashMap::new();
        let mut figure_queues: HashMap<MediaId, VecDeque<SlotId>> = HashMap::new();
        let mut decorative_media: Vec<MediaId> = Vec::new();
        let mut heading_entries: Vec<(u32, u8, String)> = Vec::new();

        for block in &doc.body {
            match block {
                Block::Paragraph(p) => {
                    self.collect_flow_paragraph(
                        None,
                        p,
                        &mut para_slots,
                        &mut figure_queues,
                        &mut decorative_media,
                        &mut heading_entries,
                    );
                }
                Block::Table(tbl) => {
                    self.collect_flow_table(
                        None,
                        tbl,
                        &mut para_slots,
                        &mut cell_slots,
                        &mut figure_queues,
                        &mut decorative_media,
                        &mut heading_entries,
                    );
                }
            }
        }

        let pagination = layout_pages(doc, resources);
        let mut heading_pos: HashMap<u32, (usize, f32, f32)> = HashMap::new();

        for (out_page_idx, &number) in numbers.iter().enumerate() {
            let Some(page) = pagination.pages.get(number.saturating_sub(1)) else {
                continue;
            };
            let mut entry = PageRegions::default();
            let body_count = page.body_items_count().min(page.items.len());

            for item in &page.items[..body_count] {
                match item {
                    FlowItem::Line {
                        para,
                        x,
                        y,
                        h,
                        stops,
                        avail,
                        pad,
                        list_tab,
                        ..
                    } => {
                        heading_pos
                            .entry(*para)
                            .or_insert((out_page_idx, *x, (*y - pad.0).max(0.0)));
                        let Some(&slot) = para_slots.get(para) else {
                            continue;
                        };
                        let text_w = stops
                            .last()
                            .map(|(_, w)| *w)
                            .unwrap_or(0.0)
                            .max(*avail)
                            .max(12.0);
                        let left_pad = if list_tab.is_some() { 36.0 } else { 4.0 };
                        entry.text_regions.push(HitRegion {
                            rect: (
                                (x - left_pad).max(0.0),
                                (y - 1.0).max(0.0),
                                text_w + left_pad + 6.0,
                                (*h + 2.0).max(6.0),
                            ),
                            slot,
                            priority: 0,
                        });
                    }
                    FlowItem::Cell {
                        table,
                        row,
                        col,
                        x,
                        y,
                        w,
                        h,
                        ..
                    } => {
                        if let Some(&slot) = cell_slots.get(&(*table, *row, *col)) {
                            entry.text_regions.push(HitRegion {
                                rect: (*x, *y, *w, *h),
                                slot,
                                priority: 1,
                            });
                        }
                    }
                    FlowItem::Picture { media, x, y, w, h } => {
                        let rect = (*x - 1.0, *y - 1.0, *w + 2.0, *h + 2.0);
                        let queued = figure_queues.get_mut(media).and_then(VecDeque::pop_front);
                        if let Some(slot) = queued {
                            entry.figure_regions.push(HitRegion {
                                rect,
                                slot,
                                priority: 0,
                            });
                        } else if decorative_media.contains(media) {
                            entry.artifact_regions.push(ArtifactRegion {
                                rect,
                                kind: ArtifactType::Layout,
                            });
                        } else {
                            let fig_slot = self.alloc_root_slot(Tag::Figure(Some("Figure".to_owned())));
                            entry.figure_regions.push(HitRegion {
                                rect,
                                slot: fig_slot,
                                priority: 1,
                            });
                        }
                    }
                    _ => {}
                }
            }

            for item in &page.items[body_count..] {
                if let Some(rect) = flow_item_bounds(item) {
                    let cy = rect.1 + rect.3 * 0.5;
                    let kind = if cy < page.height * 0.5 {
                        ArtifactType::Header
                    } else {
                        ArtifactType::Footer
                    };
                    entry.artifact_regions.push(ArtifactRegion { rect, kind });
                }
            }
            self.pages.insert(out_page_idx, entry);
        }

        for (para_id, level, text) in heading_entries {
            if let Some(&(page_index, x_pt, y_pt)) = heading_pos.get(&para_id) {
                self.outlines.push(PlannedOutline {
                    level,
                    text,
                    page_index,
                    x_pt,
                    y_pt,
                });
            }
        }
    }

    fn collect_flow_paragraph(
        &mut self,
        parent: Option<SlotId>,
        p: &FlowParagraph,
        para_slots: &mut HashMap<u32, SlotId>,
        figure_queues: &mut HashMap<MediaId, VecDeque<SlotId>>,
        decorative_media: &mut Vec<MediaId>,
        heading_entries: &mut Vec<(u32, u8, String)>,
    ) {
        let plain = p.text();
        let trimmed = plain.trim();
        let tag: TagKind = if let Some(level) = heading_level_for_style(p.style.as_deref()) {
            let title = if trimmed.is_empty() {
                format!("Heading {level}")
            } else {
                heading_entries.push((p.id, level, trimmed.to_owned()));
                trimmed.to_owned()
            };
            let nz = NonZeroU16::new(u16::from(level)).unwrap_or(NonZeroU16::MIN);
            Tag::Hn(nz, Some(title)).into()
        } else {
            Tag::P.into()
        };

        let slot = match parent {
            Some(pid) => self.alloc_child_slot(pid, tag),
            None => self.alloc_root_slot(tag),
        };
        para_slots.insert(p.id, slot);

        for run in &p.runs {
            if let FlowRunKind::Picture { media, look, .. } = &run.kind {
                if look.decorative {
                    decorative_media.push(*media);
                } else {
                    let alt = first_non_empty(&[&look.alt_text.description, &look.alt_text.title])
                        .unwrap_or("Figure")
                        .to_owned();
                    let fig_slot = match parent {
                        Some(pid) => self.alloc_child_slot(pid, Tag::Figure(Some(alt))),
                        None => self.alloc_root_slot(Tag::Figure(Some(alt))),
                    };
                    figure_queues.entry(*media).or_default().push_back(fig_slot);
                }
            }
        }
    }

    fn collect_flow_table(
        &mut self,
        parent: Option<SlotId>,
        tbl: &FlowTable,
        para_slots: &mut HashMap<u32, SlotId>,
        cell_slots: &mut HashMap<(u32, u32, u32), SlotId>,
        figure_queues: &mut HashMap<MediaId, VecDeque<SlotId>>,
        decorative_media: &mut Vec<MediaId>,
        heading_entries: &mut Vec<(u32, u8, String)>,
    ) {
        let table_slot = match parent {
            Some(pid) => self.alloc_child_slot(pid, Tag::Table),
            None => self.alloc_root_slot(Tag::Table),
        };

        for (r_idx, row) in tbl.rows.iter().enumerate() {
            let tr_slot = self.alloc_child_slot(table_slot, Tag::TR);
            let is_header_row = row.header || r_idx == 0;
            let mut col_cursor = 0u32;
            for cell in &row.cells {
                let cell_tag: TagKind = if is_header_row {
                    Tag::TH(TableHeaderScope::Column).into()
                } else {
                    Tag::TD.into()
                };
                let cell_slot = self.alloc_child_slot(tr_slot, cell_tag);
                cell_slots.insert((tbl.id, r_idx as u32, col_cursor), cell_slot);
                col_cursor += cell.span.max(1);

                for inner in &cell.blocks {
                    match inner {
                        Block::Paragraph(p) => {
                            self.collect_flow_paragraph(
                                Some(cell_slot),
                                p,
                                para_slots,
                                figure_queues,
                                decorative_media,
                                heading_entries,
                            );
                        }
                        Block::Table(nested) => {
                            self.collect_flow_table(
                                Some(cell_slot),
                                nested,
                                para_slots,
                                cell_slots,
                                figure_queues,
                                decorative_media,
                                heading_entries,
                            );
                        }
                    }
                }
            }
        }
    }

    fn populate_workbook(&mut self, presentation: &Presentation, numbers: &[usize]) {
        if let Some(&first_num) = numbers.first()
            && let Some(slide) = presentation.slides.get(first_num.saturating_sub(1))
        {
            let name = slide
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Sheet 1")
                .to_owned();
            self.outlines.push(PlannedOutline {
                level: 1,
                text: name,
                page_index: 0,
                x_pt: 0.0,
                y_pt: 0.0,
            });
        }
    }

    fn populate_presentation(&mut self, presentation: &Presentation, numbers: &[usize]) {
        let emu_per_pt = EMU_PER_POINT as f32;
        for (out_page_idx, &number) in numbers.iter().enumerate() {
            let Some(slide) = presentation.slides.get(number.saturating_sub(1)) else {
                continue;
            };
            let part = self.alloc_root_slot(Tag::Part);
            self.page_part_slots.insert(out_page_idx, part);
            let mut page_entry = PageRegions::default();
            let mut slide_title: Option<(String, f32, f32)> = None;

            for shape in &slide.shapes {
                let rect = (
                    shape.frame.x as f32 / emu_per_pt,
                    shape.frame.y as f32 / emu_per_pt,
                    (shape.frame.width as f32 / emu_per_pt).max(1.0),
                    (shape.frame.height as f32 / emu_per_pt).max(1.0),
                );
                if is_shape_decorative(slide, shape) {
                    page_entry.artifact_regions.push(ArtifactRegion {
                        rect,
                        kind: ArtifactType::Layout,
                    });
                    continue;
                }

                let text = shape_plain_text(shape);
                let trimmed = text.trim();

                if is_title_placeholder(slide, shape) && !trimmed.is_empty() {
                    let h1 = Tag::Hn(NonZeroU16::MIN, Some(trimmed.to_owned()));
                    let slot = self.alloc_child_slot(part, h1);
                    page_entry.text_regions.push(HitRegion {
                        rect,
                        slot,
                        priority: 0,
                    });
                    if slide_title.is_none() {
                        slide_title = Some((trimmed.to_owned(), rect.0, rect.1));
                    }
                    continue;
                }

                match &shape.kind {
                    ShapeKind::Table(table) => {
                        let table_slot = self.alloc_child_slot(part, Tag::Table);
                        let col_total: f32 = table
                            .columns
                            .iter()
                            .map(|c| (*c as f32 / emu_per_pt).max(1.0))
                            .sum::<f32>()
                            .max(1.0);
                        let row_total: f32 = table
                            .rows
                            .iter()
                            .map(|r| (r.height as f32 / emu_per_pt).max(1.0))
                            .sum::<f32>()
                            .max(1.0);
                        let mut cur_y = rect.1;
                        for (r_idx, row) in table.rows.iter().enumerate() {
                            let row_h = (row.height as f32 / emu_per_pt).max(1.0) * (rect.3 / row_total);
                            let tr_slot = self.alloc_child_slot(table_slot, Tag::TR);
                            let mut cur_x = rect.0;
                            let mut col_idx = 0usize;
                            for cell in &row.cells {
                                let span = (cell.column_span.max(1) as usize).max(1);
                                let raw_w: f32 = (0..span)
                                    .filter_map(|offset| table.columns.get(col_idx + offset))
                                    .map(|c| (*c as f32 / emu_per_pt).max(1.0))
                                    .sum();
                                let cell_w = raw_w.max(1.0) * (rect.2 / col_total);
                                col_idx += span;
                                let tag: TagKind = if r_idx == 0 && table.style_options.first_row {
                                    Tag::TH(TableHeaderScope::Column).into()
                                } else {
                                    Tag::TD.into()
                                };
                                let cell_slot = self.alloc_child_slot(tr_slot, tag);
                                page_entry.text_regions.push(HitRegion {
                                    rect: (cur_x, cur_y, cell_w, row_h),
                                    slot: cell_slot,
                                    priority: 0,
                                });
                                cur_x += cell_w;
                            }
                            cur_y += row_h;
                        }
                    }
                    ShapeKind::Picture(_) | ShapeKind::Chart(_) => {
                        let alt = shape_alt_text(slide, shape)
                            .or_else(|| {
                                let name = shape_display_name(slide, shape);
                                (!name.trim().is_empty()).then_some(name)
                            })
                            .unwrap_or_else(|| "Figure".to_owned());
                        let fig_slot = self.alloc_child_slot(part, Tag::Figure(Some(alt)));
                        page_entry.figure_regions.push(HitRegion {
                            rect,
                            slot: fig_slot,
                            priority: 0,
                        });
                        if !trimmed.is_empty() {
                            page_entry.text_regions.push(HitRegion {
                                rect,
                                slot: fig_slot,
                                priority: 1,
                            });
                        }
                    }
                    _ => {
                        if !trimmed.is_empty() {
                            let p_slot = self.alloc_child_slot(part, Tag::P);
                            page_entry.text_regions.push(HitRegion {
                                rect,
                                slot: p_slot,
                                priority: 0,
                            });
                        }
                    }
                }
            }
            self.pages.insert(out_page_idx, page_entry);

            if let Some((text, x_pt, y_pt)) = slide_title {
                self.outlines.push(PlannedOutline {
                    level: 1,
                    text,
                    page_index: out_page_idx,
                    x_pt,
                    y_pt,
                });
            } else {
                let fallback_slide_name = slide
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| format!("Slide {number}"));
                self.outlines.push(PlannedOutline {
                    level: 1,
                    text: fallback_slide_name,
                    page_index: out_page_idx,
                    x_pt: 0.0,
                    y_pt: 0.0,
                });
            }
        }
    }
}

fn materialize_slot(slot_id: SlotId, slots: &mut [TagSlot]) -> Option<Node> {
    let child_ids = std::mem::take(&mut slots[slot_id.0].child_slots);
    let mut leaves = std::mem::take(&mut slots[slot_id.0].leaves);

    let mut children = Vec::with_capacity(child_ids.len() + leaves.len());
    for cid in child_ids {
        if let Some(child_node) = materialize_slot(cid, slots) {
            children.push(child_node);
        }
    }
    children.append(&mut leaves);

    if children.is_empty() {
        return None;
    }

    let tag = slots[slot_id.0].tag.clone();
    Some(Node::Group(TagGroup::with_children(tag, children)))
}

fn build_outline(entries: &[PlannedOutline]) -> Option<Outline> {
    if entries.is_empty() {
        return None;
    }
    let mut roots: Vec<OutlineNode> = Vec::new();
    let mut stack: Vec<(u8, OutlineNode)> = Vec::new();

    for item in entries {
        let dest = XyzDestination::new(item.page_index, Point::from_xy(item.x_pt, item.y_pt));
        let node = OutlineNode::new(item.text.clone(), dest).with_open(true);
        while let Some(&(top_level, _)) = stack.last() {
            if top_level < item.level {
                break;
            }
            let (_, completed) = stack.pop().expect("non-empty stack");
            if let Some((_, parent)) = stack.last_mut() {
                parent.push_child(completed);
            } else {
                roots.push(completed);
            }
        }
        stack.push((item.level, node));
    }

    while let Some((_, completed)) = stack.pop() {
        if let Some((_, parent)) = stack.last_mut() {
            parent.push_child(completed);
        } else {
            roots.push(completed);
        }
    }

    let mut outline = Outline::new();
    for root in roots {
        outline.push_child(root);
    }
    Some(outline)
}

fn resolve_document_title(presentation: &Presentation, fallback_title: &str) -> String {
    if let Some(doc) = &presentation.flow {
        if let Some(t) = doc.properties.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return t.to_owned();
        }
        for block in &doc.body {
            if let Block::Paragraph(p) = block {
                if heading_level_for_style(p.style.as_deref()).is_some() {
                    let t = p.text();
                    if !t.trim().is_empty() {
                        return t.trim().to_owned();
                    }
                }
            }
        }
    }
    if let Some(wb) = &presentation.workbook
        && let Some(t) = wb.properties.title.as_deref().map(str::trim).filter(|s| !s.is_empty())
    {
        return t.to_owned();
    }
    for slide in &presentation.slides {
        for shape in &slide.shapes {
            if is_title_placeholder(slide, shape) {
                let text = shape_plain_text(shape);
                if !text.trim().is_empty() {
                    return text.trim().to_owned();
                }
            }
        }
    }
    let trimmed = fallback_title.trim();
    if !trimmed.is_empty() {
        trimmed.to_owned()
    } else {
        "Document".to_owned()
    }
}

fn detect_document_lang(_presentation: &Presentation) -> String {
    "ja-JP".to_owned()
}

pub(crate) fn heading_level_for_style(style: Option<&str>) -> Option<u8> {
    let s = style?.trim();
    let lower = s.to_ascii_lowercase();
    if lower == "title" || lower == "タイトル" {
        return Some(1);
    }
    if let Some(rest) = lower.strip_prefix("heading") {
        let digits = rest.trim_start_matches([' ', '-', '_']);
        if let Ok(lvl) = digits.parse::<u8>()
            && (1..=6).contains(&lvl)
        {
            return Some(lvl);
        }
    }
    if let Some(rest) = s.strip_prefix("見出し") {
        let digits = rest.trim();
        if let Ok(lvl) = digits.parse::<u8>()
            && (1..=6).contains(&lvl)
        {
            return Some(lvl);
        }
    }
    None
}

fn flow_item_bounds(item: &FlowItem) -> Option<(f32, f32, f32, f32)> {
    match item {
        FlowItem::Text { x, y, offsets, size, .. } => {
            let w = offsets.last().copied().unwrap_or(120.0).max(16.0);
            Some((*x - 2.0, *y - *size - 2.0, w + 16.0, *size * 1.5 + 4.0))
        }
        FlowItem::Turned { x, y, font: _, size, .. } | FlowItem::Scaled { x, y, size, .. } => {
            Some((*x - 2.0, *y - *size - 2.0, *size * 2.0 + 6.0, *size * 1.5 + 4.0))
        }
        FlowItem::Line { x, y, h, stops, avail, pad, .. } => {
            let w = stops.last().map(|(_, w)| *w).unwrap_or(0.0).max(*avail).max(16.0);
            Some((*x - 2.0, *y - pad.0 - 1.0, w + 4.0, *h + pad.0 + pad.1 + 2.0))
        }
        FlowItem::Picture { x, y, w, h, .. } | FlowItem::Shape { x, y, w, h, .. } => {
            Some((*x - 1.0, *y - 1.0, *w + 2.0, *h + 2.0))
        }
        FlowItem::Stroke { x, y, x2, y2, w, .. } => {
            let min_x = x.min(*x2) - w;
            let min_y = y.min(*y2) - w;
            let max_x = x.max(*x2) + w;
            let max_y = y.max(*y2) + w;
            Some((min_x, min_y, (max_x - min_x).max(1.0), (max_y - min_y).max(1.0)))
        }
        _ => None,
    }
}

fn first_non_empty<'a>(candidates: &[&'a str]) -> Option<&'a str> {
    candidates.iter().map(|s| s.trim()).find(|s| !s.is_empty())
}

fn rect_center(rect: (f32, f32, f32, f32)) -> (f32, f32) {
    (rect.0 + rect.2 * 0.5, rect.1 + rect.3 * 0.5)
}

fn contains_with_pad(rect: (f32, f32, f32, f32), x: f32, y: f32, pad: f32) -> bool {
    x >= rect.0 - pad
        && x <= rect.0 + rect.2 + pad
        && y >= rect.1 - pad
        && y <= rect.1 + rect.3 + pad
}

fn find_artifact(regions: &[ArtifactRegion], x: f32, y: f32, pad: f32) -> Option<ArtifactType> {
    regions
        .iter()
        .find(|r| contains_with_pad(r.rect, x, y, pad))
        .map(|r| r.kind)
}

fn find_best_hit(regions: &[HitRegion], x: f32, y: f32, pad: f32) -> Option<SlotId> {
    regions
        .iter()
        .filter(|r| contains_with_pad(r.rect, x, y, pad))
        .min_by(|a, b| {
            let strict_a = contains_with_pad(a.rect, x, y, 0.0);
            let strict_b = contains_with_pad(b.rect, x, y, 0.0);
            let area_a = a.rect.2.max(1.0) * a.rect.3.max(1.0);
            let area_b = b.rect.2.max(1.0) * b.rect.3.max(1.0);
            let (acx, acy) = rect_center(a.rect);
            let (bcx, bcy) = rect_center(b.rect);
            let dist_a = (y - acy) * (y - acy) * 4.0 + (x - acx) * (x - acx);
            let dist_b = (y - bcy) * (y - bcy) * 4.0 + (x - bcx) * (x - bcx);
            strict_b
                .cmp(&strict_a)
                .then_with(|| a.priority.cmp(&b.priority))
                .then_with(|| {
                    if (area_a - area_b).abs() > area_a.min(area_b) * 0.25 {
                        area_a.total_cmp(&area_b)
                    } else {
                        dist_a.total_cmp(&dist_b)
                    }
                })
                .then_with(|| dist_a.total_cmp(&dist_b))
        })
        .map(|r| r.slot)
}

fn overlap_area(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32), pad: f32) -> f32 {
    let ix0 = (a.0 - pad).max(b.0 - pad);
    let iy0 = (a.1 - pad).max(b.1 - pad);
    let ix1 = (a.0 + a.2 + pad).min(b.0 + b.2 + pad);
    let iy1 = (a.1 + a.3 + pad).min(b.1 + b.3 + pad);
    (ix1 - ix0).max(0.0) * (iy1 - iy0).max(0.0)
}

fn find_best_overlapping_hit(
    regions: &[HitRegion],
    rect: (f32, f32, f32, f32),
    pad: f32,
) -> Option<SlotId> {
    regions
        .iter()
        .filter_map(|r| {
            let overlap = overlap_area(r.rect, rect, pad);
            (overlap > 0.0).then_some((r, overlap))
        })
        .max_by(|(a, oa), (b, ob)| oa.total_cmp(ob).then_with(|| b.priority.cmp(&a.priority)))
        .map(|(r, _)| r.slot)
}
