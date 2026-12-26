// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! GitHub issue #159: the program itself, as a client starts it: standard input and output only, the log on standard error, and it ends when its input is closed.

use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

#[test]
fn mcp_the_program_talks_over_standard_input_and_output() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/mcp-tests/bin");
    std::fs::create_dir_all(&dir).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ibisOffice-mcp")).arg("--allow-dir").arg(&dir).arg("--read-only").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for (id, method) in [(1, "server/discover"), (2, "tools/list")] {
        writeln!(stdin, "{}", json!({ "jsonrpc": "2.0", "id": id, "method": method })).unwrap();
    }
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let lines: Vec<Value> = String::from_utf8(out.stdout).unwrap().lines().map(|l| serde_json::from_str(l).expect("stdout holds the messages only")).collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "ibisOffice");
    assert!(lines[1]["result"]["tools"].as_array().unwrap().iter().all(|t| t["annotations"]["readOnlyHint"] == true), "read-only was asked");
    // A wrong argument stops the program with a message on standard error.
    let bad = Command::new(env!("CARGO_BIN_EXE_ibisOffice-mcp")).arg("--allow-dir").arg("/no/such/folder").output().unwrap();
    assert_eq!(bad.status.code(), Some(2));
    assert!(bad.stdout.is_empty() && !bad.stderr.is_empty());
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn assistant_call(workspace: &std::path::Path, name: &str, arguments: Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ibisOffice-mcp"))
        .arg("--assistant-workspace")
        .arg(workspace)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}})
    ).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].clone()
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn headless_assistant_results_survive_mcp_client_exit() {
    let folder = tempfile::tempdir().unwrap();
    let (endpoint, worker) = ibis_mcp::assistant_endpoint::start_demo(folder.path()).unwrap();
    let call = |name, arguments| assistant_call(folder.path(), name, arguments);
    let sessions = call("assistant_list_sessions", json!({}));
    let session = &sessions["structuredContent"]["sessions"][0];
    assert_eq!(session["kind"], "headless");
    assert_eq!(
        session["operations"],
        json!(["assistant_status", "assistant_prompt", "assistant_result"])
    );
    let id = &session["session_id"];
    let outcome = call(
        "assistant_prompt",
        json!({"session_id":id,"text":"Please respond"}),
    );
    assert_eq!(outcome["isError"], false);
    let run = &outcome["structuredContent"]["run_id"];
    let outcome = call("assistant_result", json!({"session_id":id,"run_id":run}));
    assert_eq!(outcome["isError"], false);
    let result = &outcome["structuredContent"];
    assert_eq!(result["summary"]["state"], "completed");
    assert!(result["events"].as_array().unwrap().iter().any(|event|
        event["event"] == "message" && event["text"] == "Headless Assistant demo response."));
    let denied = call("assistant_apply", json!({"session_id":id,"run_id":run}));
    assert_eq!(denied["isError"], true);
    drop(endpoint);
    worker.join().unwrap();
    assert_eq!(
        call("assistant_list_sessions", json!({}))["structuredContent"]["sessions"],
        json!([])
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn document_assistant_extracts_supported_files_without_writing() {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("notes.md"), "# Meeting\n\nDecisions are final.\n").unwrap();
    let (evidence_tx, evidence_rx) = mpsc::channel();
    let (endpoint, worker) = ibis_mcp::workbook_assistant::start(folder.path(), move |evidence| {
        evidence_tx.send(evidence.clone()).unwrap();
        Ok("Document summary".into())
    }).unwrap();
    let call = |name, arguments| assistant_call(folder.path(), name, arguments);
    let sessions = call("assistant_list_sessions", json!({}));
    let session = &sessions["structuredContent"]["sessions"][0];
    assert_eq!(session["label"], "Document Assistant");
    assert!(session["operations"].as_array().unwrap().contains(&json!("assistant_inspect_document")));
    let id = &session["session_id"];
    assert_eq!(call("assistant_inspect_document", json!({"session_id":id,"path":"../notes.md"}))["isError"], true);
    let accepted = call("assistant_inspect_document", json!({"session_id":id,"path":"notes.md"}));
    let run = &accepted["structuredContent"]["run_id"];
    assert!(run.is_u64(), "{accepted}");
    let evidence = evidence_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(evidence["format"], "markdown");
    assert!(evidence["markdown"].as_str().unwrap().contains("Decisions are final."));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let result = call("assistant_result", json!({"session_id":id,"run_id":run}));
        if result["structuredContent"]["summary"]["state"] == "completed" {
            assert!(result["structuredContent"]["events"].as_array().unwrap().iter().any(|event| event["text"] == "Document summary"));
            break;
        }
        assert!(Instant::now() < deadline, "{result}");
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(std::fs::read_to_string(folder.path().join("notes.md")).unwrap(), "# Meeting\n\nDecisions are final.\n");
    drop(endpoint);
    worker.join().unwrap();
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn workbook_assistant_reports_queue_progress_and_failures_across_client_processes() {
    use std::sync::{Mutex, mpsc};
    use std::time::{Duration, Instant};

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("report.xlsx");
    let source = folder.path().join("source.xlsx");
    std::fs::write(&source, include_bytes!("../../ibis-odf/tests/fixtures/ods_features.xlsx")).unwrap();
    let mut fixture = ibis_doc_service::Service::new(&[folder.path().to_owned()], false, Default::default());
    let document = fixture.call("app_open_document", &json!({"path":source})).unwrap();
    let id = &document["document_id"];
    fixture.call("xlsx_set_cells", &json!({"document_id":id,"sheet":"Data","range":"F1","values":"=SUM(A1:A2)"})).unwrap();
    fixture.call("app_save_document", &json!({"document_id":id,"path":path})).unwrap();
    let (evidence_tx, evidence_rx) = mpsc::channel();
    let (finish, wait_to_finish) = mpsc::channel();
    let wait_to_finish = Mutex::new(wait_to_finish);
    let (endpoint, worker) = ibis_mcp::workbook_assistant::start(folder.path(), move |evidence| {
        evidence_tx.send(evidence.clone()).unwrap();
        wait_to_finish.lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
        Ok("Workbook summary".into())
    }).unwrap();
    let call = |name, arguments| assistant_call(folder.path(), name, arguments);
    let listed = call("assistant_list_sessions", json!({}));
    let session = &listed["structuredContent"]["sessions"][0];
    let id = &session["session_id"];
    assert_eq!(session["label"], "Document Assistant");
    assert!(session["operations"].as_array().unwrap().contains(&json!("assistant_inspect_document")));
    assert!(session["operations"].as_array().unwrap().contains(&json!("assistant_inspect_workbook")));
    let send = |path| call("assistant_inspect_workbook", json!({"session_id":id,"path":path}));
    assert_eq!(send("../report.xlsx")["isError"], true);
    let accepted = send("report.xlsx");
    let run = &accepted["structuredContent"]["run_id"];
    assert!(run.is_u64(), "{accepted}");
    let evidence = evidence_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(evidence["sheets"][0]["sheet"], "Data");
    assert_eq!(evidence["sheets"][0]["formula_examples"][0]["formula"], "=SUM(A1:A2)");
    let result = |run: &Value| call("assistant_result", json!({"session_id":id,"run_id":run}))["structuredContent"].clone();
    let running = result(run);
    assert_eq!(running["summary"]["state"], "running");
    assert!(running["events"].as_array().unwrap().iter().any(|event| event["stage"] == "summarizing"));
    let second = send("report.xlsx");
    assert_eq!(second["structuredContent"]["state"], "queued");
    let queued = &second["structuredContent"]["run_id"];
    assert_ne!(queued, run);
    let missing = send("missing.xlsx");
    let missing = &missing["structuredContent"]["run_id"];
    assert_eq!(result(queued)["summary"]["state"], "queued");
    assert_eq!(result(missing)["summary"]["state"], "queued");
    finish.send(()).unwrap();
    let wait = |run: &Value, state: &str| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let response = result(run);
            if response["summary"]["state"] == state {
                return response;
            }
            assert!(Instant::now() < deadline, "{response}");
            std::thread::sleep(Duration::from_millis(25));
        }
    };
    let completed = wait(run, "completed");
    assert!(completed["events"].as_array().unwrap().iter().any(|event| event["text"] == "Workbook summary"));
    evidence_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(result(queued)["summary"]["state"], "running");
    assert_eq!(result(missing)["summary"]["state"], "queued");
    finish.send(()).unwrap();
    let second_done = wait(queued, "completed");
    assert_eq!(second_done["run_id"], *queued);
    let failed = wait(missing, "error");
    assert_eq!(failed["summary"]["event"]["code"], "file_not_found");
    drop(endpoint);
    worker.join().unwrap();
}

