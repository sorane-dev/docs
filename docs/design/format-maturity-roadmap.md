# Format Maturity & New Format Roadmap

This document tracks the improvement plan for lower-maturity formats currently supported in `soraneDocs`, along with candidate new public/open-data and enterprise formats.

## 1. Improvement Plan for Basic / Experimental Formats

| Priority | Format(s) | Current State | Planned Improvements |
| --- | --- | --- | --- |
| **P1** | **JWW (`.jww`) & Legacy CAD** | Header/layer/basic entity text & partial SVG | Support block definitions, spline/arc/dimension entities, and Shift-JIS text styling parity with DXF/SXF. |
| **P1** | **DocuWorks (`.xdw` / `.xbd`) & OASYS (`.oas` / `.oa2`)** | Read-only text/binder/metadata preview | Improve page-image/annotation extraction for `.xdw`/`.xbd` and table/paragraph fidelity for OASYS `.oas`/`.oa2` with DOCX export. |
| **P1** | **GeoPackage (`.gpkg`) & GeoParquet (`.parquet`)** | Desktop layer inventory + basic Web worker; GeoParquet metadata | Full Web/Desktop parity for `.gpkg` 2D SVG rendering, attribute table → XLSX import, and WKB geometry preview for GeoParquet. |
| **P2** | **MS Project (`MSPDI .xml`), CALS/EC, InfoPath (`.xsn`)** | Summary Markdown tables | Task hierarchy / Gantt SVG timeline for MSPDI; structured construction-ledger tables and XLSX export for CALS/EC; form-field → Binding IR mapping for InfoPath. |
| **P2** | **DITA / DocBook / TEI P5** | Metadata & top-level section summary | Full chapter/section hierarchy, cross-reference/footnote preservation, and DOCX/Marp export. |
| **P2** | **3D Tiles (`tileset.json` / `.b3dm` / `.glb`) & Point Clouds (`.las` / `.laz`)** | `tileset.json` metadata + single `.b3dm` viewport; LAS/LAZ summary | Recursive `tileset.json` LOD traversal in `ibis-wgpu-viewport` and subsampled 3D point-cloud preview. |
| **P3** | **iWork (`.pages`, `.numbers`, `.key`), `.pub`, `.one`, `.edb`, `.ost`/`.pst`** | Metadata / text / table extraction | `.numbers` → multi-sheet XLSX parity, `.pages` → DOCX paragraph/table export, `.ost`/`.pst` attachment & EML extraction. |

## 2. Candidate New Formats

### A. Government, e-Filing & Regulatory XML / Open Data
- **HL7 FHIR R4/R5 JSON & XML Bundles**: Structured clinical resource tables (`Patient`, `Observation`, `MedicationRequest`) and anonymization hooks alongside existing UKE/CDA/HL7 v2 previews.
- **XBRL-CSV / XBRL-JSON (Open Information Model / OIM)**: Modern tabular XBRL reporting used by European ESEF and next-gen regulatory filings, with direct XLSX workbook import.
- **SAML 2.0 Metadata / OIDC Discovery & DID Documents**: Identity/federation XML & JSON inspection integrated with `sorane-pki` / `sorane-vc`.
- **NIEM / ISO 20022 (`pain.001` / `camt.053` XML)**: Financial/banking payment & statement XMLs with XLSX reconciliation export.

### B. Geospatial, Transportation & Infrastructure
- **NetCDF (`.nc`) / Zarr**: Climate, meteorological (JMA numerical weather prediction), and scientific gridded array metadata + 2D slice SVG heatmap preview.
- **COG (Cloud Optimized GeoTIFF) & STAC (SpatioTemporal Asset Catalog) JSON**: Catalog item/collection Markdown + footprint SVG map preview.
- **TransXChange / SIRI XML**: UK/international transit schedule and realtime XMLs complementing GTFS-RT and NeTEx.
- **3DM / STEP (`.stp` / `.step` ISO 10303-21) / IGES**: Industrial CAD exchange metadata & boundary-representation summary.

### C. Security, Provenance & Knowledge
- **SPDX 2.3 / 3.0 JSON-LD**: Complement CycloneDX 1.6 SBOM/CBOM workbooks with full SPDX license/package/vulnerability review workbooks.
- **CSAF 2.0 (Common Security Advisory Framework) & OpenVEX JSON**: Security advisory and VEX status aggregation into `sbom_review`.
- **BibTeX / RIS / CSL-JSON**: Academic citation library import into Knowledge Vault and `scholarly_xml`.
