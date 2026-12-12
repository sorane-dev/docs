# e-Gov 電子申請 API v2 統合アーキテクチャ設計書

## 1. 背景と目的

soraneDocs（`ibisjp/ibis-office` フォーク）は、すでに JPKI（マイナンバーカード）署名、XML-DSig 検証・検査、e-Gov 様式 SVG プレビュー、および提出前プリフライトチェックを備えている。本設計書は、e-Gov 電子申請 API v2（社会保険・雇用保険・労働保険適用徴収・労働基準・健康保険組合・電子送達等）を **upstream との差分を最小限に抑えつつ** 段階的かつエンドツーエンドで統合するためのアーキテクチャを定義する。

### 設計原則

1. **Upstream 境界の厳格な分離**: 新規の申請パッケージ生成・署名・API クライアント・スケルトンフォーム処理はすべて独立クレート `crates/sorane-egov-filing` に隔離し、`ibis-office-shell` や `ibis-formats` のコアロジックへの侵襲を避ける。
2. **Sans-I/O 設計**: HTTP I/O は `crates/sorane-http` の `SyncHttpTransport` トレイトに抽象化し、ネイティブ（`ureq`）・WASM（Cloudflare Worker プロキシ経由の `fetch`）・モックテストで同一のビジネスロジックを共有する。
3. **Pure-Rust クロスプラットフォーム署名**: Windows 専用かつ .NET Framework 依存の公式 `SignatureLibrary.dll` を置き換え、Exclusive/Inclusive XML Canonicalization（C14N）+ SHA-256 + `XmlSigner` トレイトによる署名抽象化（JPKI カード・PKCS#11・ソフトウェア鍵対応）を採用する。
4. **既存資産との接続**:
   - 署名検証: `ibis_ooxml::signature::verify_standalone_xml_signatures`
   - ZIP 生成: `ibis_ooxml::zip::Writer`
   - プリフライト・プレビュー: `ibis_formats::egov_preflight` / `ibis_formats::egov`
   - 資格情報（VC）連携: フォーム入力値マップ（`BTreeMap<String, String>`）を介した宣言的バインディング

---

## 2. 3 層アーキテクチャ

```
+-------------------------------------------------------------------+
|  UI / MCP / CLI (将来接続層: ibis-office-shell / sorane-card)     |
+-------------------------------------------------------------------+
        |                       |                       |
        v                       v                       v
+-----------------+   +-------------------+   +---------------------+
| Layer 3:        |   | Layer 2:          |   | Layer 1:            |
| Skeleton Form   |-->| Sans-I/O API v2   |<--| Package & XML-DSig  |
| DynamicFormSchema|  | Client            |   | DataRoot + ZIP      |
+-----------------+   +-------------------+   +---------------------+
                                |
                                v
                      +-------------------+
                      | sorane-http       |
                      | SyncHttpTransport |
                      +-------------------+
                       /                 \
                      v                   v
            [Native: ureq]      [WASM: Worker Proxy]
                                (worker/egov-shinsei.ts)
```

---

## 3. Layer 1: 申請パッケージ生成 & Pure-Rust XML-DSig

### 3.1 構成管理情報（`DataRoot`）XML

e-Gov 電子申請のパッケージは `DataRoot` をルート要素とし、2 つの署名形式をサポートする。

- **標準形式（`Standard`）**: 申請書 XML・添付書類メタデータを含む単一の構成管理情報 XML 全体に対して Enveloped XML-DSig 署名を付与する。
- **個別ファイル署名形式（`IndividualFile`）**: 各様式・添付書類ごとの構成情報ブロックに個別の Enveloped XML-DSig 署名を付与する。

`PackageManifest` は手続き ID、手続名、申請書本体ファイル名、添付ファイル一覧（MIME / 説明）、提出先情報等を保持し、正規化された UTF-8 XML として出力する。

### 3.2 ZIP パッケージングと仕様制約

e-Gov 電子申請 API v2 の提出 ZIP 仕様に基づき、`PackageLimits` で以下を事前検証・強制する。

- ZIP 総サイズ上限: **100 MiB**（`104_857_600` bytes）
- エントリファイル名 + `.zip` 長上限: **256 bytes**
- サブディレクトリ数上限: **999 フォルダ**
- パストラバーサル（`..` や先頭 `/`）の拒否

ZIP 書き込みにはワークスペース既存の `ibis_ooxml::zip::Writer` を使用し、追加の ZIP 依存クレートを増やさない。

### 3.3 Pure-Rust XML-DSig 署名（`XmlSigner`）

公式 `SignatureLibrary.dll` の代替として、`xmldsig_sign.rs` で以下の標準 Enveloped XML-DSig（RSA-SHA256 / Enveloped + C14N）を生成する。

