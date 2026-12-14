# デジタル庁デザインシステムの文書雛形

2026年6月12日版の「DS-670.1 ユーザビリティガイドライン」の誌面を参考にした、Markdown / Word（`.docx`）文書雛形です。[デジタル庁の原本 PDF](https://www.digital.go.jp/assets/contents/node/basic_page/field_ref_resources/e2a06143-ed29-4f1d-9c31-0f06fca67afc/a0942cf4/20260612_usability_guidelines.pdf)

Markdown の YAML フロントマターに DS 番号・位置づけ（`Normative` / `Informative`）・ドラフト状態・機密性ラベルを記述するだけで、表紙・バッジ・目次・章見出し・青い点線付き節見出し・表・ヘッダー／フッター・透かしまで自動整形された `.docx` / `.pdf` を生成できます。

## 同梱ファイル

| ファイル | 形式 | 用途 |
| :--- | :---: | :--- |
| [dads-ds-guideline.md](dads-ds-guideline.md) | Markdown | 公開版（`Informative`）ガイドブック雛形 |
| [dads-ds-guideline.docx](dads-ds-guideline.docx) | Word (`.docx`) | 公開版 Word 雛形（上記 Markdown から生成） |
| [dads-ds-guideline-draft.md](dads-ds-guideline-draft.md) | Markdown | ドラフト・規定文書（`Normative`）＋機密性ラベル付き雛形 |
| [dads-ds-guideline-draft.docx](dads-ds-guideline-draft.docx) | Word (`.docx`) | ドラフト・機密性ラベル版 Word 雛形（上記 Markdown から生成） |

## 使い方（DOCX / PDF レンダリング）

### CLI から変換する

```sh
# Word (.docx) へ変換
ibisOffice --export docx --out-dir ./out docs/templates/dads-ds-guideline.md

# PDF (.pdf) へ変換
ibisOffice --export pdf --out-dir ./out docs/templates/dads-ds-guideline.md

# ドラフト＋機密性ラベル版を DOCX / PDF へ変換
ibisOffice --export docx --out-dir ./out docs/templates/dads-ds-guideline-draft.md
ibisOffice --export pdf  --out-dir ./out docs/templates/dads-ds-guideline-draft.md
```

### soraneDocs（Web / デスクトップ）で編集する

1. 雛形 `.md` ファイルを soraneDocs で開き、Split ビューでリアルタイムプレビューしながら本文を執筆します。
2. **ファイル → エクスポート** で **Markdown 文書 (.md)**、**Word 文書 (.docx)**、または **PDF** を選びます。
3. Word だけで編集したい場合は、`.docx` 雛形を直接開いて利用できます。

## YAML フロントマター仕様

`doc_template: ds-guideline`（または `design_system: dads` と `ds_number` / `normative_status` の併用）を指定すると、DS-670.1 の誌面を参考にしたレイアウトが自動で有効になります。

### 基本メタデータ（表紙・ヘッダー・フッター）

| キー | 別名 | 説明 | 例 |
| :--- | :--- | :--- | :--- |
| `design_system` | — | デザインシステム指定（`doc_template: ds-guideline` 指定時は自動で `dads` 適用） | `dads` |
| `doc_template` | `document_template`, `template` | テンプレート指定 | `ds-guideline` |
| `ds_number` | `doc_number`, `document_id`, `文書番号` | DS 番号（表紙最上部・ヘッダー・フッターに表示） | `DS-671.1` |
| `series` | `document_series`, `シリーズ` | シリーズ名（DS 番号の横に併記） | `デジタル社会推進実践ガイドブック` |
| `title` | — | 日本語タイトル（表紙 28pt 太字 `#0017C1`） | `ユーザビリティ導入ガイドブック` |
| `subtitle` | `english_title`, `title_en`, `subject` | 英語副題（表紙 19pt 太字 `#0017C1`） | `Introduction to Usability` |
| `date` | `published_date`, `issue_date`, `発行日` | 発行日 | `2026年（令和8年）6月1日` |
| `organization` | `publisher`, `author`, `発行組織` | 発行組織 | `技術検討会議サービスデザインタスクフォース` |
| `version` | `版`, `バージョン` | 版数（ドラフトバッジ等にも連携） | `"v0.3"` |
| `cover` | — | 表紙の自動生成（既定: `true`） | `true` / `false` |

### Normative / Informative バッジ

| キー | 値 | 表紙の表示スタイル |
| :--- | :--- | :--- |
| `normative_status`（別名: `conformance`, `normative`, `位置づけ`） | `Informative`（または `参考`） | 白背景＋`#0017C1` 1pt 枠線＋`#0017C1` 太字 |
| `normative_status` | `Normative`（または `規定`） | 白背景＋`#0017C1` 1pt 枠線＋`#0017C1` 太字 |

### ドラフト段階のラベル・透かし

| キー | 別名 | 説明 | 例 |
| :--- | :--- | :--- | :--- |
| `status` | `stage`, `ステータス` | `draft` / `review` / `ドラフト` / `素案` / `検討中` 等を含むとドラフトモード有効 | `draft` |
| `draft` | — | 真偽値でドラフトモードを指定 | `true` |
| `draft_label` | `status_label`, `ドラフトラベル` | 表紙・ヘッダーに表示するドラフトバッジ文言（未指定時は `DRAFT` または `DRAFT  <version>`） | `"DRAFT  検討中 (v0.3)"` |
| `draft_watermark` | — | ドラフト時の斜め `DRAFT` 透かしの自動付与（既定: `true`） | `true` / `false` |
| `watermark` | — | 全ページに入れる透かしの文言。日本語も使用でき、指定すると自動の `DRAFT` より優先されます。 | `"関係者限り"` |
| `transparent_tables` | — | 本文の表の背景を抜くかどうか。省略時は透かしがある場合だけ背景を抜きます。 | `true` / `false` |

たとえば、表紙とヘッダーには「検討中」、斜めの透かしには「関係者限り」と表示するには、次のように指定します。

```yaml
status: draft
draft_label: "検討中"
watermark: "関係者限り"
```

表紙のグラデーションは、青い点の間を透明にした1ビットPNGです。透かし付きの原稿では、バッジ、取扱注意欄、注意書きも背景を抜き、枠線や文字色で区別します。表は見出しの太字と青い下線を残します。Wordのセル背景は塗りつぶしの有無で切り替えます。`transparent_tables: false` で見出しと交互の行の配色を残すと、その部分では透かしが隠れます。

透かしを消してドラフト表示だけ残す場合は、`watermark` の行を削除し、`draft_watermark: false` を指定します。古い雛形の白背景の画像を更新するには、元のMarkdownからDOCXを再出力してください。

### 機密性ラベル・取扱情報（ドラフト・内部レビュー用）

soraneDocs の既存の機密性・配布管理メタデータとそのまま連携します。指定すると OOXML カスタムプロパティにも書き込まれ、表紙のバッジ帯・取扱注意カード・2ページ目以降のヘッダーに自動反映されます。

| キー | 日本語別名 | 例 |
| :--- | :--- | :--- |
| `sensitivity` | `機密区分`, `秘密度` | `confidential` / `internal` / `restricted` / `public` |
| `classification_tags` | `取扱制限` | `["関係者限り", "複製禁止"]` |
| `distribution_scope` | `配布範囲` | `関係府省庁 担当者および受託事業者` |
| `distribution_purpose` | `配布目的`, `利用目的` | `ガイドライン改定案の事前意見照会` |
| `handling_notice` | `取扱注意` | `承認前の外部共有・転載を禁じます。` |
| `classification_owner` | `管理部門`, `所管課` | `サービスデザイン統括班` |
| `classification_contact` | `連絡先` | `design-review@example.go.jp` |
| `valid_until` | `有効期限` | `"2026-09-30"` |

## 自動整形されるデザイン要素

- **表紙**: DS 番号＋シリーズ名、28pt タイトル、英語副題、発行日・組織、バッジ帯（Normative/Informative・DRAFT・機密性）、取扱注意カード、下部のデジタル庁ブルー（`#0017C1`）グラデーションを表紙の左右端と下端まで配置（A4 で 300 ppi）
- **目次（`::: toc`）**: `CONTENTS` 見出し、左側に独立した 44pt の章番号、章ごとの水平区切り線、見出しへのリンクとページ番号
- **章見出し（`# 1 概要`）**: 章ごとの自動改ページ＋54pt ブルー章番号と 20pt 太字タイトルの 2 段組ロックアップ
- **節見出し（`## 1.1 ...`）**: 上部に `#0017C1` の 1.5pt 点線罫線＋14pt ブルー太字
- **表**は `#0017C1` の太字と1.5ptの下線で見出しを強調します。背景色を使う場合は見出しに `#E8F1FE`、本文の交互の行に `#F8FAFC` を適用します。
- **ヘッダー・フッター（2ページ目以降、`title_page` で表紙は非表示）**:
  - ヘッダー: 機密性バッジ・`[DRAFT]`・DS 番号＋文書名
  - フッター: 左に DS 番号＋文書名、右端に `page {page}`

## 他デザインシステム・PPTX・カスタム `styles.yaml` / `layouts.yaml` への共通対応

同じ YAML フロントマター（`doc_number` / `ds_number`, `normative_status`, `status: draft`, `sensitivity` 等）は **すべての組み込みデザインシステム** と **PPTX スライド出力**、さらにプロジェクト独自の `DesignSystems/<name>/` にも共通で適用されます。

### 組み込みデザインシステム既定プロファイル

`design_system` を切り替えるだけで、配色・フォントに加えて表紙装飾・見出し罫線・表スタイル・目次見出し・フッター表記も切り替わります（`doc_template: guideline` または `doc_number` / `normative_status` の指定で自動有効化）。

| `design_system` | 表紙装飾 (`cover_accent`) | 章見出し (`chapter_heading`) | 節罫線 (`section_rule`) | 表 (`table_style`) |
| :--- | :--- | :--- | :--- | :--- |
| `dads`（デジタル庁） | 下部ブルーグラデーション | 54pt 章番号＋タイトル | 上部点線 | 淡色ヘッダー＋強調下線 |
| `gov-uk` | 上部カラーバー | 下部太実線 | 下部細線 | ベタ塗り白抜きヘッダー |
| `uswds` | 左縦アクセント帯 | 下部太実線 | 上部実線 | 淡色ヘッダー＋強調下線 |
| `carbon` | 左縦アクセント帯 | 左アクセントバー | 上部実線 | ベタ塗り白抜きヘッダー |
| `material` | 上部カラーバー | 装飾なし | 下部細線 | 淡色ヘッダー＋強調下線 |
| `academic` / `editorial` | 下部水平線 | 下部太実線 | なし | 水平線のみ（booktabs 風） |

### PPTX スライドとのシングルソース連携

同じ Markdown 原稿を `--export pptx` で変換すると、表紙スライド左上に **文書番号**・**Normative/Informative**・**DRAFT** のピルバッジが自動配置され、本文スライドのフッターにも文書番号＋タイトルが自動表示されます（既存の右上機密性バッジとも重ならずに共存します）。

### カスタムデザインシステム（`styles.yaml` / `layouts.yaml`）での宣言的上書き

`DesignSystems/<name>/styles.yaml` の `document:` セクションと `layouts.yaml` の `presentation:` セクションで、Rust コードを変更せずに組織独自の雛形ルールを定義できます。

```yaml
# DesignSystems/<name>/styles.yaml
document:
  cover_accent: top_solid_bar          # bottom_gradient_dither | top_solid_bar | left_accent_stripe | minimal_rule | none
  chapter_heading: left_accent_bar     # oversized_numeral_stack | bottom_rule | left_accent_bar | plain
  section_rule: top_dotted             # top_dotted | top_solid | bottom_thin | none
  table_style: solid_header            # tint_header_accent_bottom | solid_header | minimal_horizontal
  toc_title: "目次"
  footer_page_prefix: "p."
  cover_logo: "logo.png"               # デザインシステムディレクトリ内の相対パス（PNG/JPEG）
  cover_logo_height_mm: 12             # ロゴ表示高さ（mm）
  cover_background: "cover-bg.png"     # 表紙下部グラフィックを任意画像で差し替え
```

```yaml
# DesignSystems/<name>/layouts.yaml
presentation:
  show_doc_number_badge: true
  show_normative_badge: true
  show_draft_badge: true
  footer_doc_title: true
  cover_logo: "logo.png"               # PPTX 表紙スライド右下にロゴを自動配置
```

### 母体テンプレート継承（`base.docx` / `base.pptx`）・XLSX 連携・往復変換

- **`base.docx` / `base.pptx` 母体継承**: `DesignSystems/<name>/` に `base.docx` または `base.pptx` を配置すると、既存のスタイル・スライドマスター・文書プロパティ・用紙サイズをそのまま継承して Markdown 本文・スライドを差し込みます。
- **DOCX → Markdown 往復変換**: 自動生成した表紙ブロックと `CONTENTS` 見出しには内部ブックマークマーカーを付与しており、DOCX から Markdown へ書き戻す際に重複展開されず元のフロントマターと `::: toc`・本文のみが復元されます。
- **XLSX（表計算）への横展開**: `type: workbook` の Markdown に `design_system`・`ds_number` / `doc_number`・`status: draft`・`sensitivity` を記述すると、シートのヘッダー行配色・フォント・テーマ色および印刷ヘッダー／フッター（文書番号・タイトル・`[DRAFT]`・機密性ラベル・`page &P / &N`）が自動で適用されます。

### 準拠チェック（Lint）・既存 DOCX リスタイル・W3C DTCG・PDF/UA 検査

- **準拠チェック（`ibis_formats::design_system_lint`）**: WCAG 2.1 AA コントラスト比（`DS-WCAG-001`〜`003`: 本文・小見出し・セマンティック色）、見出し階層（`DS-STR-001`/`002`）、画像 Alt Text 欠落・ファイル名/番号のみ Alt（`DS-A11Y-001`/`002`）、曖昧リンク文言・生 URL（`DS-A11Y-003`）、下線なしリンク（`DS-A11Y-004`）、表の見出し行欠落・セル結合（`DS-A11Y-005`）、空行スペーサー（`DS-A11Y-006`）、`title`/`lang` 未指定（`DS-A11Y-007`/`008`）、ガバナンス項目（`DS-GOV-001`〜`003`）、規定外フォント（`DS-FONT-001`）を自動診断します。
- **WCAG 2.1 AA / DS-671-2 準拠の DOCX 自動生成**: データ表への `<w:tblHeader/>`・`<w:cantSplit/>` 自動付与、表紙装飾グラフィックの `a1611:decorative` 指定とロゴ代替テキスト付与、取扱注意カード・左帯・上部バーの非テーブル化（空段落スペーサー排除）、コールアウト／バッジ／H6 の 4.5:1 コントラスト自動補正、`lang` / `title` の文書プロパティ伝播を行います。なお弱視利用者向けにドラフト透かしを抑止したい場合はフロントマターに `draft_watermark: false` を指定してください。
- **既存 `.docx` 一括リスタイル（`restyle_docx_with_design_system`）**: 既存の Word 文書に対して任意のデザインシステム（テーマ配色・フォント・見出し罫線・表スタイル・セマンティックコールアウト色）を非破壊で再適用できます。
- **W3C Design Tokens (DTCG) インポーター（`import_dtcg_json`）**: DADS CSS（`tokens.css`）に加え、W3C DTCG `.tokens.json`（`$type` 継承・`{alias}` 参照・セマンティックカラー `info`/`success`/`warning`/`danger` 対応）から直接 `DesignTokens` を生成できます。
- **PDF/UA アクセシビリティ検査（`ibis_pdf::pdfua::inspect`）**: 書き出した PDF について `/Lang`・`/MarkInfo`・`/StructTreeRoot`・`/DisplayDocTitle`・文書タイトル・XMP `pdfuaid:part` の充足状況を検査できます。




