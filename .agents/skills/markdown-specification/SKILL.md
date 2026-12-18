---
name: markdown-specification
description: Author and review software specifications, architecture/UI design documents, international standards (ISO/IEC, IETF, ITU-T), and municipal FAQ datasets in soraneDocs Markdown. Use for requirements, API/gRPC/GraphQL/AsyncAPI contracts, state machines, ASCII-art diagrams, design decisions, acceptance scenarios, DOCX/redline/xml2rfc handoff, and automated spec diagnostics.
---

# Authoring specifications with soraneDocs

Use [the Markdown block guide](../../../assets/help/ja/markdown-blocks.md) to choose notation by reader task. Read the matching section of the [Markdown reference](../../../docs/markdown-reference-ja.md) for syntax, examples, format limits, and source preservation. Read [Markdown and YAML I/O](../../../docs/markdown-yaml-spec-ja.md) when an output format or round-trip requirement matters.

## 1. Core authoring principles

1. Put scope, vocabulary, constraints, rationale, and stable requirement IDs (`REQ-001`, etc.) in the document. Record unresolved points separately from agreed requirements.
2. Choose a fence that matches the source of truth:
   - **API & schema contracts**: `openapi`, `json-schema`, `api`, `protobuf` / `proto`, `graphql`, `asyncapi`.
   - **Behavior, rules & verification**: `state-table` (validated for reachability and unknown target states), `gherkin`, `dmn` / `decision-table`, `test-vectors`, `bpmn-yaml`.
   - **Architecture & diagrams**: `arch` / `c4` (YAML declarative with 5-CSP `aws:` / `azure:` / `gcp:` / `oci:` / `sakura:` icons and `boundary` / `region` / `cidr` / `account` zone metadata), `tree`, `mermaid`, `ascii-art` / `aasvg` / `ditaa` / `rfc-diagram` (pure-Rust SVG renderer), `regex preview` (`regexp` railroad SVG), and `arazzo preview layout=diagram|svg` (API workflow diagram SVG).
   - **Governance, compliance, cloud, AI & legal specs (soraneMark 0.5.0)**: `rev-history`, `adr`, `roadmap`, `raci`, `slo` / `openslo preview`, `stride`, `incident`, `finding` / `vuln`, `fw-rule`, `iam-matrix`, `oscal preview`, `csaf preview` (`csaf-vex`), `slsa preview` (`in-toto`), `akoma-ntoso preview` (`akn`), `csvw preview`, `json-ld preview`, `arazzo preview`, `cloudevents preview`, `a2a-card preview` (`agent-card`), `mcp-tools preview` (`mcp`), `aibom preview` (`ml-bom`), `amendment` (`law-diff`), and `k8s preview` (`kubernetes`).
3. **Separate visual UI mockups from item specifications**:
   - Put interactive/visual HTML mockups in ```` ```browser html annotate=true ```` with `data-spec-id="F-01"` attributes to auto-overlay red callout pins.
   - Put the structured field contract (labels, types, lengths, validations, API bindings, `req: REQ-*`) in ```` ```ui-spec ````.
   - Cross-check both 1:1 with `app_get_spec_diagnostics`.
4. Keep standalone specifications authoritative when they are already maintained separately. For supported local `src=` previews, use paths inside the Markdown folder and leave the fence body empty. Use inline content when the design must preview in the Web editor (`https://docs.sorane.dev`). Use `traceability` with explicit ADR heading IDs and Gherkin tags when a requirement needs verified references.

## 2. International standards (ISO/IEC, IETF, ITU-T) & municipal FAQ datasets

- **International standards** (`standard_body: ISO | IEC | IETF | ITU-T` in YAML frontmatter):
  - Use `terms` (ISO 10241-1), `references` / `normative-refs` with `[[RFC9052]]` / `[[ISO27001]]` auto-linked citations, `bitfield` (renders as SVG in DOCX and 72-column ASCII `<artwork>` in `xml2rfc v3`), `itu-header`, `iana`, and `conformance` / `ics` / `pics`.
  - See `docs/samples/standards-vault/` for complete ISO WD, IETF Internet-Draft, and ITU-T SG17 Contribution examples.
- **Municipal FAQ datasets (`schema: sorane-faq/0.1`)**:
  - Maintain one FAQ per Markdown file (see `docs/samples/municipal-faq-vault/`) for Git review, Excel bidirectional sync, and `soraneSites` Schema.org `FAQPage` JSON-LD publishing.

