---
name: markdown-presentation
description: Create high-impact, visually polished presentation decks in Markdown using soraneDocs / ibisOffice's full-stack automatic slide layout engine. Use when authoring slides with Mermaid, PlantUML, native charts, LaTeX math (OMML), callout cards, syntax-highlighted code blocks, proportional tables, KPI cards, timelines, Before/After comparisons, auto-cards, progressive animations, auto-morph, themes, or Japanese vertical slides without hand-computing EMU coordinates.
---

# Authoring Presentations with soraneDocs Auto-Layout

soraneDocs (Powered by ibisOffice) compiles plain, readable Markdown directly into **native, editable PowerPoint (`.pptx`) shapes** with a CJK-aware automatic layout engine. You do not need to hand-calculate `<!-- pptx-shape:{"frame":[...]} -->` coordinates—write clean semantic Markdown and let the layout engine arrange, style, and fit every slide.

## Core Principles

1. **Describe structure, not coordinates.** Never emit raw `pptx-shape` EMU frames when authoring new decks. Express hierarchy with headings, lists, callouts, tables, math, and diagrams.
2. **One message per slide.** Keep body text concise (3–5 bullets or 2–4 cards). The engine automatically tightens spacing and scales fonts (`TextAutofit::Shrink`) to prevent overflow, but concise slides always look sharper.
3. **Use native ibisOffice full-stack elements** that are painful to build by hand in PowerPoint: Mermaid/PlantUML diagrams, native OMML LaTeX equations, KPI cards, arrow-connected timelines, Before/After comparisons, syntax-highlighted editable code boxes, Callout cards, proportional tables, progressive animations, auto-morph, and Japanese vertical writing.

## Frontmatter & Built-In Design Systems

