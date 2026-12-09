// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! The `app_*` tools: documents of any kind (design 6.1).

use std::io::Write;

use sha2::{Digest, Sha256};

use ibis_doc_model::Document;
use ibis_formats::Kind;
use serde_json::{Value, json};

use crate::catalog::{Access, Tool, boolean, document_id, object, string};
use crate::error::ToolError;
use std::path::PathBuf;

use crate::paths::{self, DOCUMENT_EXTENSIONS};
use crate::service::{Args, Fingerprint, Open, RevisionInfo, Service, hex};

fn no_running_app() -> ToolError {
    ToolError::new("no_running_app", "no running ibisOffice is connected: start this server with --running-app, with ibisOffice open")
}

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool { name: "app_get_version", description: "The version of ibisOffice this server runs.", access: Access::Read, returns_content: false, schema: &|| object(&[], &[]), run: get_version },
        Tool { name: "app_list_documents", description: "The documents that are open.", access: Access::Read, returns_content: false, schema: &|| object(&[], &[]), run: list_documents },
        Tool {
            name: "app_list_window_documents",
            description: "The documents open in the windows of the running ibisOffice (unsaved changes and all), with the document_id each is used by (w and a number): the docx_*, xlsx_* and pptx_* tools work on them where they are, and an edit shows in the window (and is undone with its Undo). Needs the server to be started with --running-app. app_close_document does not close a window's document; app_save_document writes a copy (another name) and leaves the window as it is.",
            access: Access::Read,
            returns_content: false,
            schema: &|| object(&[], &[]),
            run: |_, _| Err(ToolError::new("no_running_app", "no running ibisOffice is connected: start this server with --running-app, with ibisOffice open")),
        },
        Tool {
            name: "app_get_assistant_status",
            description: "The AI Assistant of the running ibisOffice (needs --running-app): the documents of its windows and the change proposals that wait for the user to apply or discard them (each with its run_id). Use it after a reconnect to see what is left.",
            access: Access::Read,
            returns_content: false,
            schema: &|| object(&[], &[]),
            run: |_, _| Err(no_running_app()),
        },
        Tool {
            name: "app_add_assistant_prompt",
            description: "Send an instruction to the AI Assistant of a window of the running ibisOffice (needs --running-app) and get a run_id at once; the Assistant works in the window. A change it proposes is applied or discarded by the user in the window, not here. Read the outcome with app_get_assistant_result, also after this server was restarted.",
            access: Access::Edit,
            returns_content: false,
            schema: &|| object(&[("prompt", string("The instruction.")), ("document_id", string("The window's document (w and a number, from app_list_window_documents). Default: the front window."))], &["prompt"]),
            run: |_, _| Err(no_running_app()),
        },
        Tool {
            name: "app_get_assistant_result",
            description: "The events and the state of an Assistant run (needs --running-app): queued, running, proposed (waits for the user), applied, discarded, failed or stopped. `after` is the number of the last event already seen; the answer says the next one.",
            access: Access::Read,
            returns_content: false,
            schema: &|| object(&[("run_id", string("The run_id app_add_assistant_prompt gave.")), ("after", json!({ "type": "integer", "minimum": 0, "description": "Events up to this number are left out (default 0: all that are kept)." }))], &["run_id"]),
            run: |_, _| Err(no_running_app()),
        },
        Tool {
            name: "app_get_binary_profile",
            description: "Sniff actual file format & text encoding from bytes, compute Shannon entropy & byte profile, detect extension mismatch/anomalies, inspect CFB/OLE or ZIP container entries (or drill into a specific entry_path), search hex/text, evaluate schema overlays, and return hex dump / scalar / string / Markdown brief.",
            access: Access::Read,
            returns_content: true,
            schema: &|| object(&[
                ("path", string("The file's path: absolute, or from `folder`.")),
                ("folder", string("An allowed folder the path is from.")),
                ("entry_path", string("Optional inner CFB stream or ZIP entry path to inspect instead of the outer file.")),
                ("offset", crate::catalog::integer("Byte offset for hexdump and scalar inspection (default 0).")),
                ("length", crate::catalog::integer("Number of bytes to hexdump (default 256, max 1024).")),
                ("text_encoding", json!({ "enum": ["ascii", "utf8", "shift_jis", "utf16le"], "description": "Encoding for hexdump text column (default ascii)." })),
                ("extract_strings", boolean("Also extract printable ASCII and UTF-16LE strings (default false).")),
                ("trust_query", string("Search all declared trust-list entries by provider, service, status, or SHA-256 fingerprint.")),
                ("trust_page", crate::catalog::integer("One-based page of up to 50 matches per trust-list table (default 1).")),
                ("crl_serial", string("Optional hexadecimal certificate serial number to search in a CRL.")),
                ("crl_page", crate::catalog::integer("One-based page of up to 50 CRL entries (default 1).")),
                ("search", string("Optional search query: plain UTF-8/UTF-16LE text or `hex:DE AD BE EF`.")),
                ("schema", json!({
                    "type": "array",
                    "description": "Optional custom schema overlay fields [{name, offset, len, field_type, note?}]. Defaults to built-in format header overlay when available.",
                    "items": { "type": "object" }
                })),
            ], &["path"]),
            run: inspect_binary,
        },
        Tool {
            name: "app_find_binary_differences",
            description: "Compare two files (or two inner CFB/ZIP entries) byte-by-byte and return differing runs with surrounding hex context and a Markdown brief.",
            access: Access::Read,
            returns_content: true,
            schema: &|| object(&[
                ("path_a", string("First file path: absolute, or from `folder`.")),
                ("path_b", string("Second file path: absolute, or from `folder`.")),
                ("folder", string("An allowed folder the paths are from.")),
                ("entry_path_a", string("Optional inner CFB stream or ZIP entry path inside path_a.")),
                ("entry_path_b", string("Optional inner CFB stream or ZIP entry path inside path_b.")),
                ("max_runs", crate::catalog::integer("Maximum diff runs to return (default 50, max 200).")),
            ], &["path_a", "path_b"]),
            run: diff_binary_tool,
        },
        Tool {
            name: "app_export_rescued_binary",
            description: "Rescue or normalize a mismatched, legacy-encoded, or container file (fix extension, convert Shift-JIS/UTF-16 to UTF-8, extract HTML table to UTF-8 CSV, or extract readable container text) and write the rescued file.",
            access: Access::File,
            returns_content: false,
            schema: &|| object(&[
                ("path", string("Input file path: absolute, or from `folder`.")),
                ("folder", string("An allowed folder the paths are from.")),
                ("action", json!({ "enum": ["fix_extension", "convert_to_utf8", "html_table_to_csv", "extract_container_text"], "description": "Rescue action to perform." })),
                ("out_path", string("Optional output file path (defaults to suggested filename in the same directory).")),
            ], &["path", "action"]),
            run: rescue_binary_tool,
        },
        Tool {
            name: "app_open_document",
            description: "Open a docx, xlsx or pptx file (under an allowed folder) and get its document_id. Nothing is run and nothing outside the file is fetched.",
            access: Access::Read,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        ("path", string("The file's path: absolute, or from `folder` (with only one folder allowed, from that). Not needed with revision.kind open_document.")),
                        ("folder", string("An allowed folder the path is from (needed for a relative path when several folders are allowed).")),
                        (
                            "revision",
                            json!({
                                "type": "object",
                                "description": "Which version to read (default: the file as it is on disk now). The result's `revision` says which version was read.",
                                "properties": {
                                    "kind": { "enum": ["working_tree", "git", "open_document"], "description": "working_tree: the file on disk now. git: the file in a commit (read only: it cannot be saved over its own path). open_document: a copy of a document this server has open, as it is now with its unsaved changes." },
                                    "commit": string("With git: the commit's SHA, 4 to 64 hexadecimal digits (not a branch or tag name). The result gives the full SHA."),
                                    "document_id": string("With open_document: the document to copy."),
                                },
                                "required": ["kind"],
                                "additionalProperties": false,
                            }),
                        ),
                        ("password", string("The password of an encrypted file.")),
                    ],
                    &[],
                )
            },
            run: open_document,
        },
        Tool { name: "app_get_document_info", description: "The kind, size, state (unsaved changes, signature, macros) and undo state of an open document.", access: Access::Read, returns_content: false, schema: &|| object(&[document_id()], &["document_id"]), run: get_document_info },
        Tool {
            name: "app_save_document",
            description: "Save an open document to `path`. A new name is the default; writing over an existing file needs overwrite: true (\"force\" also when the file changed since it was opened).",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[document_id(), ("path", string("Where to save.")), ("overwrite", json!({ "description": "true to replace an existing file; \"force\" to replace even one changed on disk since it was opened.", "enum": [true, false, "force"] }))],
                    &["document_id", "path"],
                )
            },
            run: save_document,
        },
        Tool {
            name: "app_close_document",
            description: "Close an open document. A document with unsaved changes is closed only with discard: true.",
            access: Access::Read,
            returns_content: false,
            schema: &|| object(&[document_id(), ("discard", boolean("Drop the unsaved changes."))], &["document_id"]),
            run: close_document,
        },
        Tool {
            name: "app_export_document",
            description: "Write an open document (as it is now, saved or not) as a PDF, or as PNG pictures (one a page: path name-01.png, name-02.png, ...). Needs the ibisOffice program next to this server.",
            access: Access::File,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        document_id(),
                        ("format", json!({ "enum": ["pdf", "png"] })),
                        ("path", string("Where to write (.pdf, or .png whose name gets -01, -02, ...).")),
                        ("range", string("The pages or slides, from 1: 1,3-5.")),
                        ("width", crate::catalog::integer("PNG width in pixels (16 to 8192). Without it the picture is the page's width at the resolution (`dpi`, or the one of the settings, 400 by default).")),
                        ("dpi", crate::catalog::integer("PNG resolution in dots per inch: the picture is the page's size in inches times it. `width` wins when both are given.")),
                        ("overwrite", boolean("Replace files that are there.")),
                        ("paper", string("The paper the pages are printed on, as `--print-paper`: a3, a4, a5, b4, b5, letter, legal, tabloid or <width>x<height>mm (a presentation's pages and handouts are put on it as PowerPoint prints). Default: the pages' own size.")),
                        ("fit_paper", boolean("With paper: scale the pages to fit it (default true); false puts them at 100 %.")),
                    ],
                    &["document_id", "format", "path"],
                )
            },
            run: export_document,
        },
        Tool { name: "app_undo_document", description: "Undo the last edits (one tool call is one step).", access: Access::Edit, returns_content: false, schema: &|| object(&[document_id(), ("count", crate::catalog::integer("How many steps (default 1)."))], &["document_id"]), run: undo_document },
        Tool { name: "app_redo_document", description: "Redo what was undone.", access: Access::Edit, returns_content: false, schema: &|| object(&[document_id(), ("count", crate::catalog::integer("How many steps (default 1)."))], &["document_id"]), run: redo_document },
    ]
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Document => "docx",
        Kind::Workbook => "xlsx",
        Kind::Presentation => "pptx",
        Kind::Pdf => "pdf",
        Kind::Diagram => "vsdx",
    }
}

