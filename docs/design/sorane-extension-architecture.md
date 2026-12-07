# soraneDocs 拡張アーキテクチャと設計負債防止ガイドライン

soraneDocs（`sorane-dev/docs`）は upstream `ibisjp/ibis-office` のフォークとして、多数の独自フォーマット・業務ワークフロー・ワークスペース機能を追加している。本ドキュメントでは、リファクタリングで確立した共通基盤・依存分離ルール、および今後の段階的なクレート切り出し方針を定める。

## 1. 共通フォーマット基盤 (`crates/sorane-format-kit`)

拡張フォーマット間で重複しやすい低レベルユーティリティは `crates/sorane-format-kit`（依存は `quick-xml` と `encoding_rs` のみ）に集約し、`ibis-formats::format_util` から再エクスポートする。

新規フォーマットや既存パーサを改修する際は、以下を自前実装せず再利用すること：

- **XML / SVG**: `matches_xml_root`, `escape_xml`
- **Markdown**: `escape_md_cell`
- **テキストデコード**: `decode_text_auto`（UTF-8 BOM / UTF-8 / ISO-2022-JP / Shift_JIS）
- **2D SVG プレビュー**: `BBox2D`, `SvgCanvas`（`empty_placeholder`, `new`, `with_dark_header`, `with_header`, `body_mut`, `finish`）
- **CRC-32**: `ibis_ooxml::zip::crc32` を使用し、モジュール内に自前実装を持たない。

## 2. フォーマット登録の単一情報源 (`format_registry.rs`)

読み取り専用／プレビュー／抽出対応フォーマットを追加する際は、CLI や UI 側に個別の `if/else if` 分岐を増やさず、`crates/ibis-formats/src/format_registry.rs` に `FormatDesc` を登録する：

- **CLI (`ibis-office-app --export svg|md`)**: パス依存の特殊ケース（Shapefile の同ディレクトリ `.dbf` 読み込み、Access の Jet 移行レポート）を除き、`format_registry::extract_registered` / `extract::export_svg` に委譲する。
- **Web ピッカー (`www/local-file.ts`)**: `web_open: true` にした拡張子は `OPEN_EXTENSIONS` と `OPEN_FILE_GROUPS` の両方に追加し、`cargo test -p ibis-formats --lib -- format_registry` で同期を検証する。
- **ワークスペース UI (`sorane-workspace/src/model.rs`)**: `chrome_policy_for` は `format_registry::FORMATS` のプレビュー登録を参照する。

## 3. Cargo Feature Flags と軽量ターゲットの保護

`crates/ibis-formats/Cargo.toml` は `default = ["full"]` を維持しつつ、重い外部依存を機能フラグで分離している：

| Feature | 対象依存 | 用途 |
|---|---|---|
| `geopackage-sqlite` | `rusqlite` (bundled) | GeoPackage (`.gpkg`) デスクトップ読み込み |
| `hdf5` | `hdf5-pure` | HDF5 メタデータ一覧 |
| `point-cloud` | `laz` | LAZ 圧縮点群デコード（非圧縮 LAS は常時有効） |
| `archive-7z` / `archive-lzh` | `sevenz-rust2` / `delharc` | 7z / LZH アーカイブ展開 |
| `vba` | `ovba` | VBA マクロ静的解析 |
| `pro-image` | `exr`, `ag-psd`, `ibis-heic-web`, `image/exr` | OpenEXR / PSD / Win・Linux HEIC |
| `dicom-native` | `dicom-*`, `pure_jpegls`, `jxl-oxide` | ネイティブ DICOM（OFF 時は pure-Rust `dicom_wasm.rs` へフォールバック） |
| `form-pdf` | `krilla`, `rustybuzz` | 帳票 PDF 生成（`docx_form` バイナリは `required-features = ["form-pdf"]`） |

