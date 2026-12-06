---
name: markdown-presentation
description: Create high-impact, visually polished presentation decks in Markdown using soraneDocs / ibisOffice's full-stack automatic slide layout engine. Use when authoring slides with Mermaid, PlantUML, native charts, LaTeX math (OMML), callout cards, code blocks, proportional tables, auto-cards, themes, or Japanese vertical slides without hand-computing EMU coordinates.
---

# Authoring Presentations with soraneDocs Auto-Layout

soraneDocs (Powered by ibisOffice) compiles plain, readable Markdown directly into **native, editable PowerPoint (`.pptx`) shapes** with a CJK-aware automatic layout engine. You do not need to hand-calculate `<!-- pptx-shape:{"frame":[...]} -->` coordinates—write clean semantic Markdown and let the layout engine arrange, style, and fit every slide.

## Core Principles

1. **Describe structure, not coordinates.** Never emit raw `pptx-shape` EMU frames when authoring new decks. Express hierarchy with headings, lists, callouts, tables, math, and diagrams.
2. **One message per slide.** Keep body text concise (3–5 bullets or 2–4 cards). The engine automatically tightens spacing and scales fonts (`TextAutofit::Shrink`) to prevent overflow, but concise slides always look sharper.
3. **Use native ibisOffice full-stack elements** that are painful to build by hand in PowerPoint: Mermaid/PlantUML diagrams, native OMML LaTeX equations, styled Callout cards, syntax-labeled code boxes, proportional tables, and Japanese vertical writing.

## Frontmatter Configuration

Start the deck with YAML frontmatter:

```yaml
---
marp: true
x-ibis-format: presentation
theme: modern          # modern (default) | dark | editorial | minimal
size: 16:9             # 16:9 | 4:3
paginate: true
_paginate: skip        # hide page number on the cover slide
header: "Project / Organization"
footer: "Confidential — 2026"
transition: fade 350ms # fade | push | wipe
---
```

You can also point to an organization's design tokens with `design_system: <name>` instead of `theme:`.

## How Automatic Layout Selection Works

Separate slides with `---`. For each slide, the engine inspects the semantic blocks and automatically picks the best layout:

| Pattern | Trigger (zero extra syntax) | Rendered Result |
| :--- | :--- | :--- |
| **Cover** | Slide 1 with `# Title` + up to 3 short lines (≤ 140 chars) | Centered title, primary accent bar, muted subtitle/metadata |
| **Section Divider** | Slide 2+ with `# Title` only, or `# Title` + 1–2 short lead lines | Centered large section heading + accent bar |
| **Auto-Cards (2–4 cols)** | 2–4 consecutive `### Subheading` + body/list sections (no visuals) | Equal-width **rounded cards** (`RoundRect` + top accent bar + subtle shadow) side by side |
| **Top Lead + Wide Visual** | Short lead text (1–2 lines) + wide diagram (`flowchart LR`, `sequenceDiagram`, PlantUML), 4+ col table, or line/bar chart | Full-width lead text on top, full-width visual below |
| **Visual Grid** | 2–4 diagrams/charts/tables (with no text or short lead only) | 2-column, 3-column, or 2×2 grid |
| **Adaptive Split** | Body text + diagram/table/chart | Dynamic left/right split (42:58 to 54:46 based on text density & visual aspect ratio) |
| **Smart Vertical Stack** | Mixed prose, lists, Callouts, code boxes, quotes, display math | Natural height-estimated vertical flow with balanced gaps and autofit |

## Full-Stack Native Building Blocks

### 1. Auto-Cards for Comparisons, Pillars, and Steps
Simply list 2 to 4 `###` subsections under the slide `#` title:

```markdown
# 3つの設計原則

### 1. 構造で語る
- 座標計算をゼロにする
- Markdown の見出しがそのままカード化

### 2. ネイティブ変換
- Mermaid・PlantUML・数式が編集可能
- PowerPoint へそのまま書き出し

### 3. はみ出し防止
- 日本語幅を考慮した折り返し推定
- 段階的オートフィットで安全に収める
```

### 2. Mermaid & PlantUML Diagrams
Wide diagrams (`flowchart LR`, `sequenceDiagram`, PlantUML) automatically expand to full width when paired with a 1-line lead takeaway:

````markdown
# アーキテクチャ全体像

Markdown 原稿からネイティブ PowerPoint モデルへ一気通貫で変換します。

```mermaid
flowchart LR
  MD[Markdown] --> AST[Semantic Blocks]
  AST --> Engine[Auto-Layout Engine]
  Engine --> PPTX[Editable PPTX]
```
````

Mermaid `pie` and `xychart-beta` fences compile into **native editable PowerPoint charts**.

### 3. Native LaTeX Math (OMML)
Both inline (`$E = mc^2$`) and display (`$$ ... $$`) equations compile into native PowerPoint OMML formulas—editable inside PowerPoint without rasterization:

```markdown
# 最適化モデル

目的関数 $J(\theta)$ を最小化する更新則:

$$
\theta_{t+1} = \theta_t - \eta \nabla_\theta J(\theta_t)
$$
```

### 4. Callout Cards & Code Boxes
GitHub / Obsidian callouts (`NOTE`, `TIP`, `IMPORTANT`, `WARNING`, `CAUTION`, or custom `x-ibis-blocks`) render as rounded cards with a colored left accent bar. Fenced code blocks render in a rounded monospace box with a language badge:

````markdown
# 実装のポイント

> [!IMPORTANT] 座標の手計算は不要
> ブロックの意味を保つだけで、余白・折り返し・カード装飾が自動適用されます。

```rust
let opened = open_markdown_presentation(markdown_bytes)?;
```
````

### 5. Smart Proportional Tables
GFM tables automatically size columns proportionally to content width (so short ID/status columns stay compact while description columns get room), apply themed header fills and zebra striping, and scale cell typography for dense tables.

### 6. Japanese Vertical Writing (`vertical`)
Add `<!-- _layout: vertical -->` on a slide to render native East Asian vertical text (`TextBody.vertical = true`), ideal for Japanese quotes, statutory excerpts, or editorial openings.

## Opt-In Layout & Style Overrides

Override automatic detection on a single slide (`_`) or from that slide onward (no `_`):

- `<!-- _layout: cover | section | cards | columns | split | visual-left | visual-top | grid | center | vertical -->`
- `<!-- _class: lead | invert | cards | columns | vertical -->`
- `<!-- _backgroundColor: #0F172A -->` / `<!-- _color: #F8FAFC -->`
- `<!-- _header: "..." -->` / `<!-- _footer: "..." -->` / `<!-- _paginate: false | skip | hold -->`
- `<!-- _transition: fade 400ms -->` (`fade`, `push`, `wipe`)
- Speaker notes: plain HTML comments (`<!-- ここは発表者ノートに入ります -->`)

## Quality Checklist Before Finishing

1. **Rhythm & variety:** Alternate between text/card slides, diagram/chart slides, and section dividers so consecutive slides do not share the same visual silhouette.
2. **Card symmetry:** Keep Auto-Card slides to 2–4 `###` sections with roughly balanced bullet counts (2–4 items each).
3. **Diagram readability:** Keep Mermaid/PlantUML nodes concise (short labels, 4–7 nodes per diagram). Use `flowchart LR` for wide horizontal slides.
4. **Verify output:** Open in soraneDocs **Split** mode (`Source | Split | Visual`) or export with `ibisOffice --export pptx` / `--export png` to visually inspect margins, contrast, and diagram proportions.
