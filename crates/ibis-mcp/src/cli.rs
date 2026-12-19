// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! The arguments of the server (design 4.2): `[--allow-dir <folder>]… [--read-only] [--running-app] [--tool-categories] [--max-documents N] [--max-file-size MB] [--assistant-socket <path> | --assistant-workspace <folder>] [--http <port> [--allow-origin <origin>]…]`.

use std::path::PathBuf;

use ibis_doc_service::{Limits, McpDlpMode, Service};
use serde_json::{Value, json};

const HELP: &str = concat!(
    "ibisOffice --mcp [--allow-dir <folder>]... [--read-only] [--running-app] [--tool-categories] [--mcp-dlp-mode block_confidential|mask_pii_on_read|allow_all] [--allow-confidential-mcp] [--max-documents N] [--max-file-size MB] [--assistant-socket <path> | --assistant-workspace <folder>] [--http <port> [--allow-origin <origin>]...]\n",
    "ibisOffice --mcp [--allow-dir <folder>]... [--read-only] [--running-app] [--mcp-dlp-mode block_confidential|mask_pii_on_read|allow_all] [--allow-confidential-mcp] --call <tool> [--args <JSON>] [--folder <folder>] [--revision working-tree|git|open-document] [--commit <sha>] [--expected-revision <value>]\n\n",
    "Runs a Model Context Protocol server on standard input and output (or, with --http, on 127.0.0.1): docx, xlsx and pptx files under the allowed folders can be read, edited and saved by an AI.\n",
    "  --openpgp-key-store <folder>  use an existing, operator-controlled folder for registered public keys\n",
    "  --allow-dir <folder>   a folder whose files may be opened and saved (repeatable; with none, no file is reachable)\n",
    "  --assistant-socket <path>  connect to a running GUI Assistant (Linux/macOS)\n",
    "  --assistant-workspace <folder>  discover shared Assistant windows (Linux/macOS)\n",
    "  --read-only            offer only the tools that read\n",
    "  --mcp-dlp-mode <mode>  DLP policy for confidential docs: block_confidential (default), mask_pii_on_read, or allow_all\n",
    "  --allow-confidential-mcp  alias for --mcp-dlp-mode allow_all (bypass default confidential block)\n",
    "  --max-documents N      documents open at once (default 8)\n",
    "  --max-file-size MB     the largest file that is opened (default 200)\n",
    "  --running-app          also use the documents open in the windows of the running ibisOffice of this user (unsaved changes and all): app_list_window_documents lists them, and the docx_*, xlsx_* and pptx_* tools take their document_id (w and a number). The folders and limits above are kept to for them too. Not with --http\n",
    "  --http <port>          listen on http://127.0.0.1:<port>/mcp (Streamable HTTP, no TLS and no sign-in: for OpenAI's Secure MCP Tunnel, whose tunnel-client calls it from this computer) instead of standard input and output; there is no default port\n",
    "  --allow-origin <origin>  with --http: a web page of this origin may call (repeatable; pages of 127.0.0.1 and localhost always may, calls with no Origin always may)\n",
    "  --call <tool>          call one tool once and print its result as JSON on standard output (an error: a non-zero exit code and `code: message` on standard error); nothing stays open after it, so a document_id does not reach a next run\n",
    "  --args <JSON>          with --call: the tool's arguments, a JSON object (default {})\n",
    "  --folder <folder>      with --call: the argument `folder`, the allowed folder a relative path is from\n",
    "  --revision <kind>      with --call: the argument `revision.kind` (working-tree, git or open-document: the MCP values with - for _)\n",
    "  --tool-categories      list only the two tools that find tools (app_list_tool_categories, app_list_category_tools); every tool is still called by its name\n",
    "  --commit <sha>         with --call: the argument `revision.commit`, the SHA of a Git commit (hexadecimal; not a branch or tag name)\n",
    "  --expected-revision <value>  with --call: the argument `expected_revision`, the state (or, for a save, the file_sha256) the change is made on; it is refused when the document is not at it\n",
);

/// What the arguments say, or why they are wrong.
pub(crate) struct Options {
    pub dirs: Vec<PathBuf>,
    pub openpgp_key_store: Option<PathBuf>,
    pub read_only: bool,
    pub mcp_dlp_mode: McpDlpMode,
    pub limits: Limits,
    pub assistant_socket: Option<PathBuf>,
    pub assistant_workspace: Option<PathBuf>,
    /// The port of `--http`.
    pub http: Option<u16>,
    pub allowed_origins: Vec<String>,
    /// `--running-app`: the documents of the running ibisOffice's windows are used too.
    pub running_app: bool,
    /// `--tool-categories`: `tools/list` shows the two tools that find tools; the others are found in the categories and called by name (K0194).
    pub tool_categories: bool,
    /// `--call`: the tool, with the arguments `--args` and the flags make.
    pub call: Option<(String, Value)>,
}

