// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! K0400 through the service, as a client works: a cell typed with `xlsx_set_cells`, and the saved file has the new values of the hidden sheets' formulas
//! (every path and the undo: `ibis-formats/tests/k0400_hidden_formulas.rs`).
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

fn mark_sheet_hidden(path: &std::path::Path, very_hidden: bool) {
    let mut package = ibis_ooxml::Package::open(std::fs::read(path).unwrap()).unwrap();
    let wb_xml = String::from_utf8(package.read("xl/workbook.xml").unwrap()).unwrap();
    let state = if very_hidden { "veryHidden" } else { "hidden" };
    let patched = wb_xml.replacen("name=\"裏\" ", &format!("name=\"裏\" state=\"{state}\" "), 1);
    assert_ne!(patched, wb_xml, "hidden sheet entry must be marked {state}: {wb_xml}");
    package.set_bytes("xl/workbook.xml", patched.into_bytes());
    std::fs::write(path, package.save(ibis_ooxml::SaveOptions::default()).unwrap()).unwrap();
}

#[test]
fn k0400_a_hidden_sheets_values_are_saved_by_the_service() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = root.join("target/mcp-tests/k0400");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ibisOffice-mcp")).arg("--allow-dir").arg(&dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut id = 0u64;
    let mut call = |name: &str, arguments: Value| -> Value {
        id += 1;
        writeln!(stdin, "{}", json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": name, "arguments": arguments } })).unwrap();
        let mut line = String::new();
        assert!(stdout.read_line(&mut line).unwrap() > 0, "{name}: the service answered");
        let answer: Value = serde_json::from_str(&line).unwrap();
        assert!(answer["result"].is_object() && answer["result"]["isError"] != true, "{name}: {answer}");
        answer["result"]["structuredContent"].clone()
    };
    for file in ["hidden.xlsx", "very-hidden.xlsx"] {
        let (path, saved) = (dir.join(file), dir.join(format!("saved-{file}")));
        let fixture = root.join("test/fixtures/k0400-hidden").join(file);
        if fixture.is_file() {
            std::fs::copy(&fixture, &path).unwrap();
        } else {
            let seed = dir.join(format!("seed-{file}"));
            std::fs::write(&seed, ibis_formats::blank_file(ibis_formats::Kind::Workbook).unwrap()).unwrap();
            let seed_doc = call("app_open_document", json!({ "path": seed.to_string_lossy() }))["document_id"].as_str().unwrap().to_string();
            call("xlsx_rename_sheet", json!({ "document_id": seed_doc, "sheet": "Sheet1", "name": "データ" }));
            call("xlsx_set_cells", json!({ "document_id": seed_doc, "sheet": "データ", "range": "B2:C3", "values": [[80, "=SUM(B2:B3)"], [20, ""]] }));
            call("xlsx_add_sheet", json!({ "document_id": seed_doc, "name": "裏" }));
            call("xlsx_set_cells", json!({ "document_id": seed_doc, "sheet": "裏", "range": "B1:B3", "values": [["=データ!C2"], ["=SUM(データ!B2:B3)"], ["=B1"]] }));
            call("app_save_document", json!({ "document_id": seed_doc, "path": path.to_string_lossy() }));
            call("app_close_document", json!({ "document_id": seed_doc, "discard": true }));
            mark_sheet_hidden(&path, file.starts_with("very-"));
        }
        let doc = call("app_open_document", json!({ "path": path.to_string_lossy() }))["document_id"].as_str().unwrap().to_string();
        call("xlsx_set_cells", json!({ "document_id": doc, "sheet": "データ", "range": "B3", "values": 99 }));
        call("app_save_document", json!({ "document_id": doc, "path": saved.to_string_lossy() }));
        call("app_close_document", json!({ "document_id": doc, "discard": true }));
        let package = ibis_ooxml::Package::open(std::fs::read(&saved).unwrap()).unwrap();
        for (part, cells) in [("sheet1", 1), ("sheet2", 3)] {
            let xml = String::from_utf8(package.read(&format!("xl/worksheets/{part}.xml")).unwrap()).unwrap();
            assert_eq!(xml.matches("<v>179</v>").count(), cells, "{file}: {part}: {xml}");
        }
    }
    drop(stdin);
    let _ = child.wait();
}
