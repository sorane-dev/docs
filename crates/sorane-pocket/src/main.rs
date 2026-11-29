// SPDX-License-Identifier: AGPL-3.0-only
//! soraneDocs Pocket — Lightweight 320x170 Slint UI subset for M5Stack Cardputer Zero.

mod autosave;
mod doc;
mod ime;
mod office;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use slint::{ModelRc, VecModel};

use doc::{
    DEFAULT_WRAP_COLS, DirEntryItem, LoadedDocument, SearchHit, list_directory, load_document,
    search_sections,
};
use ime::{ImeAction, MicroIme};
use office::{DocxParaItem, OfficeKind, OfficeSession, PptxEditItem, SheetCell, col_name};

slint::include_modules!();

const BROWSER_VISIBLE_ROWS: usize = 7;
const VIEWER_VISIBLE_LINES: usize = 10;
const VIEWER_SEARCH_LINES: usize = 8;
const SHEET_ROWS: usize = 6;
const SHEET_COLS: usize = 4;
const OFFICE_LIST_ROWS: usize = 7;
const OFFICE_LIST_EDIT_ROWS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppMode {
    Browser = 0,
    Viewer = 1,
    Editor = 2,
    SheetEditor = 3,
    DocxEditor = 4,
    PptxEditor = 5,
}

struct AppState {
    mode: AppMode,
    cwd: PathBuf,
    entries: Vec<DirEntryItem>,
    selected: usize,
    browser_offset: usize,

    doc: Option<LoadedDocument>,
    section_idx: usize,
    scroll_line: usize,
    search_open: bool,
    search_query: String,
    search_hits: Vec<SearchHit>,
    hit_idx: usize,

    editor_dirty: bool,
    status_msg: String,

    // UX helpers: Micro-IME, Unsaved confirmation, Formula snippets
    ime: MicroIme,
    confirm_save: bool,
    snippet_open: bool,

    // Office editing session (XLSX / DOCX / PPTX)
    office: Option<OfficeSession>,
    sheets: Vec<String>,
    sheet_idx: usize,
    sheet_row_off: usize,
    sheet_col_off: usize,
    cursor_row: usize,
    cursor_col: usize,
    grid_cache: Vec<Vec<SheetCell>>,
    cell_editing: bool,

    docx_paras: Vec<DocxParaItem>,
    pptx_slide: usize,
    pptx_slide_count: usize,
    pptx_items: Vec<PptxEditItem>,
    office_selected: usize,
    office_offset: usize,
    item_editing: bool,
}

impl AppState {
    fn new(start_path: Option<PathBuf>) -> Self {
        let mut cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let mut initial_file = None;
        if let Some(p) = start_path {
            if p.is_dir() {
                cwd = p;
            } else if p.is_file() {
                if let Some(parent) = p.parent().filter(|par| !par.as_os_str().is_empty()) {
                    cwd = parent.to_path_buf();
                }
                initial_file = Some(p);
            }
        }

        let entries = list_directory(&cwd).unwrap_or_default();
        let mut state = Self {
            mode: AppMode::Browser,
            cwd,
            entries,
            selected: 0,
            browser_offset: 0,
            doc: None,
            section_idx: 0,
            scroll_line: 0,
            search_open: false,
            search_query: String::new(),
            search_hits: Vec::new(),
            hit_idx: 0,
            editor_dirty: false,
            status_msg: String::new(),
            ime: MicroIme::new(),
            confirm_save: false,
            snippet_open: false,
            office: None,
            sheets: Vec::new(),
            sheet_idx: 0,
            sheet_row_off: 0,
            sheet_col_off: 0,
            cursor_row: 0,
            cursor_col: 0,
            grid_cache: Vec::new(),
            cell_editing: false,
            docx_paras: Vec::new(),
            pptx_slide: 1,
            pptx_slide_count: 1,
            pptx_items: Vec::new(),
            office_selected: 0,
            office_offset: 0,
            item_editing: false,
        };

        if let Some(file) = initial_file {
            state.open_file(&file);
        }
        state
    }

    fn refresh_dir(&mut self) {
        match list_directory(&self.cwd) {
            Ok(entries) => {
                self.entries = entries;
                self.selected = 0;
                self.browser_offset = 0;
            }
            Err(err) => {
                self.status_msg = err;
            }
        }
    }

    fn open_file(&mut self, path: &Path) {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        if matches!(ext.as_deref(), Some("xlsx" | "xlsm" | "xlsb")) {
            if self.open_office_session(path) {
                return;
            }
        }

        match load_document(path, DEFAULT_WRAP_COLS) {
            Ok(mut doc) => {
                self.office = None;
                if doc.format.is_directly_editable() {
                    if let Some(recovered) = autosave::read_backup(&doc.path) {
                        if recovered != doc.raw_text {
                            doc.raw_text = recovered;
                            doc.sections = doc::paginate_markdown(&doc.raw_text, DEFAULT_WRAP_COLS, "Sec");
                            self.editor_dirty = true;
                            self.status_msg = "Recovered!".to_string();
                        } else {
                            self.status_msg.clear();
                        }
                    } else {
                        self.status_msg.clear();
                    }
                } else {
                    self.status_msg.clear();
                }
                self.doc = Some(doc);
                self.section_idx = 0;
                self.scroll_line = 0;
                self.search_open = false;
                self.search_hits.clear();
                self.hit_idx = 0;
                self.mode = AppMode::Viewer;
            }
            Err(err) => {
                self.status_msg = err;
            }
        }
    }

