# MCP ツール名の変更（sorane 独自ツール）

sorane 独自に追加した MCP ツールの名前を、上流 ibisOffice の命名規則（commandNamingRule A: `{app|docx|xlsx|pptx}_{動詞}_{目的語}`、snake_case、64 文字以内）にそろえました。規則は `crates/ibis-doc-service/tests/service.rs` の `mcp_catalog_names_follow_the_naming_rule` で検査しています。

旧名の別名は残していません。旧名で `tools/call` すると `unsupported_operation`（`no tool …`）になります。

## 方針

- 画面（先頭の語）は、開いた文書（`document_id`）に作用するツールは `docx` / `xlsx` / `pptx`、パスを受け取ってファイルやデータベースに作用するツールは `app` にしました。
- 動詞は規則の表にあるものを使いました。読むだけのもの（inspect / describe / preview / extract / trace / verify / compare）は `get`、問題箇所を探すもの（check / proofread / diff）は `find`、別ファイルに書き出すもの（export / convert / rescue）は `export`、ブックに作るもの（create / query_to_table）は `insert`、変更を適用するもの（execute / sync）は `apply` です。
- 規則の動詞表に `refresh` を足しました。ピボットテーブルとクエリテーブルの「更新」は Office 自身が Refresh と呼ぶ操作で、規則 3（表にない操作は Office の名前をそのまま使う）に当たります。find / replace / sort などと同じ扱いです。

## 新旧対応表

| 旧名 | 新名 |
|---|---|
| `app_diff_binary` | `app_find_binary_differences` |
| `app_inspect_binary` | `app_get_binary_profile` |
| `app_rescue_binary` | `app_export_rescued_binary` |
| `bson_export_sqlite` | `app_export_bson_sqlite` |
| `bson_inspect_schema` | `app_get_bson_schema` |
| `db_export_mdbx` | `app_export_database_mdbx` |
| `db_export_web_app` | `app_export_database_web_app` |
| `db_export_xlsx` | `app_export_database_xlsx` |
| `dbf_export_sqlite` | `app_export_dbf_sqlite` |
| `dbf_inspect_schema` | `app_get_dbf_schema` |
| `doc_convert_to_office` | `app_export_office_file` |
| `doc_extract_markdown` | `app_get_document_markdown` |
| `doc_inspect_structured` | `app_get_document_structure` |
| `docx_proofread` | `docx_find_proofreading_issues` |
| `ese_export_sqlite` | `app_export_ese_sqlite` |
| `ese_inspect_schema` | `app_get_ese_schema` |
| `fixed_width_export_sqlite` | `app_export_fixed_width_sqlite` |
| `fixed_width_preview` | `app_get_fixed_width_rows` |
| `jet_export_attachments` | `app_export_jet_attachments` |
| `jet_export_bundle` | `app_export_jet_bundle` |
| `jet_export_html` | `app_export_jet_html` |
| `jet_export_reports_html` | `app_export_jet_reports_html` |
| `jet_export_sqlite` | `app_export_jet_sqlite` |
| `jet_inspect_form` | `app_get_jet_form` |
| `jet_inspect_schema` | `app_get_jet_schema` |
| `jet_inspect_vba` | `app_get_jet_vba` |
| `jet_migration_markdown` | `app_get_jet_migration_markdown` |
| `jet_transpile_vba` | `app_get_jet_vba_javascript` |
| `jet_verify_sqlite` | `app_get_jet_sqlite_verification` |
| `legacy_xml_inspect` | `app_get_legacy_xml_structure` |
| `pptx_proofread` | `pptx_find_proofreading_issues` |
| `presentation_compare` | `app_get_wallet_presentation_diagnostics` |
| `pst_export_sqlite` | `app_export_pst_sqlite` |
| `pst_list_folders` | `app_list_pst_folders` |
| `sqlite_count_rows` | `app_get_sqlite_row_counts` |
| `sqlite_describe_datasets` | `app_get_sqlite_dataset_schema` |
| `sqlite_describe_table` | `app_get_sqlite_table_schema` |
| `sqlite_execute` | `app_apply_sqlite_statements` |
| `sqlite_list_tables` | `app_list_sqlite_tables` |
| `sqlite_query` | `app_get_sqlite_query_result` |
| `sqlite_query_to_table` | `xlsx_insert_sqlite_query_table` |
| `sqlite_refresh_query_reports` | `xlsx_refresh_query_reports` |
| `sqlite_refresh_query_table` | `xlsx_refresh_query_table` |
| `sqlite_sync_from_xlsx` | `app_apply_xlsx_to_sqlite` |
| `tensor_inspect` | `app_get_tensor_info` |
| `xlsx_check_data_quality` | `xlsx_find_data_quality_issues` |
| `xlsx_check_machine_readability` | `xlsx_find_machine_readability_issues` |
| `xlsx_create_chart` | `xlsx_insert_linked_chart` |
| `xlsx_create_pivot` | `xlsx_insert_pivot_table` |
| `xlsx_preview_prefill` | `xlsx_get_prefill_preview` |
| `xlsx_refresh_pivot` | `xlsx_refresh_pivot_table` |
| `xlsx_trace_formula` | `xlsx_get_formula_trace` |

## 上流 0.8.10 取り込みで重複していた名前

上流 0.8.10 の取り込みで、sorane 版と上流版の同名ツールが2つずつカタログに並び、MCP からは先に登録された sorane 版しか呼べない状態でした。上流版がその名前を使い、sorane 版を別名にしました。

| 旧名 | 新名 |
|---|---|
| `docx_set_paragraph_format` (sorane 版: paragraph / align / style) | `docx_set_paragraph_alignment` |
| `xlsx_set_validation` (sorane 版: range / type / formula1) | `xlsx_set_range_validation` |

MCP の `docx_set_paragraph_format` / `xlsx_set_validation` は上流と同じ引数（`paragraphs` / `alignment` …、`kind` / `items` …）になります。