pub(crate) fn parse(args: impl IntoIterator<Item = String>) -> Result<Option<Options>, String> {
    let mut dirs = Vec::new();
    let mut openpgp_key_store = None;
    let mut read_only = false;
    let mut mcp_dlp_mode = McpDlpMode::BlockConfidential;
    let mut assistant_socket = None;
    let mut assistant_workspace = None;
    let mut limits = Limits::default();
    let mut http = None;
    let mut allowed_origins = Vec::new();
    let mut running_app = false;
    let mut tool_categories = false;
    let (mut call, mut call_args, mut folder, mut revision, mut commit, mut expected) = (None, None, None, None, None, None);
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let mut value = || iter.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--openpgp-key-store" => openpgp_key_store = Some(PathBuf::from(value()?)),
            "--allow-dir" => dirs.push(PathBuf::from(value()?)),
            "--read-only" => read_only = true,
            "--mcp-dlp-mode" => {
                let raw = value()?;
                mcp_dlp_mode = McpDlpMode::parse(&raw).ok_or_else(|| {
                    format!("--mcp-dlp-mode {raw:?} is invalid (expected block_confidential, mask_pii_on_read, or allow_all)")
                })?;
            }
            "--allow-confidential-mcp" => mcp_dlp_mode = McpDlpMode::AllowAll,
            "--assistant-socket" => {
                if !cfg!(any(target_os = "macos", target_os = "linux")) {
                    return Err("--assistant-socket is available on macOS and Linux".into());
                }
                let path = PathBuf::from(value()?);
                if !path.is_absolute() {
                    return Err("--assistant-socket needs an absolute path".into());
                }
                assistant_socket = Some(path);
            }
            "--assistant-workspace" => {
                if !cfg!(any(target_os = "macos", target_os = "linux")) {
                    return Err("--assistant-workspace is available on macOS and Linux".into());
                }
                assistant_workspace = Some(PathBuf::from(value()?));
            }
            "--running-app" => running_app = true,
            "--tool-categories" => tool_categories = true,
            "--max-documents" => limits.max_documents = value()?.parse().ok().filter(|n| *n >= 1).ok_or("--max-documents needs a number, 1 or more")?,
            "--max-file-size" => limits.max_file_size = value()?.parse::<u64>().ok().filter(|n| *n >= 1).ok_or("--max-file-size needs a number of megabytes, 1 or more")? * 1024 * 1024,
            "--http" => http = Some(value()?.parse::<u16>().ok().filter(|p| *p >= 1).ok_or("--http needs a port number, 1 to 65535")?),
            "--allow-origin" => allowed_origins.push(value()?),
            "--call" => call = Some(value()?),
            "--args" => call_args = Some(value()?),
            "--folder" => folder = Some(value()?),
            "--revision" => revision = Some(value()?),
            "--commit" => commit = Some(value()?),
            "--expected-revision" => expected = Some(value()?),
            "--help" | "-h" => return Ok(None),
            other => return Err(format!("{other} is not an argument (see --help)")),
        }
    }
    if assistant_socket.is_some() && assistant_workspace.is_some() {
        return Err("choose --assistant-socket or --assistant-workspace".into());
    }
    if http.is_some() && running_app {
        return Err("--running-app and --http do not go together (the windows of this computer are not for a tunnel)".into());
    }
    if http.is_none() && !allowed_origins.is_empty() {
        return Err("--allow-origin is for --http".into());
    }
    let call = match call {
        None => {
            if call_args.is_some() || folder.is_some() || revision.is_some() || commit.is_some() || expected.is_some() {
                return Err("--args, --folder, --revision, --commit and --expected-revision are for --call".into());
            }
            None
        }
        Some(tool) => {
            if http.is_some() {
                return Err("--call and --http do not go together".into());
            }
            let mut args: Value = match call_args {
                None => json!({}),
                Some(text) => serde_json::from_str(&text).map_err(|e| format!("--args is not JSON: {e}"))?,
            };
            let map = args.as_object_mut().ok_or("--args is a JSON object")?;
            if let Some(folder) = folder {
                map.insert("folder".into(), json!(folder));
            }
            if revision.is_some() || commit.is_some() {
                // The flags take the place of the same names in --args; with only --commit the version is a commit.
                let mut object = map.get("revision").and_then(Value::as_object).cloned().unwrap_or_default();
                if let Some(kind) = revision {
                    object.insert("kind".into(), json!(kind.replace('-', "_")));
                }
                if let Some(commit) = commit {
                    object.entry("kind").or_insert(json!("git"));
                    object.insert("commit".into(), json!(commit));
                }
                map.insert("revision".into(), Value::Object(object));
            }
            if let Some(expected) = expected {
                map.insert("expected_revision".into(), json!(expected));
            }
            Some((tool, args))
        }
    };
    Ok(Some(Options { dirs, openpgp_key_store, read_only, mcp_dlp_mode, limits, assistant_socket, assistant_workspace, http, allowed_origins, running_app, tool_categories, call }))
}