    fn open_office_session(&mut self, path: &Path) -> bool {
        match OfficeSession::open(path) {
            Ok(sess) => {
                let kind = sess.kind;
                self.office = Some(sess);
                self.status_msg.clear();
                match kind {
                    OfficeKind::Workbook => {
                        self.sheet_idx = 0;
                        self.sheet_row_off = 0;
                        self.sheet_col_off = 0;
                        self.cursor_row = 0;
                        self.cursor_col = 0;
                        self.cell_editing = false;
                        self.snippet_open = false;
                        if let Some(off) = &mut self.office {
                            self.sheets = off.sheet_names().unwrap_or_default();
                        }
                        self.reload_sheet_grid();
                        self.mode = AppMode::SheetEditor;
                    }
                    OfficeKind::Document => {
                        self.office_selected = 0;
                        self.office_offset = 0;
                        self.item_editing = false;
                        self.reload_docx_paras();
                        self.mode = AppMode::DocxEditor;
                    }
                    OfficeKind::Presentation => {
                        self.pptx_slide = 1;
                        self.office_selected = 0;
                        self.office_offset = 0;
                        self.item_editing = false;
                        if let Some(off) = &mut self.office {
                            self.pptx_slide_count = off.slide_count().unwrap_or(1).max(1);
                        }
                        self.reload_pptx_items();
                        self.mode = AppMode::PptxEditor;
                    }
                }
                true
            }
            Err(err) => {
                self.status_msg = err;
                false
            }
        }
    }

    fn reload_sheet_grid(&mut self) {
        let Some(sheet) = self.sheets.get(self.sheet_idx).cloned() else {
            self.grid_cache.clear();
            return;
        };
        if let Some(off) = &mut self.office {
            match off.read_grid(
                &sheet,
                self.sheet_row_off,
                self.sheet_col_off,
                SHEET_ROWS,
                SHEET_COLS,
            ) {
                Ok(grid) => self.grid_cache = grid,
                Err(err) => self.status_msg = err,
            }
        }
    }

    fn reload_docx_paras(&mut self) {
        if let Some(off) = &mut self.office {
            match off.list_paragraphs() {
                Ok(paras) => self.docx_paras = paras,
                Err(err) => self.status_msg = err,
            }
        }
    }

    fn reload_pptx_items(&mut self) {
        if let Some(off) = &mut self.office {
            match off.get_slide_items(self.pptx_slide) {
                Ok(items) => self.pptx_items = items,
                Err(err) => self.status_msg = err,
            }
        }
    }

    fn create_new_note(&mut self) {
        let mut idx = 1usize;
        let path = loop {
            let candidate = self.cwd.join(format!("note-{idx}.md"));
            if !candidate.exists() {
                break candidate;
            }
            idx += 1;
        };
        let initial = format!("# Note {idx}\n\n");
        if let Err(err) = std::fs::write(&path, &initial) {
            self.status_msg = format!("Create failed: {err}");
            return;
        }
        self.refresh_dir();
        self.open_file(&path);
        self.mode = AppMode::Editor;
        self.editor_dirty = false;
    }

    fn current_viewer_capacity(&self) -> usize {
        if self.search_open {
            VIEWER_SEARCH_LINES
        } else {
            VIEWER_VISIBLE_LINES
        }
    }

    fn current_section_len(&self) -> usize {
        self.doc
            .as_ref()
            .and_then(|d| d.sections.get(self.section_idx))
            .map(|s| s.lines.len())
            .unwrap_or(0)
    }

    fn active_cell_formula(&self) -> String {
        let r = self.cursor_row.saturating_sub(self.sheet_row_off);
        let c = self.cursor_col.saturating_sub(self.sheet_col_off);
        self.grid_cache
            .get(r)
            .and_then(|row| row.get(c))
            .map(|cell| cell.formula_or_raw.clone())
            .unwrap_or_default()
    }

    fn office_list_len(&self) -> usize {
        match self.mode {
            AppMode::DocxEditor => self.docx_paras.len(),
            AppMode::PptxEditor => self.pptx_items.len(),
            _ => 0,
        }
    }

    fn office_visible_rows(&self) -> usize {
        if self.item_editing {
            OFFICE_LIST_EDIT_ROWS
        } else {
            OFFICE_LIST_ROWS
        }
    }

    fn has_unsaved_changes(&self) -> bool {
        match self.mode {
            AppMode::Editor => self.editor_dirty,
            AppMode::SheetEditor | AppMode::DocxEditor | AppMode::PptxEditor => {
                self.office.as_ref().is_some_and(|o| o.dirty)
            }
            _ => false,
        }
    }

