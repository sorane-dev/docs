// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Pure-Rust Microsoft Access (`.mdb` / `.accdb`) header and catalog inspector.

use crate::{Error, Opened};

const JET_MAGIC: &[u8] = b"Standard Jet DB\0";
const ACE_MAGIC: &[u8] = b"Standard ACE DB\0";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessInfo {
    pub format: String,
    pub engine_version: u8,
    pub page_size: usize,
    pub page_count: usize,
}

pub fn is_access(data: &[u8]) -> bool {
    data.len() >= 24 && (data[4..].starts_with(JET_MAGIC) || data[4..].starts_with(ACE_MAGIC))
}

pub fn inspect(data: &[u8]) -> Result<AccessInfo, Error> {
    if !is_access(data) {
        return Err(Error::new("not a Microsoft Access (.mdb / .accdb) database"));
    }
    let is_ace = data[4..].starts_with(ACE_MAGIC);
    let version = data[0x14];
    let (format, page_size) = if is_ace {
        let ver_label = match version {
            0x02 => "Access 2007 (ACE12)",
            0x03 => "Access 2010 (ACE14)",
            0x04 => "Access 2013+ (ACE15/16)",
            _ => "Access (ACE)",
        };
        (ver_label.to_string(), 4096usize)
    } else if version == 0x00 {
        ("Access 97 (Jet 3)".to_string(), 2048usize)
    } else {
        ("Access 2000-2003 (Jet 4)".to_string(), 4096usize)
    };
    let page_count = data.len() / page_size;
    Ok(AccessInfo {
        format,
        engine_version: version,
        page_size,
        page_count,
    })
}

pub fn to_markdown_with_password(data: &[u8], password: Option<&str>) -> Result<String, Error> {
    let info = inspect(data)?;
    let mut md = String::from("# Microsoft Access Database\n\n");
    md.push_str(&format!("- **Format:** {}\n", info.format));
    md.push_str(&format!("- **Engine version byte:** 0x{:02X}\n", info.engine_version));
    md.push_str(&format!("- **Page size:** {} bytes\n", info.page_size));
    md.push_str(&format!("- **Pages:** {}\n", info.page_count));
    md.push_str(&format!("- **File size:** {} bytes\n", data.len()));

    if data.len() <= 256 * 1024 * 1024 {
        let is_ace = data.get(4..).is_some_and(|s| s.starts_with(ACE_MAGIC));
        let default_name = if is_ace { "database.accdb" } else { "database.mdb" };
        let res = ibis_doc_model::query::jet_migration_markdown_from_bytes_with_password(
            data.to_vec(),
            Some(default_name),
            password,
        );
        match res {
            Ok(extra) if !extra.trim().is_empty() => {
                md.push_str("\n---\n\n");
                md.push_str(&extra);
            }
            Err(err) if err.to_ascii_lowercase().contains("password") => {
                md.push_str("\n> 注: この Access データベースはパスワードで保護されています。パスワードを指定して開くことができます。\n");
            }
            _ => {}
        }
    }

    Ok(md)
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    to_markdown_with_password(data, None)
}

fn text_cell(s: &str) -> ibis_doc_model::CellValue {
    ibis_doc_model::CellValue::Text(s.to_string().into())
}

