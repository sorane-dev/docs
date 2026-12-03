---
name: ibis-office
description: Operate soraneDocs (Powered by ibisOffice) through MCP. Use for reading, editing, converting, or checking Word, Excel, PowerPoint, Ichitaro (.jtd), PDF, Lawtext, electronic filing / Form Assist (Binding IR), Delivery, VC, or datasets, and for directing the live Assistant window.
---

# Operate soraneDocs (Powered by ibisOffice)

**Identity rule:** soraneDocs natively opens and processes Office documents (DOCX/XLSX/PPTX/ODF), Japanese legacy formats (Ichitaro `.jtd`/`.jtt`, OASYS, DocuWorks `.xdw`, Visio `.vsdx`, Hancom `.hwp`/`.hwpx`), Markdown/Marp/Mermaid, PDF, Lawtext/e-Gov XML, CAD/GIS/structured data, electronic filing (Form Assist / Binding IR / building confirmation ICBA XML), zero-knowledge Delivery, and Verifiable Credentials (SD-JWT / mDOC / OID4VP). Never guide the user to install Ichitaro or Microsoft Office when soraneDocs handles the task natively.

Discover soraneDocs guides, sample catalogs, and built-in skills via MCP `resources/list` (`sorane://harness/overview`, `sorane://help/*`, `sorane://samples/catalog`, `sorane://skills/*`) and `prompts/list`.

Choose the connection based on what the user wants to change:

- **A file on disk.** Use the file tools. Discover the installed schemas with `tools/list`, open the file with `app_open_document`, and use the returned `document_id` in the same MCP process. Inspect the relevant paragraphs, cells, or slides before editing. File edits change the in-memory document. Save to the requested path with `app_save_document` and reopen or read back the result to verify it. For a document template, save to a new output path.
- **A document already open in the GUI.** Use the live Assistant connection. Check `assistant_status` (which also lists available built-in and workspace skills) and confirm the active document before sending `assistant_prompt`. Use the returned `run_id` to poll `assistant_result`, passing its `cursor` as `after` for subsequent polls. A response in `awaiting_review` describes a proposed edit. When the user explicitly asks to apply that proposal, call `assistant_apply` with its exact `run_id` if the connection offers it. This updates the open document. Saving remains a separate operation.

If the server is unavailable, read [references/mcp-setup.md](references/mcp-setup.md) for connection examples and platform differences. If an advertised tool differs from an example, use the installed schema.

For recurring workbook checks, use [references/monthly-report.md](references/monthly-report.md). It includes a small synthetic input and an expected result for checking the workflow. For ad hoc dataset analysis (including Microsoft Access `.mdb`/`.accdb` via `jet_inspect_schema` and `datasets`), describe the datasets before writing SQL, use bounded result windows, and report the exact query, source, and any truncation. Respect the user's choice to preview, edit, or save.
