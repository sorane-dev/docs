// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

#![cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]

use ibis_doc_model::{
    CellValue,
    query::{db_to_workbook, sqlite_execute},
    sheet_calc::sheet_of_slide,
};

#[test]
fn imported_sqlite_keeps_named_sheets_cells_and_frozen_headers() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("import.sqlite");
    sqlite_execute(
        &db,
        &[
            (
                "CREATE TABLE records (id INTEGER PRIMARY KEY, label TEXT)",
                &[],
            ),
            ("INSERT INTO records VALUES (1, 'retained')", &[]),
        ],
        true,
    )
    .unwrap();
    let (source, _) = db_to_workbook(&db, 5_000).unwrap();
    let book = ibis_formats::open_imported_workbook(&source)
        .unwrap()
        .presentation;
    let names: Vec<_> = book
        .workbook
        .as_ref()
        .unwrap()
        .sheets
        .iter()
        .map(|sheet| sheet.name.as_str())
        .collect();
    assert_eq!(names, ["_Schema", "records"]);
    for slide in &book.slides {
        assert_eq!(sheet_of_slide(slide).unwrap().frozen, Some((0, 1)));
    }
    let records = sheet_of_slide(&book.slides[1]).unwrap();
    assert_eq!(
        records.cell(1, 1).unwrap().value,
        CellValue::Text("retained".into())
    );
}
