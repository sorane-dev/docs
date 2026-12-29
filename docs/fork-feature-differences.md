# soraneDocs と upstream ibisOffice（main）の差分

2026-12-29 時点。比較対象は upstream [`ibisjp/ibis-office`](https://github.com/ibisjp/ibis-office)（`v0.8.14` 追跡コミット [`b500bf0f`](https://github.com/ibisjp/ibis-office/commit/b500bf0f)）と [`sorane-dev/docs` (`sorane`)](https://github.com/sorane-dev/docs)。

## 配布物・コード規模の目安

下表のバイナリサイズは `v0.8.12` 時点の参考スナップショット（`sorane-v0.8.14` の確定後に更新）。

| 対象 | ibisOffice (`v0.8.12` 参考) | soraneDocs (`sorane` CI 参考) | 差分目安 |
| --- | ---: | ---: | ---: |
| macOS | 66.64 MiB (`.zip`) | 80.28 MiB (`desktop-ci-macos-arm64`※) | +13.6 MiB (+20%) |
| Linux AppImage | 74.56 MiB (`.AppImage`) | 95.79 MiB (`desktop-ci-linux-x64`※) | +21.2 MiB (+28%) |
| Windows x64 | 93.27 MiB (`.zip`) | 97.90 MiB (`desktop-ci-windows-x64`※) | +4.6 MiB (+5%) |
| Web (WASM + glue) | 48.05 MiB (`Web.zip`) | 56.57 MiB (`wasm-ci-bom`※) | +8.5 MiB (+18%) |
| Android / iOS | — | 39.68 MiB / 57.36 MiB※ | Fork 独自 |

※ `soraneDocs` 側の CI アーティファクトには CycloneDX SBOM/CBOM・`build-info.json` 等を含みます。Web 配信全体（フォントチャンク・ギャラリー含む `tested-web-assets`）は約 150 MiB です。ソースコードはワークスペース **74 パッケージ**（`crates/` 70 クレート・`tools/` 4 ツール）となっています。

## upstream 統合後の継承状況

`sorane` ブランチは upstream `v0.8.14`（`b500bf0f`）までを取り込み、`#601`–`#607` および `v0.8.14` 統合時の重複整理を実施したうえで、`sorane-dev/docs` 側の拡張を統合している。

### 機械可読性チェック（Harunobu 0.2.3 相当）

| 項目 | upstream main | soraneDocs (`sorane`) |
| --- | --- | --- |
| 表計算の「校閲 → デジタル庁: 機械可読性チェック…」 | 標準パネルで複数表、見出し、数値文字列、結合セル、非表示行列、数式などを検出。リアルタイム再検査と、行列の挿入・削除に追従するセル移動に対応。 | upstream と同じパネルを開く（[machine-readability.md](machine-readability.md)）。 |

### 重複実装の確認・整理

- **表計算の機械可読性チェック**: upstream のパネルに統一し、fork 独自のファイル検査・JSON/CSV 出力は廃止済み。
- **Web フォント配信・文書配信分離**: 旧 R2 動的フォントサブセット配信も `631403f` で廃止し、upstream 由来の `tools/ibis-font-subsetter` による静的フォントチャンク配信へ統一している。旧レガシー文書配信機能も `#474` で削除し、暗号化文書配信は [`sorane-dev/send`](https://github.com/sorane-dev/send) へ分離した。
- **v0.8.13 統合・`#601`–`#607` 重複整理**: ブラウザ版 WebCrypto VC 鍵ストアの旧フォーク独自実装を削除し、upstream の `crates/ibis-vc` に完全統一。あわせて PDF 黒塗り・アクセシビリティ・シェル補助処理の重複を整理した。
- **`sorane-mark` 1.1・`sorane-xml` 1.2・`sorane-typeset` 1.2 統合（`#600`・`#632`）**: Docs 側に重複していた `browser_html.rs`・`diagrams.rs`・`qr::render_qr_svg` / `render_browser_mock_svg`・`roxmltree` による HTML スクレイピング、ならびに X.509 DER 解析・XML 表示スキーマの重複を整理し、構造化 IR（`FenceBlockDocument`）、動的フェンスメタデータ、能力照会（`fence_capabilities`）、および `sorane-xml` 1.2 / `sorane-typeset` 1.2 へ一本化した。なお、`aasvg` の `marker-end` 矢印保持のため `ascii_art.rs` 優先フォールバックと、upstream `mermaid-compat.yml` 互換および構文互換のため `mermaid/plantuml*.rs` フォールバックは維持している。
- **v0.8.14 統合・重複整理**:
  - **Markdown 分割表示の一本化**: sorane の `MarkdownSplitHost`（`crates/ibis-office-shell/src/markdown_split.rs`）および各エディタの `markdown_source.rs` を単一実装として維持し、upstream 側の重複 `BaseEditor::markdown_split` を除外。メニューコマンド ID は upstream の `view.show-markdown-source` に統一した。
  - **Obsidian Callouts・YAML フロントマター統合**: upstream の `callout.rs`（`_ibis_callout_<id>` ブックマーク・`_ibis_md_callouts` カスタムプロパティ・複数ブロック／ネスト対応・K0381 YAML フロントマター外科的保持）を sorane のモジュール分割版 `markdown/` に統合し、旧 `IbisMarkdownCalloutTitle-` 試作実装を廃止した。なお、K0188 R5/R6 の HTML-in-Markdown（`markdown/html.rs`）はモジュールを取り込み済みだが、sorane 側の CommonMark 0.31.2 652 例互換パーサとの整合確認のため、インライン HTML／HTML テーブル描画フックの本接続は別フォローアップ対象としている。
  - **医療データの品質チェック（`#246`）**: upstream の `xlsx.medical-data-check` / `xlsx.apply-medical-master`・`MedicalQualityAudit` に統一し、fork 独自の対話的レビュー UI（`date_review.rs`・`variant_review.rs` および関連メニュー／i18n キー）を廃止した（MJ/GJ 異体字入力の `variant_input.rs`・`variant_pup_fonts.rs` は維持）。
  - **メニューレイアウト TSV 移行（K0283）・Android オンライン機能制限（K0301）**: soraneDocs 独自メニュー項目を `menu-layout/{doc,sheet,slide,pdf}.tsv` と `menus.register` へ移行してゴールデンを更新。Android での AI・フォント取得・VC のゲートは upstream の `mobile_os::has_online_features()` に統一した。

| 比較した機能 | soraneDocs 側で引き続き維持・拡張している処理 |
| --- | --- |
| HTML 書き出し | upstream の表計算メニューは現在のシートを出力する。Web 用処理は可視シートをまとめて出力し、スライドも構造化 HTML に変換する（[browser-html-export.md](browser-html-export.md)）。 |
| Markdown・`sorane-mark`・`sorane-typeset`・Mermaid・PlantUML・Marp | 複数形式での Markdown 入出力、`sorane-mark` 1.1 の全 13 オプション機能、`sorane-typeset` 1.2 による決定的 PDF 組版、ブロック単位 `SourceMap` 双方向同期、Marp スライド作成、Mermaid 原文保持、および Mermaid IR を共有した PlantUML オフライン SVG 描画（`sorane-mark` pure-Rust PlantUML 優先・フォールバック維持）。 |
| ODF 読み込み | 入れ子になった領域の読み込み、繰り返し列と非表示行列の処理を追加している。 |
| VBA ランタイム | upstream のブック向け VBA 実行基盤（`ibis-vba` / `ibis-vba-runtime` / `ibis-vba-abi`）に加え、Access / MDBX 向け `AccessHost`・SQL 正規化・動的 SQLite UDF 登録（`ibis-vba-access` / `ibis-vba-web`）・デスクトップ VBE/DLL 経由の `OP_RUN_ACCESS_MACRO`・MCP `vba_inspect` `.mdbx` 解析を拡張している。 |

### soraneDocs 側の主な機能差分

| 領域 | soraneDocs 側の追加・拡張 | 確認箇所 |
| --- | --- | --- |
| ナレッジワークスペース & Binding IR | Obsidian 風デスクトップシェル `SoraneWorkspace`（ペイン分割、タブ固定・履歴、コマンドパレット、デイリーノート、インラインノート作成、D&D 移動、リネーム時リンク自動書き換え、`.trash` 移動、バックグラウンド自動更新、GUI AI サイドカー抽出、バイナリインスペクタ、GitHub リポジトリ検索／切替、Wiki リンク、OKF v0.3、タグブラウザ、Outgoing Links、Local Graph、Outline、Office インスペクタ、Git ドック）。さらに統一 Binding IR（XLSX/XML/PDF AcroForm/DOCX 双方向バインディング）と Vault 抽出ソースを統合した Form Assist を搭載。 | `crates/sorane-workspace`、`crates/ibis-formats/src/binding_ir/`、[設計書](design/desktop-workspace-ui.md)、[Binding IR 設計](design/binding-ir-architecture.md) |
| Live Base View & ダイナミックオントロジー | フォルダ横断の異種ファイル（Markdown・PDF・DOCX・XLSX・PPTX・JTD・HTML 等）をゼロ移行で動的テーブル化する Live Base View（`*.base.md`/`.base`、サイドカー `*.meta.md`、プロパティ自動抽出、Crosswalk エイリアス、フィルタ／ソート／数式評価、XLSX 書き出し、Right Dock Live Context、Web インメモリ Turso SQL・編集・ダウンロード）。さらに日本語法人格正規化による Cross-Vault Entity Resolution & Golden Record 統合、Data Health 監査（スキーマドリフト・表記ゆれ・陳腐化・孤立サイドカー）、ワンクリック表記ゆれ統一、型付き Data Lineage & Mermaid 出力、宣言的 OKF `type: ontology-action`、Schema.org / Dublin Core 互換 JSON-LD 書き出し、Turso `vault_db` v5 永続化を実装。 | `crates/ibis-formats/src/base_view.rs`、`crates/ibis-office-shell/src/folder_context/`、`crates/sorane-workspace/src/base_view.rs`、[RFC 設計書](design/live-base-dynamic-ontology.md) |
| Markdown・`sorane-mark` 1.1・`sorane-typeset` 1.2・Mermaid・PlantUML・Marp・デザインシステム | CommonMark 0.31.2 全 652 例検証、ブロック単位 `SourceMap` と WYSIWYG 外科的書き戻し、双方向カーソル/スクロール同期。`sorane-mark` 1.1 全 13 機能（`references`/`rdf`/`calendars`/`plantuml`/`browser-mockups` 等）を統合し、動的フェンスメタデータ＆構造化 IR（`FenceBlockDocument`）、`sorane-mark.toml` 設定検出・オプトイン Lint（`unresolved-variable`/`unresolved-clause-ref`）、Split エディタのワンクリック「自動修正」・ホバー・`source_map` バッジ、CriticMarkup `author:` / `{==highlight==}`、CSS Paged Media、Typst / W3C WebPub Manifest 出力、`sorane-typeset` 1.2 による決定的 PDF 組版（Markdown / HTML / WebPub / e-Gov XML+XSLT ZIP、PDF/A-2b・PDF/A-4・PDF/X-4・PDF/UA-1 対応）、Wasm `sorane_mark_*` API を搭載。さらに Marp 自動レイアウト＆動的表現、拡張方言自動前処理＆DOCX→Markdown 逆マイグレーション、DS-671.1 準拠 DADS テンプレート、統一 `styles.yaml`/`layouts.yaml`、W3C DTCG 取り込み、仕様診断・Redline DOCX・`xml2rfc`・IETF RFC `.txt`/`.xml` インポータを搭載。 | `crates/ibis-formats/src/markdown/sorane_mark_bridge.rs`、`crates/ibis-formats/src/typeset.rs`、`crates/ibis-office-shell/src/sorane_mark_lsp.rs`、[Markdown リファレンス](markdown-reference-ja.md)、[Mermaid 互換性](mermaid-compatibility.md)、[PlantUML 変換・対応境界](plantuml-sequence-conversion.md)、[テンプレート](templates/README.md) |
| 一太郎・OASYS・Visio・UOF・WordPerfect・IDML・DocuWorks・Hancom・EPUB | 一太郎（`.jtd`/`.jtt`/`.jttc`）、OASYS（オンライン署名 `.bin`・OASYS/Win `.oas`/`.oa2`）、Visio (`.vsdx`)、UOF (`.uot`)、WordPerfect (`.wpd`) + WPG 2（0.8.13 で upstream 採用済み）、Adobe InDesign IDML、DocuWorks (`.xdw`/`.xbd`)、Hancom (`.hwp`/`.hwpx`)、EPUB 3、JustSystems レガシー（`.jhd`/`.jsd` 等）。 | [JTD プレビュー](jtd-preview.md)、`crates/ibis-formats/src/{oasys,uot,wpd,idml,epub,hwp,hwpx}.rs`、`crates/ibis-vsdx` |
| CAD・BIM・GIS・GeoTIFF・3D・構造化プレビュー | DXF、SXF（`.sfc`/`.p21`）、JWW、IFC、CityGML、J-LandXML（地形 TIN・中心線形の直線・円曲線・クロソイドの平面図、測点と縦横断の照合）、国土地理院 基盤地図情報 GML（単体・ZIP）、法務省 登記所備付地図 XML（単体・ZIP）、SIMA 測量（`.sim`）、GeoTIFF（座標・符号付きラスタ）、GeoJSON、Shapefile/DBF、KML/KMZ、GPX、GTFS/GTFS-JP、GTFS-Realtime（`.pb`）、NeTEx XML、FlatGeobuf（`.fgb`）、PMTiles（`.pmtiles`）、3D Tiles（`tileset.json`）、気象庁防災情報 XML、公共情報コモンズ（Lアラート / EDXL-DE）。WebGL 2/WebGPU 3D プレビュー（`crates/ibis-wgpu-viewport`）。制作素材画像（HEIC/DPX/Cineon/OpenEXR/JPEG 2000）、Access (`.mdb`/`.accdb`/`.mdbx`)、Parquet/Arrow IPC/JSONL（ShareGPT 等の AI データセット検査含む）/YAML/TOML/Jupyter/RDF/SDMX/e-Stat/CKAN/DCAT-AP/OCDS/Data Package/JATS/TEI/NDL Search の構造化プレビュー。 | `crates/ibis-formats/src/{cad,ifc,citygml,landxml,fgd,gis,gtfs,moj_map,sima,cloud_gis,jma_commons,transit_ext,sdmx,open_data,scholarly_xml,access,mdbx,structured_preview}.rs`、`crates/ibis-wgpu-viewport`、[画像プレビュー](production-image-preview-ja.md) |
| Access / MDBX ランタイム & VBA 実行 | Access（`.mdb`/`.accdb`）の SQLite・OLE・HTML・XLSX・MDBX 変換に加え、ネイティブ依存ゼロの `ibis-vba-access` と WASM エンジン `ibis-vba-web` によるブラウザ完結のフォーム／マクロ／VBA 実行（標準モジュール VBA `Function` の SQLite UDF 動的登録、`Forms`/`Me`/`Screen.PreviousControl`/`DoCmd`/`ADODB`/`DAO`/`Nz`/`DLookup` 等対応）、デスクトップ VBE/DLL の `OP_RUN_ACCESS_MACRO` 連携（読み取り専用 SQLite サンドボックス）、入れ子 CFB ローダ、および MCP `vba_inspect` の `.mdbx` 対応を搭載。 | `crates/ibis-vba-access`、`crates/ibis-vba-web`、`crates/ibis-vba-runtime`、`www/access-app/`、[MDBX Web アプリ](mdbx-web.md) |
| BI・外部データ・EDINET・分析 | Power Query M 言語インタプリタ（`crates/ibis-m-lang`）、Turso/SQLite による CSV・Parquet・Arrow IPC・JSON Lines・Avro・SQLite の結合クエリ（Web 版の Parquet/Arrow/JSONL SQL クエリ・XLSX データクエリ対応）・Excel テーブル書き出し・一括更新・スキーマ変更検知・品質チェックゲート。表・グラフからのピン留めエンティティ比較、EDINET 財務データ・単体 Inline XBRL・TDnet 決算短信 ZIP・JP PINT / Peppol BIS / UBL 2.1 Invoice XML の双方向対応とポータブル Markdown レポート／スライド生成。コホート分析、統計パネル、予測シート、ソルバー、文字コード保持 CSV 上書き保存。 | `crates/ibis-m-lang`、`crates/ibis-doc-service/src/tools_xlsx_sql.rs`、`crates/ibis-office-xlsx/src/table_compare.rs`、[CSV 保存](design/csv-in-place-encoding.md) |
| 暗号危殆化対応・PKI / CBOM インスペクタ | ローカル完結の pure-Rust RustCrypto ベース PKI インスペクタ拡張（独立クレート `sorane-pki`）：PQC（FIPS 203/204/205）・Composite / Catalyst デュアル鍵 OID・量子耐性属性・CT SCT 拡張、長期署名（CAdES / PDF CMS・RFC 3161 タイムスタンプ）の危殆化タイムライン＆Mermaid 可視化、IETF PLANTS マークル木証明書（MTC）包含パス可視化、Sigstore Bundle / GitHub Artifact Attestations (`.intoto.jsonl`) / in-toto SLSA 来歴インスペクタ、OpenPGP（v4/v6・暗号化エンベロープ含む）・OpenSSH 公開鍵／証明書／SSHSIG・JWK/JWKS（秘密鍵秘匿）インスペクタ、XMLDSig / XAdES 署名メタデータ検査。CBOM 拡張：NIST IR 8547 / CNSA 2.0 / CRYPTREC 基準の PQC 移行リスク分類・HNDL 優先度・版間引き継ぎ移行レビュー台帳（`--export cbom-migration`）、実物 PKI からの CBOM ドラフト生成＆申告 CBOM 乖離チェック、複数ビルド横断 SQLite 暗号資産検索。 | `crates/sorane-pki`、`crates/ibis-formats/src/pki/`、`crates/ibis-formats/src/xmldsig.rs`、`crates/ibis-formats/src/sbom_review/`、[署名検査](signature-inspection.md)、[CBOM・サプライチェーンレビュー](supply-chain-review-example.md) |
| 測量点群 | LAS/LAZ の平面図、ファイルに記録された座標参照系、点数、標高範囲、分類別の件数。 | `crates/ibis-formats/src/point_cloud.rs` |
| 日本語組版・Bunsen OTC・名簿・Reconcile | `.otc` コレクションおよび Bunsen 複合フォントファミリー対応（`composite_fonts.rs` と `gpui-pre-{wgpu,macos,windows}` の `sorane-dev` フォーク統合）、PDF `ToUnicode` CMap での Plane-16 PUA より IVS 優先出力、`FIELDMATCH` 系の氏名・異体字・読み・住所・日付・識別番号等の突合、`ExternalReconcileRegistry` の法人・氏名・異体字・電話番号ドメイン拡張、ABR 住所照合、異体字辞書、行政 PUP/外字入力・確認と Unicode/IVS 正規化（和暦日付・異体字の品質チェックは `v0.8.14` で upstream の医療データ品質チェックに統一）。 | `crates/ibis-office-render/src/composite_fonts.rs`、`crates/ibis-office-app/src/pdf_vector.rs`、[Bunsen OTC 設計](design/bunsen-otc-composite-family.md)、[サンプル](samples/field-match.xlsx)、[異体字調査](design/variant-review-upstream-assessment.md) |
| 建築確認申請ワークフロー | 共通物件データ検証、確認申請書 DOCX・建築工事届／省エネ仕様表 XLSX 差し込み（既存セル・書式保持）、ICBA 確認申請 XML 双方向変換・補正差分比較、IFC メタデータ抽出。 | [建築確認フォーム](building-confirmation-forms-ja.md)、[ICBA XML](building-icba-xml-ja.md)、[CAD/BIM ロードマップ](building-cad-bim-roadmap-ja.md) |
| 法令・行政電子申請・医療 | e-Gov 法令 XML／Lawtext 双方向変換・新旧対照表、e-Gov 電子申請・公文書 XML+XSL ZIP（`sorane-xml` 1.2 の XSLT 描画対応）／日本年金機構通知書 XML、マイナポータル医療費通知 XML、特許庁 JPO（ST.96/ST.36）XML。第4期特定健診・特定保健指導 CDA XML/ZIP、UKE/DPC、FHIR/CDA/HL7 v2、非診断用 DICOM（Non-SaMD 範囲、Web 匿名化ダイアログ含む）の取り込み・閲覧。 | [法令五点セット](lawtext-five-set-ja.md)、[医療拡張](design/medical-domain-extension.md) |
| アクセシビリティ（WCAG 2.1 AA / PDF/UA-1） | ワークスペース／キャンバス AccessKit UIA メタデータ、Web セマンティック DOM ブリッジ、タグ付き PDF/UA-1 出力・メタデータ付与、SVG a11y、PPTX/XLSX/DOCX/CUD リント、Web UI WCAG AA 改善（基本検査ペイン・PDF/UA-1 は 0.8.13 で upstream 採用）。 | `crates/ibis-office-shell`、`crates/ibis-pdf`、`www/` |
| 署名・資格情報・FOI 墨消し・匿名化・XML CDR・漏洩防止・Spot・IC カード | 文書電子署名検査（OOXML・PDF CMS/RFC 3161/DSS に加え、`sorane-xml` 1.2 による公文書 XML / e-Gov ZIP 分離参照・XAdES タイムスタンプ検証、XXE/XInclude/XSLT/ZIP-bomb/XSW 静的監査、pure-Rust CDR 無害化、LTV アップグレード要求、IVS 解析、同梱 GPKI/LGPKI ルート CA 切替およびローカル CA 証明書・CRL・OCSP 読込による PDF/XML 共通オフライン信頼検証 UI と証明書ビューア）、画像・OOXML・PDF 埋め込み C2PA 来歴検証＆ロスレスサニタイズ、FOI PDF 墨消し（基本の不可逆黒塗りは 0.8.13 で upstream 採用；フォークでグリフ単位外科的墨消し・XObject・インライン画像・OCR スキャン・ドラッグ墨消し・理由コード・監査証明書・一括/Office-to-PDF 墨消し・ブラウザローカル WASM 墨消しを拡張）、表形式 k-匿名性/l-多様性匿名化モーダル、送信前 OOXML サニタイズダイアログ、公開コピー＆制御配布 ZIP ウィザード、ベクター PDF 分類バナー、自動バックアップ/AutoRecover/クラッシュレポートからの機密・暗号化文書保護、`age-v1` / OpenPGP v6 AES-256-GCM 配布エンベロープ、WebCrypto VC 鍵ストアは upstream `ibis-vc` に統一し拡張 SD-JWT・mDOC・OID4VP 連携は `sorane-vc`、ネイティブ IC カード読み取り（`sorane-identity`）、Spot フォーム受付・名簿出力。 | `crates/ibis-vc`、`crates/sorane-vc`、`crates/sorane-identity`、`crates/sorane-format-kit`、`crates/ibis-pdf`、`crates/ibis-formats/src/{xml_signature,gov_trust_anchors,sanitize,static_triage}.rs`、[soraneSend との分担](design/soranesend-integration.md)、[漏洩防止・鍵引き渡し設計](design/document-leak-prevention-and-key-handoff.md) |
| AI アシスタント・音声・MCP 拡張 | 統一 AI アシスタントパネル＆設定基盤、pure-Rust AWS Bedrock プロファイル/SSO 認証、送信 AI/MCP DLP ガード（ローカルループバック免除）、Web スタンドアロン AI（AES-GCM 鍵シーリング・SSE ストリーミング・フルカタログ・`AssistantReview`・e-Gov 法令 API プロキシ・送信ログ）、音声コマンド検索/読み上げ（Web Speech / Android ブリッジ）、編集前後ヘッドレスレイアウト検査。Vault オントロジー＆Live Base 用 10 ツール、`sorane-mark` 1.1 / `sorane-typeset` 1.2 出力（`app_export_typst` / `app_export_webpub_manifest` / `app_export_typeset_pdf` / `app_get_typeset_diagnostics` 等）、`sorane-xml` 1.2 セキュリティ監査＆CDR 無害化（`app_get_xml_security_audit` / `app_export_disarmed_xml`）に加え、PDF 墨消し（`app_export_redacted_pdf`）・表形式匿名化・アクセシビリティ/CUD リント・提出前サニタイズ・差し込み印刷・串刺し集計・メール/アーカイブ展開・比較・VBA 解析（`.mdbx` 対応）等の MCP ツールを搭載。 | `crates/ibis-doc-service/src/tools_ontology.rs`、`crates/ibis-doc-service/src/tools_spec.rs`、`crates/ibis-doc-service/src/tools_sanitize.rs`、`crates/ibis-doc-service/src/tools_vba.rs`、[アシスタント設計](ai-assistant-design.md)、[AI スタック収束設計](design/ai-stack-convergence.md)、[MCP ガイド](mcp-ja.md) |
| Web・PWA・認証・配信 | `docs.sorane.dev` での PWA オフラインローカルファイル対応（文書ごとの `FileSystemFileHandle` 上書き保存・文字コード保持 CSV・複数ウィンドウ起動・未保存時更新遅延）、Web Vault 永続化＆マルチ Vault セッション、バイナリインスペクタ、IndexedDB AutoRecover、オフライン PDF ページ操作、専用 Web Worker（オフライン C2PA 検証、SQLite/MDBX＋`ibis-vba-web` WASM VBA/GeoPackage 2D SVG＆XLSX データ取得、オンデマンド 7z/PSD/OpenEXR/JXL/DICOM コーデック）、Account Auth Hub（統一 OAuth/OIDC・Google `refresh_token` 永続化・GitHub App Vault・Google Drive 保存）、macOS Passkey Associated Domains、構造化 HTML 書き出し、オフスクリーン PNG/GIF・ベクター N-up PDF 出力、Wasm Brotli 単一/分割配信、静的日本語フォントサブセット。 | [PWA](pwa-ja.md)、[HTML 出力](browser-html-export.md)、[埋め込み](web-embedding-ja.md)、[Wasm 配信](web-wasm-delivery.md)、[MDBX Web アプリ](mdbx-web.md) |
| デスクトップ・モバイル・Pocket・CI・モジュール化 | `soraneDocs` ブランディング、macOS Developer ID 直接配布（Mac App Store 版は廃止、`macos-26` ランナー運用）、Android（`gpui-android`、Play 内部トラック自動配信）/ iOS（`gpui-ios`、`macos-26` TestFlight CI）移植とモバイル UI 改善（ドリルダウンコマンドシート・統一ブレークポイント）、Android・iPhone・iPad・macOS のストア向け画面自動撮影 CI、M5Stack Cardputer Zero 向け Slint 軽量版（`crates/sorane-pocket`）、CycloneDX 1.6 SBOM/CBOM 生成、Linux AppImage の GitHub Artifact Attestations 来歴署名。独立クレート群（`sorane-pki`・`sorane-vc`・`sorane-identity`・`sorane-format-kit`・`sorane-workspace`・`sorane-github`・`sorane-egov-filing`・`sorane-egov-law`・`sorane-etax`・`sorane-http`・`sorane-send-adapter`・`sorane-pocket`・`ibis-vba-access`・`ibis-vba-web`・`ibis-ocr`・`ibis-asr`・`ibis-wgpu-viewport`）と feature ゲート（`data-sources`・`c2pa-provenance`・`typeset`）によるモジュール分割。 | [開発者ガイド](developer-guide-ja.md)、[運用](fork-workflow.md)、[Apple 配布](macos-app-store.md)、[ストア素材・ベータ案内](store-beta-ja.md)、[Cardputer Zero](cardputer-zero.md)、[サプライチェーン検証](supply-chain-fit-gap.md) |

### WordPerfect の互換性

WordPerfect 6 系（`.wpd`・`.wp6`）を開き、編集可能な DOCX へ別名保存できます。本文・段落・改ページ・基本書式、表の行列構造・結合セル・罫線・背景色を確認済みです。埋め込み図は行内・浮動配置を保持します。WPG 2 ではビットマップと基本図形の混在、グループの回転・拡大縮小、ベジェ曲線・円弧、穴のある複合パス、破線、線形・円形・楕円形のグラデーションを検証しました。

WPG 図は DOCX 内で PNG 画像になります。未対応レコードがあると埋め込み図全体が欠落する場合があり、開くときに欠落件数を通知します。暗号化文書や 6 系以外の読み込みは対象外です。アンカー付き線形塗りは合成 WPD で図全体の座標に固定する挙動を確認しました。WordPerfect／Corel Presentations の元表示との照合は未実施で、一部の複合パスやグラデーションは LibreOffice の描画とも異なります。検証範囲は対象サンプルと macOS 版での DOCX 別名保存・再オープンです。

### GeoPackage の閲覧

デスクトップ版と Web 版（SQLite Worker）の両方で、単体の GeoPackage（`.gpkg`、256 MiB まで）からレイヤー名、データ種別、座標参照系、登録範囲を表示できます。平面図には先頭の最大 8 ベクターレイヤーのうち描画できる最初のレイヤーを元の座標系で表示し（最大 128 地物・20,000 頂点）、属性テーブルやタイルレイヤーも一覧できます。さらに Web Worker・CLI・MCP を通じて Markdown／SVG 出力や編集可能な XLSX ブック変換（`open_workbook_from_snapshot` 等）に対応します。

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

## 形式別の閲覧・抽出・編集・保存対応表（共通マトリクス）

代表 4 形式群の対応範囲は [`crates/ibis-formats/src/format_registry.rs`](../crates/ibis-formats/src/format_registry.rs) の `capabilities_for_extension`・`www/local-file.ts` のピッカー定義・`ibis-doc-service` / CLI に集約しています。

| 形式群 | Desktop 開く | Web 開く | GUI 編集・保存挙動 | CLI・MCP Markdown 抽出 | SVG 出力 |
| --- | --- | --- | --- | --- | --- |
| HDF5 (`.h5`/`.hdf5`/`.he5`) | 対応 | 対応 | 読み取り専用プレビュー | 対応 | 非対応（明示エラー） |
| GeoPackage (`.gpkg`) | 対応 | 対応（SQLite Worker） | 読み取り専用プレビュー（XLSX 変換保存に対応） | 対応 | 対応（2D ベクター） |
| 制作・業務画像 (PNG/JPEG/TIFF/GeoTIFF/HEIC/EXR/PSD/DPX/JXL 等) | 対応 | 対応 | 確認用 DOCX として開き保存可（EXR は露出調整、PSD は互換コンポジット必須） | GeoTIFF のみメタデータ抽出に対応 | 非対応（明示エラー） |
| XML（汎用 XML・法令 XML・専用スキーマ） | 対応 | 対応 | 読み取り専用プレビュー（Code／Table 切替・`xml_view` 対応；法令 XML は Lawtext Markdown 編集可） | 対応（専用スキーマ優先、汎用 XML 時は構造化サマリー；深度/DTD 制限あり） | 専用描画形式（BPMN/LandXML/e-Tax 等）のみ対応 |