1. 署名対象要素（例: `<DataRoot>`）を XML Canonicalization 1.0（`ua-cryptography-xml-c14n`）で正規化し、SHA-256 ダイジェスト（`DigestValue`）を算出。
2. `<SignedInfo>` 要素（`CanonicalizationMethod`: `http://www.w3.org/TR/2001/REC-xml-c14n-20010315`、`SignatureMethod`: `http://www.w3.org/2001/04/xmldsig-more#rsa-sha256`、`Transforms`: `enveloped-signature` + `c14n`、`DigestMethod`: `http://www.w3.org/2001/04/xmlenc#sha256`）を構築して C14N 正規化。
3. `XmlSigner` トレイト（`sign_rsa_sha256(&self, signed_info_c14n: &[u8]) -> Result<Vec<u8>, FilingError>` および `certificate_der(&self) -> &[u8]`）を呼び出し、`<SignatureValue>` と `<X509Data><X509Certificate>` を構築。
4. 署名対象ルート要素の閉じタグ直前に `<Signature xmlns="http://www.w3.org/2000/09/xmldsig#">...</Signature>` を挿入。
5. `ibis_ooxml::signature::verify_standalone_xml_signatures` によるラウンドトリップ検証で署名妥当性を保証する。

---

## 4. Layer 2: Sans-I/O e-Gov 電子申請 API v2 クライアント

### 4.1 認証フロー（OAuth 2.0 / OIDC + PKCE）

`EgovAuthConfig` と `build_authorize_url` / `exchange_authorization_code` / `refresh_access_token` により、認可コードフロー（PKCE S256 対応）を実装する。

- 認可エンドポイント: `authorize_url`（`response_type=code`, `client_id`, `redirect_uri`, `scope`, `state`, `code_challenge`, `code_challenge_method=S256`）
- トークンエンドポイント: `application/x-www-form-urlencoded` による `authorization_code` 交換および `refresh_token` 更新

### 4.2 REST API エンドポイント

`EgovFilingClient<T: SyncHttpTransport>` は `sorane_http::SyncHttpTransport` を介して以下のエンドポイントを提供する。

| 機能 | メソッド / パス（ベース URL 相対） | 用途 |
| :--- | :--- | :--- |
| 手続検索・一覧 | `GET /shinsei/v2/procedures` | 対象手続の検索・手続 ID 取得 |
| スケルトン XML 取得 | `GET /shinsei/v2/procedures/{proc_id}/skeleton` | 空白申請様式 XML の取得 |
| プレフィルデータ取得 | `GET /shinsei/v2/prefill` | 事業所・個人基礎情報の事前取得 |
| 一括申請提出 | `POST /shinsei/v2/applications` | `multipart/form-data` による ZIP 提出 |
| 申請状況照会 | `GET /shinsei/v2/applications/{arrive_id}` | 到達番号ごとの審査ステータス確認 |
| 補正通知取得 | `GET /shinsei/v2/applications/{arrive_id}/corrections` | 補正内容・期限・対象書類の取得 |
| 公文書ダウンロード | `GET /shinsei/v2/applications/{arrive_id}/official-documents` | 交付された公文書 ZIP の取得 |
| 電子送達一覧 | `GET /shinsei/v2/deliveries` | 電子送達通知の一覧取得 |
| 電子送達取得 | `GET /shinsei/v2/deliveries/{delivery_id}/download` | 送達文書 ZIP のダウンロード |

### 4.3 Cloudflare Worker プロキシ設計（`worker/egov-shinsei.ts`）

ブラウザ（WASM）版 `docs.sorane.dev` からの直接 API 呼び出しは CORS 制限および `client_secret` 保護の制約を受けるため、デプロイ時には Cloudflare Worker 上にプロキシエンドポイント（例: `/api/egov-shinsei/*`）を配置する設計とする。

- `POST /api/egov-shinsei/token`: ブラウザから受け取った `code` + `code_verifier` に Worker 環境変数（`EGOV_CLIENT_ID` / `EGOV_CLIENT_SECRET`）を付与して e-Gov トークンエンドポイントへ中継。
- `/api/egov-shinsei/v2/*`: `Authorization: Bearer ...` ヘッダを保持したまま `https://api.e-gov.go.jp/...` へリバースプロキシし、許可されたメソッド・パスのみを通過させる。
- クライアント側の `EgovApiConfig::base_url` を差し替えるだけで、ネイティブ直結と Worker プロキシ経由を透過的に切り替えられる。

---

## 5. Layer 3: スケルトン XML 動的フォーム IR（`DynamicFormSchema`）

100 手続き以上の多様な e-Gov XML スキーマを個別ハードコードせず扱うため、空白のスケルトン XML から動的にフォーム構造を抽出し、入力値を再注入する中間表現 `DynamicFormSchema` を導入する。

### 5.1 フィールド抽出（`DynamicFormSchema::from_skeleton_xml`）

