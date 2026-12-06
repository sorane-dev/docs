---
marp: true
paginate: true
theme: dads
header: "soraneDocs / ibisOffice — Markdown Auto-Layout Walkthrough"
footer: "Powered by ibisOffice Full-Stack Auto-Layout Engine"
---

<!-- _paginate: false -->

# Markdown から、フルスタックなプレゼン資料を自動生成

座標計算はゼロ。Mermaid・D2・DOT・数式・表・ネイティブグラフ・チャット吹き出し・進捗ゲージ・QRコードまで、`theme: dads` 等の1行指定で編集可能な PowerPoint (`.pptx`) に一発変換します。

<!--
このデッキは soraneDocs / ibisOffice の自動レイアウト機能の全体像を 16 枚で紹介するウォークスルーです。
画面上部の Split ビューを開くと、左ペインの Markdown を編集しながら右ペインで即座にスライド反映を確認できます。
-->

---

<!-- _animate: cards -->

# ひと目で成果が伝わる KPI ダッシュボード

### 100%
ネイティブ編集可能な PowerPoint 図形・グラフ・数式

### 7種+
DADS・GOV.UK・USWDS・Carbon 等 1行でテーマ切替

### 0 ms
座標・余白・折り返しの手作業レイアウト時間

---

<!-- _transition: morph 650ms -->

# なぜ「自動レイアウト」なのか？

### 1. AI が迷わない
- 見出しと箇条書きを書くだけ
- 座標や余白の計算が不要
- はみ出しを幾何診断で自動検知

### 2. PowerPoint 超えの表現力
- Mermaid / PlantUML / D2 / DOT
- ネイティブ OMML 数式 & グラフ
- Diff・チャット・進捗バー・QR

### 3. 100% 編集可能 PPTX
- 画像焼き込みに頼らない
- 書き出し後も文字・図形を修正可
- スピーカーノートも完全保持

---

<!-- _transition: morph 650ms -->

# 従来の手作業 vs soraneDocs 自動レイアウト

### 課題（Before）
- テキストボックスの位置・幅を毎回手動調整
- 図表は外部ツールで PNG 化して貼り直し
- テーマ変更のたびに全スライドの配色を修正
- AI 出力の余白崩れや文字はみ出しが目立つ

### 解決策（After）
- 構造から KPI・対比・工程・マトリクスを自動選択
- Mermaid・D2・DOT・CSV からネイティブ図表を一発生成
- `theme: dads` 等の 1 行で配色・書体を一括統一
- 幾何診断（重なり・はみ出し・溢れ）で品質を自動検証

---

# 番号付きタイムラインも `Step 1` から自動生成

### Step 1: 構成を記述
Markdown で見出し・要点・図表・進捗を書くだけ

### Step 2: テーマ選択
`dads` / `carbon` / `nord` 等を 1 行指定

### Step 3: 幾何診断
重なり・はみ出し・密度を自動チェック

### Step 4: PPTX 出力
編集可能な PowerPoint として即配布・発表

---

# SWOT 分析も 2×2 マトリクスへ自動配置

### 強み (S)
- テキストだけで編集可能 PPTX を生成
- WASM 完結・外部バイナリ不要

### 弱み (W)
- 既存スライド資産からの移行コスト

### 機会 (O)
- AI エージェントによる資料生成の急拡大
- 行政・企業のデザインシステム標準化

### 脅威 (T)
- 従来型 WYSIWYG ツールへの強い慣性

---

<!-- _layout: layers -->

# 3層アーキテクチャ（`_layout: layers`）

### プレゼンテーション層
- Markdown / Marp / Split ライブプレビュー・Web テーマ切替

### 自動レイアウト & 幾何診断層
- KPI・対比・工程・SWOT・ファネル・重なり／はみ出し自動検証

### OOXML ネイティブ生成層
- PowerPoint 図形・スマート表・埋め込み Excel グラフ・OMML 数式

---

# 横長フロー図（Mermaid）は自動でワイド配置

短い 1 行リード文と横長図を組み合わせると、自動的に「上リード＋下フルワイド図」へ切り替わります。

```mermaid
flowchart LR
  MD[Markdown 執筆] --> PARSE[構造解析]
  PARSE --> LAYOUT[自動レイアウト]
  LAYOUT --> DIAG[幾何診断]
  DIAG --> PPTX[編集可能 PPTX]
```

---

