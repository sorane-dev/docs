<p align="center"><a href="../README.md">English</a> | <b>日本語</b></p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="../asset/sorane-docs-lockup-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="../asset/sorane-docs-lockup-light.svg">
    <img src="../asset/sorane-docs-lockup-light.svg" alt="soraneDocs — Powered by ibisOffice" width="340">
  </picture>
</p>

<p align="center">
  <b>Rust と GPUI で作られた <a href="https://github.com/ibisjp/ibis-office">ibisOffice</a> の機能拡張フォーク</b><br>
  iOS / Android 移植、Markdown・Mermaid・PlantUML ナレッジワークスペース、多形式ドキュメント/図表対応、BI/外部データ連携、AI アシスタント。
</p>

<p align="center">
  <a href="https://docs.sorane.dev">Web 版を試す (docs.sorane.dev)</a> ·
  <a href="https://sorane.dev/apps.html#デスクトップ版のダウンロード">デスクトップ版をダウンロード（macOS・Linux）</a> ·
  <a href="https://docs.sorane.dev/gallery/">文書サンプルギャラリー</a> ·
  <a href="developer-guide-ja.md">開発者ガイド</a> ·
  <a href="mcp-ja.md">MCP 接続</a> ·
  <a href="fork-feature-differences.md">upstream との機能差分</a> ·
  <a href="fork-workflow.md">フォーク運用</a>
</p>

---

<!-- TODO: 追って soraneDocs の画面ショットを追加 -->

## soraneDocs とは

