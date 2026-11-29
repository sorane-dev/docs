// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use ibis_doc_model::{
    CellValue,
    query::{sqlite_execute, sqlite_query},
};

use super::{Scenario, button_probe, scenario_dir};
use crate::xlsx::scenarios::SheetSteps;

const NAME: &str = "shell::sqlite_bounded_workbook_save_as";

pub(super) fn all() -> [(&'static str, fn()); 1] {
    [(NAME, sqlite_bounded_workbook_save_as)]
}

fn sqlite_bounded_workbook_save_as() {
    let dir = scenario_dir(NAME);
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("bounded.sqlite");
    for name in [
        "bounded.sqlite",
        "bounded.sqlite-wal",
        "bounded.sqlite-shm",
        "bounded.xlsx",
    ] {
        match std::fs::remove_file(dir.join(name)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => panic!("{name}: {error}"),
        }
    }
    sqlite_execute(
        &db,
        &[
            (
                "CREATE TABLE records (id INTEGER PRIMARY KEY, label TEXT NOT NULL)",
                &[],
            ),
            (
                "WITH RECURSIVE ids(id) AS (VALUES(1) UNION ALL SELECT id+1 FROM ids WHERE id<5001)
              INSERT INTO records SELECT id, 'original' FROM ids",
                &[],
            ),
        ],
        true,
    )
    .unwrap();
    let rows = || {
        sqlite_query(
            &db,
            "SELECT id,label FROM records ORDER BY id",
            &[],
            5_002,
            2_000_000,
        )
        .unwrap()
        .rows
    };
    let original = rows();
    assert_eq!(original.len(), 5_001);

    let mut s = Scenario::open(db.to_str().unwrap());
    s.page(2); // The first sheet is _Schema, the second is records.
    assert_eq!(s.value("B2"), CellValue::Text("original".into()));
    assert_eq!(
        s.value("A5002"),
        CellValue::Empty,
        "last database row is not imported"
    );
    s.click_cell("B2");
    s.type_text("edited");
    s.key("enter");
    assert_eq!(s.value("B2"), CellValue::Text("edited".into()));
    assert!(
        s.update(|e, window, _| e.save_to(db.clone(), window))
            .is_err(),
        "explicitly choosing the original must also refuse to overwrite it",
    );
    assert_eq!(rows(), original);

    assert!(s.with(|e, _| e.copy_to(&db)).is_err());
    // The headless platform cannot answer the native new-path picker.
    // Verify Save really requests Save As, then feed the selected path to
    // the same save_to entry point the dialog would call.
    button_probe::catch_save_as(true);
    s.menu("file.save");
    let asks = button_probe::save_as_asks();
    button_probe::catch_save_as(false);
    assert_eq!(asks, 1);
    let copy = s.save_as("bounded.xlsx");
    assert_eq!(rows(), original);
    drop(s);

    let mut saved = Scenario::open(copy.to_str().unwrap());
    saved.page(2);
    assert_eq!(saved.value("B2"), CellValue::Text("edited".into()));
}
