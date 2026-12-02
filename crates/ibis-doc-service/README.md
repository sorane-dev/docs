# ibis-doc-service

Headless document service and shared tool catalog (`catalog.rs`) powering both `ibis-mcp` and the Desktop AI Assistant.

## Tool Modules (`src/tools_*.rs`)

- **Core OOXML & App**: `tools_app.rs`, `tools_docx*.rs`, `tools_xlsx*.rs`, `tools_pptx*.rs`
- **Extraction & Conversion**: `tools_extract.rs` (`app_get_document_markdown`, `app_export_office_file`, `app_get_document_structure`)
- **BI, SQLite & Reconcile**: `tools_sqlite.rs`, `tools_prefill.rs`, `tools_reconcile.rs`, `tools_pivot.rs`, `tools_chart.rs`
- **Binding IR, Building Confirmation & Delivery/Wallet**: `tools_binding.rs`, `tools_building.rs`, `tools_delivery.rs`, `tools_wallet.rs`

## Testing

```bash
cargo test -p ibis-doc-service --lib
```

## Related Docs

- [MCP Guide (EN)](../../docs/mcp.md) / [MCP ガイド (JA)](../../docs/mcp-ja.md)
- [Developer Guide](../../docs/developer-guide.md)
