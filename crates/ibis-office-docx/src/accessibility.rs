// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Document accessibility checking (DOCX-ACCESS-001..006, #417):
//! powered by the single shared rule engine in `ibis_formats::accessibility`.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use crate::shell::palette::rgb;
use ibis_doc_model::flow_command::{self, FlowCommand, RunChange, TableEdit};
use ibis_doc_model::{Block, FlowDocument, FlowPos, FlowRunKind, Rgb, ShapeKind};
pub(crate) use ibis_formats::accessibility::{
    AccessibilityRuleId, AccessibilitySeverity as IssueCategory, IssueLocation,
    REQUIRED_NON_TEXT_CONTRAST, contrast_ratio, fix_contrast_flow_theme, fix_contrast_rgb,
    fix_contrast_theme_ref, required_text_contrast,
};
use crate::shell::accessibility_panel::{
    self, AccessibilityCardAction, AccessibilityIssueCard, AccessibilityPanelConfig,
    MAX_ACCESSIBILITY_CARDS, fix_type_for_rule,
};
pub(crate) use crate::shell::accessibility_panel::IssueFixType;
use crate::shell::{chrome::SidebarPanel, editor::BaseEditor};
use crate::ext::*;

#[derive(Clone, Debug)]
pub(crate) struct AccessibilityIssue {
    pub(crate) rule: AccessibilityRuleId,
    pub(crate) at: FlowPos,
    pub(crate) category: IssueCategory,
    pub(crate) title: String,
    pub(crate) description: String,
    pub(crate) target_name: String,
    pub(crate) fix_type: IssueFixType,
}

/// Scan document for accessibility issues via the single shared `ibis_formats::accessibility` engine (#417 L4).
pub(crate) fn check_document_accessibility(doc: &FlowDocument) -> Vec<AccessibilityIssue> {
    check_document_accessibility_report(doc).0
}

pub(crate) fn check_document_accessibility_report(doc: &FlowDocument) -> (Vec<AccessibilityIssue>, bool) {
    let report = ibis_formats::accessibility::check_docx_accessibility(doc);
    let truncated = report.truncated;
    let issues = report
        .issues
        .into_iter()
        .map(|i| {
            let at = match i.location {
                IssueLocation::Docx { pos, .. } => pos,
                _ => FlowPos::new(0, 0),
            };
            AccessibilityIssue {
                rule: i.rule,
                at,
                category: i.severity,
                title: crate::shell::i18n::text(i.rule.title_key()).to_string(),
                description: crate::shell::i18n::text(i.rule.desc_key()).to_string(),
                target_name: crate::shell::i18n::localize_accessibility_target(&i.target_name),
                fix_type: fix_type_for_rule(i.rule),
            }
        })
        .collect();
    (issues, truncated)
}

#[ibis_office_macros::editor_ext(Accessibility)]
impl BaseEditor {
    /// Open Accessibility Checker pane.
    pub fn open_accessibility_panel(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.doc_state_mut() {
            s.tab_edit = None;
        }
        if let Some(state) = self.doc_state_mut() {
            state.accessibility_panel = true;
            state.accessibility_selected = None;
            state.accessibility_cache = None;
            state.selection_pane = false;
            state.picture_edit = None;
            state.table_size = None;
            state.font_edit = None;
            state.color_edit = None;
            state.paragraph_edit = None;
            state.style_edit = None;
            state.link = None;
            state.find = None;
            state.comments = None;
        }
        self.sidebar_open = true;
        self.promote_right_pane("accessibility_panel");
        cx.notify();
    }

    /// Close DOCX Accessibility Checker sidebar panel (#608).
    pub fn close_docx_accessibility_panel(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = self.doc_state_mut() {
            state.accessibility_panel = false;
            state.accessibility_selected = None;
            state.accessibility_cache = None;
        }
        cx.notify();
    }

    /// Whether the DOCX Accessibility Checker sidebar panel is open.
    pub fn is_accessibility_panel_open(&self) -> bool {
        self.doc_state().is_some_and(|s| s.accessibility_panel)
    }

    /// Returns current accessibility issues in the document.
    #[allow(dead_code)]
    pub(crate) fn accessibility_issues(&self) -> Vec<AccessibilityIssue> {
        let Some(flow) = self.flow() else { return Vec::new() };
        check_document_accessibility(flow)
    }

    /// Jump to accessibility issue location, expanding collapsed headings and entering header/footer editing if needed (#417 T18).
    pub fn jump_to_accessibility_issue(&mut self, at: FlowPos, cx: &mut Context<Self>) {
        self.jump_to_accessibility_issue_at(at, None, cx);
    }

    pub(crate) fn jump_to_accessibility_issue_at(
        &mut self,
        at: FlowPos,
        selected_idx: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.doc_state_mut()
            && let Some(idx) = selected_idx
        {
            state.accessibility_selected = Some(idx);
        }
        // Document-level metadata issues (para == 0) jump to the start of the document.
        let target = if at.para == 0 {
            self.flow()
                .and_then(|doc| {
                    doc.body.iter().find_map(|b| match b {
                        Block::Paragraph(p) => Some(FlowPos::new(p.id, 0)),
                        Block::Table(t) => t
                            .rows
                            .iter()
                            .flat_map(|r| &r.cells)
                            .flat_map(|c| &c.blocks)
                            .find_map(|cb| match cb {
                                Block::Paragraph(p) => Some(FlowPos::new(p.id, 0)),
                                _ => None,
                            }),
                    })
                })
                .unwrap_or(at)
        } else {
            at
        };

        // Expand any enclosing collapsed heading ancestor so hidden paragraphs become visible before jumping (T18).
        let to_expand: Vec<u32> = self
            .flow()
            .map(|doc| {
                let Some(target_idx) = doc.body.iter().position(|b| match b {
                    Block::Paragraph(p) => p.id == target.para,
                    Block::Table(t) => t.id == target.para || table_contains_para(t, target.para),
                }) else {
                    return Vec::new();
                };
                let mut parents = Vec::new();
                let mut min_level = usize::MAX;
                for i in (0..target_idx).rev() {
                    if let Block::Paragraph(p) = &doc.body[i]
                        && let Some(lvl) = ibis_doc_model::flow_command::heading_level(&doc.styles, p)
                        && (lvl as usize) < min_level
                    {
                        min_level = lvl as usize;
                        parents.push(p.id);
                    }
                }
                parents
            })
            .unwrap_or_default();
        for hid in to_expand {
            if self.heading_collapsed(hid) {
                self.set_heading_collapsed(hid, false, cx);
            }
            if self.resources.collapsed_headings.contains(&hid) {
                std::sync::Arc::make_mut(&mut self.resources.collapsed_headings).remove(&hid);
            }
        }

        // Move caret (automatically enters header/footer editing when target is in a header/footer part) and scroll into view.
        self.set_caret(target, false, cx);
        let para_len = self
            .flow()
            .and_then(|doc| ibis_doc_model::flow_command::paragraph(doc, target.para))
            .map(|p| p.len());
        if let Some(state) = self.doc_state_mut() {
            state.anchor = Some(target);
            let end_offset = match para_len {
                Some(len) => (target.offset + 1).min(len),
                None => target.offset + 1,
            };
            state.caret = Some(FlowPos::new(target.para, end_offset));
        }
        self.scroll_to_caret(cx);
        cx.notify();
    }

    /// Enable the repeating header row (`w:tblHeader`) on the table at `at` in one undoable step (#417 D7 / T40).
    pub fn fix_docx_accessibility_table_header(&mut self, at: FlowPos, cx: &mut Context<Self>) -> bool {
        let Some(doc) = self.flow() else { return false };
        let Some(table_id) = find_enclosing_table_id(doc, at.para) else { return false };
        let ok = self.run_flow(
            vec![FlowCommand::EditTable {
                table: table_id,
                edit: TableEdit::RepeatHeader { row: 0, on: true },
            }],
            cx,
        );
        if ok {
            if let Some(st) = self.doc_state_mut() {
                st.accessibility_cache = None;
            }
            cx.notify();
        }
        ok
    }

