# Security Policy

## Scope & Upstream Boundary (ADR-0001)

This downstream repository (`sorane-dev/docs`, `AGPL-3.0-only`, default branch `sorane`) distinguishes two maintenance boundaries:

- **Sorane-maintained surface (in scope here):** `www/`, `worker/`, Gemini Live opt-in / DLP / ZDR gates, `crates/sorane-*`, CI workflows, SBOM/CBOM/AI BOM tooling, and Wasm SRI loaders.
- **Upstream `ibis-*` core (`crates/ibis-*`):** Maintained upstream to minimize merge drift per ADR-0001. Vulnerabilities in `ibis-*` are coordinated with upstream while applying compensating boundary controls here.

## Reporting a Vulnerability

**Do not open public GitHub issues for suspected security vulnerabilities.**

Report vulnerabilities privately via:

- **GitHub Security Advisories (preferred):** <https://github.com/sorane-dev/docs/security/advisories/new>
- **Direct contact:** `security@sorane.dev`

Please include affected path/endpoint, commit on branch `sorane`, reproduction steps, and expected boundary (Strict-CSP, iframe `sandbox`, CSRF, session TTL, or opt-in AI DLP/ZDR gate).

## Response & Disclosure Timeline

- Acknowledgement target: **3 business days**.
- Actively exploited vulnerabilities follow the Sorane EU CRA workflow (**24h** early warning / **72h** notification / **14d** final report) with CSAF 2.0 / OpenVEX publication.

## Supply Chain & AI Governance

- AI BOM: [`docs/security/aibom.cdx.json`](docs/security/aibom.cdx.json)
- CI enforces SHA-pinned GitHub Actions, `cargo-deny` policy checks, and `actions/*`-only SBOM attestation (`sbom.yml`).
