---
marp: true
x-ibis-format: presentation
theme: dads
size: 16:9
paginate: true
_paginate: skip
header: "soraneDocs — Full-Stack Markdown Presentation"
footer: "docs.sorane.dev | Powered by ibisOffice"
transition: fade 350ms
---

# soraneDocs 自動レイアウト・プレゼンテーション

Markdown で構造を書くだけ。デジタル庁デザインシステム（`theme: dads`）をはじめ代表的デザインシステムに 1 行で対応。

上部の **[Source | Split | Visual]** で **Split** を開き、`theme: dads` を `dark` / `gov-uk` / `carbon` / `nord` に変えて試してみてください。

<!-- ようこそ！表紙にはテーマ連動のグラデーション背景が自動適用されます。 -->

---

<!-- _animate: cards -->

# 導入インパクト（KPI 自動レイアウト）

### 0 px
座標・枠サイズの手入力回数

### 2.6x
AI によるスライド作成スピード向上

### 100%
PowerPoint でそのまま編集可能

<!-- 見出しが数値主体のカード群は、自動的に特大数字の KPI ダッシュボードカードとして配置されます。 -->

---

<!-- _transition: morph 650ms -->

# 従来と自動レイアウトの対比

### Before（従来の手作業）
- EMU 座標や枠サイズを毎回手計算
- 日本語の折り返しで頻繁にはみ出し
- 図解や数式は別ツールで画像化して貼付

### After（soraneDocs 自動レイアウト）
- 構造を Markdown で書くだけで最適配置
- CJK 折り返し推定＋`normAutofit` で安全に縮小
- Mermaid・PlantUML・OMML 数式がネイティブ編集可能

<!-- Before / After や 課題 / 解決策 の 2 セクションは、自動的に中央矢印付きの対比カードになります。次のスライドへは _transition: morph で滑らかに変形遷移します。 -->

---

# 3 ステップの自動生成プロセス

### Step 1: 構造を書く
- 見出し・箇条書き・図を記述
- 座標指定は一切不要

### Step 2: 自動レイアウト
- KPI・対比・カード・グリッドを自動選択
- 配色・余白・折り返しを最適化

### Step 3: 編集・共有
- Split ビューで即時調整
- `.pptx` / `.pdf` へネイティブ出力

<!-- Step 1〜3 の連番見出しは、番号バッジ＋矢印コネクタ付きの横タイムラインになります。さらに _transition: morph で前スライドから滑らかに変形遷移します。 -->

---

# 構造から最適レイアウトを自動選択

プレーンな Markdown を意味ブロックに分解し、文字量とビジュアルのアスペクト比から配置を決定します。

```mermaid
flowchart LR
  MD["Markdown 原稿"] --> Parse["意味ブロック解析"]
  Parse --> Select["自動レイアウト選択"]
  Select --> Fit["日本語折り返し推定 & 縮小"]
  Fit --> PPTX["編集可能な PPTX"]
```

---

<!-- _animate: bullets -->

# PlantUML シーケンス図もテキストから即描画

- 本文と図を並べるだけで **動的左右分割**
  - テキスト量と図のアスペクト比から幅を最適化
  - ネストした箇条書きの階層もそのまま再現
- 図の修正はテキストを 1 行直すだけ
  - PowerPoint で矢印や箱を揃え直す手間を削減
- `<!-- _animate: bullets -->` でクリックごとの逐次表示にも対応

```plantuml
@startuml
actor 利用者 as User
participant "AI アシスタント" as AI
participant "soraneDocs" as Docs

User -> AI: 構成メモを渡す
AI -> Docs: Markdown スライド生成
Docs --> User: 自動レイアウト結果を即表示
User -> Docs: Split ビューで微調整 & PPTX 保存
@enduml
```

---

# Mermaid からネイティブ PowerPoint グラフへ

`pie` と `xychart-beta` は画像ではなく、PowerPoint 上で数値編集できるネイティブグラフに変換されます。

```mermaid
pie
  title スライド作成時間の内訳
  "構成・内容の検討" : 65
  "図解・データ記述" : 25
  "レイアウト微調整" : 10
```

```mermaid
xychart-beta
  title "作成スピード比較（枚 / 時間）"
  x-axis [従来手作業, テンプレート, 自動レイアウト]
  y-axis "スライド枚数" 0 --> 30
  bar [5, 11, 26]
  line [5, 11, 26]
```

---

# 短い列はスリムに、説明列は広く — スマート表

列ごとの表示幅から列幅を比例配分し、テーマ連動のヘッダー配色とゼブラ行を自動適用します。

| No. | レイアウト | 自動トリガー（指定不要） | 明示上書き | 主な用途 |
| :---: | :--- | :--- | :--- | :--- |
| 1 | KPI カード | 数値主体の `###` が 2〜4 個 | `_layout: kpi` | 成果指標・数値ハイライト |
| 2 | 対比（Before/After） | `Before/After`・`課題/解決` の 2 列 | `_layout: compare` | 導入効果・比較提案 |
| 3 | タイムライン | `Step 1` / `Phase 1` が 3〜5 個 | `_layout: timeline` | 工程・ロードマップ |
| 4 | 自動カード | `###` セクションが 2〜4 個 | `_layout: cards` | 3 本柱・機能一覧 |
| 5 | ワイドビジュアル | 短いリード＋横長図・4 列以上の表 | `_layout: visual-top` | 構成図・一覧表 |

---

# 数式・Callout・シンタックスハイライト付きコード

インライン数式 $E = mc^2$ やディスプレイ数式は、編集可能な **ネイティブ OMML 数式** として配置されます。

$$
\theta_{t+1} = \theta_t - \eta \nabla_\theta J(\theta_t)
$$

> [!TIP] ネイティブ編集可能なコードハイライト
> コードブロックは画像化せず、キーワード・文字列・型・コメントを色分けした編集可能テキストとして PPTX に書き出します。

```rust
// Markdown からネイティブ PPTX を生成
pub fn build_deck(markdown: &[u8]) -> Result<Vec<u8>, Error> {
    let bytes = import_markdown_to_pptx_bytes(markdown)?;
    Ok(bytes) // すべての図形・数式・表が編集可能
}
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

### 1. Split ビューでライブ編集
- 画面上部の **[Split]** をクリック
- 左ペインで `###`・Mermaid・数式・コードを書き換え
- 右ペインのスライドが即座に再レイアウトされます

### 2. PPTX へ書き出して活用
- メニューから **PowerPoint (`.pptx`)** で保存
- 図形・カード・表・グラフ・数式・アニメーションをそのまま編集可能
- 他のサンプルはスタート画面（`?start=1`）からも開けます
