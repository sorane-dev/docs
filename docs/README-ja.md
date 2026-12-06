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

## ibisOffice 0.8.10 から取り込んだ機能

- **文書・フォーム** — DocuWorks（`.xdw`）と一太郎（`.jtd`）の読み取り専用表示。PDF・XPS・OFD の図付き Markdown／プレーンテキスト出力。e-Gov 法令 XML と Lawtext による新旧対照表・法案五点セット。タグ付き DOCX フォームへのレコード・CSV 差し込み。
- **表計算** — CSV・JSON・JSON Lines・Parquet・Arrow IPC・Avro・SQLite を外部データソースとして利用。Power Query M の一部を実行できるクエリエディタと、名簿突合用の `IBIS.FIELDMATCH`・`IBIS.RECORDMATCH` 関数。
- **MCP** — スタイル、表、コメント、変更履歴、グラフ、図形、アニメーションなどを編集する約70個の追加ツール。リビジョンを確認する編集と、Secure MCP Tunnel 経由で ChatGPT から利用できるローカル Streamable HTTP。 [MCP 接続ガイド](mcp-ja.md)
- **編集・発表** — Word の縦書き・脚注・グリッド・表、Excel の行列アウトライン、PowerPoint の画面切り替え・アニメーションの互換性を改善。狭い画面向けのタッチ操作と、ブラウザーでの PDF 出力・印刷に対応。

