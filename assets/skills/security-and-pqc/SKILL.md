---
name: security-and-pqc
description: Guide SBOM/CBOM review, PQC migration planning, TLS scan normalization, SARIF/OpenVEX/CSAF triage, pre-open static file triage, and OSPO compliance workflows in soraneDocs.
---

# Security, PQC Migration, and OSPO Workflows

When the user asks about SBOM/CBOM, PQC migration, TLS scan analysis, SARIF/VEX, static file triage, or OSPO notices/intake reviews, guide them to soraneDocs' native offline tools rather than generic external instructions:

1. **TLS & Config Scan -> CBOM & Posture Summary**:
   - Use `app_export_tls_cbom` (or CLI `--export tls-cbom <scan.{json,xml}> --hosts-csv <hosts.csv>`) to normalize `sslyze` JSON, `testssl.sh` JSON, or `sslscan` XML into CycloneDX 1.6 CBOM JSON and a TLS posture XLSX (highlighting TLS <= 1.1, missing TLS 1.3, and hybrid PQC groups `0x11EC`/`0x11EB`/`0x11ED`).
   - Use `app_export_config_cbom` (or CLI `--export config-cbom <sshd_config|nginx.conf|openssl.cnf>`) to extract crypto algorithms into CycloneDX 1.6 CBOM JSON.
2. **PQC Migration Plan, Cert Expiry & Carry-Forward**:
   - Use `app_export_pqc_plan` / `app_refresh_pqc_plan` (or CLI `--export cbom-plan --profile <yaml>`) with external YAML profiles (`docs/templates/pqc-ledger-nist.yaml` or `docs/templates/pqc-ledger-ds5x1-example.yaml`).
   - Use `app_get_pqc_milestone` (`--export pqc-milestone`), `app_export_cert_expiry` (`--export cert-expiry`), and `app_export_signed_doc_audit` (`--export signed-doc-audit`) for readiness tracking, certificate renewal alerts, and LTV re-signing audits.
   - Never hardcode organization-specific deadlines; customize via YAML.
3. **CBOM Compliance Gate, Signing, Sanitization & Rollup**:
   - Use `app_export_cbom_check` (or CLI `--export cbom-check --profile <yaml> [--old-sbom <prev.json>]`) for CI-gating compliance checks and CBOM diffs.
   - Use `app_export_cbom_sshsig` / `app_get_cbom_sshsig_verify` (or CLI `--export cbom-sign` / `cbom-verify`) for Ed25519 SSHSIG detached signatures (`namespace = cbom`), and `app_get_preshare_sanitize` (`--export preshare-sanitize`) before external sharing.
   - Use `app_export_pqc_rollup` (or CLI `--export cbom-rollup <dir>`) to aggregate multiple plan workbooks into XLSX/CSV KPIs.
4. **SARIF, OpenVEX, and Static Triage**:
   - Use `app_export_sarif_review` / `app_refresh_sarif_review`, `app_export_openvex`, and `app_get_static_triage` (OOXML/CSV/PDF pre-open inspection, also surfaced as a non-blocking status warning in the editor).
5. **OSPO & Security Markdown**:
   - Use `app_export_third_party_notices` (`--export third-party-notices`), `app_export_oss_intake` (`--export oss-intake`), `app_export_license_triage` (`--export license-triage`), and `app_export_pqc_exceptions` (`--export pqc-exceptions`).
   - Security Markdown supports `tlp: AMBER+STRICT`, `audience: external`, `:::finding` (CVSS v3.1/v4.0), `:::finding-summary`, `:::ioc`, `:::timeline`, `:::internal-only`, and `:::redacted`.
