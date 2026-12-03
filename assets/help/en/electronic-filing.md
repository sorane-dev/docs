---
type: help
title: Electronic Filing, Form Assist, Delivery & Verifiable Credentials
description: Bidirectional form filling via Binding IR, building confirmation (ICBA XML), Spot, Delivery, and SD-JWT/mDOC/OID4VP
tags: [help, electronic-filing, form-assist, delivery, vc]
help_version: 1
profile: sorane-okf/0.1
---

# Electronic Filing, Form Assist, Delivery & Verifiable Credentials

[[help/index|← Back to Help Index]]

soraneDocs is not only a document viewer and editor — it is a local-first workspace for **electronic filing, structured form filling, secure document delivery, and Verifiable Credentials (VC)**.

## 1. Form Assist (Unified Binding IR)

Fill and validate DOCX, XLSX, PDF (AcroForm), and XML application forms bidirectionally using Vault notes and structured sources through soraneDocs' unified **Binding IR**.

- **Web**: Launch the filing workflow via `start_electronic_filing` or open a form template directly in the browser.
- **Desktop**: Open the target form (DOCX / XLSX / PDF / XML) and inspect/fill bound fields while preserving existing layout and cell formatting.

## 2. Building Confirmation & Public-Sector Forms

- Validate shared property datasets and populate building confirmation DOCX forms and XLSX construction/energy sheets while preserving original formatting.
- Support bidirectional **ICBA XML** conversion, revision diffs, and IFC metadata extraction.

## 3. Spot Roster & Zero-Knowledge Delivery

- **Spot Relay**: Aggregate JSON responses into `.sheet.md` workbooks using `SORANE.JSONTABLE` and `FIELDMATCH`. Try it with `spot-roster-template.sheet.md`.
- **Delivery**: Exchange sensitive records (such as school records or filing packages) using end-to-end post-quantum hybrid encryption (X-Wing).

## 4. Verifiable Credentials (SD-JWT / mDOC / OID4VP)

- Bind spreadsheet cells to mandatory (`claim.*`) and selective-disclosure (`sd.*` + `disclose.*`) claims to preview SD-JWT or ISO/IEC 18013-5 mDOC credentials and prepare OID4VP presentations.
- Built-in templates include `pid`, `mdl`, `employee`, `enrollment`, and `completion`.
- Before submitting files, run pre-submission risk inspection/sanitization and Digital Agency machine-readability checks.
