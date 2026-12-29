# soraneDocs Developer Guide

[日本語版 (developer-guide-ja.md)](developer-guide-ja.md)

This guide explains the repository layout, crate architecture, key fork subsystems, wiring checklists, and build/test commands for **soraneDocs** (`sorane-dev/docs`).

For branch policy, upstream syncing, Git identity, and release/CI provenance rules, see [Fork Workflow](fork-workflow.md) and [AGENTS.md](../AGENTS.md).

---

## 1. Repository Layout

| Directory | Purpose |
|---|---|
| `crates/` | Rust workspace members (core Office engine, extended formats, MCP, Knowledge Workspace, mobile GPUI backends, Pocket edition) |
| `forks/` | Git submodules for forked/pinned GPUI (`gpui-base`, `gpui-component`, `gpui-kit`, `gpui-pre*`) and `hayro-jpeg2000` |
| `apps/` | Native mobile app wrappers (`apps/android/`, `apps/ios/`) |
| `www/` | Web/PWA frontend (`index.html`, `editor.html`, `main.ts`, `boot.ts`, `local-file.ts`, `pwa-*`, `sorane-*-vault.js`, `www/spot/` for Spot form collection, `www/access-app/` for MDBX/Access WASM runtime) |
| `worker/` | Cloudflare Worker backend (`index.ts`, `spot-relay.ts`, `github-vault.ts`, `google-vault.ts`, `oidc-provider.ts`, `wasm-delivery.ts`, etc.) |
| `tools/` | Developer & build utilities (`ibis-bench`, `ibis-font-subsetter`, `ibis-image-provenance-check`, `ibis-xml-discovery`) |
| `scripts/` | Build, bundle, SBOM/CBOM, Artifact Attestations, font-subsetting, and Playwright/Node browser test scripts |
| `deploy/` | Portable deployment targets (`deploy/container/`, `deploy/firebase/`) |
| `packaging/` | Packaging definitions (`packaging/nix/`) |
| `docs/` | User guides, protocol specs, design docs (`docs/design/`), samples (`docs/samples/`), schemas (`docs/schemas/`) |

---

## 2. Crate Map & Architecture

```mermaid
flowchart TB
    subgraph Surfaces["Client & Server Surfaces"]
        APP["ibis-office-app (Desktop / Web / Mobile / CLI)"]
        MCP["ibis-mcp (stdio / HTTP MCP server)"]
        POCKET["sorane-pocket (Slint / Cardputer Zero)"]
        WORKER["worker/ + www/ (Cloudflare Worker & PWA)"]
    end

    subgraph Shell["UI Shell & Workspace"]
        SHELL["ibis-office-shell (Editor, Menus, Unified AI, DLP/FOI/Anonymize, a11y)"]
        WS["sorane-workspace (Obsidian-style Knowledge Shell, Binary Inspector, FormAssist)"]
        GH["sorane-github (GitHub App Vault client)"]
    end

    subgraph Engine["Document Engine & Services"]
        DS["ibis-doc-service (Headless Tool Catalog)"]
        RENDER["ibis-office-render / docx / xlsx / pptx / pdf / wgpu-viewport"]
        FMT["ibis-formats (Formats, Binding IR, Building, CAD/GIS, Extract, Typeset)"]
        MODEL["ibis-doc-model / ibis-calc / ibis-m-lang / ibis-vba*"]
        SPEC["ibis-ooxml / ibis-odf / ibis-pdf / ibis-jtd / ibis-vsdx / ibis-xdw / ibis-ofd / ibis-xps / ibis-lawtext"]
    end

    APP --> SHELL
    APP --> WS
    APP --> MCP
    MCP --> DS
    SHELL --> RENDER
    SHELL --> FMT
    WS --> GH
    WS --> FMT
    DS --> FMT
    DS --> MODEL
    RENDER --> MODEL
    FMT --> SPEC
    FMT --> MODEL
    POCKET --> FMT
```

### Key Crates

