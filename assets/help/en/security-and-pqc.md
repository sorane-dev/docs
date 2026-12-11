# Security, PQC Migration, and OSPO Guide

soraneDocs provides offline-first primitives for SBOM/CBOM review, PQC migration planning, SARIF/OpenVEX triage, pre-open static file triage, and OSPO compliance workflows.

## Key Commands & MCP Tools

- **TLS & Config to CBOM**: `ibisOffice --export tls-cbom <scan.json> --hosts-csv <hosts.csv>` (`sslyze`, `testssl.sh`, `sslscan`), `--export config-cbom <sshd_config|nginx.conf|openssl.cnf>` / MCP `app_export_tls_cbom`, `app_export_config_cbom`
- **Profile-Driven PQC Migration Plan & Expiry**: `ibisOffice --export cbom-plan <cbom.json> --profile <ledger.yaml> --out-file plan.xlsx`, `--export pqc-milestone`, `--export cert-expiry`, `--export signed-doc-audit` / MCP `app_export_pqc_plan`, `app_refresh_pqc_plan`, `app_get_pqc_milestone`, `app_export_cert_expiry`, `app_export_signed_doc_audit`
- **CBOM Compliance Gate, Signing & Sanitization**: `ibisOffice --export cbom-check <cbom.json> --profile <compliance.yaml> --old-sbom <prev.json>`, `--export cbom-sign` / `cbom-verify` (Ed25519 SSHSIG), `--export preshare-sanitize` / MCP `app_export_cbom_check`, `app_export_cbom_sshsig`, `app_get_cbom_sshsig_verify`, `app_get_preshare_sanitize`
- **Multi-Ledger KPI Rollup**: `ibisOffice --export cbom-rollup <dir> --out-file rollup.xlsx` / MCP `app_export_pqc_rollup`
- **SARIF / OpenVEX / Static Triage**: `app_export_sarif_review`, `app_export_openvex`, `app_get_static_triage` (also surfaced as pre-open status warnings for OOXML/PDF/CSV)
- **OSPO Administration**: `app_export_third_party_notices` (`THIRD-PARTY-NOTICES.md`), `app_export_oss_intake` (`--export oss-intake`), `app_export_license_triage` (`--export license-triage`), `app_export_pqc_exceptions` (`--export pqc-exceptions`)
- **Security Markdown**: `tlp: AMBER+STRICT`, `audience: external`, `:::finding` (CVSS v3.1/v4.0), `:::finding-summary`, `:::ioc`, `:::timeline`, `:::redacted`