/// Open a Microsoft Access (`.mdb` / `.accdb` / `.mde` / `.accde`) file as a multi-sheet XLSX workbook.
pub fn open_workbook_with_password(data: &[u8], password: Option<&str>) -> Result<Opened, Error> {
    let info = inspect(data)?;
    crate::workbook_assembly::assemble(|tpl| {
        let mut sheets = Vec::new();
        let info_rows = vec![
            vec![text_cell("項目"), text_cell("値")],
            vec![text_cell("Format"), text_cell(&info.format)],
            vec![
                text_cell("Engine version"),
                text_cell(&format!("0x{:02X}", info.engine_version)),
            ],
            vec![
                text_cell("Page size (bytes)"),
                ibis_doc_model::CellValue::Number(info.page_size as f64),
            ],
            vec![
                text_cell("Pages"),
                ibis_doc_model::CellValue::Number(info.page_count as f64),
            ],
            vec![
                text_cell("File size (bytes)"),
                ibis_doc_model::CellValue::Number(data.len() as f64),
            ],
        ];
        sheets.push((
            "概要".to_string(),
            crate::workbook_assembly::table_sheet(tpl, info_rows)?,
        ));

        if data.len() <= 256 * 1024 * 1024 {
            let schema_res = ibis_doc_model::query::jet_inspect_schema_from_bytes_with_password(
                data.to_vec(),
                password,
            );
            match schema_res {
                Ok(schema) => {
                    let mut cat_rows = vec![vec![text_cell("種別"), text_cell("名前")]];
                    for (kind, key) in [
                        ("Table", "tables"),
                        ("Query", "queries"),
                        ("Form/Report", "forms"),
                        ("Macro", "macros"),
                        ("VBA Module", "vba_modules"),
                    ] {
                        if let Some(arr) = schema.get(key).and_then(|v| v.as_array()) {
                            for item in arr {
                                let name = item
                                    .get("name")
                                    .and_then(|v| v.as_str())
                                    .or_else(|| item.as_str())
                                    .unwrap_or("-");
                                cat_rows.push(vec![text_cell(kind), text_cell(name)]);
                            }
                        }
                    }
                    if cat_rows.len() > 1 {
                        sheets.push((
                            "カタログ".to_string(),
                            crate::workbook_assembly::table_sheet(tpl, cat_rows)?,
                        ));
                    }

                    if let Some(rels) = schema.get("relationships").and_then(|v| v.as_array())
                        && !rels.is_empty()
                    {
                        let mut rel_rows = vec![vec![
                            text_cell("リレーション名"),
                            text_cell("参照元テーブル"),
                            text_cell("参照先テーブル"),
                        ]];
                        for rel in rels {
                            rel_rows.push(vec![
                                text_cell(rel.get("name").and_then(|v| v.as_str()).unwrap_or("-")),
                                text_cell(rel.get("from_table").and_then(|v| v.as_str()).unwrap_or("-")),
                                text_cell(rel.get("to_table").and_then(|v| v.as_str()).unwrap_or("-")),
                            ]);
                        }
                        sheets.push((
                            "リレーションシップ".to_string(),
                            crate::workbook_assembly::table_sheet(tpl, rel_rows)?,
                        ));
                    }

                    if let Some(queries) = schema.get("queries").and_then(|v| v.as_array())
                        && !queries.is_empty()
                    {
                        let mut q_rows = vec![vec![
                            text_cell("クエリ名"),
                            text_cell("種別"),
                            text_cell("アクションクエリ"),
                            text_cell("SQL"),
                            text_cell("SQLite互換SQL"),
                            text_cell("パラメータ数"),
                        ]];
                        for q in queries {
                            let param_count = q
                                .get("parameters")
                                .and_then(|v| v.as_array())
                                .map_or(0, |a| a.len());
                            q_rows.push(vec![
                                text_cell(q.get("name").and_then(|v| v.as_str()).unwrap_or("-")),
                                text_cell(q.get("query_type").and_then(|v| v.as_str()).unwrap_or("-")),
                                ibis_doc_model::CellValue::Bool(
                                    q.get("is_action_query").and_then(|v| v.as_bool()).unwrap_or(false),
                                ),
                                text_cell(q.get("sql").and_then(|v| v.as_str()).unwrap_or("")),
                                text_cell(q.get("sqlite_sql").and_then(|v| v.as_str()).unwrap_or("")),
                                ibis_doc_model::CellValue::Number(param_count as f64),
                            ]);
                        }
                        sheets.push((
                            "クエリ".to_string(),
                            crate::workbook_assembly::table_sheet(tpl, q_rows)?,
                        ));
                    }

                    if let Some(forms) = schema.get("forms").and_then(|v| v.as_array())
                        && !forms.is_empty()
                    {
                        let mut f_rows = vec![vec![text_cell("名前"), text_cell("種別")]];
                        for f in forms {
                            f_rows.push(vec![
                                text_cell(f.get("name").and_then(|v| v.as_str()).unwrap_or("-")),
                                text_cell(f.get("object_type").and_then(|v| v.as_str()).unwrap_or("Form")),
                            ]);
                        }
                        sheets.push((
                            "フォーム・レポート".to_string(),
                            crate::workbook_assembly::table_sheet(tpl, f_rows)?,
                        ));
                    }

                    if let Some(vba) = schema.get("vba_modules").and_then(|v| v.as_array())
                        && !vba.is_empty()
                    {
                        let mut v_rows = vec![vec![text_cell("モジュール名"), text_cell("種別")]];
                        for m in vba {
                            v_rows.push(vec![
                                text_cell(m.get("name").and_then(|v| v.as_str()).unwrap_or("-")),
                                text_cell(m.get("module_type").and_then(|v| v.as_str()).unwrap_or("Module")),
                            ]);
                        }
                        sheets.push((
                            "VBAモジュール".to_string(),
                            crate::workbook_assembly::table_sheet(tpl, v_rows)?,
                        ));
                        if let Ok(vba_detail) =
                            ibis_doc_model::query::jet_inspect_vba_from_bytes_with_password(
                                data.to_vec(),
                                None,
                                password,
                            )
                            && let Some(mods) = vba_detail.get("modules").and_then(|v| v.as_array())
                            && !mods.is_empty()
                        {
                            let mut src_rows = vec![vec![
                                text_cell("モジュール名"),
                                text_cell("種別"),
                                text_cell("行数"),
                                text_cell("ソースコード"),
                            ]];
                            for m in mods {
                                let src = m.get("source").and_then(|v| v.as_str()).unwrap_or("");
                                let line_count = src.lines().count();
                                let bounded: String = src.chars().take(32_000).collect();
                                src_rows.push(vec![
                                    text_cell(m.get("name").and_then(|v| v.as_str()).unwrap_or("-")),
                                    text_cell(m.get("module_type").and_then(|v| v.as_str()).unwrap_or("Module")),
                                    ibis_doc_model::CellValue::Number(line_count as f64),
                                    text_cell(&bounded),
                                ]);
                            }
                            sheets.push((
                                "VBAソース".to_string(),
                                crate::workbook_assembly::table_sheet(tpl, src_rows)?,
                            ));
                        }
                    }
                }
                Err(err)
                    if err.contains("password_required") || err.contains("invalid_password") =>
                {
                    return Err(Error::new(err));
                }
                Err(_) => {}
            }

            match ibis_doc_model::query::jet_tables_from_bytes_with_password(
                data.to_vec(),
                password,
            ) {
                Ok(tables) => {
                    for tname in tables.into_iter().take(32) {
                        if let Ok(qtable) =
                            ibis_doc_model::query::read_jet_table_bounded_from_bytes_with_password(
                                data.to_vec(),
                                &tname,
                                &[],
                                50_000,
                                8 * 1024 * 1024,
                                password,
                            )
                        {
                            let headers: Vec<ibis_doc_model::CellValue> =
                                qtable.names().into_iter().map(|n| text_cell(&n)).collect();
                            if headers.is_empty() {
                                continue;
                            }
                            let mut trows = vec![headers];
                            for row in qtable.rows.into_iter().take(1_000) {
                                trows.push(row);
                            }
                            let sname: String = tname.chars().take(31).collect();
                            sheets.push((
                                sname,
                                crate::workbook_assembly::table_sheet(tpl, trows)?,
                            ));
                        }
                    }
                }
                Err(err)
                    if err.contains("password_required") || err.contains("invalid_password") =>
                {
                    return Err(Error::new(err));
                }
                Err(_) => {}
            }
        }

        Ok(sheets)
    })
}