fn get_version(service: &mut Service, _: &Value) -> Result<Value, ToolError> {
    Ok(json!({ "name": "ibisOffice", "version": service.version }))
}

fn describe(id: &str, open: &Open) -> Value {
    let presentation = open.model.document.presentation();
    let mut info = json!({
        "document_id": id,
        "kind": kind_name(open.model.kind),
        "path": paths::shown(&open.path),
        "dirty": open.model.document.is_dirty(),
        "signed": open.signed,
        "has_macros": open.has_macros,
        "can_undo": open.model.document.can_undo(),
        "can_redo": open.model.document.can_redo(),
        "revision": open.revision_json(),
    });
    match open.model.kind {
        Kind::Document => {
            if let Some(flow) = presentation.flow.as_ref() {
                info["paragraphs"] = json!(flow.body.iter().filter(|b| matches!(b, ibis_doc_model::flow::Block::Paragraph(_))).count());
                info["tables"] = json!(flow.body.iter().filter(|b| matches!(b, ibis_doc_model::flow::Block::Table(_))).count());
                info["properties"] = crate::tools_xlsx_read::properties_json(&flow.properties);
                info["tracking_changes"] = json!(flow.track_changes);
            }
        }
        Kind::Workbook => {
            info["sheets"] = json!(presentation.slides.len());
            if let Some(w) = presentation.workbook.as_ref() {
                info["calculation"] = json!({ "mode": match w.calc_mode { ibis_doc_model::sheet::CalcMode::Manual => "manual", ibis_doc_model::sheet::CalcMode::AutoNoTable => "automatic_except_tables", _ => "automatic" }, "iterative": w.iterate, "max_iterations": w.max_iterations, "max_change": w.max_change.0 });
                info["properties"] = crate::tools_xlsx_read::properties_json(&w.properties);
            }
        }
        _ => {
            info["slides"] = json!(presentation.slides.len());
            info["slide_size"] = json!({ "width": presentation.slide_size.width as f64 / 12700.0, "height": presentation.slide_size.height as f64 / 12700.0 });
            info["properties"] = crate::tools_xlsx_read::properties_json(&presentation.properties);
            let m = &presentation.header_footer;
            info["header_footer"] = json!({ "date": m.date, "slide_number": m.number, "footer": m.footer, "hide_on_title": !m.on_title_slides });
        }
    }
    info
}

