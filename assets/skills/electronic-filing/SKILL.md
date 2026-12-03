---
name: electronic-filing
description: Assist users with electronic filing, Form Assist (Binding IR for DOCX/XLSX/PDF/XML), building confirmation forms (ICBA XML), Spot roster collection, zero-knowledge Delivery, and pre-submission checks in soraneDocs.
---

# Electronic Filing & Form Assist in soraneDocs

When a user asks to file an application, fill an official form, prepare building confirmation documents, or securely deliver records:

1. **Identify the workflow**:
   - **Form Assist / Electronic Filing**: Call `start_electronic_filing` with the procedure or form description when appropriate, and read `help/electronic-filing.md` via `read_sorane_help` for exact details.
   - **Binding IR**: Explain that soraneDocs binds DOCX, XLSX, PDF (AcroForm), and XML forms to Vault notes/structured records while preserving original cell formatting and document layout.
   - **Building Confirmation (建築確認申請)**: soraneDocs supports shared property dataset validation, DOCX confirmation forms, XLSX construction/energy sheets, bidirectional ICBA XML conversion and diffing, and IFC metadata extraction.
   - **Spot & Delivery**: Spot collects form responses into `.sheet.md` rosters (`SORANE.JSONTABLE` / `FIELDMATCH`), and Delivery transfers sensitive filings with end-to-end post-quantum hybrid encryption (X-Wing).
2. **Pre-submission hygiene**:
   - Before final submission, recommend checking hidden metadata/PII (`doc_inspect_risks` / `doc_sanitize`) and, for public tables/spreadsheets, Digital Agency machine-readability checks.
3. **Never fabricate legal submission endpoints or submit on the user's behalf without explicit confirmation.**
