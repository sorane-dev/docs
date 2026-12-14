# Format Maturity & New Format Roadmap

This document tracks the improvement plan for lower-maturity formats currently supported in `soraneDocs`, along with candidate new public/open-data and enterprise formats.

## 1. Improvement Plan for Basic / Experimental Formats

| Priority | Format(s) | Current State | Planned / Completed Improvements |
| --- | --- | --- | --- |
| **P1 (Done)** | **JWW (`.jww`)** | Points (`CDataTen`), dimensions (`CDataSunpou`), lines, arcs, text, solids → SVG/MD | Further block-insert (`CDataBlock`) & spline curve fidelity. |
| **P1** | **DocuWorks (`.xdw` / `.xbd`) & OASYS (`.oas` / `.oa2`)** | Fixed-layout `.xdw`/`.xbd` viewing; `.oas`/`.oa2` DOCX preview | Improve annotation extraction for `.xdw`/`.xbd` and table/paragraph fidelity for OASYS `.oas`/`.oa2`. |
| **P1 (Done/Cont.)** | **GeoPackage (`.gpkg`) & GeoParquet (`.parquet`)** | `.gpkg` Desktop/Web 2D SVG + XLSX export; GeoParquet metadata | WKB geometry preview for GeoParquet. |
| **P2 (Done/Cont.)** | **CALS/EC, InfoPath (`.xsn`), MS Project (`MSPDI .xml`)** | Bounded XML + multi-sheet XLSX export for CALS/EC, InfoPath, MS Project; Gantt SVG for MSPDI | Form-field → Binding IR mapping for InfoPath. |
| **P2** | **DITA / DocBook / TEI P5** | Metadata & top-level section summary | Full chapter/section hierarchy, cross-reference/footnote preservation, and DOCX/Marp export. |
| **P2 (Done/Cont.)** | **3D Tiles (`tileset.json` / `.b3dm` / `.glb`) & Point Clouds (`.las` / `.laz`)** | Recursive `tileset.json` LOD stats + 2D region SVG + single `.b3dm` viewport; LAS/LAZ 2D plan SVG | Multi-tile LOD streaming in `ibis-wgpu-viewport` and 3D point-cloud viewport. |
| **P3** | **iWork (`.pages`, `.numbers`, `.key`), `.pub`, `.one`, `.edb`, `.ost`/`.pst`** | Metadata / text / table extraction | `.numbers` → multi-sheet XLSX parity, `.pages` → DOCX paragraph/table export, `.ost`/`.pst` attachment & EML extraction. |

## 2. Candidate & Newly Added Formats

### A. Government, e-Filing & Regulatory XML / Open Data
- **HL7 FHIR R4/R5 JSON & XML Bundles** *(Implemented in `fhir.rs`)*: Structured clinical resource tables (`Patient`, `Observation`, `MedicationRequest`, JP-Core 3文書6情報) and signature/provenance inspection.
- **XBRL-CSV / XBRL-JSON (OIM)** *(Implemented in `xbrl_oim.rs`)*: Modern tabular XBRL reporting (`documentType` `xbrl-json` / `xbrl-csv` ZIP) with Markdown & multi-sheet XLSX workbook export.
- **ISO 20022 (`pain.001` / `camt.053` / `pacs.008` XML)** *(Implemented in `iso20022.rs`)*: Financial/banking payment & statement XMLs with Markdown & XLSX reconciliation export.
- **SAML 2.0 Metadata / OIDC Discovery & DID Documents**: Identity/federation XML & JSON inspection integrated with `sorane-pki` / `sorane-vc`.

### B. Geospatial, Transportation & Infrastructure
- **NetCDF (`.nc`) / Zarr**: Climate, meteorological (JMA numerical weather prediction), and scientific gridded array metadata + 2D slice SVG heatmap preview.
- **COG (Cloud Optimized GeoTIFF) & STAC (SpatioTemporal Asset Catalog) JSON**: Catalog item/collection Markdown + footprint SVG map preview.
- **TransXChange / SIRI XML**: UK/international transit schedule and realtime XMLs complementing GTFS-RT and NeTEx.
- **3DM / STEP (`.stp` / `.step` ISO 10303-21) / IGES**: Industrial CAD exchange metadata & boundary-representation summary.

### C. Security, Provenance & Knowledge
- **SPDX 2.3 / 3.0 JSON-LD**: Complement CycloneDX 1.6 SBOM/CBOM workbooks with full SPDX license/package/vulnerability review workbooks.
- **CSAF 2.0 (Common Security Advisory Framework) & OpenVEX JSON**: Security advisory and VEX status aggregation into `sbom_review`.
- **BibTeX / RIS / CSL-JSON**: Academic citation library import into Knowledge Vault and `scholarly_xml`.
