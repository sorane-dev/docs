// SPDX-License-Identifier: AGPL-3.0-only

use std::{
    io,
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

use ibis_doc_service::{Limits, Service, ToolError};
use serde_json::{Value, json};

use crate::assistant_endpoint::{BoundSocket, SocketLifetime};

pub fn start(
    workspace: &Path,
    summarize: impl Fn(&Value) -> Result<String, String> + Send + Sync + 'static,
) -> io::Result<(SocketLifetime, thread::JoinHandle<()>)> {
    let root = workspace.canonicalize()?;
    let socket = BoundSocket::bind_workspace(&root)?;
    let busy = Arc::new(AtomicBool::new(false));
    let summarize = Arc::new(summarize);

    let (lifetime, _, worker) = socket.start(&["inspect_workbook", "inspect_document"], move |(request, deadline, answer), events| {
        let response = match request["op"].as_str() {
            Some("status") => json!({
                "kind":"headless", "label":"Document Assistant",
                "path":null, "document_ready":false, "streaming":busy.load(Ordering::Acquire),
                "operations":["assistant_status","assistant_inspect_document","assistant_inspect_workbook","assistant_result"],
            }),
            Some("inspect_workbook" | "inspect_document") if std::time::Instant::now() >= deadline => {
                json!({"error":"Assistant request expired"})
            }
            Some(operation @ ("inspect_workbook" | "inspect_document")) => match document_path(&request["path"], &root, operation == "inspect_workbook") {
                Err(error) => json!({"error":error}),
                Ok(_) if request["queue_phase"] == "admit" => json!({"accepted":true}),
                Ok(_) if busy.load(Ordering::Acquire) => json!({"retry":true}),
                Ok(path) => {
                    let Some(run) = request["run_id"].as_u64() else {
                        return answer.send(json!({"error":"run_id is required"})).map_err(io::Error::other);
                    };
                    busy.store(true, Ordering::Release);
                    emit(events, json!({"event":"started","run_id":run}));
                    let (root, busy, summarize, events) =
                        (root.clone(), busy.clone(), summarize.clone(), events.clone());
                    let workbook = operation == "inspect_workbook";
                    thread::spawn(move || {
                        let evidence = if workbook { inspect_workbook(&root, &path, run, &events) } else { inspect_document(&root, &path, run, &events) };
                        let result = evidence.map_err(|error| error.to_json())
                            .and_then(|evidence| {
                                emit(&events, json!({"event":"progress","run_id":run,"stage":"summarizing"}));
                                summarize(&evidence).map_err(|error| json!({"code":"summary_failed","message":error}))
                            });
                        match result {
                            Ok(text) => {
                                emit(&events, json!({"event":"message","run_id":run,"text":bounded(&text, 12_000)}));
                                emit(&events, json!({"event":"completed","run_id":run,"review":false}));
                            }
                            Err(error) => emit(&events, json!({"event":"error","run_id":run,"code":error["code"],"message":bounded(error["message"].as_str().unwrap_or_default(), 2048)})),
                        }
                        busy.store(false, Ordering::Release);
                    });
                    json!({"run_id":run})
                }
            },
            _ => json!({"error":"unsupported Document Assistant request"}),
        };
        answer.send(response).map_err(io::Error::other)
    });
    Ok((lifetime, worker))
}

fn document_path(value: &Value, root: &Path, workbook_only: bool) -> Result<PathBuf, &'static str> {
    let name = value.as_str().ok_or("path is required")?;
    let path = Path::new(name);
    if name.contains('\\')
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
        || workbook_only && !path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("xlsx"))
    {
        return Err(if workbook_only { "path must identify an XLSX relative to the shared workspace" } else { "path must identify a document relative to the shared workspace" });
    }
    Ok(root.join(path))
}

fn inspect_workbook(
    root: &Path,
    path: &Path,
    run: u64,
    events: &mpsc::Sender<Value>,
) -> Result<Value, ToolError> {
    emit(
        events,
        json!({"event":"progress","run_id":run,"stage":"opening"}),
    );
    let mut service = Service::new(&[root.to_owned()], true, Limits::default());
    let opened = service.call("app_open_document", &json!({"path":path}))?;
    if opened["kind"] != "xlsx" {
        return Err(ToolError::invalid("the file is not an XLSX workbook"));
    }
    let document_id = &opened["document_id"];
    emit(
        events,
        json!({"event":"progress","run_id":run,"stage":"inspecting"}),
    );
    let listing = service.call("xlsx_list_sheets", &json!({"document_id":document_id}))?;
    let sheets = listing["sheets"]
        .as_array()
        .ok_or_else(|| ToolError::new("internal", "missing worksheet listing"))?;
    let mut inspected = Vec::new();
    for sheet in sheets.iter().take(24) {
        let name = &sheet["name"];
        let checks = service.call(
            "xlsx_find_machine_readability_issues",
            &json!({"document_id":document_id,"sheet":name,"limit":100}),
        )?;
        let candidates = checks["findings"]
            .as_array()
            .ok_or_else(|| ToolError::new("internal", "missing worksheet findings"))?;
        let mut formulas = Vec::new();
        for finding in candidates
            .iter()
            .filter(|item| item["kind"] == "formula")
            .take(4)
        {
            let cell = &finding["location"];
            let result = service.call("xlsx_get_cells", &json!({"document_id":document_id,"sheet":name,"range":cell,"kind":"formula","limit":1}))?;
            if let Some(formula) = result["rows"][0][0].as_str() {
                formulas.push(json!({"cell":cell,"formula":bounded(formula, 384),"truncated":formula.len()>384}));
            }
        }
        let sheet_evidence =
            json!({"sheet":name,"used_range":sheet["used_range"],"formula_examples":formulas});
        emit(
            events,
            json!({"event":"evidence","run_id":run,"data":sheet_evidence}),
        );
        inspected.push(sheet_evidence);
    }
    Ok(json!({"sheet_count":sheets.len(),"sheets":inspected,
        "sampling":"At most 24 sheets, first 100 structural findings per sheet, at most 4 formula examples per sheet."}))
}

fn inspect_document(root: &Path, path: &Path, run: u64, events: &mpsc::Sender<Value>) -> Result<Value, ToolError> {
    emit(events, json!({"event":"progress","run_id":run,"stage":"opening"}));
    let mut service = Service::new(&[root.to_owned()], true, Limits::default());
    emit(events, json!({"event":"progress","run_id":run,"stage":"inspecting"}));
    let extracted = service.call("app_get_document_markdown", &json!({"path":path,"max_chars":4000}))?;
    let evidence = json!({
        "kind":"document",
        "format":extracted["format"],
        "page_count":extracted["page_count"],
        "total_chars":extracted["total_chars"],
        "markdown":extracted["markdown"],
        "truncated":extracted["truncated"],
        "sampling":"At most the first 4000 characters of extracted Markdown/text.",
    });
    emit(events, json!({"event":"evidence","run_id":run,"data":evidence}));
    Ok(evidence)
}

fn emit(events: &mpsc::Sender<Value>, event: Value) {
    let _ = events.send(event);
}

fn bounded(text: &str, limit: usize) -> &str {
    &text[..text.floor_char_boundary(limit.min(text.len()))]
}
