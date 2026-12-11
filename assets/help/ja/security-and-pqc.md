# セキュリティ・PQC 移行・OSPO 支援ガイド

soraneDocs は外部通信を行わないオフライン完結のツール群として、SBOM/CBOM 棚卸し、PQC 移行計画、SARIF/OpenVEX トリアージ、不審ファイル静的検査、OSPO 帰属表示作成に対応しています。

## 主な機能とコマンド / MCP ツール

- **TLS 走査結果の CBOM 化**: `ibisOffice --export tls-cbom <scan.json> --hosts-csv <hosts.csv>` / MCP `app_export_tls_cbom`（`sslyze`, `testssl.sh`, `sslscan` 対応、`X25519MLKEM768` 等を認識）
- **外部 YAML 駆動の PQC 移行計画**: `ibisOffice --export cbom-plan <cbom.json> --profile <ledger.yaml> --out-file plan.xlsx` / MCP `app_export_pqc_plan`, `app_refresh_pqc_plan`
- **CBOM 受入れ検査（CI ゲート）**: `ibisOffice --export cbom-check <cbom.json> --profile <compliance.yaml> --old-sbom <prev.json>` / MCP `app_export_cbom_check`
- **複数台帳の横断集計**: `ibisOffice --export cbom-rollup <dir> --out-file rollup.xlsx` / MCP `app_export_pqc_rollup`
- **SARIF / OpenVEX / 静的トリアージ**: `app_export_sarif_review`, `app_export_openvex`, `app_get_static_triage`
- **OSPO 事務支援**: `app_export_third_party_notices`（`THIRD-PARTY-NOTICES.md` 生成）、`app_export_pqc_exceptions`（例外申請ドラフト出力）
- **セキュリティ Markdown 記法**: `tlp: AMBER+STRICT`、`audience: external`、`:::finding`（CVSS v3.1/v4.0 自動計算）、`:::finding-summary`、`:::ioc`、`:::timeline`、`:::redacted`
