# soraneDocs 情報漏洩対策・高エントロピー暗号化・鍵受け渡し設計

## 1. 背景と脅威モデル（Office IRM との違い）

Microsoft Purview Information Protection / Office IRM は、OS・クライアント・クラウド IdP（Entra ID）を閉域的に結合することで「復号後の印刷禁止・画面キャプチャ抑止・閲覧期限失効」を強制する。一方、オープンソースのデスクトップ／Web オフィススイートである `soraneDocs` において、信頼できない端末上の復号済みメモリや画面撮影をソフトウェアのみで完全封止する DRM 型 IRM を再実装することは現実的ではない。

代わりに、実運用で情報漏洩リスクを最も大きく低減できる **4 つの多層防御（Defense in Depth）** を `soraneDocs` 側で実装し、配送・鍵交換・受領証明は独立リポジトリ [sorane-dev/send](https://github.com/sorane-dev/send) と役割分担する。

| 防御層 | 対象となる脅威 | `soraneDocs` での対策 |
| --- | --- | --- |
| **第 1 層: 高エントロピー暗号化と保護の引き継ぎ** | 弱いパスワードのオフライン総当たり、PDF 書き出し時の暗号化剥がれ、一時ファイルの平文残留 | CSPRNG 高エントロピーパスワード自動生成（既定 >= 128 bit）、強度・エントロピー診断、PDF ISO 32000-2 R=6 (AES-256 / AESV3) 新規暗号化、保護付き PDF 自動暗号化と一時ディレクトリ掃除 |
| **第 2 層: 機密ラベル検出と AI DLP ガード** | 社外秘・パスワード保護文書の意図しない外部 AI 送信 | Microsoft Purview (`MSIP_Label_*`)・カスタムプロパティ・Markdown frontmatter・PDF メタデータの機密ラベル検出、保護済み／Confidential／Restricted 文書の外部 AI 送信を既定ブロック（InfoBar で文書単位の明示解除可） |
| **第 3 層: 動的フォレンジック透かしと配布パッケージ** | 復号後の再配布・流出元特定不能、隠れデータ（ピボットキャッシュ・埋め込みオブジェクト・PDF 添付／メタデータ）のうっかり混入 | PDF／DOCX への宛先別動的フォレンジック透かし、サニタイズ盲点検査（`pivot_cache_parts` / `embedded_parts` / `PdfRiskReport`）、宛先別一括配布生成（パスワード非含有の監査マニフェストと帯域外シークレットの厳格分離） |
| **第 4 層: `soraneSend` 鍵受け渡し統合** | PPAP（同一経路での暗号化ファイル＋パスワード送付）、誤送信・なりすまし、受領証跡の欠如 | `sorane.docs.key_handoff.v1` エンベロープ契約、ファイル SHA-256 束縛、6 桁 SAS（Short Authentication String）、受信側 DID／改ざん／有効期限／復号検証 |

---

## 2. 第 1 層: 高エントロピーパスワードと PDF AES-256 (R=6)

### 2.1 パスワード生成・強度評価 (`crates/ibis-ooxml/src/password_policy.rs`)

- **文字種**: 視覚的に紛らわしい文字（`0/O/o`, `1/I/l`, `B/8` 等）を除いた 57 文字 ASCII アルファベット上でモジュロバイアスを排した棄却サンプリングを行う。
- **プリセット**:
  - `Compact96`: 18 文字（ハイフン区切り 20 文字、保証エントロピー ~105 bit）
  - `Standard128`（既定）: 24 文字（ハイフン区切り 29 文字、保証エントロピー ~140 bit）
  - `High256`: 44 文字（ハイフン区切り 54 文字、保証エントロピー ~256 bit）
- **強度評価 (`assess_password`)**: 文字種・長さ・繰り返し・キーボード配列・一般語パターンを評価し、80 bit 未満または警告ありの場合に `meets_recommended = false` を返す。
- **デスクトップ UI (`crates/ibis-office-shell/src/password_window.rs`)**: 入力中の強度・エントロピー表示、弱いパスワード警告、強力なパスワード自動生成・コピー操作を備え、ダイアログ破棄時にパスワード文字列を `Zeroize` する。

### 2.2 PDF ISO 32000-2 R=6 (AES-256 / AESV3) (`crates/ibis-pdf/src/crypt.rs`, `container.rs`)

- 既存の復号・増分保存に加え、新規 PDF 暗号化 (`PdfContainer::encrypt_bytes_aes256`) を実装した。
- ISO 32000-2 Algorithm 8 / 9 / 10 に準拠し、`/V 5 /R 6 /Length 256 /CFM /AESV3`、`/U`・`/UE`・`/O`・`/OE`・`/Perms` を生成し、オブジェクトごとの IV 導出による AES-256-CBC で全ストリーム・文字列を暗号化する。
- **保護の自動引き継ぎ (`crates/ibis-office-shell/src/file_actions.rs`)**: パスワード保護された文書を PDF へ書き出す際（印刷用途を除く）、元の保護パスワードで自動的に AES-256 R=6 暗号化し、平文の一時ディレクトリを Drop ガードで確実に削除する。

---

## 3. 第 2 層: 機密ラベル検出と AI DLP ガード

### 3.1 ラベル検出 (`crates/ibis-formats/src/sensitivity.rs`)

暗号化を伴わないラベル（Microsoft Purview / MIP の OOXML `docProps/custom.xml` 内 `MSIP_Label_<guid>_*` プロパティ、カスタム機密プロパティ、Markdown YAML frontmatter、PDF `/Info` および XMP）を横断的に検出し、`SensitivityLevel`（`Public` / `Internal` / `Confidential` / `Restricted`）へ正規化する。

### 3.2 AI DLP ガード (`evaluate_ai_dlp`, `ibis-office-shell`)

- パスワード保護されている文書、または `Confidential` / `Restricted` ラベルが付与された文書は、**既定で外部 AI アシスタントへの送信をブロック**する。
- デスクトップシェルの全送信経路（チャット送信、ソケットプロンプト、AI キュー実行）で共通ポリシーを強制し、`?view=1`（読み取り専用）以外では `InfoBarKind::SensitivityGuard` により文書セッション単位の明示的な一時解除トグルを提供する。

---

## 4. 第 3 層: 動的フォレンジック透かしと配布パッケージ

### 4.1 PDF / DOCX フォレンジック透かし

- **PDF (`crates/ibis-pdf/src/page_ops.rs` `apply_watermark`)**: 全ページの既存コンテンツを `q ... Q` で隔離したうえで、半透明（ExtGState `/GS_SoraneWM`）の斜めテキスト（`/F_SoraneWM` Helvetica-Bold）を重ね、`/Info` に `/SoraneDistributionID`・`/SoraneRecipient` を記録する。暗号化（AES-256 R=6）との組み合わせもラウンドトリップ検証済み。
- **DOCX (`crates/ibis-formats/src/distribution.rs`)**: 宛先別 ID を含む VML 透かしを埋め込む。ヘッダー未作成の文書には自動で空ヘッダーを補完して保存可能にしている。

### 4.2 サニタイズ盲点検査 (`crates/ibis-formats/src/sanitize.rs`)

- OOXML `RiskReport` に `pivot_cache_parts`（Excel ピボットキャッシュ残留）および `embedded_parts`（埋め込みオブジェクト）を追加。
- PDF 向けに `PdfRiskReport` / `inspect_pdf_risks`（暗号化状態、`/Info` フィールド一覧、XMP、注釈数、埋め込みファイル、機密ラベル）を追加。

### 4.3 配布パッケージ一括生成 (`crates/ibis-formats/src/distribution.rs`)

`prepare_distribution_packages` および MCP ツール `app_export_distribution_package` は、1 つの原本から複数宛先向けに次を自動実行する。

1. 配布前リスク検査・機密ラベル検出
2. 共通ベースのサニタイズ（メタデータ／コメント／非表示シート等）
3. 宛先ごとの一意な `distribution_id`（`DIST-XXXXXXXXXXXX`）採番と動的透かし押印
4. 宛先ごとの独立した CSPRNG 高エントロピーパスワードによる個別暗号化
5. **パスワードを一切含まない監査マニフェスト**（`distribution-manifest.json`）と、帯域外送付用シークレット一覧（`out_of_band_secrets`）の厳格分離

---

## 5. 第 4 層: `soraneSend` 鍵受け渡し統合

### 5.1 責務境界

[soraneDocs と soraneSend の連携設計](soranesend-integration.md) に従い、責務を明確に分離する。

- **`sorane-dev/send` の責務**: 宛先 DID（`did:jwk` / `did:key`）の解決と鍵検証、COSE Sign-then-Encrypt による E2EE、リレー配送（`<= 512 KiB` ワンショットまたは S3 署名付き Blob）、3 層受領証 VC（受付・引渡・受領）の発行と検証。
- **`soraneDocs` の責務 (`crates/ibis-formats/src/key_handoff.rs`)**:
  - 配布ファイルの実バイト列 SHA-256 と宛先 DID・配布 ID を束縛する鍵受け渡しエンベロープ（`sorane.docs.key_handoff.v1`）の構築
  - `soraneSend` クライアントアダプタへ渡す送信ペイロード（`sorane.send.docs_submission.v1` / `content_type: application/vnd.sorane.docs.key-handoff+json;version=1`）の整形
  - 受信側でのエンベロープ検証（スキーマ、有効期限、ファイル SHA-256・サイズ一致、受信者 DID 一致、6 桁 SAS 再計算、パスワード強度チェック、OOXML / PDF の実復号ドライラン）

### 5.2 2 つの配送モード

1. **Mode A (`out_of_band_password`) — 脱 PPAP の即時導入**:
   - 暗号化済み OOXML（Agile AES-256）または PDF（AES-256 R=6）本体は既存のメール・ファイル転送・クラウドストレージで配布する。
   - 復号パスワード・ファイル SHA-256・配布 ID・6 桁 SAS を格納した `KeyHandoffEnvelope` のみを `soraneSend` の E2EE チャネル（DID 認証＋受領証 VC 付き）で帯域外配送する。
2. **Mode B (`direct_e2ee_document`) — ファイル本体も `soraneSend` E2EE 配送**:
   - 相手も `soraneSend` 対応クライアントを持つ場合、文書本体を `soraneSend` の E2EE で直接配送する。
   - `KeyHandoffEnvelope` はファイル層パスワードなし（または二重保護オプション付き）の署名対象メタデータ・整合性検証マニフェストとして機能する。

### 5.3 Short Authentication String (SAS)

誤送信や中間者すり替えを人間が電話・対面・別チャネルで即座に照合できるよう、次式で 6 桁コード（`NNN-NNN`）を導出する。

```text
digest = SHA-256("sorane-key-handoff-sas-v1\0" || handoff_id || "\0" || lower(document_sha256) || "\0" || recipient_identity)
sas    = format!("{:03}-{:03}", (u32::from_be_bytes(digest[0..4]) % 1_000_000) / 1000, ... % 1000)
```

---

## 6. MCP / `ibis-doc-service` セキュリティツール一覧

`crates/ibis-doc-service/src/tools_security.rs` で以下のツールを提供する。

| ツール名 | アクセス | 概要 |
| --- | --- | --- |
| `app_get_password_strength` | Read | 候補パスワードの強度・エントロピー診断、または CSPRNG パスワード生成 |
| `app_set_pdf_password` | File | PDF の ISO 32000-2 R=6 (AES-256) 新規暗号化（パスワード省略時は自動生成） |
| `app_get_sensitivity_label` | Read | 文書の機密ラベル・暗号化状態・AI DLP 既定判定の取得 |
| `app_apply_pdf_watermark` | File | PDF 全ページへの半透明斜めフォレンジック透かし押印 |
| `app_export_distribution_package` | File | 検査→サニタイズ→宛先別透かし→宛先別暗号化→マニフェスト・シークレット分離出力 |
| `app_export_key_handoff` | File | 配布ファイルに対する `sorane.docs.key_handoff.v1` エンベロープおよび `soraneSend` 送信 JSON 生成（事前復号検証付き） |
| `app_get_key_handoff_verification` | Read | 受信したエンベロープ／`soraneSend` 送信 JSON と手元ファイルの SHA-256・DID・有効期限・SAS・実復号の検証 |