- 軽量クレート（`ibis-law-viewer`, `ibis-lawtext` 等）は `ibis-formats = { workspace = true, default-features = false }` を指定する。
- 単体 CLI ツール専用の重い依存（`ureq` + `rustls` 等）はライブラリクレートへ入れず、`tools/` 配下の独立クレート（例: `tools/ibis-xml-discovery`）として切り出す。

## 4. upstream 境界とクレート／モジュール分離

- **upstream 由来ファイルの保護**: `ibis-formats/src/markdown.rs`, `ibis-office-shell/src/editor.rs`, `chrome.rs` 等への直接追記を避け、sorane 独自機能は専用モジュール（例: `egov_law_client.rs`）または独立クレートへ分離する。upstream 由来のモジュール（`mermaid/`, `dicom.rs`, `fhir.rs` の基盤等）はマージ衝突を避けるため元の配置を尊重する。
- **完了済みの大型分離（Phase 3）**:
  - **`crates/ibis-doc-model` `data-sources` feature 分離**: デフォルト ON の `data-sources` feature で重い外部データソース依存 13 クレート（`apache-avro`, `arrow-*`, `parquet`, `zstd`, `jetdb`, `ese-core`, `outlook-pst-ost`, `turso_core`, `turso_parser`, `branches`）を optional 化し、`sorane-vc` / `ibis-lawtext` / `ibis-odf` / `ibis-jtd` / `ibis-vsdx` 等の軽量クレートから `default-features = false` でオプトアウト可能に整理。
  - **`crates/sorane-vc`**: SD-JWT VC / ISO mDoc (CBOR) / ECDSA-SD-2023 / OID4VP 1.0 / 本人確認クレーム（マイナンバー・免許証・パスポート）およびシートクレームバインディング（約 10,000 行）を `ibis-doc-model` から独立クレートへ切り出し、`ibis-doc-model` から `p256` と `zeroize` の依存を撤去。
  - **`crates/sorane-identity`**: JPKI（マイナンバーカード）・JPDL（運転免許証）・ICAO 9303 ePassport（BAC/PACE/Passive Auth）・CSCA Master List 検証（約 4,500 行＋CSCA データ＋テストフィクスチャ）を `ibis-office-shell` から独立クレートへ切り出し、`ibis-office-shell` から `aes`, `cmac`, `crypto-bigint`, `subtle`, `rsa`, `p256`, `p384` の 7 暗号依存を撤去。
  - **`crates/sorane-pki`**: X.509 / CMS / CAdES / OCSP / TSA / CRL / EU LOTL / detached OpenPGP・SSHSIG / `age` / OpenPGP 対称暗号（約 8,500 行）を独立クレートへ切り出し、`ibis-formats` から `cms`, `x509-cert`, `x509-ocsp`, `ring` の直接依存を削除。`ibis-formats::pki` は薄い `structured_preview` アダプタ兼再エクスポート層として維持。
  - **`crates/sorane-workspace/src/workspace/`**: `web_platform.rs`, `compare_panel.rs`, `left_sidebar.rs`, `right_sidebar.rs`, `github_sync.rs`, `chrome.rs` をサブモジュールとして分離し、`workspace.rs` を約 7,720 行 → 約 2,760 行へ削減。
  - **`crates/ibis-formats/src/base_view/`**: 4,929 行の単一ファイルを `mod.rs`（型定義・テスト）, `parse.rs`（パーサ・メタデータ抽出）, `eval.rs`（評価・XLSX 出力・Crosswalk）, `entity.rs`（エンティティ解決・データヘルス・リネージ）, `ontology.rs`（オントロジーアクション・JSON-LD・AI 抽出）, `report.rs`（Markdown/Marp/QTable 出力）の 6 モジュールへ分割。
  - **`crates/sorane-workspace/src/form_assist/`**: 4,219 行の単一ファイルを `mod.rs`, `actions.rs`, `submit.rs`, `render.rs`, `render_fill.rs`, `render_submit.rs`, `render_verify.rs` の 7 モジュールへ分割。
  - **`crates/ibis-formats/src/form_assist/`**: 3,850 行の単一ファイルを `profile.rs`, `date.rs`, `mapping.rs`, `sheet_eval.rs`, `receipt.rs`, `flow_eval.rs`, `pdf_eval.rs` に責務分割（公開 API は `form_assist/mod.rs` から互換再エクスポート）。
  - **`crates/ibis-formats/src/binary_inspect/`**: 2,441 行の単一ファイルを `mod.rs`（フォーマット判別）, `container.rs`（ZIP/CFB コンテナ・OLE プロパティ）, `analysis.rs`（Hex/統計/検索/差分/Markdown 要約）, `schema.rs`（スキーマオーバーレイ・構造レコード）, `rescue.rs`（修復・文字コード変換）の 5 モジュールへ分割。
  - **`crates/ibis-doc-service/src/tools_sqlite/`**: 3,630 行の単一ファイルを `mod.rs`（ツール定義・エントリポイント）, `legacy_db.rs`（Jet/ESE/PST/DBF/XML/固定長/BSON/Tensor 変換）, `query.rs`（SQLite クエリ・Dataset ローダ）, `reports.rs`（クエリレポート・リフレッシュ）へ分割。
  - **`crates/ibis-doc-service/src/tools_security/`**: 2,033 行の単一ファイルを `mod.rs`（パスワード強度・PDF 保護・機密ラベル・透かし・ツール定義）, `distribution.rs`（配布パッケージ・鍵ハンドオフ）, `envelope.rs`（来歴・分離署名・age/OpenPGP 暗号化エンベロープ）へ分割。
  - **Web 独自スクリプトの strict TypeScript 化 (`www/sorane-*.ts`)**: `www/sorane-{start,github-vault,google-vault,webcrypto-vc,gemini-live}.js`（計 5 ファイル・約 3,800 行の生 JS）をすべて `.ts` へ移行し、TypeScript 7.0 (`--strict`) で型付け・`www/tsconfig.json` および `npm run build:test:web` / `npm run test:web` パイプラインへ統合（生成 `.js` は `.gitignore` で除外）。
