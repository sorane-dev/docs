---
name: data-quality-and-vc
description: Guide spreadsheet data quality checks (Digital Agency machine-readability, formula audit, SQLite/Turso query reports) and Verifiable Credentials (SD-JWT, ISO 18013-5 mDOC, OID4VP) workflows in soraneDocs.
---

# Data Quality, Analytics & Verifiable Credentials (VC)

1. **Spreadsheet Quality & Machine-Readability**:
   - Always inspect cells (`xlsx_get_cells`) before editing; edits are staged for user review.
   - Use `xlsx_find_machine_readability_issues` and `xlsx_find_data_quality_issues` (and the Review → Digital Agency Machine-Readability Check panel) to detect merged cells, numeric strings, multi-table layouts, and hidden rows/columns.
   - Use `audit_formulas` to find `#REF!`, `#DIV/0!`, `#VALUE!`, `#NAME?`, `#N/A` errors.
   - For external datasets (CSV, Parquet, Arrow IPC, JSONL, SQLite, Access `.mdb`/`.accdb`), inspect schemas first with `app_get_sqlite_dataset_schema` before writing bounded SQL queries.
2. **Verifiable Credentials (SD-JWT / mDOC / OID4VP)**:
   - Use `inspect_vc_bindings`, `apply_vc_template` (`pid`, `mdl`, `employee`, `enrollment`, `completion`), `infer_vc_schema`, `bind_vc_claim`, `issue_vc_preview`, `parse_vc_token`, `prepare_oid4vp_presentation`, and `get_vc_public_keys`.
   - Clearly distinguish mandatory claims (`claim.*`, e.g. `vct`, `iss`) from selective-disclosure claims (`sd.*` with `disclose.*` toggles), and remind users that signing/presentation requires explicit GUI confirmation.