fn list_documents(service: &mut Service, _: &Value) -> Result<Value, ToolError> {
    let documents: Vec<Value> = service.documents.iter().map(|(id, open)| describe(id, open)).collect();
    Ok(json!({ "documents": documents }))
}

/// Which version a call asks for.
enum Version {
    WorkingTree,
    Git(String),
    OpenDocument(String),
}

fn parse_version(args: &Value) -> Result<Version, ToolError> {
    let revision = match args.get("revision") {
        None | Some(Value::Null) => return Ok(Version::WorkingTree),
        Some(r) if r.is_object() => r,
        Some(_) => return Err(ToolError::invalid("revision is an object: { \"kind\": \"working_tree\" | \"git\" | \"open_document\", ... }")),
    };
    if let Some(map) = revision.as_object()
        && let Some(key) = map.keys().find(|k| !["kind", "commit", "document_id"].contains(&k.as_str()))
    {
        return Err(ToolError::invalid(format!("revision.{key} is not an argument")));
    }
    match revision.str_arg("kind").map_err(|_| ToolError::invalid("revision.kind is working_tree, git or open_document"))? {
        "working_tree" => Ok(Version::WorkingTree),
        "git" => Ok(Version::Git(revision.opt_str("commit")?.ok_or_else(|| ToolError::invalid("revision.commit is required with git"))?.to_string())),
        "open_document" => Ok(Version::OpenDocument(revision.opt_str("document_id")?.ok_or_else(|| ToolError::invalid("revision.document_id is required with open_document"))?.to_string())),
        other => Err(ToolError::invalid(format!("revision.kind {other:?} is not working_tree, git or open_document"))),
    }
}

fn open_document(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let version = parse_version(args)?;
    if let Version::OpenDocument(from) = &version {
        // A copy of a document this server has open, as it is now (its unsaved changes too).
        if service.documents.len() >= service.limits.max_documents {
            return Err(ToolError::new("out_of_range", format!("{} documents are open already; close one first", service.documents.len())));
        }
        let Some(source) = service.documents.get(from) else {
            return Err(ToolError::new("unsupported_revision", format!("{from} is not a document this server has open (a document open in the ibisOffice window is another program's: it cannot be read from here yet)")));
        };
        let sensitivity_guarded = source.sensitivity_guarded;
        let sensitivity_summary = source.sensitivity_summary.clone();
        if sensitivity_guarded && service.mcp_dlp_mode == crate::McpDlpMode::BlockConfidential {
            return Err(ToolError::new(
                "dlp_blocked",
                "blocked copying confidential document under MCP DLP policy block_confidential",
            ));
        }
        let mut document = Document::new(source.model.document.presentation().clone());
        document.set_file(Some(paths::shown(&source.path)));
        if source.model.document.is_dirty() {
            document.mark_dirty();
        }
        let open = Open {
            model: crate::service::ToolDocument {
                kind: source.model.kind,
                document,
                recorded_edits: None,
            },
            source: source.source.clone(),
            path: source.path.clone(),
            fingerprint: source.fingerprint.clone(),
            signed: source.signed,
            has_macros: source.has_macros,
            revision: RevisionInfo { kind: "open_document", commit: source.revision.commit.clone(), path: source.revision.path.clone() },
            states: vec![source.state().to_string()],
            redo_states: Vec::new(),
            pinned: source.pinned,
            live: false,
            seen_serial: 0,
            sensitivity_guarded,
            sensitivity_summary,
        };
        let id = service.new_document_id();
        let info = describe(&id, &open);
        service.documents.insert(id, open);
        return Ok(info);
    }
    let git = matches!(version, Version::Git(_));
    let located = paths::locate(&service.allow_dirs, args.opt_str("folder")?, args.str_arg("path")?, DOCUMENT_EXTENSIONS, !git)?;
    let path = located.real.clone();
    if service.documents.len() >= service.limits.max_documents {
        return Err(ToolError::new("out_of_range", format!("{} documents are open already; close one first", service.documents.len())));
    }
    let (data, commit) = if let Version::Git(commit) = &version {
        let file = crate::git_read::read_commit(&service.allow_dirs, &path, commit, service.limits.max_file_size)?;
        (file.data, Some(file.commit))
    } else {
        let size = std::fs::metadata(&path).map_err(|e| ToolError::new("file_not_found", e.to_string()))?.len();
        if size > service.limits.max_file_size {
            return Err(ToolError::new("file_too_large", format!("{size} bytes; the limit is {} (--max-file-size)", service.limits.max_file_size)));
        }
        (std::fs::read(&path).map_err(|e| ToolError::new("file_not_found", e.to_string()))?, None)
    };
    // A protected file (a password on an Office file, a Word, Excel or PowerPoint 97-2003 one): opened with the `password` given, else the answer is that it needs one (GitHub issue #347).
    let data = if ibis_formats::is_encrypted(&data) {
        let Some(password) = args.opt_str("password")? else {
            return Err(ToolError::new("needs_password", "the file is protected with a password; give it as `password`"));
        };
        ibis_formats::decrypt(&data, password).map_err(|e| {
            if e == ibis_formats::DecryptError::WrongPassword {
                ToolError::new("wrong_password", "the password is not the file's")
            } else {
                ToolError::new("unsupported_format", e.to_string())
            }
        })?
    } else {
        data
    };
    let revision = RevisionInfo { kind: if git { "git" } else { "working_tree" }, commit, path: Some(located.relative()) };
    open_data(service, data, path, revision, git)
}

