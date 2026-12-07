# Live Base View × ダイナミックオントロジー設計書（RFC）

> **ステータス**: Phase 1A〜5D（Instant Base / Cards・Board / AI 抽出 / Action 実行・Binding IR 実テンプレート自動記入 / Vault SQL / 機密タグガバナンス / Web サンプル Vault / MCP 14 ツール / キャッシュ最適化）実装・検証完了（2026-12-07）  
> **関連ドキュメント**: [デスクトップ Workspace UI 設計書](desktop-workspace-ui.md) / [統一 Binding IR 設計書](binding-ir-architecture.md) / [Vault × Form × VC 統合設計書](vault-form-vc-architecture.md) / [JetEngine × Turso 統合設計](jet-engine-turso-integration.md) / [データクレンジング Phase 1](data-cleansing-phase1.md)

---

## 1. 背景と目的：M365 / Google Workspace ユーザーが soraneDocs を開きたくなる理由

Microsoft 365 と Google Workspace の両方を使いこなしているユーザーにとっても、日常のファイル作業には次の構造的な空白が残っている。

- **M365 / Google Workspace の限界**: 基本単位が「1 ファイル＝1 ウィンドウ」であり、フォルダに混在する PDF 資料・Excel/CSV データ・Markdown メモ・電子証憑を横断して「1 つの生きたデータベース」として俯瞰・整理・集計できない。
- **Obsidian / Notion / Airtable の限界**: Markdown や独自クラウド DB の中に閉じており、現実の業務ファイルの主役である XLSX・DOCX・PDF・CSV・Access をネイティブに表示・抽出・書き戻しできない（二重管理やロックインが生じる）。
- **soraneDocs のポジション**: OneDrive / Google Drive / Git の同期フォルダを **そのまま開くだけ（Zero-Lock-in・元ファイル無改変）** で、Office・PDF・Markdown・CSV・証憑が混在するフォルダ全体が **「マルチフォーマット対応の動的データベース（Live Base）」** に化け、整理した結果を 1 クリックで `.xlsx`（Excel / Google Sheets 互換）へ戻せる。

---

## 2. A → B → C の進化戦略と最初のフック

| フェーズ | 狙う価値 | 主な体験 | 裏側で育つオントロジー基盤 |
| --- | --- | --- | --- |
| **A（Phase 1A–1C）** | 日常の個人・チームデータ管理（まず使いたくなるフック） | **調査・リサーチフォルダ**（PDF 資料＋調査メモ MD＋CSV/XLSX データ）を 1 枚の Live Base 表で俯瞰・絞込・サイドカー属性付与・列統合・Excel 書き出し | `vault_objects` / `object_props` / `sidecar_links`、OKF `base-view` / `file-meta` / `ontology-crosswalk` |
| **B（Phase 2）** | 業務データ統合・ガバナンス（申請・証憑への展開） | 複数 DB・帳票の横断名寄せ（`FIELDMATCH` / 異体字 / ABR 住所）、年度改定時のスキーマドリフト検知、Lineage 追跡、`Trust × Freshness` 真実解決 | Canonical ID（Entity Resolution）、派生リネージエッジ、データ健全性監査 |
| **C（Phase 3）** | AI / MCP の構造化操作基盤（Actionable Ontology） | Claude Code / Assistant が生ファイルを闇雲に grep せず、人間が育てたオントロジー経由で検索・集計・帳票差し込み（`plan_apply`）・提出を実行 | MCP `Object / Schema / Action` API、型に紐づく決定論的アクション |

**最初のフックとして「調査・リサーチ」を選ぶ理由**:
1. M365 / GWS ユーザーが最も頻繁に直面する「PDF 論文・資料＋メモ MD＋集計 CSV/XLSX」の混在カオスに即効性がある。
2. 同じデータモデル（オブジェクト＋抽出プロパティ＋サイドカーメタ＋Crosswalk）を一切作り直さずに、そのまま将来の **申請・証憑（就労証明書 XLSX / 控除証明書 XML / VC / 提出レシート）** へ拡張できる。

---

## 3. プレーンテキスト規約（Git / OneDrive / Google Drive 互換）

独自バイナリ DB に閉じ込めず、ユーザーが定義・編集した構造はすべて **OKF v0.3 準拠の Markdown + YAML Frontmatter** として保存する。Turso（`vault_db`）はあくまで再構築可能な高速キャッシュ・クエリ層に徹する。

### 3.1 ビュー定義：`*.base.md`（OKF v0.3 主軸 ＋ Obsidian `.base` 読込互換）

