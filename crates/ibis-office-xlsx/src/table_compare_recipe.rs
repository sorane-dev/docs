// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

#[cfg(not(target_family = "wasm"))]
use std::io::{Read as _, Write as _};
#[cfg(not(target_family = "wasm"))]
use std::path::Path;

use ibis_doc_model::comparison_view::{RECIPE_VERSION, Recipe, RecipeSource, table_data_sha256};

use super::{
    MAX_PINS, TableComparison, TableComparisonExtCrate as _, data_rows, entity_key, key_value,
};
use crate::ext::*;
use crate::shell::editor::{BaseEditor, sheet_of};
use crate::shell::i18n::{format, text};
use gpui_kit::*;
use serde_json::{Value, json};

const MAX_RECIPE_BYTES: u64 = 1024 * 1024;

fn query_provenance(presentation: &ibis_doc_model::Presentation, table: &str) -> Option<Value> {
    let definition = presentation.workbook.as_ref()?.query_reports.get(table)?;
    Some(
        json!({"sql":definition["sql"], "params":definition["params"], "sources":definition["sources"]}),
    )
}

pub(super) fn parse_recipe_bytes(bytes: &[u8]) -> Result<Recipe, String> {
    if bytes.len() as u64 > MAX_RECIPE_BYTES {
        return Err(text("xlsx.compare.recipe-size").to_string());
    }
    serde_json::from_slice(bytes).map_err(|error| error.to_string())
}

