---
marp: true
x-ibis-format: presentation
theme: modern
size: 16:9
paginate: true
_paginate: skip
header: "soraneDocs — Full-Stack Markdown Presentation"
footer: "docs.sorane.dev | Powered by ibisOffice"
transition: fade 350ms
---

# soraneDocs 自動レイアウト・プレゼンテーション

Markdown で構造を書くだけ。図解・数式・表・カードまで、編集可能な PowerPoint として自動配置。

上部の **[Source | Split | Visual]** で **Split** を選ぶと、ソースとスライドを並べてリアルタイム編集できます。

<!-- ようこそ！このデッキ自体が soraneDocs の自動レイアウト機能で生成されています。 -->

---

# なぜ Markdown × 自動レイアウトなのか

### 1. 座標計算をゼロに
- EMU 座標や枠サイズの手入力は不要
- 見出し・リスト・図の構造から自動配置
- AI アシスタントが迷わず高速に作成可能

### 2. PowerPoint 超えの表現力
- Mermaid・PlantUML をテキストから即描画
- LaTeX 数式はネイティブ OMML 変換
- Callout カード・コード枠・縦書きにも対応

### 3. そのまま編集・書き出し
- すべてネイティブ PPTX オブジェクトを生成
- 右ペインでの直接編集とソースが双方向同期
- `.pptx` / `.pdf` / `.md` へ自在に出力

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

<!-- リード文1行＋横長フローチャートのため、自動的に「上リード＋下ワイドビジュアル」が選択されます。 -->

---

# PlantUML シーケンス図もテキストから即描画

- 本文と図を並べるだけで **動的左右分割**
  - テキスト量と図のアスペクト比から幅を最適化
  - ネストした箇条書きの階層もそのまま再現
- 図の修正はテキストを1行直すだけ
  - PowerPoint で矢印や箱を揃え直す手間を削減
- `<!-- _layout: visual-left -->` で左右反転も可能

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
  title スライド作成時間の内訳（従来比）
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
| 1 | 表紙 / セクション扉 | 見出し＋短い補足（3行以内） | `_layout: cover` / `section` | 表紙・章の区切り |
| 2 | 自動カード（2〜4列） | `###` 小見出しセクションが2〜4個 | `_layout: cards` / `columns` | 比較・3本柱・ステップ |
| 3 | ワイドビジュアル | 短いリード＋横長図・4列以上の表 | `_layout: visual-top` | 構成図・一覧表 |
| 4 | 動的左右分割 | 本文＋図解・表・グラフ | `_layout: split` / `visual-left` | 図解＋箇条書き解説 |
| 5 | 日本語縦書き | 明示指定で東アジア縦書きを有効化 | `_layout: vertical` | 引用・章扉・法令抜粋 |

---

# 数式・Callout・コードもフルスタックで描画

インライン数式 $E = mc^2$ やディスプレイ数式は、編集可能な **ネイティブ OMML 数式** として配置されます。

$$
\theta_{t+1} = \theta_t - \eta \nabla_\theta J(\theta_t)
$$

> [!TIP] はみ出しを防ぐ二重の安全装置
> 日本語（全角）と英数字（半角）の幅を考慮して折り返し行数を推定し、余白とフォントを段階調整したうえで PowerPoint の自動縮小（`normAutofit`）も設定します。

```markdown
<!-- スライド単位の上書きも1行だけ -->
<!-- _layout: cards -->
<!-- _class: invert -->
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
- 左ペインで `###` や Mermaid・数式を書き換え
- 右ペインのスライドが即座に再レイアウトされます

### 2. PPTX へ書き出して活用
- メニューから **PowerPoint (`.pptx`)** で保存
- 図形・カード・表・グラフ・数式をそのまま編集可能
- 他のサンプルはスタート画面（`?start=1`）からも開けます
