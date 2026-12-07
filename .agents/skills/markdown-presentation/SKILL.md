---
name: markdown-presentation
description: Author and validate Marp Markdown decks for soraneDocs, including automatic slide layouts, themes, editable charts and equations, and diagram placement. Use when the deliverable is a slide deck or PPTX.
---

# Authoring presentations with soraneDocs

Start with `marp: true` in YAML frontmatter and separate slides with `---`. Write headings, lists, tables, callouts, and figures so the automatic layout engine can place them. Reserve explicit `pptx-shape` frames for round-trip edits that require a particular position.

## Choose the reference for the task

- **Shared Markdown and type selection.** Use the [block guide](../../../assets/help/ja/markdown-blocks.md) for prose, tables, equations, diagram families, and design fences. For a full software specification use the [markdown-specification workflow](../markdown-specification/SKILL.md).
- **Slide layout and visual design.** Read [Slide layout and design](references/slide-layout.md) for frontmatter, presets, automatic layout triggers, images, and slide-scoped directives.
- **Slide content and effects.** Read [Blocks for slide decks](references/slide-blocks.md) for KPI cards, comparisons, timelines, charts, editable equations, code, animations, and vertical writing.

Keep one review point per slide. PPTX stores native elements for features such as supported charts and equations. Diagram and software-specification fences produce visual previews whose source can be recovered in Markdown.

## Quality Checklist Before Finishing

1. **Rhythm & variety:** Alternate between KPI/card slides, 2×2 matrix/layers, timelines/comparisons, diagram/chart slides, and section dividers so consecutive slides do not share the same visual silhouette.
2. **Card symmetry:** Keep Auto-Card / KPI slides to 2–4 `###` sections (Timeline/Layers to 3–5, Matrix to 4) with balanced bullet counts.
3. **Diagram readability:** Keep Mermaid/PlantUML nodes concise (4–7 nodes per diagram). Use `flowchart LR` for wide horizontal slides.
4. **Verify output:** Run `--export ai-json` to check `diagnostics` (`out_of_bounds`, `shape_overlap`, `text_overflow`, `font_shrunk`, `dense_table`, `high_text_density`), and open in soraneDocs **Split** mode (`Source | Split | Visual`) or export with `--export pptx` / `--export png` to visually inspect margins, contrast, and diagram proportions.
