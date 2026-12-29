# soraneDocs 開発者ガイド

[English (developer-guide.md)](developer-guide.md)

このガイドでは、**soraneDocs**（`sorane-dev/docs`）のリポジトリ構成、クレート間の依存関係、主要な独自拡張サブシステム、機能追加時の配線チェックリスト、ビルド／テスト手順をまとめています。

ブランチ運用、upstream との同期、Git 名義、CI・リリース・署名付きビルド来歴の詳細は [フォーク運用 (fork-workflow.md)](fork-workflow.md) と [AGENTS.md](../AGENTS.md) を参照してください。

---

## 1. リポジトリ構成

| ディレクトリ | 役割 |
|---|---|
| `crates/` | Rust ワークスペース（コア Office エンジン、拡張フォーマット、MCP、ナレッジワークスペース、モバイル GPUI バックエンド、Pocket 版） |
| `forks/` | フォーク／固定した GPUI（`gpui-base`, `gpui-component`, `gpui-kit`, `gpui-pre*`）および `hayro-jpeg2000` の Git サブモジュール |
| `apps/` | モバイル向けネイティブラッパー（`apps/android/`, `apps/ios/`） |
| `www/` | Web/PWA フロントエンド（`index.html`, `editor.html`, `main.ts`, `boot.ts`, `local-file.ts`, `pwa-*`, `sorane-*-vault.js`, Spot のフォーム受付用の `www/spot/`, MDBX/Access WASM ランタイムの `www/access-app/`） |
| `worker/` | Cloudflare Worker バックエンド（`index.ts`, `spot-relay.ts`, `github-vault.ts`, `google-vault.ts`, `oidc-provider.ts`, `wasm-delivery.ts` 等） |
| `tools/` | 開発・ビルド支援ツール（`ibis-bench`, `ibis-font-subsetter`, `ibis-image-provenance-check`, `ibis-xml-discovery`） |
| `scripts/` | ビルド、パッケージング、SBOM/CBOM、Artifact Attestations、フォントサブセット生成、Playwright/Node テストスクリプト群 |
| `deploy/` | 可搬デプロイ構成（`deploy/container/`, `deploy/firebase/`） |
| `packaging/` | パッケージ定義（`packaging/nix/`） |
| `docs/` | 利用ガイド、プロトコル仕様、設計書（`docs/design/`）、サンプル（`docs/samples/`）、スキーマ（`docs/schemas/`） |

---

## 2. クレート構成とアーキテクチャ

