# Slide layout and design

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
| `dads` (`digital-agency`) | **Digital Agency Design System (DADS v2.1.0)** — civic blue `#0017C1`, Noto Sans JP, split-band cover, `#F3EEE5` section dividers, editorial chrome, circular agenda, bottom-gradient backcover |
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

## Opt-In Layout & Style Overrides

Override automatic detection on a single slide (`_`) or from that slide onward (no `_`):

- `<!-- _layout: cover | section | backcover | policy-brief | point-rows | profile | mvv | quote-case | policy-clauses | kpi-charts | kpi | matrix | layers | funnel | timeline | compare | cards | columns | split | visual-left | visual-top | grid | center | vertical -->`
  - `backcover` (`end` / `closing`) renders a closing slide with centered organization/title and a bottom gradient accent band (on `dads` or `backcover_style: bottom_gradient`)
  - `policy-brief` (`brief` / `policy`, also auto-selected when `_sidebar` has 2 `###` sections + visual(s)) stacks soft-tinted past and solid-accent future bands on the left with visuals on the right, highlighting bold numeric KPIs (`**10.5万人**`, `**99%**`)
  - `point-rows` (`points`) renders 2–4 horizontal rows of `[Heading Card | ✓ Bullets + ※ Footnotes | Optional Visual + ▲ Caption]`
  - `profile` (`bio`) places a left portrait (or monogram) beside `{漢字|かな}` ruby-parsed name, role, and a 2-column badge grid
  - `mvv` (`mission`) renders a left hero Mission panel beside right stacked Vision/Values blocks
  - `quote-case` (`quote`) pairs an optional photo + oversized `“` quote + attribution with 1–2 bottom reference/case-study cards
  - `policy-clauses` (`clauses`) arranges `##` groups + `###` sub-clauses as solid-header columns, or as Challenge ▶ Measure rows when paired headings match `課題/施策` (`Issue/Measure`)
  - `kpi-charts` (`kpi-chart` / `survey-dashboard` / `chart-cards`) arranges 2–5 `###` columns into bordered dashboard cards with solid header banners, prominent hero KPI readouts, compact charts/visuals, and optional `※` footnotes
  - `matrix` (or 4 `###` SWOT headings `強み/弱み/機会/脅威` / `Strengths/Weaknesses/Opportunities/Threats`) creates a color-coded 2×2 quadrant grid
  - `layers` creates full-width horizontal architectural bands stacked top-to-bottom
  - `funnel` creates centered tapered conversion/pyramid bands narrowing from top to bottom
- `<!-- _sidebar: "Category\nTopic" -->` — adds a full-height left category band in the theme primary color (use `\n` for line breaks) and shifts content, headers, and footers cleanly to the right across any theme
- `<!-- _kicker: "Agenda" -->` — adds a muted subtitle/kicker directly beneath the slide title
- `organization: "Digital Agency"` / `presenter: "..."` / `date: "..."` / `event: "..."` — frontmatter (or `_organization` / `_presenter` / `_date` / `_event` slide overrides) for top-right organization labels and split-band cover metadata (`presenter` falls back to `author`)
- Lead summary bar: on DADS editorial or `_sidebar` slides, a short `>` blockquote immediately below the title (without `— Author` attribution) automatically renders as a compact lead bar with a primary left accent stripe
- `<!-- _animate: bullets | cards | fade | none -->`
- `<!-- _chart: column | stacked-column | percent-stacked-column | bar | stacked-bar | percent-stacked-bar | line | area | stacked-area | pie | doughnut | combo | combo-secondary [labels] ["Title"] -->` — renders a Markdown pipe table as an editable native Office chart (include `labels` for data labels)
- `<!-- _class: lead | invert | kpi | matrix | layers | funnel | timeline | compare | cards | columns | vertical -->`
- `<!-- _backgroundColor: #0F172A -->` / `<!-- _color: #F8FAFC -->`
- `<!-- _header: "..." -->` / `<!-- _footer: "..." -->` / `<!-- _paginate: false | skip | hold -->`
- `<!-- _transition: fade 400ms | push 500ms | wipe 500ms | morph 650ms | none -->` sets the transition from this slide to the next. Subsequent slide boundaries use the global `transition` again unless overridden.
- Speaker notes: plain HTML comments (`<!-- ここは発表者ノートに入ります -->`)
