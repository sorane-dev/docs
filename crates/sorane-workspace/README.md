# sorane-workspace

Obsidian-style multi-pane knowledge workspace and Form Assist shell for **soraneDocs**, built on GPUI.

## Responsibilities

- **Multi-pane Workspace (`workspace.rs`, `quick_switcher.rs`, `command_palette.rs`)**: Split panes, pinned tabs, session persistence, daily notes, Wiki links (`[[...]]`), Tag Browser, Outgoing Links, Outline, and Local Graph (`local_graph.rs`).
- **Live Base View & Dynamic Ontology (`base_view.rs`)**: Zero-lock-in multi-format folder database (`*.base.md` / `.base`), non-destructive `*.meta.md` sidecars, Crosswalk aliases, Entity Resolution, Data Health auditing, and XLSX / JSON-LD export.
- **OKF v0.3 & Git / Vault Integration (`github.rs`, `git_dock.rs`, `office_inspector.rs`)**: Knowledge item indexing, Office Document Inspector, and Git/GitHub Vault sync.
- **Proofreading & Binary Inspection (`proofread.rs`, `binary_panel.rs`)**: Document proofreading and structured binary inspection.
- **Form Assist & Delivery (`form_assist.rs`)**: Integrates `ibis_formats::binding_ir` extracted Vault sources, Verifiable Credential (SD-JWT / mdoc / OID4VP) presentation, and encrypted Delivery thread submission.

## Related Docs

- [Desktop Workspace UI Design](../../docs/design/desktop-workspace-ui.md)
- [Live Base & Dynamic Ontology Design](../../docs/design/live-base-dynamic-ontology.md)
- [Vault × Form Assist × VC Architecture](../../docs/design/vault-form-vc-architecture.md)
- [Developer Guide](../../docs/developer-guide.md)
