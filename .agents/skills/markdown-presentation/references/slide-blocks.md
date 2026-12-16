# Blocks for slide decks

## Slide-specific content

### KPI Dashboard Cards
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

### Before / After Comparisons & Arrow Timelines
Write paired `Before` / `After` (or `課題` / `解決策`) headings for an arrow-bridged comparison, or `Step 1` / `Step 2` / `Step 3` for a numbered horizontal timeline with arrow connectors.

## Shared diagrams, tables, and embedded visuals
Wide diagrams (`flowchart LR`, `sequenceDiagram`, PlantUML, Graphviz DOT, D2) automatically expand to full width when paired with a 1-line lead takeaway. Mermaid `pie` and `xychart-beta` fences compile into **native editable PowerPoint charts**. Beyond Mermaid/PlantUML:
- ```` ```chart ```` — YAML-declarative **native editable PowerPoint chart** (`type: column | stacked-column | percent-stacked-column | stacked-bar | percent-stacked-bar | line | area | stacked-area | pie | doughnut | combo | combo-secondary`, per-series `type: bar|line`, `axis: secondary` / `y2: true`, `color`, `colors`, `data_labels`, `label_position`, `legend: bottom|top|left|right|none`, `y_range`, `y2_range`) with optional non-overlapping header/footer annotations (`unit`, `badge`, `trend: up|down|flat`, `note`)
- ```` ```dot ```` / ```` ```graphviz ```` — pure-Rust Graphviz DOT renderer (`digraph`/`graph`, `rankdir`, `subgraph cluster_*`, `shape`, edge labels/styles)
- ```` ```d2 ```` — pure-Rust D2 architecture diagram renderer (`direction`, nested containers `{ ... }`, `shape: cylinder|diamond|circle`, labeled/chained edges)
- ```` ```svg ```` — embed custom vector SVG diagrams/icons directly (auto-upscaled cleanly, with automatic light backing card on dark slides)
- ```` ```qr ```` / ```` ```qrcode ```` — pure-Rust vector QR code (line 1 = URL/payload, optional line 2 = caption below)
- ```` ```link ```` / ```` ```url ```` — Web link card with domain badge, title, description, URL, and embedded scannable QR code
- ```` ```browser ```` / ```` ```window ```` — macOS-style browser window frame with URL bar, content lines, and QR shortcut
- ```` ```arch ```` / ```` ```c4 ```` — YAML-declarative **native editable architecture diagram** (`direction: lr|tb`, `zones`, `nodes`, `edges` supporting `->`, `-->` dashed, `<->`/`<-->` bidirectional, same-zone edges, optional **`trace:`** animated packet-flow orbs flying along `AnimationLook::Motion` paths, and optional **`tour: [ZoneA, ZoneB, ...]`** Prezi-style camera pan & zoom auto-Morph expansion) with pluggable CSP/civic icon taxonomy (`aws:lambda`, `gcp:bigquery`, `azure:functions`, `cf:workers`, `k8s:pod`, built-in `gov:*` SVG pictograms like `gov:agency` / `gov:city` / `gov:card` / `gov:citizen` / `gov:cloud` / `gov:ai` / `gov:data` / `gov:security` / `gov:disaster` / `gov:medical` / `gov:mobility` / `gov:law`, or generic `browser`/`api`/`db`/`queue`/`auth`). Automatically resolves user-mounted official SVG icon packs from `.sorane/icons/<provider>/<service>.svg` (or in-memory SVG maps on WASM/browser via `open_markdown_presentation_with_in_memory_assets`; see [CSP icon pack guide](../../../../docs/csp-icon-packs-ja.md)), falling back to crisp built-in vector pictograms/badges offline.
- ```` ```policy-sheet ```` / ```` ```overview-sheet ```` — YAML-declarative **A4-landscape composite overview sheet** supporting nested `rows`/`cols`/`panels`, `legend_frame`, `arrow_between` + `arrow_label`, `kind: chevron-flow`, `style: dashed | bottleneck`, `icon`, `compare: { before, after, arrow_label }`, and embedded `image` / native `chart` / `arch` sub-containers
- ```` ```era-timeline ```` / ```` ```policy-timeline ```` — progressive multi-era chevron header roadmap (`title`, `eras: [{ period, title, summary, milestones: [{ year, label, detail, highlight }], items }]`, `note`)
- ```` ```annotated-image ```` / ```` ```callout-image ```` — figure with numbered `Ellipse` pins and orthogonal L-shaped leader lines connecting to left/right callout cards (`src`, `caption`, `callouts: [{ number, label, detail, x, y, side }]`)
- ```` ```wordcloud ```` / ```` ```tagcloud ```` — pure-Rust Archimedean-spiral collision-free **dynamic tag cloud** (`Word: weight` or YAML `words:`) with center-outward staggered `Zoom` entrance ripple and top-word `Emphasis::Scale` pulse
- ```` ```bar-race ```` — YAML time-series **multi-slide auto-Morph bar chart race** (`frames: [{ label, values: {...} }]`, optional `unit`, `max_bars`, `auto_advance_ms`); automatically expands 1 block into N slides linked by `morph` transitions and deterministic `!!race-*` Morph names
- ```` ```code-morph ```` — WWDC Magic Move style **code evolution Morph** (`steps: [{ label, code }]`); automatically expands 1 block into N slides where matching lines share deterministic `!!code-*` Morph IDs and glide smoothly while new lines highlight green
- ```` ```animated-chart ```` / ```` ```waterfall ```` — native bar / waterfall chart with per-bar staggered `Wipe(Bottom)` choreography, dashed `target` SLA reference line (`Wipe(Left)`), and `Zoom`-in peak callout badge
- ```` ```sankey ```` — multi-stage **animated flow / Sankey diagram** (`stages`, `flows`) cascading left-to-right via `Wipe(Left)` with automatic conversion `%` badges
- ```` ```quiz ```` — interactive **click-triggered live quiz** (`question`, `options`, `explanation`) wired with native OOXML `AnimationTrigger::OnShapeClick` reveal badges, correct pulse, wrong-option dim, and explanation banner
- ```` ```roadmap ```` / ```` ```gantt ```` — native **roadmap with swimlanes and milestones**. Set `periods` to the column labels and give each lane and item a `label`. Use a 1-based column number for `start`, a column count for `span`, and `milestone: true` to mark an item with ◆. [Example](#roadmap-example)
- ```` ```bitfield ```` / ```` ```packet ```` — YAML-declarative **binary protocol / packet header** diagram (`bits: 32`, `fields: [{ name, bits, color, note }]`) rendered as proportional native shapes with bit ruler
- ```` ```api ```` / ```` ```http ```` — YAML-declarative **API endpoint contract** card (`method`, `path`, `status`, `summary`, `request`, `response`) with color-coded method badge and side-by-side JSON panels
- ```` ```adr ```` — YAML-declarative **Architecture Decision Record** card (`id`, `title`, `status: ACCEPTED|PROPOSED|DEPRECATED`, `context`, `decision`, `options: [{ name, chosen, pros, cons }]`, `consequences`)
- ```` ```incident ```` / ```` ```postmortem ```` — YAML-declarative **incident postmortem** card (`id`, `title`, `severity`, `metrics: [{ label, value }]`, `timeline: [{ time, tag, text }]`, `action`)
- ```` ```tree ```` / ```` ```filetree ```` — **repository / crate directory tree** (`title="..."`, indented or box-drawn paths with right-aligned `# comment` descriptions)
- ```` ```bench ```` — YAML or `Label: 420ms` **benchmark comparison** with proportional horizontal bars and automatic speedup badge (`23.3x faster`)
- ```` ```terminal ```` / ```` ```console ```` — macOS-style dark terminal session window (`title="..."`, optional `animate` / `typewriter` flag for per-line `Wipe(Left)` command + `Fade` output live-demo choreography, green `$ ` prompts, PASS/FAIL coloring)
- `<!-- _agenda -->` / `<!-- _agenda: 2 -->` (or ```` ```agenda ````) — auto-generates a numbered agenda from section headings with optional active-section highlight; YAML frontmatter `vars:` expands `{{vars.key}}` / `{{key}}` consistently across headers, footers, and slide bodies
- ```` ```chat ```` — native editable left/right speech bubbles with circular speaker avatar badges (`< Name: msg` / `> Name: msg`)
- ```` ```progress ```` — native editable horizontal progress bars with percentage labels (`Label: 85%`)
- ```` ```csv ```` / ```` ```tsv ```` — directly rendered as a proportional smart table, or combined with `<!-- _chart: ... -->` for an editable native chart
- `<!-- _chart: column "四半期売上" -->` / `bar` / `line` / `pie` — converts a numeric Markdown/CSV table into a native editable OOXML chart