# D2 構成図・Graphviz DOT も純 Rust でネイティブ描画

```d2
direction: right
user: "利用者 / AI"
app: "soraneDocs (WASM)" {
  editor: "Markdown Split"
  engine: "Auto-Layout Engine"
  editor -> engine: "AST"
}
user -> app.editor: "Markdown"
```

```dot
digraph pipeline {
  rankdir=LR;
  md [label="Markdown", shape=rounded];
  svg [label="Vector SVG", shape=box];
  ooxml [label="PPTX / DOCX", shape=cylinder];
  md -> svg [label="D2 / DOT"];
  svg -> ooxml [label="Embed"];
}
```

---

# 複数ビジュアルは自動でバランス良く並列配置

Mermaid の `pie` や `xychart-beta`、`<!-- _chart: ... -->` 付き表は **PowerPoint で数値編集できるネイティブグラフ** になります。

```mermaid
pie title プレゼン作成時間の内訳
  "構成・ストーリー設計" : 45
  "図表・データ記述" : 35
  "最終レビュー" : 20
```

```mermaid
xychart-beta
  title "スライド作成スピード比較（枚/時）"
  x-axis [従来手作業, テンプレ利用, soraneDocs自動]
  y-axis "枚数" 0 --> 30
  bar [4, 10, 26]
  line [4, 10, 26]
```

---

# 数値右寄せ・ステータス自動着色のスマート表

列ごとの表示幅から列幅を比例配分し、数値列は自動右寄せ・ステータス語（`完了` / `進行中` / `リスク`）は自動バッジ配色します。

| 機能領域 | 自動対応数 | 完成度 | 状態 | 主な用途 |
| :--- | --- | --- | --- | --- |
| 構造自動レイアウト | 12 | 100% | 完了 | KPI・対比・工程・SWOT・階層 |
| 図表・ビジュアル記法 | 9 | 100% | 完了 | Mermaid・PlantUML・D2・DOT・QR |
| 組み込みデザインシステム | 7 | 100% | 完了 | DADS・GOV.UK・Carbon・Nord 等 |
| 幾何レイアウト診断 | 6 | 100% | 完了 | はみ出し・重なり・溢れの自動検知 |

---

# 数式・Callout・シンタックス & Diff ハイライト

インライン数式 $E = mc^2$ やディスプレイ数式は編集可能な **ネイティブ OMML 数式** として配置されます。

$$
\theta_{t+1} = \theta_t - \eta \nabla_\theta J(\theta_t)
$$

> [!TIP] ネイティブ編集可能なコード & Diff ハイライト
> コードや Unified Diff は画像化せず、色分けした編集可能テキストとして PPTX に書き出します。

```diff
@@ -1,3 +1,3 @@
 fn build_deck(markdown: &[u8]) -> Result<Vec<u8>, Error> {
-    manual_layout_pptx(markdown)
+    import_markdown_to_pptx_bytes(markdown)
 }
```

---

# 対話吹き出し（`chat`）と進捗ゲージ（`progress`）

```chat
< ユーザー: チャットや進捗バーも Markdown だけで書けますか？
> AI: はい！ネイティブ図形なので PowerPoint で後から自由に編集できます。
```

```progress
自動レイアウト・図表エンジン: 100%
デザインシステム（PPTX / DOCX）: 100%
幾何レイアウト診断（AI連携）: 100%
```

---

<!-- _class: invert -->

# テーマ反転も、日本語縦書きも 1 行で

`<!-- _class: invert -->` でダークスライド、`<!-- _layout: vertical -->` で縦書きスライドへ即座に切り替えられます。

---

<!-- _layout: vertical -->

# 縦書きスライド

`<!-- _layout: vertical -->` を一行添えるだけで、東アジア縦書きのスライドをネイティブ生成します。

- 引用やキーメッセージの印象的な提示
- 法令条文・古典・エッセイの抜粋表示
- PowerPoint へ書き出しても縦書きのまま編集可能

---

# さあ、今すぐ試してみよう

画面上部の **[Split]** で左ペインを編集すると右ペインが即座に更新されます。先頭の `theme: dads` を `carbon`・`nord`・`gov-uk`・`academic` に変えてお試しください。

```link
url: https://ibis.sorane.dev
title: soraneDocs (Powered by ibisOffice)
description: ブラウザ完結・WASM で動作する次世代ドキュメント＆スライド環境
```