    fn sync_ui(&self, ui: &MainWindow) {
        ui.set_mode(self.mode as i32);
        ui.set_status_msg(self.status_msg.as_str().into());
        ui.set_ime_enabled(self.ime.enabled);
        ui.set_ime_bar(self.ime.footer_bar().unwrap_or_default().into());
        ui.set_confirm_save(self.confirm_save);
        ui.set_snippet_open(self.snippet_open);

        match self.mode {
            AppMode::Browser => {
                let dir_label = self
                    .cwd
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| self.cwd.to_string_lossy().into_owned());
                ui.set_header_badge("DIR".into());
                ui.set_header_title(dir_label.into());
                ui.set_header_meta(format!("{} items", self.entries.len()).into());
                ui.set_footer_hint("[↑↓]Sel [Ent]Open [Bksp]Up [n]New [q]Quit".into());

                let visible: Vec<FileItem> = self
                    .entries
                    .iter()
                    .skip(self.browser_offset)
                    .take(BROWSER_VISIBLE_ROWS)
                    .map(|e| FileItem {
                        name: e.name.as_str().into(),
                        badge: e.badge.as_str().into(),
                        is_dir: e.is_dir,
                    })
                    .collect();
                ui.set_file_items(ModelRc::new(VecModel::from(visible)));
                ui.set_selected_index(self.selected as i32);
                ui.set_browser_offset(self.browser_offset as i32);
            }
            AppMode::Viewer => {
                if let Some(doc) = &self.doc {
                    ui.set_header_badge(doc.format.badge().into());
                    ui.set_header_title(doc.file_name.as_str().into());
                    let total_sec = doc.sections.len().max(1);
                    let sec_title = doc
                        .sections
                        .get(self.section_idx)
                        .map(|s| s.title.as_str())
                        .unwrap_or("");
                    let meta = if !self.search_hits.is_empty() {
                        format!(
                            "{}/{} [{}/{}]",
                            self.section_idx + 1,
                            total_sec,
                            self.hit_idx + 1,
                            self.search_hits.len()
                        )
                    } else if !sec_title.is_empty() {
                        format!("{}/{} {}", self.section_idx + 1, total_sec, sec_title)
                    } else {
                        format!("{}/{}", self.section_idx + 1, total_sec)
                    };
                    ui.set_header_meta(meta.into());
                    ui.set_footer_hint("[↑↓]Scrl [←→]Sec [/]Find [e]Edit [Esc]Back".into());

                    let cap = self.current_viewer_capacity();
                    let lines = doc
                        .sections
                        .get(self.section_idx)
                        .map(|s| s.lines.as_slice())
                        .unwrap_or(&[]);
                    let total_lines = lines.len();
                    let slice: Vec<slint::SharedString> = lines
                        .iter()
                        .skip(self.scroll_line)
                        .take(cap)
                        .map(|s| s.as_str().into())
                        .collect();
                    ui.set_visible_lines(ModelRc::new(VecModel::from(slice)));

                    let max_scroll = total_lines.saturating_sub(cap);
                    let ratio = if max_scroll == 0 {
                        0.0
                    } else {
                        (self.scroll_line as f32 / max_scroll as f32).clamp(0.0, 1.0)
                    };
                    let thumb = if total_lines <= cap {
                        1.0
                    } else {
                        (cap as f32 / total_lines as f32).clamp(0.1, 1.0)
                    };
                    ui.set_scroll_ratio(ratio);
                    ui.set_thumb_ratio(thumb);
                    ui.set_search_open(self.search_open);

                    let hl = self
                        .search_hits
                        .get(self.hit_idx)
                        .filter(|h| h.section == self.section_idx)
                        .and_then(|h| h.line.checked_sub(self.scroll_line))
                        .filter(|&rel| rel < cap)
                        .map(|rel| rel as i32)
                        .unwrap_or(-1);
                    ui.set_highlight_line(hl);
                }
            }
            AppMode::Editor => {
                if let Some(doc) = &self.doc {
                    ui.set_header_badge("EDIT".into());
                    let title = if self.editor_dirty {
                        format!("{} *", doc.file_name)
                    } else {
                        doc.file_name.clone()
                    };
                    ui.set_header_title(title.into());
                    let chars = ui.get_editor_text().chars().count();
                    ui.set_header_meta(format!("{chars} ch").into());
                    ui.set_footer_hint("[Ctrl+S]Save [Ctrl+J]IME [Esc]Back".into());
                }
            }
            AppMode::SheetEditor => {
                if let Some(off) = &self.office {
                    ui.set_header_badge("XLSX".into());
                    let title = if off.dirty {
                        format!("{} *", off.file_name)
                    } else {
                        off.file_name.clone()
                    };
                    ui.set_header_title(title.into());
                    let sheet_name = self.sheets.get(self.sheet_idx).map(String::as_str).unwrap_or("");
                    ui.set_header_meta(
                        format!("{sheet_name} ({}/{})", self.sheet_idx + 1, self.sheets.len().max(1)).into(),
                    );
                    if self.cell_editing {
                        ui.set_footer_hint("[Ent]OK [Ctrl+P]Func [Ctrl+J]IME [Esc]Cancel".into());
                    } else {
                        ui.set_footer_hint("[↑↓←→]Mov [Ent]Edit [[]Sht [u]Undo [s]Sav [q]Bk".into());
                    }

                    let col_headers: Vec<slint::SharedString> = (0..SHEET_COLS)
                        .map(|c| col_name(self.sheet_col_off + c).into())
                        .collect();
                    ui.set_sheet_col_headers(ModelRc::new(VecModel::from(col_headers)));

                    let rows: Vec<SheetRowData> = (0..SHEET_ROWS)
                        .map(|r| {
                            let row_cells = self.grid_cache.get(r);
                            let get_c = |c: usize| -> slint::SharedString {
                                row_cells
                                    .and_then(|rc| rc.get(c))
                                    .map(|cell| cell.display.as_str())
                                    .unwrap_or("")
                                    .into()
                            };
                            SheetRowData {
                                row_label: format!("{}", self.sheet_row_off + r + 1).into(),
                                c0: get_c(0),
                                c1: get_c(1),
                                c2: get_c(2),
                                c3: get_c(3),
                            }
                        })
                        .collect();
                    ui.set_sheet_rows(ModelRc::new(VecModel::from(rows)));
                    ui.set_active_cell_row(self.cursor_row.saturating_sub(self.sheet_row_off) as i32);
                    ui.set_active_cell_col(self.cursor_col.saturating_sub(self.sheet_col_off) as i32);
                    ui.set_active_cell_addr(
                        format!("{}{}", col_name(self.cursor_col), self.cursor_row + 1).into(),
                    );
                    if !self.cell_editing {
                        ui.set_cell_formula_text(self.active_cell_formula().into());
                    }
                    ui.set_cell_editing(self.cell_editing);
                }
            }
            AppMode::DocxEditor => {
                if let Some(off) = &self.office {
                    ui.set_header_badge("DOCX".into());
                    let title = if off.dirty {
                        format!("{} *", off.file_name)
                    } else {
                        off.file_name.clone()
                    };
                    ui.set_header_title(title.into());
                    ui.set_header_meta(
                        format!("P {}/{}", self.office_selected + 1, self.docx_paras.len().max(1)).into(),
                    );
                    if self.item_editing {
                        ui.set_footer_hint("[Ent]Apply [Ctrl+J]IME [Esc]Cancel".into());
                    } else {
                        ui.set_footer_hint("[↑↓]Sel [Ent]Edit [n]New [u]Undo [s]Sav [q]Bk".into());
                    }

                    let cap = self.office_visible_rows();
                    let items: Vec<OfficeListItem> = self
                        .docx_paras
                        .iter()
                        .skip(self.office_offset)
                        .take(cap)
                        .map(|p| OfficeListItem {
                            badge: if p.style.is_empty() {
                                format!("P{}", p.index + 1).into()
                            } else {
                                p.style.chars().take(5).collect::<String>().into()
                            },
                            text: if p.text.is_empty() {
                                "(empty)".into()
                            } else {
                                p.text.as_str().into()
                            },
                        })
                        .collect();
                    ui.set_office_items(ModelRc::new(VecModel::from(items)));
                    ui.set_office_selected(self.office_selected as i32);
                    ui.set_office_offset(self.office_offset as i32);
                    ui.set_item_editing(self.item_editing);
                }
            }
            AppMode::PptxEditor => {
                if let Some(off) = &self.office {
                    ui.set_header_badge("PPTX".into());
                    let title = if off.dirty {
                        format!("{} *", off.file_name)
                    } else {
                        off.file_name.clone()
                    };
                    ui.set_header_title(title.into());
                    ui.set_header_meta(format!("Sld {}/{}", self.pptx_slide, self.pptx_slide_count).into());
                    if self.item_editing {
                        ui.set_footer_hint("[Ent]Apply [Ctrl+J]IME [Esc]Cancel".into());
                    } else {
                        ui.set_footer_hint("[←→]Sld [↑↓]Itm [Ent]Edit [a]Add [s]Sav [q]Bk".into());
                    }

                    let cap = self.office_visible_rows();
                    let items: Vec<OfficeListItem> = self
                        .pptx_items
                        .iter()
                        .skip(self.office_offset)
                        .take(cap)
                        .map(|it| OfficeListItem {
                            badge: it.label.chars().take(5).collect::<String>().into(),
                            text: if it.text.is_empty() {
                                "(empty)".into()
                            } else {
                                it.text.as_str().into()
                            },
                        })
                        .collect();
                    ui.set_office_items(ModelRc::new(VecModel::from(items)));
                    ui.set_office_selected(self.office_selected as i32);
                    ui.set_office_offset(self.office_offset as i32);
                    ui.set_item_editing(self.item_editing);
                }
            }
        }
    }
}