```markdown
---
type: base-view
title: 調査資料・データ一覧
source:
  folders: ["refs", "notes", "data"]
  kinds: ["pdf", "markdown", "xlsx", "csv"]
  doc_types: []
columns:
  - key: title
    label: タイトル
  - key: kind
    label: 種別
  - key: status
    label: ステータス
  - key: topic
    label: トピック
  - key: pages_or_rows
    label: 規模
  - key: updated_at
    label: 更新日時
filters:
  - key: status
    op: neq
    value: archived
sort:
  - key: updated_at
    dir: desc
---

任意のメモや運用ルールを本文に記述できる。
```

- **Obsidian Bases 互換**: `.base`（YAML）ファイルも同一の内部 IR（`BaseViewSpec`）へアダプタ経由で読み込めるようにする（`filters` / `views[].order` / `properties` の基本サブセットを変換）。

### 3.2 サイドカー／メタデータノート：`*.meta.md`（非 Markdown ファイル無改変）

PDF・XLSX・DOCX・CSV・画像などのバイナリ／非 Markdown ファイルにユーザーが独自属性（`status`, `topic`, `rating`, `summary`, `tags` 等）を付与する際は、**元ファイルを一切書き換えず**、サイドカーノートに保存する。

- **既定命名規則**: `<元ファイル名>.meta.md`（例：`refs/paper_a.pdf` → `refs/paper_a.pdf.meta.md`）
- **明示リンク**: Frontmatter に `type: file-meta` と `target: ./paper_a.pdf`（OKF URI 相対参照）を保持。必要に応じ `target_sha256` で原本ハッシュを束縛できる。

```markdown
---
type: file-meta
target: ./paper_a.pdf
status: 精読中
topic: Dynamic Ontology
rating: 5
tags:
  - research
  - reference
---

## メモ
- Section 3 のエンティティ解決の記述が参考になる。
```

- **メリット**: PDF の電子署名や原本ハッシュ、OneDrive/Google Drive の競合を一切破壊しない。サイドカー自体が通常の Markdown ノートなので、本文に読書メモ・抜粋・`[[Wiki リンク]]` をそのまま書ける。

### 3.3 動的 Crosswalk：`type: ontology-crosswalk`（Phase 1B）

トップダウンの固定オントロジーを強制せず、テーブル上でユーザーが「異なるソースの列を同じ意味として束ねる」操作を行ったときに、薄い別名マッピングを OKF ノートとして記録する。

```markdown
---
type: ontology-crosswalk
title: 調査フォルダ共通語彙
properties:
  topic:
    label: トピック
    value_type: text
    aliases: ["category", "テーマ", "分類", "subject"]
  status:
    label: ステータス
    value_type: enum
    aliases: ["state", "進捗", "状態"]
    options: ["未読", "精読中", "引用済", "アーカイブ"]
---
```

---

## 4. アーキテクチャとクレート境界

upstream（`ibisjp/ibis-office`）とのコンフリクト面を最小化するため、以下の 3 層に分離する。

```mermaid
flowchart LR
    subgraph Formats["crates/ibis-formats"]
        BV["base_view.rs\nBaseViewSpec (.base.md / .base)\nFileMetaSidecar (*.meta.md)\nPropertyCrosswalk\nXLSX Export Builder"]
    end

    subgraph Shell["crates/ibis-office-shell/src/folder_context"]
        Idx["markdown_index.rs\n2-Stage Lightweight Extractor\n(MD / PDF / XLSX / DOCX / CSV / XML / VC)"]
        DB["vault_db.rs (Turso v4)\nvault_objects / object_props / sidecars"]
    end

    subgraph Workspace["crates/sorane-workspace"]
        UI["base_view.rs\nLive Base Panel / Tab\nFilter / Sort / Summary\nSplit Open / Sidecar Edit / XLSX Export"]
    end

    BV --> Idx
    BV --> UI
    Idx <--> DB
    DB --> UI
```

### 4.1 2 段階軽量メタデータ抽出（パフォーマンス・WASM 境界）

大規模フォルダでも起動や再スキャンを遅くしないため、抽出を 2 段階に分ける。

1. **Stage 1（軽量・即時）**:
   - 全対象ファイルの `path`, `name`, `folder`, `kind`, `size_bytes`, `modified_epoch`
   - Markdown の YAML Frontmatter（`title`, `type`, `tags`, 任意キー）とサイドカー（`type: file-meta`）の自動紐付け
   - CSV / TSV の先頭チャンク（最大 64 KiB）から列見出し・推定行数
   - PDF の軽量メタデータ（ページ数、Info 辞書・XMP の Title / Author / Subject、先頭テキスト抜粋）
   - XLSX / DOCX / PPTX の ZIP 内 `docProps/core.xml`（title / creator / modified）とシート名一覧（`xl/workbook.xml`）
   - 保有 VC（`.sd-jwt` / `.mdoc`）と Binding IR 抽出済みソース（既存 `VaultExtractedSource`）