- **Core Office & Rendering**: `ibis-doc-model`, `ibis-calc`, `ibis-ooxml`, `ibis-odf`, `ibis-office-base`, `ibis-office-macros`, `ibis-office-render` (including `.otc` / Bunsen composite font families via `composite_fonts.rs` and `forks/gpui-pre-{wgpu,macos,windows}`), `ibis-office-docx`, `ibis-office-xlsx`, `ibis-office-pptx`, `ibis-office-pdf`, `ibis-office-vsdx`, `ibis-office-com` (experimental Windows COM `IDispatch`), `ibis-office-shellext`, `ibis-office-updater`, `ibis-quicklook`, `ibis-pixels`, `ibis-secret-store`, `ibis-tls`, `ibis-vc`, `ibis-wgpu-viewport` (WebGL 2 / WebGPU 3D viewer), `ibis-office-shell` (unified AI panel, pure-Rust Bedrock SSO, DLP guard, FOI redaction & anonymization modals, AccessKit UIA, `sorane_mark_lsp.rs` Quick Fix/hover/source map), `ibis-office-app`.
- **VBA & Access Runtime**: `ibis-vba` (VBA parser & interpreter), `ibis-vba-abi` (stable C-ABI v1 including `OP_RUN_ACCESS_MACRO`), `ibis-vba-access` (portable zero-native-dep `AccessHost`, Access SQL normalizer, UDF discovery), `ibis-vba-runtime` (dynamically loaded desktop DLL with Turso SQLite backend & nested Access CFB loader), and `ibis-vba-web` (WASM bridge powering `www/access-app/`).
- **Extended Formats & Domain Engines**:
  - `ibis-formats`: Central format hub — Markdown/Mermaid/PlantUML/Marp, **`sorane-mark` 1.1 + `sorane-xml` 1.2 + `sorane-typeset` 1.2 bridge** (`crates/ibis-formats/src/markdown/sorane_mark_bridge.rs`, `fence_routing.rs`, `xml_signature.rs`, `gov_trust_anchors.rs`, `sanitize.rs`, `static_triage.rs`, `typeset.rs`: all 13 fence features + `GovXmlFenceRenderer` + dynamic fence metadata & `FenceBlockDocument` IR + XSLT rendering for e-Gov ZIPs + static XXE/XInclude/XSLT/ZIP-bomb/XSW audit + pure-Rust CDR disarm + XMLDSig/XAdES/e-Gov ZIP detached-file & RFC 3161 timestamp + XAdES-LTV & IVS analysis + bundled GPKI/LGPKI offline trust verification + Typst/WebPub/Typeset PDF exports + `sorane-mark.toml` discovery), design-system templates (`styles.yaml`/`layouts.yaml`/DADS), IETF RFC import, OASYS, WordPerfect (`.wpd` + WPG 2), HWP/HWPX, UOF (`.uot`), EPUB 3, production images & GeoTIFF, CAD (DXF/SXF/JWW), BIM/GIS (IFC/CityGML/FGD GML/GeoJSON/Shapefile/KML/KMZ/GPX/GTFS), Access/MDB/MDBX (`access.rs`, `mdbx.rs`, `vba_inspect.rs`), DICOM, FHIR/UKE/DPC, Building Confirmation & ICBA XML, Unified `binding_ir`, and `extract` (Markdown/SVG).
  - `ibis-jtd`: Ichitaro (`.jtd`/`.jtt`/`.jttc`) reader/preview.
  - `ibis-vsdx`, `ibis-xdw` / `ibis-xdw-read`, `ibis-ofd`, `ibis-xps`, `ibis-pdf` (including surgical FOI redaction & PDF/UA-1 tagging), `ibis-emf`, `ibis-eot`, `j2k-rs`.
  - `ibis-ocr` / `ibis-asr` / `ibis-ml-models`: Pure-Rust NDL OCR-Lite (`tract-onnx` / `burn-wgpu`) and Whisper ONNX speech-to-text engines.
  - **Web Worker / WASM Crates**: `ibis-c2pa-web`, `ibis-codec-web`, `ibis-heic-web`, `ibis-ocr-web`, `ibis-asr-web`, `ibis-spelling-web`, `ibis-vba-web`.
  - `ibis-lawtext` / `ibis-law-viewer`: e-Gov Law XML / Lawtext bidirectional conversion and comparison.
  - `ibis-m-lang`: Zero-dependency Power Query M lexer, parser, and lazy evaluator.
- **Headless Service & AI/MCP**:
  - `ibis-doc-service`: Shared headless document/data/VC/building/binding/FOI/anonymization/a11y/spec/typeset/XML-CDR/VBA tool catalog (`crates/ibis-doc-service/src/tools_*.rs`).
  - `ibis-mcp`: MCP server (stdio & `--http`) exposing the `ibis-doc-service` catalog plus the live Desktop Assistant bridge.
- **Sorane Workspace, Trust, Civic, Mobile & Pocket**:
  - `sorane-workspace`: Obsidian-style multi-pane knowledge shell, Live Base View, Wiki links, OKF v0.3, Local Graph, Proofread, Binary Inspector, AI sidecar extraction, and `form_assist` (Binding IR + VC).
  - `sorane-pki` / `sorane-vc` / `sorane-identity` / `sorane-format-kit`: Modular pure-Rust RustCrypto PKI/PQC/C2PA/envelope inspection, SD-JWT/mDOC/OID4VP credentials (browser WebCrypto key store unified onto upstream `ibis-vc`), PC/SC IC card evidence, and shared format helpers.
  - `sorane-egov-filing` / `sorane-egov-law` / `sorane-etax` / `sorane-http` / `sorane-send-adapter`: e-Gov filing & law API clients, e-Tax/eLTAX processing, shared HTTP abstraction, and `sorane-dev/send` adapter boundary.
  - `sorane-github`: Platform-agnostic GitHub App Vault client (also backed by Web Vault persistence & Account Auth Hub in `www/` and `worker/`).
  - `sorane-pocket`: Lightweight Slint UI (320×170) for M5Stack Cardputer Zero.
  - `gpui-android` / `gpui-ios`: Native mobile GPUI + `gpui-pre-wgpu` backends.

