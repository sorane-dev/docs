// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! GitHub issue #159: the protocol over a standard input and output (design 8, 3): the 2026-07-28 and the 2025-11-25 ways in, errors, and a document edited through `tools/call`.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use ibis_doc_service::{Limits, Service};
use serde_json::{Value, json};

fn sandbox(test: &str, files: &[&str]) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/mcp-tests").join(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for f in files {
        std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/editing").join(f), dir.join(f)).unwrap();
    }
    dir.canonicalize().unwrap()
}

/// The answers to the lines, one a line.
fn talk(service: Service, lines: &[String]) -> Vec<Value> {
    let input = lines.join("\n") + "\n";
    let mut output = Vec::new();
    ibis_mcp::serve(service, Cursor::new(input.into_bytes()), &mut output).unwrap();
    String::from_utf8(output).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn request(id: u64, method: &str, params: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string()
}

fn empty_service() -> Service {
    Service::new(&[], false, Limits::default())
}

#[test]
fn mcp_both_versions_are_answered() {
    if !fixtures_present() { return; }
    let answers = talk(
        empty_service(),
        &[
            // 2025-11-25: the handshake, then a notification (no answer), then the tools.
            request(1, "initialize", json!({ "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } })),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string(),
            request(2, "tools/list", json!({})),
            // 2026-07-28: no handshake; the version is in the request.
            request(3, "server/discover", json!({ "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28" } })),
            request(4, "tools/list", json!({ "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28" } })),
            request(5, "tools/list", json!({ "_meta": { "io.modelcontextprotocol/protocolVersion": "2024-01-01" } })),
            request(6, "ping", json!({})),
            request(7, "nothing/here", json!({})),
        ],
    );
    assert_eq!(answers.len(), 7, "the notification has no answer");
    assert_eq!(answers[0]["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(answers[0]["result"]["serverInfo"]["name"], "ibisOffice");
    assert_eq!(answers[0]["result"]["serverInfo"]["version"], ibis_mcp::VERSION);
    assert!(ibis_mcp::VERSION.starts_with("0.8.") && ibis_mcp::VERSION != "0.8.0", "the app's version (build-version.txt), not the crate's: {}", ibis_mcp::VERSION);
    let tools = answers[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), answers[3]["result"]["tools"].as_array().unwrap().len(), "the same tools in both versions");
    assert!(tools.iter().any(|t| t["name"] == "docx_replace_text" && t["inputSchema"]["type"] == "object"));
    assert_eq!(answers[1]["result"], json!({ "tools": tools }));
    assert_eq!(answers[2]["result"]["supportedVersions"], json!(["2026-07-28", "2025-11-25"]));
    for answer in [&answers[2], &answers[3]] {
        assert_eq!(answer["result"]["resultType"], "complete");
        assert_eq!(answer["result"]["cacheScope"], "private");
        assert_eq!(answer["result"]["ttlMs"], 0);
    }
    assert_eq!(answers[4]["error"]["code"], -32602, "an unsupported version");
    assert_eq!(answers[5]["result"], json!({}));
    assert_eq!(answers[6]["error"]["code"], -32601);
    // An older version asked at the handshake is answered with the one the server has.
    let answers = talk(empty_service(), &[request(1, "initialize", json!({ "protocolVersion": "2024-11-05" }))]);
    assert_eq!(answers[0]["result"]["protocolVersion"], "2025-11-25");
}

#[test]
fn modern_mcp_results_follow_the_requested_version() {
    let modern = |id, method, mut params: Value| {
        params["_meta"] = json!({ "io.modelcontextprotocol/protocolVersion": "2026-07-28" });
        request(id, method, params)
    };
    let answers = talk(empty_service(), &[
        request(1, "server/discover", json!({})),
        modern(2, "resources/list", json!({})),
        modern(3, "resources/templates/list", json!({})),
        modern(4, "resources/read", json!({ "uri": "sorane://harness/overview" })),
        modern(5, "prompts/list", json!({})),
        modern(6, "prompts/get", json!({ "name": "japanese-documents" })),
        modern(7, "tools/call", json!({ "name": "app_list_documents" })),
        modern(8, "tools/call", json!({ "name": "app_open_document" })),
        modern(9, "tools/call", json!({ "name": "no_such_tool" })),
        modern(10, "ping", json!({})),
        request(11, "tools/list", json!({ "_meta": { "io.modelcontextprotocol/protocolVersion": "2025-11-25" } })),
    ]);
    for answer in &answers[..5] {
        assert_eq!(answer["result"]["resultType"], "complete");
        assert_eq!(answer["result"]["cacheScope"], "private");
        assert_eq!(answer["result"]["ttlMs"], 0);
    }
    assert_eq!(answers[2]["result"]["resourceTemplates"], json!([]));
    assert!(answers[3]["result"]["contents"].is_array());
    assert!(answers[5]["result"]["messages"].is_array());
    for answer in [&answers[5], &answers[6], &answers[7], &answers[9]] {
        let result = answer["result"].as_object().unwrap();
        assert_eq!(result["resultType"], "complete");
        assert!(!result.contains_key("cacheScope"));
        assert!(!result.contains_key("ttlMs"));
    }
    assert_eq!(answers[6]["result"]["isError"], false);
    assert_eq!(answers[7]["result"]["isError"], true);
    assert_eq!(answers[8]["error"]["code"], -32602);
    assert!(answers[8].get("result").is_none());
    let legacy = answers[10]["result"].as_object().unwrap();
    assert!(legacy["tools"].is_array());
    assert_eq!(legacy.len(), 1);
}

#[test]
fn mcp_bad_messages_are_answered_not_fatal() {
    if !fixtures_present() { return; }
    let big = format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\",\"params\":{{\"x\":\"{}\"}}}}", "a".repeat(100_000));
    let answers = talk(empty_service(), &["{not json".into(), "[1,2]".into(), json!({ "jsonrpc": "2.0", "id": 9 }).to_string(), big, request(2, "tools/call", json!({ "name": "no_such_tool" })), request(3, "tools/call", json!({ "arguments": {} })), request(4, "ping", json!({}))]);
    assert_eq!(answers[0]["error"]["code"], -32700);
    assert_eq!(answers[1]["error"]["code"], -32600);
    assert_eq!(answers[2]["error"]["code"], -32600);
    assert_eq!(answers[3]["result"], json!({}));
    assert_eq!(answers[4]["error"]["code"], -32602);
    assert_eq!(answers[5]["error"]["code"], -32602);
    assert_eq!(answers[6]["result"], json!({}), "the server goes on after a bad message");
}

#[test]
fn mcp_a_document_is_edited_through_tools_call() {
    ibis_test_support::require_private_fixtures!("test/editing");
    let dir = sandbox("call", &["autospace-letters.docx"]);
    let service = Service::new(&[dir.clone()], false, Limits::default());
    let call = |id: u64, name: &str, arguments: Value| request(id, "tools/call", json!({ "name": name, "arguments": arguments }));
    // The document_id is only known after the first answer, so the conversation is in two parts.
    let first = talk(service, &[call(1, "app_open_document", json!({ "path": dir.join("autospace-letters.docx").to_string_lossy() }))]);
    assert_eq!(first[0]["result"]["isError"], false);
    assert_eq!(first[0]["result"]["_meta"], Value::Null, "opening a document returns no document text");
    // A new service (the first one is gone with its input): the whole conversation goes through one input, ids are read from the previous answers by the test.
    let service = Service::new(&[dir.clone()], false, Limits::default());
    let mut server = ibis_mcp::Server::new(service);
    let answer = |server: &mut ibis_mcp::Server, line: String| -> Value { serde_json::from_str(&server.handle(&line).unwrap()).unwrap() };
    let opened = answer(&mut server, call(1, "app_open_document", json!({ "path": dir.join("autospace-letters.docx").to_string_lossy() })));
    let id = opened["result"]["structuredContent"]["document_id"].as_str().unwrap().to_string();
    let read = answer(&mut server, call(2, "docx_list_paragraphs", json!({ "document_id": id, "limit": 1 })));
    assert!(read["result"]["_meta"]["io.ibisoffice/untrusted-content"].is_string(), "document text is marked as data");
    assert_eq!(read["result"]["content"][0]["type"], "text");
    let edit = answer(&mut server, call(3, "docx_insert_text", json!({ "document_id": id, "at": { "paragraph": 0, "offset": 0 }, "text": "MCP " })));
    assert_eq!(edit["result"]["structuredContent"]["dirty"], true);
    let saved = answer(&mut server, call(4, "app_save_document", json!({ "document_id": id, "path": dir.join("out.docx").to_string_lossy() })));
    assert_eq!(saved["result"]["isError"], false, "{saved}");
    // A tool error is a result with isError, and has the code.
    let refused = answer(&mut server, call(5, "app_open_document", json!({ "path": outside_path() })));
    assert_eq!(refused["result"]["isError"], true);
    assert_eq!(refused["result"]["structuredContent"]["error"]["code"], "not_allowed_path");
    let reopened = answer(&mut server, call(6, "app_open_document", json!({ "path": dir.join("out.docx").to_string_lossy() })));
    let id2 = reopened["result"]["structuredContent"]["document_id"].as_str().unwrap().to_string();
    let text = answer(&mut server, call(7, "docx_get_text", json!({ "document_id": id2, "format": "plain" })));
    assert!(text["result"]["structuredContent"]["text"].as_str().unwrap().starts_with("MCP "));
}

#[test]
fn mcp_read_only_does_not_list_or_run_what_changes() {
    if !fixtures_present() { return; }
    let service = Service::new(&[], true, Limits::default());
    let mut server = ibis_mcp::Server::new(service);
    let list: Value = serde_json::from_str(&server.handle(&request(1, "tools/list", json!({}))).unwrap()).unwrap();
    let tools = list["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().all(|t| t["annotations"]["readOnlyHint"] == true));
    assert!(!tools.iter().any(|t| t["name"] == "app_save_document" || t["name"] == "docx_insert_text"));
    let call: Value = serde_json::from_str(&server.handle(&request(2, "tools/call", json!({ "name": "docx_insert_text", "arguments": {} }))).unwrap()).unwrap();
    assert_eq!(call["error"]["code"], -32602);
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
#[test]
fn mcp_sqlite_queries_are_available_in_read_only_mode() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("analysis.sqlite3");
    std::fs::write(&path, include_bytes!("../../ibis-doc-model/src/query/fixtures/external.sqlite3")).unwrap();
    let csv = dir.path().join("labels.csv");
    std::fs::write(&csv, "code,label\n001,市役所\n").unwrap();
    let service = Service::new(&[dir.path().to_path_buf()], true, Limits::default());
    let answers = talk(service, &[
        request(1, "tools/list", json!({})),
        request(2, "tools/call", json!({
            "name": "app_get_sqlite_row_counts",
            "arguments": {"path": path, "table": "sales \"2026\"", "group_by": "remark", "filters": [{"column":"remark","operator":"is_null"}]},
        })),
        request(3, "tools/call", json!({
            "name":"app_get_sqlite_query_result",
            "arguments":{"path":path,"sql":"SELECT ? AS label","params":["分析"]},
        })),
        request(4, "tools/call", json!({
            "name":"app_get_sqlite_dataset_schema",
            "arguments":{"datasets":[{"source":csv,"alias":"labels"}]},
        })),
    ]);
    let tools = answers[0]["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|tool| tool["name"] == "app_get_sqlite_row_counts" && tool["annotations"]["readOnlyHint"] == true));
    assert!(tools.iter().any(|tool| tool["name"] == "app_get_sqlite_query_result" && tool["annotations"]["readOnlyHint"] == true));
    assert!(tools.iter().any(|tool| {
        tool["name"] == "app_get_sqlite_dataset_schema" && tool["annotations"]["readOnlyHint"] == true
    }));
    assert!(!tools.iter().any(|tool| tool["name"] == "xlsx_insert_sqlite_query_table" || tool["name"] == "xlsx_insert_pivot_table"));
    let result = &answers[1]["result"];
    assert_eq!(result["isError"], false);
    assert!(result["_meta"]["io.ibisoffice/untrusted-content"].is_string());
    assert_eq!(result["structuredContent"]["groups"], json!([{"value":null,"count":1}]));
    let query = &answers[2]["result"];
    assert_eq!(query["isError"], false);
    assert!(query["_meta"]["io.ibisoffice/untrusted-content"].is_string());
    assert_eq!(query["structuredContent"]["columns"], json!(["label"]));
    assert_eq!(query["structuredContent"]["rows"], json!([["分析"]]));
    let schema = &answers[3]["result"];
    assert_eq!(schema["isError"], false);
    assert!(schema["_meta"]["io.ibisoffice/untrusted-content"].is_string());
    assert_eq!(schema["structuredContent"], json!({"datasets":[
        {"alias":"labels","format":"csv","columns":[
            {"name":"code","sql_type":"TEXT"},{"name":"label","sql_type":"TEXT"},
        ]},
    ]}));
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
#[test]
fn mcp_jet_inspect_schema_is_available_in_read_only_mode() {
    let dir = tempfile::tempdir().unwrap();
    let bad_mdb = dir.path().join("invalid.mdb");
    std::fs::write(&bad_mdb, b"not a jet database").unwrap();
    let service = Service::new(&[dir.path().to_path_buf()], true, Limits::default());
    let answers = talk(service, &[
        request(1, "tools/list", json!({})),
        request(2, "tools/call", json!({
            "name": "app_get_jet_schema",
            "arguments": {"path": bad_mdb},
        })),
    ]);
    let tools = answers[0]["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|tool| {
        tool["name"] == "app_get_jet_schema" && tool["annotations"]["readOnlyHint"] == true
    }));
    assert!(tools.iter().any(|tool| {
        tool["name"] == "app_get_jet_migration_markdown" && tool["annotations"]["readOnlyHint"] == true
    }));
    assert!(tools.iter().any(|tool| {
        tool["name"] == "app_get_jet_vba" && tool["annotations"]["readOnlyHint"] == true
    }));
    assert!(tools.iter().any(|tool| {
        tool["name"] == "app_get_jet_form" && tool["annotations"]["readOnlyHint"] == true
    }));
    assert!(tools.iter().any(|tool| {
        tool["name"] == "app_export_jet_bundle" && tool["annotations"]["readOnlyHint"] == true
    }));
    assert!(tools.iter().any(|tool| {
        tool["name"] == "app_get_jet_sqlite_verification" && tool["annotations"]["readOnlyHint"] == true
    }));
    assert!(tools.iter().any(|tool| {
        tool["name"] == "app_get_ese_schema" && tool["annotations"]["readOnlyHint"] == true
    }));
    assert!(tools.iter().any(|tool| {
        tool["name"] == "app_list_pst_folders" && tool["annotations"]["readOnlyHint"] == true
    }));
    assert!(tools.iter().any(|tool| {
        tool["name"] == "app_get_dbf_schema" && tool["annotations"]["readOnlyHint"] == true
    }));
    assert!(tools.iter().any(|tool| {
        tool["name"] == "app_get_legacy_xml_structure" && tool["annotations"]["readOnlyHint"] == true
    }));
    assert!(tools.iter().any(|tool| {
        tool["name"] == "app_get_fixed_width_rows" && tool["annotations"]["readOnlyHint"] == true
    }));
    assert!(tools.iter().any(|tool| {
        tool["name"] == "app_get_bson_schema" && tool["annotations"]["readOnlyHint"] == true
    }));
    assert!(tools.iter().any(|tool| {
        tool["name"] == "app_get_tensor_info" && tool["annotations"]["readOnlyHint"] == true
    }));
    assert!(!tools.iter().any(|tool| {
        matches!(tool["name"].as_str(), Some("app_apply_sqlite_statements" | "app_export_jet_sqlite" | "app_export_jet_attachments" | "app_export_jet_html" | "app_export_jet_reports_html" | "app_export_database_xlsx" | "app_export_database_web_app" | "app_export_database_mdbx" | "app_apply_xlsx_to_sqlite" | "app_export_dbf_sqlite" | "app_export_fixed_width_sqlite" | "app_export_bson_sqlite" | "app_export_ese_sqlite" | "app_export_pst_sqlite"))
    }));
    assert_eq!(answers[1]["result"]["isError"], true);
}

#[test]
fn mcp_doc_extract_markdown_is_available_in_read_only_mode() {
    let dir = tempfile::tempdir().unwrap();
    let md_path = dir.path().join("notes.md");
    std::fs::write(&md_path, "# Hello\n\n0123456789abcdef").unwrap();
    let csv_path = dir.path().join("sample.csv");
    std::fs::write(&csv_path, "code,name\nA01,Tokyo\n").unwrap();

    let service = Service::new(&[dir.path().to_path_buf()], true, Limits::default());
    let answers = talk(service, &[
        request(1, "tools/list", json!({})),
        request(2, "tools/call", json!({
            "name": "app_get_document_markdown",
            "arguments": {"path": md_path, "offset": 0, "max_chars": 9},
        })),
        request(3, "tools/call", json!({
            "name": "app_get_document_markdown",
            "arguments": {"path": md_path, "offset": 9, "max_chars": 100},
        })),
        request(4, "tools/call", json!({
            "name": "app_get_document_markdown",
            "arguments": {"path": csv_path},
        })),
    ]);
    let tools = answers[0]["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|tool| {
        tool["name"] == "app_get_document_markdown" && tool["annotations"]["readOnlyHint"] == true
    }));

    let page1 = &answers[1]["result"];
    assert_eq!(page1["isError"], false);
    assert!(page1["_meta"]["io.ibisoffice/untrusted-content"].is_string());
    assert_eq!(page1["structuredContent"]["format"], "markdown");
    assert_eq!(page1["structuredContent"]["truncated"], true);
    assert_eq!(page1["structuredContent"]["next_offset"], 9);
    assert_eq!(page1["structuredContent"]["markdown"], "# Hello\n\n");

    let page2 = &answers[2]["result"];
    assert_eq!(page2["isError"], false);
    assert_eq!(page2["structuredContent"]["truncated"], false);
    assert_eq!(page2["structuredContent"]["markdown"], "0123456789abcdef");

    let csv_res = &answers[3]["result"];
    assert_eq!(csv_res["isError"], false);
    assert_eq!(csv_res["structuredContent"]["format"], "workbook");
    assert!(csv_res["structuredContent"]["markdown"].as_str().unwrap().contains("A01"));
}

/// An existing file outside every allowed folder (`/etc/passwd` is not an absolute path on Windows).
fn outside_path() -> &'static str {
    if cfg!(windows) { r"C:\Windows\win.ini" } else { "/etc/passwd" }
}

/// The company's own test files this file reads (`test/<folder>`): in a tree that has none of them the tests say so and end (`ibis_doc_model::test_fixture`, GitHub issue #348).
fn fixtures_present() -> bool {
    ["editing"].iter().all(|f| ibis_doc_model::test_fixture::folder(f).is_some())
}