/// The bytes of a file read as the version `revision` says, opened as a new document.
fn open_data(service: &mut Service, data: Vec<u8>, path: PathBuf, revision: RevisionInfo, pinned: bool) -> Result<Value, ToolError> {
    if let Some(expanded) = paths::expanded_size(&data)
        && expanded > (data.len() as u64).saturating_mul(service.limits.max_expansion).max(1 << 20)
    {
        return Err(ToolError::new("file_too_large", format!("the file would expand to {expanded} bytes (more than {} times its size)", service.limits.max_expansion)));
    }
    let label = ibis_formats::sensitivity::inspect_bytes_sensitivity(
        &data,
        path.file_name().and_then(|s| s.to_str()),
    );
    let sensitivity_guarded = label.as_ref().is_some_and(|l| l.requires_dlp_guard());
    let sensitivity_summary = label.as_ref().map(|l| l.format_badge_text());
    if sensitivity_guarded && service.mcp_dlp_mode == crate::McpDlpMode::BlockConfidential {
        return Err(ToolError::new(
            "dlp_blocked",
            format!(
                "blocked opening confidential document '{}' ({}) under MCP DLP policy block_confidential; pass --mcp-dlp-mode mask_pii_on_read or --allow-confidential-mcp to allow",
                paths::shown(&path),
                sensitivity_summary.as_deref().unwrap_or("confidential"),
            ),
        ));
    }
    let fingerprint = Fingerprint::of_file(&path, &data);
    let has_macros = Kind::has_macros(path.extension().and_then(|e| e.to_str()).unwrap_or(""));
    let is_table = path.extension().and_then(|e| e.to_str()).is_some_and(ibis_formats::Kind::is_text_table_extension);
    let opened = (if is_table { ibis_odf::open_progressive_table_with(data, usize::MAX, None).map(|(opened, _)| opened) } else { ibis_odf::open(data) }).map_err(|e| {
        let message = e.to_string();
        if message.contains("パスワード") || message.contains("暗号") || message.to_ascii_lowercase().contains("password") || message.to_ascii_lowercase().contains("encrypt") {
            ToolError::new("needs_password", "the file is encrypted")
        } else {
            ToolError::new("unsupported_format", message)
        }
    })?;
    let kind = Kind::of(&opened.presentation);
    if kind == Kind::Pdf {
        return Err(ToolError::new("unsupported_format", "a PDF is not an editable document"));
    }
    let signed = opened.source.has_signature();
    let mut document = Document::new(opened.presentation);
    document.set_file(Some(paths::shown(&path)));
    let id = service.new_document_id();
    let states = vec![Open::first_state(&fingerprint)];
    let open = Open {
        model: crate::service::ToolDocument { kind, document, recorded_edits: None },
        source: std::sync::Arc::new(opened.source), path, fingerprint, signed, has_macros,
        revision, states, redo_states: Vec::new(), pinned, live: false, seen_serial: 0,
        sensitivity_guarded,
        sensitivity_summary,
    };
    let info = describe(&id, &open);
    service.documents.insert(id, open);
    Ok(info)
}

fn get_document_info(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let id = args.str_arg("document_id")?;
    let open = service.open_document(id)?;
    Ok(describe(id, open))
}

fn close_document(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let id = args.str_arg("document_id")?;
    let discard = args.opt_bool("discard")?.unwrap_or(false);
    let open = service.open_document(id)?;
    if open.live {
        return Err(ToolError::new("unsupported_operation", "a window's document is closed in its window"));
    }
    if open.model.document.is_dirty() && !discard {
        return Err(ToolError::new("discard_required", "the document has unsaved changes: save it, or close it with discard: true"));
    }
    service.documents.remove(id);
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    if service.report_refresh.as_ref().is_some_and(|review| review.document_id == id) {
        service.report_refresh = None;
    }
    Ok(json!({ "closed": true }))
}

fn steps(args: &Value) -> Result<usize, ToolError> {
    Ok(args.opt_usize("count")?.unwrap_or(1).clamp(1, 1000))
}

fn undo_document(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let count = steps(args)?;
    let open = service.open_document(args.str_arg("document_id")?)?;
    let done = (0..count).take_while(|_| open.model.document.undo()).count();
    Ok(json!({ "undone": done, "dirty": open.model.document.is_dirty(), "can_undo": open.model.document.can_undo(), "can_redo": open.model.document.can_redo() }))
}

