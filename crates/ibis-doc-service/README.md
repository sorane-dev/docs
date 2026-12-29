# ibis-doc-service

Headless document service and shared tool catalog (`catalog.rs`) powering both `ibis-mcp` and the Desktop AI Assistant.

## Tool Modules (`src/tools_*.rs`)

- **Core OOXML & App**: `tools_app.rs`, `tools_docx*.rs`, `tools_xlsx*.rs`, `tools_pptx*.rs`
- **Extraction, Comparison, Mail Merge & Archives**: `tools_extract.rs` (`app_get_document_markdown`, `app_export_office_file`, `app_get_document_structure`), `tools_diff.rs`, `tools_mail_merge.rs`, `tools_consolidate.rs`, `tools_archive.rs`
- **Markdown Specs, Typesetting & Vault Ontology**: `tools_spec.rs` (`sorane-mark` 1.1 & `sorane-typeset` 1.2), `tools_ontology.rs` (Live Base & Dynamic Ontology)
- **PDF, FOI Redaction, Sanitization, XML CDR, Anonymization & Accessibility**: `tools_pdf.rs`, `tools_pdf_redaction.rs`, `tools_sanitize.rs` (including `sorane-xml` 1.2 audit & CDR disarm), `tools_sanitization_*.rs`, `tools_anonymize.rs`, `tools_a11y.rs`, `tools_accessibility.rs`, `tools_transparency.rs`
- **BI, SQLite, VBA, CBOM & Reconcile**: `tools_xlsx_sql.rs`, `tools_query_reports.rs`, `tools_prefill.rs`, `tools_reconcile.rs`, `tools_pivot.rs`, `tools_chart.rs`, `tools_vba.rs` (OOXML & `.mdbx`), `tools_cbom.rs`, `tools_secops.rs`
- **Binding IR, Building Confirmation & Delivery/Wallet**: `tools_binding.rs`, `tools_building.rs`, `tools_delivery.rs`, `tools_wallet.rs`

## Testing

```bash
cargo test -p ibis-doc-service --lib
```

## Related Docs

- [MCP Guide (EN)](../../docs/mcp.md) / [MCP ガイド (JA)](../../docs/mcp-ja.md)
- [Developer Guide](../../docs/developer-guide.md)
