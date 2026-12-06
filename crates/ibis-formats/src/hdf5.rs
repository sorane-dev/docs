// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Read-only metadata inventory for HDF5 containers.

#[cfg(feature = "hdf5")]
use std::fmt::Write;

#[cfg(feature = "hdf5")]
use hdf5_pure::{AttrValue, File, Group};

use crate::Error;

#[cfg(feature = "hdf5")]
const MAX_FILE_BYTES: usize = 128 * 1024 * 1024;
#[cfg(feature = "hdf5")]
const MAX_OBJECTS: usize = 128;
#[cfg(feature = "hdf5")]
const MAX_DEPTH: usize = 8;
#[cfg(feature = "hdf5")]
const MAX_ATTRIBUTES: usize = 256;

#[cfg(feature = "hdf5")]
const OBSERVATION_ATTRIBUTES: &[&str] = &[
    // GCOM-C/SGLI and common HDF-EOS / CF conventions.
    "satellite",
    "satellitename",
    "sensor",
    "sensorname",
    "productname",
    "productversion",
    "sceneid",
    "observationstarttime",
    "observationendtime",
    "scenestarttime",
    "sceneendtime",
    "timecoveragestart",
    "timecoverageend",
    "title",
    "longname",
    "standardname",
    "unit",
    "units",
    "slope",
    "offset",
    "scalefactor",
    "addoffset",
    "fillvalue",
    "missingvalue",
    "validmin",
    "validmax",
    "validrange",
    "errorvalue",
    "geometrytype",
    "projection",
    "gridmapping",
];

#[cfg(feature = "hdf5")]
pub fn is_hdf5(data: &[u8]) -> bool {
    hdf5_pure::is_hdf5_bytes(data)
}

#[cfg(not(feature = "hdf5"))]
pub fn is_hdf5(_data: &[u8]) -> bool {
    false
}

#[cfg(not(feature = "hdf5"))]
pub fn to_markdown(_data: &[u8]) -> Result<String, Error> {
    Err(Error::new("HDF5 support is disabled (enable `hdf5` feature)"))
}

#[cfg(feature = "hdf5")]
pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    if data.len() > MAX_FILE_BYTES {
        return Err(Error::new("HDF5: file exceeds the 128 MiB preview limit"));
    }
    let file = File::from_bytes(data.to_vec()).map_err(|e| Error::new(format!("HDF5: {e}")))?;
    let mut inventory = Inventory {
        objects: 0,
        attributes: 0,
        partial: false,
        rows: String::new(),
        metadata: String::new(),
    };
    inventory.visit(file.root(), "", 0)?;
    let mut result = format!(
        "# HDF5 データ一覧\n\n| パス | 種別 | 配列形状 | データ型 | 保存方式 |\n| --- | --- | --- | --- | --- |\n{}",
        inventory.rows,
    );
    if !inventory.metadata.is_empty() {
        let _ = write!(
            result,
            "\n## 観測・データ属性\n\n| パス | 属性 | 記録値 |\n| --- | --- | --- |\n{}",
            inventory.metadata,
        );
    }
    if inventory.partial {
        let _ = writeln!(
            result,
            "\n一覧の一部を省略しました。表示上限は {MAX_OBJECTS} オブジェクト、深さ {MAX_DEPTH}、属性 {MAX_ATTRIBUTES} 件です。"
        );
    }
    result.push_str(
        "\n保存されたメタデータの閲覧用です。配列値の展開や物理量への換算は行いません。\n",
    );
    Ok(result)
}

#[cfg(feature = "hdf5")]
struct Inventory {
    objects: usize,
    attributes: usize,
    partial: bool,
    rows: String,
    metadata: String,
}

#[cfg(feature = "hdf5")]
impl Inventory {
    fn visit(&mut self, group: Group, path: &str, depth: usize) -> Result<(), Error> {
        if depth > MAX_DEPTH || self.objects == MAX_OBJECTS {
            self.partial = true;
            return Ok(());
        }
        self.objects += 1;
        let label = if path.is_empty() { "/" } else { path };
        let _ = writeln!(self.rows, "| {} | グループ | — | — | — |", cell(label));
        self.add_attributes(label, || group.attrs());

        let listing_error = |e| Error::new(format!("HDF5: cannot list {}: {e}", cell(label)));
        let mut datasets: Vec<_> = group.iter_datasets().map_err(listing_error)?.collect();
        datasets.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        for (name, dataset) in datasets {
            if self.objects == MAX_OBJECTS {
                self.partial = true;
                return Ok(());
            }
            self.objects += 1;
            let path = child(path, &name);
            let shape = dataset
                .shape()
                .map(|shape| {
                    if shape.is_empty() {
                        "[]".to_owned()
                    } else {
                        shape
                            .iter()
                            .map(u64::to_string)
                            .collect::<Vec<_>>()
                            .join(" × ")
                    }
                })
                .unwrap_or_else(|_| "—".to_owned());
            let datatype = dataset
                .datatype()
                .map(|v| cell(&v.to_string()))
                .unwrap_or_else(|_| "—".into());
            let layout = dataset
                .layout()
                .map(|v| cell(&v.to_string()))
                .unwrap_or_else(|_| "—".into());
            let _ = writeln!(
                self.rows,
                "| {} | データセット | {shape} | {datatype} | {layout} |",
                cell(&path)
            );
            self.add_attributes(&path, || dataset.attrs());
        }

        let mut groups: Vec<_> = group.iter_groups().map_err(listing_error)?.collect();
        groups.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        for (name, group) in groups {
            if self.objects == MAX_OBJECTS {
                self.partial = true;
                break;
            }
            self.visit(group, &child(path, &name), depth + 1)?;
        }
        Ok(())
    }