Regular Markdown tables automatically right-align numeric columns and highlight short status cells (`完了` / `OK` green, `進行中` / `WIP` amber, `リスク` / `NG` red). GFM task lists (`- [x]` / `- [ ]`) render with semantic green/muted checkboxes. Blockquotes ending with `— Author` automatically style as magazine pull-quotes with right-aligned attribution.

### Single-Source Slides & Handouts (`:::notes` / `:::handout`) & Brand YAML
- `:::notes` ... `:::` — exported to native PowerPoint speaker notes (`notesSlide` XML) and automatically stripped from DOCX/PDF handout exports.
- `:::handout` / `:::doc-only` / `:::details` ... `:::` — omitted from PPTX slides to keep decks scannable, while unwrapped and rendered into DOCX/PDF handouts from the exact same Markdown source (with `vars:` expanded).
- `design_system: ./brand.yaml` — point directly to a single-file brand YAML (either full `DesignTokens` YAML or flat shorthand like `primary`, `accent`, `font_heading`, `font_body`, `dark`) in frontmatter; works on both native filesystem and WASM in-memory loaders.

### Roadmap example

```roadmap
periods: [Q1, Q2, Q3, Q4]
lanes:
  - label: Delivery
    items:
      - { label: Pilot, start: 1, span: 2 }
      - { label: Launch, start: 3, milestone: true }
```

