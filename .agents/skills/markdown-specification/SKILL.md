---
name: markdown-specification
description: Author and review software specifications and design documents in soraneDocs Markdown. Use for requirements, API and data contracts, design decisions, acceptance scenarios, process and architecture diagrams, and DOCX handoff.
---

# Authoring specifications with soraneDocs

Use [the Markdown block guide](../../../assets/help/ja/markdown-blocks.md) to choose notation by reader task. Read the matching section of the [Markdown reference](../../../docs/markdown-reference-ja.md) for syntax, examples, format limits, and source preservation. Read [Markdown and YAML I/O](../../../docs/markdown-yaml-spec-ja.md) when an output format or round-trip requirement matters.

1. Put scope, vocabulary, constraints, rationale, and stable requirement IDs in the document. Record unresolved points separately from agreed requirements.
2. Choose a fence that matches the source of truth. Use `openapi` and `json-schema` for contracts, `bpmn-yaml` for process, `gherkin` for acceptance scenarios, and `dmn` or `decision-table` for decision rules. Use the guide's model and diagram choices where a schema or architecture already exists.
3. Keep standalone specifications authoritative when they are already maintained separately. For supported local `src=` previews, use paths inside the Markdown folder and leave the fence body empty. Use inline content when the design must preview in the Web editor. Use `traceability` with explicit ADR heading IDs and Gherkin tags when a requirement needs verified references.
4. Open the manuscript in Split view and verify the expected labels, rows, or relationships. For a DOCX or PPTX handoff, reopen the exported document and check the relevant previews. Export back to Markdown when the recipient needs reusable source. Contract and rule previews do not run an API, migration, acceptance test, or decision engine.

For slide-specific layout, audience pacing, or PPTX presentation effects, use the [markdown-presentation workflow](../markdown-presentation/SKILL.md).
