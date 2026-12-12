<p align="center"><b>English</b> | <a href="docs/README-ja.md">日本語</a></p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="asset/sorane-docs-lockup-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="asset/sorane-docs-lockup-light.svg">
    <img src="asset/sorane-docs-lockup-light.svg" alt="soraneDocs — Powered by ibisOffice" width="340">
  </picture>
</p>

<p align="center">
  <b>An experimental, feature-extended fork of <a href="https://github.com/ibisjp/ibis-office">ibisOffice</a> built with Rust and GPUI.</b><br>
  Mobile porting (iOS &amp; Android), Markdown/Mermaid/PlantUML knowledge workspaces, extended document &amp; diagram formats, BI/data ingestion, and AI assistance.
</p>

<p align="center">
  <a href="https://docs.sorane.dev">Try the Web App (docs.sorane.dev)</a> ·
  <a href="https://sorane.dev/apps.html#デスクトップ版のダウンロード">Desktop downloads (macOS and Linux)</a> ·
  <a href="https://docs.sorane.dev/gallery/">Sample gallery</a> ·
  <a href="docs/developer-guide.md">Developer Guide</a> ·
  <a href="docs/mcp.md">MCP setup</a> ·
  <a href="docs/fork-feature-differences.md">Feature Differences</a> ·
  <a href="docs/fork-workflow.md">Fork Workflow</a>
</p>

---

<!-- TODO: Add soraneDocs screenshots here -->

## What is soraneDocs?

