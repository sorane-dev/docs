---
type: help
title: Markdown ブロックガイド
description: 本文、図表、ソフトウェア仕様、Marp スライドの用途から Markdown 記法を選ぶ
tags: [help, markdown, specification]
help_version: 1
profile: sorane-okf/0.1
---

# Markdown ブロックガイド

設計書の全体像や判断理由は、見出しと本文で伝えます。要件や比較は表にし、API 契約や受入条件など、対応する仕様がある箇所は専用フェンスで埋め込みます。詳しい構文と入出力の例は [Markdown リファレンス](https://github.com/sorane-dev/docs/blob/sorane/docs/markdown-reference-ja.md) にあります。

## 1. 本文と根拠

| 表現したいこと | 記法 |
| --- | --- |
| 目的、前提、用語、制約 | 見出しと段落、箇条書き。別の章から参照する見出しには `{#scope}` のような明示 ID |
| 要件一覧、選択肢の比較、担当の一覧 | Markdown 表。参照する要件には `REQ-014` のような ID を付ける |
| 注意事項、レビュー中の前提 | `> [!NOTE]`、`> [!IMPORTANT]`、`> [!WARNING]` の callout |
| 出典、式、補足 | リンク、脚注 `[^id]`、文献引用 `{{cite:タグ}}`、インライン数式 `$...$`、別行の数式 `$$...$$` |
| 記述例、差分、表データ | 言語名付きコードフェンス、`diff`、`csv`／`tsv` |

[Markdown 基本・拡張記法](markdown-basics.md) と [構文・相互参照の詳細](https://github.com/sorane-dev/docs/blob/sorane/docs/markdown-reference-ja.md#markdown-構文一覧) を参照してください。

## 2. 図表とレビュー

| 表現したいこと | 記法 |
| --- | --- |
| 流れ・メッセージ順序・状態・ER | `mermaid`。UML、依存関係図、階層図で既存の原稿があれば `plantuml`、`dot`、`d2`。IETF RFC パケット図やボックス矢印 ASCII 図には `ascii-art` / `aasvg` / `ditaa` |
| データの傾向や内訳 | `chart`、または Mermaid の `pie`／`xychart`。Office 側で編集できるグラフは図種と変換経路で決まる |
| 画面案や操作途中の状態 | `browser html`（`annotate=true` を付けると `data-spec-id="..."` 要素に番号ピンを自動重畳）。HTML と CSS を同じブロックに書く |
| 作成済みの図や補足資料 | Markdown の画像・リンク、`svg` フェンス |

[Mermaid 図表ガイド](mermaid-diagrams.md) と [Mermaid の図種別デモ](https://github.com/sorane-dev/docs/blob/sorane/docs/mermaid-demo-ja.md) を参照してください。

## 3. 構造化されたソフトウェア仕様

| 表現したいこと | フェンスと選択例 |
| --- | --- |
| 画面項目定義・イベント・遷移 | `ui-spec`（`screen-spec`）。`browser html annotate=true` の `data-spec-id` と自動突合可能 |
| 状態遷移表・網羅性チェック | `state-table`（状態×イベントの遷移表。未定義状態・到達不能状態を自動診断） |
| 改版履歴・承認欄 | `rev-history`（`revision-history`）。版数・日付・作成者・変更内容・承認枠をネイティブ表出力 |
| 責任分担・SLO・脅威モデル | `raci`、`slo`（`sla`）、`stride`（`threat-model`） |
| 非 REST 契約・テストベクタ | `protobuf`（`proto`）、`graphql`、`asyncapi`、`test-vectors`（暗号・プロトコル検証値） |
| 技術設計カード（DOCX/PPTX 共通） | `adr`、`roadmap`、`incident`、`api`、`arch`、`tree`（DOCX 出力時はネイティブ仕様表として組版） |
| 国際標準化（ISO/IETF/ITU-T） | `terms`（ISO 10241-1 用語）、`references`（規範/参考引用）、`itu-header`（ITU-T 寄書表紙）、`iana`（IANA 登録表）、`conformance`（ICS/PICS）。`standard_profile: iso-iec \| ietf-rfc \| itu-t` で規範 Linter・`xml2rfc v3` 出力に対応 |
| 業務フローと担当・分岐 | `bpmn-yaml` で業務フローを書く。既存の BPMN 2.0 XML には `bpmn` |
| HTTP API の入出力 | `openapi operation=submitApplication` で操作一件を表示 |
| データの構造と必須条件 | `json-schema` でプロパティや制約を表示 |
| 受入条件と具体例 | `gherkin tag=REQ_014`。日本語の原稿は `# language: ja` で始める |
| 条件と判定結果の組合せ | `decision-table` の YAML、または `dmn decision=receipt` の決定表 XML |
| 要件の設計判断とテストへの対応 | `traceability`。ADR の明示見出し ID と `.feature` のシナリオタグを参照 |
| DB のカラム・キー・関係 | `dbml table=submissions`、または `sql-ddl dialect=sqlite table=submissions` |
| 一つの設計モデルから複数の C4 ビュー | エクスポートした Structurizr ワークスペース JSON を `structurizr view=IntakeContext` で表示 |
| 信号のタイミング | WaveJSON を `wavedrom` で波形にする |

デスクトップで別ファイルの仕様を参照する場合は、対応するフェンスに `src=api/openapi.yaml` のように指定し、本文を空にします。参照先は Markdown 原稿のフォルダー内に置きます。Web でプレビューする原稿には、仕様をフェンス内に記述します。`traceability` の参照先の有無はデスクトップで確認できます。

### 仕様書の組み立て方

章の最初に要件 ID と期待する振る舞いを書きます。API を記載する章では操作ごとに `openapi` のプレビューを置き、受入条件の章では同じ要件を `gherkin` のタグで参照します。判断の経緯を別の ADR に置く場合は、`traceability` の一行で ADR の見出しと受入シナリオを引けるようにします。

[契約の構文](https://github.com/sorane-dev/docs/blob/sorane/docs/markdown-reference-ja.md#api-とデータの契約)、[受入シナリオと決定表](https://github.com/sorane-dev/docs/blob/sorane/docs/markdown-reference-ja.md#受入シナリオと決定表)、[データモデルと構成図](https://github.com/sorane-dev/docs/blob/sorane/docs/markdown-reference-ja.md#データモデルと構成図) を参照してください。

## 4. 分野別の実務慣行（学術・規程・データレポート・OSS・研修・移行）

| 分野・用途 | 記法・使い方 | 反映タイミング |
| --- | --- | --- |
| 学術論文・技術書（Pandoc / Quarto / BibTeX） | ```` ```bibtex ```` または YAML `bibliography: refs.bib`＋`citation_style: ieee \| apa \| sist02`、引用 `[@key1, p. 42]`、相互参照 `{#fig:id}`・`{#tbl:id}`・`{#eq:id}` ↔ `@fig:id` | **`.md` を開くだけで自動展開**／`app_export_academic_markdown` |
| 規程・契約書・利用規約 | `## 第N条（...）` / `## Article N` の連番・参照・`{{変数}}` Linter、2 列「現行｜改定案」新旧対照表 DOCX 書き出し | `app_get_policy_lint`・`app_export_policy_shinkyu_docx` |
| 再現可能データレポート | ```` ```sql source="./monthly.csv" render="table\|chart" chart_type="bar" title="売上集計" ````（CSV / TSV / JSONL） | **フォルダ基準で開くと自動集計**／`app_export_reproducible_report` |
| OSS ドキュメント方言 & CHANGELOG | `:::info`・`:::tip`・`:::warning`・`:::danger`（Docusaurus / VitePress）、`:::message`・`:::message alert`（Zenn）、`CHANGELOG.md` → リリースノート DOCX | **`.md` を開くだけで自動描画**／`app_export_changelog_report` |
| 業務マニュアル・研修教材・議事録タスク | `<kbd>Ctrl</kbd>+<kbd>S</kbd>`、`:::answer` / `:::instructor-only`＋YAML `manual_profile: instructor \| student`、Vault 横断タスク `- [ ] @担当 2026-12-20 #tag` | `<kbd>` / `manual_profile` は**開くだけで反映**・タスク集計は `app_export_vault_tasks_xlsx` |
| 既存 Word（`.docx`）からの移行 | 番号・条文太字の見出し昇格、改版履歴／RACI／SLO／用語表の YAML ブロック化、変更履歴の CriticMarkup（`{~~旧~>新~~}`）化、埋め込み画像の `assets/` 抽出 | `app_export_docx_structured_markdown` |

## 5. 出力形式ごとの作法

- **設計書・仕様書の DOCX**。通常の Markdown として書き、Split で表示を確認します。図表や設計フェンスの保存結果まで確認する場合は DOCX を開き直し、Markdown に書き戻します。設計フェンスは SVG のプレビューとフェンス原稿を保持します。
- **設計レビューの PPTX**。YAML フロントマターに `marp: true` を置き、`---` でスライドを分けます。長い表や仕様は操作・決定・ビュー単位で絞ります。[Marp スライド記法](marp-slides.md)
- **計算を伴う一覧の XLSX**。Workbook Markdown に表、複数シート、数式を書きます。[Workbook Markdown 記法](workbook-markdown.md)

[Markdown・YAML 入出力仕様](https://github.com/sorane-dev/docs/blob/sorane/docs/markdown-yaml-spec-ja.md) で、保存形式ごとに保持される構造を確認できます。
