// SPDX-License-Identifier: AGPL-3.0-only
//! Headless Office editing session (XLSX, DOCX, PPTX) backed by `ibis-doc-service`.

use std::path::{Path, PathBuf};

use ibis_doc_service::{Limits, Service};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfficeKind {
    Workbook,
    Document,
    Presentation,
}

#[derive(Debug, Clone)]
pub struct SheetCell {
    pub display: String,
    pub formula_or_raw: String,
}

#[derive(Debug, Clone)]
pub struct DocxParaItem {
    pub index: usize,
    pub style: String,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct PptxEditItem {
    pub is_notes: bool,
    pub shape_id: u64,
    pub label: String,
    pub text: String,
}

pub struct OfficeSession {
    service: Service,
    document_id: String,
    pub path: PathBuf,
    pub file_name: String,
    pub kind: OfficeKind,
    pub dirty: bool,
}

impl OfficeSession {
    pub fn open(path: &Path) -> Result<Self, String> {
        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|e| e.to_string())?
                .join(path)
        };
        let parent = abs
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();

        let mut service = Service::new(&[parent], false, Limits::default());
        let res = service
            .call("app_open_document", &json!({ "path": abs.to_string_lossy() }))
            .map_err(|e| e.message)?;

        let document_id = res["document_id"]
            .as_str()
            .ok_or_else(|| "Missing document_id".to_string())?
            .to_string();
        let kind_str = res["kind"].as_str().unwrap_or("");
        let kind = match kind_str {
            "xlsx" | "workbook" => OfficeKind::Workbook,
            "docx" | "document" => OfficeKind::Document,
            "pptx" | "presentation" => OfficeKind::Presentation,
            other => return Err(format!("Unsupported Office kind: {other}")),
        };
        let file_name = abs
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "untitled".to_string());

        Ok(Self {
            service,
            document_id,
            path: abs,
            file_name,
            kind,
            dirty: false,
        })
    }

    pub fn save(&mut self) -> Result<(), String> {
        self.service
            .call(
                "app_save_document",
                &json!({
                    "document_id": self.document_id,
                    "path": self.path.to_string_lossy(),
                    "overwrite": true,
                }),
            )
            .map_err(|e| e.message)?;
        self.dirty = false;
        Ok(())
    }

    pub fn undo(&mut self) -> Result<bool, String> {
        let res = self
            .service
            .call(
                "app_undo_document",
                &json!({ "document_id": self.document_id, "count": 1 }),
            )
            .map_err(|e| e.message)?;
        let undone = res["undone"].as_u64().unwrap_or(0) > 0;
        Ok(undone)
    }

    // --- Workbook (XLSX / CSV) ---

    pub fn sheet_names(&mut self) -> Result<Vec<String>, String> {
        let res = self
            .service
            .call("xlsx_list_sheets", &json!({ "document_id": self.document_id }))
            .map_err(|e| e.message)?;
        let arr = res["sheets"]
            .as_array()
            .ok_or_else(|| "Missing sheets array".to_string())?;
        Ok(arr
            .iter()
            .filter_map(|s| s["name"].as_str().map(str::to_string))
            .collect())
    }

    pub fn read_grid(
        &mut self,
        sheet: &str,
        start_row: usize,
        start_col: usize,
        rows: usize,
        cols: usize,
    ) -> Result<Vec<Vec<SheetCell>>, String> {
        let r1 = start_row + 1;
        let r2 = start_row + rows;
        let c1 = col_name(start_col);
        let c2 = col_name(start_col + cols.saturating_sub(1));
        let range = format!("{c1}{r1}:{c2}{r2}");

        let val_res = self
            .service
            .call(
                "xlsx_get_cells",
                &json!({
                    "document_id": self.document_id,
                    "sheet": sheet,
                    "range": range,
                    "kind": "value",
                }),
            )
            .map_err(|e| e.message)?;

        let fml_res = self
            .service
            .call(
                "xlsx_get_cells",
                &json!({
                    "document_id": self.document_id,
                    "sheet": sheet,
                    "range": range,
                    "kind": "formula",
                }),
            )
            .map_err(|e| e.message)?;

        let val_rows = val_res["rows"].as_array();
        let fml_rows = fml_res["rows"].as_array();

        let mut grid = Vec::with_capacity(rows);
        for r in 0..rows {
            let mut row_cells = Vec::with_capacity(cols);
            for c in 0..cols {
                let v = val_rows
                    .and_then(|rs| rs.get(r))
                    .and_then(|row| row.as_array())
                    .and_then(|cells| cells.get(c))
                    .unwrap_or(&Value::Null);
                let f = fml_rows
                    .and_then(|rs| rs.get(r))
                    .and_then(|row| row.as_array())
                    .and_then(|cells| cells.get(c))
                    .unwrap_or(&Value::Null);
                row_cells.push(SheetCell {
                    display: format_cell_value(v),
                    formula_or_raw: format_cell_value(f),
                });
            }
            grid.push(row_cells);
        }
        Ok(grid)
    }

    pub fn set_cell(&mut self, sheet: &str, row: usize, col: usize, input: &str) -> Result<(), String> {
        let addr = format!("{}{}", col_name(col), row + 1);
        let val = parse_cell_input(input);
        self.service
            .call(
                "xlsx_set_cells",
                &json!({
                    "document_id": self.document_id,
                    "sheet": sheet,
                    "range": addr,
                    "values": val,
                }),
            )
            .map_err(|e| e.message)?;
        self.dirty = true;
        Ok(())
    }

    // --- Document (DOCX) ---

    pub fn list_paragraphs(&mut self) -> Result<Vec<DocxParaItem>, String> {
        let mut all = Vec::new();
        let mut offset = 0usize;
        loop {
            let res = self
                .service
                .call(
                    "docx_list_paragraphs",
                    &json!({
                        "document_id": self.document_id,
                        "offset": offset,
                        "limit": 200,
                    }),
                )
                .map_err(|e| e.message)?;
            let arr = res["paragraphs"]
                .as_array()
                .ok_or_else(|| "Missing paragraphs".to_string())?;
            for p in arr {
                all.push(DocxParaItem {
                    index: p["paragraph"].as_u64().unwrap_or(0) as usize,
                    style: p["style"].as_str().unwrap_or("").to_string(),
                    text: p["text"].as_str().unwrap_or("").to_string(),
                });
            }
            if let Some(next) = res["next_offset"].as_u64() {
                offset = next as usize;
            } else {
                break;
            }
        }
        Ok(all)
    }

    pub fn set_paragraph_text(&mut self, paragraph: usize, text: &str) -> Result<(), String> {
        self.service
            .call(
                "docx_set_paragraph_text",
                &json!({
                    "document_id": self.document_id,
                    "paragraph": paragraph,
                    "text": text,
                }),
            )
            .map_err(|e| e.message)?;
        self.dirty = true;
        Ok(())
    }

    pub fn insert_paragraph_after(&mut self, paragraph: usize, text: &str) -> Result<usize, String> {
        let res = self
            .service
            .call(
                "docx_insert_paragraph",
                &json!({
                    "document_id": self.document_id,
                    "paragraph": paragraph,
                    "position": "after",
                    "text": text,
                }),
            )
            .map_err(|e| e.message)?;
        self.dirty = true;
        Ok(res["paragraph"].as_u64().unwrap_or((paragraph + 1) as u64) as usize)
    }

    // --- Presentation (PPTX) ---

    pub fn slide_count(&mut self) -> Result<usize, String> {
        let res = self
            .service
            .call("pptx_list_slides", &json!({ "document_id": self.document_id }))
            .map_err(|e| e.message)?;
        Ok(res["slides"].as_array().map(|a| a.len()).unwrap_or(0))
    }

    pub fn get_slide_items(&mut self, slide_num: usize) -> Result<Vec<PptxEditItem>, String> {
        let res = self
            .service
            .call(
                "pptx_get_slide",
                &json!({ "document_id": self.document_id, "slide": slide_num }),
            )
            .map_err(|e| e.message)?;
        let mut items = Vec::new();
        if let Some(shapes) = res["shapes"].as_array() {
            for s in shapes {
                let shape_id = s["shape_id"].as_u64().unwrap_or(0);
                let kind = s["kind"].as_str().unwrap_or("shape");
                let text = s["text"].as_str().unwrap_or("").to_string();
                let name = s["name"].as_str().unwrap_or("");
                let label = if name.is_empty() {
                    format!("{kind}#{shape_id}")
                } else {
                    name.to_string()
                };
                if !text.is_empty() || matches!(kind, "text" | "placeholder" | "shape") {
                    items.push(PptxEditItem {
                        is_notes: false,
                        shape_id,
                        label,
                        text,
                    });
                }
            }
        }
        let notes_res = self
            .service
            .call(
                "pptx_get_notes",
                &json!({ "document_id": self.document_id, "slide": slide_num }),
            )
            .map_err(|e| e.message)?;
        let notes_text = notes_res["notes"].as_str().unwrap_or("").to_string();
        items.push(PptxEditItem {
            is_notes: true,
            shape_id: 0,
            label: "Notes".to_string(),
            text: notes_text,
        });
        Ok(items)
    }

    pub fn set_shape_text(&mut self, slide_num: usize, shape_id: u64, text: &str) -> Result<(), String> {
        self.service
            .call(
                "pptx_set_shape_text",
                &json!({
                    "document_id": self.document_id,
                    "slide": slide_num,
                    "shape": shape_id,
                    "text": text,
                }),
            )
            .map_err(|e| e.message)?;
        self.dirty = true;
        Ok(())
    }

    pub fn set_notes(&mut self, slide_num: usize, text: &str) -> Result<(), String> {
        self.service
            .call(
                "pptx_set_notes",
                &json!({
                    "document_id": self.document_id,
                    "slide": slide_num,
                    "text": text,
                }),
            )
            .map_err(|e| e.message)?;
        self.dirty = true;
        Ok(())
    }

    pub fn add_slide(&mut self) -> Result<usize, String> {
        let res = self
            .service
            .call("pptx_add_slide", &json!({ "document_id": self.document_id }))
            .map_err(|e| e.message)?;
        self.dirty = true;
        Ok(res["slide"].as_u64().unwrap_or(1) as usize)
    }
}