fn redo_document(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let count = steps(args)?;
    let open = service.open_document(args.str_arg("document_id")?)?;
    let done = (0..count).take_while(|_| open.model.document.redo()).count();
    Ok(json!({ "redone": done, "dirty": open.model.document.is_dirty(), "can_undo": open.model.document.can_undo(), "can_redo": open.model.document.can_redo() }))
}

fn save_document(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let id = args.str_arg("document_id")?;
    let overwrite = match args.get("overwrite") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => "no",
        Some(Value::Bool(true)) => "yes",
        Some(Value::String(s)) if s == "force" => "force",
        Some(_) => return Err(ToolError::invalid("overwrite is true, false or \"force\"")),
    };
    let target = paths::resolve(&service.allow_dirs, args.str_arg("path")?, DOCUMENT_EXTENSIONS, false)?;
    let open = service.open_document(id)?;
    let same_file = target == open.path;
    if same_file && open.live {
        return Err(ToolError::new("read_only", "this is a document of an ibisOffice window: its own file is written from the window (save it under another name here, to write a copy)"));
    }
    if same_file && open.pinned {
        return Err(ToolError::new("read_only", "this is a version read from a Git commit: it is not written over its own path (save it under another name)"));
    }
    if target.exists() {
        // The file on disk must be the one the caller read (design 159, 3.3); `overwrite: "force"` does not skip it.
        if let Some(expected) = args.opt_str("expected_revision")? {
            let on_disk = std::fs::read(&target).map(|d| hex(&Sha256::digest(&d))).unwrap_or_default();
            if !on_disk.eq_ignore_ascii_case(expected) {
                return Err(ToolError::new("revision_mismatch", format!("the file on disk has file_sha256 {on_disk} but expected_revision is {expected}: read it again")));
            }
        }
        if overwrite == "no" {
            return Err(ToolError::new("not_allowed_path", format!("{} exists: pass overwrite: true to replace it", target.display())));
        }
        if same_file && overwrite != "force" && !open.fingerprint.still(&target) {
            return Err(ToolError::new("file_changed_on_disk", "the file changed on disk after it was opened: pass overwrite: \"force\" to replace it anyway"));
        }
    }
    let bytes = open.source.save(open.model.document.presentation(), ibis_formats::SaveOptions::default()).map_err(|e| ToolError::new("internal", e.to_string()))?;
    write_replacing(&target, &bytes)?;
    if !open.live {
        open.model.document.mark_clean();
    }
    if same_file {
        open.fingerprint = Fingerprint::of_file(&target, &bytes);
    }
    let mut warnings = Vec::new();
    if open.signed {
        warnings.push(json!({ "code": "signatures_removed", "message": "the file was digitally signed; a saved edit removes the signature" }));
    }
    Ok(json!({ "saved": true, "path": paths::shown(&target), "bytes": bytes.len(), "warnings": warnings }))
}

/// A folder of its own under `parent` for one export: made new (never one that is already there, which another user of a shared temporary folder may
/// have put there, or a link), with a name that cannot be guessed, readable by this user only.
fn fresh_work_dir(parent: &std::path::Path, id: &str) -> std::io::Result<PathBuf> {
    use std::hash::{BuildHasher, Hasher};
    for _ in 0..16 {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        hasher.write_u32(std::process::id());
        let dir = parent.join(format!("ibisoffice-export-{id}-{:016x}", hasher.finish()));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "no fresh export folder could be made"))
}

/// The file written whole next to `target` and put in its place by a rename: a failure leaves the old file as it was.
/// The temporary file has a name of its own for each save (two saves of one file do not write into one temporary file), and is made new
/// (`create_new`: never one that is there already, nor opened through a link left at that name).
fn write_replacing(target: &std::path::Path, bytes: &[u8]) -> Result<(), ToolError> {
    use std::hash::{BuildHasher, Hasher};
    let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("document");
    let fail = |e: std::io::Error| ToolError::new("internal", format!("{}: {e}", target.display()));
    let mut made = None;
    for _ in 0..16 {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        hasher.write_u32(std::process::id());
        let temp = target.with_file_name(format!(".{name}.{:016x}.ibis-saving", hasher.finish()));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => {
                made = Some((temp, file));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(fail(e)),
        }
    }
    let (temp, mut file) = made.ok_or_else(|| fail(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "no fresh temporary name")))?;
    let write = || -> std::io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, target)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        fail(e)
    })
}

/// A paper name `--print-paper` takes (`<width>x<height>mm` is 10 to 5000 mm each, as the program takes it): letters, digits, `x` and `.` only, so nothing else is passed on.
fn valid_paper(text: &str) -> bool {
    matches!(text, "a3" | "a4" | "a5" | "b4" | "b5" | "letter" | "legal" | "tabloid")
        || text.strip_suffix("mm").and_then(|n| n.split_once('x')).is_some_and(|(w, h)| [w, h].iter().all(|v| !v.is_empty() && v.len() <= 7 && v.bytes().all(|b| b.is_ascii_digit() || b == b'.') && v.parse::<f32>().is_ok_and(|n| (10.0..=5000.0).contains(&n))))
}

/// A folder of this export's own under the app's temporary folder (`ibis_doc_model::app_temp`, not the shared system one): its name cannot be guessed and it is made new (it fails if the name is taken, and another is tried), with the owner alone
/// allowed in (unix), so that another user of a shared temporary folder cannot have it made beforehand or put another in its place (GitHub issue #335).
#[cfg(not(target_family = "wasm"))]
fn make_work_dir(id: &str) -> std::io::Result<PathBuf> {
    ibis_doc_model::app_temp::new_work_dir(&format!("ibisoffice-export-{id}"))
}

