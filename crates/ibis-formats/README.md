# ibis-formats

Central format hub for **soraneDocs** / **ibisOffice**, bridging OOXML, ODF, Markdown/Mermaid/PlantUML, legacy documents, CAD/BIM/GIS, civic/legal/medical formats, and structured data into `ibis-doc-model`.

## Key Subsystems

- **Extension Registry (`src/lib.rs`, `src/format_registry.rs`)**: `Kind::from_extension` and `Kind::OPENABLE_EXTENSIONS` (kept 1:1 with unit tests).
- **Unified Extraction (`src/extract.rs`)**: `extract_to_markdown` and `export_svg` across Office, CAD, GIS, BIM, DTP, PIM, and legacy formats.
- **Markdown, `sorane-mark` 1.1, `sorane-typeset` 1.2, Mermaid & PlantUML (`src/markdown/`, `src/typeset.rs`, `src/mermaid/`, `src/plantuml/`)**: CommonMark 0.31.2 round-trip, `SourceMap` bidirectional sync, structured `FenceBlockDocument` IR, deterministic PDF typesetting (optional `typeset` feature), and offline SVG diagram rendering.
- **XML Security, Signatures & Civic Formats (`src/xml_signature.rs`, `src/gov_trust_anchors.rs`, `src/egov.rs`, `src/sanitize.rs`, `src/static_triage.rs`)**: Powered by `sorane-xml` 1.2 for e-Gov XML/XSLT ZIP rendering, XMLDSig/XAdES/LTV verification, static security auditing, pure-Rust CDR disarm, and IVS analysis.
- **Legacy & Regional Formats**: OASYS (`oasys.rs`), WordPerfect + WPG 2 (`wpd.rs`), Hancom (`hwp.rs`, `hwpx.rs`), UOF (`uot.rs`), EPUB 3 (`epub.rs`), JustSystems (`just_legacy.rs`), Access/MDB/MDBX & VBA inspection (`access.rs`, `mdbx.rs`, `vba_inspect.rs`).
- **CAD / BIM / GIS & Imagery**: DXF/SXF/JWW (`cad.rs`, `cad/`), IFC (`ifc.rs`), CityGML (`citygml.rs`), GSI FGD GML (`fgd.rs`), GeoJSON/Shapefile/KML/KMZ/GPX (`gis.rs`), GTFS (`gtfs.rs`), GeoTIFF & production images (`production_image/`).
- **Civic, Legal, Medical, Live Base & Binding IR**: Building Confirmation & ICBA XML (`building_confirmation.rs`), Live Base (`base_view.rs`), Unified `binding_ir/`, DICOM (`dicom.rs`, `dicom_wasm.rs`), FHIR/UKE/DPC (`fhir.rs`, `dpc.rs`), C2PA & SBOM/CBOM review.

## Testing

```bash
cargo test -p ibis-formats --lib
```