pub fn col_name(mut col: usize) -> String {
    let mut chars = Vec::new();
    loop {
        chars.push((b'A' + (col % 26) as u8) as char);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    chars.into_iter().rev().collect()
}

fn format_cell_value(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(f) = n.as_f64() {
                if f.is_finite() && f.fract() == 0.0 && f.abs() < 1e15 {
                    format!("{f:.0}")
                } else {
                    n.to_string()
                }
            } else {
                n.to_string()
            }
        }
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn parse_cell_input(input: &str) -> Value {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Value::Null;
    }
    if trimmed.starts_with('=') {
        return Value::String(trimmed.to_string());
    }
    if trimmed.eq_ignore_ascii_case("true") {
        return Value::Bool(true);
    }
    if trimmed.eq_ignore_ascii_case("false") {
        return Value::Bool(false);
    }
    if let Ok(i) = trimmed.parse::<i64>() {
        return json!(i);
    }
    if let Ok(f) = trimmed.parse::<f64>() {
        if f.is_finite() {
            return json!(f);
        }
    }
    Value::String(input.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn col_name_converts_indices() {
        assert_eq!(col_name(0), "A");
        assert_eq!(col_name(25), "Z");
        assert_eq!(col_name(26), "AA");
        assert_eq!(col_name(27), "AB");
    }

    fn sample_copy(name: &str, tag: &str) -> (PathBuf, PathBuf) {
        let src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../www/samples")
            .join(name);
        let dir = std::env::temp_dir().join(format!("sorane_pocket_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dst = dir.join(name);
        std::fs::copy(&src, &dst).unwrap();
        (dir, dst)
    }

    fn with_large_stack<F: FnOnce() + Send + 'static>(f: F) {
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(f)
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn edit_and_recalculate_xlsx_roundtrip() {
        with_large_stack(|| {
            let (dir, path) = sample_copy("fisheries-balance-2023.xlsx", "xlsx");
            let mut sess = OfficeSession::open(&path).unwrap();
            assert_eq!(sess.kind, OfficeKind::Workbook);
            let sheets = sess.sheet_names().unwrap();
            let sheet = sheets[0].clone();

            sess.set_cell(&sheet, 0, 0, "10").unwrap();
            sess.set_cell(&sheet, 1, 0, "25").unwrap();
            sess.set_cell(&sheet, 2, 0, "=A1+A2").unwrap();
            sess.save().unwrap();

            let mut reopened = OfficeSession::open(&path).unwrap();
            let grid = reopened.read_grid(&sheet, 0, 0, 3, 1).unwrap();
            assert_eq!(grid[2][0].display, "35");
            assert_eq!(grid[2][0].formula_or_raw, "=A1+A2");

            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn edit_docx_paragraph_roundtrip() {
        with_large_stack(|| {
            let (dir, path) = sample_copy("sorane-welcome.docx", "docx");
            let mut sess = OfficeSession::open(&path).unwrap();
            assert_eq!(sess.kind, OfficeKind::Document);
            let paras = sess.list_paragraphs().unwrap();
            assert!(!paras.is_empty());

            sess.set_paragraph_text(0, "Edited on Cardputer Zero").unwrap();
            sess.save().unwrap();

            let mut reopened = OfficeSession::open(&path).unwrap();
            let paras2 = reopened.list_paragraphs().unwrap();
            assert_eq!(paras2[0].text, "Edited on Cardputer Zero");

            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn edit_pptx_shape_and_notes_roundtrip() {
        with_large_stack(|| {
            let (dir, path) = sample_copy("digital-priority-2023.pptx", "pptx");
            let mut sess = OfficeSession::open(&path).unwrap();
            assert_eq!(sess.kind, OfficeKind::Presentation);
            assert!(sess.slide_count().unwrap() >= 1);

            let items = sess.get_slide_items(1).unwrap();
            let shape = items.iter().find(|i| !i.is_notes).unwrap();
            sess.set_shape_text(1, shape.shape_id, "Pocket Slide Title").unwrap();
            sess.set_notes(1, "Pocket speaker notes").unwrap();
            sess.save().unwrap();

            let mut reopened = OfficeSession::open(&path).unwrap();
            let items2 = reopened.get_slide_items(1).unwrap();
            assert!(items2.iter().any(|i| !i.is_notes && i.text == "Pocket Slide Title"));
            assert!(items2.iter().any(|i| i.is_notes && i.text == "Pocket speaker notes"));

            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}