/// (The browser has no exporter program and no folders: the export is not made there.)
#[cfg(target_family = "wasm")]
fn make_work_dir(_id: &str) -> std::io::Result<PathBuf> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "an export is not made in the browser"))
}

#[allow(clippy::disallowed_methods)] // runs the exporter program: never in the browser
fn export_document(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    use std::process::{Command, Stdio};

    let id = args.str_arg("document_id")?;
    let format = args.str_arg("format")?;
    if !matches!(format, "pdf" | "png") {
        return Err(ToolError::invalid("format is pdf or png"));
    }
    let target = paths::resolve(&service.allow_dirs, args.str_arg("path")?, &[format], false)?;
    let overwrite = args.opt_bool("overwrite")?.unwrap_or(false);
    let range = args.opt_str("range")?.map(str::to_string);
    if range.as_deref().is_some_and(|r| r.is_empty() || !r.bytes().all(|b| b.is_ascii_digit() || b == b',' || b == b'-')) {
        return Err(ToolError::invalid("range is pages from 1, like 1,3-5"));
    }
    let width = args.opt_usize("width")?;
    let dpi = args.opt_usize("dpi")?;
    if dpi.is_some_and(|d| d == 0) {
        return Err(ToolError::invalid("dpi is a number of dots per inch, 1 or more"));
    }
    if width.is_some_and(|w| !(16..=8192).contains(&w)) {
        return Err(ToolError::invalid("width is 16 to 8192 pixels"));
    }
    let paper = args.opt_str("paper")?.map(|p| p.trim().to_ascii_lowercase());
    if paper.as_deref().is_some_and(|p| !valid_paper(p)) {
        return Err(ToolError::invalid("paper is a3, a4, a5, b4, b5, letter, legal, tabloid or <width>x<height>mm"));
    }
    let fit_paper_given = args.opt_bool("fit_paper")?;
    let fit_paper = fit_paper_given.unwrap_or(true);
    if paper.is_some() && format == "png" {
        return Err(ToolError::invalid("paper is for pdf: a picture has no paper"));
    }
    if fit_paper_given.is_some() && paper.is_none() {
        return Err(ToolError::invalid("fit_paper needs paper"));
    }
    let exporter = service.exporter.clone().ok_or_else(|| ToolError::new("unsupported_operation", "this server has no ibisOffice program to export with"))?;
    let stem = target.file_stem().and_then(|s| s.to_str()).unwrap_or("document").to_string();
    let open = service.open_document(id)?;
    let bytes = open.source.save(open.model.document.presentation(), ibis_formats::SaveOptions::default()).map_err(|e| ToolError::new("internal", e.to_string()))?;
    let extension = open.path.extension().and_then(|e| e.to_str()).unwrap_or("docx").to_string();
    if paper.is_some() && !matches!(extension.as_str(), "pptx" | "ppt" | "odp") {
        return Err(ToolError::new("unsupported_operation", "paper is for a presentation: the page of a document or a sheet is its own page setup's"));
    }
    // The document as it is now is written to a folder of its own, drawn there, and what is drawn is moved to where it was asked.
    let work = fresh_work_dir(&std::env::temp_dir(), id.trim_start_matches('d')).map_err(|e| ToolError::new("internal", e.to_string()))?;
    let (input_dir, out_dir) = (work.join("in"), work.join("out"));
    let make = || -> std::io::Result<()> {
        std::fs::create_dir(&input_dir)?;
        std::fs::create_dir(&out_dir)
    };
    make().map_err(|e| ToolError::new("internal", e.to_string()))?;
    let result = (|| -> Result<Vec<PathBuf>, ToolError> {
        let input = input_dir.join(format!("export.{extension}"));
        std::fs::write(&input, &bytes).map_err(|e| ToolError::new("internal", e.to_string()))?;
        let mut command = Command::new(&exporter);
        command.arg("--export").arg(format).arg("--out-dir").arg(&out_dir);
        if let Some(range) = &range {
            command.arg("--range").arg(range);
        }
        if let Some(paper) = &paper {
            command.arg("--print-paper").arg(paper);
            if !fit_paper {
                command.arg("--no-print-fit-paper");
            }
        }
        if let (Some(width), "png") = (width, format) {
            command.arg("--width").arg(width.to_string());
        }
        if let (Some(dpi), "png") = (dpi, format) {
            command.arg("--dpi").arg(dpi.to_string());
        }
        let mut child = command.arg(&input).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| ToolError::new("internal", format!("{}: {e}", exporter.display())))?;
        // Not more than 5 minutes.
        let started = std::time::Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if started.elapsed() > std::time::Duration::from_secs(300) => {
                    let _ = child.kill();
                    return Err(ToolError::new("internal", "the export took more than 5 minutes"));
                }
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
                Err(e) => return Err(ToolError::new("internal", e.to_string())),
            }
        };
        if !status.success() {
            let mut message = String::new();
            if let Some(mut stderr) = child.stderr.take() {
                let _ = std::io::Read::read_to_string(&mut stderr, &mut message);
            }
            return Err(ToolError::new("internal", format!("the export failed: {}", message.trim())));
        }
        let mut made: Vec<PathBuf> = std::fs::read_dir(&out_dir).map_err(|e| ToolError::new("internal", e.to_string()))?.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().and_then(|e| e.to_str()) == Some(format)).collect();
        made.sort();
        if made.is_empty() {
            return Err(ToolError::new("internal", "the export wrote nothing"));
        }
        // Where each goes: a PDF is the path; a picture is the path's name with -01, -02 (the number the export gave it).
        let dir = target.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        let places: Vec<PathBuf> = made
            .iter()
            .map(|file| {
                if format == "pdf" {
                    target.clone()
                } else {
                    let name = file.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                    let number = name.rsplit('-').next().unwrap_or("01");
                    dir.join(format!("{stem}-{number}.png"))
                }
            })
            .collect();
        if !overwrite && let Some(there) = places.iter().find(|p| p.exists()) {
            return Err(ToolError::new("not_allowed_path", format!("{} exists: pass overwrite: true to replace it", there.display())));
        }
        for (file, place) in made.iter().zip(&places) {
            let data = std::fs::read(file).map_err(|e| ToolError::new("internal", e.to_string()))?;
            write_replacing(place, &data)?;
        }
        Ok(places)
    })();
    let _ = std::fs::remove_dir_all(&work);
    let places = result?;
    Ok(json!({ "exported": true, "files": places.iter().map(|p| paths::shown(p)).collect::<Vec<_>>() }))
}