**soraneDocs** は、[ibisOffice](https://github.com/ibisjp/ibis-office) をベースに `sorane-dev/docs` で開発・運用しているフォークです。upstream の Rust + GPUI 描画エンジン、高精度な OOXML（`.docx`・`.xlsx`・`.pptx`）互換、MCP 基盤を引き継ぎつつ、次の 2 軸で開発を進めています。

- **upstream への貢献（採用済み・提案中）**：`ibisjp/ibis-office` はコラボレーター以外の Pull Request を受け付けていないため、本フォークで検証可能な PoC コミットとして実装し、GitHub Issue を通じて提案しています。多くがすでに **本家へ採用・統合** されており、残る拡張も **提案中（Open）** として共有しています。
- **拡張ワークスペースとプラットフォーム展開**：iOS / Android へのネイティブ移植、軽量 Slint 版 Pocket エディション、Obsidian 風 Markdown／図表ワークスペースと統一 Binding IR、各種レガシー・CAD/GIS・行政/医療・図面フォーマット、BI/外部データ取り込み、AI アシスタント、PWA・Vault 連携などを `docs.sorane.dev` およびデスクトップ/モバイル向けに統合しています。

ibisOffice 本来のベンチマークと商用ライセンスについては [upstream リポジトリ](https://github.com/ibisjp/ibis-office) をご覧ください。

## ibisOffice 0.8.14 から取り込んだ機能

- **実験的 VBA マクロ・COM・安全なブック編集保存** — Windows・macOS・Linux でブックの VBA マクロを有効化して実行可能（マクロ記録、Visual Basic Editor、ステップデバッガー搭載）、および Windows COM `IDispatch`（`ibisOffice.Application`）の実験的対応（[#252](https://github.com/ibisjp/ibis-office/issues/252)）。行列・セル・シートの挿入／削除／移動／並び替えに数式・グラフ・テーブル・ピボットテーブルが追従し、図形・テキストボックスの変更も正確に保存。
- **Word／一太郎レイアウト精度・Markdown 分割編集・ズーム忠実度** — Microsoft Word（[#400](https://github.com/ibisjp/ibis-office/issues/400), [#164](https://github.com/ibisjp/ibis-office/issues/164)）および一太郎（`.jtd`：脚注・ベクター図形・段組・網掛け・下線種・罫線色）の再現性向上、Markdown 原文とプレビューの左右同時編集＆Obsidian コールアウト対応（[#286](https://github.com/ibisjp/ibis-office/issues/286)）、96 DPI 基準の 100% ズーム（[#431](https://github.com/ibisjp/ibis-office/issues/431)）と編集位置保持（[#470](https://github.com/ibisjp/ibis-office/issues/470)）、地域に応じた通貨・小数点／桁区切り（[#467](https://github.com/ibisjp/ibis-office/issues/467), [#477](https://github.com/ibisjp/ibis-office/issues/477)）と中韓テーマフォント（[#491](https://github.com/ibisjp/ibis-office/issues/491)）。
- **Marp 拡張・医療／FHIR・RFC 3161 タイムスタンプ・プラットフォーム** — Marp の新レイアウト・ネイティブグラフ・段階表示・編集可能な TeX 数式（[#394](https://github.com/ibisjp/ibis-office/issues/394)）、HL7 FHIR JSON 書き出し・レセプト（RECEIPTC.UKE）マスター結合・医療データ品質チェック（[#246](https://github.com/ibisjp/ibis-office/issues/246)）、電子署名の RFC 3161 タイムスタンプ検証と Linux システム証明書信頼（[#232](https://github.com/ibisjp/ibis-office/issues/232)）、埋め込み Web コマンド API、Android 16（SDK 36）対応とアプリ内 PDF 書き出し。
- **ファイルタブ・アクセシビリティ・PDF 黒塗り・AI・拡張形式（0.8.11〜0.8.13 より継承）** — ファイルタブ、WCAG 2.1 AA・JIS X 8341-3 アクセシビリティ検査ペイン＆タグ付き PDF/UA-1・PDF/A-2a 書き出し（[#417](https://github.com/ibisjp/ibis-office/issues/417)）、リーク検証付き不可逆 PDF 黒塗り（[#405](https://github.com/ibisjp/ibis-office/issues/405)）、AI アシスタント（OpenAI 互換・Claude・Gemini・Bedrock・Azure OpenAI、[#229](https://github.com/ibisjp/ibis-office/issues/229), [#231](https://github.com/ibisjp/ibis-office/issues/231), [#283](https://github.com/ibisjp/ibis-office/issues/283)）、20 言語 UI＆RTL（[#355](https://github.com/ibisjp/ibis-office/issues/355), [#437](https://github.com/ibisjp/ibis-office/issues/437)）、編集可能な MathType（[#403](https://github.com/ibisjp/ibis-office/issues/403)）、WordPerfect 6.x（[#377](https://github.com/ibisjp/ibis-office/issues/377)）、HWP/HWPX（[#288](https://github.com/ibisjp/ibis-office/issues/288)）、Visio `.vsdx`（[#292](https://github.com/ibisjp/ibis-office/issues/292)）、DocuWorks（[#254](https://github.com/ibisjp/ibis-office/issues/254)）、ODF 1.3（[#249](https://github.com/ibisjp/ibis-office/issues/249)）、形式横断 SQL 集計（[#263](https://github.com/ibisjp/ibis-office/issues/263), [#320](https://github.com/ibisjp/ibis-office/issues/320)）、CycloneDX SBOM/CBOM・PQC 移行 CLI/MCP（[#279](https://github.com/ibisjp/ibis-office/issues/279), [#280](https://github.com/ibisjp/ibis-office/issues/280), [#428](https://github.com/ibisjp/ibis-office/issues/428)）、WebCrypto VC（`ibis-vc`）、パスワード保護された Office 文書・PDF（[#347](https://github.com/ibisjp/ibis-office/issues/347), [#352](https://github.com/ibisjp/ibis-office/issues/352)）。

全変更と upstream の配布物は [ibisOffice 0.8.14 のリリースノート](https://github.com/ibisjp/ibis-office/releases/tag/v0.8.14) および [CHANGELOG.md](../CHANGELOG.md) をご覧ください。

## 主な寄与と開発領域

デスクトップ版と Web 版で OOXML（`.docx`・`.xlsx`・`.pptx`）を編集できます。対応する OpenDocument ファイル（`.odt`・`.ods`・`.odp`）は開いて対応する OOXML 形式に保存できます。以下の閲覧・変換機能は形式ごとに対応範囲が異なります。

### 1. モバイル移植（iOS / Android）・Pocket 版・クロスプラットフォーム GPUI
- **iOS / Android ネイティブ移植** *（提案中: [#247](https://github.com/ibisjp/ibis-office/issues/247)）*：GPUI + `gpui-pre-wgpu` スタックを Android（`crates/gpui-android`）および iOS（`crates/gpui-ios`）へ移植し、モバイル向けスタートビュー、統一ブレークポイント対応、ドリルダウンコマンドシート、タッチ操作・サーフェス復帰対応、Google Play 内部トラックへの自動 AAB 配信、`macos-26` 上での iOS TestFlight 自動アップロード、Android・iPhone・iPad・macOS のストア向け画面自動撮影 CI を整備（[store-beta-ja.md](store-beta-ja.md)）。macOS デスクトップ版は Developer ID 署名＋Apple 公証による直接配布へ一本化しています（Mac App Store 版は廃止、[macos-app-store.md](macos-app-store.md)）。
- **Sorane Pocket（`crates/sorane-pocket`）** *（Fork）*：M5Stack Cardputer Zero 等の小型／組み込み Linux 端末向け Slint UI（320×170）軽量版（[cardputer-zero.md](cardputer-zero.md)）。
- **プラットフォーム修正** *（採用済み: [#256](https://github.com/ibisjp/ibis-office/issues/256), [#147](https://github.com/ibisjp/ibis-office/issues/147)）*：Android でファイル選択画面から戻る際のクラッシュ修正、Ubuntu AppImage のドックアイコン表示修正。

### 2. ナレッジワークスペース・Live Base View・ダイナミックオントロジー & Binding IR
- **Markdown・`sorane-mark` 1.1・`sorane-typeset` 1.2・Mermaid・PlantUML・Marp・デザインシステム** *（採用済み: [#226](https://github.com/ibisjp/ibis-office/issues/226), [#286](https://github.com/ibisjp/ibis-office/issues/286), [#404](https://github.com/ibisjp/ibis-office/issues/404) / Fork: [#600](https://github.com/sorane-dev/docs/issues/600)）*：CommonMark 0.31.2 全 652 例検証の往復変換、ブロック単位 `SourceMap` による WYSIWYG 外科的書き戻し、双方向カーソル／スクロール同期、動的表現を備えた Marp スライド作成（ワードクラウド、auto-Morph、コードモーフ、クリック反応クイズ、アニメーション Sankey/ウォーターフォール、アーキテクチャツアー）、pure-Rust オフライン Mermaid / PlantUML 描画（[plantuml-sequence-conversion.md](plantuml-sequence-conversion.md)）。**`sorane-mark` 1.1** の全 13 オプション機能（`diagrams`、`maps`、`canvases`、`grammars`、`specifications`、`terminals`、`legacy-word-bibliography`、`lsp`、`references`（CSL-JSON/BibTeX）、`rdf`（Turtle/JSON-LD）、`calendars`（iCalendar）、`plantuml`（pure-Rust PlantUML）、`browser-mockups`（`turbo-dom-raster`））を統合し、動的フェンスメタデータと構造化 IR（`FenceBlockDocument`）による Word/PPTX ネイティブ変換、能力照会ベースのルーティング、`sorane-mark.toml` プロジェクト設定自動検出とオプトイン Lint（`unresolved-variable` / `unresolved-clause-ref`）、Split エディタのワンクリック「自動修正」・エンティティ/引用ホバー・`source_map` バッジ、CriticMarkup `author:` & `{==highlight==}`、CSS Paged Media（`@page` 用紙/余白/縦書き）、Typst 書き出し（`--export typst` / `app_export_typst`）、W3C / Vivliostyle Web Publication Manifest（`--export webpub` / `app_export_webpub_manifest`）、**`sorane-typeset` 1.2** による Markdown・HTML・WebPub・e-Gov XML/XSLT ZIP の決定的 PDF 組版（`app_export_typeset_pdf` / `app_get_typeset_diagnostics`、PDF/A-2b・PDF/A-4・PDF/X-4・PDF/UA-1 対応）、Wasm JS API（`sorane_mark_*`）に対応。さらに拡張方言（BibTeX/Quarto、ポリシー新旧対照表/リント、SQL 再現可能レポート、Keep a Changelog DOCX、Vault タスクトラッカー）の自動前処理と DOCX→Markdown 逆マイグレーション、統一 `styles.yaml`/`layouts.yaml`・DS-671.1 準拠 DADS デザインシステムテンプレート（W3C DTCG 取り込み対応）、仕様診断・Redline DOCX・`xml2rfc`・IETF RFC `.txt`/`.xml` 取り込み＆SVG 図アップグレードを備えています。
- **Obsidian 風 `SoraneWorkspace` & Live Base View** *（Fork）*：ペイン分割、タブ固定・履歴、セッション永続化、コマンドパレット、デイリーノート、インラインノート作成、D&D 移動、リネーム時 Wiki リンク自動書き換え、`.trash` 移動、バックグラウンド自動更新ウォッチャー、GUI AI サイドカー抽出パネル、バイナリインスペクタ、GitHub リポジトリ検索／切替、OKF v0.3 知識項目、タグブラウザ、Outgoing Links、Local Graph、アウトライン、Office インスペクタ、Git ドックを備えたデスクトップシェル（`crates/sorane-workspace`）。さらに **Live Base View**（`⇧⌘D` / `Ctrl+Shift+D`）により、OneDrive / Google Drive / Git 同期フォルダをそのまま開くだけで Markdown・PDF・XLSX・DOCX・CSV・XML・VC を 1 枚の表で横断管理でき、OKF `*.base.md`・Obsidian `.base` 読込、元ファイル無改変の `*.meta.md` サイドカー、Markdown Frontmatter 外科的更新、Turso SQL 向けテーブル（`vault_base_summary` / `vault_object_props`）、右ドック関連コンテキスト、1 クリック `.xlsx` / JSON-LD 出力に対応（[live-base-dynamic-ontology.md](design/live-base-dynamic-ontology.md)）。
- **ダイナミックオントロジー・横断名寄せ・Actionable ガバナンス** *（Fork）*：ボトムアップな動的 `PropertyCrosswalk` 統合提案＆保存（`type: ontology-crosswalk`）、フォルダ横断の日本語表記ゆれ名寄せ（`株式会社`/`㈱`/`(株)` 吸収）、信頼レイヤー優先の Golden Entity Record 合成＆値衝突検知・Binding IR プレフィル変換、データ健全性監査（スキーマドリフト／表記ゆれ／鮮度低下／孤立サイドカー）と 1 クリック統一、型付き Data Lineage（Mermaid 図生成）、宣言的 `type: ontology-action`、Schema.org / Dublin Core 準拠の JSON-LD 出力を搭載。
- **統一 Binding IR & Form Assist** *（Fork）*：非侵襲・双方向の `BindingSpec`（`crates/ibis-formats/src/binding_ir/`）により Vault 抽出ソース・プロフィール・VC を XLSX・XML・PDF AcroForm・DOCX 帳票へ Draft 2020-12 スキーマ生成と `preview_id` 検証付き 1-Undo で連携（[binding-ir-architecture.md](design/binding-ir-architecture.md)）。

### 3. ドキュメント・CAD/BIM/GIS・レガシー形式の拡張
- **PDF・XPS/OpenXPS・OFD** — 固定レイアウトでの閲覧と、図付き Markdown またはプレーンテキストへの変換。 [PDF 署名検査](signature-inspection.md)
- **一太郎・OASYS** — 一太郎（`.jtd`・`.jtt`・`.jttc`）の読み取り専用プレビューと HTML 出力・編集用 DOCX への変換。OASYS はシグネチャ判別のオンライン文書と OASYS/Win（`.oas`・`.oa2`）をプレビュー可能。 [一太郎プレビューと変換の範囲](jtd-preview.md)
- **Visio（`.vsdx`）・DocuWorks（`.xdw`/`.xbd`）・Hancom（`.hwp`/`.hwpx`）** *（0.8.11 採用済み: [#292](https://github.com/ibisjp/ibis-office/issues/292), [#254](https://github.com/ibisjp/ibis-office/issues/254), [#288](https://github.com/ibisjp/ibis-office/issues/288)）*：Visio の閲覧・作図、DocuWorks 文書・バインダー閲覧、HWP/HWPX の編集と DOCX 保存。
- **WordPerfect（`.wpd`）& Unified Office Format（UOF / `.uot`）** *（WordPerfect は 0.8.13 採用済み: [#377](https://github.com/ibisjp/ibis-office/issues/377) / UOF: Fork）*：WordPerfect 6 系（`.wpd`・`.wp6`）の本文・表・WPG 2 図形読み込みと編集用 DOCX への別名保存（[WordPerfect の対応範囲と制限](fork-feature-differences.md#wordperfect-の互換性)）、UOT 文書・埋め込み画像のネイティブ読み込み。
- **CAD・BIM・GIS・GeoTIFF** — DXF、SXF（`.sfc`・`.p21` 図面と `.sfz`・`.p2z` アーカイブ）、JWW、IFC、CityGML、J-LandXML、基盤地図情報 GML（単体・ZIP）、GeoTIFF、GeoJSON、Shapefile/DBF、KML/KMZ、GPX、GTFS のプレビューと構造化／Markdown 抽出。
- **測量点群・GeoPackage・HDF5** — LAS/LAZ 平面図と点数・標高・分類集計、デスクトップ・Web の GeoPackage レイヤー一覧とベクタープレビュー、HDF5（`.h5`・`.hdf5`・`.he5`）のグループ・データセット・観測属性閲覧。 [GeoPackage・HDF5 の対応範囲](fork-feature-differences.md#geopackage-の閲覧)
- **EPUB 3・IDML・レガシー DB（Access/MDBX VBA）・制作素材画像・構造化データ** *（Fork）*：EPUB 3・Adobe InDesign IDML のネイティブ読み込み、Microsoft Access（`.mdb`/`.accdb`）・`.mdbx` の検査、SQLite/OLE/HTML/XLSX/MDBX 書き出しと `ibis-vba-access` + `ibis-vba-web` WASM（`www/access-app/` の動的 SQLite UDF 登録対応、[mdbx-web.md](mdbx-web.md)）およびデスクトップ VBE/DLL `OP_RUN_ACCESS_MACRO` によるサンドボックス Form/Macro/VBA 実行、ESE（`.edb`/`.sdb`）・Outlook（`.ost`/`.pst`）・dBase・BSON・テンソル（`.npy`/`.npz`/`.safetensors`）検査、HEIC・DPX・Cineon・OpenEXR・JPEG 2000 プレビュー（[production-image-preview-ja.md](production-image-preview-ja.md)）、Parquet・Arrow IPC・JSONL・YAML・TOML・Jupyter・RDF の構造化プレビュー。
- **3D プレビュー** — WebGL 2 / WebGPU（`crates/ibis-wgpu-viewport`）で PLATEAU CityGML（LOD1/2）、単体 B3DM、ローカルの IFC・GLB・OBJ・STL を閲覧し、IFC 部材選択・GlobalId 表示・Android/iOS 全画面プレビューに対応。
- **XML・構造化データ** — **`sorane-xml` 1.2** を統合し（e-Gov ZIP 向け XSLT 描画、XXE/XInclude/XSLT/ZIP-bomb/XSW の静的セキュリティ監査、pure-Rust CDR 無害化、オフライン LTV アップグレード要求、IVS 解析）、XBRL（編集用 XLSX 取り込み含む）・MSPDI・CALS/EC などの専用ビュー、デスクトップ外部表示定義（`*.view.json`）、JSON・JSONL スキーマ検証に対応。 [構造化データのプレビュー](structured-data-preview.md)
- **OOXML / ODF 互換強化** *（採用済み: [#190](https://github.com/ibisjp/ibis-office/issues/190), [#221](https://github.com/ibisjp/ibis-office/issues/221)）*：Office 2007 Standard 暗号化復号、DOCX `w14:paraId` 保持、ODF 入れ子領域・繰り返し列・非表示行列読み込み拡張。

### 4. BI・データ分析・EDINET・CBOM 移行管理
- **形式をまたぐ SQL・レガシー DB・更新可能な表** *（0.8.11 採用済み: [#263](https://github.com/ibisjp/ibis-office/issues/263), [#320](https://github.com/ibisjp/ibis-office/issues/320) / Fork）*：CSV・Parquet・Arrow IPC・JSON Lines・Avro・SQLite・Access・ESE・Outlook を Turso SQL で横断結合（`data-sources` feature ゲート対応）。フォークでは名前付き Excel テーブル出力、一括更新、スキーマ変更検知、品質ゲート、文字コード保持 CSV 保存を拡張。
- **データ分析・モデリング・EDINET 連携** — ピボットテーブル集計フィールド／アイテム・ドリルダウン、コホート分析、統計分析、予測シート、ソルバー、クイック分析、Assistant BI 分析、EDINET 財務データからのポータブル Markdown レポート／スライド生成。
- **機械可読性チェック・データクレンジング・名簿突合** — デジタル庁 Harunobu ルール検査、文字ハイジーン＆表記ゆれクラスタリング（[data-cleansing-phase1.md](design/data-cleansing-phase1.md)）、外部辞書を用いた法人名・氏名・異体字・電話番号・ABR 住所照合。 [機械可読性チェック](machine-readability.md)
- **セキュリティ／PQC 移行コンプライアンス分析（SBOM / CBOM）** *（0.8.11〜0.8.13 採用済み: [#279](https://github.com/ibisjp/ibis-office/issues/279), [#280](https://github.com/ibisjp/ibis-office/issues/280), [#428](https://github.com/ibisjp/ibis-office/issues/428) / Fork）*：CycloneDX 1.6 SBOM/CBOM・OSV-Scanner レビューに加え、フォークでは NIST IR 8547 / CNSA 2.0 / CRYPTREC 基準の PQC 移行リスク分類・HNDL 優先度判定、版間引き継ぎ台帳（`--export cbom-migration`）、実物 PKI からの CBOM ドラフト生成＆乖離チェック、複数ビルド横断 SQLite 暗号資産検索を搭載。

### 5. AI アシスタント・音声操作 & MCP サーバー拡張
- **統一 AI アシスタントパネル・Bedrock SSO・DLP ガード** *（採用済み: [#229](https://github.com/ibisjp/ibis-office/issues/229), [#231](https://github.com/ibisjp/ibis-office/issues/231), [#283](https://github.com/ibisjp/ibis-office/issues/283) / Fork）* — 統一された AI アシスタントサイドバー・エントリーポイント・設定基盤を搭載。デスクトップ版では OpenAI 互換 API・Claude・Gemini・pure-Rust AWS Bedrock（プロファイル／SSO 認証）・Azure OpenAI に対応し、Web 版ではスタンドアロン AI 接続（AES-GCM 鍵シーリング・fetch SSE ストリーミング）、フルドキュメントカタログ、`AssistantReview` ステージング、e-Gov 法令 API プロキシ、スキルピッカー、AI 送信ログを提供。さらに送信 AI / MCP DLP スキャン＆マスキング（ローカルループバック LLM 免除対応）、外部読み取り専用 MCP 接続、編集前後レイアウト検査、Web Speech / Android ブリッジによる音声コマンド検索・閲覧読み上げ・Gemini Live 音声操作に対応。
- **Vault オントロジー & Live Base MCP ツール（10 種）** *（Fork）*：`--allow-dir` 境界内で Coding Agent や Assistant が Vault スキーマ要約（`app_get_vault_ontology_summary`）、Base クエリ（`app_query_vault_base`）、横断 Entity Resolution＆Golden Record 合成（`app_get_vault_entity_clusters`）、データ健全性監査（`app_get_vault_data_health`）、Data Lineage＋Mermaid 生成（`app_get_vault_lineage`）、宣言的アクション一覧（`app_list_vault_ontology_actions`）、JSON-LD 出力（`app_export_vault_ontology_jsonld`）、Crosswalk 保存（`app_apply_vault_crosswalk_alias`）、表記ゆれ一括統一（`app_unify_vault_entity_variants`）、Base `.xlsx` 書き出し（`app_export_vault_base_xlsx`）を実行可能。
- **拡張文書処理・Binding IR・組版・XML セキュリティ・レガシー DB MCP ツール** — 統一 Binding IR（`app_*_binding_*`）、`sorane-mark` 1.1 & `sorane-typeset` 1.2 出力（`app_export_ai_markdown`、`app_export_llms_txt`、`app_export_typst`、`app_export_webpub_manifest`、`app_export_typeset_pdf`、`app_get_typeset_diagnostics`、`app_get_spec_diagnostics`）、`sorane-xml` 1.2 セキュリティ監査＆CDR 無害化（`app_get_xml_security_audit`、`app_export_disarmed_xml`）、Access/ESE/Outlook/SQLite 移行、PDF ページ操作と FOI 墨消し（`app_export_redacted_pdf`）、表形式匿名化、アクセシビリティ/CUD リント、文書新旧比較、提出前検査・サニタイズ、DOCX 差し込み印刷、XLSX/CSV 一括集計、メール・アーカイブ展開、VBA 静的解析（`.mdbx` 対応）、CAD/BIM/GIS 抽出、建築確認、学籍文書・資格情報ワークフロー。 [MCP 接続・ツール一覧](mcp-ja.md)

### 6. 日本語組版・アクセシビリティ・行政・法令・医療・FOI・PKI / トラスト
- **日本語組版・Bunsen OTC・フォント描画** *（採用済み: [#158](https://github.com/ibisjp/ibis-office/issues/158), [#160](https://github.com/ibisjp/ibis-office/issues/160), [#193](https://github.com/ibisjp/ibis-office/issues/193), [#222](https://github.com/ibisjp/ibis-office/issues/222), [#230](https://github.com/ibisjp/ibis-office/issues/230), [#248](https://github.com/ibisjp/ibis-office/issues/248), [#251](https://github.com/ibisjp/ibis-office/issues/251) / Fork）*：行政事務標準文字と IVS 対応、`.otc` コレクション＆Bunsen 複合フォントファミリー対応（`gpui-pre-{wgpu,macos,windows}` の `sorane-dev` フォーク統合、[bunsen-otc-composite-family.md](design/bunsen-otc-composite-family.md)）、PDF 書き出し `ToUnicode` CMap での Plane-16 PUA より IVS 優先出力、MS 明朝代替修正、和文文字送り・GPOS 調整、縦書き傍線・表セル縦結合・両端揃え箇条書き修正。
- **アクセシビリティ（WCAG 2.1 AA / PDF/UA-1）** *（0.8.13 採用済み: [#417](https://github.com/ibisjp/ibis-office/issues/417) / Fork）*：アクセシビリティ検査ペイン＆ワンクリック修正、タグ付き PDF/UA-1・PDF/A-2a 書き出し、ワークスペース／キャンバスの AccessKit UIA メタデータ、Web セマンティック DOM ブリッジ、SVG アクセシビリティ、PPTX/XLSX/DOCX/CUD リントに対応。
- **情報公開（FOI）PDF 墨消し・匿名化・漏洩防止** *（0.8.13 採用済み: [#405](https://github.com/ibisjp/ibis-office/issues/405) / Fork）*：リーク検証・監査 JSON 付きの不可逆・グリフ単位 PDF 墨消し（Form/Image XObject、インライン画像ピクセル墨消し、縦書き Identity-V CID 分割、OCR テキストインデックススキャン、ページ上ドラッグ墨消し＆ライブプレビュー、PII 候補スキャナ、理由コードオーバーレイ、法令プロファイル、フォルダ一括＆Office-to-PDF ワンステップ墨消し、ブラウザローカル WASM 墨消し）、表形式 k-匿名性／l-多様性匿名化モーダル＆MCP ツール、送信前 OOXML サニタイズダイアログ、`sorane-xml` 1.2 XML 静的監査＆CDR 無害化、パブリックリリース用コピー＆制御配布 ZIP ウィザード、ベクター PDF 分類バナー、自動バックアップ／AutoRecover／クラッシュレポートからの機密・暗号化文書保護を搭載。
- **法令・医療・構造化フォーム** — e-Gov 法令 XML／Lawtext 双方向変換・新旧対照表・法案五点セット、タグ付き DOCX フォーム差し込み、DPC 表取り込み、匿名化非診断用 DICOM 挿入。フォークでは UKE・FHIR・CDA・HL7 v2 のプレビューにも対応。 [法案五点セット](lawtext-five-set-ja.md)
- **建築確認申請ワークフロー（国交省・ICBA XML・IFC）** *（Fork: [#326](https://github.com/sorane-dev/docs/issues/326)〜[#330](https://github.com/sorane-dev/docs/issues/330)）*：共通物件データ検証と確認申請書 DOCX／建築工事届・省エネ仕様表 XLSX 差し込み、ICBA XML 双方向変換・補正差分比較、IFC メタデータ抽出（[building-confirmation-forms-ja.md](building-confirmation-forms-ja.md), [building-icba-xml-ja.md](building-icba-xml-ja.md)）。
- **オフライン PKI・PQC・暗号封筒・来歴インスペクタ（`crates/sorane-pki`）** *（Fork）*：pure-Rust RustCrypto による X.509/CMS/PDF 分離署名（RSA・ECDSA・ML-DSA-87）、PQC/Hybrid/Catalyst OID・CT SCT、CAdES/PDF 長期署名危殆化タイムライン＆Mermaid 図、IETF PLANTS マークル木証明書（MTC）、Sigstore Bundle・`.intoto.jsonl`・SLSA 来歴、JWK/JWKS（秘密鍵秘匿）、OpenPGP・OpenSSH SSHSIG 検査／署名／検証、`age-v1` 公開鍵＆OpenPGP v6 AES-256-GCM 封筒によるメモリ内復号・パスワードレス配布、OOXML/PDF 埋め込み C2PA 来歴検査＆ロスレスサニタイズに対応。 [署名検査と証明書の信頼性に関する範囲](signature-inspection.md#pdf-detached-cms-signatures)
- **デジタル資格情報（`ibis-vc` / `sorane-vc`）・IC カード（`sorane-identity`）・Spot** *（0.8.11 採用済み: [#232](https://github.com/ibisjp/ibis-office/issues/232) / Fork）*：ブラウザ版 WebCrypto VC 鍵ストアは upstream の `crates/ibis-vc` に統一（旧フォーク独自鍵ストアを廃止）し、`crates/sorane-vc` は拡張 SD-JWT・mDOC・ECDSA-SD-2023・OID4VP 連携を担います。画像・文書 C2PA 検証、IC カードの読取・資格情報発行（[カード読み取り](mynumber-identity-vc.md)）と PDF・Office・ZIP の電子署名（[署名手順](signature-inspection.md#sign-a-file-with-a-my-number-card)）、**Spot Relay** によるフォーム受付と名簿出力に対応。スタンドアロン暗号化文書配信は [soraneSend](https://github.com/sorane-dev/send) で開発しています（[連携境界](design/soranesend-integration.md)）。

### 7. Web（Wasm/WebGPU）・PWA・認証・モジュラー構成・サプライチェーン
- **Web 配信・デスクトップパリティ・タッチ操作** *（採用済み: [#152](https://github.com/ibisjp/ibis-office/issues/152), [#157](https://github.com/ibisjp/ibis-office/issues/157), [#207](https://github.com/ibisjp/ibis-office/issues/207), [#212](https://github.com/ibisjp/ibis-office/issues/212) / Fork）*：CDN サイズ制限対応の Wasm 分割配信、オンデマンド／静的 CJK フォント取得、二本指ピンチズーム、macOS ブラウザショートカット、Web Vault 変更永続化＆マルチ Vault セッション、バイナリインスペクタ、タブ退避リロード、IndexedDB AutoRecover、インメモリ Turso SQL（Live Base View・Parquet・Arrow IPC・JSONL）、XLSX データクエリ＆メディア／修復パネル、Form Assist Web Vault＆AcroForm 入力、暗号化文書開閉・パスワード保護、オフスクリーン PNG/GIF・ベクター N-up PDF 書き出し、オフライン PDF ページ操作・墨消し、VSDX 保存／PDF パリティ、さらに専用 Web Worker によるオフライン C2PA Content Credentials 検証、SQLite/MDBX（`ibis-vba-web` Rust WASM による Access VBA 実行・動的 SQLite UDF 登録対応）/GeoPackage（2D ベクター SVG＆XLSX データ取得）、オンデマンドコーデック（7z・PSD・OpenEXR・JXL・DICOM JPEG-LS/JXL）に対応。
- **PWA・認証ハブ・HTML 出力** — インストール可能な Web 版で文書ごとの `FileSystemFileHandle` 上書き保存、文字コード保持 CSV 保存、複数ウィンドウ起動、未保存タブ時の更新遅延、統一 Account Auth Hub（OAuth/OIDC、Google `refresh_token` 永続化、GitHub App Vault、Google Drive 保存）、macOS Passkey Associated Domains、構造化 HTML 出力に対応（[browser-html-export.md](browser-html-export.md)）。
- **独立クレート構成・高速化・ビルド来歴** — upstream 統合時のコンフリクトを最小化するため `crates/sorane-pki`・`crates/sorane-vc`・`crates/sorane-identity`・`crates/sorane-format-kit`・`crates/sorane-workspace`・`crates/sorane-github`・`crates/sorane-egov-filing`・`crates/sorane-egov-law`・`crates/sorane-etax`・`crates/sorane-http`・`crates/sorane-send-adapter`・`crates/sorane-pocket`・`crates/ibis-vba-access`・`crates/ibis-vba-web`・`crates/ibis-ocr`・`crates/ibis-asr`・`crates/ibis-wgpu-viewport` へ責務分離し、オプション feature（`data-sources` / `c2pa-provenance` / `typeset`）を整備。ホットパスキャッシュ最適化、CycloneDX 1.6 SBOM/CBOM 生成、Linux AppImage の GitHub Artifact Attestations に対応。

## 対応ファイル形式と成熟度

`soraneDocs` では、編集・保存・描画忠実度・回帰テスト網羅性に応じて対応形式を 3 段階の成熟度に分類しています。

- **Production（実用・編集保存）**: 編集・ネイティブ保存または OOXML/XLSX/DOCX エクスポートと回帰テスト完備
- **Mature Preview（構造化プレビュー）**: 公開サンプルまたは合成フィクスチャによる回帰テスト付きの構造化抽出・SVG/3D 可視化・XLSX 出力・署名検証（閲覧/変換中心）
- **Basic / Experimental（基本プレビュー）**: メタデータ・テキスト・サマリ抽出中心（今後の改善計画は [format-maturity-roadmap.md](design/format-maturity-roadmap.md) を参照）

| カテゴリ | 対応形式・拡張子 | 主な機能 | 成熟度 |
| --- | --- | --- | --- |
| **基本 Office & Markdown** | `.docx`, `.xlsx`, `.pptx`, `.md`, `.markdown` (CommonMark 0.31.2, `sorane-mark` 1.1, `sorane-typeset` 1.2, Marp, Mermaid, PlantUML) | フル編集・保存・PDF/Typeset PDF/HTML/Typst/WebPub/Markdown 書き出し、`sorane-mark.toml` Lint・自動修正 | Production |
| **OpenDocument & ハングル** | `.odt`, `.ods`, `.odp`, `.hwp`, `.hwpx` | 編集・保存（`.odt` ネイティブ保存、その他は OOXML/Markdown 変換） | Production / Mature Preview |
| **固定レイアウト・電子書籍** | `.pdf`, `.xps`, `.oxps`, `.ofd`, `.epub`, `.idml` | ページ/テキスト/画像閲覧、FOI PDF 墨消し、Markdown 出力 | Mature Preview (`.pdf`) / Basic (`.idml`, `.ofd`) |
| **日本語レガシーワープロ等** | `.jtd`, `.jtt`, `.jttc` (一太郎), `.oas`, `.oa2` (OASYS), `.xdw`, `.xbd` (DocuWorks), `.jsd`, `.jst`, `.jhd`, `.jhb` (旧ジャストシステム), `.xvcd` (xfy XVCD) | 読み取り専用プレビュー、HTML/DOCX 変換（一太郎）、バインダー・旧表計算検査、XVCD XPath/XLSX/BindingSpec 移行支援 | Mature Preview (`.jtd`, `.xvcd`) / Basic (`.oas`, `.xdw`, `.jsd`/`.jhd`) |
| **その他レガシー Office** | `.wpd`, `.wp6` (WordPerfect), `.uot` (UOF), `.one` (OneNote), `.pages`, `.numbers`, `.key` (iWork), `.pub` (Publisher), `.xsn` (InfoPath), `.vsd` (旧 Visio), `.vsdx` (Visio) | `.vsdx` 編集保存、`.wpd`/`.uot` DOCX 出力、`.xsn` SVG＋XLSX 出力、その他概要プレビュー | Production (`.vsdx`) / Mature Preview (`.xsn`) / Basic (`.wpd`, `.uot`, `.one`, iWork, `.pub`, `.vsd`) |
| **電子申請・医療・行政 XML** | e-Tax/eLTAX (`.xtx`, `.xml`), e-Gov XML/ZIP (`XML+XSL+XMLDSig`, `sorane-xml` 1.2), マイナポータル特定健診 CDA / 医療費通知 (`.xml`, `.zip`), JPO ST.96/ST.36 (`.xml`), Lawtext, ICBA 建築確認 XML, HL7 FHIR Bundle / CDA / v2, DICOM (`.dcm`), UKE, DPC | 構造化 Markdown、XSLT/Typeset PDF、XML 静的監査＆CDR 無害化、XLSX 出力（特定健診/医療費）、XMLDSig/XAdES 暗号署名検証、非診断用画像埋め込み | Mature Preview (Lawtext: Production) |
| **財務・商取引・標準 XML/JSON** | XBRL / EDINET, Inline XBRL (`.xhtml`/`.htm`), TDnet ZIP, XBRL-JSON / XBRL-CSV (OIM), ISO 20022 (`pain.001`/`camt.053`/`pacs.008`), JP PINT / UBL 2.1, SDMX-ML/JSON, e-Stat XML/JSON, CALS/EC, MSPDI (`.xml`) | JP PINT ↔ XLSX 双方向、EDINET/OIM/ISO 20022/SDMX/CALS/EC → XLSX、SVG KPI/ガント図、Markdown | Production (JP PINT, EDINET) / Mature Preview (iXBRL, OIM, ISO 20022, SDMX, CALS/EC) / Basic (MSPDI) |
| **オープンデータ・学術・技術文書** | CKAN, DCAT-AP (JSON-LD / RDF/XML), Data Package, OCDS, JATS (J-STAGE / PMC), TEI P5, NDL サーチ (OAI-PMH / SRU / DC-NDL), DITA / DocBook, LaTeX (`.tex`), AsciiDoc (`.adoc`), reStructuredText (`.rst`), SFNT フォント (`.ttf`, `.otf`, `.otc`), BPMN / Draw.io (`.bpmn`, `.drawio`, `.dio`) | データセット/論文/図面 Markdown サマリ、フォント見本 SVG・図表プレビュー | Mature Preview (DCAT/CKAN/OCDS/JATS/TEI/NDL/BPMN/Draw.io/フォント) / Basic (DITA/DocBook) |
| **防災・公共交通** | 気象庁防災情報 XML, L-Alert / 公共情報コモンズ (`EDXLDistribution`), GTFS (`.zip`), GTFS-RT (`.pb`), NeTEx XML | 警報・フィード Markdown サマリ、路線・停留所テーブル | Mature Preview |
| **地理空間・クラウドネイティブ GIS** | 法務省 登記所備付地図 XML/ZIP, SIMA (`.sim`), FlatGeobuf (`.fgb`), GeoParquet (`.parquet`), PMTiles (`.pmtiles`), 3D Tiles (`tileset.json`/`.b3dm`), CityGML/PLATEAU, 基盤地図情報 GML/DEM, 国土数値情報 (GeoJSON ZIP / JPGIS), J-LandXML, GeoJSON, Shapefile, KML/KMZ, GPX, GeoTIFF, GeoPackage (`.gpkg`), LAS/LAZ | 2D SVG 地図・範囲プレビュー、3D WebGPU ビューポート（PLATEAU/IFC/B3DM）、GeoPackage XLSX＋Web/Desktop パリティ、GeoParquet メタデータ | Mature Preview (2D GIS/地図XML/SIMA/FGB/PMTiles/GeoPackage/3D Tiles 範囲) / Basic (LAS/LAZ) |
| **CAD・BIM** | `.dxf`, `.sfc`, `.p21`, `.sfz`, `.p2z` (SXF), `.jww` (Jw_cad), `.ifc`, `.glb`, `.obj`, `.stl` | 2D SVG 投影（JWW 点・寸法線対応）、3D ビューポート（IFC/GLB/OBJ/STL）、部材検査 | Mature Preview (DXF/SXF/IFC/JWW) |
| **表計算・DB・PIM・書庫・セキュリティ** | `.csv`, `.tsv`, `.parquet`, `.arrow`, `.avro`, `.sqlite`, `.mdb`/`.accdb`/`.mde`/`.accde`/`.mdbx`, `.edb`/`.sdb`, `.ost`/`.pst`, `.dbf`, `.h5`/`.hdf5`, `.npy`/`.npz`/`.safetensors`, `.eml`/`.msg`/`.mbox`, `.ics`/`.vcf`, `.zip`/`.7z`/`.lzh`, CycloneDX SBOM/CBOM, SPDX 2.3/3.0, CSAF 2.0, OpenVEX, SARIF, OSV, PKI/C2PA/VC | 横断 SQL（Turso）、XLSX/SQLite/MDBX 書き出し、Access フォーム/マクロ/VBA サンドボックス実行（WASM＆デスクトップ VBE/DLL）、Mermaid ER 図、PQC 移行台帳、電子署名/C2PA 検証、メール/書庫一覧 | Production (CSV/Parquet/SQLite/SBOM/SPDX) / Mature Preview (Access/MDBX/PKI/VC/PIM/Email/Archive) / Basic (`.edb`, `.ost`/`.pst`, `.h5`) |

## 現時点での upstream との差異・運用方針

upstream `main` とのコミット・機能単位の対比は [docs/fork-feature-differences.md](fork-feature-differences.md) に、クレート構成や配線チェックリストは [docs/developer-guide-ja.md](developer-guide-ja.md) にまとめています。

上記の先行実装・提案中の機能に加え、`soraneDocs` では安全性と共存のため次の点でも upstream と差別化しています：
- **独自ブランディング**：`ibisOffice` と共存できるよう、独自の `soraneDocs` ブランドおよびアプリ識別子を使用。
- **更新・関連付けの分離**：upstream 側のリリースフィード参照や既定アプリ登録を上書きしないよう、自動更新チェックと Windows の「プログラムから開く」自動登録は無効化。

## ビルドと開発

```bash
git clone --recurse-submodules https://github.com/sorane-dev/docs.git
cd docs
cargo build --release
```

- **Web 版**：`scripts/build-web.sh --release`（WebAssembly + WebGPU + Spot + MDBX 資産を `www/` に生成）
- **デスクトップ版**：`scripts/bundle-macos.sh --release` / `scripts/bundle-linux.sh --release` / Windows は `cargo build --release -p ibis-office-app`
- **開発者ガイド・ブランチ運用**：クレート構成・配線チェックリストは [docs/developer-guide-ja.md](developer-guide-ja.md)、テスト・CI 検証・配信手順は [docs/fork-workflow.md](fork-workflow.md) をご覧ください。

## ライセンスと帰属表示

- **Powered by [ibisOffice](https://github.com/ibisjp/ibis-office)**（[TRADEMARK.md](TRADEMARK.md) に準拠）
- ライセンスは **AGPL-3.0-only** です（[LICENSE](../LICENSE)）。
- ibisOffice 本体の著作権は株式会社アイビス（ibis inc.）に帰属します。サードパーティライセンス表記は [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) をご覧ください。