Start the deck with YAML frontmatter. Both `theme:` and `design_system:` accept any built-in design system preset (and automatically populate OOXML theme colors for charts and PowerPoint's theme picker):

```yaml
---
marp: true
x-ibis-format: presentation
theme: dads            # or design_system: dads
size: 16:9             # 16:9 | 4:3
paginate: true
_paginate: skip        # hide page number on the cover slide
header: "Project / Organization"
footer: "Confidential — 2026"
transition: fade 350ms # fade | push | wipe | morph
---
```

| Preset (`theme:` / `design_system:`) | Inspiration / Best For |
| :--- | :--- |
| `dads` (`digital-agency`) | **Digital Agency Design System (DADS v2.1.0)** — civic blue `#0017C1`, Noto Sans JP, crisp accessible hierarchy |
| `gov-uk` (`govuk`) | **GOV.UK Design System** — ultra-high-contrast civic standard (`#0B0C0C` / `#1D70B8` / `#00703C`) |
| `uswds` | **U.S. Web Design System** — deep navy `#162E51`, blue `#005EA2`, red accent `#D83933` |
| `carbon` | **IBM Carbon Design System** — enterprise blue `#0F62FE`, charcoal `#161616`, teal `#007D79` |
| `material` (`m3`) | **Material Design 3** — tonal purple `#6750A4` on warm surface `#FEF7FF` |
| `nord` | **Nord** — arctic dark slate `#2E3440` with frost `#88C0D0` & aurora `#A3BE8C` |
| `academic` | **Academic / Research** — Beamer-inspired burgundy `#7C1D2A` & navy on warm ivory |
| `modern` / `dark` / `editorial` / `minimal` | General-purpose contemporary light, dark, editorial, and minimal palettes |

When an explicit `theme:` / `design_system:` is set without a solid `backgroundColor`, covers and section dividers automatically receive a subtle linear gradient backdrop. Dark slides (`dark`, `nord`, `_class: invert`) automatically place a light rounded backing card behind Mermaid/PlantUML SVGs so diagrams stay sharp.

### Background & Split Images
- `![bg](image.png)` — full-bleed background image with an automatic translucent dark scrim and white foreground text
- `![bg left](image.png)` / `![bg left:40%](image.png)` / `![bg right:45%](image.png)` — full-height split background on the left or right, with title and content automatically laid out in the remaining space

### AI Layout Diagnostics (`--export ai-json`)
Running `ibisOffice --export ai-json deck.md` (or `export_ai_source`) returns structured `diagnostics` (`font_shrunk`, `dense_table`, `high_text_density`) per slide so AI assistants can spot and fix dense slides before visual inspection.

## How Automatic Layout Selection Works

Separate slides with `---`. For each slide, the engine inspects the semantic blocks and automatically picks the best layout:

| Pattern | Trigger (zero extra syntax) | Rendered Result |
| :--- | :--- | :--- |
| **Cover** | Slide 1 with `# Title` + up to 3 short lines (≤ 140 chars) | Centered title, primary accent bar, muted subtitle, subtle gradient backdrop |
| **Section Divider** | Slide 2+ with `# Title` only, or `# Title` + 1–2 short lead lines | Centered large section heading + accent bar |
| **KPI Cards** | 2–4 `###` sections whose headings are numeric metrics (`98.4%`, `+42%`, `2.6x`, `0ms`) | Dashboard cards with oversized bold accent metric (46pt) + centered subtitle |
| **Before / After Compare** | 2 `###` sections with paired headings (`Before/After`, `従来/強化`, `課題/解決`, `Pros/Cons`) | Dual-tone cards (amber left, primary right) joined by a center arrow |
| **Timeline / Process** | 3–5 `###` sections starting with `Step 1`, `Phase 1`, `Stage 1`, `①`, etc. | Numbered circular badges connected by horizontal arrows above step cards |
| **Auto-Cards (2–4 cols)** | 2–4 consecutive `### Subheading` + body/list sections (no visuals) | Equal-width **rounded cards** (`RoundRect` + top accent bar + subtle shadow) |
| **Top Lead + Wide Visual** | Short lead text (1–2 lines) + wide diagram (`flowchart LR`, `sequenceDiagram`, PlantUML), 4+ col table, or line/bar chart | Full-width lead text on top, full-width visual below |
| **Visual Grid** | 2–4 diagrams/charts/tables (with no text or short lead only) | 2-column, 3-column, or 2×2 grid |
| **Adaptive Split** | Body text + diagram/table/chart | Dynamic left/right split (42:58 to 54:46 based on text density & visual aspect ratio) |
| **Smart Vertical Stack** | Mixed prose, lists, Callouts, code boxes, quotes, display math | Natural height-estimated vertical flow with balanced gaps and autofit |

## Full-Stack Native Building Blocks

### 1. KPI Dashboard Cards
Use numeric `###` headings for metrics—the engine automatically promotes them to oversized KPI cards:

```markdown
# Q4 成果ハイライト

### 98.4%
サービス稼働率

### +42%
処理スループット向上

### 0 ms
手作業レイアウト時間
```

### 2. Before / After Comparisons & Arrow Timelines
Write paired `Before` / `After` (or `課題` / `解決策`) headings for an arrow-bridged comparison, or `Step 1` / `Step 2` / `Step 3` for a numbered horizontal timeline with arrow connectors.

### 3. Mermaid, PlantUML, Graphviz (DOT), D2, Inline SVG, QR Codes & Table-to-Chart
Wide diagrams (`flowchart LR`, `sequenceDiagram`, PlantUML, Graphviz DOT, D2) automatically expand to full width when paired with a 1-line lead takeaway. Mermaid `pie` and `xychart-beta` fences compile into **native editable PowerPoint charts**. Beyond Mermaid/PlantUML:
- ```` ```dot ```` / ```` ```graphviz ```` — pure-Rust Graphviz DOT renderer (`digraph`/`graph`, `rankdir`, `subgraph cluster_*`, `shape`, edge labels/styles)
- ```` ```d2 ```` — pure-Rust D2 architecture diagram renderer (`direction`, nested containers `{ ... }`, `shape: cylinder|diamond|circle`, labeled/chained edges)
- ```` ```svg ```` — embed custom vector SVG diagrams/icons directly (auto-upscaled cleanly, with automatic light backing card on dark slides)
- ```` ```qr ```` / ```` ```qrcode ```` — pure-Rust vector QR code (line 1 = URL/payload, optional line 2 = caption below)
- ```` ```link ```` / ```` ```url ```` — Web link card with domain badge, title, description, URL, and embedded scannable QR code
- ```` ```browser ```` / ```` ```window ```` — macOS-style browser window frame with URL bar, content lines, and QR shortcut
- ```` ```chat ```` — native editable left/right speech bubbles with circular speaker avatar badges (`< Name: msg` / `> Name: msg`)
- ```` ```progress ```` — native editable horizontal progress bars with percentage labels (`Label: 85%`)
- ```` ```csv ```` / ```` ```tsv ```` — directly rendered as a proportional smart table, or combined with `<!-- _chart: ... -->` for an editable native chart
- `<!-- _chart: column "四半期売上" -->` / `bar` / `line` / `pie` — converts a numeric Markdown/CSV table into a native editable OOXML chart

Regular Markdown tables automatically right-align numeric columns and highlight short status cells (`完了` / `OK` green, `進行中` / `WIP` amber, `リスク` / `NG` red). GFM task lists (`- [x]` / `- [ ]`) render with semantic green/muted checkboxes. Blockquotes ending with `— Author` automatically style as magazine pull-quotes with right-aligned attribution.

### 4. Native LaTeX Math (OMML)
Both inline (`$E = mc^2$`) and display (`$$ ... $$`) equations compile into native PowerPoint OMML formulas—editable inside PowerPoint without rasterization.

### 5. Callout Cards, Syntax-Highlighted Code & Unified Diffs
GitHub / Obsidian callouts (`NOTE`, `TIP`, `IMPORTANT`, `WARNING`, `CAUTION`, or custom `x-ibis-blocks`) render as rounded cards with a colored left accent bar. Fenced code blocks (`rust`, `ts`, `js`, `py`, `sql`, `sh`, `yaml`, `markdown`, `diff`/`patch`, etc.) render in a rounded monospace box with a language badge and **native multi-color syntax highlighting** (including red/green `+`/`-` and cyan `@@` diff highlighting, light/dark aware).

### 6. Progressive Animations & Auto-Morph
Add motion with single-line directives:
- `<!-- _animate: bullets -->` — reveal bullet paragraphs one click at a time (native `Fade` entrance)
- `<!-- _animate: cards -->` — reveal each card/step one click at a time
- `<!-- _animate: fade -->` — reveal each content shape on click
- `<!-- _transition: morph 650ms -->` — automatically assigns matching `!!ibis-*` Morph names across consecutive slides so titles, cards, and visuals morph smoothly

### 7. Japanese Vertical Writing (`vertical`)
Add `<!-- _layout: vertical -->` on a slide to render native East Asian vertical text (`TextBody.vertical = true`), ideal for Japanese quotes, statutory excerpts, or editorial openings.

## Opt-In Layout & Style Overrides

Override automatic detection on a single slide (`_`) or from that slide onward (no `_`):

- `<!-- _layout: cover | section | kpi | matrix | layers | funnel | timeline | compare | cards | columns | split | visual-left | visual-top | grid | center | vertical -->`
  - `matrix` (or 4 `###` SWOT headings `強み/弱み/機会/脅威` / `Strengths/Weaknesses/Opportunities/Threats`) creates a color-coded 2×2 quadrant grid
  - `layers` creates full-width horizontal architectural bands stacked top-to-bottom
  - `funnel` creates centered tapered conversion/pyramid bands narrowing from top to bottom
- `<!-- _animate: bullets | cards | fade | none -->`
- `<!-- _chart: column | bar | line | pie ["Title"] -->`
- `<!-- _class: lead | invert | kpi | matrix | layers | funnel | timeline | compare | cards | columns | vertical -->`
- `<!-- _backgroundColor: #0F172A -->` / `<!-- _color: #F8FAFC -->`
- `<!-- _header: "..." -->` / `<!-- _footer: "..." -->` / `<!-- _paginate: false | skip | hold -->`
- `<!-- _transition: fade 400ms | push 500ms | wipe 500ms | morph 650ms -->`
- Speaker notes: plain HTML comments (`<!-- ここは発表者ノートに入ります -->`)

## Quality Checklist Before Finishing

1. **Rhythm & variety:** Alternate between KPI/card slides, 2×2 matrix/layers, timelines/comparisons, diagram/chart slides, and section dividers so consecutive slides do not share the same visual silhouette.
2. **Card symmetry:** Keep Auto-Card / KPI slides to 2–4 `###` sections (Timeline/Layers to 3–5, Matrix to 4) with balanced bullet counts.
3. **Diagram readability:** Keep Mermaid/PlantUML nodes concise (4–7 nodes per diagram). Use `flowchart LR` for wide horizontal slides.
4. **Verify output:** Run `--export ai-json` to check `diagnostics` (`out_of_bounds`, `shape_overlap`, `text_overflow`, `font_shrunk`, `dense_table`, `high_text_density`), and open in soraneDocs **Split** mode (`Source | Split | Visual`) or export with `--export pptx` / `--export png` to visually inspect margins, contrast, and diagram proportions.