2. **Stage 2（オンデマンド / バックグラウンド）**:
   - 大容量ファイルの全行数カウント、Binding IR 詳細抽出、将来的な `FIELDMATCH` による関連エンティティ抽出。

### 4.2 統一オブジェクト行モデル（`VaultObjectRecord`）

各ファイル（サイドカー自身は既定で対象ファイルへマージし、単独行としては重複表示しないオプションを持つ）を以下の論理レコードへ射影する：

- `path`: Vault 相対パス（主キー）
- `title`: 表示名（サイドカー `title` > Frontmatter `title` > 文書メタ `title` > ファイル名）
- `kind`: ファイル種別（`markdown`, `pdf`, `xlsx`, `docx`, `pptx`, `csv`, `xml`, `credential`, `other`）
- `doc_type`: OKF `type:`（存在する場合）
- `sidecar_path`: 紐づく `.meta.md` のパス（存在する場合）
- `size_bytes`, `modified_epoch`
- `tags`: 本体＋サイドカーの統合タグ
- `properties`: `BTreeMap<String, ObjectPropertyValue>`（`source_layer`: `Sidecar` > `Credential` > `BindingExtract` > `Frontmatter` > `DocumentMeta` > `FileMeta` の優先順で統合）

---

## 5. 段階的実装ロードマップ

### Phase 1A（今回実装）
1. **`crates/ibis-formats/src/base_view.rs`**:
   - `BaseViewSpec`（OKF `*.base.md` パース＆シリアライズ ＋ Obsidian `.base` 読込アダプタ）
   - `FileMetaSidecar`（`*.meta.md` パース＆生成・更新、ターゲットパス解決）
   - `PropertyCrosswalk`（別名解決と表示値フォーマット）
   - `VaultObjectRecord` のクエリエンジン（フィルタ・ソート・動的列推論・簡易集計）
   - 絞り込み結果の **`.xlsx` 書き出し**（`ibis-doc-model` + `ibis-formats` 経由で Excel / Google Sheets 互換ブックを生成）
   - 調査・リサーチフォルダの合成シナリオを含む単体テスト
2. **`crates/ibis-office-shell/src/folder_context/`**:
   - `vault_db.rs` を v4 に拡張し、マルチフォーマット軽量メタデータ（PDF / XLSX / DOCX / CSV / MD / サイドカー）のキャッシュを追加
   - `markdown_index.rs` および `Folder` に `base_objects()` / `base_views()` / `crosswalks()` API を公開
3. **`crates/sorane-workspace/src/base_view.rs` & `workspace.rs`**:
   - 左リボン／コマンドパレット／サイドバーから開ける **Live Base ビュー**（フィルタ、種別チップ、検索、ソート、列表示、簡易集計、クリックで隣ペイン／アクティブペインにネイティブ表示）
   - 選択行に対する **サイドカーメタ編集（ステータス・トピック・タグ・メモ）** と即時反映
   - **`.xlsx` 書き出し** アクション

### Phase 1B（次ステップ）
- テーブルヘッダ上のインタラクティブな「列の統合（動的 Crosswalk 作成）」と OKF 保存
- Markdown Frontmatter のインライン編集（本文無改変の外科的更新）と Binding IR 経由の XLSX 書き戻し
- ビュー定義（`*.base.md`）の GUI 保存・切り替え・カード／グループ表示

### Phase 1C（完了：Turso SQL & コンテキスト統合）
- `vault_db` v5 にフラットな SQL 向けテーブル `vault_base_summary` / `vault_object_props` を同期し、Turso `SqliteQuerySession` から外部 CSV / Access / Parquet とそのまま SQL `JOIN` 可能にした。
- 右ドックの `Backlinks` パネルにマルチフォーマット「関連コンテキスト（Live Context）」セクションを統合。

### Phase 2（完了：横断 Entity Resolution・Data Health・Lineage・Actionable Reconcile）
- `resolve_vault_entities` / `synthesize_entity_record` / `audit_vault_data_health` により、フォルダ横断の日本語表記ゆれ名寄せ・Golden Record 合成（値衝突検知）・スキーマドリフト／鮮度低下／孤立サイドカー監査を実装。
- `plan_entity_unification` + `Folder::unify_entity_variants` により、Markdown Frontmatter 外科的更新＋非破壊サイドカー更新で表記ゆれをプレビュー付き一括統一。
- `build_vault_lineage` / `impact_analysis_for` / `render_lineage_mermaid` により、サイドカー・Crosswalk・提出レシート・共有エンティティの型付き Lineage と Mermaid `flowchart LR` 生成を実現。
- `golden_record_to_prefill_payload` でエンティティの Golden Record を Binding IR（`app_get_binding_plan`）互換ペイロードへ変換。

