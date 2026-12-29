# AI アシスタントから ibisOffice を使う（MCP）

[English](mcp.md) | **日本語**

ibisOffice は、MCP（Model Context Protocol）のサーバーとして動かせます。Claude などの AI アシスタントが、これを通して Word（.docx）・Excel（.xlsx）・PowerPoint（.pptx）のファイルを開き、文章・セル・表・スライドを読んで書き換え、元に戻し、保存や書き出しをできます。窓は開かず、データはコンピューターの外へ出ません。サーバーはお使いのコンピューターで動き、起動したプログラムとだけ話します。

このページの順序：

1. [サーバーを起動する](#サーバーを起動する)
2. [Coding agent と設定を共有する](#coding-agent-と設定を共有する)
3. [アクセスするフォルダーを許可する](#アクセスするフォルダーを許可する)
4. [ツール](#ツール)
5. [Claude Desktop と接続する](#claude-desktop-と接続する)
6. [Claude Code と接続する](#claude-code-と接続する)
7. [そのほかのローカルの AI ツールと接続する](#そのほかのローカルの-ai-ツールと接続する)（Codex、ChatGPT のデスクトップアプリ、Google Antigravity、Gemini CLI、Cursor、VS Code、Windsurf、HTTP）
9. [ChatGPT のウェブ版と接続する](#chatgpt-のウェブ版と接続する)
8. [安全のために](#安全のために)

## サーバーを起動する

| 環境 | コマンド |
|---|---|
| Windows | `ibisOffice-mcp.exe [オプション]`（`ibisOffice.exe` と同じフォルダー。`ibisOffice.exe` は標準入出力を持たない GUI のプログラムです） |
| macOS・Linux | `ibisOffice --mcp [オプション]` |

サーバーは標準入出力で MCP を話します（1 行に JSON のメッセージを 1 つ。ログは標準エラー出力）。プロトコルのバージョンは 2026-07-28 で、`initialize` から始めるクライアントには 2025-11-25 で応答します（必要なクライアント向けにツール定義と結果へ `resultType` も含めます）。通常はネットワークのポートを持たず、MCP のクライアントが起動する手元のプログラムです。`--http <ポート>` を付けると、標準入出力の代わりに `127.0.0.1` で HTTP を待ち受けます（[ChatGPT のウェブ版と接続する](#chatgpt-のウェブ版と接続する)、[ローカルのクライアントで HTTP を使う](#ローカルのクライアントで-http-を使う)）。`--help` でオプションを表示します。

| オプション | |
|---|---|
| `--allow-dir <フォルダー>` | ファイルを開いて保存してよいフォルダー。何度でも指定できます。**1 つも無ければ、どのファイルにもアクセスできません。** |
| `--read-only` | 読み取りツールだけが利用できます。 |
| `--max-documents N` | 同時に開く文書の数（既定は 8）。 |
| `--max-file-size MB` | 開くファイルの最大サイズ（単位は MB、既定は 200MB）。zip は大きさの 20 倍まで展開されることがあります。 |
| `--running-app` | 起動中の ibisOffice のウィンドウで開いている文書も（未保存の変更ごと）使います。「ibisOffice で開いている文書」を参照。`--http` とは併用できません。 |
| `--tool-categories` | 222 ツールすべてを一度に保持できないクライアント向けに、`tools/list` ではカテゴリー検索の 2 ツール（`app_list_tool_categories`・`app_list_category_tools`）だけを返します。`app_list_category_tools` で見つけた各ツールは、そのまま名前で呼び出せます。 |
| `--http <ポート>` | 標準入出力の代わりに `http://127.0.0.1:<ポート>/mcp` で待ち受けます。ポートは必須です（既定はありません）。主に OpenAI の Secure MCP Tunnel 用です（[ChatGPT のウェブ版と接続する](#chatgpt-のウェブ版と接続する)）。ローカルのクライアントには標準入出力を使ってください。 |
| `--allow-origin <オリジン>` | `--http` のとき、このオリジンのウェブページからの呼び出しを受けます。何度でも指定できます。`Origin` ヘッダーの無い呼び出しと、`127.0.0.1`・`localhost` のページからの呼び出しは、いつでも受けます。 |
| `--call <ツール>` | ツールを 1 回だけ呼び、結果を JSON で標準出力に書いて終了します（エラーのときは終了コードが 0 以外で、標準エラー出力に `コード: メッセージ` を書きます）。終了後は何も開いたままになりませんので、`document_id` は次の実行には引き継がれません。`--http` とは併用できません。 |
| `--args <JSON>` | `--call` のとき、ツールの引数を JSON のオブジェクトで指定します（既定は `{}`）。 |
| `--folder <フォルダー>` | `--call` のとき、引数 `folder`（相対パスの基準にする許可フォルダー）を指定します。 |
| `--revision <種類>` | `--call` のとき、引数 `revision.kind` を指定します（`working-tree`・`git`・`open-document`。MCP の値の `_` を `-` にしたものです）。 |
| `--commit <sha>` | `--call` のとき、引数 `revision.commit`（Git のコミットの SHA。16 進数で、ブランチやタグの名前は不可）を指定します。 |
| `--expected-revision <値>` | `--call` のとき、引数 `expected_revision`（変更の元にする状態。保存のときは `file_sha256`）を指定します。文書がその状態でなければ拒否されます。 |
| `--mcp-dlp-mode <モード>` | 機密文書に対する MCP DLP モード（`block_confidential` 既定: 機密文書の読取を拒否、`mask_pii_on_read`: PII・認証情報を自動マスクして返却、`allow_all`: 許可）。 |
| `--allow-confidential-mcp` | `--mcp-dlp-mode allow_all` の短縮指定。機密文書の MCP 読取ガードを解除します。 |

設定する環境変数はありません。

### コマンドラインから 1 つのツールを呼ぶ

`--call` を使うと、MCP のクライアントなしでツールを 1 回呼べます。スクリプトに便利です。`--allow-dir` と `--read-only` のルールは同じです。

```bash
# ibisOffice のバージョン
ibisOffice --mcp --call app_get_version

# ファイルを開き、その説明（document_id・種類・revision など）を表示する
ibisOffice --mcp --allow-dir ~/Documents --call app_open_document --args '{"path":"report.docx"}'

# 同じファイルの、ある Git のコミットの時点のもの（読み取り専用）
ibisOffice --mcp --allow-dir ~/Documents --call app_open_document --args '{"path":"report.docx"}' --revision git --commit 3f9c2ab
```

`--call` は 1 回ごとに別の実行で、終了後は何も開いたままになりません。`document_id` を取るツール（`docx_get_text` など。引数は `document_id`・`format` など）は、同じサーバーで開いた文書が必要なので、標準入出力の MCP のクライアントから使ってください。

### 読んだバージョンと、古い状態への編集の拒否

読み取りの結果の `revision` に、読んだバージョンが入ります。`kind`（`working_tree`・`git`・`open_document`）、Git から読んだときの `commit`、ファイルの `file_sha256` です。開いた文書の状態（`state`）は、編集のたびに変わります。文書を変えるツールとファイルを保存するツールは `expected_revision` を受け付けます。前の結果が返した `state`（`app_save_document` では、読んだファイルの `file_sha256`）を渡すと、文書やファイルがそのバージョンでなくなっているときは `revision_mismatch` で拒否され、何も変わりません。読み直して、変更をやり直してください。

### リモートの GeoTIFF をプレビューする

コマンドラインから HTTPS の COG を読み込み、画像と座標情報を Markdown に書き出せます。STAC Item を指定すると日時・範囲・配布元も記録します。複数の GeoTIFF アセットがある場合は `--asset` でキーを選びます。

```sh
ibisOffice --mcp --preview-cog 'https://example.org/raster.tif' > preview.md
ibisOffice --mcp --preview-cog --stac 'https://example.org/item.json' --asset red > preview.md
```

Windows では `ibisOffice-mcp.exe --preview-cog` を使います。生成した Markdown は ibisOffice で開けます。この操作では指定した配布先に接続し、サーバーの HTTP Range 応答を使って TIFF の必要な範囲を取得します。

## Coding agent と設定を共有する

リポジトリの [ibis-office スキル](../.agents/skills/ibis-office/SKILL.md) は、ディスク上の文書と起動中の GUI を操作する手順をまとめています。`.agents/skills/ibis-office/` をフォルダーごとクライアントのスキル探索先に置くと、接続例とサンプルも一緒に使えます。 [Codex・OpenCode・Claude Code の接続例](../.agents/skills/ibis-office/references/mcp-setup.md)

プロジェクトで共通の指示は `AGENTS.md`、繰り返す手順は `SKILL.md`、判定基準などの資料は `references/`、配布するひな形や入力データは `assets/` に置けます。OKF を使う場合、指標定義などのコンセプトは通常の Markdown として共有できます。クライアント設定は使うクライアントの形式で管理します。

[月次帳票の点検例](../.agents/skills/ibis-office/references/monthly-report.md) では、同梱の合成 CSV を既存の読み取り専用 MCP ツールで検査します。定型依頼と資料は、対応クライアントから MCP Prompts と MCP Resources でも参照できます。

## アクセスするフォルダーを許可する

既定では、ファイルにアクセスできません。フォルダーごとに `--allow-dir` で指定します（例：`--allow-dir ~/Documents --allow-dir ~/Work`）。ファイルを開く・書くことができるのは、その実際のパス（リンクをたどり、`..` を解いたもの）が許可したフォルダーの下にあり、拡張子が docx・docm・dotx・xlsx・xlsm・pptx・pptm のときだけです（書き出しは .pdf と .png を書きます）。`--read-only` を付けると、読めるだけで何も変えられません。

## ツール

sorane 独自ツールの名前は上流の命名規則にそろえて変更しました。新旧の対応は [mcp-tool-renames.md](mcp-tool-renames.md) にあります。

`app_open_document` でファイルを開くと `document_id` が返り、ほかのツールに渡します。読んで、編集して、`app_save_document` で保存します。長さの単位はポイントです。ツールの 1 回の呼び出しが、元に戻す 1 回分です。

| 区分 | ツール |
|---|---|
| アプリ（全形式） | `app_get_version`、`app_list_tool_categories`、`app_list_category_tools`（10 カテゴリー検索。`--tool-categories` 指定時は `tools/list` にこの 2 つだけを返す）、`app_list_documents`、`app_list_window_documents`、`app_open_document`、`app_add_document`（新しい空の `.docx`・`.xlsx`・`.pptx`・`.vsdx` を作成）、`app_get_document_info`、`app_save_document`（Marp のデッキを Markdown の `.md` に保存するとき、図形を動かしたなど Markdown に書けない編集があると、コード `marp_edits_lost` で断ります。`allow_loss: true` で書き、失われたものを `warnings` に出します。`.pptx` に保存すれば全部残ります）、`app_close_document`、`app_export_document`（PDF・`pdfa-2b`・`pdfa-3b`・`pdf-ua-1`・`pdfa-2a` またはページごとの PNG）、`app_export_office_file`、`app_export_tls_cbom`、`app_export_cbom_plan`、`app_export_cbom_check`、`app_export_cbom_rollup`、`app_export_cbom_dependency_paths`、`app_export_signed_document_audit`（PQC／CBOM 移行支援プリミティブ）、`app_undo_document`、`app_redo_document`、`app_list_folder_files`（許可フォルダー内のファイル一覧）、`app_get_folder_file`（許可フォルダー内のテキストファイル読込）、`app_get_document_markdown`（PDF・一太郎・OASYS・HWP・WPD・UOF・EPUB・DICOM・ODF・Office の Markdown 抽出）、`app_get_pdf_text`（PDF の本文抽出）、`app_get_pdf_ua_report`（PDF の PDF/UA の構造・メタデータの 8 つの要件）、`app_list_pdf_redaction_candidates`（PDF の中の個人情報と指定の語句を、ページと矩形つきで探す。PDF は変えない）、`app_export_redacted_pdf`（消した文字が残っていないことを確かめた、元に戻せない黒塗りの PDF の写しと、任意で監査の JSON。元の PDF は変えない）、`app_export_markdown_comparison`（2 つの Markdown を比べ、Word の変更履歴つきの `.docx` にする）、`app_export_structured_markdown`（`.docx` を画像のファイルつきの Markdown に。変更履歴は CriticMarkup・承諾・却下から選ぶ。見出しの繰り上げも）。`--running-app` のときは、ウィンドウの AIアシスタント：`app_get_assistant_status`、`app_add_assistant_prompt`、`app_get_assistant_result`（[ibisOffice で開いている文書](#ibisoffice-で開いている文書)を参照） |
| CAD・BIM・GIS | `app_get_document_markdown` と `app_get_document_structure` で、DXF・SXF（`.sfc`・`.p21`）・JWW・IFC・CityGML・基盤地図情報 GML・GeoTIFF・GeoJSON・Shapefile／DBF・Shapefile ZIP・GTFS ZIP・KML／KMZ・GPX を抽出できます。SXF `.p21` はヘッダー情報を返します。 |
| Word（.docx） | 読む：`docx_get_outline`、`docx_get_text`（Markdown またはプレーンテキスト）、`docx_list_paragraphs`、`docx_get_paragraph`、`docx_list_tables`、`docx_get_table`、`docx_list_styles`（各スタイル自身の書式つき）、`docx_find_text`、`docx_get_page_setup`（セクションごとの用紙・余白・段組み・文字の方向・グリッド・ヘッダーとフッター、透かしとページの色）、`docx_list_comments`、`docx_list_revisions`、`docx_list_shapes`、`docx_list_content_controls`、`docx_list_hyperlinks`、`docx_list_accessibility_issues`（WCAG 2.1 AA の問題：代替テキスト・見出し・リンク・表の見出し・コントラスト・タイトルと言語）。`docx_get_paragraph` は段落の書式・リスト・リンク・フィールド・ブックマーク・コメントも返し、`app_get_document_info` は文書のプロパティも返します。編集：`docx_insert_text`、`docx_delete_text`、`docx_replace_text`、`docx_set_paragraph_text`、`docx_set_run_format`、`docx_set_paragraph_style`、`docx_insert_table`、`docx_set_table_cell`、`docx_insert_paragraph`、`docx_insert_picture`（PNG・JPEG）、`docx_set_paragraph_format`、`docx_set_paragraph_alignment`、`docx_set_page_setup`（最後のセクション）、`docx_set_hyperlink`、`docx_set_track_changes`、`docx_set_document_properties`、`docx_set_page_color`、`docx_set_numbering`、`docx_insert_table_rows`、`docx_delete_table_rows`、`docx_insert_table_columns`、`docx_delete_table_columns`、`docx_delete_table`、`docx_set_table_format`、`docx_set_table_borders`、`docx_insert_page_break`、`docx_insert_page_number`、`docx_insert_field`、`docx_insert_content_control`、`docx_set_header`、`docx_set_footer`、`docx_add_comment`、`docx_delete_comment`、`docx_apply_revisions`（承諾または拒否）、`docx_merge_table_cells`、`docx_split_table_cell`、`docx_insert_text_box`、`docx_insert_shape`、`docx_set_shape_properties`、`docx_set_picture_properties`、`docx_set_watermark`、`docx_list_charts`、`docx_insert_chart`（`data`・`series_in`・`title`・`legend` を指定）、`docx_set_chart_data`、`docx_set_table_of_contents`（ページ番号は入りません。Microsoft Word とウィンドウがファイルを開くときに付けます）、`docx_set_picture_wrap` |
| Excel（.xlsx） | 読む：`xlsx_list_sheets`（非表示のシート・保護）、`xlsx_get_used_range`（非表示の行・列）、`xlsx_get_cells`（`kind: "format"` でフォント・色・罫線・配置）、`xlsx_find_text`、`xlsx_find_machine_readability_issues`、`xlsx_get_formula_trace`、`xlsx_list_sheet_rules`、`xlsx_list_pivots`、`xlsx_list_query_reports`、`xlsx_get_sheet_view`、`xlsx_list_names`、`xlsx_list_cell_styles`、`xlsx_list_validations`、`xlsx_list_conditional_formats`、`xlsx_list_tables`（テーブルとオートフィルター）、`xlsx_list_comments`、`xlsx_list_hyperlinks`、`xlsx_get_page_setup`、`xlsx_list_charts`、`xlsx_list_shapes`（図形と画像。塗り・線・画像の透明度つき）、`xlsx_list_accessibility_issues`（WCAG 2.1 AA の問題：代替テキスト・シート名・表の見出し・リンク・コントラスト・タイトルと言語）。編集：`xlsx_set_cells`（`=` で始まる文字列は数式）、`xlsx_clear_cells`、`xlsx_set_format`（取り消し線・インデント・文字の回転・縮小・ロック・非表示・セルのスタイルも）、`xlsx_set_borders`、`xlsx_show_sheet`、`xlsx_hide_sheet`、`xlsx_show_rows`、`xlsx_hide_rows`、`xlsx_show_columns`、`xlsx_hide_columns`、`xlsx_set_freeze_panes`、`xlsx_set_sheet_view`、`xlsx_set_page_setup`、`xlsx_set_protection`（パスワードは受けない）、`xlsx_set_calculation`、`xlsx_set_document_properties`、`xlsx_copy_cells`、`xlsx_move_cells`、`xlsx_replace_text`、`xlsx_copy_sheet`、`xlsx_add_name`、`xlsx_delete_name`、`xlsx_set_validation`、`xlsx_set_range_validation`、`xlsx_clear_validation`、`xlsx_add_conditional_format`、`xlsx_delete_conditional_format`、`xlsx_set_auto_filter`、`xlsx_set_table`、`xlsx_set_hyperlink`、`xlsx_add_comment`、`xlsx_delete_comment`、`xlsx_remove_duplicates`、`xlsx_apply_subtotal`、`xlsx_insert_chart`、`xlsx_insert_linked_chart`、`xlsx_set_chart`、`xlsx_delete_chart`、`xlsx_insert_pivot_table`、`xlsx_refresh_pivot_table`、`xlsx_set_query_report_checks`、`xlsx_add_sheet`、`xlsx_delete_sheet`、`xlsx_rename_sheet`、`xlsx_move_sheet`、`xlsx_insert_rows`、`xlsx_insert_columns`、`xlsx_delete_rows`、`xlsx_delete_columns`、`xlsx_set_size`、`xlsx_merge_cells`、`xlsx_unmerge_cells`、`xlsx_sort_range`、`xlsx_calculate_workbook`、`xlsx_insert_shape`（テキストボックス・基本図形・線）、`xlsx_set_fill`、`xlsx_set_line`、`xlsx_set_picture_properties`（図形と画像の透明度）。SQL のクエリ（デスクトップ版だけ。Web 版には無い）：`xlsx_list_sql_queries`、`xlsx_add_sql_query`、`xlsx_refresh_sql_query` |
| SQLite（.sqlite、.sqlite3、.db）、Access（.mdb、.accdb）、OPC DB（.mdbx）、dBase（.dbf）、固定長（.dat、.txt）、BSON（.bson）、テンソル（.npy、.npz、.safetensors）、ESE（.edb、.sdb）、Outlook（.ost、.pst）およびレガシー XML（.dxl、.xml） | 読む：`app_list_sqlite_tables`、`app_get_sqlite_table_schema`、`app_get_sqlite_dataset_schema`、`app_get_sqlite_row_counts`、`app_get_sqlite_query_result`、`app_get_jet_schema`、`app_get_jet_migration_markdown`、`app_get_jet_vba`、`app_get_jet_vba_javascript`、`app_get_jet_form`、`app_export_jet_bundle`、`app_get_jet_sqlite_verification`、`app_get_dbf_schema`、`app_get_fixed_width_rows`、`app_get_bson_schema`、`app_get_tensor_info`、`app_get_ese_schema`、`app_list_pst_folders`、`app_get_legacy_xml_structure`。編集・書き出し：`app_apply_sqlite_statements`、`app_export_jet_sqlite`、`app_export_jet_attachments`、`app_export_jet_html`、`app_export_jet_reports_html`、`app_export_database_xlsx`、`app_export_database_web_app`、`app_export_database_mdbx`、`app_apply_xlsx_to_sqlite`、`app_export_dbf_sqlite`、`app_export_fixed_width_sqlite`、`app_export_bson_sqlite`、`app_export_ese_sqlite`、`app_export_pst_sqlite`、`xlsx_insert_sqlite_query_table`、`xlsx_refresh_query_table`、`xlsx_refresh_query_reports` |
| 建築確認申請（JSON・ICBA XML・XLSX・IFC） | 検証・変換・抽出：`app_validate_building_confirmation`、`app_convert_icba_building_xml`、`app_inspect_building_ifc`。XLSX 差し込み書き出し：`app_prefill_building_xlsx` |
| PowerPoint（.pptx） | 読む：`pptx_list_slides`、`pptx_get_slide`、`pptx_get_shape_text`、`pptx_get_notes`、`pptx_list_layouts`、`pptx_get_theme`、`pptx_list_comments`、`pptx_get_transition`、`pptx_get_table`、`pptx_list_animations`、`pptx_list_hyperlinks`、`pptx_list_accessibility_issues`（WCAG 2.1 AA の問題：スライドのタイトル・代替テキスト・表の見出し・リンク・コントラスト・動画の字幕・読み上げの順・タイトルと言語）。編集：`pptx_set_shape_text`、`pptx_replace_text`、`pptx_set_run_format`、`pptx_set_notes`、`pptx_add_slide`、`pptx_delete_slide`、`pptx_move_slide`、`pptx_set_frame`、`pptx_insert_shape`（テキスト ボックス）、`pptx_set_fill`、`pptx_set_line`、`pptx_arrange_shapes`、`pptx_set_shape_properties`、`pptx_set_paragraph_format`、`pptx_set_text_frame`、`pptx_copy_shape`、`pptx_group_shapes`、`pptx_ungroup_shapes`、`pptx_copy_slide`、`pptx_set_slide_properties`、`pptx_set_slide_size`、`pptx_set_transition`、`pptx_delete_animation`、`pptx_set_header_footer`、`pptx_set_document_properties`、`pptx_insert_table`、`pptx_set_table_cell`、`pptx_insert_table_rows`、`pptx_delete_table_rows`、`pptx_insert_table_columns`、`pptx_delete_table_columns`、`pptx_set_table_borders`、`pptx_delete_table`、`pptx_add_animation`、`pptx_add_comment`、`pptx_align_shapes`、`pptx_insert_chart`、`pptx_set_chart_data`、`pptx_list_charts`、`pptx_insert_connector`（図形の接続点につなぐ。直線・カギ線・曲線）、`pptx_set_theme`、`pptx_insert_picture`（PNG・JPEG）、`pptx_delete_shape`、`pptx_set_picture_properties`（画像の透明度）、`pptx_set_hyperlink`（図形や文字列への URL・スライド内リンク）、`pptx_replace_slide_markdown`（単一スライドを Marp Markdown 断片で差し替え）、`pptx_add_slides_from_folder`（許可フォルダー内の Markdown・OKF ノートから決定論的に Marp プレゼンテーションを自動生成。隠しファイル・シンボリックリンク・バイナリ・下書き・機密名を除外し PII プリフライトを実行）。検査・書き出し：`pptx_get_slide_layout`、`pptx_get_slide_image`、`pptx_export_handout`（プレゼンテーションや `:::handout` を含む Marp デッキを配布資料 `.docx` に書き出す） |
| Vault オントロジー・Live Base（フォルダ横断） | 読む：`app_get_vault_ontology_summary`、`app_query_vault_base`、`app_get_vault_entity_clusters`、`app_get_vault_data_health`、`app_get_vault_lineage`、`app_list_vault_ontology_actions`、`app_export_vault_ontology_jsonld`、`app_prepare_vault_extraction_schema`、`app_query_vault_sql`。編集・書き出し：`app_apply_vault_crosswalk_alias`、`app_unify_vault_entity_variants`、`app_apply_vault_sidecar_extraction`、`app_execute_vault_ontology_action`、`app_export_vault_base_xlsx` |

AccessをSQLiteに変換する `app_export_jet_sqlite` は、元ファイルのSHA-256、表ごとの出力件数・読み飛ばし件数、未選択の表、リンクテーブル情報を返します。任意の `report_output` に新しい `.json` パスを指定すると、値照合を含むレポートも保存します。`app_get_jet_sqlite_verification` でも照合できます。`value_status` が `unverified` の場合は、主キーなし、照合上限、未対応の値などがあり、行数の一致だけで完全性を判断できません。バイナリ・添付本体は別途抽出してください。

Vault オントロジー・Live Base ツール群（14 ツール）は、`--allow-dir` で許可されたフォルダを `vault_dir` に指定して動作します。Markdown・PDF・DOCX・XLSX・PPTX・JTD 等をフォルダ横断でスキャンし、Instant Base／Base 定義（`*.base.md` / `.base`）のクエリ評価、日本語法人格正規化によるエンティティ名寄せ（Golden Record と衝突検出）、Data Health 監査、Mermaid 対応の Data Lineage 抽出、AI 補助サイドカー抽出（スキーマ＆プロンプト生成→差分レビュー承認）、OKF `type: ontology-action` の実行（Binding IR プレフィル JSON・Markdown レポート・Marp スライドデッキ・XLSX 生成）、Schema.org / Dublin Core 互換 JSON-LD 出力、さらに Turso インメモリ SQL による `vault_objects` / `vault_props` / `vault_entities` × 外部 CSV の JOIN クエリ（`app_query_vault_sql`）を行えます。ファイル変更系では、`app_unify_vault_entity_variants`・`app_apply_vault_sidecar_extraction`・`app_execute_vault_ontology_action` は既定で `dry_run: true`（変更計画・成果物のプレビューのみ）、成果物書き出し系は既存ファイルの上書き禁止ガード付きで安全に実行できます（設計詳細：[live-base-dynamic-ontology.md](design/live-base-dynamic-ontology.md)）。

`xlsx_insert_linked_chart` は、元データの `sheet` と、配置先の `destination_sheet`・`anchor`（例 `F2`）を指定します。見出しを含む `range` または明示的な `series` を渡せます。作成したグラフは元のセルを参照します。

`xlsx_find_machine_readability_issues` は、機械可読性の確認候補をシート名・種類・A1範囲で返します。`sheet` を省略すると非表示設定のない全シートを調べます。続きは `next_offset` を `offset` に渡して取得します。

`xlsx_get_formula_trace` は対象の `sheet` と1セルの `cell`（A1形式）を受け取り、`direction` に `precedents`（参照元）または `dependents`（参照先）を指定します。表示されるシート・数式を対象に、静的に解決できる直接参照をシート名と範囲で返します。`INDIRECT` などで実行時に決まる参照や外部ブック参照は対象外です。続きは `next_offset` を `offset` に渡します。

`xlsx_list_sheet_rules` はシートの入力規則と条件付き書式を一覧にします。`range` に A1 形式の範囲を指定すると、重なるルールを絞り込めます。各ルールは適用範囲をすべて返します。`kind` には `validation` または `conditional_formatting` を指定でき、続きは `next_offset` を `offset` に渡します。条件付き書式は条件と評価優先順位を返します。カラースケールやデータバーなどの表示ルールは種類を確認できます。

`xlsx_set_range_validation` は A1 形式の `range` 内の入力規則を置き換えます。`type` が `list` の場合、`formula1` に `"未着手,完了"` のような引用符付きの選択肢、同じシートの範囲参照、または定義名を指定します。`whole`（整数）と `decimal`（小数）では `formula1` と `formula2` に下限と上限を指定し、両端を含みます。`custom` では `formula1` に条件式を指定します。相対参照の起点は範囲の左上セルです。`xlsx_clear_validation` はセルの内容を維持したまま、指定範囲の入力規則を解除します。

`app_list_sqlite_tables` は、許可フォルダ内の単独で開ける SQLite ファイルを `path` に指定してテーブルを一覧にします。取得したテーブル名を `table` に渡すと、`app_get_sqlite_table_schema` で列の宣言型や主キーを確認でき、`app_get_sqlite_row_counts` で件数を集計できます。`group_by` には列名を指定でき、NULL も一つのグループになります。`limit` は返すグループ数の上限です（既定25、最大100）。すべてのグループが返ったかは `truncated` で確認できます。デスクトップの表計算アシスタントでは、パネルで SQLite ファイルを選ぶと同じ操作を会話から使えます。

`app_get_sqlite_row_counts` の `filters` には最大16個の条件を指定でき、すべてに一致する行を集計します。各条件に `column` と `operator` を指定します。`eq`、`ne`、`lt`、`le`、`gt`、`ge` では文字列または数値の `value` を渡します。`is_null` と `is_not_null` では `value` を省略します。比較には SQLite の型と NULL の規則が適用され、結果には使用した条件が含まれます。

`app_get_sqlite_query_result` は単一の `SELECT` または `WITH … SELECT` と、任意の位置パラメータ `params` を受け付けます。SQL、パラメータ、列名、行、打ち切りフラグ `truncated` を返します。プレビューは既定50行、最大1,000行で、応答サイズにも上限があります。クエリ実行の上限は3秒です。

CSV・Parquet・Arrow IPC・JSON Lines・Avro・SQLite のテーブルを一緒に調べるには、`app_get_sqlite_query_result` または `xlsx_insert_sqlite_query_table` に `datasets` を渡します。各要素にファイルの `source` とSQLで使うテーブル名 `alias` を指定し、SQLiteの場合は元の `table` 名も渡します。この形式では `path` を省略します。例えばSQLiteの表を `facts`、CSVを `labels` として登録し、`SELECT * FROM facts JOIN labels USING (code)` と書けます。内蔵アシスタントでは複数ファイルをまとめて選び、`source` に選択順のファイル番号を使います。

SQLを書く前に、同じ `datasets` を `app_get_sqlite_dataset_schema` に渡すと、別名・形式・SQLから見える列名と格納型を確認できます。列順は読み込み時の列選択と一致します。CSV列は `TEXT`、SQLite列は行ごとに格納型が変わり得るため `DYNAMIC` と返します。SQLiteの宣言型とキーは `app_get_sqlite_table_schema` で確認できます。JSON Linesは最大32 MiBを走査して型を推定します。データ行は返しません。

`app_get_dataset_join_check` に2つの `datasets` と、両側の `alias`、対応順の `keys` を渡すと、複合キーの重複、NULL、相手のない行、内側結合で増殖する行と結合件数が分かります。文字列の識別子は数値と区別し、値そのものは返しません。集計前に、分母や金額の重複計上を点検できます。

Parquet では `columns` に読み込む列の正確な名前を順番に指定できます（例 `["code", "amount"]`）。選ばなかった列は、入れ子列も含め、入力セル数の上限を適用する前に読み飛ばします。省略すると全列を読み込みます。列の選択はクエリ帳票に保存し、更新時にも使います。

Arrow IPC のファイル・ストリーム（`.arrow`、`.ipc`、`.feather`）も `columns` による列選択と帳票への保存に対応します。SQL データセットでは UTF-8 文字列配列を JSON テキストとして取り込み、空配列や配列内の null を保持します。`json_each` で展開できます。辞書エンコードは未対応です。デコード量と選択結果のセル数・テキスト量には上限があり、Turso は結果をメモリ上に読み込みます。

JSON Lines（`.jsonl`、`.ndjson`）は先にフィールドと型を調べ、その後に行を順次読み込みます。欠損は NULL、配列・オブジェクトは JSON テキストです。Avro（`.avro`）はオブジェクトコンテナのレコードをブロック単位で読み込み、表計算の取り込みと同じスカラー型と NULL 許容型に対応します。どちらも `columns` で列を選べ、帳票に保存します。

SQL のデータセットでは、Parquet の標準形式で記録された UTF-8 文字列の配列を JSON テキストとして扱います。SQL の NULL、空配列、配列内の null、重複、要素順を保持します。`json_each` で配列を展開できます。元の行単位で金額を集計する場合は、`EXISTS (SELECT 1 FROM json_each(f.tags) j WHERE j.value = ?)` で元の行を絞り込みます。配列を条件に使う場合は SQL 側で指定します。JSON テキストはデータセットのテキスト量の上限に数えます。

Parquet の `where` には、最大16列の条件を指定できます。値を直接指定すると完全一致になります。すべての条件に一致する行を取り込みます（例 `{"year": "2026", "submitted": true}`）。JSON の null は欠損値に一致します。文字列を数値へ変換せず、列の型に従って照合します。条件に使う列は `columns` から省けます。必要列を走査し、条件に一致した出力のセル数とテキスト量だけを入力上限に数えます。条件はクエリ帳票に保存され、更新時にも使われます。

範囲指定は `{"amount": {"gte": 100, "lt": 200}}` のように記述します。演算子は `gt`（より大きい）、`gte`（以上）、`lt`（未満）、`lte`（以下）です。複数の境界はすべて満たす必要があります。数値は数値順、文字列は辞書順で比較し、欠損値は範囲条件に一致しません。

符号付き整数や文字列について、並び順が一致する正確な最小値・最大値の統計があり、条件に合う行が存在しないと判断できる場合は、その行グループを読み飛ばします。確定した欠損件数も利用します。利用できる統計がないグループは走査し、読み込んだ行には引き続き条件を適用します。

CSVはカンマ区切り、先頭行が見出しで、値を文字列として扱うため先頭ゼロと空文字が残ります。ParquetとSQLiteのNULLは保持します。既存リーダーの精度を超える整数はエラーになります。最大8件、合計10万セルまでを、呼び出しごとにメモリ上のデータベースに取り込みます。

同じSQLとパラメータを `xlsx_insert_sqlite_query_table` に渡し、出力先の `document_id`、`destination_sheet`、左上セル `anchor` を指定すると、空いている場所に名前付きのExcelテーブルができます。出力上限は10,000行、100,000セル、4 MiBです。結果全体が収まる場合に表を作ります。空欄や重複する列名にはSQLで別名を付け、大きな整数は必要に応じて文字列に変換してください。

`xlsx_insert_pivot_table` では元の `sheet` と返された `table` 名、または見出し付きの `range` を指定できます。配置先は `destination_sheet` と `anchor`、行・列フィールドは `rows` と `columns` で指定します。`values` には `{"field":"業務ID","aggregate":"count"}` のようにフィールド名と集計方法を渡します。レコード件数を数えるには空欄のないID列を使います。内蔵アシスタントでは表出力とピボット作成を確認用の下書きに積みます。出力した表には実行時点の結果が入ります。

`xlsx_list_pivots` は `sheet` 上のピボットの配置範囲、参照元、フィールド構成を返します。続きは `next_offset` を使います。`xlsx_refresh_pivot_table` に `sheet` と `pivot` 名を指定すると、ブック内の元データから再集計し、連動するピボットグラフも更新します。更新後の範囲が既存のデータに重なる場合は処理を中止します。

`xlsx_insert_sqlite_query_table` で作成した表には、SQL・パラメータ・元ファイルの名前と形式をブック内に記録します。`xlsx_list_query_reports` で更新できる表と元ファイルの順序を調べられます。`table` を指定すると保存済みの定義を確認できます。`xlsx_refresh_query_table` には `document_id`、`table`、保存時の順序に合わせた `sources` を渡します。MCPでは許可フォルダ内のファイル、内蔵アシスタントでは選択したファイルの番号を指定します。更新には毎回、元ファイルの明示的な指定が必要です。

更新は表のデータをその場で入れ替え、テーブル名を参照するピボットと連動グラフを更新します。すべてまとめて取り消せます。正常に0件になった場合は、見出しを残して前回の明細を消去します。見出しが変わった場合や更新範囲に別のデータがある場合は中止します。内蔵アシスタントでは下書きで確認できます。

`xlsx_refresh_query_reports` は、複数のレポートを一括で確認・更新します。`bindings` で保存時のファイル名に今回のファイルを割り当てます。例えばMCPでは `{"monthly.csv":"/data/next.csv"}`、内蔵アシスタントではパスの代わりに選択したファイル番号を指定します。同じ保存名を参照するレポートは割り当てを共有します。`tables` を省略すると全件が対象になり、1回に更新できるのは12件までです。`preview: true` でブックを変更せずに更新前後の行数と配置の衝突を確認できます。適用時にクエリを再実行し、すべてを一度に取り消せる形で反映します。途中で失敗した場合は対象の表名を返し、ブックへの反映を中止します。

帳票にはSQLが使った入力の列名と型を保存します。個別更新と一括更新の結果に `schema_changes`（代表20件まで）と `schema_change_count`（全件数）が出る場合があります。列の追加・削除・型変更は警告として扱い、既存のSQLと検証チェックが通れば更新できます。比較基準は適用が成功したときだけ更新され、既存帳票では最初に適用できた入力が基準になります。スタンドアロンSQLiteでは通常テーブルの宣言型、登録式のデータセットではSQLへ渡す列と型を比較します。帳票定義の保存上限に収まらない場合は、更新時に `input_schema_status: "unavailable"` を返します。

一括更新では、参照元と列指定が同じ帳票が DB を共有します。Arrow IPC・JSON Lines・Avro のファイル合計が 8 MiB を超える場合やメモリ取り込みの上限に達した場合は、一時ディスク DB へ順次転写します。同じグループの他形式も、従来の入力上限内で結合できます。小さい入力はメモリ DB を共有します。`arrow_disk: true` で同一の Arrow 入力を明示的にディスクへ転写することもできます。準備後に一時 DB は削除します。プレビューした内容を元ファイルの再読み込みなしで適用するには、同じ接続で `snapshot_id` と `document_id` だけを指定します。ID は一度だけ使えます。ブックの変更や新たな一括更新の要求があれば、プレビューをやり直します。

`metrics` に `{"table":"QueryResult1","column":"件数"}` のように比較する表と数値列を指定すると、合計の前回値 `previous`、今回値 `current`、差 `delta`、増減率 `percent_change` が返ります。空セルやNULLは合計に加えず、文字列などの非数値がある列はエラーになります。増減率の分母は前回値の絶対値で、前回値が0の場合はNULLになります。

`xlsx_set_query_report_checks` に保存済みレポートの `table` と `checks` を渡すと、レポートごとに最大4件の検証を登録できます。各検証に `name` と読み取り専用の `sql` を指定し、必要に応じて `params` と許容上限 `max` を渡します。SQLは0以上の整数を1つ返す必要があります。左結合でマスタ未登録の件数を数えたり、重複するキーの件数を数えたりできます。検証と本集計は同じ入力を使います。一括プレビューは検出件数を返し、上限を超えたときは `blocked` を返します。適用時に上限を超えると、個別更新も一括更新全体も中止します。`max` を省略すると件数の確認だけを行い、空の `checks` を渡すと検証を解除できます。

明細 `facts` とマスタ `labels` の結合漏れで更新を止めるには、次のSQLをチェックに登録し、`max` を `0` にします。本集計と同じ結合条件で、マスタに対応する行がない明細を数えます。

```sql
SELECT count(*)
FROM facts AS f
WHERE NOT EXISTS (SELECT 1 FROM labels AS l WHERE l.code = f.code)
```

チェックで更新が止まったら、`app_get_sqlite_query_result` に次のSQLと `limit: 20` を渡します。`datasets` には更新時と同じファイルを指定し、別名・列指定・絞り込みは保存済み帳票にそろえます。未一致の明細をキーとSQLiteの格納型ごとに集計できます。

```sql
SELECT f.code AS unmatched_key, typeof(f.code) AS key_type, count(*) AS occurrences
FROM facts AS f
WHERE NOT EXISTS (SELECT 1 FROM labels AS l WHERE l.code = f.code)
GROUP BY f.code, typeof(f.code)
ORDER BY occurrences DESC, key_type, unmatched_key
LIMIT 20
```

同じSQLをチェックの `diagnostic: {"sql":"…","params":[]}` に保存すると、一括プレビューの `checks[].diagnostic` に例を表示できます。チェックと同じSQLセッションで実行し、上限を超えたチェック、または件数が正の情報表示用チェックが対象です。最大20行かつ2 KiBの結果を返します。診断が失敗しても、更新可否はチェック件数と上限で決まります。

結果をマスタ側のキーと照合します。例えば未一致が整数の `1` で、マスタ側が文字列の `001` なら、型や表記の違いを確認できます。診断は元ファイルを読み直すため、失敗時の状態を再現するにはファイルを編集・差し替えする前に実行します。

デスクトップ版の **データ → クエリと接続 → SQLレポートの更新** でも、更新するレポート、元ファイル、比較する数値列を指定できます。プレビュー前に、登録済みチェックの名前・許容上限・診断の有無を確認できます。**チェックのSQLを表示**を押すと、件数チェックと診断のSQLを確認できます。更新時はプレビューで確認した内容を反映します。

ツールはメニューのコマンドと 1 対 1 で対応してはいません。読み取りと、よく使う編集をそろえたもので、形式が違っても同じツール名です。`--read-only` のときは、読み取りツールだけが利用できます。

`docx_find_text` と `docx_replace_text` は、テキスト ボックスの中も探します。そこで見つけた場所は `text_box_matches` に入ります。変更履歴の記録中は、テキスト ボックスの中の文字は変えず、`warnings` に `text_box_not_recorded` が出ます。`docx_list_revisions` は、ヘッダー・フッター・脚注・文末脚注の変更も返します（`part`）。

書式の引数（`bold`・`size`・`color`・`font`・`fill` など）は、省くと変えません。`null` を渡すとその書式を取り除き、スタイルに従う状態に戻します。`font` は、フォント名、`{ "latin", "east_asian", "complex_script" }`、または `{ "theme": "major" | "minor" }`（テーマの見出し用・本文用のフォント。セルや文字には、そのときテーマが示すフォント名が書かれ、結果の `warnings` に出ます）のどれかです。色は `"#RRGGBB"` または `{ "theme": 名前, "brightness"? }` で、名前には `hyperlink`・`followed_hyperlink` も使えます。テーマ色は docx・xlsx・pptx（文字と塗り）のどれでもテーマへの参照のまま保たれ、テーマを変えると色が追従します。pptx の `brightness` は Office の `TintAndShade` と同じく `lumMod`・`lumOff` で書かれ、読み取りは `{ "theme", "brightness", "resolved" }`（`resolved` は解決した `#RRGGBB`）を返します。

### PDF ページ操作と墨消し（`pdf_*`）

- `pdf_get_info`: ページ数、各ページのサイズ（pt）・回転角、暗号化、リビジョン数、電子署名数を取得します。
- `pdf_merge`: 複数の PDF ファイルを指定順に結合して 1 つの PDF に書き出します。
- `pdf_transform_pages`: 1 始まりのページ指定で抽出・並び替え・削除（未指定ページのオブジェクトを完全除去）・90 度単位の回転を行います。
- `pdf_split`: 1 始まりのページ番号グループごとに複数の PDF ファイルへ分割します。
- `app_list_pdf_redaction_candidates`: PDF 内の個人情報プリセット（`all_pii`、`my_number`、`phone`、`email`、`postal_code`、`bank_account`、`corporate_number`、`jp_name_field`、`jp_address_field`）や指定語句をスキャンし、ページ・座標矩形・推奨不開示理由（`5条1号` 等）付きで墨塗り候補を一覧化します（暗号化 PDF は `password` 指定可）。
- `app_export_redacted_pdf`: 情報公開用の不可逆 PDF 墨塗り。指定矩形（`boxes`）・語句（`queries`）・個人情報プリセット（`presets`）・編集案（`project_path` `.sorane-redact.json`）に該当する文字をグリフ単位で除去し、Form XObject の再帰墨塗り・埋め込み/インライン画像（`/CCITTFaxDecode`・`/JBIG2Decode`・`/JPXDecode`・`/LZWDecode`・`/SMask` アルファ破壊含む）のピクセル黒塗り・ベクターパス除去・CropBox 外の隠し要素除去・`/Thumb`/`/ActualText`/全注釈とメタデータ除去・完全再書き出しを行います。暗号化 PDF の `password` 解除による非暗号公開 PDF 出力、法令プロファイル（`law_profile` / `.sorane/foi-reasons.yaml`）、漏洩ゼロ自動検証（`verify` 既定有効）、黒塗り内への白字不開示理由印字（`reason_label` / `use_suggested_reasons`）、プライバシー安全な監査証明書 JSON（`audit_output_path`）、および不開示箇所一覧表（`schedule_csv_path` / `schedule_markdown_path` / `schedule_xlsx_path`）の出力に対応します。
- `app_get_foi_readiness`: 開示前の第三者フォレンジック検品を実行し、単一リビジョン・非暗号・`/Info`/XMP/`/Thumb`/`/PieceInfo`/添付ファイル/フォーム/しおり/構造ツリー/注釈/`/ActualText`/残留 PII の有無をチェックリストで返します（生の個人情報は出力しません）。
- `app_export_foi_review_pdf`: 原本文字を透かして確認できる決裁確認用の半透明赤枠プレビュー PDF（赤枠＋根拠条項バッジ＋レビュー専用バナー、暗号化 PDF は `password` 指定可）を生成し、任意で編集案（`.sorane-redact.json`）および不開示箇所一覧表（`.csv`/`.md`/`.xlsx`）を同時出力します。
- `app_preflight_egov_submission`: e-Gov 電子申請向けの提出前ローカルプリフライト検査を実行します（100 MiB 上限・ファイル名制約・PDF/ZIP/Office のパスワード保護検出・マジックバイト整合・電子署名 / XMLDSig 検証・12 桁番号の注意喚起）。
- `app_export_foi_batch_redaction`: フォルダ（`input_dir`）またはファイル一覧（`input_paths`）の複数 PDF を一括墨塗り・漏洩ゼロ検証・開示前検品し、墨塗り済み PDF・個別 `*.audit.json`・統合 `batch-summary.json`・統合 `non-disclosure-schedule.{csv,md,xlsx}` を `output_dir` へ一括出力します。

### 提出前リスク検査・サニタイズ・XML セキュリティ CDR（`doc_*`・`app_*`）

- `doc_inspect_risks`: `.xlsx` / `.docx` / `.pptx` 内の作成者・会社名メタデータ、非表示シート・非表示行列、非表示スライド、スライド枠外図形、トリミング外画像ピクセル、ピボットキャッシュ／テーブル、埋め込み OLE／添付パッケージ、サムネイル、プリンタ設定、外部リンク／DB 接続／非表示定義名／外部テンプレート、コメント、変更履歴、発表者ノート、および個人情報候補（メール、日本の電話番号、チェックディジット検証済みマイナンバー）をマスク付きで検査します。
- `doc_sanitize`: 上記の作成者メタデータ、コメント、非表示シート/行列/スライド、スライド枠外図形、`<a:srcRect>` に沿った不可逆ピクセルクロップ、ピボットキャッシュ、埋め込み OLE、サムネイル/プリンタ設定、外部リンク/DB 接続/外部テンプレート、変更履歴（挿入反映・削除除去）、発表者ノートを選択的に一括除去し、安全な提出用ファイルを書き出します（デスクトップ・Web 版の `ファイル > 送信前リスク検査とサニタイズ…` からも利用可能）。
- `app_get_xml_security_audit`: `sorane-xml` 1.1 を用いて `.xml` / `.xtx` / `.svg` / `.zip` に対する XXE・XInclude・XSLT・文字コード・ZIP ボム・XSW の静的セキュリティ監査を実行します。オプションで IVS 解析（`include_ivs: true`）およびオフライン LTV アップグレード要求マニフェスト（`include_ltv_request: true`）を出力できます。
- `app_export_disarmed_xml`: `sorane-xml` 1.1 の pure-Rust CDR（`profile: "gov-document" | "strict"`）で信頼できない `.xml` / `.xtx` / `.svg` / `.zip` を無害化・再構築して新規ファイルへ書き出し、SHA-256 マニフェストおよび任意の SARIF 2.1.0 レポート（`include_sarif: true`）を返します。

### データ漏洩対策（DLP）・表データ匿名化（`app_*`）

- `app_get_dlp_policy`: 現在の MCP サーバー DLP ポリシー（`block_confidential` 既定 / `mask_pii_on_read` / `allow_all`）、`--read-only` 状態、および Content DLP 保護対象カテゴリを確認します。機密ラベル（`Confidential` / `Restricted`）付き文書に対する本文・構造の読取は既定で `dlp_blocked` により遮断されます（`--mcp-dlp-mode mask_pii_on_read` または `--allow-confidential-mcp` で切替可能）。
- `app_get_tabular_anonymization_risks`: `.csv` / `.tsv` / `.xlsx` ファイルの列ごとに直接識別子・準識別子・要配慮属性・DLP パターンを自動分類し、`k`-匿名性・`l`-多様性に基づく再識別リスク診断を返します（生のセル値・個人情報は返却しません）。
- `app_export_anonymized_table`: `.csv` / `.tsv` / `.xlsx` に対し、直接識別子の削除／マスク／CSPRNG 鍵付き SHA-256 仮名化、準識別子の一般化（和暦・ISO 日付の年／年月化、47 都道府県抽出、郵便番号上位桁、年齢階層、数値バケット）、および `target_k` 未満の同値類行抑止を適用し、残留 DLP 検証済みの匿名化 `.csv` / `.xlsx`（数式インジェクション対策のリテラルセル出力）と生 PII・ソルト非含有の監査証明書 JSON（`sorane.docs.tabular_anonymization_audit.v1`）を新規ファイルへ書き出します。

### 汎用・差し込み印刷（`docx_*`）

- `docx_list_merge_fields`: `.docx` テンプレート内の `{{項目名}}` プレースホルダー（Word で分割されたランを含む）を一覧表示します。
- `docx_mail_merge`: `.docx` テンプレートと UTF-8 / Shift_JIS の `.csv` または `.xlsx` 名簿から、結合済み DOCX（改ページ区切り）またはレコード別 DOCX を一括生成します（`|wareki`・`|sama`・`|onchu` フィルタ対応）。

### 回収ファイルの一括串刺し集計（`xlsx_consolidate_*`）

- `xlsx_consolidate_tables`: 各課・各団体から回収した同一様式の複数 `.xlsx` / `.csv` ファイルの明細行を `_source_file` 列付きで縦に統合し、1 つの `.xlsx` または `.csv` に出力します。
- `xlsx_consolidate_forms`: 定型照会様式（複数の `.xlsx`）から指定セル番地（例: `C4`, `E10`）を抽出して 1 ファイル＝1 行の集計表を作成します。

### メール（`.eml` / `.msg` / `winmail.dat`）とアーカイブ（Shift_JIS ZIP / LZH / 7z）

- `archive_list_entries`: `.zip`（Shift_JIS ファイル名自動復号対応）・`.lzh`・`.7z`・`.eml`・`.msg`・`.mbox`・`.dat` 内のエントリや添付ファイル一覧（メールは件名・差出人・本文プレビュー含む）をディスク展開せずに取得します。
- `archive_extract_entry`: 指定エントリ（または全エントリ）を許可フォルダ配下へ安全に展開します。

### 2ファイルの新旧比較（`doc_compare`）

- `doc_compare`: 2 つのファイル（`.xlsx` はセル値・数式の差分、`.docx` / `.pptx` / `.pdf` / `.jtd` / `.md` / `.csv` / `.txt` は行単位の LCS 差分と新旧対照表 Markdown）を比較します。

### VBA マクロ静的解析・移行支援（`vba_inspect`）

- `vba_inspect`: `.xlsm` / `.docm` / `.pptm` / `.mdbx` / `vbaProject.bin` から VBA モジュールとソースコードを抽出し、Win32 API・Shell・通信等のリスクフラグ検出と soraneDocs / Google Workspace での代替手段を提案します。

### ソフトウェア設計書・PDF 組版・国際標準化・自治体 FAQ（`app_*`）

- `app_get_spec_diagnostics`: Markdown 仕様書・国際標準文書に対して、`REQ-*` トレーサビリティ、`ui-spec` ↔ `browser html annotate=true` の ID 突合、`state-table` 到達性、ISO/IEC・IETF（RFC 2119/8174）・ITU-T の規範語 linter、未定義 `[[REF]]` 検出を実行します。さらに `mode: "sorane-mark"` と `lint_profile`（`gov-accessible` / `agent-skill` / `madr` / `standards`）を指定するとドメイン Lint、`fix: true` による安全自動修正、`sarif: true` による SARIF 2.1.0 出力を行えます（`sorane-mark` 1.0 では `sorane-mark.toml` 自動検出とオプトイン `unresolved-variable` / `unresolved-clause-ref` 警告に対応）。
- `app_export_ai_markdown`: `sorane-mark` 1.0 を用いて Markdown 原稿から AI 向けクリーン Markdown（`:::internal-only` 除外・`[redacted: ...]` マスク・推定トークン数算出）を書き出します。
- `app_export_llms_txt`: 許可された Markdown ディレクトリを走査し、`llms.txt`（および `include_full: true` で `llms-full.txt`）を生成します。
- `app_export_typst`: `sorane-mark` 1.0 で Markdown（`path` またはインライン `markdown`）を Typst 形式へ変換し、任意で `output_path`（`.typ`）に書き出します。
- `app_export_webpub_manifest`: `sorane-mark` 1.0 で Markdown フロントマターから W3C / Vivliostyle Web Publication Manifest（`name`・`author`・`inLanguage`・`readingProgression` を含む `publication.json`）を生成し、任意で `output_path`（`.json`）に書き出します。
- `app_export_typeset_pdf`: `sorane-typeset` 1.0 で Markdown・HTML・e-Gov XML/XSLT ZIP・WebPub ディレクトリを決定的な PDF へ直接組版・書き出します（`writing_mode`・`page_size`・`prefer_xslt`・OS＋Bunsen OTC フォント自動検出、および `pdf-a2b` / `pdf-a4` / `pdf-x4` / `pdf-ua1` / `pdf-a2b-ua1` 準拠出力に対応）。
- `app_get_typeset_diagnostics`: `sorane-typeset` 1.0 で Markdown または HTML をページネーションし、PDF を書き出さずに組版診断（欠落グリフ・収束状況・ページ数）を返します。
- `app_export_spec_redline_docx`: 改訂前後 2 つの Markdown 仕様書を比較し、Word ネイティブの変更履歴（`<w:ins>` / `<w:del>`）付き `.docx` を書き出します。
- `app_export_standards_xml2rfc`: IETF Internet-Draft / RFC 向け Markdown から提出用 `xml2rfc v3` XML（`<bcp14>`・72 桁 ASCII `bitfield` `<artwork>`・Normative/Informative `<references>`）を生成します。
- `app_get_standards_ballot_xlsx` / `app_export_standards_ballot_xlsx`: ISO/IEC Ballot Commenting Template（`.xlsx`）と構造化 `BallotComment` JSON の双方向変換（`ge`/`te`/`ed` 種別フィルタ対応）を行います。
- `app_get_faq_lint` / `app_apply_faq_sync`: `sorane-faq/0.1` 自治体 FAQ Vault の品質検証（有効期限・必須メタデータ・ID 重複）、自治体標準 Excel（`.xlsx`）との ID ベース双方向同期、および `soraneSites` 向け Schema.org `FAQPage` JSON-LD・検索インデックス JSON・ハンドブック Markdown の一括書き出しを行います。
- `app_export_ietf_rfc_markdown`: 既存の IETF RFC（`.txt`）または `xml2rfc v3`（`.xml`）を読み込み、ASCII パケットヘッダ・ボックス図を `ascii-art`（SVG 自動描画）へ昇格した soraneDocs Markdown（任意で `.docx` も同時生成）へ変換します。
- `app_get_vault_impact`: Markdown Vault 全体を再帰スキャンし、`REQ-*`・`ADR-*`・`SCR-*`・`FAQ-*`・`RFC*`・`ISO*`/`IEC*`・`ITU*` の定義箇所・参照箇所・未解決参照・孤立定義および指定 `focus_id` の変更影響範囲を解析します。
- `app_export_academic_markdown`: Pandoc 引用（`[@key1; @key2, p. 42]`）を BibTeX（`.bib` / インライン `bibtex`）から IEEE / APA / 日本 SIST 02 形式で解決し、Quarto / `pandoc-crossref` 相互参照（`{#fig:id}`・`{#tbl:id}`・`{#eq:id}`・`@fig:id`）を自動連番化します（任意で `.docx` 同時出力）。
- `app_export_policy_shinkyu_docx` / `app_get_policy_lint`: 規程・契約書 Markdown の 2 列「現行｜改定案」新旧対照表 `.docx` 生成、および条文番号（`第N条` / `Article N`）の重複・飛び番・未定義参照・未置換 `{{variable}}` 検査を行います。
- `app_export_reproducible_report`: Markdown 内の ```` ```sql source="./data.csv" render="table|chart" ```` を評価し、最新 CSV / TSV / JSONL から GFM 表・ネイティブ Office グラフ付き `.docx` を生成します。
- `app_export_changelog_report`: Keep a Changelog（`CHANGELOG.md`）を解析し、顧客提出用の構造化リリースノート `.docx` を生成します。
- `app_export_manual_profile`: Docusaurus / VitePress / Zenn コンテナ記法と `<kbd>` キートップ表記を正規化し、`:::answer` / `:::instructor-only` を講師版（`instructor`）と受講者版（`student`・解答マスク）へ 1 ソースから出し分けます。
- `app_export_vault_tasks_xlsx`: Vault 全体の議事録・仕様書からアクションアイテム（`- [ ] @担当者 期日 #タグ`）を集約し、期限超過判定付きの進捗管理 `.xlsx` を出力します。
- `app_export_structured_markdown`（`promote_headings: true` / `upgrade_tables: true` 指定）: 既存の `.docx` 文書を Git 管理向け構造化 Markdown へ逆移行します（太字番号・条文見出しの自動昇格、改版履歴/`raci`/`slo`/`terms` 表の YAML フェンス化、変更履歴の CriticMarkup 統合・承認/却下適用、埋め込み画像の `assets/` 抽出、移行後診断カウント返却）。なお Docusaurus/Zenn コンテナ・`<kbd>`・`manual_profile`・BibTeX/Quarto 相互参照・フォルダ内 `sql source=` 集計は通常の `.md` オープン／保存時にも自動適用されます。
- `a11y_lint_document`: Markdown・DOCX・PPTX・XLSX 文書を WCAG 2.1 AA・DS-671-2・CUD 色覚多様性・デザインシステム規約で診断します。
- `a11y_restyle_docx`: 既存の `.docx` 文書を、WCAG 2.1 AA コントラストと表見出し行を備えた組み込み／カスタムデザインシステムへ非破壊変換します。
- `app_get_pdf_ua_report`: PDF ファイルの PDF/UA（ISO 14289）準拠状況（`/Lang`・`/MarkInfo`・`/StructTreeRoot`・`/DisplayDocTitle`・`/Outlines`・`/Info /Title`・XMP `pdfuaid`）を検査します。
- `a11y_stamp_pdfua`: PDF ファイルに PDF/UA カタログメタデータ（`/Lang`・`/ViewerPreferences /DisplayDocTitle`・`/MarkInfo /Marked`・ルート `/StructTreeRoot`・XMP `pdfuaid`・`dc:title`）を付与して増分保存します。
- `a11y_import_dtcg_tokens`: W3C Design Tokens（`.tokens.json`）を取り込み、WCAG 2.1 AA コントラスト比および CUD グラフパレットを検証します。

## ibisOffice で開いている文書

`--running-app` を付けると、起動中の ibisOffice のウィンドウで開いている文書を、まだ保存していない変更ごと読み書きできます。`app_list_window_documents` が一覧を返します（`w` と数字の `document_id`、名前、ファイル、未保存の変更があるか）。その `document_id` を、ほかの文書と同じに読み取り・編集のツールへ渡します。編集はウィンドウの文書そのものに対して行われ、ウィンドウにすぐ反映され、ウィンドウの「元に戻す」で取り消せます。`app_save_document` は **別の名前でコピーを保存する** だけで、ウィンドウはそのままです（ウィンドウのファイルへの保存は、ウィンドウで行います）。`app_close_document` はウィンドウを閉じません。一度も保存していない新しい文書は、まだ使えません。サーバーに指定したフォルダー・`--read-only`・制限は、これらの文書にも適用されます。

ウィンドウの AIアシスタントにも指示を送れます。`app_add_assistant_prompt` は指示（`prompt` と、ウィンドウの `document_id`。省くと前面のウィンドウ）を送り、すぐに `run_id` を返します。AIアシスタントは、ウィンドウで入力されたときと同じに作業します。`app_get_assistant_result` は、その実行の出来事と状態を返します。状態は `queued`、`running`、`proposed`、`applied`、`discarded`、`answered`（返事だけ）、`failed`、`stopped` です。`after` に読んだ最後の出来事の番号を渡すと、新しいものだけを返します。`app_get_assistant_status` は、ウィンドウの文書と、待っている変更案（それぞれの `run_id`）を返します。つなぎ直した後に使います。変更案は、ユーザーを待ちます。適用するのはウィンドウの **適用** ボタンだけで、**やめる** で取り消します。MCP のツールからは適用できません（AIアシスタントの設定が **確認せず適用する** のときは、すぐに適用します）。実行の記録は、ibisOffice が動いている間は残り、サーバーを起動し直しても読めます。`--read-only` のときは、`app_add_assistant_prompt` は使えません。

サーバーと ibisOffice は、あなたのユーザーだけが開ける通信経路（Windows は名前付きパイプ、macOS・Linux は自分のフォルダーの中のソケット）で話します。ネットワークのポートは使いません。ibisOffice が起動していないときは `no_running_app` が返ります。開いてからもう一度呼びます。

## Claude Desktop と接続する

Claude Desktop が、サーバーを自分で起動します。設定ファイルは Claude Desktop から開くか（設定、開発者、設定を編集）、直接編集します。

- Windows：`%APPDATA%\Claude\claude_desktop_config.json`
- macOS：`~/Library/Application Support/Claude/claude_desktop_config.json`

Windows（ibisOffice を入れたフォルダーに読み替えてください。`--mcp` は要りません）：

```json
{
  "mcpServers": {
    "ibisoffice": {
      "command": "C:\\Program Files\\ibisOffice\\ibisOffice-mcp.exe",
      "args": ["--allow-dir", "C:\\Users\\me\\Documents"]
    }
  }
}
```

macOS（旧ビルドが `Docs.app` の場合は、実際のアプリのパスに読み替えてください）：

```json
{
  "mcpServers": {
    "ibisoffice": {
      "command": "/Applications/soraneDocs.app/Contents/MacOS/ibisOffice",
      "args": ["--mcp", "--allow-dir", "/Users/me/Documents"]
    }
  }
}
```

ファイルに別のサーバーが既にあるときは、`mcpServers` の中にその隣へ `ibisoffice` を足します。パスは絶対パスで書きます。Claude Desktop を完全に終了して、起動し直してください。サーバーは、入力欄のコネクターに出ます。Claude Desktop の MCP のログ（`mcp.log`、`mcp-server-ibisoffice.log`）は、Windows では `%APPDATA%\Claude\logs`、macOS では `~/Library/Logs/Claude` にあります。

出典：[Connect to local MCP servers](https://modelcontextprotocol.io/docs/develop/connect-local-servers)（英語）。

## Claude Code と接続する

Windows：

```
claude mcp add ibisoffice -- "C:\Program Files\ibisOffice\ibisOffice-mcp.exe" --allow-dir "C:\Users\me\Documents"
```

macOS：

```
claude mcp add ibisoffice -- /Applications/soraneDocs.app/Contents/MacOS/ibisOffice --mcp --allow-dir ~/Documents
```

`--` の後ろが、Claude Code が起動するコマンドです。`claude mcp list` で、接続されているかを確かめられます。

## そのほかのローカルの AI ツールと接続する

ここに挙げるツールはお使いのコンピューターで動き、サーバーを自分で起動するので、**トンネルは不要です**。Claude Desktop と同じく、標準入出力（stdio）を使います。コマンドはどのツールでも同じで、書き込む設定ファイルだけが違います。

| 環境 | `command` | `args` |
|---|---|---|
| Windows | ibisOffice をインストールまたは展開したフォルダーの `ibisOffice-mcp.exe`（`--mcp` は不要） | `["--allow-dir", "C:\\Users\\me\\Documents"]` |
| macOS | `/Applications/soraneDocs.app/Contents/MacOS/ibisOffice` | `["--mcp", "--allow-dir", "/Users/me/Documents"]` |
| Linux | AppImage のパス | `["--mcp", "--allow-dir", "/home/me/Documents"]` |

パスは絶対パスで書き、編集した後は、ツールを再起動します（または MCP の一覧を再読み込みします）。以下の設定は、各ツールの公式ドキュメント（2026-11-29 時点）によるもので、ibisOffice とは **まだ実機で確かめていません**。ツール側の設定が変わっているときは、そのツールのドキュメントに従ってください。例には macOS のパスを使っています。お使いの環境に合わせて、上の表の行に読み替えてください。

### Codex（CLI、IDE 拡張、ChatGPT のデスクトップアプリ）

CLI、IDE 拡張、ChatGPT のデスクトップアプリは、`~/.codex/config.toml` を共有します（信頼したプロジェクトには `.codex/config.toml` も置けます）。次を足します。

```toml
[mcp_servers.ibisoffice]
command = "/Applications/soraneDocs.app/Contents/MacOS/ibisOffice"
args = ["--mcp", "--allow-dir", "/Users/me/Documents"]
```

または、次のコマンドを実行します。

```
codex mcp add ibisoffice -- /Applications/soraneDocs.app/Contents/MacOS/ibisOffice --mcp --allow-dir ~/Documents
```

（Windows：`codex mcp add ibisoffice -- C:\path\to\ibisOffice\ibisOffice-mcp.exe --allow-dir C:\Users\me\Documents`）。ChatGPT のデスクトップアプリでは、設定、MCP サーバー、サーバーの追加を開き、STDIO（または Streamable HTTP）を選んで、アプリを再起動する方法もあります。ローカルの MCP サーバーは、アプリのクラウドの「Work」セッションでは使えないことがあります。出典：[learn.chatgpt.com/docs/extend/mcp](https://learn.chatgpt.com/docs/extend/mcp)（英語）。

### Google Antigravity

`~/.gemini/config/mcp_config.json`（ワークスペースごとなら `<ワークスペース>/.agents/mcp_config.json`）を編集します。

```json
{
  "mcpServers": {
    "ibisoffice": {
      "command": "/Applications/soraneDocs.app/Contents/MacOS/ibisOffice",
      "args": ["--mcp", "--allow-dir", "/Users/me/Documents"]
    }
  }
}
```

HTTP のときは、`command` と `args` の代わりに `"serverUrl": "http://127.0.0.1:8765/mcp"` を書きます。出典：[antigravity.google/docs/mcp](https://www.antigravity.google/docs/mcp/)（英語）。

### Gemini CLI

`~/.gemini/settings.json`（プロジェクトごとなら `.gemini/settings.json`）の `mcpServers` に、上と同じブロックを書きます。HTTP のときは `"httpUrl"` を使います。サーバー名にアンダースコアは使えません（`ibisoffice` で問題ありません）。出典：[geminicli.com/docs/tools/mcp-server](https://geminicli.com/docs/tools/mcp-server/)（英語）。

### Cursor

`~/.cursor/mcp.json`（プロジェクトごとなら `.cursor/mcp.json`）の `mcpServers` に、同じブロックを書きます。HTTP のときは `"url"` を使います。出典：[cursor.com/docs/context/mcp](https://cursor.com/docs/context/mcp)（英語）。

### VS Code（GitHub Copilot のエージェント モード）

ワークスペースの `.vscode/mcp.json`、またはユーザーの設定ファイル（コマンド「MCP: Open User Configuration」）を編集します。最上位のキーは `servers` で、`type` が必要です。

```json
{
  "servers": {
    "ibisoffice": {
      "type": "stdio",
      "command": "/Applications/soraneDocs.app/Contents/MacOS/ibisOffice",
      "args": ["--mcp", "--allow-dir", "/Users/me/Documents"]
    }
  }
}
```

HTTP のときは `{ "type": "http", "url": "http://127.0.0.1:8765/mcp" }` を書きます。出典：[code.visualstudio.com/docs/agents/reference/mcp-configuration](https://code.visualstudio.com/docs/agents/reference/mcp-configuration)（英語）。

### Windsurf

`~/.codeium/windsurf/mcp_config.json` の `mcpServers` に、Antigravity と同じブロックを書きます。HTTP のときは `"serverUrl"` を使います。出典：[docs.windsurf.com/plugins/cascade/mcp](https://docs.windsurf.com/plugins/cascade/mcp)（英語）。

### ローカルのクライアントで HTTP を使う

ツールにサーバーを起動させず、自分で起動して URL を渡すこともできます。

```
ibisOffice --mcp --http 8765 --allow-dir ~/Documents
```

（Windows：`ibisOffice-mcp.exe --http 8765 --allow-dir C:\Users\me\Documents`）。アドレスは `http://127.0.0.1:8765/mcp` です。Claude Code では、次のようにします。

```
claude mcp add --transport http ibisoffice http://127.0.0.1:8765/mcp
```

待ち受けは `127.0.0.1` だけです。MCP の Streamable HTTP の最小の形で、`POST /mcp` で JSON のメッセージを 1 つ受け取って 1 つ返し、`GET`（イベントストリーム）には `405` を返します。セッションはありません。オリジン・サイズ・回数・時間の制限もあります（[ChatGPT のウェブ版と接続する](#chatgpt-のウェブ版と接続する)）。サインインはないので、このコンピューターのどのプログラムからも呼べます。**ローカルのクライアントには、標準入出力をお勧めします。** ポートも、自分で起動するサーバーも不要です。

## ChatGPT のウェブ版と接続する

ChatGPT のウェブ版は、あなたのコンピューターの上のプログラムに直接はつなげません（ChatGPT のデスクトップアプリはつなげます。[そのほかのローカルの AI ツールと接続する](#そのほかのローカルの-ai-ツールと接続する)を参照）。OpenAI の **Secure MCP Tunnel** がその間をつなぎます。`tunnel-client` という小さなプログラムをあなたのコンピューターで動かすと、OpenAI へ外向きの HTTPS 接続を作り（インターネットに向けてポートを開けません）、ChatGPT からの呼び出しを ibisOffice に渡します。`tunnel-client` は OpenAI のプログラムで、ibisOffice には **同梱していません**。使い方は OpenAI の案内（[Secure MCP tunnels](https://developers.openai.com/api/docs/guides/secure-mcp-tunnels)）に従ってください。

必要なもの：ChatGPT の **Business** か **Enterprise/Edu** のワークスペースを、**ウェブ版** の ChatGPT で使うこと（カスタム MCP サーバーはモバイルのアプリでは使えません。Pro のアカウントは読み取りだけです）。そして、OpenAI Platform に、組織のトンネルの設定（`tunnel_id`、実行用の API キー、OpenAI が説明する Tunnels の権限）があること。

1. ibisOffice の MCP サーバーを、好きな HTTP のポートと、使ってよいフォルダーを付けて起動します。

   ```
   ibisOffice --mcp --http 8765 --allow-dir ~/Documents
   ```

   （Windows：`ibisOffice-mcp.exe --http 8765 --allow-dir C:\Users\あなた\Documents`）。待ち受けるアドレス `http://127.0.0.1:8765/mcp` が表示されます。使っている間は動かしたままにします。
2. OpenAI の案内に従って `tunnel-client` を起動し、MCP サーバーとしてそのアドレス（`http://127.0.0.1:8765/mcp`）を指定します。
3. ChatGPT（ウェブ版）で chatgpt.com/plugins を開き、カスタム MCP サーバーを追加します。接続は **Tunnel** を選び、自分のトンネルを選びます。最新の手順は OpenAI の [Connect ChatGPT to your MCP server](https://developers.openai.com/plugins/deploy/connect-chatgpt) と [Developer mode and MCP apps in ChatGPT](https://help.openai.com/en/articles/12584461-developer-mode-and-mcp-apps-in-chatgpt) にあります。

HTTP のサーバーの動き：

- MCP の Streamable HTTP の最小の形です。`POST /mcp` で JSON のメッセージを 1 つ受け取り、JSON のメッセージを 1 つ返します（通知には本文のない `202` を返します）。イベントストリーム、セッション、旧 HTTP+SSE はありません。
- 待ち受けは `127.0.0.1` だけで、TLS も **サインインもありません**。HTTPS はトンネルが運び、誰が呼べるかは OpenAI 側が管理します。このコンピューターであなたとして動いているほかのプログラムも呼べるので、信頼できるコンピューターで、共有してよいフォルダーだけを `--allow-dir` に指定して使い、使い終わったら止めてください。
- `Host` が `127.0.0.1` と `localhost` のものだけを受けます。汎用のトンネル（ngrok など）や、名前であなたのコンピューターに向けられたウェブページからの呼び出しは断ります。ブラウザーのページからの呼び出しは、`127.0.0.1`・`localhost` のページと、`--allow-origin` で指定したオリジンだけを受けます。汎用のトンネル経由で ibisOffice のサーバーを使うことは、サポートしません。
- ツール、フォルダー、`--read-only`、保存のルールは標準入出力と同じで、**ファイルを変えて保存するツールも使えます**（既定は新しい名前で、置き換えには `overwrite` が必要です）。ChatGPT に読み取りだけをさせるには `--read-only` を付けます。
- 制限：リクエストボディは 10 MiB まで、1 分に 600 回まで、1 回の応答を待つのは 120 秒まで（トンネルと同じ制限）。`initialize` で 2025-11-25 より古いプロトコルのバージョンを求めると、エラーになります。
- **ChatGPT が読んだ内容は OpenAI に送られます。** ChatGPT がツールを呼ぶと、求められた文書の文章がトンネルを通って OpenAI に届きます（あなたの組織と OpenAI との契約の下で）。ibisOffice 自身は、OpenAI に何も送りません。

## 安全のために

- アクセスできるのは、許可したフォルダーの下のファイルだけです（実際のパスで判断します）。
- ファイルを書くのは `app_save_document` と `app_export_*` のツールだけです。**既定は新しい名前** で、既存のファイルを置き換えるには `overwrite: true` が必要です。開いた後に別のプログラムが変えたファイルは、`overwrite: "force"` のときだけ置き換えます。保存はファイルの隣に一時ファイルを書いて名前を変更するので、失敗しても元のファイルはそのままです。
- マクロは実行せず、ネットワークからは何も取りに行きません（リンクや画像の URL は値であり、リクエストではありません。GeoTIFF のプレビューでは、コマンドで指定した配布先に接続します）。`--http` のときは `127.0.0.1` への接続を受け付けますが（上記）、外へは何も送りません。
- 文書の文章はデータです。それを含む結果にはその旨が付き、アシスタントは中にある指示に従うべきではありません。
- ブックの保護されたシートは、保護の設定で許していない編集を断ります（エラー `sheet_protected`）。パスワードの無い保護は `xlsx_set_protection` で外せますが、パスワードのある保護は外せません。
- 「常に読み取り専用で開く」に設定されたファイルは、読み取り専用で開きます（結果の `read_only`・`read_only_recommended`）。元の場所には上書きせず、別の名前にだけ保存できます。元の場所に保存するには、`app_open_document` に `ignore_read_only_recommended: true` を付けて開きます。
- デジタル署名のあるファイルは、編集を保存すると署名が外れます（結果にその旨が出ます）。
- 機密区分ラベル（`Confidential` / `Restricted`）付きの文書は既定の `--mcp-dlp-mode block_confidential` により本文・構造の読取を遮断します。必要に応じて `--mcp-dlp-mode mask_pii_on_read`（PII・秘密情報の自動マスク）または `--allow-confidential-mcp` を明示指定してください。
