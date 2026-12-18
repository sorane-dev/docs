# デジタル重点計画 シングルソース生成・RAG連携 設計メモ

- 作成日: 2026-12-15
- 対象文書: デジタル庁「デジタル社会の実現に向けた重点計画」（令和8年7月21日閣議決定版の実物PDF 3種を基準）
  - 概要: A4横 4p（`960 × 680.4 pt`、PowerPoint由来）
  - 本文（本編）: A4縦 47p（`595.32 × 841.92 pt`、約69,185字、脚注113件、Word由来）
  - 重点政策一覧: A4横 114p（`841.92 × 595.32 pt`、2列枠付きカード表、Word由来）
- ゴール: 1つのMarkdownソース群から **①本編（DOCX/PDF）・②重点政策一覧（DOCX/PDF）・③概要紙（PPTX/PDF）・④RAG自動応答コーパス（JSON/JSONL）** を生成し、数値・施策ID・用語定義のドリフトをゼロにする。

---

## 1. 不足機能の洗い出しと役割分担

| 領域 | 主な課題（現状ギャップ） | 担当リポジトリ |
|---|---|---|
| **1. シングルソース・マルチターゲット制御** | 現状は `Audience`（社内/社外）と `:::handout`/`:::notes` の2分岐のみ。4出力切替・マルチファイル結合・外部ファクト共有・定型施策レコード構文が不足。 | `soraneMark` → `soraneDocs` |
| **2. 本編・一覧 DOCX 公文書組版** | `dads` はガイドブック調で、公文書明朝＋ゴシック・1字下げ・7階層採番（`第1`/`1.`/`(1)`/`①`/`ア`/`○`/`・`）＋ぶら下げインデント・ブロック要素入り2列カード表（`cantSplit`）・4階層/2段組TOC・簡潔 `::: section` 構文が不足。 | `soraneDocs`（一部構文は `soraneMark` と共通） |
| **3. 概要紙 A4横 PPTX（ポンチ絵）** | `marp.rs` が `16:9`/`4:3` 固定。A4横サイズ、高密度シートモード、PPTXルビ、複合ネストシートDSL（legend枠・矢印3カラム・2段4列マトリクス・サイドバー+複数パネル）、`roadmap` シェブロン/リリース線拡張、`arch` 行政アイコン/雲型吹き出し拡張が不足。 | `soraneMark` + `soraneDocs` |
| **4. 統合パイプライン** | `soraneDocs` の `sorane-mark` 依存が旧版固定（`9e28b7b`）。DOCXとPPTXの前処理が分断されている。 | `soraneDocs` |
| **5. RAG チャンク・ハイブリッド検索** | 参照脚注が本文チャンクに付かず定義が欠落。句点境界分割・オーバーラップ・分割表ヘッダー保持・図表フェンスの要約展開・施策/省庁/期限メタデータ・JSONLコーパス出力が不足。 | `soraneMark`（ページ番号アンカーは `soraneDocs`） |

---

## 2. アーキテクチャ方針

1. **Pure Core (`soraneMark`) + I/O / Office Rendering Host (`soraneDocs`)**
   - `soraneMark` は「ファイルシステム・ネットワーク非依存」「`--no-default-features` でコア完結」を維持する。
   - 外部 `vars`（`facts.yaml`）や `::: include` のファイル読込はホスト側（`sorane-render` CLI および `soraneDocs` の `sorane_mark_bridge.rs`）が行い、`RenderOptions` 経由で `soraneMark` に渡す。
2. **施策カタログ（`policy` / `policy-list` / `policy-refs` / `@policy:ID`）を共通スキーマ化**
   - 一覧表の2列枠付きカード、本編の `【施策例】` 参照、概要紙への要約引用、RAGの構造化メタデータ抽出をすべて単一データモデルから駆動する。
3. **DOCX・PPTX・HTML の版選択一元化**
   - `soraneDocs` 側の `open_markdown*`（DOCX）と `open_markdown_presentation*`（PPTX）双方が `sorane_mark::select_body` を前段で通る構成に統一する。

---

## 3. 実装フェーズと進捗チェックリスト

### Phase 1: シングルソース基盤 ＋ 施策カタログ ＋ RAG高度化
- [x] **Phase 1A (`soraneMark`)**
  - [x] `RenderOptions` 拡張（`targets`, `preserve_speaker_notes`, `vars`, `includes`）
  - [x] `:::only[...]` / `:::exclude[...]` / `:::slide-only` / `:::summary-only` / `:::rag-only` / `::: include` / `{{include:...}}` 実装
  - [x] `vars:` のホスト変数＋フロントマター変数マージ対応
  - [x] `src/policy.rs`: `policy` / `policy-list` / `policy-refs` 構造化パース、HTMLレンダリング、RAGプレーンテキスト展開、`@policy:ID` 相互参照、`duplicate-policy-id` / `unresolved-policy-ref` / `unresolved-include` lintルール
  - [x] `src/chunk.rs`: 参照脚注自動添付 (`attach_referenced_footnotes`)、日本語句点境界分割、オーバーラップ (`overlap_chars`)、分割表ヘッダー保持 (`repeat_table_headers`)、構造化フェンス展開 (`expand_structured_fences`)、構造化 `metadata` 付与
  - [x] `sorane-render` CLI拡張（`--target`, `--vars`, `--include-dir`, `--attach-footnotes`, `--chunk-overlap`, `--repeat-table-headers`, `--expand-fences`, `--chunks-jsonl`）
  - [x] `soraneMark` テスト通過（`--no-default-features` および `--all-features`）