fn append_to_active_input(s: &AppState, ui: &MainWindow, text: &str) {
    if s.search_open {
        let mut cur = ui.get_search_query().to_string();
        cur.push_str(text);
        ui.set_search_query(cur.into());
    } else if s.mode == AppMode::Editor {
        let mut cur = ui.get_editor_text().to_string();
        cur.push_str(text);
        ui.set_editor_text(cur.into());
    } else if s.mode == AppMode::SheetEditor && s.cell_editing {
        let mut cur = ui.get_cell_formula_text().to_string();
        cur.push_str(text);
        ui.set_cell_formula_text(cur.into());
    } else if (s.mode == AppMode::DocxEditor || s.mode == AppMode::PptxEditor) && s.item_editing {
        let mut cur = ui.get_item_edit_text().to_string();
        cur.push_str(text);
        ui.set_item_edit_text(cur.into());
    }
}

fn main() -> Result<(), slint::PlatformError> {
    let start_arg = std::env::args_os().nth(1).map(PathBuf::from);
    let ui = MainWindow::new()?;
    let state = Rc::new(RefCell::new(AppState::new(start_arg)));

    state.borrow().sync_ui(&ui);
    if state.borrow().mode == AppMode::Editor {
        let text = state
            .borrow()
            .doc
            .as_ref()
            .map(|d| d.raw_text.clone())
            .unwrap_or_default();
        ui.set_editor_text(text.into());
        ui.invoke_focus_editor();
    } else {
        ui.invoke_focus_root();
    }

    let ui_weak = ui.as_weak();
    let st = Rc::clone(&state);
    ui.on_ime_key(move |key_text, is_enter, is_backspace, is_escape, is_tab| {
        let Some(ui) = ui_weak.upgrade() else { return false };
        let mut s = st.borrow_mut();
        match s.ime.handle_key(key_text.as_str(), is_enter, is_backspace, is_escape, is_tab) {
            ImeAction::PassThrough => false,
            ImeAction::Consumed => {
                s.sync_ui(&ui);
                true
            }
            ImeAction::Commit(committed) => {
                append_to_active_input(&s, &ui, &committed);
                if s.mode == AppMode::Editor {
                    s.editor_dirty = true;
                    if let Some(doc) = &s.doc {
                        let txt = ui.get_editor_text().to_string();
                        let _ = autosave::write_text_backup(&doc.path, &txt);
                    }
                }
                s.sync_ui(&ui);
                true
            }
        }
    });

    let ui_weak = ui.as_weak();
    let st = Rc::clone(&state);
    ui.on_key_action(move |action| {
        let Some(ui) = ui_weak.upgrade() else { return };
        let mut s = st.borrow_mut();
        s.status_msg.clear();

        match action.as_str() {
            "toggle-ime" => {
                let on = s.ime.toggle();
                s.status_msg = if on { "IME: あ".to_string() } else { "IME: A".to_string() };
            }
            "toggle-snippet" => {
                s.snippet_open = !s.snippet_open;
            }
            "snippet-1" | "snippet-2" | "snippet-3" | "snippet-4" | "snippet-5" | "snippet-6" => {
                let snip = match action.as_str() {
                    "snippet-1" => "=SUM(",
                    "snippet-2" => "=AVERAGE(",
                    "snippet-3" => "=IF(",
                    "snippet-4" => ":",
                    "snippet-5" => "(",
                    "snippet-6" => ")",
                    _ => "",
                };
                append_to_active_input(&s, &ui, snip);
                s.snippet_open = false;
            }
            "confirm-yes" => {
                s.confirm_save = false;
                if s.mode == AppMode::Editor {
                    let text_str = ui.get_editor_text().to_string();
                    if let Some(path) = s.doc.as_ref().map(|d| d.path.clone()) {
                        if std::fs::write(&path, &text_str).is_ok() {
                            autosave::clear_backup(&path);
                            s.editor_dirty = false;
                            if let Ok(reloaded) = load_document(&path, DEFAULT_WRAP_COLS) {
                                s.doc = Some(reloaded);
                            }
                        }
                    }
                    s.mode = AppMode::Viewer;
                    s.sync_ui(&ui);
                    ui.invoke_focus_root();
                    return;
                } else if let Some(off) = &mut s.office {
                    if let Err(err) = off.save() {
                        s.status_msg = err;
                        s.sync_ui(&ui);
                        return;
                    }
                    s.office = None;
                    s.mode = AppMode::Browser;
                    s.refresh_dir();
                }
            }
            "confirm-no" => {
                s.confirm_save = false;
                if s.mode == AppMode::Editor {
                    if let Some(path) = s.doc.as_ref().map(|d| d.path.clone()) {
                        autosave::clear_backup(&path);
                    }
                    s.editor_dirty = false;
                    s.mode = AppMode::Viewer;
                    s.sync_ui(&ui);
                    ui.invoke_focus_root();
                    return;
                } else {
                    s.office = None;
                    s.mode = AppMode::Browser;
                    s.refresh_dir();
                }
            }
            "confirm-cancel" => {
                s.confirm_save = false;
                if s.mode == AppMode::Editor {
                    s.sync_ui(&ui);
                    ui.invoke_focus_editor();
                    return;
                }
            }
            "up" => {
                if s.selected > 0 {
                    s.selected -= 1;
                    if s.selected < s.browser_offset {
                        s.browser_offset = s.selected;
                    }
                }
            }
            "down" => {
                if s.selected + 1 < s.entries.len() {
                    s.selected += 1;
                    if s.selected >= s.browser_offset + BROWSER_VISIBLE_ROWS {
                        s.browser_offset = s.selected + 1 - BROWSER_VISIBLE_ROWS;
                    }
                }
            }
            "open" => {
                if let Some(entry) = s.entries.get(s.selected).cloned() {
                    if entry.is_dir {
                        s.cwd = entry.path;
                        s.refresh_dir();
                    } else {
                        s.open_file(&entry.path);
                    }
                }
            }
            "up-dir" => {
                if let Some(parent) = s.cwd.parent().map(Path::to_path_buf) {
                    s.cwd = parent;
                    s.refresh_dir();
                }
            }
            "new-md" => {
                s.create_new_note();
                if s.mode == AppMode::Editor {
                    let text = s
                        .doc
                        .as_ref()
                        .map(|d| d.raw_text.clone())
                        .unwrap_or_default();
                    ui.set_editor_text(text.into());
                    s.sync_ui(&ui);
                    ui.invoke_focus_editor();
                    return;
                }
            }
            "quit" => {
                let _ = slint::quit_event_loop();
                return;
            }
            "scroll-up" => {
                if s.scroll_line > 0 {
                    s.scroll_line -= 1;
                }
            }
            "scroll-down" => {
                let cap = s.current_viewer_capacity();
                let max_scroll = s.current_section_len().saturating_sub(cap);
                if s.scroll_line < max_scroll {
                    s.scroll_line += 1;
                }
            }
            "page-up" => {
                let cap = s.current_viewer_capacity();
                s.scroll_line = s.scroll_line.saturating_sub(cap);
            }
            "page-down" => {
                let cap = s.current_viewer_capacity();
                let max_scroll = s.current_section_len().saturating_sub(cap);
                s.scroll_line = (s.scroll_line + cap).min(max_scroll);
            }
            "prev-sec" => {
                if s.section_idx > 0 {
                    s.section_idx -= 1;
                    s.scroll_line = 0;
                }
            }
            "next-sec" => {
                let total = s.doc.as_ref().map(|d| d.sections.len()).unwrap_or(0);
                if s.section_idx + 1 < total {
                    s.section_idx += 1;
                    s.scroll_line = 0;
                }
            }
            "open-search" => {
                s.search_open = true;
                s.sync_ui(&ui);
                ui.invoke_focus_search();
                return;
            }
            "close-search" => {
                s.search_open = false;
                s.ime.clear();
                s.sync_ui(&ui);
                ui.invoke_focus_root();
                return;
            }
            "next-hit" => {
                if !s.search_hits.is_empty() {
                    s.hit_idx = (s.hit_idx + 1) % s.search_hits.len();
                    let hit = s.search_hits[s.hit_idx];
                    s.section_idx = hit.section;
                    s.scroll_line = hit.line.saturating_sub(2);
                }
            }
            "edit" => {
                if let Some(doc) = s.doc.clone() {
                    let ext = doc
                        .path
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(str::to_ascii_lowercase);
                    if matches!(
                        ext.as_deref(),
                        Some("docx" | "docm" | "pptx" | "pptm" | "ppsx" | "xlsx" | "xlsm" | "xlsb")
                    ) {
                        if s.open_office_session(&doc.path) {
                            s.sync_ui(&ui);
                            ui.invoke_focus_root();
                            return;
                        }
                    }
                    if !doc.format.is_directly_editable() {
                        let md_path = doc.path.with_extension("pocket.md");
                        if !md_path.exists() {
                            if let Err(err) = std::fs::write(&md_path, &doc.raw_text) {
                                s.status_msg = format!("Export err: {err}");
                                s.sync_ui(&ui);
                                return;
                            }
                        }
                        if let Ok(new_doc) = load_document(&md_path, DEFAULT_WRAP_COLS) {
                            s.doc = Some(new_doc);
                        }
                    }
                    if let Some(cur) = &s.doc {
                        ui.set_editor_text(cur.raw_text.as_str().into());
                    }
                    s.mode = AppMode::Editor;
                    s.sync_ui(&ui);
                    ui.invoke_focus_editor();
                    return;
                }
            }
            "exit-edit" => {
                s.ime.clear();
                if s.has_unsaved_changes() {
                    s.confirm_save = true;
                    s.sync_ui(&ui);
                    ui.invoke_focus_root();
                    return;
                }
                s.mode = AppMode::Viewer;
                s.sync_ui(&ui);
                ui.invoke_focus_root();
                return;
            }
            "back" => {
                s.ime.clear();
                if s.has_unsaved_changes() {
                    s.confirm_save = true;
                    s.sync_ui(&ui);
                    return;
                }
                s.office = None;
                s.mode = AppMode::Browser;
                s.refresh_dir();
            }
            // --- Sheet Editor actions ---
            "cell-up" => {
                if s.cursor_row > 0 {
                    s.cursor_row -= 1;
                    if s.cursor_row < s.sheet_row_off {
                        s.sheet_row_off = s.cursor_row;
                        s.reload_sheet_grid();
                    }
                }
            }
            "cell-down" => {
                s.cursor_row += 1;
                if s.cursor_row >= s.sheet_row_off + SHEET_ROWS {
                    s.sheet_row_off = s.cursor_row + 1 - SHEET_ROWS;
                    s.reload_sheet_grid();
                }
            }
            "cell-left" => {
                if s.cursor_col > 0 {
                    s.cursor_col -= 1;
                    if s.cursor_col < s.sheet_col_off {
                        s.sheet_col_off = s.cursor_col;
                        s.reload_sheet_grid();
                    }
                }
            }
            "cell-right" => {
                s.cursor_col += 1;
                if s.cursor_col >= s.sheet_col_off + SHEET_COLS {
                    s.sheet_col_off = s.cursor_col + 1 - SHEET_COLS;
                    s.reload_sheet_grid();
                }
            }
            "prev-sheet" => {
                if s.sheet_idx > 0 {
                    s.sheet_idx -= 1;
                    s.sheet_row_off = 0;
                    s.sheet_col_off = 0;
                    s.cursor_row = 0;
                    s.cursor_col = 0;
                    s.reload_sheet_grid();
                }
            }
            "next-sheet" => {
                if s.sheet_idx + 1 < s.sheets.len() {
                    s.sheet_idx += 1;
                    s.sheet_row_off = 0;
                    s.sheet_col_off = 0;
                    s.cursor_row = 0;
                    s.cursor_col = 0;
                    s.reload_sheet_grid();
                }
            }
            "cell-edit" => {
                s.cell_editing = true;
                s.snippet_open = false;
                ui.set_cell_formula_text(s.active_cell_formula().into());
                s.sync_ui(&ui);
                ui.invoke_focus_cell_input();
                return;
            }
            "cancel-cell-edit" => {
                s.cell_editing = false;
                s.snippet_open = false;
                s.ime.clear();
                s.sync_ui(&ui);
                ui.invoke_focus_root();
                return;
            }
            // --- DOCX / PPTX Editor actions ---
            "item-up" => {
                if s.office_selected > 0 {
                    s.office_selected -= 1;
                    if s.office_selected < s.office_offset {
                        s.office_offset = s.office_selected;
                    }
                }
            }
            "item-down" => {
                let len = s.office_list_len();
                let vis = s.office_visible_rows();
                if s.office_selected + 1 < len {
                    s.office_selected += 1;
                    if s.office_selected >= s.office_offset + vis {
                        s.office_offset = s.office_selected + 1 - vis;
                    }
                }
            }
            "prev-slide" => {
                if s.mode == AppMode::PptxEditor && s.pptx_slide > 1 {
                    s.pptx_slide -= 1;
                    s.office_selected = 0;
                    s.office_offset = 0;
                    s.reload_pptx_items();
                }
            }
            "next-slide" => {
                if s.mode == AppMode::PptxEditor && s.pptx_slide < s.pptx_slide_count {
                    s.pptx_slide += 1;
                    s.office_selected = 0;
                    s.office_offset = 0;
                    s.reload_pptx_items();
                }
            }
            "item-edit" => {
                let text = match s.mode {
                    AppMode::DocxEditor => s.docx_paras.get(s.office_selected).map(|p| p.text.clone()),
                    AppMode::PptxEditor => s.pptx_items.get(s.office_selected).map(|i| i.text.clone()),
                    _ => None,
                };
                if let Some(t) = text {
                    s.item_editing = true;
                    ui.set_item_edit_text(t.into());
                    s.sync_ui(&ui);
                    ui.invoke_focus_item_input();
                    return;
                }
            }
            "cancel-item-edit" => {
                s.item_editing = false;
                s.ime.clear();
                s.sync_ui(&ui);
                ui.invoke_focus_root();
                return;
            }
            "item-add" => {
                if s.mode == AppMode::DocxEditor {
                    let target = s.docx_paras.get(s.office_selected).map(|p| p.index).unwrap_or(0);
                    if let Some(off) = &mut s.office {
                        match off.insert_paragraph_after(target, "") {
                            Ok(new_idx) => {
                                s.reload_docx_paras();
                                s.office_selected = new_idx.min(s.docx_paras.len().saturating_sub(1));
                                s.status_msg = "Added para".to_string();
                            }
                            Err(err) => s.status_msg = err,
                        }
                    }
                } else if s.mode == AppMode::PptxEditor {
                    if let Some(off) = &mut s.office {
                        match off.add_slide() {
                            Ok(new_slide) => {
                                s.pptx_slide_count = off.slide_count().unwrap_or(new_slide).max(1);
                                s.pptx_slide = new_slide;
                                s.office_selected = 0;
                                s.office_offset = 0;
                                s.reload_pptx_items();
                                s.status_msg = "Added slide".to_string();
                            }
                            Err(err) => s.status_msg = err,
                        }
                    }
                }
            }
            "office-undo" => {
                if let Some(off) = &mut s.office {
                    match off.undo() {
                        Ok(true) => {
                            s.status_msg = "Undone".to_string();
                            match s.mode {
                                AppMode::SheetEditor => s.reload_sheet_grid(),
                                AppMode::DocxEditor => s.reload_docx_paras(),
                                AppMode::PptxEditor => s.reload_pptx_items(),
                                _ => {}
                            }
                        }
                        Ok(false) => s.status_msg = "Nothing to undo".to_string(),
                        Err(err) => s.status_msg = err,
                    }
                }
            }
            "office-save" => {
                if let Some(off) = &mut s.office {
                    match off.save() {
                        Ok(()) => s.status_msg = "Saved!".to_string(),
                        Err(err) => s.status_msg = err,
                    }
                }
            }
            _ => {}
        }
        s.sync_ui(&ui);
    });

    let ui_weak = ui.as_weak();
    let st = Rc::clone(&state);
    ui.on_search_submit(move |query| {
        let Some(ui) = ui_weak.upgrade() else { return };
        let mut s = st.borrow_mut();
        s.search_query = query.to_string();
        s.search_open = false;
        s.ime.clear();
        if let Some(doc) = &s.doc {
            s.search_hits = search_sections(&doc.sections, &s.search_query);
            s.hit_idx = 0;
            if let Some(first) = s.search_hits.first().copied() {
                s.section_idx = first.section;
                s.scroll_line = first.line.saturating_sub(2);
                s.status_msg = format!("{} hits", s.search_hits.len());
            } else {
                s.status_msg = "Not found".to_string();
            }
        }
        s.sync_ui(&ui);
        ui.invoke_focus_root();
    });

    let ui_weak = ui.as_weak();
    let st = Rc::clone(&state);
    ui.on_save_editor(move |text| {
        let Some(ui) = ui_weak.upgrade() else { return };
        let mut s = st.borrow_mut();
        let text_str = text.to_string();
        let path_opt = s.doc.as_ref().map(|d| d.path.clone());
        if let Some(path) = path_opt {
            match std::fs::write(&path, &text_str) {
                Ok(()) => {
                    autosave::clear_backup(&path);
                    s.editor_dirty = false;
                    s.status_msg = "Saved!".to_string();
                    if let Ok(reloaded) = load_document(&path, DEFAULT_WRAP_COLS) {
                        s.doc = Some(reloaded);
                    }
                }
                Err(err) => {
                    s.status_msg = format!("Save err: {err}");
                }
            }
        }
        s.sync_ui(&ui);
    });

    let ui_weak = ui.as_weak();
    let st = Rc::clone(&state);
    ui.on_editor_changed(move || {
        let Some(ui) = ui_weak.upgrade() else { return };
        let mut s = st.borrow_mut();
        s.editor_dirty = true;
        if let Some(doc) = &s.doc {
            let txt = ui.get_editor_text().to_string();
            let _ = autosave::write_text_backup(&doc.path, &txt);
        }
        s.sync_ui(&ui);
    });

    let ui_weak = ui.as_weak();
    let st = Rc::clone(&state);
    ui.on_cell_submit(move |val| {
        let Some(ui) = ui_weak.upgrade() else { return };
        let mut s = st.borrow_mut();
        s.cell_editing = false;
        s.snippet_open = false;
        s.ime.clear();
        let sheet_opt = s.sheets.get(s.sheet_idx).cloned();
        let row = s.cursor_row;
        let col = s.cursor_col;
        if let (Some(sheet), Some(off)) = (sheet_opt, &mut s.office) {
            match off.set_cell(&sheet, row, col, val.as_str()) {
                Ok(()) => {
                    s.reload_sheet_grid();
                }
                Err(err) => {
                    s.status_msg = err;
                }
            }
        }
        s.sync_ui(&ui);
        ui.invoke_focus_root();
    });

    let ui_weak = ui.as_weak();
    let st = Rc::clone(&state);
    ui.on_item_submit(move |text| {
        let Some(ui) = ui_weak.upgrade() else { return };
        let mut s = st.borrow_mut();
        s.item_editing = false;
        s.ime.clear();
        let mode = s.mode;
        let sel = s.office_selected;
        let slide = s.pptx_slide;
        if mode == AppMode::DocxEditor {
            let p_idx = s.docx_paras.get(sel).map(|p| p.index);
            if let (Some(idx), Some(off)) = (p_idx, &mut s.office) {
                match off.set_paragraph_text(idx, text.as_str()) {
                    Ok(()) => s.reload_docx_paras(),
                    Err(err) => s.status_msg = err,
                }
            }
        } else if mode == AppMode::PptxEditor {
            let item = s.pptx_items.get(sel).cloned();
            if let (Some(it), Some(off)) = (item, &mut s.office) {
                let res = if it.is_notes {
                    off.set_notes(slide, text.as_str())
                } else {
                    off.set_shape_text(slide, it.shape_id, text.as_str())
                };
                match res {
                    Ok(()) => s.reload_pptx_items(),
                    Err(err) => s.status_msg = err,
                }
            }
        }
        s.sync_ui(&ui);
        ui.invoke_focus_root();
    });

    ui.run()
}
