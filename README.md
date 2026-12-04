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
- **Extended Workspace & Platform**: Brings mobile native support (iOS & Android), a lightweight Slint Pocket edition, an Obsidian-style Markdown/diagram workspace with unified Binding IR, legacy/CAD/GIS/civic/medical document formats, BI/external data ingestion, AI assistance, zero-knowledge PQC document delivery, and PWA/Vault integration to `docs.sorane.dev` and desktop/mobile builds.

For core ibisOffice benchmarks, baseline features, and commercial licensing, see the [upstream repository](https://github.com/ibisjp/ibis-office). The [upstream ibisOffice 0.8.10 release](https://github.com/ibisjp/ibis-office/releases/tag/v0.8.10) includes a Windows ARM64 build.

## Key Contributions & Fork Capabilities

Each area below summarizes what this fork has built and contributed — noting items **Adopted** in upstream `ibisOffice`, **Proposed** via upstream Issues, and **Fork** extensions.

### 1. Mobile Porting (iOS & Android), Pocket Edition & Cross-Platform GPUI
- **iOS & Android Native Port** *(Proposed: [#247](https://github.com/ibisjp/ibis-office/issues/247))*: Ported the GPUI + `gpui-pre-wgpu` stack to native Android (`crates/gpui-android`) and iOS (`crates/gpui-ios`), adding mobile start views, touch/surface lifecycle handling, and automated Android App Bundle deployment to Google Play internal testing.
- **Sorane Pocket (`crates/sorane-pocket`)** *(Fork)*: Lightweight Slint UI (`320×170`) edition targeting handheld/embedded Linux devices such as the M5Stack Cardputer Zero ([docs/cardputer-zero.md](docs/cardputer-zero.md)).
- **Platform Fixes** *(Adopted: [#256](https://github.com/ibisjp/ibis-office/issues/256), [#147](https://github.com/ibisjp/ibis-office/issues/147))*: Fixed Android file-picker return crashes and Ubuntu AppImage dock icon registration.

### 2. Markdown, Mermaid & PlantUML Integration / Knowledge Workspace & Binding IR
- **Markdown & Mermaid Foundation** *(Adopted: [#226](https://github.com/ibisjp/ibis-office/issues/226))*: Native Markdown round-trip conversion, clipboard/CLI integration, and offline pure-Rust Mermaid diagram rendering.
- **CommonMark Fidelity & Bidirectional Sync** *(Proposed: [#286](https://github.com/ibisjp/ibis-office/issues/286))*: Round-trip improvements validated against all 652 CommonMark 0.31.2 examples, plus block-level `SourceMap`, surgical WYSIWYG writeback, and bidirectional cursor/scroll sync.
- **PlantUML Integration** *(Proposed: [#298](https://github.com/ibisjp/ibis-office/issues/298))*: Offline pure-Rust PlantUML SVG rendering sharing Mermaid's diagram IR and assets — covering UML (Sequence, Class, State, Usecase, Object/Map, Timing, Activity, Component), planning/structure (Mindmap, WBS, Gantt), C4/JSON/YAML/EBNF/nwdiag/chronology, and lightweight themes/Creole formatting.
- **Obsidian-Style `SoraneWorkspace` & Unified Binding IR** *(Proposed: [#283](https://github.com/ibisjp/ibis-office/issues/283) / Fork)*: Desktop knowledge shell (`crates/sorane-workspace`) with split panes, tab pinning, session persistence, command palette, daily notes, Wiki links, OKF v0.3 knowledge items, Tag Browser, Outgoing Links, Local Graph, Outline, Office Inspector, Git dock, and **Unified Binding IR** (`crates/ibis-formats/src/binding_ir/`) integrating Vault extracted sources and Form Assist across XLSX, XML, PDF AcroForm, and DOCX ([docs/design/binding-ir-architecture.md](docs/design/binding-ir-architecture.md)).

### 3. Extended Document, CAD/BIM/GIS & Legacy Formats
- **Pure-Rust PDF, XPS/OpenXPS & OFD** *(Adopted: [#235](https://github.com/ibisjp/ibis-office/issues/235); Proposed: [#272](https://github.com/ibisjp/ibis-office/issues/272))*: Pure-Rust fixed-layout viewing and signature inspection, plus Markdown export with figure preservation.
- **Ichitaro (`.jtd`, `.jtt`, `.jttc`) & OASYS (`.oas`, `.oa2`, online `.bin`)** *(Fork)*: Read-only Ichitaro preview restoring logical records, vertical text, ruby, borders, images, thumbnails, and TOC with DOCX/HTML export ([docs/jtd-preview.md](docs/jtd-preview.md)), plus OASYS online and OASYS/Win document preview.
- **Microsoft Visio (`.vsdx`)** *(Proposed: [#292](https://github.com/ibisjp/ibis-office/issues/292))*: Viewing, creation, editing, stencil palette, flowchart shapes, snap highlights, and Web/Wasm support.
- **HDF5 scientific data** *(Fork)*: Read-only group and dataset inventory with shapes, datatypes, storage layouts, and selected observation attributes for .h5, .hdf5, and .he5 files.
- **Unified Office Format (UOF / `.uot`)** *(Fork)*: Native UOT document and embedded image import.
- **WordPerfect (`.wpd`) & WPG 2** *(Fork)*: WordPerfect text/table import with WPG 2 vector, bitmap, curve, arc, dashed stroke, linear, circular, and elliptical gradients, and compound-path image composition.
- **DocuWorks (`.xdw`, `.xbd`) & Hancom (`.hwp`, `.hwpx`)** *(Proposed: [#254](https://github.com/ibisjp/ibis-office/issues/254), [#288](https://github.com/ibisjp/ibis-office/issues/288))*: Fixed-layout DocuWorks viewing and editable DOCX import for HWP 5.0 / HWPX.
- **CAD, BIM, GIS & GeoTIFF** *(Fork)*: Viewing and Markdown/structured extraction for DXF, SXF (`.sfc`, `.p21` drawing sheets and placed subfigures), JWW, IFC, CityGML, J-LandXML (.xml, terrain TIN, straight, circular and clothoid alignments, station equations and section summaries), GSI Fundamental Geospatial Data GML (standalone & ZIP), GeoTIFF (coordinates & signed rasters), GeoJSON, Shapefile/DBF, KML/KMZ, GPX, and GTFS.
- **EPUB 3, Access, Production Images & Structured Data** *(Fork)*: Native EPUB 3 import, Access (`.mdb`, `.accdb`, `.mde`, `.accde`), HEIC, DPX, Cineon, OpenEXR, and JPEG 2000 preview ([docs/production-image-preview-ja.md](docs/production-image-preview-ja.md)), plus structured preview for Parquet, Arrow IPC, JSONL, YAML, TOML, Jupyter notebooks, and RDF.
- **LAS/LAZ point clouds** *(Fork)*: Plan preview, recorded coordinate reference system, point counts, elevation range, and classification counts.
- **Interactive 3D preview** *(Fork)*: A WebGL 2 viewer for PLATEAU CityGML building surfaces (EPSG:6697, LOD1/2), individual B3DM tiles, and local IFC, GLB, OBJ, and STL models. Includes a sample from Chiyoda City, Tokyo. IFC component inspection highlights the selected part and shows its GlobalId and properties. PNG export can include the selected part name and GlobalId. Local IFC files also open in a Web workspace tab with WebGPU rendering and a WebGL fallback. Android and iOS show supported IFC extrusions in a full-screen native preview with orbit and pinch zoom.
- **OOXML & ODF Compatibility** *(Adopted: [#190](https://github.com/ibisjp/ibis-office/issues/190), [#221](https://github.com/ibisjp/ibis-office/issues/221))*: Office 2007 Standard encryption decryption, DOCX `w14:paraId` preservation, and extended ODF nested/hidden-row/column import.
- **GeoPackage (`.gpkg`)** *(Fork)*: Desktop layer inventory with recorded CRS and bounds, plus a bounded vector map preview. Tile and attribute tables are listed.

### WordPerfect compatibility

Open WordPerfect 6.x files (`.wpd` and `.wp6`) and save a separate editable DOCX. Tested conversions retain text, paragraphs, page breaks and basic character formatting, as well as table grids, merged cells, borders and cell shading. Embedded graphics retain their inline or floating placement. Tested WPG 2 drawings include bitmaps, basic vectors, group rotation and scaling, Bézier curves, arcs, compound paths with holes, dashed strokes and linear, circular and elliptical fills.

WPG drawings are saved as PNG images in DOCX. Unsupported records can omit an entire embedded image, and the import warning reports the number omitted. Encrypted WordPerfect files and other WordPerfect versions are outside this importer's scope. The anchored linear fill uses the drawing-coordinate interpretation tested with synthetic WPDs. Its appearance in WordPerfect or Corel Presentations remains unverified. LibreOffice also differs on some compound paths and gradients. Validation covers the supplied cases, including macOS DOCX Save As and reopening.

### 4. BI, Data Analytics & External Data Ingestion
- **Cross-Format SQL & Query Pipeline** *(Proposed: [#263](https://github.com/ibisjp/ibis-office/issues/263))*: In-memory/streaming SQLite (Turso) query engine joining CSV, Parquet (column projection, multi-file append, Zstandard), Arrow IPC, JSON Lines, Avro, and SQLite tables; exports to named Excel tables with refreshable bindings, schema-change detection, quality-check gates, and encoding-aware CSV in-place saving.
- **Data Analytics, Power Query M & Modeling** *(Fork / Proposed)*: Standalone Power Query M interpreter (`crates/ibis-m-lang`), query editor/reports, PivotTable calculated fields/items & drill-down, cohort charts, statistical analysis panel, forecast sheets, solver, quick analysis, and prefill workflows.
- **Harunobu-Compatible Machine-Readability, Roster Matching & Reconcile** *(Adopted: [#194](https://github.com/ibisjp/ibis-office/issues/194); Proposed: [#257](https://github.com/ibisjp/ibis-office/issues/257))*: Real-time workbook inspection aligned with Japan Digital Agency's Harunobu 0.2.3 rules (headings, merged cells, hidden rows/columns, numeric strings, formulas, and jump-to-cell navigation; [docs/machine-readability.md](docs/machine-readability.md)), plus `FIELDMATCH` functions, `ExternalReconcileRegistry` (corporate, name, variant, phone, and ABR address domains), date review, and administrative PUP/Gaiji normalization.
- **Security & Compliance Analytics** *(Proposed: [#279](https://github.com/ibisjp/ibis-office/issues/279), [#280](https://github.com/ibisjp/ibis-office/issues/280))*: Spreadsheet workflows for reviewing CycloneDX SBOM/CBOM inventories (including PQC migration tracking) and OSV-Scanner vulnerability results.

### 5. AI Assistant & MCP Server Extensions
- **AI Assistant Sidebar** *(Proposed: [#231](https://github.com/ibisjp/ibis-office/issues/231))*: Cross-format editing assistance and staged change proposals for DOCX, XLSX, and PPTX backed by OpenAI-compatible APIs on Desktop and Gemini OAuth on Web.
- **Extended MCP Server (`ibis-mcp` & `ibis-doc-service`)** *(Proposed: [#159](https://github.com/ibisjp/ibis-office/issues/159), [#275](https://github.com/ibisjp/ibis-office/issues/275), [#276](https://github.com/ibisjp/ibis-office/issues/276), [#281](https://github.com/ibisjp/ibis-office/issues/281))*: Expanded beyond basic OOXML read/edit with dedicated toolsets for SQLite/cross-format dataset querying, PivotTables, charts, structured prefill, CAD/BIM/GIS & legacy format Markdown extraction (`app_get_document_markdown`, `app_get_document_structure`, `app_export_office_file`), Building Confirmation (`app_validate_building_confirmation`, `app_convert_icba_building_xml`, `app_inspect_building_ifc`, `app_prefill_building_xlsx`), Binding IR, Delivery, and SD-JWT/OID4VP wallets — plus `--http` transport, a live Desktop Assistant bridge, sheet-protection formula hiding, and pre-expansion cell-limit guards ([docs/mcp.md](docs/mcp.md)).

### 6. Japanese Typography, Civic, Legal, Medical, Trust & Zero-Knowledge Delivery
- **Japanese Typography & Fonts** *(Adopted: [#158](https://github.com/ibisjp/ibis-office/issues/158), [#160](https://github.com/ibisjp/ibis-office/issues/160), [#193](https://github.com/ibisjp/ibis-office/issues/193), [#222](https://github.com/ibisjp/ibis-office/issues/222), [#230](https://github.com/ibisjp/ibis-office/issues/230), [#248](https://github.com/ibisjp/ibis-office/issues/248), [#251](https://github.com/ibisjp/ibis-office/issues/251))*: IVS / Japanese Government Standard Characters rendering & macOS glyph fixes, MS Mincho substitution fix on non-Windows, Japanese symbol/kana advance width & GPOS offset tuning, vertical emphasis mark placement, vertical table cell orientation/merging, and justified bullet layout fixes.
- **Building Confirmation Workflows (MLIT / ICBA XML / IFC)** *(Fork: [#326](https://github.com/sorane-dev/docs/issues/326)–[#330](https://github.com/sorane-dev/docs/issues/330))*: Common property schema validation, DOCX/XLSX prefill preserving existing cells and formatting, ICBA building confirmation XML bidirectional conversion & diffing, and IFC metadata extraction ([docs/building-confirmation-forms-ja.md](docs/building-confirmation-forms-ja.md), [docs/building-icba-xml-ja.md](docs/building-icba-xml-ja.md)).
- **Legal, Medical & Structured Forms** *(Proposed: [#229](https://github.com/ibisjp/ibis-office/issues/229), [#246](https://github.com/ibisjp/ibis-office/issues/246), [#270](https://github.com/ibisjp/ibis-office/issues/270))*: e-Gov XML / Lawtext bidirectional conversion and comparison tables; pure-Rust medical document (UKE/DPC, FHIR/CDA/HL7 v2) and non-diagnostic DICOM interoperability (Non-SaMD scope); DOCX form templates and structured-data generation.
- **Signatures, Digital Credentials, Native IC Cards & PQC Delivery** *(Proposed: [#232](https://github.com/ibisjp/ibis-office/issues/232) / Fork)*: Document electronic signature inspection, image C2PA verification, SD-JWT / mDOC / OID4VP creation and verification, native PC/SC IC card evidence (`sorane-card` / `--card` for My Number Card, Driver's License, and Passport; [docs/mynumber-identity-vc.md](docs/mynumber-identity-vc.md)), plus **Spot Relay** (`.sheet.md` roster export, QR) and **Zero-Knowledge Bidirectional Delivery** with crypto-agility (X-Wing ML-KEM-768+X25519 hybrid KEM, SLH-DSA / FN-DSA signatures, R2 encrypted blobs; [docs/design/distributed-document-delivery.md](docs/design/distributed-document-delivery.md)).

### 7. Web (Wasm/WebGPU), PWA, Auth, Performance & Supply Chain
- **Web Delivery & Touch** *(Adopted: [#152](https://github.com/ibisjp/ibis-office/issues/152), [#157](https://github.com/ibisjp/ibis-office/issues/157), [#207](https://github.com/ibisjp/ibis-office/issues/207), [#212](https://github.com/ibisjp/ibis-office/issues/212))*: Chunked Wasm delivery for CDN limits, on-demand font glyph fetching, two-finger pinch-to-zoom, and touch timestamp panic fix.
- **PWA, GitHub/Google Drive Vault, Passkey & HTML Export** *(Proposed: [#208](https://github.com/ibisjp/ibis-office/issues/208) / Fork)*: Installable PWA at `https://docs.sorane.dev` with offline local-file support, GitHub App Vault login/editing, Google Account login & Google Drive save, macOS Docs Passkey Associated Domains, structured HTML export, and static Japanese font subset chunks.
- **Performance & Provenance** *(Proposed: [#285](https://github.com/ibisjp/ibis-office/issues/285), [#299](https://github.com/ibisjp/ibis-office/issues/299), [#300](https://github.com/ibisjp/ibis-office/issues/300))*: Hot-path caching for GPUI rendering, settings, menu bar, and DOCX/XLSX geometry; CycloneDX 1.6 SBOM/CBOM generation and GitHub Artifact Attestations for Linux AppImage builds.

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
