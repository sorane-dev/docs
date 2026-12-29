# Using ibisOffice from an AI assistant (MCP)

**English** | [日本語](mcp-ja.md)

ibisOffice can run as an MCP (Model Context Protocol) server. An AI assistant such as Claude opens Word (.docx), Excel (.xlsx) and PowerPoint (.pptx) files through it, reads and edits their text, cells, tables and slides, undoes edits, and saves or exports the result. The server runs on your machine. By default, it opens no window and communicates with the client that started it over standard input and output.

This page, in order:

1. [Starting the server](#starting-the-server)
2. [Sharing a workflow across coding agents](#sharing-a-workflow-across-coding-agents)
3. [Allowing access to your folders](#allowing-access-to-your-folders)
4. [Tools](#tools)
5. [Connecting Claude Desktop](#connecting-claude-desktop)
6. [Connecting Claude Code](#connecting-claude-code)
7. [Connecting other local AI tools](#connecting-other-local-ai-tools) (Codex, ChatGPT desktop app, Google Antigravity, Gemini CLI, Cursor, VS Code, Windsurf, and HTTP)
9. [Connecting ChatGPT on the web](#connecting-chatgpt-on-the-web)
8. [Safety](#safety)

## Starting the server

| Platform | Command |
|---|---|
| Windows | `ibisOffice-mcp.exe [options]` (next to `ibisOffice.exe`, which is a GUI program with no standard input and output) |
| macOS, Linux | `ibisOffice --mcp [options]` |

The server speaks the Model Context Protocol on standard input and output, one JSON message per line (the log goes to standard error). It uses protocol version 2026-07-28, and 2025-11-25 for a client that starts with `initialize` (including `resultType` in tool definitions and results for clients that require it). By default it has no network port: it is a local program that an MCP client starts. With `--http <port>` it instead listens on `127.0.0.1` for HTTP (see [Connecting ChatGPT on the web](#connecting-chatgpt-on-the-web) and [Using HTTP with a local client](#using-http-with-a-local-client)). `--help` prints the options.

| Option | |
|---|---|
| `--allow-dir <folder>` | A folder whose files may be opened and saved. Repeatable. **With none, no file can be accessed.** |
| `--read-only` | Only the read tools are available. |
| `--max-documents N` | Documents open at once (default 8). |
| `--max-file-size MB` | The largest file that is opened, in MB (default 200 MB). A zip may expand to 20 times its size. |
| `--running-app` | Also use the documents open in the windows of the running ibisOffice (unsaved changes and all); see [Documents open in ibisOffice](#documents-open-in-ibisoffice). Not with `--http`. |
| `--tool-categories` | List only the two category-finder tools (`app_list_tool_categories` and `app_list_category_tools`) in `tools/list`, for clients that cannot hold the full 222-tool catalog at once. Any tool returned by `app_list_category_tools` can still be called directly by its name. |
| `--http <port>` | Listen on `http://127.0.0.1:<port>/mcp` instead of standard input and output. The port is required (there is no default). Mainly for OpenAI's Secure MCP Tunnel (see [Connecting ChatGPT on the web](#connecting-chatgpt-on-the-web)); a local client should use standard input and output. |
| `--allow-origin <origin>` | With `--http`: a web page of this origin may call the server. Repeatable. Calls with no `Origin` header, and pages of `127.0.0.1` and `localhost`, are always accepted. |
| `--call <tool>` | Call one tool once, print its result as JSON on standard output, and exit (an error gives a non-zero exit code and `code: message` on standard error). Nothing stays open afterward, so a `document_id` does not reach the next run. Cannot be combined with `--http`. |
| `--args <JSON>` | With `--call`: the tool's arguments as a JSON object (default `{}`). |
| `--folder <folder>` | With `--call`: the argument `folder`, the allowed folder a relative path is from. |
| `--revision <kind>` | With `--call`: the argument `revision.kind` (`working-tree`, `git` or `open-document`; the MCP values with `-` for `_`). |
| `--commit <sha>` | With `--call`: the argument `revision.commit`, the SHA of a Git commit (hexadecimal; not a branch or tag name). |
| `--expected-revision <value>` | With `--call`: the argument `expected_revision`, the state (or, for a save, the `file_sha256`) the change is made on. It is refused when the document is not at it. |
| `--mcp-dlp-mode <mode>` | MCP server DLP policy for confidential documents (`block_confidential` default: blocks content-returning reads on confidential files; `mask_pii_on_read`: masks PII/secrets in JSON responses; `allow_all`: disables guard). |
| `--allow-confidential-mcp` | Shorthand for `--mcp-dlp-mode allow_all`. Permits confidential document reads over MCP. |

There are no environment variables to set.

### Calling one tool from the command line

`--call` runs a single tool without an MCP client, which is handy in scripts. The same `--allow-dir` and `--read-only` rules apply.

```bash
# The version of ibisOffice
ibisOffice --mcp --call app_get_version

# Open a file and print its description (document_id, kind, revision, ...)
ibisOffice --mcp --allow-dir ~/Documents --call app_open_document --args '{"path":"report.docx"}'

# The same file as it was in a Git commit (read only)
ibisOffice --mcp --allow-dir ~/Documents --call app_open_document --args '{"path":"report.docx"}' --revision git --commit 3f9c2ab
```

Each `--call` is a separate run and nothing stays open afterward. Tools that take a `document_id` (such as `docx_get_text`, whose arguments are `document_id`, `format` and so on) need a document opened in the same server, so use them through an MCP client over standard input and output.

### Which version was read, and refusing a stale edit

A read result says which version was read in `revision`: the `kind` (`working_tree`, `git` or `open_document`), the `commit` for a Git read, and the `file_sha256` of the file. The state of an open document changes with each edit. A tool that changes a document or saves a file accepts `expected_revision`: the `state` an earlier result gave (or, for `app_save_document`, the `file_sha256` of the file you read). When the document or the file is no longer at that version, the call is refused with `revision_mismatch` and nothing is changed; read it again and redo the change.

## Register and use OpenPGP public keys

Create a dedicated directory you control and pass it to both the CLI and MCP server with `--openpgp-key-store <folder>`. Keep the public key file and documents to verify within an allowed directory.

```sh
ibisOffice --mcp --allow-dir . --openpgp-key-store "$KEY_STORE" \
  --call app_add_openpgp_public_key \
  --args '{"path":"sender.asc","fingerprint":"<independently confirmed full fingerprint>"}'

ibisOffice --mcp --allow-dir . --openpgp-key-store "$KEY_STORE" --read-only \
  --call app_list_openpgp_public_keys
```

To verify with a registered key, pass the document `path` and `registered_fingerprint` to `app_get_detached_signature`. Supply `signature_path` if the detached signature is stored elsewhere. A true `registered_key_matched` means the signature verifies against the selected primary key or a validated signing subkey. The result includes the registered primary fingerprint and the actual signing key fingerprint. Verification checks expiry and local self-issued revocation information for both primary keys and signing subkeys. It also checks the signing subkey binding when applicable. Confirm the signer’s identity and obtain current revocation information separately.

Use `app_update_openpgp_public_key` with the same arguments as registration to merge a new export for the same fingerprint. The store retains earlier signatures, including revocations. Use `app_export_openpgp_public_key` with the full `fingerprint` to retrieve the stored ASCII-armored public key.

## OpenPGP encrypted envelopes

Desktop Docs and `app_export_decrypted_envelope` can open integrity-protected GnuPG password envelopes (SEIPD v1) in addition to the RFC 9580 v6 password profile. Supply the password to the existing open dialog or decryption tool.

For GnuPG-compatible recipient encryption, register each recipient's v4 public certificate in the configured store. Supply their full primary fingerprints as `registered_recipients` to `app_export_encrypted_envelope`, and choose a new `.gpg`, `.pgp`, or `.asc` output path. The tool selects eligible RSA or ECDH encryption keys and returns both the primary fingerprints and the encryption key fingerprints. Recipients can decrypt the result with their private keys in GnuPG.

## Sharing a workflow across coding agents

The repository's [ibis-office skill](../.agents/skills/ibis-office/SKILL.md) covers both files on disk and the Assistant in an open GUI window. Copy the whole `.agents/skills/ibis-office/` directory to a client skill location to keep its references and sample input together. [Connection examples for Codex, OpenCode and Claude Code](../.agents/skills/ibis-office/references/mcp-setup.md)

Keep shared project instructions in `AGENTS.md` and reusable workflows in `SKILL.md`. Keep supporting documents in `references/` and deliverable templates or sample data in `assets/`. An OKF bundle can also hold domain knowledge such as metric definitions. Each client keeps its MCP connection in its own configuration format.

The [monthly report example](../.agents/skills/ibis-office/references/monthly-report.md) checks the bundled synthetic CSV with the existing read-only MCP tools. Compatible clients can also access workflows and assets through MCP Prompts and MCP Resources.

## Allowing access to your folders

By default, no file can be accessed. Give each folder with `--allow-dir`, for example `--allow-dir ~/Documents --allow-dir ~/Work`. A file can be opened or written only when its real path (links followed, `..` resolved) is under one of these folders and its extension is docx, docm, dotx, xlsx, xlsm, pptx or pptm (an export writes .pdf or .png). Add `--read-only` to let the assistant read but not change anything.

## Tools

sorane's own tools were renamed to follow upstream's naming rule; the old-to-new table is in [mcp-tool-renames.md](mcp-tool-renames.md).

Open a file with `app_open_document`. It returns a `document_id` that goes into the other tools. Read, edit, then save with `app_save_document`. Lengths are in points. One tool call is one step of undo.

| Group | Tools |
|---|---|
| App (all formats) | `app_get_version`, `app_list_tool_categories`, `app_list_category_tools` (10 categories; with `--tool-categories`, `tools/list` returns only these two), `app_list_documents`, `app_list_window_documents`, `app_open_document`, `app_add_document` (create a new empty `.docx`, `.xlsx`, `.pptx` or `.vsdx`), `app_get_document_info`, `app_save_document` (a Marp deck saved as its Markdown `.md` when the Markdown cannot keep some edits, such as a moved shape, is refused with code `marp_edits_lost`; `allow_loss: true` writes it anyway and lists what was lost in `warnings`, and a `.pptx` path keeps everything), `app_close_document`, `app_export_document` (PDF, `pdfa-2b`, `pdfa-3b`, `pdf-ua-1`, `pdfa-2a`, or PNG pages), `app_export_office_file`, `app_export_tls_cbom`, `app_export_cbom_plan`, `app_export_cbom_check`, `app_export_cbom_rollup`, `app_export_cbom_dependency_paths`, `app_export_signed_document_audit` (PQC/CBOM migration primitives), `app_undo_document`, `app_redo_document`, `app_list_folder_files` (list files of an allowed folder), `app_get_folder_file` (read a text file of an allowed folder), `app_get_document_markdown` (PDF/Ichitaro/OASYS/HWP/WPD/UOF/EPUB/DICOM/ODF/Office to Markdown), `app_get_pdf_text` (extract text of a PDF), `app_get_pdf_ua_report` (the 8 PDF/UA structural and metadata requirements of a PDF), `app_list_pdf_redaction_candidates` (find personal information and given phrases in a PDF, with pages and rectangles; does not change the PDF), `app_export_redacted_pdf` (an irreversibly redacted copy of a PDF, verified to leak none of the removed text, and an optional audit JSON; the original is not changed), `app_export_markdown_comparison` (two Markdown files compared into a `.docx` with Word tracked changes), `app_export_structured_markdown` (a `.docx` to Markdown with image files, tracked changes as CriticMarkup or accepted or rejected, and optional heading promotion); with `--running-app`, the AI Assistant of a window: `app_get_assistant_status`, `app_add_assistant_prompt`, `app_get_assistant_result` (see [Documents open in ibisOffice](#documents-open-in-ibisoffice)) |
| CAD, BIM and GIS | `app_get_document_markdown` and `app_get_document_structure` extract DXF, SXF (`.sfc` and `.p21`), JWW, IFC, CityGML, GSI FGD GML, GeoTIFF, GeoJSON, Shapefile/DBF, Shapefile ZIP, GTFS ZIP, KML/KMZ and GPX. SXF `.p21` extraction returns header information. |
| Word (.docx) | Read: `docx_get_outline`, `docx_get_text` (Markdown or plain text), `docx_list_paragraphs`, `docx_get_paragraph`, `docx_list_tables`, `docx_get_table`, `docx_list_styles` (with each style's own format), `docx_find_text`, `docx_get_page_setup` (per section: paper, margins, columns, text direction, grid, headers and footers; watermark and page color), `docx_list_comments`, `docx_list_revisions`, `docx_list_shapes`, `docx_list_content_controls`, `docx_list_hyperlinks`, `docx_list_accessibility_issues` (WCAG 2.1 AA issues: alt text, headings, links, table headers, contrast, title and language); `docx_get_paragraph` also says the paragraph's format, list, links, fields, bookmarks and comments, and `app_get_document_info` the document properties. Edit: `docx_insert_text`, `docx_delete_text`, `docx_replace_text`, `docx_set_paragraph_text`, `docx_set_run_format`, `docx_set_paragraph_style`, `docx_insert_table`, `docx_set_table_cell`, `docx_insert_paragraph`, `docx_insert_picture` (PNG or JPEG), `docx_set_paragraph_format`, `docx_set_paragraph_alignment`, `docx_set_page_setup` (the last section), `docx_set_hyperlink`, `docx_set_track_changes`, `docx_set_document_properties`, `docx_set_page_color`, `docx_set_numbering`, `docx_insert_table_rows`, `docx_delete_table_rows`, `docx_insert_table_columns`, `docx_delete_table_columns`, `docx_delete_table`, `docx_set_table_format`, `docx_set_table_borders`, `docx_insert_page_break`, `docx_insert_page_number`, `docx_insert_field`, `docx_insert_content_control`, `docx_set_header`, `docx_set_footer`, `docx_add_comment`, `docx_delete_comment`, `docx_apply_revisions` (accept or reject), `docx_merge_table_cells`, `docx_split_table_cell`, `docx_insert_text_box`, `docx_insert_shape`, `docx_set_shape_properties`, `docx_set_picture_properties`, `docx_set_watermark`, `docx_list_charts`, `docx_insert_chart` (with `data`, `series_in`, `title`, `legend`), `docx_set_chart_data`, `docx_set_table_of_contents` (no page numbers: Microsoft Word and the window make them when the file is opened), `docx_set_picture_wrap` |
| Excel (.xlsx) | Read: `xlsx_list_sheets` (hidden sheets, protection), `xlsx_get_used_range` (hidden rows and columns), `xlsx_get_cells` (`kind: "format"` gives fonts, colours, borders, alignment), `xlsx_find_text`, `xlsx_find_machine_readability_issues`, `xlsx_get_formula_trace`, `xlsx_list_sheet_rules`, `xlsx_list_pivots`, `xlsx_list_query_reports`, `xlsx_get_sheet_view`, `xlsx_list_names`, `xlsx_list_cell_styles`, `xlsx_list_validations`, `xlsx_list_conditional_formats`, `xlsx_list_tables` (tables and the auto filter), `xlsx_list_comments`, `xlsx_list_hyperlinks`, `xlsx_get_page_setup`, `xlsx_list_charts`, `xlsx_list_shapes` (drawn shapes and pictures, with the transparency of the fill, the outline and the picture), `xlsx_list_accessibility_issues` (WCAG 2.1 AA issues: alt text, sheet names, table headers, links, contrast, title and language). Edit: `xlsx_set_cells` (a string starting with `=` is a formula), `xlsx_clear_cells`, `xlsx_set_format` (also strike, indent, text_rotation, shrink_to_fit, locked, hidden, style), `xlsx_set_borders`, `xlsx_show_sheet`, `xlsx_hide_sheet`, `xlsx_show_rows`, `xlsx_hide_rows`, `xlsx_show_columns`, `xlsx_hide_columns`, `xlsx_set_freeze_panes`, `xlsx_set_sheet_view`, `xlsx_set_page_setup`, `xlsx_set_protection` (no password is taken), `xlsx_set_calculation`, `xlsx_set_document_properties`, `xlsx_copy_cells`, `xlsx_move_cells`, `xlsx_replace_text`, `xlsx_copy_sheet`, `xlsx_add_name`, `xlsx_delete_name`, `xlsx_set_validation`, `xlsx_set_range_validation`, `xlsx_clear_validation`, `xlsx_add_conditional_format`, `xlsx_delete_conditional_format`, `xlsx_set_auto_filter`, `xlsx_set_table`, `xlsx_set_hyperlink`, `xlsx_add_comment`, `xlsx_delete_comment`, `xlsx_remove_duplicates`, `xlsx_apply_subtotal`, `xlsx_insert_chart`, `xlsx_insert_linked_chart`, `xlsx_set_chart`, `xlsx_delete_chart`, `xlsx_insert_pivot_table`, `xlsx_refresh_pivot_table`, `xlsx_set_query_report_checks`, `xlsx_add_sheet`, `xlsx_delete_sheet`, `xlsx_rename_sheet`, `xlsx_move_sheet`, `xlsx_insert_rows`, `xlsx_insert_columns`, `xlsx_delete_rows`, `xlsx_delete_columns`, `xlsx_set_size`, `xlsx_merge_cells`, `xlsx_unmerge_cells`, `xlsx_sort_range`, `xlsx_calculate_workbook`, `xlsx_insert_shape` (text box, preset shape or line), `xlsx_set_fill`, `xlsx_set_line`, `xlsx_set_picture_properties` (the transparency of shapes and pictures). SQL queries (desktop builds only, not the web version): `xlsx_list_sql_queries`, `xlsx_add_sql_query`, `xlsx_refresh_sql_query` |
| SQLite (.sqlite, .sqlite3, .db), Access (.mdb, .accdb), OPC DB (.mdbx), dBase (.dbf), Fixed-Width (.dat, .txt), BSON (.bson), Tensors (.npy, .npz, .safetensors), ESE (.edb, .sdb), Outlook (.ost, .pst) & Legacy XML (.dxl, .xml) | Read: `app_list_sqlite_tables`, `app_get_sqlite_table_schema`, `app_get_sqlite_dataset_schema`, `app_get_sqlite_row_counts`, `app_get_sqlite_query_result`, `app_get_jet_schema`, `app_get_jet_migration_markdown`, `app_get_jet_vba`, `app_get_jet_vba_javascript`, `app_get_jet_form`, `app_export_jet_bundle`, `app_get_jet_sqlite_verification`, `app_get_dbf_schema`, `app_get_fixed_width_rows`, `app_get_bson_schema`, `app_get_tensor_info`, `app_get_ese_schema`, `app_list_pst_folders`, `app_get_legacy_xml_structure`. Edit/Export: `app_apply_sqlite_statements`, `app_export_jet_sqlite`, `app_export_jet_attachments`, `app_export_jet_html`, `app_export_jet_reports_html`, `app_export_database_xlsx`, `app_export_database_web_app`, `app_export_database_mdbx`, `app_apply_xlsx_to_sqlite`, `app_export_dbf_sqlite`, `app_export_fixed_width_sqlite`, `app_export_bson_sqlite`, `app_export_ese_sqlite`, `app_export_pst_sqlite`, `xlsx_insert_sqlite_query_table`, `xlsx_refresh_query_table`, `xlsx_refresh_query_reports` |
| Building Confirmation (JSON, ICBA XML, XLSX, IFC) | Validate/Convert/Inspect: `app_validate_building_confirmation`, `app_convert_icba_building_xml`, `app_inspect_building_ifc`. XLSX Prefill Export: `app_prefill_building_xlsx` |
| PowerPoint (.pptx) | Read: `pptx_list_slides`, `pptx_get_slide`, `pptx_get_shape_text`, `pptx_get_notes`, `pptx_list_layouts`, `pptx_get_theme`, `pptx_list_comments`, `pptx_get_transition`, `pptx_get_table`, `pptx_list_animations`, `pptx_list_hyperlinks`, `pptx_list_accessibility_issues` (WCAG 2.1 AA issues: slide titles, alt text, table headers, links, contrast, media captions, reading order, title and language). Edit: `pptx_set_shape_text`, `pptx_replace_text`, `pptx_set_run_format`, `pptx_set_notes`, `pptx_add_slide`, `pptx_delete_slide`, `pptx_move_slide`, `pptx_set_frame`, `pptx_insert_shape` (a text box), `pptx_set_fill`, `pptx_set_line`, `pptx_arrange_shapes`, `pptx_set_shape_properties`, `pptx_set_paragraph_format`, `pptx_set_text_frame`, `pptx_copy_shape`, `pptx_group_shapes`, `pptx_ungroup_shapes`, `pptx_copy_slide`, `pptx_set_slide_properties`, `pptx_set_slide_size`, `pptx_set_transition`, `pptx_delete_animation`, `pptx_set_header_footer`, `pptx_set_document_properties`, `pptx_insert_table`, `pptx_set_table_cell`, `pptx_insert_table_rows`, `pptx_delete_table_rows`, `pptx_insert_table_columns`, `pptx_delete_table_columns`, `pptx_set_table_borders`, `pptx_delete_table`, `pptx_add_animation`, `pptx_add_comment`, `pptx_align_shapes`, `pptx_insert_chart`, `pptx_set_chart_data`, `pptx_list_charts`, `pptx_insert_connector` (glued to the shapes' connection sites; a straight, elbow or curved line), `pptx_set_theme`, `pptx_insert_picture` (PNG or JPEG), `pptx_delete_shape`, `pptx_set_picture_properties` (a picture's transparency), `pptx_set_hyperlink` (shape or text range, web URL or slide link), `pptx_replace_slide_markdown` (replace a single slide from a Marp Markdown fragment), `pptx_add_slides_from_folder` (generate a deterministic Marp presentation from Markdown/OKF notes in an allowed Vault folder, excluding hidden/symlink/binary/draft/private/sensitive files and running PII preflight). Inspect & Export: `pptx_get_slide_layout`, `pptx_get_slide_image`, `pptx_export_handout` (export a presentation or Marp deck with `:::handout` blocks as a structured `.docx` handout) |
| Vault Ontology & Live Base (Cross-folder) | Read: `app_get_vault_ontology_summary`, `app_query_vault_base`, `app_get_vault_entity_clusters`, `app_get_vault_data_health`, `app_get_vault_lineage`, `app_list_vault_ontology_actions`, `app_export_vault_ontology_jsonld`, `app_prepare_vault_extraction_schema`, `app_query_vault_sql`. Edit/Export: `app_apply_vault_crosswalk_alias`, `app_unify_vault_entity_variants`, `app_apply_vault_sidecar_extraction`, `app_execute_vault_ontology_action`, `app_export_vault_base_xlsx` |

When converting Access to SQLite, `app_export_jet_sqlite` reports the source SHA-256, exported and skipped rows per table, unselected tables, and linked-table metadata. Set `report_output` to a new `.json` path to save a report with value verification. You can also run `app_get_jet_sqlite_verification` separately. A `value_status` of `unverified` means that some checks could not complete, for example because there is no primary key, the comparison limit was reached, or some values are unsupported. Extract binary and attachment payloads separately.

The 14 Vault Ontology & Live Base tools operate on any `vault_dir` permitted by `--allow-dir`. They scan heterogeneous files (Markdown, PDF, DOCX, XLSX, PPTX, JTD, etc.) across a folder without migration to evaluate Instant Base or saved Base definitions (`*.base.md` / `.base`), resolve entities with Japanese corporate-designator normalization (Golden Records and conflict detection), run Data Health audits, extract typed Data Lineage with Mermaid diagrams, prepare and apply diff-reviewed AI sidecar extractions, execute declarative OKF `type: ontology-action` workflows (Binding IR prefill JSON, Markdown reports, Marp slide decks, XLSX tables), export Schema.org / Dublin Core JSON-LD, and run read-only Turso SQL JOIN queries across `vault_objects` / `vault_props` / `vault_entities` and external CSV datasets (`app_query_vault_sql`). For write tools, `app_unify_vault_entity_variants`, `app_apply_vault_sidecar_extraction`, and `app_execute_vault_ontology_action` default to `dry_run: true`, and deliverable exporters refuse to overwrite existing files (design RFC: [live-base-dynamic-ontology.md](design/live-base-dynamic-ontology.md)).

For `xlsx_insert_linked_chart`, give the source `sheet` and the placement `destination_sheet` and `anchor` (for example, `F2`). Supply either a `range` with headers or explicit `series`. The chart stays linked to the source cells.

`xlsx_find_machine_readability_issues` reports candidates by worksheet, type and A1 range. Omit `sheet` to scan visible worksheets, and pass `next_offset` back as `offset` to get the next page.

`xlsx_get_formula_trace` takes a target `sheet` and one A1 `cell`. Set `direction` to `precedents` or `dependents`. It returns direct, statically resolvable workbook references as sheet names and ranges. Trace results cover visible sheets and visible formulas. Runtime references such as `INDIRECT` and external workbooks are outside this trace. Use `next_offset` to fetch the next page.

`xlsx_list_sheet_rules` lists data validation and conditional formatting rules on a worksheet. Supply an A1 `range` to select rules that intersect it. Each match retains all its applied ranges. Use `kind` (`validation` or `conditional_formatting`) to filter and pass `next_offset` as `offset` for more results. Conditional formatting results describe the condition and evaluation priority. Visual rules such as color scales and data bars are identified by type.

`xlsx_set_range_validation` replaces validation within an A1 `range`. Use `type: list` with quoted comma-separated choices such as `"Open,Closed"`, a same-sheet reference, or a defined name in `formula1`. Use `whole` or `decimal` with inclusive lower and upper bounds in `formula1` and `formula2`, or `custom` with a condition in `formula1`. Relative references start at the top-left cell. `xlsx_clear_validation` removes validation in the specified range and preserves cell contents.

`app_list_sqlite_tables` reads a standalone SQLite file with `path` under an allowed folder. Pass a table name as `table` to inspect its declared columns and primary key with `app_get_sqlite_table_schema` or count its rows with `app_get_sqlite_row_counts`. Set `group_by` to an exact column name to count by value, including a separate NULL group. `limit` caps the returned groups (default 25, maximum 100). Check `truncated` before using the returned groups as a complete distribution. In the desktop spreadsheet assistant, select the same database in the Assistant panel to use these operations in chat.

`app_get_sqlite_row_counts` also accepts up to 16 `filters`, all of which must match. Each filter has a `column` and `operator`. Use `eq`, `ne`, `lt`, `le`, `gt` or `ge` with a string or number `value`. Use `is_null` or `is_not_null` without a `value`. The response includes the filters used. SQLite applies its usual type and NULL comparison rules.

`app_get_sqlite_query_result` accepts one `SELECT` or `WITH … SELECT` and optional positional `params`. The result includes SQL, parameters, column names, rows and a `truncated` flag. The preview defaults to 50 rows and allows up to 1,000, subject to the response size limit. Queries have a three-second execution budget.

To query CSV, Parquet, Arrow IPC, JSON Lines, Avro or selected SQLite tables together, pass `datasets` to `app_get_sqlite_query_result` or `xlsx_insert_sqlite_query_table`. Each entry supplies a `source` file path and a SQL table `alias`. An SQLite entry also supplies its original `table` name. Use these aliases in SQL and omit `path`. For example, register a SQLite table as `facts` and a CSV as `labels`, then use `SELECT * FROM facts JOIN labels USING (code)`. In the desktop assistant, select the files together and use the file numbers shown to the assistant as `source`.

Before writing SQL, call `app_get_sqlite_dataset_schema` with the same `datasets` array. It returns each alias, format, and the SQL-visible column names and storage types in projection order. CSV columns are `TEXT`; SQLite columns are reported as `DYNAMIC` because their row values can vary. Use `app_get_sqlite_table_schema` for SQLite declared types and keys. JSON Lines infers types across a bounded scan (up to 32 MiB). The tool returns no rows.

Call `app_get_dataset_join_check` with two `datasets`, each side's `alias`, and its ordered `keys` to check duplicate composite keys, nulls, unmatched rows, source rows repeated by an inner join, and the join's row count. Text identifiers are distinct from numbers. The result contains counts without source rows.

For a Parquet entry, set `columns` to the exact names of the columns to load in the requested order, for example `["code", "amount"]`. Unselected columns are skipped before applying the input-cell limit, including unselected nested columns. Omit `columns` to load all columns. The selection is saved with query reports and reused on refresh.

Arrow IPC files and streams (`.arrow`, `.ipc`, `.feather`) also support ordered `columns` projection and saved bindings. SQL datasets expose UTF-8 string lists as JSON text, including null elements and empty lists. Use `json_each` to expand them. Dictionary encoding remains unsupported. The reader bounds decoded bytes, selected cells and text, and Turso loads the result into memory.

JSON Lines (`.jsonl`, `.ndjson`) discovers fields and their types in a first pass, then streams rows. Missing values are NULL and arrays and objects remain JSON text. Avro (`.avro`) streams object container record blocks and supports the scalar and nullable types accepted by the spreadsheet importer. Both accept ordered `columns` and retain these selections in saved reports.

In SQL datasets, standard Parquet lists of UTF-8 strings are exposed as JSON text. SQL NULL, empty lists, null elements, duplicates and element order are preserved. Use `json_each` to expand a list. To sum amounts at the original row grain, filter the original rows with `EXISTS (SELECT 1 FROM json_each(f.tags) j WHERE j.value = ?)`. List conditions belong in SQL. The JSON text counts toward the dataset text budget.

A Parquet entry can also specify `where`, an object of conditions on up to 16 columns, combined with AND. A scalar value is an exact match. For example, `{"year": "2026", "submitted": true}` selects only matching rows. A JSON null matches a missing value. Conditions use the column type without text-to-number conversion. Filter columns can be omitted from `columns`. The reader scans the selected and filter columns, then counts only matching output cells and their text toward the input budget. Saved reports reuse these conditions on refresh.

Use `{"amount": {"gte": 100, "lt": 200}}` for a range. The operators are `gt`, `gte`, `lt`, and `lte`. Multiple bounds are combined with AND. Ranges compare numbers or strings in the column’s type, with strings compared lexicographically. Missing values are excluded from ranges.

When exact minimum and maximum statistics with a compatible sort order are present for signed integers or text, the reader skips row groups whose bounds prove they cannot match. It also uses known null counts. Groups with missing or unsuitable statistics are scanned and all retained rows are tested against the conditions.

CSV uses a comma delimiter, a header row, and text fields, so leading zeros and empty strings are preserved. Parquet and SQLite reads preserve NULL. Sources that exceed the readers' exact numeric range are rejected. Up to eight dataset entries and 100,000 input cells total can be loaded. Every query loads its selected tables into a fresh in-memory database.

Use the same SQL and parameters with `xlsx_insert_sqlite_query_table`, providing a workbook `document_id`, `destination_sheet` and single-cell `anchor`. It creates a named Excel table only when the complete result fits the export budget (10,000 rows, 100,000 cells and 4 MiB). Alias duplicate or blank column headings in SQL. Large integers can be cast to text to retain their digits. Choose a blank destination.

Pass the returned table name to `xlsx_insert_pivot_table` with its source `sheet`, or supply a source `range` with headers. Provide a `destination_sheet`, `anchor`, optional `rows` and `columns` arrays of header names, and `values` entries such as `{"field":"operation_id","aggregate":"count"}`. Use a nonblank ID to count records. The desktop assistant stages both workbook edits for review. A table is a snapshot of the SQL result.

`xlsx_list_pivots` lists the pivots on `sheet` with their current range, resolved source and field configuration. Use `next_offset` to request more results. Use `xlsx_refresh_pivot_table` with that `sheet` and the `pivot` name to rebuild it from its workbook source and update any linked PivotCharts. Refresh refuses to overwrite other data.

A table created by `xlsx_insert_sqlite_query_table` stores the SQL, parameters and ordered source descriptions in the workbook. Use `xlsx_list_query_reports` to discover reports and their source slots. Set `table` to inspect one report's definition. Use `xlsx_refresh_query_table` with `document_id`, the report `table` and a `sources` array in saved order. On MCP, pass files under an allowed directory. In the desktop assistant, select the files and use their file numbers. Workbook metadata keeps source basenames and formats. Each refresh requires explicit bindings.

Refresh replaces the data rows in place and updates PivotTables that use the table name, including their linked charts. The entire edit is undoable. Refresh requires unchanged headers and an unobstructed destination. A successful zero-row query leaves the table headers in place and clears the prior data. The assistant stages the edit for review.

`xlsx_refresh_query_reports` previews or refreshes several reports in one operation. Pass `bindings` as a map from saved filenames to current file paths, for example `{"monthly.csv":"/data/next.csv"}`. The assistant uses selected file numbers in place of paths. A binding is shared by all reports that reference that saved filename. Omit `tables` for all reports or provide up to 12 names. `preview: true` checks overlap and returns previous and new row counts without changing the workbook. Applying re-runs the queries and commits them in one undo step. A query or layout error leaves the entire batch untouched and identifies the failing report.

Saved reports capture the input column names and types from the query session. Single and batch refreshes can return `schema_changes` (up to 20 entries) and `schema_change_count` (the total). Added, removed and retyped columns are warnings. The baseline advances on successful apply, including the first apply of an older report. Standalone SQLite uses ordinary table declarations. Registered datasets use the names and storage types sent to SQL. Refresh returns `input_schema_status: "unavailable"` when the schema exceeds the saved definition budget.

Reports with matching inputs and projections share one database during a batch. Arrow IPC, JSON Lines and Avro are streamed into a private temporary database when their combined source size exceeds 8 MiB or the in-memory read hits its input budget. Other files in the same group can join these tables within their usual input limits. Smaller groups share an in-memory database. `arrow_disk: true` explicitly stages identical Arrow-only bindings on disk. The database is discarded after preparing the batch. To apply a successful preview without rereading any sources, pass only its `snapshot_id` and `document_id` to `xlsx_refresh_query_reports`. The ID is single-use, belongs to the current connection, and requires an unchanged workbook. A newer batch request replaces the prior preview.

Add `metrics` entries such as `{"table":"QueryResult1","column":"cases"}` to compare sums by report. Each selected column returns `previous`, `current`, `delta` and `percent_change`. Blank and NULL cells contribute zero. Text and other nonnumeric values are rejected. The percentage is relative to the absolute previous total and is null if that total is zero.

Use `xlsx_set_query_report_checks` with a saved report's `table` to register up to four checks. Each check has a `name`, one read-only `sql` query, and optional positional `params` and `max`. The SQL must return one nonnegative integer. For example, count unmatched keys with a left join, or count groups with duplicate keys. Checks and report queries share the same bound inputs. Batch preview reports each count and sets `blocked` when a count exceeds its maximum. Applying a single report or a batch fails atomically on that condition. Omit `max` to report a count only. An empty list removes the checks.

Use the following SQL with `max: 0` to stop a refresh when any row in `facts` has no matching key in `labels`. Use the same join condition as the report query.

```sql
SELECT count(*)
FROM facts AS f
WHERE NOT EXISTS (SELECT 1 FROM labels AS l WHERE l.code = f.code)
```

If the check blocks a refresh, run this diagnostic with `app_get_sqlite_query_result` and `limit: 20`. In `datasets`, use the same current files as the refresh bindings and the saved aliases, projections and filters. The diagnostic groups unmatched rows by key and SQLite storage type.

```sql
SELECT f.code AS unmatched_key, typeof(f.code) AS key_type, count(*) AS occurrences
FROM facts AS f
WHERE NOT EXISTS (SELECT 1 FROM labels AS l WHERE l.code = f.code)
GROUP BY f.code, typeof(f.code)
ORDER BY occurrences DESC, key_type, unmatched_key
LIMIT 20
```

To show examples inline, save the same SQL under the check’s `diagnostic: {"sql":"…","params":[]}`. Batch preview reports the diagnostic under `checks[].diagnostic`. It runs in the same SQL session for checks over their maximum or informational checks with a positive count. Results are capped at 20 rows and 2 KiB. Diagnostic errors leave the count and pass/fail result intact.

Compare the results with the master keys. For example, an unmatched integer `1` and a master text key `001` point to a type or representation mismatch. The separate diagnostic reads the sources again. Run it before replacing or editing those files to reproduce the failed check.

On desktop, use **Data → Queries & Connections → Refresh SQL reports** to select reports, bind files, optionally compare numeric columns and review checks. Each report lists its saved checks, maximums and diagnostic availability before preview. Use **Show check SQL** to inspect the count and diagnostic queries. Applying uses exactly the results shown in the preview.

The tools do not correspond one to one to the menu commands: they cover reading and the common edits, with the same tool names whatever the format. With `--read-only`, only the read tools are available.

`docx_find_text` and `docx_replace_text` also look in text boxes: the places found there are in `text_box_matches`. While changes are tracked, text in a text box is left as it is, and `warnings` has `text_box_not_recorded`. `docx_list_revisions` also lists the changes in headers, footers, footnotes and endnotes (`part`).

Format arguments (`bold`, `size`, `color`, `font`, `fill` ...) that are left out are not changed. `null` takes the format away so that it follows the styles again. A font is a name, `{ "latin", "east_asian", "complex_script" }`, or `{ "theme": "major" | "minor" }` (the theme's heading or body typeface; cells and text keep the name the theme gives now, and the result says so in `warnings`). A colour is `"#RRGGBB"` or `{ "theme": name, "brightness"? }`; the names include `hyperlink` and `followed_hyperlink`. A theme colour stays a reference to the theme in a docx, an xlsx and a pptx (text and fill): changing the theme changes the colour. In a pptx, `brightness` is written as `lumMod`/`lumOff` as Office's `TintAndShade` does, and reads return `{ "theme", "brightness", "resolved" }` (`resolved` is the `#RRGGBB` it works out to).

### PDF page operations & redaction (`pdf_*`)

- `pdf_get_info`: Inspect page count, page dimensions (pt), rotation, encryption, revision count, and signature count.
- `pdf_merge`: Merge multiple PDF files in order into a single PDF file.
- `pdf_transform_pages`: Extract, reorder, delete omitted pages (purging unreferenced objects), and/or rotate pages in 90-degree steps.
- `pdf_split`: Split a PDF file into multiple output PDF files by 1-based page groups.
- `app_list_pdf_redaction_candidates`: Scan a PDF (accepting optional `password` for encrypted inputs) with built-in PII presets (`all_pii`, `my_number`, `phone`, `email`, `postal_code`, `bank_account`, `corporate_number`, `jp_name_field`, `jp_address_field`) and/or custom queries, returning candidate matches with page numbers, bounding rectangles, and suggested FOI non-disclosure reasons (e.g. `5条1号`).
- `app_export_redacted_pdf`: Irreversible FOI PDF redaction—surgically removes matching glyphs (by `boxes`, text `queries`, PII `presets`, or an editable `.sorane-redact.json` draft via `project_path`), recursively redacts Form XObjects, destructively blacks out overlapping embedded/inline image pixels (including `/CCITTFaxDecode`, `/JBIG2Decode`, `/JPXDecode`, `/LZWDecode`, and `/SMask` alpha-silhouette destruction), removes intersecting vector paths, purges off-CropBox hidden content, `/Thumb`, `/ActualText`, all `/Annots`, and metadata, and unlocks encrypted inputs via `password` into an unencrypted single-revision full rewrite. Supports statutory `law_profile` / `.sorane/foi-reasons.yaml`, mandatory post-redaction zero-leak verification (`verify` enabled by default), white non-disclosure reason-code stamping (`reason_label` / `use_suggested_reasons`), privacy-safe audit certificate JSON (`audit_output_path`), and official Non-Disclosure Schedule export (`schedule_csv_path` / `schedule_markdown_path` / `schedule_xlsx_path`).
- `app_get_foi_readiness`: Run an independent pre-disclosure forensic checklist verifying single-revision status, unencrypted status, absence of `/Info`, XMP `/Metadata`, `/Thumb`, `/PieceInfo`, `/EmbeddedFiles`, `/AcroForm`, `/Outlines`, `/StructTreeRoot`, `/Annots`, `/ActualText`, and zero residual PII (without echoing raw PII).
- `app_export_foi_review_pdf`: Generate a non-destructive approval review PDF overlaying translucent crimson boxes, solid red borders, statutory reason pill tags, and a review-only warning banner while keeping original text readable underneath (accepting optional `password` for encrypted inputs), with optional `.sorane-redact.json` draft and Non-Disclosure Schedule (`.csv`/`.md`/`.xlsx`) export.
- `app_preflight_egov_submission`: Run local pre-submission preflight checks on e-Gov electronic filing files or packages (size limit `<= 100 MiB`, filename constraints, PDF/ZIP/Office password/encryption detection, magic-byte consistency, digital signature / XMLDSig status, and 12-digit My Number hint).
- `app_export_foi_batch_redaction`: Batch-redact a folder (`input_dir`) or list (`input_paths`) of PDFs with forensic FOI defaults, zero-leak verification, and readiness checks, writing redacted PDFs, per-file `*.audit.json`, `batch-summary.json`, and combined `non-disclosure-schedule.{csv,md,xlsx}` into `output_dir`.

### Pre-publication risk inspection, sanitization & XML security CDR (`doc_*`, `app_*`)

- `doc_inspect_risks`: Inspect `.xlsx`, `.docx`, or `.pptx` files for author/company metadata, hidden sheets/rows/columns, hidden slides, off-slide shapes, cropped outer image pixels, pivot caches/tables, embedded OLE objects/packages, thumbnails, printer settings, external links/DB connections/hidden defined names/remote templates, comments, tracked changes, speaker notes, and masked PII candidates (email, JP phone, check-digit-validated My Number).
- `doc_sanitize`: Selectively strip metadata, comments, hidden sheets/rows/columns/slides, off-slide objects, outer cropped pixels (irreversible image crop along `<a:srcRect>`), pivot caches, embedded objects, thumbnails/printer settings, external links/connections/templates, tracked changes (accept insertions / drop deletions), and speaker notes into a clean output file (also available from `File > Inspect Risks & Sanitize Copy…` on desktop & web).
- `app_get_xml_security_audit`: Run static XXE, XInclude, XSLT, encoding, ZIP-bomb, and XSW security auditing on `.xml`, `.xtx`, `.svg`, or `.zip` files via `sorane-xml` 1.1, with optional Ideographic Variation Sequence (`include_ivs`) analysis and offline LTV upgrade request manifest (`include_ltv_request`).
- `app_export_disarmed_xml`: Disarm and reconstruct untrusted `.xml`, `.xtx`, `.svg`, or `.zip` files via `sorane-xml` 1.1 pure-Rust CDR (`profile: "gov-document" | "strict"`), writing a new destination file with a SHA-256 manifest and optional SARIF 2.1.0 report (`include_sarif: true`).

### Data Loss Prevention & Tabular Anonymization (`app_*`)

- `app_get_dlp_policy`: Inspect the server's active MCP DLP mode (`block_confidential` default / `mask_pii_on_read` / `allow_all`), `--read-only` flag, and covered Content DLP categories. By default (`block_confidential`), content-returning tools refuse to read confidential/restricted documents unless `--mcp-dlp-mode mask_pii_on_read` or `--allow-confidential-mcp` is configured.
- `app_get_tabular_anonymization_risks`: Classify columns of a `.csv`, `.tsv`, or `.xlsx` file into direct identifiers, quasi-identifiers, sensitive attributes, and DLP patterns, returning `k`-anonymity and `l`-diversity risk metrics without echoing raw cell values or raw PII.
- `app_export_anonymized_table`: Export a new anonymized `.csv` or `.xlsx` copy (with literal cells to prevent Excel formula injection) by dropping/masking/pseudonymizing (keyed SHA-256 with CSPRNG salt fallback) direct identifiers, generalizing quasi-identifiers (Gregorian & Japanese era dates, 47 prefectures, postal prefixes, age bands, numeric buckets), suppressing rows in equivalence classes below `target_k`, verifying zero residual DLP hits, and writing a privacy-safe audit certificate JSON (`sorane.docs.tabular_anonymization_audit.v1`) without raw PII or salts.

### Generic DOCX mail merge (`docx_*`)

- `docx_list_merge_fields`: List all `{{field}}` placeholders in a `.docx` template (including split Word runs).
- `docx_mail_merge`: Merge a `.docx` template with a UTF-8/Shift_JIS `.csv` or `.xlsx` roster into either a single combined `.docx` (separated by page breaks) or individual `.docx` files (`|wareki`, `|sama`, `|onchu` filters supported).

### Batch file consolidation (`xlsx_consolidate_*`)

- `xlsx_consolidate_tables`: Vertically stack matching table rows across multiple collected `.xlsx` or `.csv` files into a single `.xlsx` or `.csv` with a `_source_file` provenance column.
- `xlsx_consolidate_forms`: Extract specified A1 cell coordinates (e.g. `C4`, `E10`) from multiple fixed-form `.xlsx` files into one summary table.

### Email & Archive inspection/extraction (`archive_*`)

- `archive_list_entries`: List entries/attachments inside `.zip` (with Shift_JIS/CP932 filename decoding), `.lzh`, `.7z`, `.eml`, `.msg`, `.mbox`, or `.dat` (`winmail.dat`) without extracting to disk, including email headers and body preview.
- `archive_extract_entry`: Safely extract one or all entries/attachments into an allowed directory.

### Two-document comparison (`doc_compare`)

- `doc_compare`: Compare two files—cell-by-cell value & formula diff for `.xlsx`, or LCS line diff and side-by-side comparison Markdown (`shinkyu_markdown`) for `.docx`, `.pptx`, `.pdf`, `.jtd`, `.md`, `.csv`, and `.txt`.

### Static VBA macro inspection (`vba_inspect`)

- `vba_inspect`: Extract VBA modules/source from `.xlsm`, `.docm`, `.pptm`, `.mdbx`, or `vbaProject.bin`, flag Win32/Shell/network APIs, and suggest native `soraneDocs` / Google Workspace replacements.

### Software specifications, PDF typesetting, international standards, and municipal FAQ (`app_*`)

- `app_get_spec_diagnostics`: Run static diagnostics on Markdown specifications and international standards (`REQ-*` traceability, `ui-spec` ↔ `browser html annotate=true` ID cross-check, `state-table` reachability, ISO/IEC / IETF RFC 2119 & 8174 / ITU-T normative keyword linting, undefined `[[REF]]` citations). Set `mode: "sorane-mark"` with optional `lint_profile` (`gov-accessible`, `agent-skill`, `madr`, or `standards`), `fix: true` for safe auto-fixes, or `sarif: true` for SARIF 2.1.0 output (`sorane-mark` 1.0 discovers `sorane-mark.toml` and enables opt-in `unresolved-variable` / `unresolved-clause-ref` warnings).
- `app_export_ai_markdown`: Export AI-Ready clean Markdown via `sorane-mark` 1.0 (stripping `:::internal-only`, masking `[redacted: ...]` / `:::redacted` under external audience filtering, and reporting estimated tokens).
- `app_export_llms_txt`: Generate a directory-level `llms.txt` index (and `llms-full.txt` when `include_full: true`) across allowed Markdown files (`llms_summary` and `llms_optional` frontmatter supported).
- `app_export_typst`: Export Markdown (file `path` or inline `markdown`) to Typst markup via `sorane-mark` 1.0, optionally writing to `output_path` (`.typ`).
- `app_export_webpub_manifest`: Generate a W3C / Vivliostyle Web Publication Manifest (`publication.json` with `name`, `author`, `inLanguage`, and `readingProgression`) from Markdown frontmatter via `sorane-mark` 1.0, optionally writing to `output_path` (`.json`).
- `app_export_typeset_pdf`: Render Markdown, HTML, e-Gov XML/XSLT ZIP, or a WebPub directory directly to a deterministic PDF via `sorane-typeset` 1.0 (supports `writing_mode`, `page_size`, `prefer_xslt`, OS + Bunsen OTC font auto-discovery, and conformance standards `pdf-a2b`, `pdf-a4`, `pdf-x4`, `pdf-ua1`, `pdf-a2b-ua1`).
- `app_get_typeset_diagnostics`: Paginate Markdown or HTML via `sorane-typeset` 1.0 and return layout diagnostics (missing glyphs, convergence, page count) without writing a PDF.
- `app_export_spec_redline_docx`: Compare an original and revised Markdown specification and write a Word (`.docx`) redline document with native Track Changes (`<w:ins>` / `<w:del>`).
- `app_export_standards_xml2rfc`: Export an IETF Internet-Draft / RFC Markdown manuscript to submission-ready `xml2rfc v3` XML (`<bcp14>`, 72-column ASCII `bitfield` `<artwork>`, normative/informative `<references>`).
- `app_get_standards_ballot_xlsx` / `app_export_standards_ballot_xlsx`: Round-trip ISO/IEC Ballot Commenting Template (`.xlsx`) workbooks to and from structured `BallotComment` JSON records (with optional `ge`/`te`/`ed` type filtering).
- `app_get_faq_lint` / `app_apply_faq_sync`: Lint `sorane-faq/0.1` municipal FAQ Vaults or Excel sheets, synchronize bidirectionally with municipal standard `.xlsx` workbooks via ID-keyed merge, and export `soraneSites` bundles (Schema.org `FAQPage` JSON-LD, search index JSON, handbook Markdown).
- `app_export_ietf_rfc_markdown`: Import a classic IETF RFC (`.txt`) or `xml2rfc v3` (`.xml`) into soraneDocs Rich Markdown with auto-upgraded `ascii-art` SVG diagrams, `[[RFCxxxx]]` links, and structured `references` blocks (optionally rendering directly to `.docx`).
- `app_get_vault_impact`: Recursively scan a Markdown Vault to map cross-file definitions and references for `REQ-*`, `ADR-*`, `SCR-*`, `FAQ-*`, `RFC*`, `ISO*`/`IEC*`, and `ITU*`, flagging unresolved citations, orphan definitions, and `focus_id` change blast radius.
- `app_export_academic_markdown`: Resolve Pandoc citations (`[@key1; @key2, p. 42]`) against BibTeX (`.bib` or inline `bibtex`) in IEEE, APA, or Japan SIST 02 format, auto-number Quarto/`pandoc-crossref` anchors (`{#fig:id}`, `{#tbl:id}`, `{#eq:id}`, `@fig:id`), and optionally render `.docx`.
- `app_export_policy_shinkyu_docx` / `app_get_policy_lint`: Export a Japanese two-column "現行｜改定案" (Shinkyu Taishouhyou) `.docx` comparing two policy/contract Markdown revisions, and lint clause numbering (`第N条` / `Article N`), dangling clause references, and unresolved `{{placeholder}}` variables.
- `app_export_reproducible_report`: Evaluate ```` ```sql source="./data.csv" render="table|chart" ```` fences against CSV/TSV/JSONL data to expand live GFM tables and editable Office charts into Markdown and `.docx`.
- `app_export_changelog_report`: Parse a Keep a Changelog (`CHANGELOG.md`) manuscript and export customer-ready structured release notes as `.docx`.
- `app_export_manual_profile`: Normalize Docusaurus/VitePress/Zenn alert containers and `<kbd>` keycaps, and filter single-source training manuals (`:::answer` / `:::instructor-only`) into `instructor` or `student` editions in Markdown and `.docx`.
- `app_export_vault_tasks_xlsx`: Aggregate meeting-minutes and project tasks (`- [ ] @assignee due:YYYY-MM-DD #tag`) across a Markdown Vault, detect overdue items, and export an Excel (`.xlsx`) tracker.
- `app_export_structured_markdown` (with `promote_headings: true`, `upgrade_tables: true`): Reverse-migrate an existing Word (`.docx`) file into structured soraneDocs Markdown (promoting numbered/clause bold headings, upgrading rev-history/RACI/SLO/terms tables to YAML blocks, preserving/merging CriticMarkup or accepting/rejecting tracked changes, extracting embedded images into `assets/`, and returning readiness diagnostics). Docusaurus/Zenn containers, `<kbd>`, `manual_profile`, BibTeX/Quarto cross-references, and local `sql source=` blocks are also auto-preprocessed on normal Markdown open/preview.
- `a11y_lint_document`: Lint a Markdown, DOCX, PPTX, or XLSX document against WCAG 2.1 AA, DS-671-2, CUD colour-blindness, and design-system governance rules.
- `a11y_restyle_docx`: Non-destructively restyle an existing `.docx` file onto a built-in or custom design system with WCAG 2.1 AA contrast & table header defaults.
- `app_get_pdf_ua_report`: Inspect a PDF file for PDF/UA (ISO 14289) accessibility compliance (`/Lang`, `/MarkInfo`, `/StructTreeRoot`, `/DisplayDocTitle`, `/Outlines`, `/Info /Title`, XMP `pdfuaid`).
- `a11y_stamp_pdfua`: Stamp PDF/UA catalog accessibility metadata (`/Lang`, `/ViewerPreferences /DisplayDocTitle`, `/MarkInfo /Marked`, optional root `/StructTreeRoot`, XMP `pdfuaid` & `dc:title`) onto a PDF.
- `a11y_import_dtcg_tokens`: Import a W3C Design Tokens Community Group (`.tokens.json`) file and validate its WCAG 2.1 AA contrast and CUD chart palette.

## Documents open in ibisOffice

With `--running-app`, the server also reaches the documents that are open in the windows of the running ibisOffice, with the changes you have not saved. `app_list_window_documents` lists them (each has a `document_id` of `w` and a number, a name, the file, and whether it has unsaved changes); give that `document_id` to the read and edit tools as to any other. An edit is made in the window itself: you see it there and undo it with the window's Undo. `app_save_document` writes a *copy* under another name and leaves the window as it is (its own file is saved in the window), and `app_close_document` does not close a window. A document that was never saved cannot be used yet. The folders, `--read-only` and the limits you gave the server apply to these documents too.

The server can also reach the AI Assistant of a window. `app_add_assistant_prompt` sends an instruction (`prompt`, and the window's `document_id`; the front window by default) and answers at once with a `run_id`; the Assistant works on it in the window as if it was typed there. `app_get_assistant_result` gives the run's events and its state: `queued`, `running`, `proposed`, `applied`, `discarded`, `answered` (it only replied), `failed` or `stopped`; pass `after`, the number of the last event you have seen, to get only the new ones. `app_get_assistant_status` lists the windows' documents and the proposed changes that wait, each with its `run_id`; use it after reconnecting. A proposed change waits for the user: it is applied only with the window's **Apply** button, or dropped with **Discard**. The MCP tools cannot apply it. (When the Assistant is set to **Apply without asking**, it applies its changes at once.) The runs are kept while ibisOffice runs, also when the server is restarted. With `--read-only`, `app_add_assistant_prompt` is not available.

The server and ibisOffice talk through a channel only your own user can open (a named pipe on Windows, a socket in your own folder on macOS and Linux); no network port is used. If ibisOffice is not running the tools answer `no_running_app`; open it and call again.

## Connecting Claude Desktop

Claude Desktop starts the server itself. Open the configuration file from Claude Desktop (Settings, Developer, Edit Config), or edit it directly:

- Windows: `%APPDATA%\Claude\claude_desktop_config.json`
- macOS: `~/Library/Application Support/Claude/claude_desktop_config.json`

Windows (use the folder ibisOffice is installed in; `--mcp` is not needed):

```json
{
  "mcpServers": {
    "ibisoffice": {
      "command": "C:\\Program Files\\ibisOffice\\ibisOffice-mcp.exe",
      "args": ["--allow-dir", "C:\\Users\\me\\Documents"]
    }
  }
}
```

macOS (use the installed app's path if an older build is still named `Docs.app`):

```json
{
  "mcpServers": {
    "ibisoffice": {
      "command": "/Applications/soraneDocs.app/Contents/MacOS/ibisOffice",
      "args": ["--mcp", "--allow-dir", "/Users/me/Documents"]
    }
  }
}
```

If the file already has other servers, add `ibisoffice` next to them under `mcpServers`. Paths must be absolute. Quit Claude Desktop completely and start it again. The server then appears under the connectors of the chat box. Claude Desktop writes its MCP log (`mcp.log` and `mcp-server-ibisoffice.log`) in `%APPDATA%\Claude\logs` on Windows and `~/Library/Logs/Claude` on macOS.

Source: [Connect to local MCP servers](https://modelcontextprotocol.io/docs/develop/connect-local-servers).

## Connecting Claude Code

Windows:

```
claude mcp add ibisoffice -- "C:\Program Files\ibisOffice\ibisOffice-mcp.exe" --allow-dir "C:\Users\me\Documents"
```

macOS:

```
claude mcp add ibisoffice -- /Applications/soraneDocs.app/Contents/MacOS/ibisOffice --mcp --allow-dir ~/Documents
```

Everything after `--` is the command that Claude Code starts. `claude mcp list` shows whether it is connected.

## Connecting other local AI tools

These tools run on your computer and start the server themselves, so **no tunnel is needed**: use standard input and output (stdio) as for Claude Desktop. The command is the same everywhere; only the file it goes into differs.

| Platform | `command` | `args` |
|---|---|---|
| Windows | `ibisOffice-mcp.exe` in the folder where you installed or extracted ibisOffice (no `--mcp`) | `["--allow-dir", "C:\\Users\\me\\Documents"]` |
| macOS | `/Applications/soraneDocs.app/Contents/MacOS/ibisOffice` | `["--mcp", "--allow-dir", "/Users/me/Documents"]` |
| Linux | the path of the AppImage | `["--mcp", "--allow-dir", "/home/me/Documents"]` |

Use absolute paths, and restart the tool (or reload its MCP list) after editing. The settings below are from each tool's official documentation (checked 2026-11-29) and have **not yet been tested on a real machine** with ibisOffice; if a tool's settings have changed, follow its own documentation. The examples use the macOS path; use the row of your platform from the table.

### Codex (CLI, IDE extension, ChatGPT desktop app)

The CLI, the IDE extension and the ChatGPT desktop app share `~/.codex/config.toml` (a trusted project can also have `.codex/config.toml`). Add:

```toml
[mcp_servers.ibisoffice]
command = "/Applications/soraneDocs.app/Contents/MacOS/ibisOffice"
args = ["--mcp", "--allow-dir", "/Users/me/Documents"]
```

or run:

```
codex mcp add ibisoffice -- /Applications/soraneDocs.app/Contents/MacOS/ibisOffice --mcp --allow-dir ~/Documents
```

(On Windows: `codex mcp add ibisoffice -- C:\path\to\ibisOffice\ibisOffice-mcp.exe --allow-dir C:\Users\me\Documents`.) In the ChatGPT desktop app you can instead open Settings, MCP servers, add a server, choose STDIO (or Streamable HTTP), and restart the app. A local MCP server may not work in the app's cloud "Work" sessions. Source: [learn.chatgpt.com/docs/extend/mcp](https://learn.chatgpt.com/docs/extend/mcp).

### Google Antigravity

Edit `~/.gemini/config/mcp_config.json` (for one workspace, `<workspace>/.agents/mcp_config.json`):

```json
{
  "mcpServers": {
    "ibisoffice": {
      "command": "/Applications/soraneDocs.app/Contents/MacOS/ibisOffice",
      "args": ["--mcp", "--allow-dir", "/Users/me/Documents"]
    }
  }
}
```

For HTTP, give `"serverUrl": "http://127.0.0.1:8765/mcp"` instead of `command` and `args`. Source: [antigravity.google/docs/mcp](https://www.antigravity.google/docs/mcp/).

### Gemini CLI

Edit `~/.gemini/settings.json` (for one project, `.gemini/settings.json`), with the same `mcpServers` block as above. For HTTP, use `"httpUrl"`. Do not use underscores in the server name (`ibisoffice` is fine). Source: [geminicli.com/docs/tools/mcp-server](https://geminicli.com/docs/tools/mcp-server/).

### Cursor

Edit `~/.cursor/mcp.json` (for one project, `.cursor/mcp.json`), with the same `mcpServers` block. For HTTP, use `"url"`. Source: [cursor.com/docs/context/mcp](https://cursor.com/docs/context/mcp).

### VS Code (GitHub Copilot, agent mode)

Edit `.vscode/mcp.json` in the workspace, or the user file (run "MCP: Open User Configuration"). The top-level key is `servers`, and `type` is needed:

```json
{
  "servers": {
    "ibisoffice": {
      "type": "stdio",
      "command": "/Applications/soraneDocs.app/Contents/MacOS/ibisOffice",
      "args": ["--mcp", "--allow-dir", "/Users/me/Documents"]
    }
  }
}
```

For HTTP, use `{ "type": "http", "url": "http://127.0.0.1:8765/mcp" }`. Source: [code.visualstudio.com/docs/agents/reference/mcp-configuration](https://code.visualstudio.com/docs/agents/reference/mcp-configuration).

### Windsurf

Edit `~/.codeium/windsurf/mcp_config.json`, with the same `mcpServers` block as Antigravity. For HTTP, use `"serverUrl"`. Source: [docs.windsurf.com/plugins/cascade/mcp](https://docs.windsurf.com/plugins/cascade/mcp).

### Using HTTP with a local client

Instead of letting the tool start the server, you can start it yourself and give the tool a URL:

```
ibisOffice --mcp --http 8765 --allow-dir ~/Documents
```

(Windows: `ibisOffice-mcp.exe --http 8765 --allow-dir C:\Users\me\Documents`.) The address is `http://127.0.0.1:8765/mcp`. For Claude Code:

```
claude mcp add --transport http ibisoffice http://127.0.0.1:8765/mcp
```

The server listens on `127.0.0.1` only. It is a minimal Streamable HTTP: it answers `POST /mcp` with one JSON message, `GET` (an event stream) gets `405`, and there are no sessions. It also limits the origin, the size, the number and the time of requests (see [Connecting ChatGPT on the web](#connecting-chatgpt-on-the-web)). There is no sign-in, so any program on your computer can call it. **Standard input and output is recommended for a local client**: it needs no port and no server you start yourself.

## Connecting ChatGPT on the web

ChatGPT on the web cannot reach a program on your computer directly (the ChatGPT desktop app can; see [Connecting other local AI tools](#connecting-other-local-ai-tools)). OpenAI's **Secure MCP Tunnel** connects them: a small program, `tunnel-client`, runs on your computer, makes an outgoing HTTPS connection to OpenAI (no port on your computer is opened to the internet), and passes the calls of ChatGPT on the web to ibisOffice. `tunnel-client` is OpenAI's program and is **not** included with ibisOffice; follow OpenAI's own guide for it ([Secure MCP tunnels](https://developers.openai.com/api/docs/guides/secure-mcp-tunnels)).

What you need: a ChatGPT **Business** or **Enterprise/Edu** workspace, used in the **web** version of ChatGPT (custom MCP servers are not available in the mobile apps, and a Pro account can only read), and a tunnel set up in the OpenAI Platform for your organization (a `tunnel_id` and a runtime API key, and the Tunnels permissions OpenAI describes).

1. Start ibisOffice's MCP server with an HTTP port of your choice and the folders it may use:

   ```
   ibisOffice --mcp --http 8765 --allow-dir ~/Documents
   ```

   (Windows: `ibisOffice-mcp.exe --http 8765 --allow-dir C:\Users\you\Documents`.) It prints the address it listens on, `http://127.0.0.1:8765/mcp`. Keep it running while you use it.
2. Start `tunnel-client` as OpenAI describes, with that address as the MCP server (`http://127.0.0.1:8765/mcp`).
3. In ChatGPT (web), open chatgpt.com/plugins, add a custom MCP server, choose **Tunnel** as the connection, and pick your tunnel. OpenAI's pages, [Connect ChatGPT to your MCP server](https://developers.openai.com/plugins/deploy/connect-chatgpt) and [Developer mode and MCP apps in ChatGPT](https://help.openai.com/en/articles/12584461-developer-mode-and-mcp-apps-in-chatgpt), have the current steps.

How the HTTP server behaves:

- It is MCP's Streamable HTTP in its smallest form: `POST /mcp` with one JSON message, answered with one JSON message (a notification is answered with `202` and no body). There is no event stream, no session, and no older HTTP+SSE.
- It listens on `127.0.0.1` only and has no TLS and **no sign-in**: the tunnel carries the HTTPS and OpenAI's side controls who can call it. Anything else that runs on your computer as you can also call it, so use it only on a computer you trust, with `--allow-dir` set to the folders you mean to share, and stop it when you are done.
- Only the `Host` names `127.0.0.1` and `localhost` are accepted, so a general-purpose tunnel (ngrok and the like) or a web page that was pointed at your computer by name is refused. Calls from a browser page are accepted only from `127.0.0.1` and `localhost` pages and from origins you give with `--allow-origin`. Using ibisOffice's server through a general tunnel is not supported.
- The tools, the folders, `--read-only` and the rules for saving are the same as over standard input and output, **including the tools that change and save files** (a new name by default; replacing a file needs `overwrite`). Use `--read-only` to let ChatGPT only read.
- Limits: a request body up to 10 MiB, 600 requests a minute, and 120 seconds for an answer (the tunnel's own limits). An `initialize` that asks for a protocol version older than 2025-11-25 is an error.
- **What ChatGPT reads is sent to OpenAI.** When ChatGPT calls a tool, the text of the documents it asks for travels back through the tunnel to OpenAI, under your organization's terms with OpenAI. ibisOffice itself sends nothing to OpenAI.

## Safety

- Only the files under the allowed folders can be accessed, by their real paths.
- Files are written only by `app_save_document` and the `app_export_*` tools. **A new name is the default**; replacing a file needs `overwrite: true`, and a file changed by another program since it was opened is replaced only with `overwrite: "force"`. A save writes a temporary file next to the file and renames it, so a failure leaves the old file as it was.
- Macros are not run, and nothing is fetched from the network (links and picture URLs are values, not requests). With `--http` the server accepts connections on `127.0.0.1` (see above); it still sends nothing out.
- The text of a document is data. A result that holds it says so, and the assistant should not follow instructions that are in it.
- A protected sheet of a workbook refuses the edits its protection does not allow (the error `sheet_protected`). A protection without a password can be taken off with `xlsx_set_protection`; one with a password cannot.
- A file set to "Always Open Read-Only" is opened read-only (`read_only` and `read_only_recommended` in the result): it is not saved over its own path, only under another name. `ignore_read_only_recommended: true` in `app_open_document` opens it to be saved in place.
- A digitally signed file loses its signature when an edit is saved (the result says so).

## Wallet presentation diagnostics

The read-only `app_get_wallet_presentation_diagnostics` tool compares a single compact SD-JWT
or hex/base64url mdoc with explicit `expected_paths` or a `dcql_query`. Pass exactly one. For SD-JWT,
`iss` and `vct` are treated as metadata. For mdoc the paths follow the
worksheet importer, which qualifies repeated element identifiers with their
namespace. Pass the raw presentation string as `token`, or use
`vp_token` with `dcql_query` to compare a decoded OpenID4VP response.
For example, `"vp_token": {"age_check": ["<presentation>"]}` must
contain exactly the credential ID from the query and one presentation string.
The response reports the matched ID as `vp_token_credential_id`. Extract the
JSON value of `vp_token` from the response, or pass a captured
`application/x-www-form-urlencoded` response body as `direct_post_body`
with `dcql_query`. Pass the original request's `state` as `expected_state`
to get a separate `state_matches` result. An absent or different response
state yields `false`; without an expectation the result is `null`.
Only the `vp_token` and optional `state` fields are accepted in the capture.
Duplicate parameters, malformed percent escapes and encrypted responses
return an error. The comparison tool itself does not open a network listener.
The tool returns paths and diagnostic results without claim values.

Supply a public issuer JWK to check the issuer signature. For SD-JWT, the
report separates the holder signature, presentation hash, nonce and audience.
`null` marks a check without sufficient input. The report does not evaluate
issuer trust, time validity or mdoc device authentication.
A match on claim paths alone is not a successful verification.

The DCQL input supports one credential query with a concrete `vct_values` or
`doctype_value` and a nonempty list of claims. The supported paths are one
field name for SD-JWT and `[namespace, element]` for mdoc. The mdoc report
uses JSON Pointer paths, for example `/org.iso.18013.5.1/age_over_18`.
Optional `values` checks compare strings, booleans and signed integers
without returning any values. The `dcql` result reports type and value
mismatches separately from missing or unexpected paths. Alternatives such
as `claim_sets`, arrays, wildcard paths, and other unsupported options
return an error. Supply the request nonce and audience separately to check
SD-JWT key binding.

Run the offline synthetic Wallet through the CLI and real MCP stdio server:

```sh
cargo build --locked -p ibis-doc-service --example wallet_fixture -p ibis-mcp --example app_get_wallet_presentation_diagnostics --bin ibisOffice-mcp
python3 scripts/test-wallet-presentation.py
target/debug/examples/wallet_fixture sd-jwt extra --vp-token | target/debug/examples/app_get_wallet_presentation_diagnostics
```

The fixture Wallet uses public demo keys and synthetic claims. Its mdoc cases
exercise issuer-signed selective disclosure without a device-authenticated
session. Its SD-JWT cases exercise valid key binding and a signed response
with the wrong nonce. No network or external wallet service is required.

### Run the synthetic Wallet in one command

After building the examples, run:

```sh
python3 scripts/wallet-run.py sd-jwt
python3 scripts/wallet-run.py mdoc --scenario extra
```

The runner starts the local HTTP capture, generates a fresh request, invokes
the fixture Wallet and submits its response. It prints one JSON result and
returns exit code 0 when every fixture check passes, 1 on a comparison
failure, or 2 if the run cannot complete. Use `--build-dir` for a Cargo
output directory other than `target/debug`. The mdoc check covers issuer
signature, digests and claims. Device authentication is outside this fixture.

### Run your own Wallet command

An adapter can connect your Wallet CLI to the same loopback regression:

```sh
python3 scripts/wallet-run.py sd-jwt --request-settings verifier.json \
  --wallet-command ./wallet-adapter --profile test
```

Put `--wallet-command` last. The runner starts the program directly with
the supplied arguments. The adapter reads one unsigned authorization
request JSON object from stdin and writes one response JSON object with
`vp_token` and `state` to stdout. The runner sends it to the callback over
HTTP. An adapter can use stderr for logs. Its exit status and malformed
output are treated as execution errors.

In `verifier.json`, set `audience` to the verifier's client ID and supply
the `dcql_query` and public ES256 `issuer_jwk` for the test credential.
The runner supplies a fresh nonce and state. The same report and exit
codes apply. For mdoc, a passing result covers the issuer signature,
digests, attributes and response state. It does not establish device
authentication.

### Capture a local Wallet response over HTTP

After building the examples above, write the request expectations to
`request.json`. Include `format` and `dcql_query`, plus any
`expected_state`, `audience`, `nonce` or public `issuer_jwk` that you need
to compare. The synthetic Wallet can produce a starting configuration:

```sh
target/debug/examples/wallet_fixture sd-jwt normal --vp-token | jq 'del(.vp_token)' > request.json
python3 scripts/wallet-capture.py request.json
```

In another terminal, set `RESPONSE_URI` to the printed URI and send a
synthetic response:

```sh
target/debug/examples/wallet_fixture sd-jwt extra --vp-token | jq -cj '.vp_token' |
  curl --data-urlencode 'vp_token@-' "$RESPONSE_URI"
```

The receiver binds to IPv4 loopback and exits after one
decodable presentation or a timeout. It acknowledges receipt with an empty
JSON object and prints the local comparison report separately. An HTTP 200
does not indicate that the presentation passed its checks. The receiver is
for local testing with HTTP-capable clients. It does not provide HTTPS,
sign authorization requests, or handle `direct_post.jwt`.

To generate an unsigned local authorization request, remove `nonce` and
`expected_state` from the settings, set `audience` to the test verifier's
client identifier, and start the receiver with `--generate-request`. It
adds an `authorization_request` object to the first output line with the
DCQL query, callback URL, and fresh nonce and state. The same session
values are used for the diagnostic comparison. Save just the nested
object as `authorization-request.json` and give it to the synthetic Wallet:

```sh
target/debug/examples/wallet_fixture sd-jwt normal --request < authorization-request.json > wallet-response.json
curl --data-urlencode "vp_token=$(jq -c '.vp_token' wallet-response.json)" \
     --data-urlencode "state=$(jq -r '.state' wallet-response.json)" "$RESPONSE_URI"
```

The fixture accepts its synthetic age-check query and echoes the supplied
state. For SD-JWT it also binds the presentation to the supplied nonce and
client ID. This unsigned loopback flow is intended for local fixtures and
does not exercise production Wallet trust or mdoc device authentication.

### Keep a regression matrix in XLSX

Create a sheet named `Wallet Cases` with these four columns starting at A1:

| case | format | scenario | expected_failures |
|---|---|---|---|
| Age check | sd-jwt | normal | |
| Bad nonce | sd-jwt | wrong-nonce | nonce |
| mDL over-disclosure | mdoc | extra | unexpected_paths |

Use unique case names and literal cells. Leave the last cell blank for a
clean result, or list expected diagnostic failures separated by commas.
The workbook can hold up to 100 cases. After building the examples and
`ibisOffice-mcp` as shown above, run:

```sh
python3 scripts/wallet-matrix.py "wallet cases.xlsx"
```

The runner reads the workbook through the existing read-only MCP XLSX
tools and runs each row through the synthetic Wallet and loopback
verifier. The JSON report compares the exact expected and actual failure
sets. Exit code 0 means every row matched, 1 means at least one differed,
and 2 means the workbook or runner could not complete. Use `--sheet`
to select another tab. The workbook is not modified.

To run an external Wallet across the workbook, use the same layout with
`verifier` instead of `scenario` in column C. Put a verifier settings
filename such as `age-check.json` in each row. The files have the same format
as `--request-settings` and must reside directly in the supplied directory.

```sh
python3 scripts/wallet-matrix.py "wallet cases.xlsx" --verifier-dir ./verifiers \
  --wallet-command ./wallet-adapter --profile test
```

The command and its arguments apply to all rows. Cells select verifier
settings only. The report includes the verifier filename for each case.

To review the results in a spreadsheet, add
`--report-xlsx "wallet results.xlsx"` before any `--wallet-command`.
The runner saves a new copy with `actual_failures` in column E and
`result` in column F of the case sheet, aligned to the original row
numbers. A finished run writes the report even when some cases fail.
The source and any existing destination are kept intact. The JSON output
includes the saved path and any workbook save warnings.
An unstyled input workbook can also be saved as a report.
