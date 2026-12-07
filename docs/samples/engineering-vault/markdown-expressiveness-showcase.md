---
marp: true
doc_type: deck
status: published
title: Engineering Vault — Markdown Expressiveness Showcase
design_system: ./brand.yaml
paginate: true
vars:
  quarter: "FY2026 Q2"
  portal: "https://docs.sorane.dev"
footer: "{{vars.quarter}} Engineering Vault — {{vars.portal}}"
---

# {{vars.quarter}} Markdown Expressiveness Showcase
## 1 つの Markdown Vault からネイティブ PPTX・動的演出・DOCX 配布資料を一発生成

- `design_system: ./brand.yaml` による 1 ファイルブランド適用
- 技術設計（`arch` / `adr` / `roadmap` / `incident` / `tree`）＋動的演出（`wordcloud` / `bar-race` / `code-morph` / `sankey` / `quiz`）

:::notes
このデッキは Engineering Vault の表現力ショーケースです。同一ファイルから PPTX と配布用 DOCX を生成できます。
:::

:::handout
### 配布資料向け補足（Single-Source Multi-Output）
このブロック（`:::handout`）は PPTX スライド出力では省略され、DOCX/PDF 配布資料出力時にのみ展開されます。`{{vars.quarter}}` 変数も自動で展開されます。
:::

---

# アジェンダ

<!-- _agenda -->

---

# 1. アーキテクチャ構成 & カメラツアー（`arch` + `tour:`）

```arch
title: "soraneDocs Vault 基盤"
tour: [Edge, Core, Storage]
zones:
  - id: edge
    label: "Edge"
    nodes:
      - { id: web, label: "docs.sorane.dev", icon: "browser" }
      - { id: cf, label: "Workers", icon: "cf:workers" }
  - id: core
    label: "Core"
    nodes:
      - { id: rust, label: "ibis-formats", sub: "Pure Rust WASM", icon: "api" }
  - id: storage
    label: "Storage"
    nodes:
      - { id: git, label: "Engineering Vault", sub: "Markdown + Base", icon: "db" }
edges:
  - "web -> cf: HTTPS"
  - "cf -> rust: WASM"
  - "rust -> git: Sync"
trace:
  - "web -> cf -> rust -> git"
```

---

# 2. 動的タグクラウド（`wordcloud`）

```wordcloud
title: "Vault 技術スタック・キーワード"
Pure Rust: 100
OOXML: 88
Auto-Morph: 82
WASM: 76
Live Base: 70
Markdown: 64
MCP: 58
OMML Math: 52
Mermaid: 46
Zero-Deps: 42
```

---

# 3. 四半期ロードマップ（`roadmap`）

```roadmap
title: "FY2026 プラットフォーム計画"
periods: [Q1, Q2, Q3, Q4]
lanes:
  - name: "Slide Engine"
    items:
      - { title: "Auto-Layout + Design System", start: Q1, end: Q2, status: done }
      - { title: "Dynamic Motion + Morph Tour", start: Q2, end: Q3, status: active }
  - name: "Vault & AI"
    items:
      - { title: "Live Base + Surgical MCP", start: Q2, end: Q3, status: active }
      - { title: "Single-Source DOCX/PPTX", start: Q3, end: Q4, status: planned }
milestones:
  - { period: Q2, label: "Dynamic Showcase GA" }
  - { period: Q4, label: "v1.0 Release" }
```

---

# 4. ADR & コード進化（`code-morph`）

```code-morph
title: "vault_review.rs"
lang: "rust"
steps:
  - label: "Load Vault"
    code: |
      let vault = Vault::open("./engineering-vault")?;
      let records = vault.query("status == 'accepted'")?;
  - label: "Render + Diagnose"
    code: |
      let vault = Vault::open("./engineering-vault")?;
      let records = vault.query("status == 'accepted'")?;
      let deck = render_vault_tech_review_deck(&records)?;
      assert!(diagnose_presentation_layout(&deck).is_empty());
```

---

# 5. 連鎖グラフ・サンキー・クイズ・ターミナル

```quiz
question: "この Vault ファイルから配布用 DOCX を出力すると :::handout はどうなる？"
explanation: ":::handout は PPTX スライドでは省略され、DOCX 出力時のみ本文として展開されます（逆に :::notes は DOCX から除去されます）。"
options:
  - { label: "A", text: "PPTX と DOCX の両方から削除される" }
  - { label: "B", text: "PPTX では省略され、DOCX 配布資料にのみ展開される", correct: true }
  - { label: "C", text: "PowerPoint の発表者ノートにだけ入る" }
  - { label: "D", text: "エラーになって書き出せない" }
```