/// GitHub issue #371, T11: the way Kiro talks (2026-07-28, `tasks/doc/test-design/issue-371.md`): `server/discover`, `tools/list` and `tools/call` with the version,
/// the client's capabilities and name in `_meta`, to the program started with `--allow-dir`, and every result has what 2026-07-28 requires.
#[test]
fn mcp_the_program_answers_kiro_in_2026_07_28() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/mcp-tests/bin-371");
    std::fs::create_dir_all(&dir).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ibisOffice-mcp")).arg("--allow-dir").arg(&dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let meta = json!({ "io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientCapabilities": {}, "io.modelcontextprotocol/clientInfo": { "name": "Kiro", "version": "1.6.32" } });
    for (id, method, params) in [(1, "server/discover", json!({ "_meta": meta })), (2, "tools/list", json!({ "_meta": meta })), (3, "tools/call", json!({ "_meta": meta, "name": "app_get_version", "arguments": {} }))] {
        writeln!(stdin, "{}", json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).unwrap();
    }
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let lines: Vec<Value> = String::from_utf8(out.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 3);
    for (line, cacheable) in lines.iter().zip([true, true, false]) {
        let r = &line["result"];
        assert_eq!(r["resultType"], "complete", "{line}");
        assert_eq!(r["ttlMs"].is_u64() && r["cacheScope"].is_string(), cacheable, "{line}");
    }
    assert!(!lines[1]["result"]["tools"].as_array().unwrap().is_empty());
    assert_eq!(lines[2]["result"]["isError"], false);
}