- `roxmltree` でスケルトン XML を走査し、リーフ要素（子要素を持たない要素）および編集可能な属性を候補ノードとして抽出する。
- 各ノードに対して一意な XPath 風パス（例: `/申告書/申請者/氏名` や `/申告書/明細[2]/金額`）を生成する。
- 要素名・親要素名・`label` / `name` / `type` / `required` 等の属性や既存テキスト値から `FieldType`（`Text`, `Number`, `Date`, `Code`, `Boolean`）と表示ラベルを推定する。
- `Signature` 要素配下や固定ヘッダ属性（`xmlns` 等）は編集対象から自動除外する。

### 5.2 値注入・XML 再構築・シンタックスギャップ吸収（`fill_skeleton_xml` / `mapping.rs` / `xsd.rs`）

- ユーザー入力値または VC（Verifiable Credentials）からマッピングされた `BTreeMap<String, String>`（キー: XPath、値: 文字列）を受け取る。
- スケルトン XML の元の構造・名前空間・属性・未変更要素・コメント・整形を保ったまま、一致するパスに XML エスケープ済みテキスト値を注入して完成 XML を生成する。
- 以下の実務上のシンタックスギャップを `sorane-egov-filing` 内で吸収する。
  - **分割/結合クレーム**: `family_name` + `given_name` → `氏名`、`address.region` + `locality` + `street_address` → `住所`、および記入済みフォームからの VC クレーム逆抽出（双方向マッピング）。
  - **和暦分割・全角正規化**: ISO 日付（`YYYY-MM-DD`）から `<元号>`（令和=`5`/平成=`4`/昭和=`3`）・`<年>`・`<月>`・`<日>` への自動分解（`iso_to_wareki`）と、`CharWidth::FullWidth` 制約に対する自動全角化（`to_full_width`）。
  - **繰り返し行の動的複製**: テンプレート 1 行のみのスケルトンに対し、`[2]` 以降の XPath が指定された場合は要素を自動クローンして値を注入。
  - **XSD オーバーレイ & バリデーション**: `xsd.rs` により W3C XML Schema（`.xsd`）から `xs:enumeration`・`xs:maxLength`・`xs:pattern`・`minOccurs="1"` を抽出し、`validate_values` で項目単位の検証を実施。
  - **代表手続カタログ**: `catalog.rs` に雇用保険・社会保険・36協定届の標準プロファイルを内蔵。

---

## 6. Upstream との分離方針とロードマップ

- **新規コードの配置**: `crates/sorane-egov-filing` にコアロジックを集約し、既存クレート（`ibis-formats` / `ibis-ooxml`）のコアには手を加えない。
- **実装済みの UI / CLI / Worker / Assistant 接続**:
  1. `sorane-card` CLI（`crates/ibis-office-shell/src/egov_filing_cli.rs`）への JPKI `JpkiXmlSigner` アダプタ追加と `egov-pack` / `egov-submit` / `egov-status` サブコマンド化
  2. `ibis-doc-service` MCP ツール（`crates/ibis-doc-service/src/tools_security/egov_filing.rs`）の `app_extract_egov_skeleton_schema` / `app_fill_egov_skeleton_xml` / `app_build_egov_package` 追加（XSD・`vc_claims`・バリデーション対応）
  3. AI アシスタントツール（`crates/ibis-office-shell/src/egov_form_assistant.rs`・`ai_tools.rs`・`ai_assistant.rs`）の `egov_inspect_form` / `egov_fill_form` 追加（Desktop / WASM 両対応）
  4. `worker/egov-shinsei.ts`（`worker/index.ts`・`wrangler.jsonc`）の Cloudflare Worker プロキシ追加

---

## 7. 他府省・自治体・専門分野向け提出パッケージ拡張

`sorane-egov-filing` 内の共通プリフライト基盤（[`preflight.rs`](../../crates/sorane-egov-filing/src/preflight.rs): PDF 埋め込みフォント・しおり検査、実ヘッダ判定、SHA-256 算出、ZIP パストラバーサル防止）を土台に、以下の専門分野パッケージャ・検証器を統合している。

| 分野 | モジュール | 生成物・検証内容 | AI Assistant ツール |
| :--- | :--- | :--- | :--- |
| 特許庁（JPO） | `jpo.rs` | Markdown → ST.96 互換 XML・インターネット出願ソフト用 HTML、段落番号・請求項・図面拡張子チェック | `jpo_build_patent` |
| 国交省・自治体（CALS/EC） | `cals.rs` | `INDEX_C.XML` / `DRAWING.XML` / `PHOTO.XML` 生成、半角英数字ファイル名検査、納品 ZIP 構築 | `cals_build_delivery` |
| 厚労省・PMDA（薬事） | `pmda.rs` | FD 申請 XML（`J11` 等）生成、eCTD Module 1〜5 PDF プリフライト、`index.xml` / `jp-regional.xml`・ZIP 構築 | `pmda_build_filing` |
| 法務局（登記） | `moj.rs` | 商業・不動産登記申請書 XML 生成、定款・議事録 PDF プリフライト（SHA-256 目録）、提出 ZIP 構築 | `moj_build_registration` |
