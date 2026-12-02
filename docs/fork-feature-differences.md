# soraneDocs と upstream ibisOffice（main）の差分

2026-12-01 時点。比較対象は upstream [`ibisjp/ibis-office` (`main`)](https://github.com/ibisjp/ibis-office)（[`a82e96c3`](https://github.com/ibisjp/ibis-office/commit/a82e96c3)）と [`sorane-dev/docs` (`sorane`)](https://github.com/sorane-dev/docs)（2026-12-01 統合時点）。

## upstream 統合後の継承状況

`sorane` ブランチは `04907ce`（`origin/main` マージ）以降も upstream の修正を取り込みつつ、`sorane-dev/docs` 側の拡張を統合している。

### 機械可読性チェック（Harunobu 0.2.3 相当）

| 項目 | upstream main | soraneDocs (`sorane`) |
| --- | --- | --- |
| 表計算の「校閲 → デジタル庁: 機械可読性チェック…」 | 標準パネルで複数表、見出し、数値文字列、結合セル、非表示行列、数式などを検出。リアルタイム再検査と、行列の挿入・削除に追従するセル移動に対応。 | upstream と同じパネルを開く（[machine-readability.md](machine-readability.md)）。 |

### 重複実装の確認・整理

表計算の機械可読性チェックは upstream のパネルに統一し、fork 独自のファイル検査・JSON/CSV 出力は廃止済み。また、旧 R2 動的フォントサブセット配信も `631403f` で廃止し、upstream 由来の `tools/ibis-font-subsetter` による静的フォントチャンク配信へ統一している。

| 比較した機能 | soraneDocs 側で引き続き維持・拡張している処理 |
| --- | --- |
| HTML 書き出し | upstream の表計算メニューは現在のシートを出力する。Web 用処理は可視シートをまとめて出力し、スライドも構造化 HTML に変換する（[browser-html-export.md](browser-html-export.md)）。 |
| Markdown・Mermaid・PlantUML | 複数形式での Markdown 入出力、ブロック単位 `SourceMap` 双方向同期、Mermaid 原文保持、および Mermaid IR を共有した PlantUML 18 図種のオフライン SVG 描画を扱う。 |
| ODF 読み込み | 入れ子になった領域の読み込み、繰り返し列と非表示行列の処理を追加している。 |

### soraneDocs 側の主な機能差分

| 領域 | soraneDocs 側の追加・拡張 | 確認箇所 |
| --- | --- | --- |
| ナレッジワークスペース & Binding IR | Obsidian 風デスクトップシェル `SoraneWorkspace`（ペイン分割、タブ固定・履歴、コマンドパレット、デイリーノート、Wiki リンク、OKF v0.3、タグブラウザ、Outgoing Links、Local Graph、Outline、Office インスペクタ、Git ドック）。さらに統一 Binding IR（XLSX/XML/PDF AcroForm/DOCX 双方向バインディング）と Vault 抽出ソースを統合した Form Assist を搭載。 | `crates/sorane-workspace`、`crates/ibis-formats/src/binding_ir/`、[設計書](design/desktop-workspace-ui.md)、[Binding IR 設計](design/binding-ir-architecture.md) |
| Markdown・Mermaid・PlantUML | CommonMark 0.31.2 全 652 例検証、ブロック単位 `SourceMap` と WYSIWYG 外科的書き戻し、双方向カーソル/スクロール同期。Mermaid 描画資産を共有した PlantUML（UML 全般・Mindmap/WBS/Gantt・C4/JSON/YAML/EBNF/nwdiag・軽量テーマ）のオフライン SVG 描画。 | [Markdown リファレンス](markdown-reference-ja.md)、[Mermaid 互換性](mermaid-compatibility.md)、[PlantUML 変換・対応境界](plantuml-sequence-conversion.md) |
| 一太郎・OASYS・Visio・UOF・WordPerfect・DocuWorks・Hancom・EPUB | 一太郎（`.jtd`/`.jtt`/`.jttc`）、OASYS（オンライン署名 `.bin`・OASYS/Win `.oas`/`.oa2`）、Visio (`.vsdx`)、UOF (`.uot`)、WordPerfect (`.wpd`) + WPG 2、DocuWorks (`.xdw`/`.xbd`)、Hancom (`.hwp`/`.hwpx`)、EPUB 3、JustSystems レガシー（`.jhd`/`.jsd` 等）。 | [JTD プレビュー](jtd-preview.md)、`crates/ibis-formats/src/oasys.rs`、`crates/ibis-vsdx`、`crates/ibis-formats/src/{uot,wpd,epub,hwp,hwpx}.rs` |
| CAD・BIM・GIS・GeoTIFF・構造化プレビュー | DXF、SXF（`.sfc`/`.p21`）、JWW、IFC、CityGML、J-LandXML（地形 TIN・中心線形の直線・円曲線・クロソイドの平面図、測点と縦横断の照合）、国土地理院 基盤地図情報 GML（単体・ZIP）、GeoTIFF（座標・符号付きラスタ）、GeoJSON、Shapefile/DBF、KML/KMZ、GPX、GTFS。制作素材画像（HEIC/DPX/Cineon/OpenEXR/JPEG 2000）、Access (`.mdb`/`.accdb`)、Parquet/Arrow IPC/JSONL/YAML/TOML/Jupyter/RDF の構造化プレビュー。 | `crates/ibis-formats/src/{cad,ifc,citygml,landxml,fgd,gis,gtfs,access,structured_preview}.rs`、[画像プレビュー](production-image-preview-ja.md) |
| BI・外部データ・分析 | Power Query M 言語インタプリタ（`crates/ibis-m-lang`）、Turso/SQLite による CSV・Parquet・Arrow IPC・JSON Lines・Avro・SQLite の結合クエリ・Excel テーブル書き出し・一括更新・スキーマ変更検知・品質チェックゲート。コホート分析、統計パネル、予測シート、ソルバー、文字コード保持 CSV 上書き保存。 | `crates/ibis-m-lang`、`crates/ibis-doc-service/src/tools_sqlite.rs`、[CSV 保存](design/csv-in-place-encoding.md) |
| 測量点群 | LAS/LAZ の平面図、ファイルに記録された座標参照系、点数、標高範囲、分類別の件数。 | `crates/ibis-formats/src/point_cloud.rs` |
| 名簿・日本語データ・Reconcile | `FIELDMATCH` 系の氏名・異体字・読み・住所・日付・識別番号等の突合、`ExternalReconcileRegistry` の法人・氏名・異体字・電話番号ドメイン拡張、ABR 住所照合、日付レビュー、異体字辞書、行政 PUP/外字確認と Unicode/IVS 正規化。 | [サンプル](samples/field-match.xlsx)、[異体字調査](design/variant-review-upstream-assessment.md) |
| 建築確認申請ワークフロー | 共通物件データ検証、確認申請書 DOCX・建築工事届／省エネ仕様表 XLSX 差し込み（既存セル・書式保持）、ICBA 確認申請 XML 双方向変換・補正差分比較、IFC メタデータ抽出。 | [建築確認フォーム](building-confirmation-forms-ja.md)、[ICBA XML](building-icba-xml-ja.md)、[CAD/BIM ロードマップ](building-cad-bim-roadmap-ja.md) |
| 法令・医療 | e-Gov 法令 XML／Lawtext 双方向変換・新旧対照表。UKE/DPC、FHIR/CDA/HL7 v2、非診断用 DICOM（Non-SaMD 範囲）の取り込み・閲覧。 | [法令五点セット](lawtext-five-set-ja.md)、[医療拡張](design/medical-domain-extension.md) |
| 署名・資格情報・Spot / Delivery (PQC)・IC カード | 文書電子署名検査、画像 C2PA 検証、SD-JWT・mDOC・OID4VP 連携、`sorane-card` / `--card` によるネイティブ IC カード（マイナンバー・運転免許証・パスポート）読み取り＆資格情報発行。Spot Relay（`.sheet.md` 名簿出力・QR）およびゼロ知識双方向 Delivery（X-Wing ML-KEM-768+X25519、SLH-DSA/FN-DSA、R2 Blob）、CycloneDX SBOM/CBOM・OSV-Scanner レビュー。 | [文書署名](signature-inspection.md)、[C2PA](c2pa-verification.md)、[本人確認 VC](mynumber-identity-vc.md)、[分散文書配信設計](design/distributed-document-delivery.md)、[児童生徒指導要録配送](school-record-delivery-protocol.md) |
| AI アシスタント・MCP 拡張 | デスクトップ OpenAI 互換 API 連携の Assistant サイドバー、Web 版 Assistant Gemini OAuth。`ibis-mcp` / `ibis-doc-service` での SQLite・ピボット・チャート・プレフィル・建築確認・Binding IR・Delivery・CAD/GIS 抽出・ウォレット MCP ツール群とライブ Assistant 再接続ブリッジ。加えて M365→GWS 移行支援として PDF 結合/分割/回転/墨消し（`pdf_*`）、提出前検査・サニタイズ（`doc_inspect_risks`/`doc_sanitize`）、DOCX 差し込み印刷（`docx_mail_merge`）、回収ファイル串刺し集計（`xlsx_consolidate_*`）、Shift_JIS ZIP 復号・メール/アーカイブ展開（`archive_*`）、2ファイル新旧比較（`doc_compare`）、VBA マクロ静的解析（`vba_inspect`）を搭載。 | [アシスタント設計](ai-assistant-design.md)、[MCP ガイド](mcp-ja.md) |
| Web・PWA・認証・配信 | `docs.sorane.dev` / `ibis.sorane.dev` での PWA オフラインローカルファイル対応、GitHub App Vault 連携、Google アカウントログイン・Google Drive 保存、macOS Passkey Associated Domains、構造化 HTML 書き出し、Wasm Brotli 単一/分割配信、静的日本語フォントサブセット。 | [PWA](pwa-ja.md)、[HTML 出力](browser-html-export.md)、[埋め込み](web-embedding-ja.md)、[Wasm 配信](web-wasm-delivery.md) |
| デスクトップ・モバイル・Pocket・CI | `soraneDocs` ブランディング、Android（`gpui-android`、Play 内部トラック自動配信）/ iOS（`gpui-ios`）移植、M5Stack Cardputer Zero 向け Slint 軽量版（`crates/sorane-pocket`）、CycloneDX 1.6 SBOM/CBOM 生成、Linux AppImage の GitHub Artifact Attestations 来歴署名。 | [開発者ガイド](developer-guide-ja.md)、[運用](fork-workflow.md)、[Cardputer Zero](cardputer-zero.md)、[サプライチェーン検証](supply-chain-fit-gap.md) |

### GeoPackage の閲覧

デスクトップ版では、単体の GeoPackage（`.gpkg`、256 MiB まで）からレイヤー名、データ種別、座標参照系、登録範囲を表示します。平面図には、先頭の最大8ベクターレイヤーのうち描画できる最初のレイヤーを元の座標系で表示します。対象は基本の WKB 地物で、最大128地物・20,000頂点をプレビューします。属性テーブルやタイルレイヤーは一覧で確認できます。CLI は Markdown／SVG 出力、MCP は Markdown／構造抽出に対応します。

## 確認方法

upstream を取り込んだら、比較 SHA、導線の欠落、CI 結果を確認して本ドキュメントを更新する。

```sh
git fetch origin
git fetch upstream
git rev-parse upstream/main origin/sorane
git rev-list --left-right --count upstream/main...origin/sorane
git log --first-parent --oneline upstream/main..origin/sorane
git diff --stat upstream/main origin/sorane
```

統合前のコードからのファイル移動・削除は `git diff --name-status -M <統合前のSHA> origin/sorane` で確認する。両側に同名の機能がある場合は、メニュー登録と実行先、ファイルの開く・保存する経路、対象テストまで照合する。

## HDF5 の閲覧

デスクトップと Web で HDF5（`.h5`、`.hdf5`、`.he5`、128 MiB まで）を開き、グループとデータセットのパス、配列形状、型、保存方式を一覧表示できます。衛星名、観測時刻、単位、スケール、欠損値など、選択した属性を記録値のまま表示します。CLI の Markdown 出力と MCP の抽出にも対応します。HDF4、配列データの展開、画像化、物理量への換算は対象外です。
