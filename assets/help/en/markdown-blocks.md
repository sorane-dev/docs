---
type: help
title: Markdown Block Guide
description: Choose Markdown blocks for prose, diagrams, software specifications, and slides
tags: [help, markdown, specification]
help_version: 1
profile: sorane-okf/0.1
---

# Markdown Block Guide

Write scope and rationale in prose. Use tables for comparisons and requirement lists. Use a dedicated fence when you have a structured contract, process, or test scenario. The [Markdown Reference](https://github.com/sorane-dev/docs/blob/sorane/docs/markdown-reference-ja.md) has complete examples and round-trip notes in Japanese.

## 1. Prose and evidence

| Content | Blocks |
| --- | --- |
| Scope, vocabulary, constraints | Headings and lists. Add `{#scope}` to a heading when another section references it |
| Requirements and comparisons | Markdown tables with stable identifiers such as `REQ-014` |
| Review notes and assumptions | `> [!NOTE]`, `> [!IMPORTANT]`, and `> [!WARNING]` callouts |
| Evidence, formulas, and examples | Links, footnotes `[^id]`, citations `{{cite:key}}`, math, language-specific code fences, and `diff` |

[Markdown Basics & Extensions](markdown-basics.md)

## 2. Diagrams and visual reviews

| Content | Blocks |
| --- | --- |
| Flow, sequence, state, ER, regex, API workflow | `mermaid`, `plantuml`, `dot`, `d2`, `ascii-art`, regex railroad `regex preview` (`regexp`), and API flow SVG `arazzo preview layout=diagram\|svg` |
| Trends and proportions | `chart` or Mermaid `pie`/`xychart`. Editable Office charts depend on the chart type and conversion path |
| UI screens and interaction states | `browser html` with HTML and CSS in the same block |
| Existing illustrations & QR | Markdown images, `svg`, or `qr transparent=light` (transparent-background QR SVG: `light\|white\|dark\|black\|none`) |

[Mermaid Diagrams](mermaid-diagrams.md)

## 3. Software specifications

| Content | Fence |
| --- | --- |
| Screen UI & item specs | `browser html annotate=true` (auto-overlays callout pins on `data-spec-id`) paired with `ui-spec` (`screen-spec`) |
| State machines | `state-table` (checked for unreachable/undefined states) |
| Revision log, governance & diffs | `rev-history`, `adr`, `roadmap`, `raci`, `slo`, `openslo preview` (OpenSLO Service/SLI/SLO), `stride`, `incident`, `amendment` (`law-diff`), `k8s preview` |
| API workflows, events & tests | `protobuf` (`proto`), `graphql`, `asyncapi`, `arazzo preview` (OpenAPI Workflow table/diagram), `cloudevents preview`, `test-vectors` |
| AI agents & AI BOM | `a2a-card preview` (`agent-card`), `mcp-tools preview` (`mcp`), `aibom preview` (`ml-bom`, CycloneDX/SPDX 3/Model Card) |
| Security, compliance, legal & open data | `oscal preview`, `csaf preview` (`csaf-vex`), `slsa preview` (`in-toto`), `akoma-ntoso preview` (`akn`), `csvw preview`, `json-ld preview` |
| Protocol & ASCII diagrams | `ascii-art` / `aasvg` / `ditaa` / `rfc-diagram` (Pure-Rust SVG for packet bitfields & boxes) |
| International standards | `terms` (ISO 10241-1), `references`, `itu-header`, `iana`, `conformance` (`standard_body: ISO \| IEC \| IETF \| ITU-T` for SDO linter & `xml2rfc v3`) |
| Business process | `bpmn-yaml` or `bpmn` for BPMN 2.0 XML |
| API contract | `openapi operation=submitApplication` |
| Data contract | `json-schema` |
| Acceptance scenarios | `gherkin tag=REQ_014`. Use `# language: ja` for Japanese Gherkin |
| Decision rules | `decision-table` for YAML or `dmn decision=receipt` for DMN XML |
| Requirements, ADRs and tests | `traceability`, with an explicit heading ID in the ADR and a tag in a `.feature` file |
| Tables and relationships | `dbml table=submissions` or `sql-ddl dialect=sqlite table=submissions` |
| C4 architecture views | `structurizr view=IntakeContext` with exported Structurizr workspace JSON |
| Signal timing | `wavedrom` with WaveJSON |

In the Split editor, typing ```` ``` ```` opens completion for all 184 soraneMark fence languages and attributes, with spec summaries on hover. On desktop, an empty fence with `src=api/openapi.yaml` can reference a supported file inside the manuscript folder. Use inline source in the Web editor (`https://docs.sorane.dev`). Traceability reference checks run on desktop. For a review of one requirement, show its API operation or decision table beside a concrete acceptance scenario and link to the ADR from its traceability row.

## 4. Domain conventions (academic, policy, data reports, OSS, training, migration)

| Domain / Workflow | Syntax & Usage | Activation |
| --- | --- | --- |
| Academic papers & books (Pandoc / Quarto / BibTeX) | ```` ```bibtex ```` fence or `bibliography: refs.bib` + `citation_style: ieee \| apa \| sist02`, citations `[@key1, p. 42]`, anchors `{#fig:id}`, `{#tbl:id}`, `{#eq:id}` ↔ `@fig:id` | **Auto-rendered on open** / `app_export_academic_markdown` |
| Legal policies & contracts | `## 第N条` / `## Article N` clause numbering, reference & `{{var}}` linting; two-column "現行｜改定案" DOCX | `app_get_policy_lint`, `app_export_policy_shinkyu_docx` |
| Reproducible data reports | ```` ```sql source="./monthly.csv" render="table\|chart" chart_type="bar" ```` over CSV/TSV/JSONL | **Auto-rendered when opened from folder** / `app_export_reproducible_report` |
| OSS dialects & Changelogs | Docusaurus/VitePress (`:::info`, `:::tip`, `:::warning`, `:::danger`), Zenn (`:::message`, `:::message alert`), `CHANGELOG.md` → Release Notes DOCX | **Auto-rendered on open** / `app_export_changelog_report` |
| Training manuals & Vault tasks | `<kbd>Ctrl</kbd>+<kbd>S</kbd>`, `:::answer` / `:::instructor-only` + `manual_profile: instructor \| student`, Vault tasks `- [ ] @owner 2026-12-20 #tag` → `.xlsx` | Keycaps/profiles **auto-rendered on open**; tasks via `app_export_vault_tasks_xlsx` |
| Existing Word (`.docx`) migration | Promotes numbered/clause headings, upgrades rev-history/RACI/SLO/terms tables, preserves CriticMarkup, extracts images to `assets/` | `app_export_docx_structured_markdown` |

## 5. Output formats, AI delivery & domain linting

- **DOCX specifications.** Use ordinary Markdown. Inspect the layout in Split view, then reopen the DOCX and export it back to Markdown when source recovery matters. Software design fences, `amendment`, `arazzo`, and `regex preview` preserve native tables or SVG previews alongside the original fence.
- **PPTX review slides.** Set `marp: true` and separate slides with `---`. Narrow a large specification to the operation, decision, or view relevant to each slide. [Marp Slides](marp-slides.md)
- **XLSX data and calculations.** Use Workbook Markdown for tables, sheets, and formulas. [Workbook Markdown Syntax](workbook-markdown.md)
- **AI-Ready Markdown & `llms.txt`.** Configure `llms_summary` / `llms_optional` in YAML frontmatter and export via **File → Export → AI-Ready Markdown** (or CLI `--export ai-md` / `--export llms-txt`, MCP `app_export_ai_markdown` / `app_export_llms_txt`) to strip `:::internal-only` and mask `[redacted: ...]`.
- **Domain Lint Profiles (`lint_profile:`).** Use `gov-accessible` (WCAG accessibility), `agent-skill` (`SKILL.md`), or `madr` in YAML frontmatter for real-time editor diagnostics, auto-fixes, and SARIF 2.1.0 output (`--export md-lint-sarif`).