fn inspect_binary(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    use ibis_formats::binary_inspect::{
        SchemaFieldSpec, TextEncodingView, builtin_schema_for_format, compute_binary_stats,
        decode_structured_records, evaluate_schema_overlay, extract_container_entry,
        extract_strings, format_hexdump, format_inspect_markdown, inspect_container,
        inspect_scalars, search_binary, sniff_format_with_pki, suggest_rescue_actions,
    };

    let located = paths::locate(
        &service.allow_dirs,
        args.opt_str("folder")?,
        args.str_arg("path")?,
        &[],
        true,
    )?;
    use std::io::Read;
    let max_bytes = service.limits.max_file_size;
    let mut raw_bytes = Vec::new();
    std::fs::File::open(&located.real)
        .and_then(|file| file.take(max_bytes.saturating_add(1)).read_to_end(&mut raw_bytes))
        .map_err(|e| ToolError::new("not_found", format!("{}: {e}", paths::shown(&located.real))))?;
    if (raw_bytes.len() as u64) > max_bytes {
        return Err(ToolError::new(
            "too_large",
            format!("file exceeds max_file_size ({max_bytes})"),
        ));
    }

    let entry_path = args.opt_str("entry_path")?.map(str::to_string);
    let target_bytes = match entry_path.as_deref() {
        Some(ep) => extract_container_entry(&raw_bytes, ep, max_bytes as usize)
            .map_err(ToolError::invalid)?,
        None => raw_bytes,
    };

    let offset = args.opt_usize("offset")?.unwrap_or(0);
    let length = args.opt_usize("length")?.unwrap_or(256).clamp(1, 1024);
    let text_encoding = match args.opt_str("text_encoding")? {
        None | Some("ascii") => TextEncodingView::Ascii,
        Some("utf8") => TextEncodingView::Utf8,
        Some("shift_jis") => TextEncodingView::ShiftJis,
        Some("utf16le") => TextEncodingView::Utf16Le,
        Some(other) => return Err(ToolError::invalid(format!("unknown text_encoding '{other}'"))),
    };
    let want_strings = args.opt_bool("extract_strings")?.unwrap_or(false);
    let search_query = args.opt_str("search")?.map(str::to_string);
    let custom_schema: Option<Vec<SchemaFieldSpec>> = match args.get("schema") {
        None | Some(Value::Null) => None,
        Some(val) => Some(
            serde_json::from_value(val.clone())
                .map_err(|e| ToolError::invalid(format!("invalid schema: {e}")))?,
        ),
    };

    let filename = entry_path
        .as_deref()
        .and_then(|p| p.rsplit('/').next())
        .or_else(|| located.real.file_name().and_then(|n| n.to_str()));
    let crl_serial = args.opt_str("crl_serial")?;
    let crl_page = args.opt_usize("crl_page")?;
    let trust_query = args.opt_str("trust_query")?;
    let trust_page = args.opt_usize("trust_page")?;
    let trust_search = trust_query.is_some() || trust_page.is_some();
    let inspection = if trust_search {
        ibis_formats::pki::inspect_trust_list(&target_bytes, filename, trust_query.unwrap_or_default(), trust_page.unwrap_or(1))
    } else {
        ibis_formats::pki::inspect_page(&target_bytes, filename, crl_serial, crl_page.unwrap_or(1))
    };
    let (pki, pki_error) = match inspection {
        Ok(None) if trust_search => return Err(ToolError::invalid("Expected an ETSI or Adobe trust-list file")),
        Ok(pki) => (pki, None),
        Err(error) if trust_search || crl_serial.is_some() || crl_page.is_some() => return Err(ToolError::invalid(error)),
        Err(error) => (None, Some(error)),
    };
    let sniff = sniff_format_with_pki(&target_bytes, filename, pki.as_ref());
    let container = inspect_container(&target_bytes);
    let stats = compute_binary_stats(&target_bytes, &sniff, container.as_ref());
    let records = decode_structured_records(&target_bytes, sniff.format);
    let rescue_actions = if entry_path.is_none() {
        suggest_rescue_actions(&target_bytes, &sniff, filename)
    } else {
        Vec::new()
    };
    let hexdump = format_hexdump(&target_bytes, offset, length, text_encoding);
    let scalars = inspect_scalars(&target_bytes[offset.min(target_bytes.len())..]);
    let strings = want_strings.then(|| extract_strings(&target_bytes, 4, 200));
    let search_hits = match search_query.as_deref() {
        Some(q) => Some(search_binary(&target_bytes, q, offset, 50).map_err(ToolError::invalid)?),
        None => None,
    };
    let schema_specs = custom_schema
        .unwrap_or_else(|| builtin_schema_for_format(sniff.format, &target_bytes));
    let overlay = (!schema_specs.is_empty())
        .then(|| evaluate_schema_overlay(&target_bytes, &schema_specs));

    let display_name = entry_path.as_deref().unwrap_or_else(|| filename.unwrap_or("file"));
    let markdown_summary = format_inspect_markdown(
        display_name,
        target_bytes.len(),
        &sniff,
        &stats,
        container.as_ref(),
        strings.as_deref().unwrap_or(&[]),
    );

    let pki_graph = pki.as_ref().and_then(|report| {
        report
            .objects
            .iter()
            .find_map(ibis_formats::pki::preview_graph)
    });

    Ok(json!({
        "path": paths::shown(&located.real),
        "entry_path": entry_path,
        "bytes": target_bytes.len(),
        "sniff": sniff,
        "stats": stats,
        "container": container,
        "records": records,
        "pki": pki,
        "pki_graph": pki_graph,
        "pki_error": pki_error,
        "rescue_actions": rescue_actions,
        "overlay": overlay,
        "search_hits": search_hits,
        "hexdump": hexdump,
        "scalars": scalars,
        "strings": strings,
        "markdown_summary": markdown_summary,
    }))
}