- [x] **Phase 1B (`soraneDocs`)**
  - [x] `Cargo.toml` で最新 `sorane-mark` を参照
  - [x] `sorane_mark_bridge.rs`: `PublicationSelectionOptions`、`vars_file` / `::: include` 安全読込、DOCX/PPTX 共通前処理、`export_markdown_chunks_json` / `jsonl`
  - [x] `markdown.rs`: `policy` / `policy-list`（2列枠付き `FlowTable` + `cantSplit`）および `policy-refs`（`【施策例】` タイトル自動解決）のネイティブDOCX変換
  - [x] `soraneDocs` テスト通過（`sorane_mark_bridge`, `markdown::tests`）

### Phase 2: 本編・重点政策一覧 DOCX 公文書組版 (`soraneDocs` + `soraneMark`)
- [x] 公文書スタイルプロファイル（`style_set: gov-cabinet` 等、明朝本文＋ゴシック見出し、段落1字下げ）
- [x] 7階層採番（`第１` → `１．` → `（１）` → `①` → `ア` → `○` → `・`）とぶら下げインデント
- [x] `::: toc depth=4` および段組（2段組）TOCのタブ幅修正
- [x] 人間が書ける `::: section orientation=landscape columns=2 page_number=1` 構文
- [x] ブロック要素入りテーブル／枠なし並列カード表（基本10原則向け）および `cant_split` 制御
- [x] 脚注スタイル（ぶら下げインデント・小フォント明朝・表紙・中央フッターページ番号）

### Phase 3: 概要紙 A4横 PPTX「ポンチ絵」DSL + 実文書PoC
- [x] `marp.rs`: `size: A4-landscape` および任意 `WxH` 対応（`A4-landscape` / `960pt x 680.4pt`）
- [x] `slide_layout.rs`: `density: sheet` 高密度レイアウト・PPTXルビ上付き配置
- [x] 複合ネストシートDSL（`sheet` / `overview-sheet` / `policy-sheet`: `legend_frame`・`banner`・`arrow_between`・2段4列 `matrix`・`sidebar`・`callout-cloud`・`notes`）
- [x] `roadmap` 拡張（`chevron` 矢羽・多段 `row`・縦リリース線 `★`・L字依存矢印 `dependencies`）
- [x] `arch` 拡張（`gov:*` 行政アイコン群・雲型吹き出し `shape: cloud`・赤破線矢印・図中 `notes`）
- [x] **実文書PoC検証**: 令和8年重点計画ベースのシングルソース（共有 `facts.yaml`＋章別 `include`）から 本編DOCX・重点政策一覧DOCX・概要紙A4横PPTX・RAG JSONL の4成果物を同時生成・検証

---

## 4. 実装・検証ログ

- `soraneMark` (`feat/single-source-policy-publishing`, worktree `/Users/masanork/repo/mark-single-source`):
  - Phase 1A (`24b081e`): `targets`, `vars`, `includes`, `policy` / `policy-list` / `policy-refs` / `@policy:ID`, lint, RAG chunking (`attach_referenced_footnotes`, 句点境界・オーバーラップ・表ヘッダー再送・フェンス展開・JSONL CLI).
  - Phase 2-1 (`c6a34e1`): `::: section` パススルー・`::: toc depth=N`.
  - Phase 3A (`2880289`): `src/sheet.rs` (`sheet` / `overview-sheet` / `policy-sheet` HTML＆RAG展開).
- `soraneDocs` (`feat/priority-policy-single-source`):
  - Phase 1B (`c48beaa3`): `sorane_mark_bridge.rs` 統合・DOCX/PPTX前処理共通化・DOCX施策カード・RAG出力.
  - Phase 2 (`9cf56a8b`): `style_set: gov-cabinet` / `公文書`（明朝本文+ゴシック見出し+表紙+中央頁番号+脚注小フォントぶら下げ+1字下げ＆7階層ぶら下げインデント）、`::: section key=value`、`::: toc depth=4` ＆ 2段組タブ幅、`::: columns N`、`<!-- table: ... -->`.
  - Phase 3: `marp.rs` (`A4-landscape`, `WxH`, `density: sheet`), `slide_layout.rs` (シート密度・上付きルビ), `overview_sheet.rs`, `tech_slides.rs` (`roadmap`・`arch` 行政拡張), および4成果物同時生成E2Eテスト。
  - `sorane-mark` 0.5.0 統合 (`feat/sorane-mark-0.5.0`): `examples/publish_single_source.rs` に第6成果物 `ai-ready.md`（外部公開版フィルタリング＋推定トークン数算出）を追加し、`export_directory_llms_txt`（`llms.txt` / `llms-full.txt`）、`LintProfile::GovAccessible`（WCAG / 行政文書検証）、および SARIF 2.1.0 / 安全自動修正を `soraneDocs` 全体へ配線。
