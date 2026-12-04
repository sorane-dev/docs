// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::fmt::Write;

use super::{Selection, area_index, read_attributes, spatial};
use crate::{
    Error,
    gis::{GisDataset, GisGeometry, dataset_to_linked_svg, escape_svg_text},
};

const MAX_MAP_RECORDS: usize = 10_000;

const HEADER: &str = r#"<!doctype html>
<html lang="ja"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'">
<title>国土数値情報の地図と属性</title>
<style>
* { box-sizing: border-box }
body { margin: 1.25rem; color: #172b39; background: #f6f7f8; font: 15px system-ui, sans-serif }
header p { margin: .4rem 0 }
main { display: grid; grid-template-columns: minmax(18rem, 1fr) minmax(16rem, 1fr); gap: 1rem }
figure, .table { border: 1px solid #c4d1d7; border-radius: .35rem; background: white; margin: 0; overflow: auto }
figure { padding: 0 .5rem .5rem }
figure svg { display: block; width: 100%; max-height: 64vh }
.table { max-height: 70vh }
figcaption { padding: .75rem; font-size: .9rem }
table { border-spacing: 0; white-space: nowrap; min-width: 100% }
th, td { text-align: start; padding: .4rem .65rem; border-bottom: 1px solid #e8edf0 }
thead th { position: sticky; top: 0; background: #eaf0f3 }
tr[aria-selected="true"] { background: #fff0bf }
svg [data-gis-row] { cursor: pointer }
svg [data-gis-row].selected > * { stroke: #62270a; fill: #ffb74d }
button { font: inherit; color: #1e5280; background: white; border: 1px solid #8eacbf; border-radius: .25rem; cursor: pointer }
summary { cursor: pointer }
@media (max-width: 42rem) {
  main { grid-template-columns: minmax(0, 1fr) }
  figure svg { max-height: 48vh }
}
</style>
"#;

const INTERACTION: &str = r#"<script>
let active;
const map = document.querySelector('figure');
const table = document.querySelector('table');
function select(row, initiator) {
  for (const item of active || []) {
    item.classList.remove('selected');
    if (item.matches('tr')) item.setAttribute('aria-selected', 'false');
  }
  const geometry = map.querySelector('[data-gis-row="' + row + '"]');
  const record = table.querySelector('tr[data-gis-row="' + row + '"]');
  if (!geometry || !record) return;
  geometry.classList.add('selected');
  record.setAttribute('aria-selected', 'true');
  active = [record, geometry];
  if (initiator === map) record.scrollIntoView({block: 'nearest', inline: 'nearest'});
}
for (const surface of [map, table]) {
  surface.addEventListener('click', (event) => {
    const hit = event.target.closest('[data-gis-row]');
    if (hit) select(hit.dataset.gisRow, surface);
  });
}
</script></html>
"#;

pub fn selection_html(data: &[u8], selection: Selection<'_>) -> Result<String, Error> {
    let input = read_attributes(data, selection.layer, selection.bounds)?;
    let filter = input.filter(selection.field_filter)?;
    let area_layer = selection
        .areas
        .as_ref()
        .map(|area| read_attributes(area.data, area.layer, selection.bounds))
        .transpose()?;
    let area = area_layer.as_ref().zip(selection.areas.as_ref());
    let index = area
        .map(|(layer, selection)| {
            spatial::require_shared_crs(input.info.crs.as_deref(), layer.info.crs.as_deref())?;
            area_index(layer, selection)
        })
        .transpose()?;
    let mut dataset = GisDataset::default();
    if let Some((layer, selection)) = area {
        let filter = layer.filter(selection.field_filter)?;
        for (feature, row) in layer.features.iter().zip(&layer.rows) {
            if let Some(row) = row
                && filter.is_none_or(|(column, value)| row[column] == value)
                && !feature.geometries.is_empty()
            {
                dataset.features.push(feature.clone());
                enforce_map_limit(dataset.features.len())?;
            }
        }
    }
    let area_count = dataset.features.len();
    let mut table = String::from("<table><thead><tr><th>選択</th>");
    for field in &input.fields {
        let _ = write!(table, "<th>{}</th>", escape_svg_text(&field.name));
    }
    if let Some(area) = selection.areas.as_ref() {
        let _ = write!(table, "<th>区域 {}</th>", escape_svg_text(area.key));
    }
    table.push_str("</tr></thead><tbody>");
    for (feature, row) in input.features.into_iter().zip(input.rows) {
        let Some(row) = row else {
            continue;
        };
        if feature.geometries.is_empty()
            || filter.is_some_and(|(column, value)| row[column] != value)
        {
            continue;
        }
        let labels = if let Some(index) = &index {
            let [GisGeometry::Point(x, y)] = feature.geometries.as_slice() else {
                return Err(Error::new("An area lookup requires a point input layer"));
            };
            let labels = index.labels_at(*x, *y);
            if labels.is_empty()
                && selection
                    .areas
                    .as_ref()
                    .is_some_and(|area| !area.keep_unmatched)
            {
                continue;
            }
            Some(labels.into_iter().collect::<Vec<_>>().join(", "))
        } else {
            None
        };
        let number = dataset.features.len() - area_count;
        dataset.features.push(feature);
        enforce_map_limit(dataset.features.len())?;
        let _ = write!(
            table,
            "<tr data-gis-row=\"{number}\"><td><button type=\"button\">{}</button></td>",
            number + 1
        );
        for value in row.into_iter().chain(labels) {
            let _ = write!(table, "<td>{}</td>", escape_svg_text(&value));
        }
        table.push_str("</tr>");
    }
    let count = dataset.features.len() - area_count;
    let mut html = HEADER.to_owned();
    let title = input.info.title.as_deref().unwrap_or(&input.info.name);
    let _ = write!(
        html,
        "<header><h1>{}</h1><p>{count} 件</p><details><summary>出典と座標系</summary><dl>",
        escape_svg_text(title)
    );
    for info in std::iter::once(&input.info).chain(area_layer.iter().map(|layer| &layer.info)) {
        for (name, value) in info.entries() {
            let _ = write!(html, "<dt>{name}</dt><dd>{}</dd>", escape_svg_text(value));
        }
    }
    html.push_str("</dl></details></header><main><figure>");
    if dataset.features.is_empty() {
        html.push_str("<p>選択範囲に地物がありません。</p>");
    } else {
        html.push_str(&dataset_to_linked_svg(&dataset, area_count)?);
    }
    html.push_str("<figcaption>地図上の地物か、表の行を選択してください。</figcaption></figure><section class=\"table\">");
    html.push_str(&table);
    html.push_str("</tbody></table></section></main>");
    html.push_str(INTERACTION);
    Ok(html)
}

fn enforce_map_limit(count: usize) -> Result<(), Error> {
    if count > MAX_MAP_RECORDS {
        return Err(Error::new(
            "The HTML map exceeds 10,000 features; narrow the selected bounds",
        ));
    }
    Ok(())
}