    /// Fix text, shape, or table-border contrast at `at` to meet WCAG 2.1 AA in one undoable step,
    /// preserving theme color references when present (#417 D8 / T39).
    pub fn fix_docx_accessibility_contrast(
        &mut self,
        at: FlowPos,
        rule: AccessibilityRuleId,
        cx: &mut Context<Self>,
    ) -> bool {
        let theme_colors = self.presentation().theme_colors.clone();
        let Some(doc) = self.flow().cloned() else { return false };
        let mut commands: Vec<FlowCommand> = Vec::new();
        let page_bg = doc.page_color.unwrap_or(Rgb::WHITE);

        match rule {
            AccessibilityRuleId::InsufficientContrast => {
                if let Some((para, inherited_bg)) = find_paragraph_with_bg(&doc, at.para, page_bg) {
                    let para_bg = para.shading.unwrap_or(inherited_bg);
                    let mut offset = 0usize;
                    for r in &para.runs {
                        let rlen = r.len();
                        match &r.kind {
                            FlowRunKind::Text(t) if !t.trim().is_empty() => {
                                let run_bg = r
                                    .style
                                    .highlight
                                    .or_else(|| r.style.shd_pattern.map(|(_, c)| c))
                                    .unwrap_or(para_bg);
                                let req = required_text_contrast(r.style.size, r.style.bold);
                                if contrast_ratio(r.style.color, run_bg) < req {
                                    let change = if let Some(ftc) = &r.format.theme_color
                                        && let Some((rgb, fixed_tc)) =
                                            fix_contrast_flow_theme(ftc, run_bg, req, &theme_colors)
                                    {
                                        RunChange::ThemeColor { color: rgb, theme_color: fixed_tc }
                                    } else {
                                        RunChange::Color(fix_contrast_rgb(r.style.color, run_bg, req))
                                    };
                                    commands.push(FlowCommand::SetRunFormat {
                                        from: FlowPos::new(para.id, offset),
                                        to: FlowPos::new(para.id, offset + rlen),
                                        change,
                                    });
                                }
                            }
                            FlowRunKind::Shape(shape) if offset == at.offset => {
                                let shape_bg = shape.backdrop_rgb().unwrap_or(para_bg);
                                if let Some(tb) = shape.text_body() {
                                    let mut char_pos = 0usize;
                                    for (pi, sp) in tb.paragraphs.iter().enumerate() {
                                        if pi > 0 {
                                            char_pos += 1;
                                        }
                                        for sr in &sp.runs {
                                            let n = sr.text.chars().count();
                                            if !sr.text.trim().is_empty() {
                                                let look = tb.style.with_run(&sr.style);
                                                let req = required_text_contrast(look.font_size, look.bold);
                                                if contrast_ratio(look.color, shape_bg) < req {
                                                    let mut fmt = ibis_doc_model::text::CharacterFormat::default();
                                                    if let Some(tr) = sr.style.color_theme.or(tb.style.color_theme)
                                                        && let Some((rgb, fixed_tr)) =
                                                            fix_contrast_theme_ref(tr, shape_bg, req, &theme_colors)
                                                    {
                                                        fmt.color = Some(rgb);
                                                        fmt.color_theme = Some(fixed_tr);
                                                    } else {
                                                        fmt.color = Some(fix_contrast_rgb(look.color, shape_bg, req));
                                                    }
                                                    commands.push(FlowCommand::SetShapeCharacterFormat {
                                                        at: FlowPos::new(para.id, offset),
                                                        range: Some((char_pos, char_pos + n)),
                                                        format: fmt,
                                                    });
                                                }
                                            }
                                            char_pos += n;
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                        offset += rlen;
                    }
                }
            }
            AccessibilityRuleId::InsufficientNonTextContrast => {
                // 1. Check if `at` points to a shape/picture run with a low-contrast stroke.
                let mut handled_run = false;
                if let Some((para, inherited_bg)) = find_paragraph_with_bg(&doc, at.para, page_bg) {
                    let para_bg = para.shading.unwrap_or(inherited_bg);
                    let mut offset = 0usize;
                    for r in &para.runs {
                        if offset == at.offset {
                            match &r.kind {
                                FlowRunKind::Picture { look, .. } => {
                                    if let Some(mut stroke) = look.stroke.clone()
                                        && contrast_ratio(stroke.color.rgb, para_bg) < REQUIRED_NON_TEXT_CONTRAST
                                    {
                                        if let Some(tr) = stroke.color.theme
                                            && let Some((rgb, fixed_tr)) = fix_contrast_theme_ref(
                                                tr,
                                                para_bg,
                                                REQUIRED_NON_TEXT_CONTRAST,
                                                &theme_colors,
                                            )
                                        {
                                            stroke.color.rgb = rgb;
                                            stroke.color.theme = Some(fixed_tr);
                                        } else {
                                            stroke.color.rgb = fix_contrast_rgb(
                                                stroke.color.rgb,
                                                para_bg,
                                                REQUIRED_NON_TEXT_CONTRAST,
                                            );
                                            stroke.color.theme = None;
                                        }
                                        let mut new_look = look.clone();
                                        new_look.stroke = Some(stroke);
                                        commands.push(FlowCommand::SetPictureLook { at, look: new_look });
                                        handled_run = true;
                                    }
                                }
                                FlowRunKind::Shape(shape) => {
                                    let existing_stroke = match &shape.kind {
                                        ShapeKind::Auto(a) => a.stroke.clone(),
                                        ShapeKind::Picture(p) => p.stroke.clone(),
                                        ShapeKind::Line(s) => Some(s.clone()),
                                        _ => None,
                                    };
                                    if let Some(mut stroke) = existing_stroke
                                        && contrast_ratio(stroke.color.rgb, para_bg) < REQUIRED_NON_TEXT_CONTRAST
                                    {
                                        if let Some(tr) = stroke.color.theme
                                            && let Some((rgb, fixed_tr)) = fix_contrast_theme_ref(
                                                tr,
                                                para_bg,
                                                REQUIRED_NON_TEXT_CONTRAST,
                                                &theme_colors,
                                            )
                                        {
                                            stroke.color.rgb = rgb;
                                            stroke.color.theme = Some(fixed_tr);
                                        } else {
                                            stroke.color.rgb = fix_contrast_rgb(
                                                stroke.color.rgb,
                                                para_bg,
                                                REQUIRED_NON_TEXT_CONTRAST,
                                            );
                                            stroke.color.theme = None;
                                        }
                                        commands.push(FlowCommand::SetShapeStroke {
                                            at,
                                            stroke: Some(stroke),
                                        });
                                        handled_run = true;
                                    }
                                }
                                _ => {}
                            }
                            break;
                        }
                        offset += r.len();
                    }
                }
                // 2. Otherwise fix low-contrast borders on the enclosing table in one undoable ReplaceBlockRange.
                if !handled_run
                    && let Some((table_id, table_bg)) = find_enclosing_table_with_bg(&doc, at.para, page_bg)
                    && let Some((container, index)) = flow_command::locate(&doc, table_id)
                    && let Some(Block::Table(orig)) = flow_command::blocks(&doc, container).and_then(|b| b.get(index))
                {
                    let mut table = orig.clone();
                    let mut changed = false;
                    for slot in &mut table.borders {
                        if let Some(Some(border)) = slot
                            && contrast_ratio(border.color, table_bg) < REQUIRED_NON_TEXT_CONTRAST
                        {
                            border.color = fix_contrast_rgb(border.color, table_bg, REQUIRED_NON_TEXT_CONTRAST);
                            changed = true;
                        }
                    }
                    if changed {
                        table.resolve_borders();
                        commands.push(FlowCommand::ReplaceBlockRange {
                            container,
                            index,
                            remove: 1,
                            blocks: vec![Block::Table(table)],
                        });
                    }
                }
            }
            _ => return false,
        }

        if commands.is_empty() {
            return false;
        }
        let ok = self.run_flow(commands, cx);
        if ok {
            if let Some(st) = self.doc_state_mut() {
                st.accessibility_cache = None;
            }
            cx.notify();
        }
        ok
    }

    /// Mark the picture at `at` as decorative in one undoable step (#608).
    pub fn mark_docx_accessibility_issue_decorative(
        &mut self,
        at: FlowPos,
        cx: &mut Context<Self>,
    ) -> bool {
        self.jump_to_accessibility_issue_at(at, None, cx);
        if self.picture_decorative_at_caret().is_none() {
            return false;
        }
        self.set_picture_decorative(true, cx);
        if let Some(st) = self.doc_state_mut() {
            st.accessibility_cache = None;
        }
        cx.notify();
        true
    }

    /// Right-click context menu entries for a DOCX accessibility issue card (#608).
    pub fn docx_accessibility_issue_context_menu_entries(
        &self,
        issue_idx: usize,
    ) -> Vec<crate::shell::chrome::MenuEntry> {
        use crate::shell::chrome::{MenuEntry, MenuItem};
        let Some(issue) = self
            .doc_state()
            .and_then(|s| s.accessibility_cache.as_ref())
            .and_then(|(_, _, issues, _)| issues.get(issue_idx))
            .cloned()
        else {
            return Vec::new();
        };
        let at = issue.at;
        let rule = issue.rule;

        let mut entries: Vec<MenuEntry> = vec![
            MenuItem::tr("_shell.view")
                .icon("visibility")
                .on(move |e, _, cx| e.jump_to_accessibility_issue_at(at, Some(issue_idx), cx))
                .into(),
        ];

        match issue.fix_type {
            IssueFixType::AddAltText | IssueFixType::MarkDecorative => {
                entries.push(MenuEntry::Separator);
                entries.push(
                    MenuItem::tr("docx.picture.decorative")
                        .icon("check_circle")
                        .on(move |e, _, cx| {
                            e.mark_docx_accessibility_issue_decorative(at, cx);
                        })
                        .into(),
                );
            }
            IssueFixType::FixContrast => {
                entries.push(MenuEntry::Separator);
                entries.push(
                    MenuItem::tr("a11y.fix.contrast")
                        .icon("contrast")
                        .on(move |e, _, cx| {
                            e.fix_docx_accessibility_contrast(at, rule, cx);
                        })
                        .into(),
                );
            }
            IssueFixType::EnableTableHeader => {
                entries.push(MenuEntry::Separator);
                entries.push(
                    MenuItem::tr("table.header-row")
                        .icon("table_rows")
                        .on(move |e, _, cx| {
                            e.fix_docx_accessibility_table_header(at, cx);
                        })
                        .into(),
                );
            }
            _ => {}
        }

        entries
    }

    /// Open right-click context menu on a DOCX accessibility issue card (#608).
    pub fn open_docx_accessibility_issue_context_menu(
        &mut self,
        issue_idx: usize,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(at) = self
            .doc_state()
            .and_then(|s| s.accessibility_cache.as_ref())
            .and_then(|(_, _, issues, _)| issues.get(issue_idx))
            .map(|i| i.at)
        {
            self.jump_to_accessibility_issue_at(at, Some(issue_idx), cx);
        }
        let entries = self.docx_accessibility_issue_context_menu_entries(issue_idx);
        self.open_popup_entries(entries, position, window, cx);
    }

    /// Accessibility sidebar panel UI (unified rules, keyboard navigation, light/dark >= 4.5:1 contrast; #417 L2/L4/L7/L8, #608).
    pub fn accessibility_panel(&mut self, cx: &mut Context<Self>) -> Option<SidebarPanel> {
        let is_open = self.doc_state().is_some_and(|s| s.accessibility_panel);
        if !is_open {
            return None;
        }
        let selected_idx = self.doc_state().and_then(|s| s.accessibility_selected);
        let flow = self.flow()?.clone();
        let ui_lang = crate::shell::i18n::language();
        let cache_hit = self
            .doc_state()
            .and_then(|s| s.accessibility_cache.as_ref())
            .is_some_and(|(doc, lang, _, _)| std::sync::Arc::ptr_eq(doc, &flow) && *lang == ui_lang);
        if !cache_hit {
            let (scanned, trunc) = check_document_accessibility_report(&flow);
            if let Some(st) = self.doc_state_mut() {
                st.accessibility_cache = Some((flow.clone(), ui_lang, scanned, trunc));
            }
        }
        let (issues, truncated) = self
            .doc_state()
            .and_then(|s| s.accessibility_cache.as_ref())
            .map(|(_, _, issues, trunc)| (issues.clone(), *trunc))
            .unwrap_or_default();
        let total = issues.len();
        let is_clean = issues.is_empty();
        let jump_targets: Vec<FlowPos> = issues.iter().map(|i| i.at).collect();

        let summary_text = (!is_clean).then(|| {
            let error_count = issues
                .iter()
                .filter(|i| i.category == IssueCategory::Error)
                .count();
            let warn_count = issues
                .iter()
                .filter(|i| i.category == IssueCategory::Warning)
                .count();
            let notice_count = issues
                .iter()
                .filter(|i| i.category == IssueCategory::Notice)
                .count();
            crate::shell::i18n::format(
                "_docx.check-results-errors-errors-warnings-warnings-no",
                &[
                    (
                        "errors",
                        &crate::shell::i18n::plural("count.errors", Some(error_count as u64), &[]),
                    ),
                    (
                        "warnings",
                        &crate::shell::i18n::plural("count.warnings", Some(warn_count as u64), &[]),
                    ),
                    (
                        "notices",
                        &crate::shell::i18n::plural("count.hints", Some(notice_count as u64), &[]),
                    ),
                ],
            )
            .to_string()
        });

        let cards = issues
            .into_iter()
            .take(MAX_ACCESSIBILITY_CARDS)
            .enumerate()
            .map(|(idx, issue)| {
                let at = issue.at;
                let rule = issue.rule;
                let mut actions = Vec::new();
                match issue.fix_type {
                    IssueFixType::FixContrast => {
                        actions.push(AccessibilityCardAction {
                            id: ("docx-acc-fix-contrast", idx).into(),
                            label: crate::shell::i18n::text("a11y.fix.contrast"),
                            stop_propagation: true,
                            on_click: Box::new(move |this, _, cx| {
                                this.fix_docx_accessibility_contrast(at, rule, cx);
                            }),
                        });
                    }
                    IssueFixType::EnableTableHeader => {
                        actions.push(AccessibilityCardAction {
                            id: ("docx-acc-fix-header", idx).into(),
                            label: crate::shell::i18n::text("table.header-row"),
                            stop_propagation: true,
                            on_click: Box::new(move |this, _, cx| {
                                this.fix_docx_accessibility_table_header(at, cx);
                            }),
                        });
                    }
                    IssueFixType::AddAltText | IssueFixType::MarkDecorative => {
                        actions.push(AccessibilityCardAction {
                            id: ("docx-acc-mark-decorative", idx).into(),
                            label: crate::shell::i18n::text("docx.picture.decorative"),
                            stop_propagation: true,
                            on_click: Box::new(move |this, _, cx| {
                                this.mark_docx_accessibility_issue_decorative(at, cx);
                            }),
                        });
                    }
                    _ => {}
                }

                AccessibilityIssueCard {
                    card_id: ("acc-issue", idx).into(),
                    accessibility_id: format!("docx-acc-issue-{idx}"),
                    severity: issue.category,
                    title: issue.title,
                    target_name: issue.target_name,
                    description: issue.description,
                    selected: selected_idx == Some(idx),
                    show_severity_icon: true,
                    on_click: Box::new(move |this, _, cx| {
                        this.jump_to_accessibility_issue_at(at, Some(idx), cx);
                    }),
                    on_right_click: Some(Box::new(move |this, pos, window, cx| {
                        this.open_docx_accessibility_issue_context_menu(idx, pos, window, cx);
                    })),
                    actions,
                }
            })
            .collect();

        Some(accessibility_panel::render_accessibility_panel(
            AccessibilityPanelConfig {
                title: crate::shell::i18n::text("docx.accessibility.title"),
                list_container_id: "docx-accessibility-list",
                items_list_id: None,
                list_aria_label: crate::shell::i18n::text("docx.accessibility.title"),
                header_desc: None,
                summary_text,
                message: String::new(),
                truncated,
                is_clean,
                passed_id: "docx-accessibility-passed",
                passed_title: crate::shell::i18n::text("docx.accessibility.passed"),
                passed_subtitle: crate::shell::i18n::text(
                    "_docx.no-accessibility-issues-were-found-in-the-docume",
                ),
                passed_with_icon: true,
                total_issues: total,
                cards,
                on_step: |this, delta, count| {
                    let next = crate::shell::chrome::step_list_index(
                        this.doc_state().and_then(|s| s.accessibility_selected),
                        delta,
                        count,
                    );
                    if let Some(st) = this.doc_state_mut() {
                        st.accessibility_selected = next;
                    }
                },
                on_activate: Box::new(move |this, cx| {
                    if total == 0 {
                        return;
                    }
                    let idx = this
                        .doc_state()
                        .and_then(|s| s.accessibility_selected)
                        .unwrap_or(0)
                        .min(total - 1);
                    let at = jump_targets[idx];
                    this.jump_to_accessibility_issue_at(at, Some(idx), cx);
                }),
                footer: None,
            },
            cx,
        ))
    }
}

// limit-ok: tables nest at most ibis_doc_model::MAX_TABLE_NESTING (64) levels
fn table_contains_para(table: &ibis_doc_model::FlowTable, para_id: u32) -> bool {
    for row in &table.rows {
        for cell in &row.cells {
            for b in &cell.blocks {
                match b {
                    Block::Paragraph(p) if p.id == para_id => return true,
                    Block::Table(nested) if nested.id == para_id || table_contains_para(nested, para_id) => return true,
                    _ => {}
                }
            }
        }
    }
    false
}

// limit-ok: tables nest at most ibis_doc_model::MAX_TABLE_NESTING (64) levels
fn find_enclosing_table_in_blocks(blocks: &[Block], target_id: u32, inherited_bg: Rgb) -> Option<(u32, Rgb)> {
    for b in blocks {
        if let Block::Table(t) = b {
            if t.id == target_id {
                return Some((t.id, inherited_bg));
            }
            for row in &t.rows {
                for cell in &row.cells {
                    let cell_bg = cell.shading.unwrap_or(inherited_bg);
                    if let Some(inner) = find_enclosing_table_in_blocks(&cell.blocks, target_id, cell_bg) {
                        return Some(inner);
                    }
                    if cell.blocks.iter().any(|cb| matches!(cb, Block::Paragraph(p) if p.id == target_id)) {
                        return Some((t.id, inherited_bg));
                    }
                }
            }
        }
    }
    None
}

fn find_enclosing_table_with_bg(doc: &FlowDocument, target_id: u32, page_bg: Rgb) -> Option<(u32, Rgb)> {
    for blocks in [
        &doc.body,
        &doc.header,
        &doc.footer,
        &doc.header_first,
        &doc.footer_first,
        &doc.header_even,
        &doc.footer_even,
    ] {
        if let Some(found) = find_enclosing_table_in_blocks(blocks, target_id, page_bg) {
            return Some(found);
        }
    }
    None
}

fn find_enclosing_table_id(doc: &FlowDocument, target_id: u32) -> Option<u32> {
    find_enclosing_table_with_bg(doc, target_id, Rgb::WHITE).map(|(id, _)| id)
}

// limit-ok: tables nest at most ibis_doc_model::MAX_TABLE_NESTING (64) levels
fn find_paragraph_with_bg_in_blocks<'a>(
    blocks: &'a [Block],
    para_id: u32,
    inherited_bg: Rgb,
) -> Option<(&'a ibis_doc_model::FlowParagraph, Rgb)> {
    for b in blocks {
        match b {
            Block::Paragraph(p) if p.id == para_id => return Some((p, inherited_bg)),
            Block::Table(t) => {
                for row in &t.rows {
                    for cell in &row.cells {
                        let cell_bg = cell.shading.unwrap_or(inherited_bg);
                        if let Some(found) = find_paragraph_with_bg_in_blocks(&cell.blocks, para_id, cell_bg) {
                            return Some(found);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn find_paragraph_with_bg<'a>(
    doc: &'a FlowDocument,
    para_id: u32,
    page_bg: Rgb,
) -> Option<(&'a ibis_doc_model::FlowParagraph, Rgb)> {
    for blocks in [
        &doc.body,
        &doc.header,
        &doc.footer,
        &doc.header_first,
        &doc.footer_first,
        &doc.header_even,
        &doc.footer_even,
    ] {
        if let Some(found) = find_paragraph_with_bg_in_blocks(blocks, para_id, page_bg) {
            return Some(found);
        }
    }
    None
}

// =============================================================================
// DOCX-ACCESS-007: スクリーンリーダーの操作 (Screen Reader Navigation & Announcements)
// =============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum ScreenReaderLandmarkKind {
    #[default]
    All,
    Heading,
    Table,
    Graphic,
    Link,
    List,
    Note,
    Comment,
    Field,
}

impl ScreenReaderLandmarkKind {
    pub(crate) fn label_key(self) -> &'static str {
        match self {
            Self::All => "docx.screen-reader.filter.all",
            Self::Heading => "docx.screen-reader.filter.headings",
            Self::Table => "docx.screen-reader.filter.tables",
            Self::Graphic => "docx.screen-reader.filter.graphics",
            Self::Link => "docx.screen-reader.filter.links",
            Self::List => "docx.screen-reader.filter.lists",
            Self::Note => "docx.screen-reader.filter.footnotes",
            Self::Comment => "docx.screen-reader.filter.comments",
            Self::Field => "docx.screen-reader.filter.fields",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScreenReaderLandmark {
    pub(crate) kind: ScreenReaderLandmarkKind,
    pub(crate) at: FlowPos,
    pub(crate) label: String,
    pub(crate) detail: String,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct DocxScreenReaderState {
    pub(crate) open: bool,
    pub(crate) filter: ScreenReaderLandmarkKind,
    pub(crate) last_announcement: String,
}

fn is_diagram_export_marker(title: &str) -> bool {
    title == "__mermaid__" || title == "__plantuml__" || title.starts_with("__plantuml__:")
}

/// What a reader hears for a picture. A Mermaid diagram uses `accTitle` when the fence has one.
fn picture_spoken_label(title: &str, description: &str) -> Option<String> {
    if title == "__mermaid__" {
        if let Some(acc) = mermaid_acc_title(description) {
            return Some(acc);
        }
    }
    let description = description.trim();
    if !description.is_empty() {
        return Some(description.to_string());
    }
    let title = title.trim();
    (!title.is_empty() && !is_diagram_export_marker(title)).then(|| title.to_string())
}

fn mermaid_acc_title(source: &str) -> Option<String> {
    for line in source.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("accTitle:").or_else(|| line.strip_prefix("accTitle ")) else {
            continue;
        };
        let title = rest.trim().trim_matches('"');
        if !title.is_empty() {
            return Some(title.to_string());
        }
    }
    None
}

fn collect_screen_reader_landmarks(doc: &FlowDocument, filter: Option<ScreenReaderLandmarkKind>) -> Vec<ScreenReaderLandmark> {
    let mut out = Vec::new();
    let matches_filter = |kind: ScreenReaderLandmarkKind| match filter {
        None | Some(ScreenReaderLandmarkKind::All) => true,
        Some(f) => f == kind,
    };

    // limit-ok: tables nest at most ibis_doc_model::MAX_TABLE_NESTING (64) levels in a document that is read or made, so this walk of cells inside cells is at most that deep
    fn scan(blocks: &[Block], doc: &FlowDocument, matches_filter: &dyn Fn(ScreenReaderLandmarkKind) -> bool, out: &mut Vec<ScreenReaderLandmark>) {
        for b in blocks {
            match b {
                Block::Paragraph(p) => {
                    let text = p.text();
                    let trimmed = text.trim();
                    if let Some(level) = ibis_doc_model::flow_command::heading_level(&doc.styles, p) {
                        if matches_filter(ScreenReaderLandmarkKind::Heading) {
                            out.push(ScreenReaderLandmark {
                                kind: ScreenReaderLandmarkKind::Heading,
                                at: FlowPos::new(p.id, 0),
                                label: format!("Heading level {level}: {trimmed}"), // i18n-ok（スクリーンリーダーのランドマーク案内）
                                detail: format!("H{level}"), // i18n-ok
                            });
                        }
                    }
                    if p.list.is_some() && matches_filter(ScreenReaderLandmarkKind::List) {
                        let lvl = p.list.as_ref().map(|l| l.level + 1).unwrap_or(1);
                        out.push(ScreenReaderLandmark {
                            kind: ScreenReaderLandmarkKind::List,
                            at: FlowPos::new(p.id, 0),
                            label: format!("List item level {lvl}: {trimmed}"), // i18n-ok
                            detail: format!("L{lvl}"), // i18n-ok
                        });
                    }
                    let mut offset = 0usize;
                    for r in &p.runs {
                        if let Some(link) = &r.link {
                            if matches_filter(ScreenReaderLandmarkKind::Link) {
                                let r_text = match &r.kind {
                                    FlowRunKind::Text(s) => s.as_str(),
                                    _ => "",
                                };
                                let link_target = link.address();
                                out.push(ScreenReaderLandmark {
                                    kind: ScreenReaderLandmarkKind::Link,
                                    at: FlowPos::new(p.id, offset),
                                    label: format!("Link: {r_text}"), // i18n-ok
                                    detail: link_target,
                                });
                            }
                        }
                        match &r.kind {
                            FlowRunKind::CommentStart(cid) | FlowRunKind::CommentRef(cid) => {
                                if matches_filter(ScreenReaderLandmarkKind::Comment) {
                                    let comment_txt = doc.comments.iter().find(|c| c.id == *cid).map(|c| {
                                        let body_txt: String = c.blocks.iter().filter_map(|cb| {
                                            if let Block::Paragraph(cp) = cb { Some(cp.text()) } else { None }
                                        }).collect::<Vec<_>>().join(" ");
                                        format!("{}: {}", c.author, body_txt)
                                    }).unwrap_or_else(|| format!("Comment #{cid}")); // i18n-ok
                                    out.push(ScreenReaderLandmark {
                                        kind: ScreenReaderLandmarkKind::Comment,
                                        at: FlowPos::new(p.id, offset),
                                        label: format!("Comment: {comment_txt}"), // i18n-ok
                                        detail: format!("#{cid}"), // i18n-ok
                                    });
                                }
                            }
                            FlowRunKind::Picture { look, .. } => {
                                if matches_filter(ScreenReaderLandmarkKind::Graphic) {
                                    let alt = if look.decorative {
                                        "Decorative image".to_string() // i18n-ok
                                    } else if let Some(label) = picture_spoken_label(&look.alt_text.title, &look.alt_text.description) {
                                        label
                                    } else if !look.name.trim().is_empty() {
                                        look.name.trim().to_string()
                                    } else {
                                        "Unlabeled image".to_string() // i18n-ok
                                    };
                                    out.push(ScreenReaderLandmark {
                                        kind: ScreenReaderLandmarkKind::Graphic,
                                        at: FlowPos::new(p.id, offset),
                                        label: format!("Image: {alt}"), // i18n-ok
                                        detail: if look.decorative { "decorative".into() } else { "graphic".into() }, // i18n-ok
                                    });
                                }
                            }
                            FlowRunKind::Shape(shape) => {
                                if matches_filter(ScreenReaderLandmarkKind::Graphic) {
                                    let name = match &shape.kind {
                                        ShapeKind::Picture(pic) if !pic.name.trim().is_empty() => pic.name.clone(),
                                        _ => "Shape".to_string(), // i18n-ok
                                    };
                                    out.push(ScreenReaderLandmark {
                                        kind: ScreenReaderLandmarkKind::Graphic,
                                        at: FlowPos::new(p.id, offset),
                                        label: format!("Shape: {name}"), // i18n-ok
                                        detail: "shape".into(), // i18n-ok
                                    });
                                }
                            }
                            FlowRunKind::NoteRef { endnote, id } => {
                                if matches_filter(ScreenReaderLandmarkKind::Note) {
                                    let notes = if *endnote { &doc.endnotes } else { &doc.footnotes };
                                    let note_txt = notes.iter().find(|n| n.id == *id).map(|n| {
                                        n.blocks.iter().filter_map(|nb| {
                                            if let Block::Paragraph(np) = nb { Some(np.text()) } else { None }
                                        }).collect::<Vec<_>>().join(" ")
                                    }).unwrap_or_default();
                                    let kind_name = if *endnote { "Endnote" } else { "Footnote" }; // i18n-ok
                                    out.push(ScreenReaderLandmark {
                                        kind: ScreenReaderLandmarkKind::Note,
                                        at: FlowPos::new(p.id, offset),
                                        label: format!("{kind_name} {id}: {note_txt}"), // i18n-ok
                                        detail: format!("#{id}"), // i18n-ok
                                    });
                                }
                            }
                            FlowRunKind::Field { instruction, shown } => {
                                if matches_filter(ScreenReaderLandmarkKind::Field) {
                                    out.push(ScreenReaderLandmark {
                                        kind: ScreenReaderLandmarkKind::Field,
                                        at: FlowPos::new(p.id, offset),
                                        label: format!("Field ({}): {}", instruction.trim(), shown), // i18n-ok
                                        detail: instruction.trim().to_string(),
                                    });
                                }
                            }
                            _ => {}
                        }
                        offset += r.len();
                    }
                }
                Block::Table(table) => {
                    if matches_filter(ScreenReaderLandmarkKind::Table) {
                        let first_pos = table.rows.first()
                            .and_then(|r| r.cells.first())
                            .and_then(|c| c.blocks.first())
                            .and_then(|b| if let Block::Paragraph(p) = b { Some(FlowPos::new(p.id, 0)) } else { None })
                            .unwrap_or(FlowPos::new(table.id, 0));
                        let has_hdr = table.rows.first().is_some_and(|r| r.header);
                        out.push(ScreenReaderLandmark {
                            kind: ScreenReaderLandmarkKind::Table,
                            at: first_pos,
                            label: format!("Table ({} rows, {} columns{})", table.rows.len(), table.columns.len(), if has_hdr { ", with header row" } else { "" }), // i18n-ok
                            detail: format!("{}x{}", table.rows.len(), table.columns.len()), // i18n-ok
                        });
                    }
                    for row in &table.rows {
                        for cell in &row.cells {
                            scan(&cell.blocks, doc, matches_filter, out);
                        }
                    }
                }
            }
        }
    }

    scan(&doc.body, doc, &matches_filter, &mut out);
    out
}

#[ibis_office_macros::editor_ext(Accessibility2)]
impl BaseEditor {
    pub fn open_docx_screen_reader_panel(&mut self, cx: &mut Context<Self>) {
        if let Some(s)=self.doc_state_mut(){s.tab_edit=None;}
        if let Some(state) = self.doc_state_mut() {
            let mut sr = state.screen_reader.take().unwrap_or_default();
            sr.open = true;
            state.screen_reader = Some(sr);
        }
        let _ = self.docx_screen_reader_announce_at_caret();
        self.sidebar_open = true;
        cx.notify();
    }

    pub(crate) fn close_docx_screen_reader_panel(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = self.doc_state_mut() {
            if let Some(sr) = &mut state.screen_reader {
                sr.open = false;
            }
        }
        cx.notify();
    }

    pub(crate) fn is_docx_screen_reader_open(&self) -> bool {
        self.doc_state().and_then(|s| s.screen_reader.as_ref()).is_some_and(|sr| sr.open)
    }

    pub(crate) fn set_docx_screen_reader_filter(&mut self, filter: ScreenReaderLandmarkKind, cx: &mut Context<Self>) {
        if let Some(state) = self.doc_state_mut() {
            let mut sr = state.screen_reader.take().unwrap_or_default();
            sr.filter = filter;
            state.screen_reader = Some(sr);
        }
        cx.notify();
    }

    pub(crate) fn docx_screen_reader_landmarks(&self, filter: Option<ScreenReaderLandmarkKind>) -> Vec<ScreenReaderLandmark> {
        let Some(flow) = self.flow() else { return Vec::new(); };
        collect_screen_reader_landmarks(flow, filter)
    }

    /// Generate and store the screen reader announcement describing the current caret position.
    pub(crate) fn docx_screen_reader_announce_at_caret(&mut self) -> String {
        let caret = self.doc_state().and_then(|s| s.caret);
        let Some(flow) = self.flow() else {
            return String::new();
        };
        let Some(caret) = caret else {
            return "Document".to_string(); // i18n-ok
        };

        let mut parts: Vec<String> = Vec::new();

        // Check if inside a table cell
        for (t_idx, b) in flow.body.iter().enumerate() {
            if let Block::Table(table) = b {
                for (r_idx, row) in table.rows.iter().enumerate() {
                    for (c_idx, cell) in row.cells.iter().enumerate() {
                        if cell.blocks.iter().any(|cb| matches!(cb, Block::Paragraph(p) if p.id == caret.para)) {
                            parts.push(format!(
                                "Table {}, Row {} of {}, Column {} of {}{}",
                                t_idx + 1,
                                r_idx + 1,
                                table.rows.len(),
                                c_idx + 1,
                                row.cells.len(),
                                if row.header { " (Header row)" } else { "" } // i18n-ok
                            ));
                        }
                    }
                }
            }
        }

        // Find paragraph
        if let Some(p) = ibis_doc_model::all_paragraphs(flow).into_iter().find(|p| p.id == caret.para) {
            if let Some(level) = ibis_doc_model::flow_command::heading_level(&flow.styles, p) {
                parts.push(format!("Heading level {level}")); // i18n-ok
            }
            if let Some(list) = &p.list {
                parts.push(format!("List item level {}", list.level + 1)); // i18n-ok
            }
            // Check run at caret offset
            let mut off = 0usize;
            for r in &p.runs {
                let len = r.len();
                if caret.offset >= off && caret.offset <= off + len {
                    if let Some(link) = &r.link {
                        let link_target = link.address();
                        parts.push(format!("Link to {link_target}")); // i18n-ok
                    }
                    match &r.kind {
                        FlowRunKind::Picture { look, .. } => {
                            if look.decorative {
                                parts.push("Decorative image".to_string()); // i18n-ok
                            } else if let Some(label) = picture_spoken_label(&look.alt_text.title, &look.alt_text.description) {
                                parts.push(format!("Image: {label}")); // i18n-ok
                            } else {
                                parts.push("Image".to_string()); // i18n-ok
                            }
                        }
                        FlowRunKind::Math { math, display, .. } => {
                            let linear = math.linear();
                            parts.push(format!("{} equation: {}", if *display { "Display" } else { "Inline" }, linear)); // i18n-ok
                        }
                        FlowRunKind::Field { instruction, shown } => {
                            parts.push(format!("Field {}: {}", instruction.trim(), shown)); // i18n-ok
                        }
                        _ => {}
                    }
                    break;
                }
                off += len;
            }
            let text = p.text();
            if !text.trim().is_empty() {
                parts.push(text.trim().to_string());
            } else if parts.is_empty() {
                parts.push("Blank paragraph".to_string()); // i18n-ok
            }
        }

        let announcement = parts.join(", ");
        if let Some(state) = self.doc_state_mut() {
            let mut sr = state.screen_reader.take().unwrap_or_default();
            sr.last_announcement = announcement.clone();
            state.screen_reader = Some(sr);
        }
        announcement
    }

    pub(crate) fn docx_screen_reader_next_landmark(
        &mut self,
        kind: Option<ScreenReaderLandmarkKind>,
        cx: &mut Context<Self>,
    ) -> Option<ScreenReaderLandmark> {
        let filter = kind.or_else(|| self.doc_state().and_then(|s| s.screen_reader.as_ref().map(|sr| sr.filter)));
        let landmarks = self.docx_screen_reader_landmarks(filter);
        if landmarks.is_empty() {
            return None;
        }
        let caret = self.doc_state().and_then(|s| s.caret);
        let para_order: Vec<u32> = self.flow().map(|f| ibis_doc_model::all_paragraphs(f).into_iter().map(|p| p.id).collect()).unwrap_or_default();
        let rank = |pos: FlowPos| -> (usize, usize) {
            let p_idx = para_order.iter().position(|&id| id == pos.para).unwrap_or(0);
            (p_idx, pos.offset)
        };
        let next = if let Some(cur) = caret {
            let cur_rank = rank(cur);
            landmarks.iter().find(|lm| rank(lm.at) > cur_rank).cloned().or_else(|| landmarks.first().cloned())
        } else {
            landmarks.first().cloned()
        }?;

        if let Some(state) = self.doc_state_mut() {
            state.caret = Some(next.at);
            state.anchor = None;
            let mut sr = state.screen_reader.take().unwrap_or_default();
            sr.last_announcement = next.label.clone();
            state.screen_reader = Some(sr);
        }
        cx.notify();
        Some(next)
    }

    pub(crate) fn docx_screen_reader_prev_landmark(
        &mut self,
        kind: Option<ScreenReaderLandmarkKind>,
        cx: &mut Context<Self>,
    ) -> Option<ScreenReaderLandmark> {
        let filter = kind.or_else(|| self.doc_state().and_then(|s| s.screen_reader.as_ref().map(|sr| sr.filter)));
        let landmarks = self.docx_screen_reader_landmarks(filter);
        if landmarks.is_empty() {
            return None;
        }
        let caret = self.doc_state().and_then(|s| s.caret);
        let para_order: Vec<u32> = self.flow().map(|f| ibis_doc_model::all_paragraphs(f).into_iter().map(|p| p.id).collect()).unwrap_or_default();
        let rank = |pos: FlowPos| -> (usize, usize) {
            let p_idx = para_order.iter().position(|&id| id == pos.para).unwrap_or(0);
            (p_idx, pos.offset)
        };
        let prev = if let Some(cur) = caret {
            let cur_rank = rank(cur);
            landmarks.iter().rev().find(|lm| rank(lm.at) < cur_rank).cloned().or_else(|| landmarks.last().cloned())
        } else {
            landmarks.last().cloned()
        }?;

        if let Some(state) = self.doc_state_mut() {
            state.caret = Some(prev.at);
            state.anchor = None;
            let mut sr = state.screen_reader.take().unwrap_or_default();
            sr.last_announcement = prev.label.clone();
            state.screen_reader = Some(sr);
        }
        cx.notify();
        Some(prev)
    }

    pub fn docx_screen_reader_panel(&mut self, cx: &mut Context<Self>) -> Option<SidebarPanel> {
        let sr = self.doc_state().and_then(|s| s.screen_reader.clone())?;
        if !sr.open {
            return None;
        }
        let landmarks = self.docx_screen_reader_landmarks(Some(sr.filter));
        let announcement = if sr.last_announcement.is_empty() {
            self.docx_screen_reader_announce_at_caret()
        } else {
            sr.last_announcement.clone()
        };

        let filters = [
            ScreenReaderLandmarkKind::All,
            ScreenReaderLandmarkKind::Heading,
            ScreenReaderLandmarkKind::Table,
            ScreenReaderLandmarkKind::Graphic,
            ScreenReaderLandmarkKind::Link,
            ScreenReaderLandmarkKind::List,
        ];
        let mut filter_row = h_flex().gap_1().flex_wrap();
        for f in filters {
            let active = sr.filter == f;
            filter_row = filter_row.child(crate::shell::chrome::radio_group_row("", vec![(crate::shell::chrome::radio_button(
                SharedString::from(format!("sr-filter-{f:?}")),active,false,crate::shell::i18n::text(f.label_key()),
                cx.listener(move |e,_,_,cx|e.set_docx_screen_reader_filter(f,cx)))).into_any_element()]));
        }

        let mut list = v_flex().gap_1();
        for (idx, lm) in landmarks.into_iter().enumerate() {
            let at = lm.at;
            let lbl = lm.label.clone();
            list = list.child(
                h_flex()
                    .id(("sr-lm", idx))
                    .p_2()
                    .rounded_md()
                    .bg(rgb(0xf8f9fa))
                    .hover(|s| s.bg(rgb(0xe8f0fe)))
                    .cursor_pointer()
                    .justify_between()
                    .min_w_0().overflow_hidden().child(div().flex_1().min_w_0().truncate().text_sm().font_weight(FontWeight::MEDIUM).child(lm.label))
                    .child(div().max_w(px(100.)).truncate().text_sm().text_color(rgb(0x5f6368)).child(lm.detail))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(st) = this.doc_state_mut() {
                            st.caret = Some(at);
                            st.anchor = None;
                            if let Some(sr) = &mut st.screen_reader {
                                sr.last_announcement = lbl.clone();
                            }
                        }
                        cx.notify();
                    })),
            );
        }

        let body = v_flex()
            .gap_3()
            .p_3()
            .p_0().child(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(0xe8f0fe))
                    .child(div().text_sm().font_weight(FontWeight::BOLD).child(crate::shell::i18n::text("docx.screen-reader.current")))
                    .overflow_hidden().child(div().w_full().text_sm().overflow_hidden().child(announcement)),
            )
            .child(
                crate::shell::chrome::action_bar()
                    .action(
                        crate::shell::chrome::ActionDefinition::new("sr-next-btn", crate::shell::i18n::text("docx.screen-reader.next"), crate::shell::chrome::ActionButtonKind::Primary)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let _ = this.docx_screen_reader_next_landmark(None, cx);
                            })),
                    )
                    .action(
                        crate::shell::chrome::ActionDefinition::new("sr-prev-btn", crate::shell::i18n::text("docx.screen-reader.prev"), crate::shell::chrome::ActionButtonKind::Normal)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let _ = this.docx_screen_reader_prev_landmark(None, cx);
                            })),
                    ),
            )
            .child(filter_row)
            .child(list)
            ;

        Some(SidebarPanel { title: crate::shell::i18n::text("docx.screen-reader.title"), body: body.into_any_element() })
    }
}

// =============================================================================
// DOCX-ACCESS-009: 読み上げ (Read Aloud / Text-to-Speech)
// =============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum ReadAloudVoice {
    #[default]
    SystemDefault,
    KyokoJa,
    OtoyaJa,
    SamanthaEn,
    AlexEn,
}