### Native LaTeX Math (OMML)
Both inline (`$E = mc^2$`) and display (`$$ ... $$`) equations compile into native PowerPoint OMML formulas—editable inside PowerPoint without rasterization.

### Callout Cards, Focused Code Blocks & Unified Diffs
GitHub / Obsidian callouts (`NOTE`, `TIP`, `IMPORTANT`, `WARNING`, `CAUTION`, or custom `x-ibis-blocks`) render as rounded cards with a colored left accent bar. Fenced code blocks (`rust`, `ts`, `js`, `py`, `sql`, `sh`, `yaml`, `markdown`, `diff`/`patch`, etc.) support optional **`title="path/to/file.rs"` header bars**, **line numbers (`linenos`)**, and **highlighted focus lines (`{3,7-9}`)** with **native multi-color syntax highlighting** (including red/green `+`/`-` and cyan `@@` diff highlighting, light/dark aware).

## Software design previews

Use the [block guide](../../../../assets/help/ja/markdown-blocks.md) to choose BPMN, API contracts, requirements, decisions, data models, or architecture views. These fences create SVG previews and preserve their Markdown source through PPTX. Use `operation=`, `tag=`, `decision=`, `table=`, or `view=` where supported to fit a review item on a slide.

## Presentation-only effects

Add motion with single-line directives:
- `<!-- _animate: bullets -->` — reveal bullet paragraphs one click at a time (native `Fade` entrance)
- `<!-- _animate: cards -->` — reveal each card/step one click at a time
- `<!-- _animate: fade -->` — reveal each content shape on click
- `<!-- _transition: morph 650ms -->` — put this on the first slide of the pair to animate the move to the second. soraneDocs assigns matching `!!ibis-*` Morph names and writes the effect on the second slide in PPTX.

### Japanese Vertical Writing (`vertical`)
Add `<!-- _layout: vertical -->` on a slide to render native East Asian vertical text (`TextBody.vertical = true`), ideal for Japanese quotes, statutory excerpts, or editorial openings.
