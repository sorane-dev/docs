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
| Flow, sequence, state, ER | `mermaid`, or existing `plantuml`, `dot`, and `d2` sources |
| Trends and proportions | `chart` or Mermaid `pie`/`xychart`. Editable Office charts depend on the chart type and conversion path |
| UI screens and interaction states | `browser html` with HTML and CSS in the same block |
| Existing illustrations | Markdown images or `svg` |

[Mermaid Diagrams](mermaid-diagrams.md)

## 3. Software specifications

| Content | Fence |
| --- | --- |
| Business process | `bpmn-yaml` or `bpmn` for BPMN 2.0 XML |
| API contract | `openapi operation=submitApplication` |
| Data contract | `json-schema` |
| Acceptance scenarios | `gherkin tag=REQ_014`. Use `# language: ja` for Japanese Gherkin |
| Decision rules | `decision-table` for YAML or `dmn decision=receipt` for DMN XML |
| Requirements, ADRs and tests | `traceability`, with an explicit heading ID in the ADR and a tag in a `.feature` file |
| Tables and relationships | `dbml table=submissions` or `sql-ddl dialect=sqlite table=submissions` |
| C4 architecture views | `structurizr view=IntakeContext` with exported Structurizr workspace JSON |
| Signal timing | `wavedrom` with WaveJSON |

On desktop, an empty fence with `src=api/openapi.yaml` can reference a supported file inside the manuscript folder. Use inline source in the Web editor. Traceability reference checks run on desktop. For a review of one requirement, show its API operation or decision table beside a concrete acceptance scenario and link to the ADR from its traceability row.

## 4. Output formats

- **DOCX specifications.** Use ordinary Markdown. Inspect the layout in Split view, then reopen the DOCX and export it back to Markdown when source recovery matters. Software design fences preserve an SVG preview and the original fence.
- **PPTX review slides.** Set `marp: true` and separate slides with `---`. Narrow a large specification to the operation, decision, or view relevant to each slide. [Marp Slides](marp-slides.md)
- **XLSX data and calculations.** Use Workbook Markdown for tables, sheets, and formulas. [Workbook Markdown Syntax](workbook-markdown.md)
