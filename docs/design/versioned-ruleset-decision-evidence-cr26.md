# Versioned Ruleset, Decision Record, Evidence Bundle & Receipt Architecture (CR26 PoC)

> Issue: [sorane-dev/docs#645](https://github.com/sorane-dev/docs/issues/645)
>
> Note: Unifies the earlier PR #649 MVP (`ibis-formats::compliance`) into the standalone `crates/sorane-compliance` crate (`fetch` feature gates `sorane-http` and the `sorane-cr26` CLI). `sorane-send-adapter` preserves `issue_compliance_receipt` and fail-closed manifest hash checking over `sorane-compliance`.

## 1. Conceptual Pipeline

FedRAMP Consolidated Rules for 2026 (CR26) demonstrates a generalizable compliance pattern: rules are distributed as versioned, checksum-pinned JSON artifacts; compliance records are authored in machine-readable form as the single source of truth; human-readable documents are deterministically generated from those records; and submissions/receipts cryptographically bind the exact ruleset version, schema, and evidence bundle hash.

```text
versioned rule set (manifest.json + profile JSON + JSON Schema + SHA-256)
  -> profile selection (e.g. FedRAMP 20x Class A / Rev5 Class D)
  -> decision record (sorane.compliance.decision_record.v1)
  -> evidence bundle manifest (sorane.compliance.evidence_bundle.v1)
  -> human-readable rendering (Markdown / PDF with provenance header)
  -> submission package (sorane.send.compliance_submission.v1 via soraneSend)
  -> receipt / verification record (sorane.send.compliance_receipt.v1)
```

## 2. Regime-Agnostic Core vs. FedRAMP CR26 Adapter

All generic abstractions live separately from FedRAMP-specific rules so future regimes (starting with Japanese government standards) can plug in as thin adapters.

| Layer | Module (`crates/sorane-compliance/src/`) | Responsibility |
| --- | --- | --- |
| **Core** | `core.rs` | `RuleSetBinding`, `RuleSetSnapshot`, `RuleEntry`, `RuleForce`, `DecisionRecord`, `RuleDecision`, `EvidenceReference`, `DisclosureScope`, skeleton generation, `diff_rule_sets`, `assess_decision_record_impact` |
| **Core** | `schema.rs` | Offline pure-Rust JSON Schema Draft 2020-12 validator (`SchemaStore`) supporting local and cross-document `$ref` |
| **Core** | `hash.rs` | Deterministic sorted-key canonical JSON hashing (`canonical_json_sha256`) and raw-byte `sha256_hex` |
| **Core** | `bundle.rs` | `EvidenceBundleManifest` (`uri-reference-only` / `bundled` / `hybrid`), digest verification, tamper detection |
| **Core** | `submission.rs` | `ComplianceSubmissionBinding`, `ComplianceReceiptRecord`, `SubmissionStage`, binding verification |
| **Adapter** | `fedramp_cr26.rs` | CR26 `manifest.json` parser & SHA-256 gate, profile-slice schema validation (`FRD`/`rev5` slice adaptation), `to_fedramp_sdr_json`, `CertificationPackageOverview::to_fedramp_cpo_json` |
| **Adapter** | `validate.rs` | 3-layer validation separating official JSON Schema (mapped back to `frrID`/`ksiId`), CR26 rule policy (`SDR-CSO-MTD`, `SDR-CSO-FRR`, `FRC-CLA-KSI`, `SDR-CSX-KSI`), and public JSON HTTP compatibility (`FRC-CSO-JSN`) |
| **Adapter** | `render.rs` | Deterministic Markdown generation from canonical SDR/CPO JSON embedding baseline, release, profile, source URL, and SHA-256 digests |

## 3. Family Responsibility Split

- **`soraneDocs` (`crates/sorane-compliance`, `crates/ibis-doc-service`)**
  - Imports versioned CR26 profiles, verifies SHA-256 against `manifest.json`, validates rules JSON against the official CR26 schema.
  - Manages canonical `DecisionRecord` skeletons, per-rule decisions, customer risks, evidence references, and ruleset update diffs.
  - Validates projected FedRAMP SDR / CPO JSON separately across **JSON Schema**, **Rule Policy**, and **Web Compatibility (`FRC-CSO-JSN`)** layers, reporting failures by rule ID.
  - Renders human-readable Markdown (and optional PDF via `ibis_formats::typeset`) strictly from canonical machine-readable sources.
  - Builds and exports `EvidenceBundleManifest` with configurable evidence disclosure modes.
- **`soraneSend` (`crates/sorane-dev/send`, bridged by `crates/sorane-send-adapter`)**
  - Carries `sorane.send.compliance_submission.v1` (`application/vnd.sorane.compliance.submission+json;version=1`) inside a COSE Sign-then-Encrypt envelope sealed under `AgilityPolicy::cnsa2_strict()` (`ML-DSA-87` + `ML-KEM-1024`), binding `doc_sha256` to `evidence_bundle_manifest_sha256`.
  - Records `sorane.send.compliance_receipt.v1` with `submission_id`, `evidence_bundle_manifest_sha256`, `ruleset_baseline`, `ruleset_release`, `ruleset_version`, `ruleset_profile`, `ruleset_profile_sha256`, `verified_schemas`, `validation_passed`, `validation_report_sha256`, and `attested_stage`.
  - Bridges `sorane-compliance` directly to `sorane-dev/send#239`'s signed `ComplianceReceiptCredential` (W3C VC v2.0 + COSE_Sign1) via `issue_signed_compliance_receipt_vc` and `verify_signed_compliance_receipt_vc` in `crates/sorane-send-adapter`, enforcing fail-closed stage separation (`received` never attests validation pass) and ruleset/schema/manifest binding.
  - Explicitly separates three attestation stages so they are never conflated:
    - `received`: Relay or recipient inbox received the bytes only; does not prove validation passed or formal acceptance.
    - `verified`: Schema/policy validation executed against the bound ruleset; does not prove formal regulatory acceptance.
    - `formally_submitted`: Formal filing acknowledged by the accepting authority.
- **`sorane-trust` & ASiC-E (`crates/sorane-compliance/src/trust.rs`)**
  - MVP establishes immutable SHA-256 bindings and `soraneSend` COSE envelope authenticity.
  - Phase 2 adds Compact JAdES Baseline B (`ETSI TS 119 182-1`) signing/verification for `EvidenceBundleManifest` and `ComplianceReceiptRecord`, plus ETSI EN 319 162-1 ASiC-E container packaging (detached CAdES `.p7s` over `META-INF/ASiCManifest.xml`) and ETSI TS 119 102-2 `<ValidationReport>` XML output.
  - MCP read-only verification is exposed via `app_get_compliance_jades_verification` and `app_get_compliance_asice_verification`.
  - `app_export_compliance_bundle` (`export_pdf: true`) loads auto-discovered fonts via `ibis_formats::typeset::load_auto_fonts()` and records `sdr.pdf` SHA-256 and `page_count` in the evidence bundle manifest.
  - RFC 3161 trusted timestamps and long-term validation (LTV / CAdES-LTA) can be layered directly via `signature_timestamp_token_der` without changing core schemas.

## 4. Resolutions to Issue #645 Open Questions

1. **Initial target profile**: **FedRAMP 20x Class A (`20x-a`, CR26.v33)** (71 `FRR` rules + 3 `MUST` KSIs + 5 selected from 43 `MAY` KSIs). **Rev5 Class D (`rev5-d`, CR26.v33)** (166 `FRR` rules + 409 NIST 800-53 `CTL` controls with parameter preservation and `MUST` control completeness checks) is also verified against official fixtures and schemas. Online HTTPS fetching is provided via `fetch_cr26_profile_with_transport` (`sorane-http`) and the `sorane-cr26` CLI (`fetch`, `import`, `diff`).
2. **Canonical SDR format**: Regime-agnostic **Sorane Canonical Decision Record** (`sorane.compliance.decision_record.v1`) as the editable source of truth, with deterministic projection to official FedRAMP SDR/CPO JSON embedding `x-sorane-ruleset` provenance metadata.
3. **Evidence bundling**: Configurable per bundle via `EvidenceBundleMode` (`uri-reference-only`, `bundled`, `hybrid`) driven by each evidence item's `DisclosureScope` (`public`, `restricted`, `agency-only`).
4. **OSCAL position**: Explicitly out of MVP scope. If needed later, OSCAL import/export belongs as a separate sibling adapter beside `fedramp_cr26.rs`.
5. **Rule update diff & SDR impact**: Included in MVP (`diff_rule_sets` and `assess_decision_record_impact`), detecting added/removed rules, statement edits, and normative force escalations/relaxations.
6. **Signatures, timestamps, LTV**: Staged. SHA-256 manifest binding and `soraneSend` COSE Sign-then-Encrypt are active in MVP; JAdES/RFC 3161/LTV are layered via `sorane-trust` for formal submission profiles.
7. **First Japanese target regime**: **ISMAP / ISMAP-LIU** (`crates/sorane-compliance/src/jp_ismap.rs`, MCP tool `app_get_ismap_ruleset`), verified with synthetic fixtures reusing the exact same `core.rs`, `bundle.rs`, `submission.rs`, `schema.rs`, and `trust.rs` modules unchanged.

## 5. Cross-Regime Reuse Matrix

| Component | FedRAMP CR26 (`20x-a`, `rev5-d`) | JP ISMAP (`ismap-liu`) |
| --- | --- | --- |
| Adapter module | `fedramp_cr26.rs`, `validate.rs`, `render.rs` | `jp_ismap.rs` |
| Shared core (`core.rs`, `schema.rs`, `hash.rs`, `bundle.rs`, `submission.rs`, `trust.rs`) | Reused unchanged | Reused unchanged |
| Manifest SHA-256 gate + offline Draft 2020-12 Schema check | `import_cr26_profile` / `fetch_cr26_profile_with_transport` | `import_ismap_profile` |
| Human-readable provenance view | `render_sdr_markdown` / `render_cpo_markdown` (plus `sdr.pdf`) | `render_ismap_statement_markdown` |
| Signed bundle & container | JAdES Baseline B + ETSI ASiC-E (`.asice`) + `<ValidationReport>` | JAdES Baseline B + ETSI ASiC-E (`.asice`) + `<ValidationReport>` |
| `soraneSend` receipt VC (`sorane-dev/send#239`, bridged by `sorane-send-adapter`) | `ComplianceReceiptCredential` (`received` / `verified` / `formally_submitted`) | `ComplianceReceiptCredential` (`received` / `verified` / `formally_submitted`) |