### Phase 3（完了：Actionable Ontology・JSON-LD・MCP ツール 10 種）
- 宣言的 OKF `type: ontology-action`（`OntologyActionSpec`）とエンティティ別アクション照合（`match_actions_for_entity`）を追加。
- Schema.org / Dublin Core 互換の JSON-LD エクスポート（`export_ontology_jsonld`）をコア・MCP・Live Base View UI に実装。
- `crates/ibis-doc-service/src/tools_ontology.rs` に `--allow-dir` 境界付きの 10 MCP ツールを公開：
  1. `app_get_vault_ontology_summary`
  2. `app_query_vault_base`
  3. `app_get_vault_entity_clusters`
  4. `app_get_vault_data_health`
  5. `app_get_vault_lineage`
  6. `app_list_vault_ontology_actions`
  7. `app_export_vault_ontology_jsonld`
  8. `app_apply_vault_crosswalk_alias`
  9. `app_unify_vault_entity_variants`
  10. `app_export_vault_base_xlsx`

### Phase 4（完了：Zero-Config Instant Base・AI 抽出・Action 実行・Vault SQL）
- **Zero-Config Instant Base & レイアウト拡張**: `synthesize_instant_base` でビュー定義なしでも主要列を自動構成し、Table / Cards / Board（カンバン）切替・`group_by` 数値小計（`group_base_rows`）・任意プロパティのインライン編集（`Folder::set_object_properties`）を実装。合成サンプル Vault（`docs/samples/research-vault/`）を同梱。
- **AI 支援サイドカー自動抽出**: `build_extraction_schema_bundle` / `parse_extraction_proposals` / `plan_extraction_diffs` / `Folder::apply_extraction_diff_plan` と MCP ツール 2 種（`app_prepare_vault_extraction_schema` / `app_apply_vault_sidecar_extraction`）を実装。既定 `dry_run: true` で差分確認後に非破壊書き戻し可能。
- **宣言的 Action 実行エンジン**: `render_base_markdown_report` / `render_base_marp_deck` と `app_execute_vault_ontology_action` を実装し、`type: ontology-action` ノートからレポート・Marp スライド・XLSX を決定論的に生成。
- **Vault Ontology × Turso SQL / BI JOIN**: `vault_ontology_to_qtables`（`vault_objects` / `vault_properties` / `vault_entities` / `vault_entity_mentions`）と RFC 4180 CSV パーサ（`csv_text_to_qtable`）、MCP ツール `app_query_vault_sql` を追加し、MCP オントロジーツールは計 **14 種** に到達。

### Phase 5（完了：GUI 統合・Binding IR 実テンプレート記入・機密タグガバナンス・Web/WASM 対応・キャッシュ最適化）
- **GUI 統合（Phase 5A）**: Live Base ツールバーにレポート／スライド生成ボタンと折りたたみ式 Vault SQL パネルを追加し、右ドックにアクティブ文書の Golden Entity Record と 1 クリック Action ボタンを統合。
- **Binding IR 実テンプレート自動記入（Phase 5B）**: `golden_record_to_document_payload` / `apply_golden_record_to_template_bytes` により、Golden Entity Record から実 XLSX / DOCX / PDF AcroForm テンプレートへ書式維持のまま直接記入可能（MCP および右ドック `BindingPrefill` アクション双方に対応）。
- **タグ駆動の機密区分ガバナンス（Phase 5C）**: `VaultObjectRecord::effective_classification` / `aggregate_vault_classification` を導入。組み込み `classification` 列、`DataHealthIssueKind::UnclassifiedSensitive` 検知（1 クリック「社外秘付与」ボタン付き）、`block_external_ai` 対象ファイルの AI 抽出バンドル自動除外、レポート／Marp 出力への最高機密区分（High-Water Mark）バナー自動伝播、`vault_objects` SQL テーブルへの `classification` / `block_external_ai` 列露出を実装。
- **Web / WASM ゼロインストール体験 & 最適化（Phase 5D + Polish）**: WASM 互換インメモリインデクサ（`index_in_memory_vault_files`）と同梱サンプル Vault（`bundled_research_sample_vault_files` / 「サンプル Vault を試す」ボタン）を実装。さらに `entity_clusters` / `data_health` / `ontology_actions` を `Folder`（Desktop `MarkdownIndex` および Web `web_platform::Folder`）にキャッシュし、毎フレーム再計算を排除。