    fn add_attributes(
        &mut self,
        path: &str,
        read: impl FnOnce() -> Result<std::collections::HashMap<String, AttrValue>, hdf5_pure::Error>,
    ) {
        if self.attributes == MAX_ATTRIBUTES {
            self.partial = true;
            return;
        }
        let Ok(attrs) = read() else {
            return;
        };
        let mut attrs = attrs
            .into_iter()
            .filter(|(key, _)| {
                let normalized: String = key
                    .chars()
                    .filter(char::is_ascii_alphanumeric)
                    .map(|c| c.to_ascii_lowercase())
                    .collect();
                OBSERVATION_ATTRIBUTES.contains(&normalized.as_str())
            })
            .collect::<Vec<_>>();
        attrs.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        for (name, value) in attrs {
            if self.attributes == MAX_ATTRIBUTES {
                self.partial = true;
                break;
            }
            if let Some(value) = attribute_text(value) {
                let _ = writeln!(
                    self.metadata,
                    "| {} | {} | {} |",
                    cell(path),
                    cell(&name),
                    cell(&value)
                );
                self.attributes += 1;
            }
        }
    }
}

#[cfg(feature = "hdf5")]
fn child(parent: &str, name: &str) -> String {
    format!("{parent}/{name}")
}

#[cfg(feature = "hdf5")]
fn attribute_text(value: AttrValue) -> Option<String> {
    fn numeric_array<T: ToString>(values: &[T]) -> Option<String> {
        if values.len() > 8 {
            return None;
        }
        Some(
            values
                .iter()
                .map(T::to_string)
                .collect::<Vec<_>>()
                .join(", "),
        )
    }
    Some(match value {
        AttrValue::String(v)
        | AttrValue::AsciiString(v)
        | AttrValue::StringSized { value: v, .. }
        | AttrValue::AsciiStringSized { value: v, .. }
        | AttrValue::VarLenString(v)
        | AttrValue::VarLenAsciiString(v) => v,
        AttrValue::F32(v) => v.to_string(),
        AttrValue::F64(v) => v.to_string(),
        AttrValue::I8(v) => v.to_string(),
        AttrValue::I16(v) => v.to_string(),
        AttrValue::I32(v) => v.to_string(),
        AttrValue::I64(v) => v.to_string(),
        AttrValue::U8(v) => v.to_string(),
        AttrValue::U16(v) => v.to_string(),
        AttrValue::U32(v) => v.to_string(),
        AttrValue::U64(v) => v.to_string(),
        AttrValue::F32Array(v) => numeric_array(&v)?,
        AttrValue::F64Array(v) => numeric_array(&v)?,
        AttrValue::I16Array(v) => numeric_array(&v)?,
        AttrValue::I32Array(v) => numeric_array(&v)?,
        AttrValue::I64Array(v) => numeric_array(&v)?,
        AttrValue::U8Array(v) => numeric_array(&v)?,
        AttrValue::U16Array(v) => numeric_array(&v)?,
        AttrValue::U32Array(v) => numeric_array(&v)?,
        AttrValue::U64Array(v) => numeric_array(&v)?,
        _ => return None,
    })
}

#[cfg(feature = "hdf5")]
fn cell(text: &str) -> String {
    let mut output = String::new();
    for c in text.chars().take(256) {
        match c {
            '|' => output.push_str("&#124;"),
            '\\' => output.push_str("&#92;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '&' => output.push_str("&amp;"),
            '*' | '_' | '\x60' | '[' | ']' | '!' => {
                output.push('\\');
                output.push(c);
            }
            c if c.is_control() => output.push(' '),
            _ => output.push(c),
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hdf5_opens_dataset_inventory_and_retains_observation_attributes() {
        let mut file = hdf5_pure::FileBuilder::new();
        file.set_attr("Satellite", AttrValue::String("GCOM-C | test".to_owned()));
        let mut group = file.create_group("Image_data");
        group
            .create_dataset("SST")
            .with_i32_data(&[100, 200, 300, 400])
            .with_shape(&[2, 2])
            .set_attr("Slope", AttrValue::F64(0.01))
            .set_attr("Unit", AttrValue::String("degree_Celsius".to_owned()));
        file.add_group(group.finish());
        let bytes = file.finish().unwrap();
        let extract = crate::extract::extract_to_markdown(Some("h5"), &bytes).unwrap();
        assert_eq!(extract.format, "hdf5");
        assert!(
            extract
                .markdown
                .contains("| /Image\\_data/SST | データセット | 2 × 2 | i32 |")
        );
        assert!(extract.markdown.contains("| Slope | 0.01 |"));
        assert!(
            extract
                .markdown
                .contains("| Satellite | GCOM-C &#124; test |")
        );
        let document = crate::save::open(bytes).unwrap();
        assert_eq!(
            crate::Kind::of(&document.presentation),
            crate::Kind::Document
        );
    }

    #[test]
    fn hdf5_rejects_a_signature_without_a_superblock() {
        let bytes = b"\x89HDF\r\n\x1a\n";
        assert!(is_hdf5(bytes));
        assert!(to_markdown(bytes).is_err());
    }
}