pub(super) fn serialize_recipe_bytes(recipe: &Recipe) -> Result<Vec<u8>, String> {
    let bytes = serde_json::to_vec_pretty(recipe).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_RECIPE_BYTES {
        return Err(text("xlsx.compare.recipe-size").to_string());
    }
    Ok(bytes)
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn read_recipe(path: &Path) -> std::io::Result<Recipe> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_RECIPE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    parse_recipe_bytes(&bytes)
        .map_err(|msg| std::io::Error::new(std::io::ErrorKind::InvalidData, msg))
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn write_recipe(path: &Path, recipe: &Recipe) -> std::io::Result<()> {
    let bytes = serialize_recipe_bytes(recipe)
        .map_err(|msg| std::io::Error::new(std::io::ErrorKind::InvalidData, msg))?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(path.parent().unwrap_or_else(|| Path::new(".")))?;
    temporary.write_all(&bytes)?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[ibis_office_macros::editor_ext(ComparisonRecipeExt)]
impl BaseEditor {
    pub(crate) fn comparison_recipe(&self) -> Option<Recipe> {
        let panel = self.sheet_state()?.panels.table_comparison.as_ref()?;
        let slide = self.presentation().slide(panel.slide)?;
        let (_, sheet) = sheet_of(slide)?;
        let table = sheet
            .tables
            .iter()
            .find(|table| table.name == panel.table)?;
        if panel.pins.is_empty() || panel.columns(table).is_none() || panel.compile(table).is_none()
        {
            return None;
        }
        Some(Recipe {
            version: RECIPE_VERSION,
            source: RecipeSource {
                sheet: slide.name.clone()?,
                table: table.name.clone(),
                data_sha256: table_data_sha256(sheet, table, data_rows(table)),
                query: query_provenance(self.presentation(), &table.name),
            },
            entity: panel.entity.clone(),
            metric: panel.metric.clone(),
            breakdown: panel.breakdown.clone(),
            pins: panel.pins.iter().map(key_value).collect(),
            conditions: panel.conditions.clone(),
        })
    }

    pub(crate) fn rerun_comparison_recipe(
        &mut self,
        recipe: Recipe,
        cx: &mut Context<Self>,
    ) -> Result<bool, SharedString> {
        if recipe.version != RECIPE_VERSION {
            return Err(text("xlsx.compare.recipe-version"));
        }
        let invalid = || text("xlsx.compare.recipe-invalid");
        let pins = recipe
            .pins
            .iter()
            .map(entity_key)
            .collect::<Option<Vec<_>>>()
            .ok_or_else(invalid)?;
        if !(1..=MAX_PINS).contains(&pins.len())
            || pins
                .iter()
                .enumerate()
                .any(|(i, key)| pins[..i].contains(key))
            || recipe.entity == recipe.metric
            || recipe
                .breakdown
                .as_ref()
                .is_some_and(|column| column == &recipe.entity || column == &recipe.metric)
        {
            return Err(invalid());
        }
        let slide = self
            .presentation()
            .slides
            .iter()
            .find(|slide| slide.name.as_deref() == Some(&recipe.source.sheet))
            .ok_or_else(|| text("xlsx.compare.recipe-source"))?;
        let (_, sheet) = sheet_of(slide).ok_or_else(|| text("xlsx.compare.recipe-source"))?;
        let table = sheet
            .tables
            .iter()
            .find(|table| table.name == recipe.source.table)
            .ok_or_else(|| text("xlsx.compare.recipe-source"))?;
        if table.columns.len() < 2 {
            return Err(invalid());
        }
        let mut panel = TableComparison::new(slide.id, table, recipe.metric);
        panel.entity = recipe.entity;
        panel.breakdown = recipe.breakdown;
        panel.pins = pins;
        panel.conditions = recipe.conditions;
        if panel.columns(table).is_none() || panel.compile(table).is_none() {
            return Err(invalid());
        }
        let same_source = recipe.source.data_sha256
            == table_data_sha256(sheet, table, data_rows(table))
            && recipe.source.query == query_provenance(self.presentation(), &table.name);
        self.begin_sheet_settings();
        self.wb_mut().panels.table_comparison = Some(panel);
        self.show_comparison_view(cx);
        Ok(same_source)
    }

    pub(crate) fn save_comparison_recipe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(recipe) = self.comparison_recipe() else {
            return;
        };
        #[cfg(not(target_family = "wasm"))]
        {
            let directory = self
                .path
                .as_deref()
                .and_then(Path::parent)
                .unwrap_or_else(|| Path::new("."));
            let picked = cx.prompt_for_new_path(directory, Some("comparison.json"));
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(path))) = picked.await else {
                    return;
                };
                let result = write_recipe(&path, &recipe);
                this.update(cx, |editor, cx| {
                    editor.status = Some(match result {
                        Ok(()) => text("xlsx.compare.recipe-saved"),
                        Err(error) => format("xlsx.compare.recipe-error", &[("error", &error)]).into(),
                    });
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        #[cfg(target_family = "wasm")]
        {
            match serialize_recipe_bytes(&recipe) {
                Ok(bytes) => {
                    self.browser_export(
                        "comparison.json".into(),
                        "application/json",
                        bytes,
                        window,
                        cx,
                    );
                    self.status = Some(text("xlsx.compare.recipe-saved"));
                }
                Err(error) => {
                    self.status =
                        Some(format("xlsx.compare.recipe-error", &[("error", &error)]).into());
                }
            }
            cx.notify();
        }
    }

    pub(crate) fn open_comparison_recipe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.file_id;
        #[cfg(not(target_family = "wasm"))]
        {
            let picked = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                filters: crate::shell::open_filters::extensions_filters("file.open-filter.subset.json", &[ibis_formats::document_types::EXT_JSON]),
                prompt: Some(text("xlsx.compare.recipe-open")),
            });
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(paths))) = picked.await else {
                    return;
                };
                let Some(path) = paths.first() else { return };
                let recipe = read_recipe(path);
                this.update(cx, |editor, cx| {
                    if editor.file_id != file {
                        return;
                    }
                    editor.status = Some(match recipe {
                        Ok(recipe) => match editor.rerun_comparison_recipe(recipe, cx) {
                            Ok(true) => text("xlsx.compare.recipe-rerun"),
                            Ok(false) => text("xlsx.compare.recipe-changed"),
                            Err(error) => error,
                        },
                        Err(error) => format("xlsx.compare.recipe-error", &[("error", &error)]).into(),
                    });
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        #[cfg(target_family = "wasm")]
        {
            cx.spawn_in(window, async move |this, cx| {
                let Ok(files) = crate::web::pick_files(".json").await else {
                    return;
                };
                let Some((_, bytes)) = files.into_iter().next() else { return };
                let recipe = parse_recipe_bytes(&bytes);
                this.update(cx, |editor, cx| {
                    if editor.file_id != file {
                        return;
                    }
                    editor.status = Some(match recipe {
                        Ok(recipe) => match editor.rerun_comparison_recipe(recipe, cx) {
                            Ok(true) => text("xlsx.compare.recipe-rerun"),
                            Ok(false) => text("xlsx.compare.recipe-changed"),
                            Err(error) => error,
                        },
                        Err(error) => format("xlsx.compare.recipe-error", &[("error", &error)]).into(),
                    });
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }
}
