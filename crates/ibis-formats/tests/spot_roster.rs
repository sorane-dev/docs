// SPDX-License-Identifier: AGPL-3.0-only

use ibis_calc::{CellValue, eval::Book};
use ibis_doc_model::sheet_calc::BookView;
use ibis_formats::markdown::open_markdown_workbook;
use std::{path::Path, process::Command};

fn generate_roster(count: u32) -> Vec<u8> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/generate-spot-roster-fixture.mjs");
    let output = Command::new("node")
        .arg("--experimental-strip-types")
        .arg(script)
        .arg(count.to_string())
        .output()
        .expect("Node 22+ is needed for the Spot export regression");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
#[ignore = "requires Node 22+ to invoke the actual Spot exporter; run by Web CI"]
fn spot_roster_export_reopens_without_dropping_tail_records() {
    let opened = open_markdown_workbook(generate_roster(1000)).unwrap();
    let book = BookView::new(&opened.presentation);

    assert_eq!(book.value(0, 1000, 0), CellValue::Text("env-1000".into()));
    for number in [100, 999, 1000] {
        assert_eq!(
            book.value(1, number + 1, 0),
            CellValue::Text(format!("env-{number}").into()),
            "一覧 record {number}"
        );
        assert_eq!(
            book.value(2, number, 2),
            CellValue::Number(2.0),
            "突合・抽出 record {number}"
        );
    }
    assert_eq!(book.value(3, 1, 0), CellValue::Text("第一小".into()));
    assert_eq!(book.value(3, 1, 1), CellValue::Number(999.0));
    assert_eq!(book.value(3, 1, 2), CellValue::Number(0.0));
    assert_eq!(book.value(3, 2, 0), CellValue::Text("第二中".into()));
    assert_eq!(book.value(3, 2, 1), CellValue::Number(1.0));
    assert_eq!(book.value(3, 2, 2), CellValue::Number(1.0));
}

#[test]
#[ignore = "requires Node 22+ to invoke the actual Spot exporter; run by Web CI"]
fn spot_roster_export_handles_empty_and_single_record() {
    let opened = open_markdown_workbook(generate_roster(0)).unwrap();
    let book = BookView::new(&opened.presentation);
    for (sheet, row, col) in [
        (1, 2, 0),
        (1, 2, 1),
        (2, 1, 0),
        (2, 1, 2),
        (3, 1, 0),
        (3, 1, 1),
        (3, 1, 2),
    ] {
        let value = book.value(sheet, row, col);
        assert!(
            value.is_empty() || value == CellValue::Text("".into()),
            "unexpected value in empty roster at ({sheet}, {row}, {col}): {value:?}"
        );
    }

    let opened = open_markdown_workbook(generate_roster(1)).unwrap();
    let book = BookView::new(&opened.presentation);
    assert_eq!(book.value(1, 2, 0), CellValue::Text("env-1".into()));
    assert_eq!(book.value(1, 2, 1), CellValue::Text("山田 太郎".into()));
    assert_eq!(book.value(2, 1, 2), CellValue::Number(0.0));
    assert_eq!(book.value(3, 1, 0), CellValue::Text("第一小".into()));
    assert_eq!(book.value(3, 1, 1), CellValue::Number(1.0));
    assert_eq!(book.value(3, 1, 2), CellValue::Number(0.0));
}

#[test]
fn spot_roster_template_reopens_and_includes_a_pasted_record() {
    let template = include_str!("../../../www/samples/spot-roster-template.sheet.md");
    let opened = open_markdown_workbook(template.as_bytes().to_vec()).unwrap();
    let book = BookView::new(&opened.presentation);
    assert_eq!(book.value(1, 3, 0), CellValue::Text("demo-002".into()));
    assert_eq!(book.value(1, 4, 1), CellValue::Text("髙橋 一郎".into()));
    assert_eq!(book.value(3, 1, 1), CellValue::Number(2.0));
    assert_eq!(book.value(3, 2, 2), CellValue::Number(1.0));

    let end = "\n\n<!-- ibis-sheet: 一覧 -->";
    assert!(template.contains(end));
    let pasted = template.replacen(
        end,
        concat!(
            "\n| demo-004 | 2026-11-26T10:15:00Z | ",
            r#"{"answers":{"name":"高橋 一郎","shelter":"第二中"},"verification":{"trust_status":"unverified"}}"#,
            " |\n\n<!-- ibis-sheet: 一覧 -->",
        ),
        1,
    );
    let opened = open_markdown_workbook(pasted.into_bytes()).unwrap();
    let book = BookView::new(&opened.presentation);
    assert_eq!(book.value(1, 5, 0), CellValue::Text("demo-004".into()));
    assert_eq!(book.value(2, 4, 2), CellValue::Number(2.0));
    assert_eq!(book.value(3, 2, 1), CellValue::Number(2.0));
    assert_eq!(book.value(3, 2, 2), CellValue::Number(1.0));
}

#[test]
fn spot_roster_template_includes_the_last_supported_raw_row() {
    use std::fmt::Write;

    let template = include_str!("../../../www/samples/spot-roster-template.sheet.md");
    let (raw, sheets) = template.split_once("\n\n<!-- ibis-sheet: 一覧 -->").unwrap();
    let mut populated = raw.to_owned();
    for i in 4..=999 {
        let (name, shelter) = if i == 999 {
            ("高橋 一郎", "第二中")
        } else {
            ("山田 太郎", "第一小")
        };
        write!(
            populated,
            "\n| demo-{i:03} |  | {{\"answers\":{{\"name\":\"{name}\",\"shelter\":\"{shelter}\"}}}} |"
        )
        .unwrap();
    }
    populated.push_str("\n\n<!-- ibis-sheet: 一覧 -->");
    populated.push_str(sheets);

    let opened = open_markdown_workbook(populated.into_bytes()).unwrap();
    let book = BookView::new(&opened.presentation);
    assert_eq!(book.value(1, 1000, 0), CellValue::Text("demo-999".into()));
    assert_eq!(book.value(2, 999, 2), CellValue::Number(2.0));
    assert_eq!(book.value(3, 1, 1), CellValue::Number(997.0));
    assert_eq!(book.value(3, 2, 1), CellValue::Number(2.0));
    assert_eq!(book.value(3, 2, 2), CellValue::Number(1.0));
}