**soraneDocs** is an active fork of [ibisOffice](https://github.com/ibisjp/ibis-office) maintained in `sorane-dev/docs`. Inheriting upstream's Rust + GPUI rendering engine, OOXML (`.docx`, `.xlsx`, `.pptx`) compatibility, and MCP foundation, this fork drives both **upstream contributions** and **domain/platform extensions**:

- **Upstream Contributions (Adopted & Proposed)**: Because `ibisjp/ibis-office` restricts pull requests to repository collaborators, improvements are developed here as verifiable proof-of-concept commits and proposed via GitHub Issues. Many have already been **adopted into upstream**, while others remain **proposed (open)** for review.
- **Extended Workspace & Platform**: Brings mobile native support (iOS & Android), a lightweight Slint Pocket edition, an Obsidian-style Markdown/diagram workspace with unified Binding IR, legacy/CAD/GIS/civic/medical document formats, BI/external data ingestion, AI assistance, and PWA/Vault integration to `docs.sorane.dev` and desktop/mobile builds.

For core ibisOffice benchmarks and commercial licensing, see the [upstream repository](https://github.com/ibisjp/ibis-office).

## Included from ibisOffice 0.8.12

- **AI Assistant & 19 languages** — Built-in AI Assistant panel supporting OpenAI-compatible services, Claude, Gemini, Amazon Bedrock, and Azure OpenAI with staged proposals, single-step Undo, and OKF knowledge folder reading ([#229](https://github.com/ibisjp/ibis-office/issues/229), [#231](https://github.com/ibisjp/ibis-office/issues/231), [#283](https://github.com/ibisjp/ibis-office/issues/283)); 19 interface languages with right-to-left layout for Hebrew and Arabic.
- **Expanded file formats, PDF/A & encryption** — Editable Hancom HWP 5.0 / HWPX ([#288](https://github.com/ibisjp/ibis-office/issues/288)), Microsoft Visio `.vsdx` viewing and drawing window ([#292](https://github.com/ibisjp/ibis-office/issues/292)), DocuWorks binders `.xbd` ([#254](https://github.com/ibisjp/ibis-office/issues/254)), Microsoft Access `.mdb`/`.accdb` SQL sources ([#320](https://github.com/ibisjp/ibis-office/issues/320)), XML display definitions `*.view.json` ([#293](https://github.com/ibisjp/ibis-office/issues/293)), CycloneDX SBOM/CBOM & OSV-Scanner review workbooks ([#279](https://github.com/ibisjp/ibis-office/issues/279), [#280](https://github.com/ibisjp/ibis-office/issues/280)), PDF/A-2b / PDF/A-3b archival export, and password-protected Office files and PDFs ([#347](https://github.com/ibisjp/ibis-office/issues/347), [#352](https://github.com/ibisjp/ibis-office/issues/352)).
- **Spreadsheets, VC & SQL** — Cross-file SQL aggregation over CSV, TSV, Parquet, JSON, JSON Lines, Arrow IPC, Avro, SQLite, and Access ([#263](https://github.com/ibisjp/ibis-office/issues/263), [#320](https://github.com/ibisjp/ibis-office/issues/320)), dynamic grid expansion, Excel 365 `@` operator, bundled character-variant dictionary for `IBIS.FIELDMATCH`, Verifiable Credentials (`ibis-vc` + `sorane-vc`), and Windows-aligned print layout.
- **Documents, Markdown/Marp & platform** — Word text effects/WordArt, mouse-draggable table borders, manuscript paper, rebuilt ODF 1.3 `.odt` saving, CommonMark 0.31.2 full 652-example Markdown round-trip ([#286](https://github.com/ibisjp/ibis-office/issues/286)), Marp slide round-trip, offline certificate revocation/coverage checks ([#232](https://github.com/ibisjp/ibis-office/issues/232)), macOS/iOS Quick Look thumbnails, and Windows ARM64 builds without VC++ Redistributable ([#282](https://github.com/ibisjp/ibis-office/issues/282), [#370](https://github.com/ibisjp/ibis-office/issues/370)).

See the [ibisOffice 0.8.12 release notes and upstream downloads](https://github.com/ibisjp/ibis-office/releases/tag/v0.8.12) and [CHANGELOG.md](CHANGELOG.md).

## Capabilities and fork extensions

Issue links give the history of individual contributions, including extensions that go beyond the 0.8.12 baseline above.

Both the desktop and Web apps edit OOXML documents, spreadsheets and presentations (`.docx`, `.xlsx`, `.pptx`). Supported OpenDocument files (`.odt`, `.ods`, `.odp`) can be opened and saved to the corresponding OOXML format. The previews and conversions below have format-specific limits.

### 1. Mobile Porting (iOS & Android), Pocket Edition & Cross-Platform GPUI
- **iOS & Android Native Port** *(Proposed: [#247](https://github.com/ibisjp/ibis-office/issues/247))*: Ported the GPUI + `gpui-pre-wgpu` stack to native Android (`crates/gpui-android`) and iOS (`crates/gpui-ios`), adding mobile start views, unified responsive breakpoints, drill-down command sheets, touch/surface lifecycle handling, automated Android App Bundle deployment to Google Play internal testing, and automated native store screenshot capture CI across Android, iPhone, iPad, and macOS ([docs/store-beta-ja.md](docs/store-beta-ja.md)).
- **Sorane Pocket (`crates/sorane-pocket`)** *(Fork)*: Lightweight Slint UI (`320×170`) edition targeting handheld/embedded Linux devices such as the M5Stack Cardputer Zero ([docs/cardputer-zero.md](docs/cardputer-zero.md)).
- **Platform Fixes** *(Adopted: [#256](https://github.com/ibisjp/ibis-office/issues/256), [#147](https://github.com/ibisjp/ibis-office/issues/147))*: Fixed Android file-picker return crashes and Ubuntu AppImage dock icon registration.

### 2. Knowledge Workspace, Live Base View, Dynamic Ontology & Binding IR
- **Markdown, Mermaid, PlantUML, Marp & Design Systems** *(Adopted: [#226](https://github.com/ibisjp/ibis-office/issues/226), [#286](https://github.com/ibisjp/ibis-office/issues/286) / Fork)*: CommonMark 0.31.2 full 652-example round-trip, block-level `SourceMap`, surgical WYSIWYG writeback, bidirectional cursor/scroll sync, Marp slide authoring with dynamic choreography (wordclouds, auto-Morph, code-morph, interactive quizzes, animated Sankey/waterfall charts, architecture tours), and pure-Rust offline Mermaid/PlantUML rendering ([docs/plantuml-sequence-conversion.md](docs/plantuml-sequence-conversion.md)). Includes auto-preprocessed extended dialects (BibTeX/Quarto, policy Shinkyu/lint, SQL reproducible reports, Keep a Changelog DOCX, Vault task trackers), DOCX-to-Markdown reverse migration, unified `styles.yaml`/`layouts.yaml` & DS-671.1 DADS design-system templates with W3C DTCG import, specification diagnostics, Redline DOCX, `xml2rfc`, and IETF RFC `.txt`/`.xml` import with SVG diagram upgrade.
- **Obsidian-Style `SoraneWorkspace` & Live Base View** *(Fork)*: Desktop shell (`crates/sorane-workspace`) with split panes, tab pinning, session persistence, command palette, daily notes, inline note creation, drag-and-drop moves, auto-rewritten Wiki links on rename, `.trash` soft-delete, background Vault auto-refresh, GUI AI sidecar extraction, Binary Inspector, GitHub repository search/switching, OKF v0.3 knowledge items, Tag Browser, Outgoing Links, Local Graph, Outline, Office Inspector, and Git dock. **Live Base View** (`⇧⌘D` / `Ctrl+Shift+D`) turns any local folder (including OneDrive / Google Drive / Git sync folders) into a zero-lock-in multi-format database across Markdown, PDF, XLSX, DOCX, CSV, XML, and VCs—supporting OKF `*.base.md` and Obsidian `.base` views, non-destructive `*.meta.md` sidecars, surgical Markdown frontmatter updates, Turso SQL tables (`vault_base_summary` / `vault_object_props`), Right Dock Live Context, and one-click `.xlsx` / JSON-LD export ([docs/design/live-base-dynamic-ontology.md](docs/design/live-base-dynamic-ontology.md)).
- **Dynamic Ontology, Entity Resolution & Actionable Governance** *(Fork)*: Bottom-up dynamic `PropertyCrosswalk` merge suggestions and persistence (`type: ontology-crosswalk`), cross-Vault Japanese-aware Entity Resolution (handling `株式会社`/`㈱`/`(株)` variants), Golden Entity Record synthesis with conflict detection and Binding IR prefill payload conversion, Data Health auditing (schema drift, entity variants, stale items, orphan sidecars) with one-click previewed unification, typed Data Lineage graphs with Mermaid output, declarative `type: ontology-action` definitions, and Schema.org / Dublin Core JSON-LD export.
- **Unified Binding IR & Form Assist** *(Fork)*: Non-invasive bidirectional `BindingSpec` (`crates/ibis-formats/src/binding_ir/`) connecting Vault extracted sources, profiles, and VCs to XLSX, XML, PDF AcroForm, and DOCX forms with Draft 2020-12 schema generation and `preview_id`-guarded 1-Undo application ([docs/design/binding-ir-architecture.md](docs/design/binding-ir-architecture.md)).

### 3. Extended Document, CAD/BIM/GIS & Legacy Formats
- **PDF, XPS/OpenXPS & OFD** — Fixed-layout viewing and conversion to Markdown with figures or plain text. [PDF signature inspection](docs/signature-inspection.md)
- **Ichitaro & OASYS** — Read-only Ichitaro preview for `.jtd`, `.jtt` and `.jttc`, with export to HTML or conversion to editable DOCX. OASYS supports previewing online documents identified by their signature and OASYS/Win `.oas` and `.oa2`. [Ichitaro preview and conversion limits](docs/jtd-preview.md)
- **Visio (`.vsdx`), DocuWorks (`.xdw`/`.xbd`) & Hancom (`.hwp`/`.hwpx`)** *(Adopted in 0.8.11: [#292](https://github.com/ibisjp/ibis-office/issues/292), [#254](https://github.com/ibisjp/ibis-office/issues/254), [#288](https://github.com/ibisjp/ibis-office/issues/288))*: Viewing/editing Visio drawings, read-only DocuWorks documents and binders, and editable HWP/HWPX with DOCX export.
- **Unified Office Format (UOF / `.uot`) & WordPerfect (`.wpd`)** *(Fork)*: Native UOT document/image import, plus WordPerfect 6.x (`.wpd`, `.wp6`) text, table, and WPG 2 vector/bitmap/gradient import with editable DOCX Save As ([WordPerfect scope and limits](docs/fork-feature-differences.md#wordperfect-の互換性)).
- **CAD, BIM, GIS & GeoTIFF** *(Fork)*: Viewing and Markdown/structured extraction for DXF, SXF (`.sfc` and `.p21` drawings, plus `.sfz` and `.p2z` archives), JWW, IFC, CityGML, J-LandXML (terrain TIN, alignments, station equations and section summaries), GSI Fundamental Geospatial Data GML (standalone & ZIP), GeoTIFF (coordinates & signed rasters), GeoJSON, Shapefile/DBF, KML/KMZ, GPX, and GTFS.
- **Point clouds, GeoPackage & HDF5** *(Fork)*: LAS/LAZ plan preview with CRS, point counts, elevation range, and classification counts; desktop GeoPackage (`.gpkg`) layer inventory and bounded vector map preview; and read-only HDF5 (`.h5`, `.hdf5`, `.he5`) group/dataset inventory and observation attributes ([GeoPackage & HDF5 scope](docs/fork-feature-differences.md#geopackage-の閲覧)).
- **EPUB 3, IDML, Legacy DBs, Production Images & Structured Data** *(Fork)*: Native EPUB 3 and Adobe InDesign IDML import; Access (`.mdb`/`.accdb`), ESE (`.edb`/`.sdb`), Outlook (`.ost`/`.pst`), dBase, BSON, and tensor (`.npy`/`.npz`/`.safetensors`) inspection; HEIC, DPX, Cineon, OpenEXR, and JPEG 2000 preview ([docs/production-image-preview-ja.md](docs/production-image-preview-ja.md)); plus structured preview for Parquet, Arrow IPC, JSONL, YAML, TOML, Jupyter notebooks, and RDF.
- **Interactive 3D preview** *(Fork)*: WebGL 2 / WebGPU viewer (`crates/ibis-wgpu-viewport`) for PLATEAU CityGML building surfaces (EPSG:6697, LOD1/2), individual B3DM tiles, and local IFC, GLB, OBJ, and STL models with IFC component inspection and native Android/iOS preview.
- **XML and structured data** — Specialized views for XBRL (including editable XLSX import), MSPDI, and CALS/EC, user-supplied desktop XML display definitions (`*.view.json`), and JSON/JSONL schema validation. [Structured data preview](docs/structured-data-preview.md)
- **OOXML & ODF Compatibility** *(Adopted: [#190](https://github.com/ibisjp/ibis-office/issues/190), [#221](https://github.com/ibisjp/ibis-office/issues/221))*: Office 2007 Standard encryption decryption, DOCX `w14:paraId` preservation, and extended ODF nested/hidden-row/column import.

### 4. BI, Data Analytics, EDINET & CBOM Migration Analytics
- **Cross-format SQL, Legacy DBs & Refreshable Tables** *(Adopted in 0.8.11: [#263](https://github.com/ibisjp/ibis-office/issues/263), [#320](https://github.com/ibisjp/ibis-office/issues/320) / Fork)*: Join CSV, Parquet, Arrow IPC, JSON Lines, Avro, SQLite, Access, ESE, and Outlook stores via Turso SQL (`data-sources` feature-gated). The fork adds named Excel table exports, refreshable bindings, schema-change detection, quality gates, and encoding-preserving CSV saving.
- **Data Analysis, Modeling & EDINET Reporting** — PivotTable calculated fields/items and drill-down, cohort charts, statistical analysis, forecast sheets, Solver, Quick Analysis, Assistant BI analysis, and EDINET financial fact extraction into portable Markdown reports and slides.
- **Machine Readability & Reconciliation** — Digital Agency Harunobu checks, data cleansing & variant clustering ([docs/design/data-cleansing-phase1.md](docs/design/data-cleansing-phase1.md)), and external reconciliation for names/character variants, companies, phone numbers, and ABR addresses. [Machine readability](docs/machine-readability.md)
- **Security, Compliance & PQC Migration Analytics (SBOM/CBOM)** *(Adopted in 0.8.11: [#279](https://github.com/ibisjp/ibis-office/issues/279), [#280](https://github.com/ibisjp/ibis-office/issues/280) / Fork)*: CycloneDX 1.6 SBOM/CBOM and OSV-Scanner review workbooks, extended in the fork with NIST IR 8547 / CNSA 2.0 / CRYPTREC PQC migration risk tiering, HNDL prioritization, carry-forward ledgers (`--export cbom-migration`), observed PKI-to-CBOM reconciliation, and cross-build SQLite cryptographic asset search.

### 5. AI Assistant, Voice & MCP Server Extensions
- **Unified AI Assistant Panel, Bedrock SSO & DLP Guard** — Unified AI Assistant sidebar, entry points, and connection preferences supporting OpenAI-compatible APIs, Claude, Gemini, pure-Rust AWS Bedrock (profile & SSO auth), and Azure OpenAI on desktop; standalone AI connections with AES-GCM key sealing, fetch SSE streaming, full in-memory document catalog, `AssistantReview` staging, e-Gov Law API proxy, skill picker, and AI send log on Web. Includes outbound AI & MCP DLP scanning/masking (with local loopback LLM exemption), external read-only MCP tool connections, headless layout inspection, and voice command search / read-aloud / Gemini Live voice interaction via Web Speech and Android speech bridges.
- **Vault Ontology & Live Base MCP Suite (10 tools)** *(Fork)*: `--allow-dir`-bounded tools for Coding Agents and Assistant to inspect Vault schemas (`app_get_vault_ontology_summary`), query multi-format Base Views (`app_query_vault_base`), run Entity Resolution & Golden Record synthesis (`app_get_vault_entity_clusters`), audit Data Health (`app_get_vault_data_health`), trace Data Lineage with Mermaid output (`app_get_vault_lineage`), list declarative actions (`app_list_vault_ontology_actions`), export JSON-LD (`app_export_vault_ontology_jsonld`), persist Crosswalk aliases (`app_apply_vault_crosswalk_alias`), unify entity variants (`app_unify_vault_entity_variants`), and export Base tables to `.xlsx` (`app_export_vault_base_xlsx`).
- **Extended Document, Binding IR & Legacy DB MCP Tools** — Unified Binding IR (`app_*_binding_*`), Jet/ESE/Outlook/SQLite migration, PDF page ops & FOI redaction, tabular anonymization, accessibility/CUD lint, document comparison, pre-submission inspection & sanitization, DOCX mail merge, XLSX/CSV consolidation, mail/archive extraction, VBA static analysis, CAD/BIM/GIS extraction, building confirmation, and credential workflows. [MCP setup and tool reference](docs/mcp.md)

### 6. Japanese Typography, Accessibility, Civic, Legal, Medical, FOI & PKI/Trust
- **Japanese Typography & Fonts** *(Adopted: [#158](https://github.com/ibisjp/ibis-office/issues/158), [#160](https://github.com/ibisjp/ibis-office/issues/160), [#193](https://github.com/ibisjp/ibis-office/issues/193), [#222](https://github.com/ibisjp/ibis-office/issues/222), [#230](https://github.com/ibisjp/ibis-office/issues/230), [#248](https://github.com/ibisjp/ibis-office/issues/248), [#251](https://github.com/ibisjp/ibis-office/issues/251))*: IVS / Japanese Government Standard Characters rendering & macOS glyph fixes, MS Mincho substitution fix, Japanese symbol/kana advance width & GPOS offset tuning, vertical emphasis mark placement, vertical table cell orientation/merging, and justified bullet layout fixes.
- **Accessibility (WCAG 2.1 AA / PDF/UA-1)** *(Fork)*: Workspace and canvas AccessKit UIA metadata, Web semantic DOM bridge, tagged PDF/UA-1 export & metadata stamping, SVG a11y, and PPTX/XLSX/DOCX/CUD accessibility linting.
- **FOI PDF Redaction, Anonymization & Leak Prevention** *(Fork)*: Glyph-level surgical PDF redaction (Form/Image XObjects, inline image pixel redaction, vertical Identity-V CID splitting, OCR text-index scanning, on-page drag-to-redact with live preview, PII candidate scanner, reason-code overlays, law profiles, verified audit certificates, batch folder & one-step Office-to-PDF redaction, browser-local WASM redaction); tabular k-anonymity / l-diversity anonymization modal & MCP tools; pre-send OOXML sanitization dialog; public-release copy & controlled distribution ZIP wizard; vector PDF classification banners; and sensitive/encrypted document exclusions from auto-backups, AutoRecover, and crash reports.
- **Building Confirmation Workflows (MLIT / ICBA XML / IFC)** *(Fork: [#326](https://github.com/sorane-dev/docs/issues/326)–[#330](https://github.com/sorane-dev/docs/issues/330))*: Common property schema validation, DOCX/XLSX prefill preserving existing cells and formatting, ICBA building confirmation XML bidirectional conversion & diffing, and IFC metadata extraction ([docs/building-confirmation-forms-ja.md](docs/building-confirmation-forms-ja.md), [docs/building-icba-xml-ja.md](docs/building-icba-xml-ja.md)).
- **Offline PKI, PQC, Envelopes & Supply-Chain Trust (`crates/sorane-pki`)** *(Fork)*: Pure-Rust RustCrypto inspection of X.509/CMS/PDF detached signatures (RSA, ECDSA, ML-DSA-87), PQC / Hybrid / Catalyst OIDs, CT SCT extensions, CAdES/PDF long-term signature preservation timelines with Mermaid diagrams, IETF PLANTS Merkle Tree Certificates (MTC), Sigstore Bundles / `.intoto.jsonl` / in-toto SLSA provenance, JWK/JWKS (private-key redacted), OpenPGP & OpenSSH SSHSIG inspection/signing/verification, `age-v1` public-key and OpenPGP v6 AES-256-GCM envelopes with in-memory decryption and passwordless distribution, plus embedded OOXML/PDF C2PA provenance inspection and lossless sanitize policy. [Signature inspection and trust limits](docs/signature-inspection.md#pdf-detached-cms-signatures)
- **Legal, Medical & Structured Forms** — Lawtext and e-Gov XML conversion, comparison and bill drafting, tagged DOCX form filling, plus DPC table import and non-diagnostic DICOM image insertion with anonymization. The fork also previews UKE, FHIR, CDA, and HL7 v2. [Bill drafting](docs/lawtext-five-set-ja.md)
- **Digital Credentials (`crates/sorane-vc`), Native IC Cards (`crates/sorane-identity`) & Spot** *(Adopted in 0.8.11: [#232](https://github.com/ibisjp/ibis-office/issues/232) / Fork)*: Image & document C2PA verification, SD-JWT / mDOC / ECDSA-SD-2023 / OID4VP creation and verification, native PC/SC IC card evidence (`sorane-card` / `--card` for My Number Card, Driver's License, and Passport; [docs/mynumber-identity-vc.md](docs/mynumber-identity-vc.md)), plus **Spot Relay** for encrypted form responses and roster export. Standalone encrypted document delivery is maintained in [soraneSend](https://github.com/sorane-dev/send) ([integration boundary](docs/design/soranesend-integration.md)).

### 7. Web (Wasm/WebGPU), PWA, Auth, Modular Crates & Supply Chain
- **Web Delivery, Parity & Touch** *(Adopted: [#152](https://github.com/ibisjp/ibis-office/issues/152), [#157](https://github.com/ibisjp/ibis-office/issues/157), [#207](https://github.com/ibisjp/ibis-office/issues/207), [#212](https://github.com/ibisjp/ibis-office/issues/212) / Fork)*: Chunked Wasm delivery for CDN limits, on-demand/static CJK font glyph fetching, two-finger pinch-to-zoom, macOS browser shortcuts, Web Vault mutation persistence & multi-vault sessions, Binary Inspector, tab eviction reload, IndexedDB AutoRecover, in-memory Turso SQL (Live Base View, Parquet, Arrow IPC, JSONL), XLSX data queries & media/repair panels, Form Assist Web Vault & AcroForm prefill, encrypted document open/password protection, offscreen PNG/GIF & vector N-up PDF exports, offline PDF page ops & redaction, VSDX save/PDF parity, and dedicated Web Workers for offline C2PA Content Credentials verification, SQLite/MDBX/GeoPackage (2D vector SVG & XLSX Get Data), and on-demand codecs (7z, PSD, OpenEXR, JXL, DICOM JPEG-LS/JXL).
- **PWA, Auth Hub & HTML Export** — Installable Web app with per-document `FileSystemFileHandle` save binding, byte-preserving CSV saves, multi-window file launch, deferred reload on dirty tabs, unified Account Auth Hub (OAuth/OIDC, persistent Google `refresh_token`, GitHub App Vault, Google Drive saving), macOS Passkey Associated Domains, and structured HTML export ([docs/browser-html-export.md](docs/browser-html-export.md)).
- **Modular Fork Crates, Performance & Provenance** — Standalone `crates/sorane-pki`, `crates/sorane-vc`, `crates/sorane-identity`, `crates/sorane-format-kit`, `crates/sorane-workspace`, `crates/ibis-ocr`, `crates/ibis-asr`, and `crates/ibis-wgpu-viewport` crates with optional feature gates (`data-sources`, `c2pa-provenance`) to minimize upstream merge friction; hot-path caching; CycloneDX 1.6 SBOM/CBOM generation and GitHub Artifact Attestations for Linux AppImage builds.

## Supported File Formats & Maturity

`soraneDocs` classifies format support into three maturity tiers based on editing, visual fidelity, and regression coverage:

- **Production**: Full editing, native save or OOXML/XLSX/DOCX export, and comprehensive regression tests.
- **Mature Preview**: Structured Markdown/SVG/3D extraction, workbook export, or signature verification with public-sample or synthetic regression tests (read-only or export-only).
- **Basic / Experimental**: Metadata, text, or summary extraction; targeted for deeper layout, geometry, or round-trip improvements in the [Format Maturity & New Format Roadmap](docs/design/format-maturity-roadmap.md).

| Category | Formats & Extensions | Capabilities | Maturity |
| --- | --- | --- | --- |
| **Core Office & Markdown** | `.docx`, `.xlsx`, `.pptx`, `.md`, `.markdown` (CommonMark 0.31.2, Marp, Mermaid, PlantUML) | Full edit, save, PDF/HTML/Markdown export | Production |
| **OpenDocument & Korean/WP** | `.odt`, `.ods`, `.odp`, `.hwp`, `.hwpx` | Edit & save (`.odt` native; others to OOXML/Markdown) | Production / Mature Preview |
| **Fixed Layout & E-Books** | `.pdf`, `.xps`, `.oxps`, `.ofd`, `.epub`, `.idml` | Page/text/image viewing, FOI PDF redaction, Markdown export | Mature Preview (`.pdf`) / Basic (`.idml`, `.ofd`) |
| **Japanese Legacy Word Processors** | `.jtd`, `.jtt`, `.jttc` (Ichitaro), `.oas`, `.oa2` (OASYS), `.xdw`, `.xbd` (DocuWorks), `.jsd`, `.jst`, `.jhd`, `.jhb` (JustSystems), `.xvcd` (xfy XVCD) | Read-only preview, HTML/DOCX conversion (`.jtd`), binder & legacy sheet inspection, XVCD XPath/XLSX/BindingSpec migration | Mature Preview (`.jtd`, `.xvcd`) / Basic (`.oas`, `.xdw`, `.jsd`/`.jhd`) |
| **Other Legacy Office** | `.wpd`, `.wp6` (WordPerfect), `.uot` (UOF), `.one` (OneNote), `.pages`, `.numbers`, `.key` (iWork), `.pub` (Publisher), `.xsn` (InfoPath), `.vsd` (Legacy Visio), `.vsdx` (Visio) | `.vsdx` edit/save; `.wpd`/`.uot` DOCX export; `.xsn` SVG + XLSX export; others summary/text preview | Production (`.vsdx`) / Mature Preview (`.xsn`) / Basic (`.wpd`, `.uot`, `.one`, iWork, `.pub`, `.vsd`) |
| **Japanese e-Filing, Medical & Civic XML** | e-Tax/eLTAX (`.xtx`, `.xml`), e-Gov XML/ZIP (`XML+XSL+XMLDSig`), MynaPortal 特定健診 CDA / 医療費通知 (`.xml`, `.zip`), JPO ST.96/ST.36 (`.xml`), Lawtext, ICBA 建築確認 XML, HL7 FHIR Bundle / CDA / v2, DICOM (`.dcm`), UKE, DPC | Structured Markdown, XLSX export (特定健診/医療費), XMLDSig/XAdES crypto verification, non-diagnostic image embedding | Mature Preview (Lawtext: Production) |
| **Financial, Commerce & Standards XML/JSON** | XBRL / EDINET, Inline XBRL (`.xhtml`/`.htm`), TDnet ZIP, XBRL-JSON / XBRL-CSV (OIM), ISO 20022 (`pain.001`/`camt.053`/`pacs.008`), JP PINT / UBL 2.1 Invoice/CreditNote, SDMX-ML/JSON, e-Stat XML/JSON, CALS/EC, MSPDI (`.xml`) | Bidirectional JP PINT ↔ XLSX; EDINET/OIM/ISO 20022/SDMX/CALS/EC → XLSX; SVG KPI/Gantt charts; Markdown | Production (JP PINT, EDINET) / Mature Preview (iXBRL, OIM, ISO 20022, SDMX, CALS/EC) / Basic (MSPDI) |
| **Open Data, Scholarly & Technical Docs** | CKAN, DCAT-AP (JSON-LD / RDF/XML), Frictionless Data Package, OCDS, JATS (J-STAGE / PMC), TEI P5, NDL Search (OAI-PMH / SRU / DC-NDL), DITA / DocBook, LaTeX (`.tex`), AsciiDoc (`.adoc`), reStructuredText (`.rst`), SFNT Fonts (`.ttf`, `.otf`), BPMN / Draw.io (`.bpmn`, `.drawio`, `.dio`) | Dataset/article/diagram Markdown summary, SVG font specimen & diagram preview | Mature Preview (DCAT/CKAN/OCDS/JATS/TEI/NDL/BPMN/Draw.io/Fonts) / Basic (DITA/DocBook) |
| **Disaster & Transit** | JMA 防災情報 XML, L-Alert / 公共情報コモンズ (`EDXLDistribution`), GTFS (`.zip`), GTFS-RT (`.pb`), NeTEx XML | Alert/feed Markdown summary, route/stop tables | Mature Preview |
| **Geospatial & Cloud-Native GIS** | MOJ 登記所備付地図 XML/ZIP, SIMA (`.sim`), FlatGeobuf (`.fgb`), GeoParquet (`.parquet`), PMTiles (`.pmtiles`), 3D Tiles (`tileset.json`/`.b3dm`), CityGML/PLATEAU, FGD GML, GSI DEM, KSJ (GeoJSON ZIP / JPGIS), J-LandXML, GeoJSON, Shapefile, KML/KMZ, GPX, GeoTIFF, GeoPackage (`.gpkg`), LAS/LAZ | 2D SVG map/region preview, 3D WebGPU viewport (PLATEAU/IFC/B3DM), GeoPackage XLSX + Web/Desktop parity, GeoParquet metadata | Mature Preview (2D GIS/MOJ/SIMA/FGB/PMTiles/GeoPackage/3D Tiles region) / Basic (LAS/LAZ) |
| **CAD & BIM** | `.dxf`, `.sfc`, `.p21`, `.sfz`, `.p2z` (SXF), `.jww` (JW_CAD), `.ifc`, `.glb`, `.obj`, `.stl` | 2D SVG projection (incl. JWW points & dimensions), 3D viewport (IFC/GLB/OBJ/STL), component inspection | Mature Preview (DXF/SXF/IFC/JWW) |
| **Tabular, DB, PIM, Archives & Security** | `.csv`, `.tsv`, `.parquet`, `.arrow`, `.avro`, `.sqlite`, `.mdb`/`.accdb`/`.mde`/`.accde`, `.edb`/`.sdb`, `.ost`/`.pst`, `.dbf`, `.h5`/`.hdf5`, `.npy`/`.npz`/`.safetensors`, `.eml`/`.msg`/`.mbox`, `.ics`/`.vcf`, `.zip`/`.7z`/`.lzh`, CycloneDX SBOM/CBOM, SPDX 2.3/3.0, CSAF 2.0, OpenVEX, SARIF, OSV, PKI/C2PA/VC | Cross-format SQL (Turso), XLSX export (incl. Access tables/catalog), Mermaid ER diagrams, PQC migration ledgers, signature/C2PA inspection, email/archive listing | Production (CSV/Parquet/SQLite/SBOM/SPDX) / Mature Preview (Access/PKI/VC/PIM/Email/Archive) / Basic (`.edb`, `.ost`/`.pst`, `.h5`) |

## Upstream vs. Fork Summary

For a commit-level and module-level breakdown of what is shared with upstream `main` versus what remains fork-specific, see [docs/fork-feature-differences.md](docs/fork-feature-differences.md). For crate architecture and wiring checklists, see [docs/developer-guide.md](docs/developer-guide.md).

In addition to the proposed/fork-only capabilities above, `soraneDocs` intentionally diverges from upstream in packaging and safety:
- Uses distinct `soraneDocs` branding and app identifiers so desktop/mobile builds can coexist with `ibisOffice`.
- Disables inherited auto-update checks and Windows automatic "Open With" registration to avoid pointing at upstream feeds or overwriting upstream associations.

## Building & Development

```bash
git clone --recurse-submodules https://github.com/sorane-dev/docs.git
cd docs
cargo build --release
```

- **Web edition**: `scripts/build-web.sh --release` (outputs static Wasm/WebGPU, Spot, and MDBX assets in `www/`).
- **Desktop bundles**: `scripts/bundle-macos.sh --release`, `scripts/bundle-linux.sh --release`, or `cargo build --release -p ibis-office-app` on Windows.
- **Developer guide & branch workflow**: See [docs/developer-guide.md](docs/developer-guide.md) and [docs/fork-workflow.md](docs/fork-workflow.md) for crate maps, wiring checklists, testing, CI verification, and deployment details.

## License & Attribution

- **Powered by [ibisOffice](https://github.com/ibisjp/ibis-office)** (in accordance with [docs/TRADEMARK.md](docs/TRADEMARK.md)).
- Licensed under **AGPL-3.0-only** — see [LICENSE](LICENSE).
- Original copyrights in ibisOffice are held by ibis inc. Third-party notices are listed in [docs/THIRD-PARTY-NOTICES.md](docs/THIRD-PARTY-NOTICES.md).