pub fn open_workbook(data: &[u8]) -> Result<Opened, Error> {
    open_workbook_with_password(data, None)
}

pub fn open(data: &[u8]) -> Result<Opened, Error> {
    let md = to_markdown(data)?;
    crate::markdown::open_markdown(md.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspects_jet4_and_ace_headers() {
        let mut mdb = vec![0u8; 8192];
        mdb[4..4 + JET_MAGIC.len()].copy_from_slice(JET_MAGIC);
        mdb[0x14] = 0x01;
        assert!(is_access(&mdb));
        let info = inspect(&mdb).unwrap();
        assert_eq!(info.page_size, 4096);
        assert_eq!(info.page_count, 2);
        assert!(info.format.contains("Jet 4"));

        let mut accdb = vec![0u8; 4096];
        accdb[4..4 + ACE_MAGIC.len()].copy_from_slice(ACE_MAGIC);
        accdb[0x14] = 0x03;
        let md = to_markdown(&accdb).unwrap();
        assert!(md.contains("Access 2010 (ACE14)"));

        let wb = open_workbook(&accdb).unwrap();
        assert!(!wb.presentation.slides.is_empty());
    }

    #[test]
    fn opens_sample_password_accdb_and_propagates_errors() {
        let Some(path) = ibis_doc_model::test_fixture::path("access320/ace-password.accdb") else {
            return;
        };
        let bytes = std::fs::read(&path).unwrap();
        let err_none = open_workbook_with_password(&bytes, None)
            .err()
            .expect("expected password_required error");
        assert!(err_none.to_string().contains("password_required"), "{err_none}");
        let err_wrong = open_workbook_with_password(&bytes, Some("not-it"))
            .err()
            .expect("expected invalid_password error");
        assert!(err_wrong.to_string().contains("invalid_password"), "{err_wrong}");
        let wb = open_workbook_with_password(&bytes, Some("ibis-test")).unwrap();
        assert!(wb.presentation.slides.len() >= 3);
    }
}