impl ReadAloudVoice {
    pub(crate) fn label_key(self) -> &'static str {
        match self {
            Self::SystemDefault => "docx.read-aloud.voice.default",
            Self::KyokoJa => "docx.read-aloud.voice.kyoko",
            Self::OtoyaJa => "docx.read-aloud.voice.otoya",
            Self::SamanthaEn => "docx.read-aloud.voice.samantha",
            Self::AlexEn => "docx.read-aloud.voice.alex",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct DocxReadAloudState {
    pub(crate) open: bool,
    pub(crate) playing: bool,
    pub(crate) speed: f32,
    pub(crate) voice: ReadAloudVoice,
    pub(crate) current_unit_index: usize,
    pub(crate) spoken_text: String,
}

impl Default for DocxReadAloudState {
    fn default() -> Self {
        Self {
            open: false,
            playing: false,
            speed: 1.0,
            voice: ReadAloudVoice::SystemDefault,
            current_unit_index: 0,
            spoken_text: String::new(),
        }
    }
}

fn collect_read_aloud_units(doc: &FlowDocument) -> Vec<(u32, usize, String)> {
    let mut units = Vec::new();
    for p in ibis_doc_model::all_paragraphs(doc) {
        let txt = p.text();
        if !txt.trim().is_empty() {
            units.push((p.id, p.len(), txt));
        }
    }
    units
}

#[ibis_office_macros::editor_ext(Accessibility3)]
impl BaseEditor {
    pub fn open_docx_read_aloud(&mut self, cx: &mut Context<Self>) {
        if let Some(s)=self.doc_state_mut(){s.tab_edit=None;}
        let units = self.flow().map(|d| collect_read_aloud_units(d)).unwrap_or_default();
        let caret_para = self.doc_state().and_then(|s| s.caret.map(|c| c.para));
        let start_idx = caret_para
            .and_then(|pid| units.iter().position(|(id, _, _)| *id == pid))
            .unwrap_or(0);
        let (target_pos, target_end, spoken) = units
            .get(start_idx)
            .map(|(id, len, txt)| (Some(FlowPos::new(*id, 0)), Some(FlowPos::new(*id, *len)), txt.clone()))
            .unwrap_or((None, None, String::new()));

        let mut speak_now: Option<(String, f32)> = None;
        if let Some(state) = self.doc_state_mut() {
            let mut ra = state.read_aloud.take().unwrap_or_default();
            ra.open = true;
            ra.playing = true;
            ra.current_unit_index = start_idx;
            ra.spoken_text = spoken.clone();
            let speed = ra.speed;
            state.read_aloud = Some(ra);
            if let (Some(anchor), Some(caret)) = (target_pos, target_end) {
                state.anchor = Some(anchor);
                state.caret = Some(caret);
            }
            if !spoken.is_empty() {
                speak_now = Some((spoken, speed));
            }
        }
        if let Some((txt, speed)) = speak_now {
            let _ = crate::shell::speech::speak_text(&txt, speed);
        }
        self.sidebar_open = true;
        cx.notify();
    }

    pub(crate) fn close_docx_read_aloud(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = self.doc_state_mut() {
            if let Some(ra) = &mut state.read_aloud {
                ra.open = false;
                ra.playing = false;
            }
        }
        crate::shell::speech::stop_speaking();
        cx.notify();
    }

    pub(crate) fn is_docx_read_aloud_open(&self) -> bool {
        self.doc_state().and_then(|s| s.read_aloud.as_ref()).is_some_and(|ra| ra.open)
    }

    pub(crate) fn is_docx_read_aloud_playing(&self) -> bool {
        self.doc_state().and_then(|s| s.read_aloud.as_ref()).is_some_and(|ra| ra.open && ra.playing)
    }

    pub(crate) fn docx_read_aloud_toggle_play(&mut self, cx: &mut Context<Self>) {
        let mut action: Option<Option<(String, f32)>> = None;
        if let Some(state) = self.doc_state_mut() {
            if let Some(ra) = &mut state.read_aloud {
                ra.playing = !ra.playing;
                action = Some(ra.playing.then(|| (ra.spoken_text.clone(), ra.speed)));
            }
        }
        match action {
            Some(Some((txt, speed))) => {
                let _ = crate::shell::speech::speak_text(&txt, speed);
            }
            Some(None) => crate::shell::speech::stop_speaking(),
            None => {}
        }
        cx.notify();
    }

    pub(crate) fn docx_read_aloud_next(&mut self, cx: &mut Context<Self>) -> bool {
        let units = self.flow().map(|d| collect_read_aloud_units(d)).unwrap_or_default();
        if units.is_empty() {
            return false;
        }
        let cur = self.doc_state().and_then(|s| s.read_aloud.as_ref().map(|ra| ra.current_unit_index)).unwrap_or(0);
        if cur + 1 >= units.len() {
            if let Some(state) = self.doc_state_mut() {
                if let Some(ra) = &mut state.read_aloud {
                    ra.playing = false;
                }
            }
            crate::shell::speech::stop_speaking();
            cx.notify();
            return false;
        }
        let next_idx = cur + 1;
        let (pid, len, ref txt) = units[next_idx];
        let mut speak_now: Option<(String, f32)> = None;
        if let Some(state) = self.doc_state_mut() {
            if let Some(ra) = &mut state.read_aloud {
                ra.current_unit_index = next_idx;
                ra.spoken_text = txt.clone();
                if ra.playing {
                    speak_now = Some((txt.clone(), ra.speed));
                }
            }
            state.anchor = Some(FlowPos::new(pid, 0));
            state.caret = Some(FlowPos::new(pid, len));
        }
        if let Some((spoken, speed)) = speak_now {
            let _ = crate::shell::speech::speak_text(&spoken, speed);
        }
        cx.notify();
        true
    }

    pub(crate) fn docx_read_aloud_prev(&mut self, cx: &mut Context<Self>) -> bool {
        let units = self.flow().map(|d| collect_read_aloud_units(d)).unwrap_or_default();
        if units.is_empty() {
            return false;
        }
        let cur = self.doc_state().and_then(|s| s.read_aloud.as_ref().map(|ra| ra.current_unit_index)).unwrap_or(0);
        if cur == 0 {
            return false;
        }
        let prev_idx = cur - 1;
        let (pid, len, ref txt) = units[prev_idx];
        let mut speak_now: Option<(String, f32)> = None;
        if let Some(state) = self.doc_state_mut() {
            if let Some(ra) = &mut state.read_aloud {
                ra.current_unit_index = prev_idx;
                ra.spoken_text = txt.clone();
                if ra.playing {
                    speak_now = Some((txt.clone(), ra.speed));
                }
            }
            state.anchor = Some(FlowPos::new(pid, 0));
            state.caret = Some(FlowPos::new(pid, len));
        }
        if let Some((spoken, speed)) = speak_now {
            let _ = crate::shell::speech::speak_text(&spoken, speed);
        }
        cx.notify();
        true
    }

    pub(crate) fn docx_read_aloud_set_speed(&mut self, speed: f32, cx: &mut Context<Self>) {
        let mut speak_now: Option<(String, f32)> = None;
        if let Some(state) = self.doc_state_mut() {
            let mut ra = state.read_aloud.take().unwrap_or_default();
            ra.speed = speed.clamp(0.5, 2.0);
            if ra.open && ra.playing && !ra.spoken_text.is_empty() {
                speak_now = Some((ra.spoken_text.clone(), ra.speed));
            }
            state.read_aloud = Some(ra);
        }
        if let Some((spoken, sp)) = speak_now {
            let _ = crate::shell::speech::speak_text(&spoken, sp);
        }
        cx.notify();
    }

    pub(crate) fn docx_read_aloud_set_voice(&mut self, voice: ReadAloudVoice, cx: &mut Context<Self>) {
        if let Some(state) = self.doc_state_mut() {
            let mut ra = state.read_aloud.take().unwrap_or_default();
            ra.voice = voice;
            state.read_aloud = Some(ra);
        }
        cx.notify();
    }

    pub(crate) fn docx_read_aloud_spoken_text(&self) -> Option<String> {
        self.doc_state().and_then(|s| s.read_aloud.as_ref()).filter(|ra| ra.open).map(|ra| ra.spoken_text.clone())
    }

    pub fn docx_read_aloud_panel(&mut self, cx: &mut Context<Self>) -> Option<SidebarPanel> {
        let ra = self.doc_state().and_then(|s| s.read_aloud.clone())?;
        if !ra.open {
            return None;
        }
        let speeds = [0.5f32, 0.75, 1.0, 1.25, 1.5, 2.0];
        let speed_row = crate::shell::chrome::SegmentControlRow::new(crate::shell::chrome::segment_control::Mode::Intrinsic).label(crate::shell::i18n::text("docx.read-aloud.speed"))
            .children(speeds.into_iter().map(|sp| crate::shell::chrome::segment_control::SegmentItem::label(
                SharedString::from(format!("ra-speed-{sp}")),crate::shell::chrome::number_text(format!("{sp}x")),(ra.speed-sp).abs()<0.01)
                .on_click(cx.listener(move |e,_,_,cx|e.docx_read_aloud_set_speed(sp,cx)))));

        let voices = [
            ReadAloudVoice::SystemDefault,
            ReadAloudVoice::KyokoJa,
            ReadAloudVoice::OtoyaJa,
            ReadAloudVoice::SamanthaEn,
            ReadAloudVoice::AlexEn,
        ];

        let body = v_flex()
            .gap_3()
            .p_3()
            .p_0().child(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(0xf8f9fa))
                    .child(div().text_sm().font_weight(FontWeight::BOLD).child(crate::shell::i18n::text("docx.read-aloud.speaking")))
                    .child(div().text_sm().child(ra.spoken_text.clone())),
            )
            .child(
                crate::shell::chrome::action_bar()
                    .action(
                        crate::shell::chrome::ActionDefinition::new("ra-play-pause-btn", if ra.playing {
                                crate::shell::i18n::text("docx.read-aloud.pause")
                            } else {
                                crate::shell::i18n::text("docx.read-aloud.play")
                            }, crate::shell::chrome::ActionButtonKind::Primary)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.docx_read_aloud_toggle_play(cx);
                            })),
                    )
                    .action(
                        crate::shell::chrome::ActionDefinition::new("ra-prev-btn", crate::shell::i18n::text("docx.read-aloud.prev"), crate::shell::chrome::ActionButtonKind::Normal)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.docx_read_aloud_prev(cx);
                            })),
                    )
                    .action(
                        crate::shell::chrome::ActionDefinition::new("ra-next-btn", crate::shell::i18n::text("docx.read-aloud.next"), crate::shell::chrome::ActionButtonKind::Normal)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.docx_read_aloud_next(cx);
                            })),
                    ),
            )
            .child(speed_row)
            .child(crate::shell::chrome::radio_group_row(
                crate::shell::i18n::text("docx.read-aloud.voice"),
                voices.into_iter().map(|v| crate::shell::chrome::radio_button(
                    SharedString::from(format!("ra-voice-{v:?}")),ra.voice == v,false,crate::shell::i18n::text(v.label_key()),
                    cx.listener(move |e,_,_,cx|e.docx_read_aloud_set_voice(v,cx)))),
            ))
            ;

        Some(SidebarPanel { title: crate::shell::i18n::text("docx.read-aloud.title"), body: body.into_any_element() })
    }
}

#[cfg(test)]
mod tests {
    use super::{mermaid_acc_title, picture_spoken_label};

    #[test]
    fn mermaid_marker_is_not_a_name_and_acc_title_is_spoken() {
        assert!(picture_spoken_label("__mermaid__", "pie\n  \"A\" : 1").is_some());
        assert!(picture_spoken_label("__mermaid__", "  ").is_none());
        assert!(picture_spoken_label("", "").is_none());
        assert!(picture_spoken_label("図", "").is_some());

        let source = "pie\naccTitle: \"売上構成\"\n  \"A\" : 1\n";
        assert_eq!(mermaid_acc_title(source).as_deref(), Some("売上構成"));
        assert_eq!(picture_spoken_label("__mermaid__", source).as_deref(), Some("売上構成"));
        assert_eq!(picture_spoken_label("__mermaid__", "pie\n  \"A\" : 1").as_deref(), Some("pie\n  \"A\" : 1"));
        assert_eq!(mermaid_acc_title("accTitle Sales mix\npie").as_deref(), Some("Sales mix"));
        assert_eq!(picture_spoken_label("図", "").as_deref(), Some("図"));
        assert_eq!(picture_spoken_label("__mermaid__", ""), None);
    }
}


