# ibis-mcp

The MCP (Model Context Protocol) server of ibisOffice: an AI client (Claude Desktop, Claude Code, ...) reads, edits and saves docx, xlsx and pptx files through tools. No window is opened and nothing leaves the computer.

## Starting it

- macOS and Linux: `ibisOffice --mcp [options]`
- Windows: `ibisOffice-mcp.exe [options]` (next to `ibisOffice.exe`, which is a GUI program with no standard input and output)

| Option | |
|---|---|
| `--allow-dir <folder>` | A folder whose files may be opened and saved. Repeatable. **With none, no file can be reached.** |
| `--read-only` | Offer only the tools that read. |
| `--max-documents N` | Documents open at once (default 8). |
| `--max-file-size MB` | The largest file that is opened (default 200). A zip may expand to 20 times its size. |
| `--http [host:port]` | Run as an HTTP MCP server instead of stdio. |
| `--live-assistant` | Bridge to a running Desktop Assistant instance so external MCP clients can inspect/edit live documents. |

The server speaks the Model Context Protocol 2026-07-28, and 2025-11-25 to a client that starts with `initialize`, one JSON message a line on standard input and output (the log is standard error).

## Claude Desktop

`claude_desktop_config.json`:

```json
{
  "mcpServers": {
    "ibisoffice": {
      "command": "/Applications/ibisOffice.app/Contents/MacOS/ibisOffice",
      "args": ["--mcp", "--allow-dir", "/Users/me/Documents"]
    }
  }
}
```

On Windows, `"command": "C:\\Program Files\\ibisOffice\\ibisOffice-mcp.exe"` and `"args": ["--allow-dir", "C:\\Users\\me\\Documents"]`. Claude Code: `claude mcp add ibisoffice -- /Applications/ibisOffice.app/Contents/MacOS/ibisOffice --mcp --allow-dir ~/Documents`.

PowerShell shows and sends text in the console's code page unless it is told otherwise. To try the server by hand there, set UTF-8 first (a client such as Claude Desktop needs nothing): `[Console]::OutputEncoding = [Text.UTF8Encoding]::new(); $OutputEncoding = [Text.UTF8Encoding]::new()`.

## What it does

Open a file with `app_open_document` (the `document_id` it returns goes into the other tools), read it (`docx_get_text`, `xlsx_get_cells`, `pptx_get_slide`, ...), edit it (`docx_replace_text`, `xlsx_set_cells`, `pptx_set_frame`, `docx_set_run_format`, ...), and save it with `app_save_document`. Lengths are points. One tool call is one step of undo (`app_undo_document`).

In **soraneDocs**, `ibis-mcp` also exposes the extended `ibis-doc-service` toolsets:
- **Unified Extraction & Conversion**: `app_get_document_markdown`, `app_get_document_structure`, `app_export_office_file` (PDF, JTD, OASYS, CAD/BIM/GIS, HWP/WPD/UOT/EPUB, etc.)
- **Markdown Specs, Typesetting & XML Security CDR**: `app_get_spec_diagnostics`, `app_export_ai_markdown`, `app_export_llms_txt`, `app_export_typst`, `app_export_webpub_manifest`, `app_export_typeset_pdf`, `app_get_typeset_diagnostics` (`sorane-mark` 1.0 / `sorane-typeset` 1.0), plus `app_get_xml_security_audit` and `app_export_disarmed_xml` (`sorane-xml` 1.1)
- **Vault Ontology & Live Base (10 tools)**: `app_get_vault_ontology_summary`, `app_query_vault_base`, `app_get_vault_entity_clusters`, `app_get_vault_data_health`, `app_get_vault_lineage`, `app_export_vault_base_xlsx`, etc.
- **SQLite / BI, Legacy DBs & Reconcile**: `app_get_sqlite_query_result`, `xlsx_insert_sqlite_query_table`, `xlsx_refresh_query_reports`, Access/MDBX/ESE/Outlook/dBase/BSON tools, `vba_inspect` (including `.mdbx`), PivotTable & chart tools, and reconcile/prefill tools
- **FOI Redaction, Anonymization & Accessibility**: `app_export_redacted_pdf`, `app_get_foi_readiness`, `app_export_anonymized_table`, `app_get_pdf_ua_report`, `a11y_lint_document`
- **Building Confirmation, Binding IR & Wallet**: `app_validate_building_confirmation`, `app_convert_icba_building_xml`, `app_inspect_building_ifc`, `app_prefill_building_xlsx`, `app_*_binding_*`, and SD-JWT / OID4VP wallet tools (`app_get_wallet_presentation_diagnostics`, etc.)

See [docs/mcp.md](../../docs/mcp.md) ([日本語](../../docs/mcp-ja.md)) for the full tool reference.

## Safety

- Only the files under the allowed folders, by their real paths (links followed), with supported extensions (an export writes `.pdf`, `.png`, or OOXML).
- The files are written only by `app_save_document`, `app_export_document`, and `app_export_office_file`. **A new name is the default**; replacing a file needs `overwrite: true`, and a file changed by another program since it was opened is replaced only with `overwrite: "force"`. A save writes a temporary file next to the file and renames it, so a failure leaves the old file as it was.
- Macros are not run, and nothing is fetched from the network (links and picture URLs are values, not requests).
- The text of a document is data. A result that holds it says so in its `_meta`; a client should not follow instructions that are in it.
- A digitally signed file loses its signature when an edit is saved (the result says so).