fn diff_binary_tool(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    use ibis_formats::binary_inspect::{diff_binary, extract_container_entry};

    let folder = args.opt_str("folder")?;
    let max_bytes = service.limits.max_file_size;

    let read_target = |path_arg: &str, entry_arg: Option<&str>| -> Result<(String, Vec<u8>), ToolError> {
        let located = paths::locate(&service.allow_dirs, folder, path_arg, &[], true)?;
        let raw = std::fs::read(&located.real).map_err(|e| {
            ToolError::new("not_found", format!("{}: {e}", paths::shown(&located.real)))
        })?;
        if (raw.len() as u64) > max_bytes {
            return Err(ToolError::new(
                "too_large",
                format!("file exceeds max_file_size ({max_bytes})"),
            ));
        }
        let data = match entry_arg {
            Some(ep) => extract_container_entry(&raw, ep, max_bytes as usize)
                .map_err(ToolError::invalid)?,
            None => raw,
        };
        Ok((paths::shown(&located.real), data))
    };

    let (shown_a, bytes_a) = read_target(args.str_arg("path_a")?, args.opt_str("entry_path_a")?)?;
    let (shown_b, bytes_b) = read_target(args.str_arg("path_b")?, args.opt_str("entry_path_b")?)?;
    let max_runs = args.opt_usize("max_runs")?.unwrap_or(50).clamp(1, 200);
    let diff = diff_binary(&bytes_a, &bytes_b, max_runs);

    Ok(json!({
        "path_a": shown_a,
        "path_b": shown_b,
        "diff": diff,
    }))
}

fn rescue_binary_tool(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    use ibis_formats::binary_inspect::{RescueActionKind, execute_rescue, sniff_format};

    let folder = args.opt_str("folder")?;
    let located = paths::locate(&service.allow_dirs, folder, args.str_arg("path")?, &[], true)?;
    let raw = std::fs::read(&located.real)
        .map_err(|e| ToolError::new("not_found", format!("{}: {e}", paths::shown(&located.real))))?;
    let max_bytes = service.limits.max_file_size;
    if (raw.len() as u64) > max_bytes {
        return Err(ToolError::new(
            "too_large",
            format!("file exceeds max_file_size ({max_bytes})"),
        ));
    }

    let action = match args.str_arg("action")? {
        "fix_extension" => RescueActionKind::FixExtension,
        "convert_to_utf8" => RescueActionKind::ConvertToUtf8,
        "html_table_to_csv" => RescueActionKind::HtmlTableToCsv,
        "extract_container_text" => RescueActionKind::ExtractContainerText,
        other => return Err(ToolError::invalid(format!("unknown rescue action '{other}'"))),
    };

    let orig_name = located
        .real
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let sniff = sniff_format(&raw, Some(orig_name));
    let artifact = execute_rescue(&raw, &sniff, action, orig_name).map_err(ToolError::invalid)?;

    let out_real = match args.opt_str("out_path")? {
        Some(op) => paths::locate(&service.allow_dirs, folder, op, &[], false)?.real,
        None => located
            .real
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .join(&artifact.suggested_filename),
    };
    std::fs::write(&out_real, &artifact.bytes)
        .map_err(|e| ToolError::new("io", format!("{}: {e}", paths::shown(&out_real))))?;

    Ok(json!({
        "source_path": paths::shown(&located.real),
        "out_path": paths::shown(&out_real),
        "bytes": artifact.bytes.len(),
        "summary": artifact.summary,
    }))
}

#[cfg(all(test, unix))]
mod write_replacing_tests {
    #[test]
    fn a_link_at_the_temporary_name_is_not_written_through() {
        let allowed = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("victim.txt");
        std::fs::write(&victim, b"keep").unwrap();
        let target = allowed.path().join("a.docx");
        std::os::unix::fs::symlink(&victim, allowed.path().join(".a.docx.ibis-saving")).unwrap();
        super::write_replacing(&target, b"new bytes").unwrap();
        super::write_replacing(&target, b"new bytes").unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
        // Only the document and the planted link are left: no temporary file stays behind.
        assert_eq!(std::fs::read_dir(allowed.path()).unwrap().count(), 2);
        assert_eq!(std::fs::read(&target).unwrap(), b"new bytes");
        assert!(!std::fs::symlink_metadata(&target).unwrap().file_type().is_symlink());
    }
}

#[cfg(all(test, unix))]
mod fresh_work_dir_tests {
    #[test]
    fn each_export_gets_a_new_private_folder() {
        use std::os::unix::fs::PermissionsExt;
        let parent = tempfile::tempdir().unwrap();
        // A folder (or a link) planted at the old fixed name is neither reused nor removed.
        let planted = parent.path().join("ibisoffice-export-1");
        std::fs::create_dir(&planted).unwrap();
        let a = super::fresh_work_dir(parent.path(), "1").unwrap();
        let b = super::fresh_work_dir(parent.path(), "1").unwrap();
        assert_ne!(a, b);
        assert_ne!(a, planted);
        assert!(planted.is_dir());
        assert_eq!(std::fs::metadata(&a).unwrap().permissions().mode() & 0o777, 0o700);
    }
}