## 3. Verification, handoff & MCP tools

Run the built-in MCP tools (via `ibis-mcp` or the AI Assistant) before handing off documents:

- **`app_get_spec_diagnostics`**: Run static checks (`mode: "all" | "spec" | "standards" | "sorane-mark"`) for `REQ-*` traceability, `ui-spec` ↔ `browser html` ID parity, `state-table` reachability, SDO normative keywords (ISO/IEC, IETF BCP 14 / RFC 2119 & 8174, ITU-T), undefined `[[REF]]` citations, and `sorane-mark` 0.5.0 domain `lint_profile` (`gov-accessible`, `agent-skill`, `madr`) with optional `fix: true` auto-fix and `sarif: true` SARIF 2.1.0 output. Aim for 0 diagnostics.
- **`app_export_ai_markdown` / `app_export_llms_txt`**: Export AI-Ready clean Markdown (with external audience filtering and token estimate) or directory-level `llms.txt` / `llms-full.txt` manifests.
- **`app_export_spec_redline_docx`**: Generate a Word (`.docx`) redline with native Track Changes (`<w:ins>` / `<w:del>`) comparing an older and revised Markdown specification.
- **`app_export_standards_xml2rfc`**: Export an IETF draft Markdown manuscript directly to submission-ready `xml2rfc v3` XML.
- **`app_get_standards_ballot_xlsx` / `app_export_standards_ballot_xlsx`**: Round-trip ISO/IEC Ballot Commenting Template `.xlsx` files to/from structured JSON.
- **`app_get_faq_lint` / `app_apply_faq_sync`**: Lint `sorane-faq/0.1` Vaults, sync bidirectionally with municipal standard `.xlsx`, or export `soraneSites` JSON-LD / search JSON / handbook Markdown bundles.
- **`app_export_ietf_rfc_markdown`**: Import existing IETF RFC `.txt` or `xml2rfc v3` `.xml` documents into soraneDocs Markdown with auto-upgraded `ascii-art` SVG diagrams (and optional one-step `.docx` rendering).
- **`app_get_vault_impact`**: Run Vault-wide cross-file impact analysis across `REQ-*`, `ADR-*`, `SCR-*`, `FAQ-*`, and standard citations (`[[RFC*]]`, `[[ISO*]]`, `[[ITU*]]`) to inspect change blast radius, unresolved citations, and orphan definitions.
- **`app_export_academic_markdown`**: Resolve Pandoc citations (`[@key1; @key2, p. 42]`) against BibTeX (`.bib`) in IEEE, APA, or Japan SIST 02 format, auto-number Quarto/`pandoc-crossref` anchors (`{#fig:id}`, `{#tbl:id}`, `{#eq:id}`), and optionally export `.docx`.
- **`app_export_policy_shinkyu_docx` / `app_get_policy_lint`**: Export Japanese two-column "現行｜改定案" (Shinkyu Taishouhyou) `.docx` tables and lint clause numbering (`第N条` / `Article N`), clause references, and unresolved `{{placeholder}}` variables.
- **`app_export_reproducible_report`**: Evaluate ```` ```sql source="./data.csv" render="table|chart" ```` fences against CSV/TSV/JSONL data to generate live GFM tables and editable Office charts in `.docx`.
- **`app_export_changelog_report` / `app_export_manual_profile` / `app_export_vault_tasks_xlsx`**: Export Keep a Changelog release notes to `.docx`, normalize Docusaurus/VitePress/Zenn containers & `<kbd>` keycaps with `instructor`/`student` profiles, and aggregate Vault meeting-minutes action items into an `.xlsx` tracker.
- **`app_export_docx_structured_markdown`**: Reverse-migrate legacy `.docx` specs or policies into structured soraneDocs Markdown (heading promotion, `rev-history`/`raci`/`slo`/`terms` YAML upgrade, CriticMarkup handling, image extraction to `assets/`). Note that OSS containers, `<kbd>`, `manual_profile`, inline BibTeX/Quarto crossrefs, and local `sql source=` blocks also render automatically when opening `.md` in soraneDocs.

Open the manuscript in Split view to verify labels, tables, and diagrams. For DOCX or PPTX handoff, reopen the exported document and verify previews.

For slide-specific layout, audience pacing, or PPTX presentation effects, use the [markdown-presentation workflow](../markdown-presentation/SKILL.md).
