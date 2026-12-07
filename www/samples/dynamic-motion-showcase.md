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

---

# 6. コード進化 Morph（`code-morph`）

WWDC Magic Move 風に、共通行が滑らかにスライド移動しながら追加行がハイライト出現します。

```code-morph
title: "src/render.rs"
lang: "rust"
steps:
  - label: "Naive Sync"
    code: |
      pub fn render_deck(md: &str) -> Vec<u8> {
          let slides = parse_markdown(md);
          encode_pptx(&slides)
      }
  - label: "Add Auto-Layout"
    code: |
      pub fn render_deck(md: &str) -> Vec<u8> {
          let slides = parse_markdown(md);
          let layout = auto_layout(&slides, Palette::dads());
          encode_pptx(&layout)
      }
  - label: "Self-Healing Diagnostics"
    code: |
      pub fn render_deck(md: &str) -> Result<Vec<u8>> {
          let slides = parse_markdown(md);
          let layout = auto_layout(&slides, Palette::dads());
          ensure_zero_overlap(&layout)?;
          Ok(encode_pptx(&layout))
      }
```

---

# 7. クリック参加型ライブクイズ（`quiz`）

選択肢カードをクリックすると `OnShapeClick` トリガーで正誤バッジ・解説カードが連動表示されます。

```quiz
question: "soraneDocs の動的スライドが PowerPoint でもそのまま動く理由は？"
explanation: "すべて標準 OOXML（p:timing アニメーション + p14:morph 変形 + OnShapeClick トリガー）へ純 Rust で直接コンパイルするためです。"
options:
  - { label: "A", text: "内部で MP4 動画に書き出しているから" }
  - { label: "B", text: "OOXML ネイティブの Morph とアニメーションへコンパイルしているから", correct: true }
  - { label: "C", text: "HTML と JavaScript を埋め込んでいるから" }
  - { label: "D", text: "外部クラウドサーバで毎フレーム描画しているから" }
```

---

# 8. 動的サンキーフロー（`sankey`）

ステージごとにノードと帯が `Wipe(Left)` で左から右へ流れ込み、転換率％がカスケード表示されます。

```sankey
title: "ドキュメント作成から配布までの転換フロー"
unit: "件"
stages:
  - name: "1. 起案"
    nodes:
      - { id: md, label: "Markdown 執筆", value: 1000 }
  - name: "2. 自動整形"
    nodes:
      - { id: pptx, label: "PPTX 出力", value: 620 }
      - { id: docx, label: "DOCX 配布資料", value: 380 }
  - name: "3. 配布完了"
    nodes:
      - { id: live, label: "docs.sorane.dev 公開", value: 840 }
flows:
  - "md -> pptx: 620"
  - "md -> docx: 380"
  - "pptx -> live: 540"
  - "docx -> live: 300"
```

---

# 9. タイプライター実行ターミナル（`terminal animate`）

ネット接続なしで絶対に失敗しないライブデモ演出。コマンド行は左から `Wipe`、出力行は順に `Fade` 出現します。

```terminal animate title="sorane-cli — build & verify"
$ sorane build dynamic-motion-showcase.md --out deck.pptx
  ✓ Parsed 9 authored slides -> expanded 15 Morph/animated slides
  ✓ Placed 12 wordcloud tags (0 overlaps, 0 out-of-bounds)
  ✓ Compiled 4 bar-race + 3 code-morph transitions (morph 650ms)
$ sorane diagnose deck.pptx --strict
  PASS — 0 geometric warnings across 19 slides (18ms)
```

---

# 10. カメラ・パン＆ズームツアー（`arch` + `tour:`）

1 枚のアーキテクチャ図に対して `tour:` を指定するだけで、全体俯瞰 → 各ゾーンに自動ズームイン＆他ゾーン淡色化を Morph スライド列として展開します。

```arch
title: "soraneDocs 分散レンダリング基盤"
tour: [Edge, Core Engine, Storage]
zones:
  - id: edge
    label: "Edge"
    nodes:
      - { id: browser, label: "Web UI", sub: "docs.sorane.dev", icon: "browser" }
      - { id: worker, label: "Workers Edge", sub: "CDN + Auth", icon: "cf:workers" }
  - id: core
    label: "Core Engine"
    nodes:
      - { id: layout, label: "Auto-Layout", sub: "Morph + Anim", icon: "api" }
      - { id: ooxml, label: "OOXML Writer", sub: "Pure Rust", icon: "k8s:pod" }
  - id: storage
    label: "Storage"
    nodes:
      - { id: vault, label: "GitHub Vault", sub: "Markdown + Base", icon: "db" }
edges:
  - "browser -> worker: HTTPS"
  - "worker -> layout: WASM"
  - "layout -> ooxml: IR"
  - "ooxml -> vault: Commit"
```