- **今後の段階的整理方針**:
  - GIS/CAD/点群（`gis.rs`, `cad.rs`, `point_cloud.rs`, `geopackage.rs`, `landxml.rs`）および `form_assist/` は `ibis-formats::Opened` / `Error` と密接に連携するため、当面は `ibis-formats` の Cargo feature flags（`geopackage-sqlite`, `point-cloud`, `form-pdf`）と `--no-default-features` CI チェックで軽量ビルド境界を維持する。

---

## 5. 構造化アーキテクチャ仕様（Dogfooding — `soraneDocs` 仕様ブロック）

本節は `soraneDocs` 自身の設計書ブロック（`rev-history` / `arch` / `tree` / `adr` / `slo` / `stride` / `raci`）で記述しており、`docs.sorane.dev` で開くだけでそのまま Word 設計書（`.docx`）へ組版されます。

```rev-history
revisions:
  - { version: "1.0", date: "2026-12-06", author: "sorane-dev", summary: "Phase 3 クレート分離と feature 境界を策定", approver: "Maintainer" }
  - { version: "1.1", date: "2026-12-07", author: "sorane-dev", summary: "設計書ブロックによるアーキテクチャ・SLO・STRIDE・RACI を統合", approver: "Maintainer" }
```

```arch
title: "soraneDocs クレート境界と依存方向"
zones:
  - id: apps
    label: "Frontend / Surfaces"
    nodes:
      - { id: web, label: "docs.sorane.dev", sub: "WASM + Workers", icon: "browser" }
      - { id: desktop, label: "ibis-office-app", sub: "GPUI Desktop + CLI", icon: "api" }
      - { id: mcp, label: "ibis-doc-service", sub: "MCP Tools", icon: "api" }
  - id: core
    label: "Format & Model Core"
    nodes:
      - { id: formats, label: "ibis-formats", sub: "OOXML / Markdown / FAQ", icon: "api" }
      - { id: model, label: "ibis-doc-model", sub: "Flow / Slide / Compare", icon: "db" }
  - id: kits
    label: "Isolated Sorane Crates"
    nodes:
      - { id: kit, label: "sorane-format-kit", sub: "XML / SVG / Encoding", icon: "k8s:pod" }
      - { id: sec, label: "sorane-pki / vc / identity", sub: "Crypto & Credentials", icon: "auth" }
edges:
  - "web -> formats: WASM"
  - "desktop -> formats: Native"
  - "mcp -> formats: Service"
  - "formats -> model: IR"
  - "formats -> kit: Low-level"
  - "formats -> sec: Verify"
```

