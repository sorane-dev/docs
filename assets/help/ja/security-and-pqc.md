# セキュリティ・PQC 移行・OSPO 支援ガイド

soraneDocs は外部通信を行わないオフライン完結のツール群として、SBOM/CBOM 棚卸し、PQC 移行計画、SARIF/OpenVEX トリアージ、不審ファイル静的検査、OSPO 帰属表示作成に対応しています。

## 主な機能とコマンド / MCP ツール

- **TLS / 設定ファイルの CBOM 化**: `ibisOffice --export tls-cbom <scan.json> --hosts-csv <hosts.csv>`（`sslyze`, `testssl.sh`, `sslscan`）、`--export config-cbom <sshd_config|nginx.conf|openssl.cnf>` / MCP `app_export_tls_cbom`, `app_export_config_cbom`
- **外部 YAML 駆動の PQC 移行計画・期限管理**: `ibisOffice --export cbom-plan <cbom.json> --profile <ledger.yaml> --out-file plan.xlsx`、`--export pqc-milestone`、`--export cert-expiry`、`--export signed-doc-audit` / MCP `app_export_pqc_plan`, `app_refresh_pqc_plan`, `app_get_pqc_milestone`, `app_export_cert_expiry`, `app_export_signed_doc_audit`
- **CBOM 受入れ検査・署名・共有前点検**: `ibisOffice --export cbom-check <cbom.json> --profile <compliance.yaml> --old-sbom <prev.json>`、`--export cbom-sign` / `cbom-verify`（Ed25519 SSHSIG）、`--export preshare-sanitize` / MCP `app_export_cbom_check`, `app_export_cbom_sshsig`, `app_get_cbom_sshsig_verify`, `app_get_preshare_sanitize`
- **複数台帳の横断集計**: `ibisOffice --export cbom-rollup <dir> --out-file rollup.xlsx` / MCP `app_export_pqc_rollup`
- **SARIF / OpenVEX / 静的トリアージ**: `app_export_sarif_review`, `app_export_openvex`, `app_get_static_triage`（OOXML/PDF/CSV 開封時の事前警告表示にも対応）
- **OSPO 事務支援**: `app_export_third_party_notices`（`THIRD-PARTY-NOTICES.md`）、`app_export_oss_intake`（`--export oss-intake`）、`app_export_license_triage`（`--export license-triage`）、`app_export_pqc_exceptions`（例外申請ドラフト）
- **セキュリティ Markdown 記法**: `tlp: AMBER+STRICT`、`audience: external`、`:::finding`（CVSS v3.1/v4.0 自動計算）、`:::finding-summary`、`:::ioc`、`:::timeline`、`:::redacted`