---

## 3. Wiring Checklists

When adding a new format, tool, or web module, verify every integration point so nothing is left half-wired:

### Adding a New Document / Data Format
1. **Extension registry (`crates/ibis-formats/src/lib.rs`)**:
   - Add the extension to `Kind::from_extension` **and** `Kind::OPENABLE_EXTENSIONS`.
   - Run `cargo test -p ibis-formats --lib -- jtd_guard_tests` to verify 1:1 consistency and no duplicates.
2. **File opening & preview (`crates/ibis-office-shell/src/read_file.rs`)**:
   - Wire into `open_document_bytes` / `EditableImport::detect` / `StructuredPreview` as appropriate.
3. **Vault visibility (`crates/ibis-office-shell/src/folder_context.rs`)**:
   - Ensure `Folder::scan` sees it (via `Kind::from_extension` or `TEXT`).
4. **Markdown / SVG extraction (`crates/ibis-formats/src/extract.rs` & `crates/ibis-doc-service/src/tools_extract.rs`)**:
   - Add to `extract_to_markdown` (and `export_svg` if applicable).
   - Add the extension to `EXTRACTABLE_EXTENSIONS` (and `CONVERTIBLE_INPUT_EXTENSIONS` + `convert_to_office` if convertible to OOXML).
5. **CLI export (`crates/ibis-office-app/src/lib.rs`)**:
   - Wire into `--export md` / `--export docx` / `--export svg` if supported.
6. **Web file pickers & drag-and-drop (`www/local-file.ts` & `test/web/local-file.test.mjs`)**:
   - Add to `OPEN_EXTENSIONS`, `FILE_HANDLER_GROUPS` / `OPEN_FILE_GROUPS`, and `MIME_BY_EXT` if needed, and add a test case in `test/web/local-file.test.mjs`.

### Adding a New MCP / Doc-Service Tool
1. Implement the tool in `crates/ibis-doc-service/src/tools_*.rs` and register it in `crates/ibis-doc-service/src/catalog.rs`.
2. Add unit tests in `ibis-doc-service` (`cargo test -p ibis-doc-service --lib`).
3. Document the tool in `docs/mcp.md` and `docs/mcp-ja.md` (and `crates/ibis-mcp/README.md` if it introduces a new category or CLI flag).

### Modifying Web, Spot, MDBX, or Worker Code
1. Build Spot or MDBX modules explicitly if testing locally: `npm run build:spot` / `npm run build:mdbx`.
2. Run the full Web + Worker TypeScript & unit test suite: `npm run test:web`.
3. Type-check the Cloudflare Worker: `npm run check:worker`.
4. Before releasing Web assets, run `scripts/build-web.sh --release` (which builds the main Wasm bundle, `ibis-vba-web` into `$PKG/vba`, `tsc -p www`, `npm run build:spot`, and `npm run build:mdbx`) followed by `python3 scripts/check-web-assets.py`.

---

## 4. Common Build & Test Commands

```bash
# Desktop release build
cargo build --release -p ibis-office-app

# Targeted Rust unit tests
cargo test -p ibis-formats --lib
cargo test -p ibis-doc-service --lib
cargo test -p ibis-jtd --lib

# WebAssembly check (matches web-fonts.yml; requires nightly-2026-09-17 for wasm_thread)
cargo +nightly-2026-09-17 check --locked -p ibis-office-app --lib --target wasm32-unknown-unknown

# scenarios -D dead_code check (matches scenarios-dead-code.yml)
for crate in ibis-office-shell ibis-office-docx ibis-office-pptx ibis-office-xlsx ibis-office-app; do
  cargo rustc --locked -p "$crate" --features scenarios --lib -- -D dead_code
done

# Web & Worker TypeScript + unit tests (140+ tests)
npm ci
npm run test:web
npm run check:worker

# Full Web (Wasm/WebGPU + Spot + MDBX + PWA) build and verification
scripts/build-web.sh --release
python3 scripts/check-web-assets.py

# Browser E2E tests (requires built assets / Playwright)
npm run test:spot-roster-browser
npm run test:pwa-offline
```