```tree title="crates/ (主要モジュール配置)"
crates/
  sorane-format-kit/       # XML / SVG / 文字コード共通基盤
  sorane-pki/              # X.509 / CMS / OpenPGP / age
  sorane-vc/               # SD-JWT VC / ISO mDoc / OID4VP
  sorane-identity/         # JPKI / JPDL / ePassport
  ibis-doc-model/          # FlowDocument / Slide / Track Changes Compare
  ibis-formats/src/
    format_registry.rs     # 拡張フォーマット単一登録源
    markdown/
      slide_layout.rs      # 自動レイアウト & 幾何診断
      tech_slides.rs       # arch / adr / roadmap / incident / tree
      dynamic_slides.rs    # wordcloud / bar-race / code-morph / quiz / sankey
      spec_blocks.rs       # ui-spec / rev-history / raci / slo / stride / redline DOCX
      faq_dataset.rs       # sorane-faq/0.1 Vault <-> XLSX / JSON-LD / Linter
```

```adr
id: ADR-ARCH-001
title: sorane 独自拡張は専用モジュール・独立クレートへ隔離し upstream 衝突を最小化する
status: ACCEPTED
context: upstream ibisjp/ibis-office への追従を続けながら、自治体・技術文書向け拡張を高速に追加する必要がある
decision: 暗号・VC・本人確認は独立クレートへ分離し、Markdown 拡張は markdown/ 配下の専用サブモジュールへ閉じ込める
options:
  - { name: "専用モジュール＋独立クレート分離", chosen: true, pros: "upstream マージ衝突を最小化し WASM/軽量ビルドを保護", cons: "再エクスポート層の維持が必要" }
  - { name: "既存ファイルへ直接追記", chosen: false, pros: "初期実装がわずかに速い", cons: "リベース衝突と依存肥大化が頻発" }
consequences: --no-default-features ビルドと WASM ビルドを壊さずに新フォーマット・設計書機能を追加できる
```

```slo
service: soraneDocs Core & Web (docs.sorane.dev)
window: 30d
objectives:
  - { name: 設計書・スライド診断, indicator: "主要ショーケースの幾何・仕様警告件数", target: "0 warnings", budget: "0", alert: "CI テスト失敗で即時ブロック" }
  - { name: 軽量クレートビルド, indicator: "default-features=false コンパイル", target: "100% PASS", budget: "0", alert: "PR/push CI で検知" }
```

```stride
component: soraneDocs Markdown / WASM / Vault パイプライン
threats:
  - { category: InformationDisclosure, threat: 公開 FAQ や提出資料への PII 誤混入, severity: High, mitigation: FAQ Linter + PII チェック + FOI 墨消し, status: Mitigated }
  - { category: Tampering, threat: 外部 HTML / SVG によるスクリプト実行, severity: High, mitigation: JS エンジン非搭載の純 Rust ラスタライザ（browser_html.rs）, status: Mitigated }
```

```raci
roles: [Maintainer, Core Eng, Web Eng, CI]
tasks:
  - name: upstream 追従リベース
    assignments: { Maintainer: A, Core Eng: R, Web Eng: C, CI: I }
  - name: Web ビルド & docs.sorane.dev デプロイ
    assignments: { Maintainer: A, Core Eng: C, Web Eng: R, CI: R }
```