/// The `ibisOffice` next to this program, which draws the exports of `ibisOffice-mcp`.
pub fn exporter_beside() -> Option<PathBuf> {
    let sibling = std::env::current_exe().ok()?.with_file_name(format!("ibisOffice{}", std::env::consts::EXE_SUFFIX));
    sibling.is_file().then_some(sibling)
}

/// Run the server on the standard input and output; the exit code.
/// `exporter`: the `ibisOffice` program that draws the exports: the app itself for `ibisOffice --mcp` (whatever the user named it), `exporter_beside` for `ibisOffice-mcp`.
pub fn run_from_args(args: impl IntoIterator<Item = String>, exporter: Option<PathBuf>) -> i32 {
    let mut args = args.into_iter().peekable();
    if args.peek().is_some_and(|arg| arg == "--preview-cog") {
        args.next();
        let rest: Vec<_> = args.collect();
        return match crate::cog::run(&rest) {
            Ok(markdown) => {
                print!("{markdown}");
                0
            }
            Err(error) => {
                eprintln!("ibisOffice --mcp --preview-cog: {error}");
                1
            }
        };
    }
    match parse(args) {
        Err(message) => {
            eprintln!("ibisOffice --mcp: {message}");
            2
        }
        Ok(None) => {
            print!("{HELP}");
            println!("ibisOffice --mcp --preview-cog URL | --preview-cog --stac ITEM_URL [--asset KEY]");
            0
        }
        Ok(Some(Options { dirs, openpgp_key_store, read_only, mcp_dlp_mode, limits, assistant_socket, assistant_workspace, http, allowed_origins, running_app, tool_categories, call })) => {
            for dir in &dirs {
                if !dir.is_dir() {
                    eprintln!("ibisOffice --mcp: {} is not a folder", dir.display());
                    return 2;
                }
            }
            let mut service = Service::new(&dirs, read_only, limits);
            if let Some(directory) = openpgp_key_store {
                match directory.canonicalize() {
                    Ok(path) if path.is_dir() => service.set_openpgp_key_store(path),
                    _ => {
                        eprintln!("--openpgp-key-store must name an existing directory");
                        return 2;
                    }
                }
            }
            service.set_mcp_dlp_mode(mcp_dlp_mode);
            service.set_exporter(exporter);
            service.set_version(crate::VERSION);
            service.set_by_categories(tool_categories);
            if running_app {
                match crate::Endpoint::of_user() {
                    Some(endpoint) => {
                        let (allow_dirs, read_only, limits) = service.policy();
                        service.set_remote(Some(Box::new(crate::LazyLink::new(endpoint, allow_dirs, read_only, limits))));
                    }
                    None => {
                        eprintln!("ibisOffice --mcp: --running-app: no place for the link on this computer (no user name or home folder)");
                        return 2;
                    }
                }
            }
            if let Some((tool, args)) = call {
                return match service.call(&tool, &args) {
                    Ok(result) => {
                        println!("{result}");
                        0
                    }
                    Err(e) => {
                        eprintln!("{e}");
                        1
                    }
                };
            }
            if let Some(port) = http {
                let config = crate::HttpConfig { port, allowed_origins, ..crate::HttpConfig::default() };
                return match crate::HttpServer::bind(service, config) {
                    Ok(server) => {
                        eprintln!("ibisOffice --mcp: listening on http://127.0.0.1:{}/mcp (Streamable HTTP, no sign-in; only for OpenAI's Secure MCP Tunnel)", server.port());
                        server.run();
                        0
                    }
                    Err(e) => {
                        eprintln!("ibisOffice --mcp: cannot listen on 127.0.0.1:{port}: {e}");
                        1
                    }
                };
            }
            let stdin = std::io::stdin();
            let stdout = std::io::stdout();
            let server = crate::Server::new(service);
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            let server = {
                use crate::live_assistant::{Endpoint, LiveAssistant};
                let endpoint = if let Some(path) = assistant_workspace {
                    match crate::assistant_workspace::Workspace::open(&path) {
                        Ok(workspace) => Some(Endpoint::Workspace(workspace)),
                        Err(error) => {
                            eprintln!("ibisOffice --mcp: {}: {error}", path.display());
                            return 2;
                        }
                    }
                } else {
                    assistant_socket.map(Endpoint::Socket)
                };
                match endpoint {
                    Some(endpoint) => server.with_live_assistant(LiveAssistant { endpoint, read_only }),
                    None => server,
                }
            };
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            let _ = (assistant_socket, assistant_workspace);
            match crate::stdio::serve_server(server, stdin.lock(), stdout.lock()) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("ibisOffice --mcp: {e}");
                    1
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_arguments_are_read_or_refused() {
        let o = parse(args(&["--allow-dir", "/a", "--allow-dir", "/b", "--read-only", "--max-documents", "3", "--max-file-size", "10"])).unwrap().unwrap();
        assert_eq!((o.dirs.len(), o.read_only, o.mcp_dlp_mode, o.limits.max_documents, o.limits.max_file_size, o.http), (2, true, McpDlpMode::BlockConfidential, 3, 10 * 1024 * 1024, None));
        assert!(o.assistant_socket.is_none() && o.assistant_workspace.is_none());
        let o = parse(args(&["--mcp-dlp-mode", "mask_pii_on_read"])).unwrap().unwrap();
        assert_eq!(o.mcp_dlp_mode, McpDlpMode::MaskPiiOnRead);
        let o = parse(args(&["--allow-confidential-mcp"])).unwrap().unwrap();
        assert_eq!(o.mcp_dlp_mode, McpDlpMode::AllowAll);
        let o = parse(args(&[])).unwrap().unwrap();
        assert_eq!((o.dirs.len(), o.read_only, o.mcp_dlp_mode, o.limits.max_file_size), (0, false, McpDlpMode::BlockConfidential, 200 * 1024 * 1024));
        let o = parse(args(&["--http", "8765", "--allow-origin", "https://a.example"])).unwrap().unwrap();
        assert_eq!((o.http, o.allowed_origins), (Some(8765), vec!["https://a.example".to_string()]));
        assert!(parse(args(&["--help"])).unwrap().is_none());
        for bad in [&["--nope"][..], &["--http"], &["--http", "0"], &["--http", "x"], &["--http", "70000"], &["--allow-origin", "https://a.example"], &["--allow-dir"], &["--max-documents", "0"], &["--max-file-size", "x"], &["--mcp-dlp-mode"], &["--mcp-dlp-mode", "bogus"]] {
            assert!(parse(args(bad)).is_err(), "{bad:?}");
        }
    }

    /// K0175 T04/T05: HELP first line includes `[--running-app]` and `[--tool-categories]`, and every flag accepted by `parse()` is documented in HELP.
    #[test]
    fn k0175_help_matches_all_parsed_flags() {
        let first_line = HELP.lines().next().expect("HELP has a first line");
        assert!(first_line.contains("[--running-app]"), "HELP first line lacks [--running-app]: {first_line}");
        assert!(first_line.contains("[--tool-categories]"), "HELP first line lacks [--tool-categories]: {first_line}");
        let flags = [
            "--allow-dir",
            "--read-only",
            "--running-app",
            "--tool-categories",
            "--max-documents",
            "--max-file-size",
            "--http",
            "--allow-origin",
            "--call",
            "--args",
            "--folder",
            "--revision",
            "--commit",
            "--expected-revision",
        ];
        for flag in flags {
            assert!(
                HELP.lines().any(|line| line.starts_with(&format!("  {flag}"))),
                "HELP lacks description line for {flag}"
            );
        }
        // Also ensure no newly added `--flag` in `parse()` is missing from `HELP`.
        let src = include_str!("cli.rs");
        let parse_body = src.split("match arg.as_str() {").nth(1).and_then(|s| s.split("other =>").next()).expect("match arg.as_str()");
        for line in parse_body.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("\"--")
                && let Some(name) = rest.split('"').next()
            {
                let flag = format!("--{name}");
                if flag != "--help" {
                    assert!(
                        HELP.lines().any(|l| l.starts_with(&format!("  {flag}"))),
                        "flag {flag} in parse() is not documented in HELP"
                    );
                }
            }
        }
    }

    /// K0175 T09: `--running-app` and `--tool-categories` combinations and exclusions.
    #[test]
    fn k0175_running_app_and_tool_categories_boundaries() {
        let o = parse(args(&["--running-app"])).unwrap().unwrap();
        assert!(o.running_app);
        assert!(!o.tool_categories);
        assert!(o.http.is_none());

        let o = parse(args(&["--running-app", "--call", "app_get_version"])).unwrap().unwrap();
        assert!(o.running_app);
        assert_eq!(o.call.as_ref().map(|(t, _)| t.as_str()), Some("app_get_version"));

        let o = parse(args(&["--tool-categories"])).unwrap().unwrap();
        assert!(o.tool_categories);

        let err = parse(args(&["--running-app", "--http", "8080"])).err().expect("running-app + http must fail");
        assert!(err.contains("--running-app") && err.contains("--http"), "unexpected error: {err}");

        assert!(parse(args(&["--running-app", "--help"])).unwrap().is_none());
        assert!(parse(args(&["--tool-categories", "-h"])).unwrap().is_none());
    }
}
