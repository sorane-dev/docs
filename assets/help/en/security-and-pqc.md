# Security, PQC Migration, and OSPO Guide

soraneDocs provides offline-first primitives for SBOM/CBOM review, PQC migration planning, SARIF/OpenVEX triage, pre-open static file triage, and OSPO compliance workflows.

## Key Commands & MCP Tools

- **TLS Scan to CBOM**: `ibisOffice --export tls-cbom <scan.json> --hosts-csv <hosts.csv>` / MCP `app_export_tls_cbom` (`sslyze`, `testssl.sh`, `sslscan`, including `X25519MLKEM768`)
- **Profile-Driven PQC Migration Plan**: `ibisOffice --export cbom-plan <cbom.json> --profile <ledger.yaml> --out-file plan.xlsx` / MCP `app_export_pqc_plan`, `app_refresh_pqc_plan`
- **CBOM Compliance Gate**: `ibisOffice --export cbom-check <cbom.json> --profile <compliance.yaml> --old-sbom <prev.json>` / MCP `app_export_cbom_check`
- **Multi-Ledger KPI Rollup**: `ibisOffice --export cbom-rollup <dir> --out-file rollup.xlsx` / MCP `app_export_pqc_rollup`
- **SARIF / OpenVEX / Static Triage**: `app_export_sarif_review`, `app_export_openvex`, `app_get_static_triage`
- **OSPO Administration**: `app_export_third_party_notices` (`THIRD-PARTY-NOTICES.md`), `app_export_pqc_exceptions` (exception approval drafts)
- **Security Markdown**: `tlp: AMBER+STRICT`, `audience: external`, `:::finding` (CVSS v3.1/v4.0), `:::finding-summary`, `:::ioc`, `:::timeline`, `:::redacted`