全変更と Windows ARM64 を含む upstream の配布物は [ibisOffice 0.8.10 のリリースノート](https://github.com/ibisjp/ibis-office/releases/tag/v0.8.10) をご覧ください。

## 主な寄与と開発領域

デスクトップ版と Web 版で OOXML（`.docx`・`.xlsx`・`.pptx`）を編集できます。対応する OpenDocument ファイル（`.odt`・`.ods`・`.odp`）は開いて対応する OOXML 形式に保存できます。以下の閲覧・変換機能は形式ごとに対応範囲が異なります。

### 1. モバイル移植（iOS / Android）・Pocket 版・クロスプラットフォーム GPUI
- **iOS / Android ネイティブ移植** *（提案中: [#247](https://github.com/ibisjp/ibis-office/issues/247)）*：GPUI + `gpui-pre-wgpu` スタックを Android（`crates/gpui-android`）および iOS（`crates/gpui-ios`）へ移植し、モバイル向けスタートビュー、タッチ操作・サーフェス復帰対応、Google Play 内部トラックへの自動 AAB 配信、Android・iPhone・iPad・macOS のストア向け画面自動撮影 CI を整備（[store-beta-ja.md](store-beta-ja.md)）。
- **Sorane Pocket（`crates/sorane-pocket`）** *（Fork）*：M5Stack Cardputer Zero 等の小型／組み込み Linux 端末向け Slint UI（320×170）軽量版（[cardputer-zero.md](cardputer-zero.md)）。
- **プラットフォーム修正** *（採用済み: [#256](https://github.com/ibisjp/ibis-office/issues/256), [#147](https://github.com/ibisjp/ibis-office/issues/147)）*：Android でファイル選択画面から戻る際のクラッシュ修正、Ubuntu AppImage のドックアイコン表示修正。

### 2. Markdown・Mermaid・PlantUML・Marp / ナレッジワークスペース & Binding IR
- **Markdown & Mermaid 基盤** *（採用済み: [#226](https://github.com/ibisjp/ibis-office/issues/226)）*：Markdown ネイティブ往復変換、クリップボード/CLI 対応、pure-Rust によるオフライン Mermaid 描画。
- **CommonMark 互換強化・Marp スライド・双方向同期** *（提案中: [#286](https://github.com/ibisjp/ibis-office/issues/286) / Fork）*：CommonMark 0.31.2 全 652 例での検証に基づく往復互換性改善、ブロック単位の `SourceMap` による WYSIWYG 外科的書き戻し、双方向カーソル／スクロール同期、および Marp Markdown スライド作成に対応。
- **PlantUML 統合** — ibisOffice 0.8.10 は PlantUML コードブロックをオフラインで描画します。描画には Mermaid と資産・IR を共有する pure-Rust SVG レンダラーを使います（シーケンス・クラス・ステート・ユースケース・オブジェクト/マップ・タイミング・アクティビティ・コンポーネント等の UML 全般、Mindmap/WBS/Gantt、C4/JSON/YAML/EBNF/nwdiag/chronology、軽量テーマ・Creole 書式）。 [PlantUML の対応範囲](plantuml-sequence-conversion.md)
- **Obsidian 風 `SoraneWorkspace` & 統一 Binding IR** *（提案中: [#283](https://github.com/ibisjp/ibis-office/issues/283) / Fork）*：ペイン分割、タブ固定・履歴、セッション永続化、コマンドパレット、デイリーノート、Wiki リンク、OKF v0.3 知識項目、タグブラウザ、Outgoing Links、Local Graph、アウトライン、Office インスペクタ、Git ドックを備えたデスクトップシェル（`crates/sorane-workspace`）。さらに **統一 Binding IR**（`crates/ibis-formats/src/binding_ir/`）により Vault 抽出ソースと Form Assist を XLSX・XML・PDF AcroForm・DOCX 間で連携（[binding-ir-architecture.md](design/binding-ir-architecture.md)）。

### 3. ドキュメント・CAD/BIM/GIS・レガシー形式の拡張
- **PDF・XPS/OpenXPS・OFD** — 固定レイアウトでの閲覧と、図付き Markdown またはプレーンテキストへの変換。 [PDF 署名検査](signature-inspection.md)
- **一太郎・OASYS** — 一太郎（`.jtd`・`.jtt`・`.jttc`）の読み取り専用プレビューと HTML 出力・編集用 DOCX への変換。再現範囲は文書によって異なります。OASYS はファイルのシグネチャで判別するオンライン文書と、OASYS/Win（`.oas`・`.oa2`）をプレビューできます。 [一太郎プレビューと変換の範囲](jtd-preview.md)
- **Microsoft Visio（`.vsdx`）** *（提案中: [#292](https://github.com/ibisjp/ibis-office/issues/292)）*：閲覧・新規作成・編集、ステンシルパレット、フローチャート図形、スナップハイライト、Web/Wasm 版対応。
- **Unified Office Format（UOF / `.uot`）& WordPerfect（`.wpd`）** *（Fork）*：UOT 文書・埋め込み画像のネイティブ読み込み、および WordPerfect 6 系（`.wpd`・`.wp6`）の本文・表・WPG 2 図形（ベクタ・ビットマップ・グラデーション・複合パス）の読み込みと編集可能な DOCX への別名保存（[WordPerfect の対応範囲と制限](fork-feature-differences.md#wordperfect-の互換性)）。
- **DocuWorks・Hancom** — DocuWorks 文書（`.xdw`）を読み取り専用で表示し、soraneDocs ではバインダー（`.xbd`）も閲覧できます。HWP 5.0・HWPX は編集可能な文書として開き、DOCX で保存できます。 [Hancom の取り込み提案](https://github.com/ibisjp/ibis-office/issues/288)
- **CAD・BIM・GIS・GeoTIFF** — DXF、SXF（`.sfc`・`.p21` 図面と `.sfz`・`.p2z` アーカイブ）、JWW、IFC、CityGML、J-LandXML（地形 TIN・線形・測点・縦横断概要）、基盤地図情報 GML（単体・ZIP）、GeoTIFF、GeoJSON、Shapefile/DBF、KML/KMZ、GPX、GTFS のプレビューと構造化／Markdown 抽出。
- **測量点群・GeoPackage・HDF5** — LAS/LAZ の平面図と点数・標高範囲・分類別の集計、デスクトップでの GeoPackage のレイヤー一覧とベクタープレビュー、HDF5（`.h5`・`.hdf5`・`.he5`）のグループ・データセット形状・型・観測属性の閲覧。 [GeoPackage・HDF5 の対応範囲](fork-feature-differences.md#geopackage-の閲覧)
- **EPUB 3・IDML・Access・制作素材画像・構造化データ** *（Fork）*：EPUB 3・Adobe InDesign IDML のネイティブ読み込み、Access（`.mdb`・`.accdb`・`.mde`・`.accde`）、HEIC・DPX・Cineon・OpenEXR・JPEG 2000 プレビュー（[production-image-preview-ja.md](production-image-preview-ja.md)）、および Parquet・Arrow IPC・JSONL（ShareGPT 等の AI データセット検査含む）・YAML・TOML・Jupyter・RDF の構造化プレビュー。
- **3D プレビュー** — Web で PLATEAU CityGML（LOD1/2）、単体 B3DM、ローカルの IFC・GLB・OBJ・STL を閲覧。IFC の部材選択、GlobalId・属性の表示、選択情報付き PNG 出力に対応。ローカル IFC は Web ワークスペースのタブでも開けます。Android・iOS では対応する IFC の押し出し形状を全画面で回転・拡大できます。
- **XML・構造化データ** — XML の内容を判別し、XBRL、Microsoft Project XML（MSPDI）、CALS/EC などを専用ビューで表示。XBRL インスタンスの数値を編集用ブックに取り込んで XLSX として保存できます。デスクトップでは外部表示定義を使った XML 閲覧と、対応するスキーマによる JSON・JSON Lines の検査が可能です。 [構造化データのプレビュー](structured-data-preview.md)
- **OOXML / ODF 互換強化** *（採用済み: [#190](https://github.com/ibisjp/ibis-office/issues/190), [#221](https://github.com/ibisjp/ibis-office/issues/221)）*：Office 2007 Standard 暗号化復号、DOCX 段落 ID（`w14:paraId`）の編集・保存時保持、ODF の入れ子領域・繰り返し列・非表示行列読み込み拡張。

### 4. BI・データ分析・EDINET・CBOM 移行管理
- **形式をまたぐ SQL と表の更新** — CSV・Parquet・Arrow IPC・JSON Lines・Avro・SQLite を結合してクエリできます。フォークでは名前付き Excel テーブルへの書き出し、バインド先への再取り込み、スキーマ変更検知、品質チェック、文字コードを考慮した CSV 保存を拡張しています。 [外部データソースの issue](https://github.com/ibisjp/ibis-office/issues/263)
- **データ分析・モデリング・EDINET 連携** — ピボットテーブルの集計フィールド・集計アイテム・ドリルダウン、コホート分析、統計分析、予測シート、ソルバー、クイック分析、プレフィルに加え、EDINET 財務データからのポータブル Markdown レポート／スライド生成と Assistant プレビューに対応。
- **機械可読性チェック・名簿突合** — デジタル庁の Harunobu ルールに基づき、結合セルや数値文字列などを検査します。フォークでは名簿突合を拡張し、外部辞書を用いた法人名・氏名・異体字・電話番号・ABR 住所の照合にも対応します。 [機械可読性チェック](machine-readability.md)
- **セキュリティ／PQC 移行コンプライアンス分析（SBOM / CBOM）** *（提案中: [#279](https://github.com/ibisjp/ibis-office/issues/279), [#280](https://github.com/ibisjp/ibis-office/issues/280) / Fork）*：CycloneDX 1.6 SBOM/CBOM および OSV-Scanner 脆弱性結果の表計算レビューに加え、NIST IR 8547 / CNSA 2.0 / CRYPTREC 基準の PQC 移行リスク分類・HNDL 優先度判定、版間引き継ぎ対応の移行レビュー台帳（`--export cbom-migration`）、実物 PKI からの CBOM ドラフト生成＆申告 CBOM 乖離チェック、複数ビルド横断の SQLite 暗号資産検索を搭載。

### 5. AI アシスタント & MCP サーバー拡張
- **AI アシスタントサイドバー** — DOCX・XLSX・PPTX の編集支援と変更提案。デスクトップ版では OpenAI 互換 API、Web 版では Google ログインによる Gemini を利用でき、外部の読み取り専用 MCP ツール接続、編集前後のヘッドレス文書／スライドレイアウト検査、Web 版・Android 版の Gemini Live 音声操作に対応します。
- **フォークの MCP 拡張** — データセットのクエリ、構造化プレフィル、CAD/BIM/GIS・レガシー形式の抽出、建築確認、学籍文書検証、資格情報向けのツールと、起動中のデスクトップ Assistant への接続を提供します。 [MCP 接続・ツール一覧](mcp-ja.md)
- **MCP による文書処理** — PDF のページ操作とテキストの墨消し、文書の新旧比較、提出前検査・サニタイズ、DOCX 差し込み印刷、XLSX／CSV の一括集計、メール・アーカイブ展開、VBA 静的解析。 [文書処理ツール](mcp-ja.md)

### 6. 日本語組版・行政・法令・医療・PKI / トラスト
- **日本語組版・フォント描画** *（採用済み: [#158](https://github.com/ibisjp/ibis-office/issues/158), [#160](https://github.com/ibisjp/ibis-office/issues/160), [#193](https://github.com/ibisjp/ibis-office/issues/193), [#222](https://github.com/ibisjp/ibis-office/issues/222), [#230](https://github.com/ibisjp/ibis-office/issues/230), [#248](https://github.com/ibisjp/ibis-office/issues/248), [#251](https://github.com/ibisjp/ibis-office/issues/251)）*：行政事務標準文字と異体字シーケンス（IVS）対応および macOS 字形欠落修正、非 Windows 環境での「ＭＳ 明朝」代替ルール修正、和文記号/仮名文字送り・GPOS オフセット改善、縦書き傍線位置・表セル文字方向/縦結合・両端揃え箇条書き修正。
- **法令・医療・構造化フォーム** — e-Gov 法令 XML／Lawtext の変換と新旧対照表・法案五点セット、タグ付き DOCX フォームへの差し込み、DPC データの表への取り込み、匿名化した非診断用 DICOM 画像の挿入。フォークでは UKE・FHIR・CDA・HL7 v2 のプレビューにも対応します。 [法案五点セット](lawtext-five-set-ja.md)
- **建築確認申請ワークフロー（国交省・ICBA XML・IFC）** *（Fork: [#326](https://github.com/sorane-dev/docs/issues/326)〜[#330](https://github.com/sorane-dev/docs/issues/330)）*：共通物件データ検証と確認申請書 DOCX／建築工事届・省エネ仕様表 XLSX 差し込み（既存セルと書式を保持）、ICBA 確認申請 XML 双方向変換・補正差分比較、IFC メタデータ抽出（[building-confirmation-forms-ja.md](building-confirmation-forms-ja.md), [building-confirmation-archive-ja.md](building-confirmation-archive-ja.md), [building-icba-xml-ja.md](building-icba-xml-ja.md), [building-cad-bim-roadmap-ja.md](building-cad-bim-roadmap-ja.md)）。
- **オフライン PKI・PQC・サプライチェーン来歴インスペクタ** *（Fork）*：PDF 分離 CMS 署名（RSA・ECDSA・ML-DSA-87）の検査に加え、PQC / Hybrid / Catalyst OID・量子耐性属性・CT SCT 拡張の可視化、CAdES / PDF CMS・RFC 3161 タイムスタンプの長期署名危殆化タイムライン＆Mermaid 図、IETF PLANTS マークル木証明書（MTC）の包含パス可視化、Sigstore Bundle・GitHub Artifact Attestations（`.intoto.jsonl`）・in-toto SLSA 来歴インスペクタ、JWK/JWKS（秘密鍵秘匿）・OpenSSH 公開鍵／証明書のオフライン検査に対応。 [署名検査と証明書の信頼性に関する範囲](signature-inspection.md#pdf-detached-cms-signatures)
- **デジタル資格情報・IC カード・Spot** *（提案中: [#232](https://github.com/ibisjp/ibis-office/issues/232) / Fork）*：画像 C2PA 検証、SD-JWT・mDOC・OID4VP 連携、`sorane-card` / `--card` によるネイティブ IC カード（マイナンバー・運転免許証・パスポート）読み取り＆資格情報発行（[mynumber-identity-vc.md](mynumber-identity-vc.md)）。**Spot Relay** はフォーム回答と名簿出力を扱います。暗号化文書配信は [soraneSend](https://github.com/sorane-dev/send) で開発しています。[Spot・Docs との連携案](design/soranesend-integration.md)

### 7. Web（Wasm/WebGPU）・PWA・認証・高速化・サプライチェーン
- **Web 配信・タッチ操作** *（採用済み: [#152](https://github.com/ibisjp/ibis-office/issues/152), [#157](https://github.com/ibisjp/ibis-office/issues/157), [#207](https://github.com/ibisjp/ibis-office/issues/207), [#212](https://github.com/ibisjp/ibis-office/issues/212)）*：CDN サイズ制限対応の Wasm 分割配信、フォント字形のオンデマンド取得、二本指ピンチズーム、タッチ入力時パニック修正。
- **PWA・Vault・Passkey・HTML 出力** — Web 版はインストール可能で、オフラインでローカルファイルを扱えます。GitHub App Vault 連携、Google Drive 保存、macOS Passkey Associated Domains、静的日本語フォントチャンク、構造化 HTML 出力にも対応します。 [ブラウザーでの HTML 出力](browser-html-export.md)
- **高速化・ビルド来歴** *（提案中: [#285](https://github.com/ibisjp/ibis-office/issues/285), [#299](https://github.com/ibisjp/ibis-office/issues/299), [#300](https://github.com/ibisjp/ibis-office/issues/300)）*：GPUI 描画・設定・メニューバー・DOCX/XLSX ジオメトリのホットパスキャッシュ最適化、CycloneDX 1.6 SBOM/CBOM 生成と Linux AppImage の GitHub Artifact Attestations（署名付き来歴）。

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
