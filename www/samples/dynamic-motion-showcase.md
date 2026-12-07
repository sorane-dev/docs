---
marp: true
design_system: dads
paginate: true
footer: "soraneDocs Dynamic Motion Showcase — https://docs.sorane.dev"
---

# Dynamic Motion Choreography
## PowerPoint が手作業では真似できない動的スライドを、テキスト数行からネイティブ生成

- 純 Rust 衝突回避レイアウト × OOXML 連鎖アニメーション × 自動 Morph 展開
- ブラウザ (`docs.sorane.dev`) のライブ再生にも、書き出し `.pptx` にも 100% 対応

---

# 1. 動的タグクラウド（`wordcloud`）

アルキメデス螺旋で衝突回避配置し、中心の主要ワードから外側へ波紋のように `Zoom` 出現します。

```wordcloud
title: "soraneDocs コアキーワード分布"
stagger_ms: 55
pulse_top: 3
words:
  - { text: "Pure Rust", weight: 100 }
  - { text: "OOXML Native", weight: 90 }
  - { text: "Auto-Morph", weight: 84 }
  - { text: "WASM", weight: 78 }
  - { text: "Markdown", weight: 72 }
  - { text: "Zero-Deps", weight: 66 }
  - { text: "AI Self-Heal", weight: 62 }
  - { text: "OMML Math", weight: 58 }
  - { text: "Mermaid", weight: 52 }
  - { text: "MCP", weight: 48 }
  - { text: "Live Base", weight: 44 }
  - { text: "PDF/A", weight: 40 }
```

---

# 2. 自動 Morph バーチャートレース（`bar-race`）

1 つの YAML ブロックから年次フレームを自動展開し、同一項目に `!!race-*` Morph ID を付与して順位の追い抜きを滑らかにアニメーションします。

```bar-race
title: "開発基盤ランタイム採用比率の推移"
unit: "%"
max_bars: 5
auto_advance_ms: 1400
frames:
  - label: "2022"
    subtitle: "初期クラウドネイティブ期"
    values: { Python: 44, Node.js: 31, Go: 14, Rust: 7, Zig: 4 }
  - label: "2023"
    subtitle: "WASM / Edge 普及期"
    values: { Python: 40, Node.js: 28, Rust: 16, Go: 13, Zig: 5 }
  - label: "2024"
    subtitle: "ローカル AI / ゼロ依存シフト"
    values: { Python: 36, Rust: 27, Node.js: 22, Go: 12, Zig: 6 }
  - label: "2025"
    subtitle: "Rust / WASM 主流化"
    values: { Rust: 41, Python: 33, Node.js: 16, Go: 11, Zig: 7 }
```

---

# 3. 連鎖アニメーション付きグラフ（`animated-chart`）

左から右へ 95ms 刻みで `Wipe(Bottom)` 連鎖再生し、SLA 目標ラインとピーク強調バッジが順に現れます。

```animated-chart
type: bar
title: "月次ドキュメント自動生成スループット"
unit: " docs/s"
highlight: peak
target: 800
target_label: "SLA 目標 800 docs/s"
data:
  - { label: "Jan", value: 320 }
  - { label: "Feb", value: 460 }
  - { label: "Mar", value: 590 }
  - { label: "Apr", value: 740 }
  - { label: "May", value: 920 }
  - { label: "Jun", value: 1180 }
```

---

# 4. 動的ウォーターフォール（`waterfall`）

増減要因を累積ベースラインから緑／赤バーで積み上げ、最終合計まで連鎖アニメで可視化します。

```waterfall
title: "レイテンシ削減の内訳 (ms)"
unit: "ms"
data:
  - { label: "旧基盤", value: 420, kind: "start" }
  - { label: "WASM 化", value: -160, kind: "delta" }
  - { label: "並列展開", value: -110, kind: "delta" }
  - { label: "ゼロコピー", value: -95, kind: "delta" }
  - { label: "キャッシュ", value: -37, kind: "delta" }
  - { label: "現行", value: 18, kind: "total" }
```

---

# 5. 動的パケットフロー（`arch` + `trace:`）

構成図のノード間を、光るパケット粒子が `AnimationLook::Motion` パスで実際に駆け抜けます。

```arch
title: "リクエスト経路のライブトレース"
zones:
  - label: "Edge"
    nodes:
      - { id: client, label: "Browser", icon: "browser" }
      - { id: edge, label: "Cloudflare Workers", icon: "cf:workers" }
  - label: "Core Engine"
    nodes:
      - { id: api, label: "Rust WASM Renderer", icon: "api" }
  - label: "Storage"
    nodes:
      - { id: db, label: "R2 / Vault Store", icon: "db" }
edges:
  - "client -> edge: HTTPS"
  - "edge -> api: RPC"
  - "api -> db: Read/Write"
trace:
  - "client -> edge -> api -> db"
  - { path: ["db", "api", "edge", "client"], color: "#10B981", duration_ms: 480 }
```