/// K0424: a client that keeps the input open and waits for each answer: the program opens, changes and saves one document after another, and ends when the input is closed, not before.
#[test]
fn mcp_the_program_saves_one_document_after_another() {
    use std::io::BufRead;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = root.join("target/mcp-tests/bin-k0424");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ibisOffice-mcp")).arg("--allow-dir").arg(&dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut id = 0;
    let mut call = |method: &str, params: Value| -> Result<Value, String> {
        id += 1;
        writeln!(stdin, "{}", json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).map_err(|e| format!("{method} {params}: {e}"))?;
        let mut line = String::new();
        stdout.read_line(&mut line).map_err(|e| e.to_string())?;
        serde_json::from_str::<Value>(&line).map(|v| v["result"].clone()).map_err(|_| format!("the program ended at {method} {params}"))
    };
    let mut run = || -> Result<(), String> {
        call("initialize", json!({ "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } }))?;
        for n in 0..8 {
            let file = ["inline", "floating", "nested", "alone"][n % 4];
            let from = dir.join(format!("{n}-{file}.docx"));
            let fixture = root.join(format!("test/fixtures/k0408/{file}.docx"));
            if fixture.is_file() {
                std::fs::copy(&fixture, &from).unwrap();
            } else {
                std::fs::write(&from, ibis_formats::blank_file(ibis_formats::Kind::Document).unwrap()).unwrap();
            }
            let mut tool = |name: &str, args: Value| {
                let r = call("tools/call", json!({ "name": name, "arguments": args }))?;
                if r["isError"] == false { Ok(r["structuredContent"].clone()) } else { Err(format!("{name}: {r}")) }
            };
            let d = tool("app_open_document", json!({ "path": from.to_string_lossy() }))?["document_id"].clone();
            tool("docx_insert_text", json!({ "document_id": d, "at": { "paragraph": 0, "offset": 0 }, "text": "New " }))?;
            tool("app_save_document", json!({ "document_id": d, "path": dir.join(format!("{n}-saved.docx")).to_string_lossy() }))?;
            tool("app_close_document", json!({ "document_id": d, "discard": true }))?;
        }
        Ok(())
    };
    let done = run();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    let left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).filter(|n| n.to_string_lossy().ends_with(".ibis-saving")).collect();
    assert!(done.is_ok() && out.status.success() && left.is_empty(), "{done:?}, {}, stderr {:?}, left {left:?}", out.status, String::from_utf8_lossy(&out.stderr));
}