```mermaid
flowchart TB
    subgraph Surfaces["クライアント・サーバー接点"]
        APP["ibis-office-app (Desktop / Web / Mobile / CLI)"]
        MCP["ibis-mcp (stdio / HTTP MCP サーバー)"]
        POCKET["sorane-pocket (Slint / Cardputer Zero)"]
        WORKER["worker/ + www/ (Cloudflare Worker & PWA)"]
    end

    subgraph Shell["UI シェル・ワークスペース"]
        SHELL["ibis-office-shell (エディタ・メニュー・統一 AI・DLP/FOI/匿名化・a11y)"]
        WS["sorane-workspace (Obsidian 風ワークスペース・バイナリインスペクタ・FormAssist)"]
        GH["sorane-github (GitHub App Vault クライアント)"]
    end

    subgraph Engine["ドキュメントエンジン・サービス"]
        DS["ibis-doc-service (ヘッドレスツールカタログ)"]
        RENDER["ibis-office-render / docx / xlsx / pptx / pdf / wgpu-viewport"]
        FMT["ibis-formats (多形式変換・Binding IR・建築確認・CAD/GIS・抽出・組版)"]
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

### 主なクレート一覧

- **コア Office・描画**: `ibis-doc-model`, `ibis-calc`, `ibis-ooxml`, `ibis-odf`, `ibis-office-base`, `ibis-office-macros`, `ibis-office-render`（`composite_fonts.rs` および `forks/gpui-pre-{wgpu,macos,windows}` による `.otc` / Bunsen 複合フォントファミリー対応含む）, `ibis-office-docx`, `ibis-office-xlsx`, `ibis-office-pptx`, `ibis-office-pdf`, `ibis-office-vsdx`, `ibis-office-com`（実験的 Windows COM `IDispatch`）, `ibis-office-shellext`, `ibis-office-updater`, `ibis-quicklook`, `ibis-pixels`, `ibis-secret-store`, `ibis-tls`, `ibis-vc`, `ibis-wgpu-viewport`（WebGL 2 / WebGPU 3D ビューア）, `ibis-office-shell`（統一 AI パネル・pure-Rust Bedrock SSO・DLP ガード・FOI 墨消し／匿名化モーダル・AccessKit UIA・`sorane_mark_lsp.rs` クイックフィックス／ホバー／Source Map）, `ibis-office-app`。
- **VBA・Access ランタイム**: `ibis-vba`（VBA パーサ＆インタプリタ）, `ibis-vba-abi`（`OP_RUN_ACCESS_MACRO` を含む C-ABI v1）, `ibis-vba-access`（ネイティブ依存ゼロの可搬 `AccessHost`・Access SQL 正規化・UDF 検出）, `ibis-vba-runtime`（Turso SQLite バックエンド＆入れ子 Access CFB ローダを備えた動的ロード DLL）, `ibis-vba-web`（`www/access-app/` 向け WASM ブリッジ）。
- **拡張フォーマット・ドメインエンジン**:
  - `ibis-formats`: 拡張フォーマットの中核。Markdown/Mermaid/PlantUML/Marp、**`sorane-mark` 1.0 + `sorane-xml` 1.1 + `sorane-typeset` 1.0 ブリッジ**（`crates/ibis-formats/src/markdown/sorane_mark_bridge.rs`・`fence_routing.rs`・`xml_signature.rs`・`gov_trust_anchors.rs`・`sanitize.rs`・`static_triage.rs`・`typeset.rs`、全 13 オプション機能・`GovXmlFenceRenderer`・動的フェンスメタデータ＆`FenceBlockDocument` IR・e-Gov ZIP 向け XSLT 描画・XXE/XInclude/XSLT/ZIP-bomb/XSW 静的監査・pure-Rust CDR 無害化・XMLDSig/XAdES/e-Gov ZIP 分離参照＆RFC 3161 タイムスタンプ・XAdES-LTV＆IVS 解析・同梱 GPKI/LGPKI オフライン信頼検証・Typst/WebPub/Typeset PDF 出力・`sorane-mark.toml` 検出）、デザインシステムテンプレート（`styles.yaml`/`layouts.yaml`/DADS）、IETF RFC 取り込み、OASYS、WordPerfect（`.wpd` + WPG 2）、HWP/HWPX、UOF（`.uot`）、EPUB 3、制作素材画像・GeoTIFF、CAD（DXF/SXF/JWW）、BIM/GIS（IFC/CityGML/基盤地図情報 GML/GeoJSON/Shapefile/KML/KMZ/GPX/GTFS）、Access/MDB/MDBX（`access.rs`・`mdbx.rs`・`vba_inspect.rs`）、DICOM、FHIR/UKE/DPC、建築確認申請（共通スキーマ・ICBA XML・XLSX 差し込み）、統一 `binding_ir`、`extract`（Markdown/SVG 抽出）を実装。
  - `ibis-jtd`: 一太郎（`.jtd`/`.jtt`/`.jttc`）リーダー／プレビュー。
  - `ibis-vsdx`, `ibis-xdw` / `ibis-xdw-read`, `ibis-ofd`, `ibis-xps`, `ibis-pdf`（外科的 FOI 墨消し・PDF/UA-1 タグ付け含む）, `ibis-emf`, `ibis-eot`, `j2k-rs`。
  - `ibis-ocr` / `ibis-asr` / `ibis-ml-models`: pure-Rust NDL OCR-Lite（`tract-onnx` / `burn-wgpu`）および Whisper ONNX 音声認識エンジン。
  - **Web Worker / WASM クレート**: `ibis-c2pa-web`, `ibis-codec-web`, `ibis-heic-web`, `ibis-ocr-web`, `ibis-asr-web`, `ibis-spelling-web`, `ibis-vba-web`。
  - `ibis-lawtext` / `ibis-law-viewer`: e-Gov 法令 XML／Lawtext 双方向変換・新旧対照表。
  - `ibis-m-lang`: 依存ゼロの Power Query M 言語字句解析・構文解析・遅延評価インタプリタ。
- **ヘッドレスサービス・AI/MCP**:
  - `ibis-doc-service`: 文書編集・SQLite クエリ・建築確認・Binding IR・学籍文書検証・ウォレット・FOI 墨消し・匿名化・a11y・仕様書／組版・XML CDR・VBA 静的解析用の共通ツールカタログ（`crates/ibis-doc-service/src/tools_*.rs`）。
  - `ibis-mcp`: `ibis-doc-service` とデスクトップ Assistant ライブブリッジを提供する MCP サーバー（stdio / `--http`）。
- **Sorane ワークスペース・トラスト・行政・モバイル・Pocket**:
  - `sorane-workspace`: Obsidian 風ペイン分割シェル、Live Base View、Wiki リンク、OKF v0.3、Local Graph、校正、バイナリインスペクタ、AI サイドカー抽出、`form_assist`（Binding IR + VC）。
  - `sorane-pki` / `sorane-vc` / `sorane-identity` / `sorane-format-kit`: pure-Rust RustCrypto ベースの PKI/PQC/C2PA/暗号封筒検査、SD-JWT/mDOC/OID4VP 資格情報（ブラウザ鍵ストアは upstream `ibis-vc` に統一）、PC/SC IC カード証跡、共通フォーマット処理。
  - `sorane-egov-filing` / `sorane-egov-law` / `sorane-etax` / `sorane-http` / `sorane-send-adapter`: e-Gov 電子申請・法令 API クライアント、e-Tax/eLTAX 処理、共通 HTTP 抽象化、`sorane-dev/send` アダプター境界。
  - `sorane-github`: プラットフォーム非依存の GitHub App Vault クライアント（`www/`・`worker/` の Web Vault 永続化＆Account Auth Hub とも連携）。
  - `sorane-pocket`: M5Stack Cardputer Zero 向け Slint 軽量版（320×170）。
  - `gpui-android` / `gpui-ios`: モバイル向け GPUI + `gpui-pre-wgpu` バックエンド。

---

## 3. 配線チェックリスト（Wiring Checklists）

新しいフォーマットやツールを追加する際は、一部だけ実装されて UI・CLI・MCP・Web から見えない「未配線」を防ぐため、以下を順に確認してください。

### 新しいドキュメント／データ形式を追加するとき
1. **拡張子レジストリ（`crates/ibis-formats/src/lib.rs`）**:
   - `Kind::from_extension` と `Kind::OPENABLE_EXTENSIONS` の**両方**に追加する。
   - `cargo test -p ibis-formats --lib -- jtd_guard_tests` で整合性と重複なしを検証する。
2. **アプリ読み込み・プレビュー（`crates/ibis-office-shell/src/read_file.rs`）**:
   - `open_document_bytes` / `EditableImport::detect` / `StructuredPreview` の適切な経路に配線する。
3. **Vault フォルダ表示（`crates/ibis-office-shell/src/folder_context.rs`）**:
   - `Folder::scan` が対象拡張子を拾えるか（`Kind::from_extension` または `TEXT`）確認する。
4. **Markdown / SVG 抽出・MCP ツール（`crates/ibis-formats/src/extract.rs`, `crates/ibis-doc-service/src/tools_extract.rs`）**:
   - `extract_to_markdown`（および必要なら `export_svg`）に追加する。
   - `EXTRACTABLE_EXTENSIONS`（OOXML 変換可能なら `CONVERTIBLE_INPUT_EXTENSIONS` と `convert_to_office` も）に追加する。
5. **CLI エクスポート（`crates/ibis-office-app/src/lib.rs`）**:
   - `--export md` / `--export docx` / `--export svg` のディスパッチに配線する。
6. **Web ファイルピッカー・D&D（`www/local-file.ts`, `test/web/local-file.test.mjs`）**:
   - `OPEN_EXTENSIONS`、`FILE_HANDLER_GROUPS` / `OPEN_FILE_GROUPS`、`MIME_BY_EXT` を更新し、`test/web/local-file.test.mjs` に回帰テストを追加する。

### 新しい MCP / doc-service ツールを追加するとき
1. `crates/ibis-doc-service/src/tools_*.rs` に実装し、`crates/ibis-doc-service/src/catalog.rs` に登録する。
2. `cargo test -p ibis-doc-service --lib` でテストする。
3. `docs/mcp.md`・`docs/mcp-ja.md`（およびカテゴリ追加や起動オプション変更時は `crates/ibis-mcp/README.md`）を更新する。

### Web・Spot・MDBX・Worker を変更するとき
1. Spot や MDBX フロントエンド単体のビルド確認: `npm run build:spot` / `npm run build:mdbx`
2. Web / Worker TypeScript 型チェック＋ユニットテスト: `npm run test:web`
3. Cloudflare Worker 型チェック: `npm run check:worker`
4. Web 資産ビルドと検証: `scripts/build-web.sh --release`（本体 Wasm・`$PKG/vba` 向け `ibis-vba-web`・`tsc -p www`・`npm run build:spot`・`npm run build:mdbx` を実行）および `python3 scripts/check-web-assets.py`

---

## 4. よく使うビルド・検証コマンド

```bash
# デスクトップ版リリースビルド
cargo build --release -p ibis-office-app

# 主要クレートのユニットテスト
cargo test -p ibis-formats --lib
cargo test -p ibis-doc-service --lib
cargo test -p ibis-jtd --lib

# WebAssembly チェック（web-fonts.yml と同一; wasm_thread のため nightly-2026-09-17 が必要）
cargo +nightly-2026-09-17 check --locked -p ibis-office-app --lib --target wasm32-unknown-unknown

# scenarios -D dead_code チェック（scenarios-dead-code.yml と同一）
for crate in ibis-office-shell ibis-office-docx ibis-office-pptx ibis-office-xlsx ibis-office-app; do
  cargo rustc --locked -p "$crate" --features scenarios --lib -- -D dead_code
done

# Web・Worker の型チェックとユニットテスト（140件以上）
npm ci
npm run test:web
npm run check:worker

# Web 版（Wasm/WebGPU + Spot + MDBX + PWA）のビルドと検証
scripts/build-web.sh --release
python3 scripts/check-web-assets.py

# ブラウザ E2E テスト（Playwright）
npm run test:spot-roster-browser
npm run test:pwa-offline
```
