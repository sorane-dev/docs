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

## 6. 文書内埋め込み画像の C2PA 検査とサニタイズ保持・除去ポリシー

単体画像のオフライン C2PA 検証（[`crates/ibis-office-shell/src/image_provenance.rs`](../../crates/ibis-office-shell/src/image_provenance.rs)）に加え、[`crates/ibis-formats/src/c2pa_inspect.rs`](../../crates/ibis-formats/src/c2pa_inspect.rs) で文書内埋め込み画像のオフライン一括検査を提供する。

- **対象**: OOXML（`word/media/*`, `ppt/media/*`, `xl/media/*` の JPEG/PNG/TIFF/WebP）、PDF（`/XObject` `/Image` の JPEG `/DCTDecode` ストリーム）、および単体画像。
- **検査内容**: 信頼リスト照合（ネットワーク・OCSP・リモートマニフェスト取得は遮断）、署名者／発行者、アクション履歴、素材（Ingredients）、IPTC `digitalSourceType` に基づく AI 生成ヒント（`ai_generated_hint`）。
- **サニタイズ時の選択 (`SanitizeOptions::strip_image_provenance`)**: 既定では `false`（正当な Content Credentials を保持）。外部配布前に撮影・編集来歴を消したい場合は `strip_image_provenance = true` を指定すると、JPEG の APP1/APP11/COM セグメントおよび PNG の `caBX`/`eXIf`/XMP チャンクを**画像ピクセルを再エンコードせず非破壊に除去**する。

---

## 7. OpenPGP・OpenSSH `SSHSIG` 分離署名とフォーマット非依存暗号化（`age` / OpenPGP v6）

Markdown・CSV・JSON のように形式固有の署名・暗号化構造を持たないファイルでも、本文を汚さずに「出自・非改ざん」と「機密性」を担保する。

### 7.1 分離署名・クリアテキスト署名 (`crates/ibis-formats/src/detached_sig.rs`, `pki.rs`)

- **OpenPGP (RFC 4880 / RFC 9580)**: ASCII Armor（CRC-24 検証）・バイナリパケットの解析、Ed25519 / RSA / ECDSA P-256・P-384 による分離署名（`.asc`/`.sig`）およびクリアテキスト署名（`-----BEGIN PGP SIGNED MESSAGE-----`、ダッシュエスケープ対応）のオフライン検証と Ed25519 署名生成。
- **OpenSSH `SSHSIG` (`PROTOCOL.sshsig`)**: `-----BEGIN SSH SIGNATURE-----` の解析・Ed25519/ECDSA/RSA 検証・`allowed_signers`／`.pub` 照合・名前空間検証・Ed25519 署名生成（`ssh-keygen -Y verify` 互換）。
- **PKI ビューア統合 (`pki.rs`)**: `.asc` / `.pgp` / `.gpg` / `.sig` を直接開いて鍵指紋・UID・サブ鍵・署名メタデータ・暗号化方式を構造化プレビューできる。

### 7.2 フォーマット非依存暗号化とメモリ上復号 (`age_crypto.rs`, `openpgp_sym.rs`, `read_file.rs`)

- **`age-encryption.org/v1` (`crates/ibis-formats/src/age_crypto.rs`)**:
  - `age1...`（X25519）および `ssh-ed25519` 公開鍵（Edwards→Montgomery 変換＋tweak）への複数宛先同時暗号化（バイナリ／ASCII Armor 両対応、ChaCha20-Poly1305 STREAM）。
  - 配布パッケージ (`prepare_distribution_packages`) で宛先に `public_keys` が設定されている場合、**パスワード不要（脱 PPAP）の公開鍵暗号化**（`.age`）を自動選択する。
- **OpenPGP v6 AEAD (`crates/ibis-formats/src/openpgp_sym.rs`)**:
  - RFC 9580 v6 SKESK + v2 SEIPD（AES-256-GCM + Iterated & Salted SHA-256 S2K + HKDF-SHA256）。公開鍵を持たない宛先への Markdown / CSV / JSON 配布時のパスワード暗号化フォールバック（`.gpg`）としても利用する。
- **デスクトップメモリ上復号 (`crates/ibis-office-shell/src/read_file.rs`)**:
  - `.age` または OpenPGP v6 `.gpg`/`.pgp` を開くと、平文を一時ファイルへ書き出さずメモリ上で復号して内部フォーマット（`.md` / `.pdf` / `.docx` 等）を表示し、同時に **AI DLP ガードを自動有効化**する。

---

## 8. MCP / `ibis-doc-service` セキュリティツール一覧

`crates/ibis-doc-service/src/tools_security.rs` で以下のツールを提供する。

| ツール名 | アクセス | 概要 |
| --- | --- | --- |
| `app_get_password_strength` | Read | 候補パスワードの強度・エントロピー診断、または CSPRNG パスワード生成 |
| `app_set_pdf_password` | File | PDF の ISO 32000-2 R=6 (AES-256) 新規暗号化（パスワード省略時は自動生成） |
| `app_get_classification_profiles` | Read | 組み込み分類プロファイル（`nco-gov` / `corporate` / `tlp`）およびワークスペース `.sorane/classification-tags.yaml` のタグ辞書・ポリシー一覧取得 |
| `app_get_sensitivity_label` | Read | 文書の機密ラベル・タグ・配布範囲/目的・連絡先・有効ポリシー・推奨ファイル名・暗号化状態・AI DLP 既定判定の取得 |
| `app_set_sensitivity_label` | File | 既存文書（`.docx`/`.pptx`/`.xlsx`/`.pdf`/`.md`）へのタグ／機密ラベル・配布範囲/目的・取扱注意・連絡先メタデータおよび視覚ラベルの冪等埋め込み |
| `app_export_public_copy` | File | 公開前クリーンアップ（`strip_on_publish`）：分類メタデータ・視覚ラベル・個人/隠しメタデータ除去とファイル名プレフィックス（例: `【機１】`）解除提案（機密文書は既定で拒否） |
| `app_apply_pdf_watermark` | File | PDF 全ページへの半透明斜めフォレンジック透かし押印 |
| `app_export_distribution_package` | File | 検査→サニタイズ→宛先別分類ラベル（タグ/プロファイル対応）・暗号化ポリシー強制（`enforce_policy`）・透かし→宛先別暗号化（PDF/OOXML/`age`公開鍵/OpenPGP v6）→推奨時自動分離署名（`sign` / `sign_when_recommended`、`SSHSIG` `.sig` / OpenPGP `.asc`）→マニフェスト・公開鍵・シークレット分離出力 |
| `app_export_key_handoff` | File | 配布ファイルに対する `sorane.docs.key_handoff.v1` エンベロープおよび `soraneSend` 送信 JSON 生成（事前復号検証付き） |
| `app_get_key_handoff_verification` | Read | 受信したエンベロープ／`soraneSend` 送信 JSON と手元ファイルの SHA-256・DID・有効期限・SAS・実復号の検証 |
| `app_get_document_provenance` | Read | OOXML/PDF 内埋め込み画像および単体画像のオフライン C2PA 来歴・AI 生成ヒント一括検査 |
| `app_get_detached_signature` | Read | OpenPGP（分離／クリアテキスト）・OpenSSH `SSHSIG` 署名の検査・検証（隣接 `.asc`/`.sig` 自動検出対応） |
| `app_apply_detached_signature` | File | 任意ファイル（Markdown 等含む）への `SSHSIG`・OpenPGP v4 Ed25519 分離／クリアテキスト署名生成 |
| `app_export_encrypted_envelope` | File | 任意ファイルの `age-encryption.org/v1`（`age1...`/`ssh-ed25519`）または OpenPGP v6 AES-256-GCM 暗号化 |
| `app_get_encrypted_envelope` | Read | `.age` / `.gpg` / `.pgp` / `.asc` 暗号化エンベロープの復号なしヘッダ検査 |
| `app_export_decrypted_envelope` | File | `.age` / OpenPGP v6 AES-256-GCM エンベロープの復号エクスポート |
| `app_list_pdf_redaction_candidates` | Read | PDF 内の個人情報プリセット（マイナンバー／電話番号／メール／郵便番号／口座番号／法人番号／氏名・住所欄）および指定語句をスキャンし、候補・ページ・矩形・推奨不開示理由（例: `5条1号`）を一覧化 |
| `pdf_redact` | File | 情報公開用の不可逆 PDF 墨塗り（グリフ単位除去・Form XObject/画像/ベクターパス除去・CropBox 外不可視除去・`/Thumb`/`/ActualText`/全注釈除去・法令プロファイル／`.sorane-redact.json` 読込・漏洩ゼロ自動検証・白字不開示理由印字・監査証明書 JSON および不開示箇所一覧表 `.csv`/`.md`/`.xlsx` 出力） |
| `app_get_foi_readiness` | Read | 開示前の第三者フォレンジック検品（単一リビジョン・非暗号・`/Info`/XMP/`/Thumb`/`/PieceInfo`/添付/フォーム/しおり/構造ツリー/注釈/`/ActualText`/残留 PII を一括検査） |
| `app_export_foi_review_pdf` | File | 決裁確認用の半透明赤枠プレビュー PDF（原本文字が透けて読める非破壊プレビュー＋根拠条項バッジ＋レビュー専用バナー）、編集案 `.sorane-redact.json`、および不開示箇所一覧表（`.csv`/`.md`/`.xlsx`）を出力 |
| `app_export_foi_batch_redaction` | File | フォルダまたは複数 PDF の一括墨塗り・漏洩ゼロ検証・開示前検品・個別 `*.audit.json`・統合 `batch-summary.json`・統合不開示箇所一覧表（`.csv`/`.md`/`.xlsx`）を一括出力 |
| `doc_inspect_risks` | Read | OOXML（`.xlsx`/`.docx`/`.pptx`）の作成者・コメント・変更履歴・非表示シート/行列・非表示スライド・スライド外図形・トリミング外ピクセル・ピボットキャッシュ・OLE 埋込・サムネイル・プリンタ設定・外部リンク/DB 接続・発表者ノート・マスク済み PII 候補を一括検査 |
| `doc_sanitize` | File | 上記 15 種の潜在漏洩経路（不可逆画像クロップ・ピボット/OLE 除去・非表示要素・外部リンク/テンプレート除去等、任意オプション対応）を選択的に無害化し新規コピー保存 |
| `app_get_dlp_policy` | Read | 現在の MCP サーバー DLP モード（`block_confidential` 既定 / `mask_pii_on_read` / `allow_all`）、`--read-only` 状態、および Content DLP 保護対象カテゴリの取得 |
| `app_get_tabular_anonymization_risks` | Read | `.csv`/`.tsv`/`.xlsx` の直接識別子・準識別子・要配慮属性・DLP パターン・`k`-匿名性/`l`-多様性リスク診断（生セル値・生 PII 非返却） |
| `app_export_anonymized_table` | File | 直接識別子の削除／CSPRNG 鍵付き SHA-256 仮名化・和暦/都道府県/郵便番号上位桁/年齢階層/数値バケット一般化・`k`-匿名性満たない行の抑止・残留 DLP 検証・非公開情報非含有監査 JSON 出力を伴う安全な `.csv`/`.xlsx` 書き出し |

---

## 9. タグ駆動の分類・取扱制限タクソノミとスライド／文書テンプレート自動ラベル埋め込み

特定の組織体系をハードコーディングせず、**タグ辞書（プロファイル＋プロジェクト YAML 上書き）** から視覚表現・ファイル名プレフィックス・セキュリティポリシーを導出する。

1. **タグ駆動タクソノミ基盤 (`crates/ibis-formats/src/classification_taxonomy.rs`)**:
   - データ駆動の組み込みプロファイル 3 種を提供する:
     - `nco-gov`: 国家サイバー統括室（NCO）統一基準群（令和7年度版・令和8年10月1日一部改定）に準拠した CIA 3 軸（`機密性3`/`2`/`1`、`完全性2`/`1`、`可用性2`/`1`）および標準取扱制限（`複製禁止`, `持出禁止`, `配布禁止`, `暗号化必須`, `読後廃棄`, `外部AI入力禁止`）。`【機３】`/`【機２】`/`【機１】` プレフィックス、`完全性2` の電子署名推奨（`recommend_signature`）、`機密性2`/`3` の外部 AI 遮断・暗号化必須ポリシーを含む。
     - `corporate`: 一般企業・団体向けの 4 段階（`極秘` / `社外秘` / `社内限り` / `公開`）＋取扱制限タグ。
     - `tlp`: FIRST TLP 2.0（`TLP:RED`, `TLP:AMBER+STRICT`, `TLP:AMBER`, `TLP:GREEN`, `TLP:CLEAR`）。
   - ワークスペース／プロジェクト直下（最大 6 階層上まで自動探索）に `.sorane/classification-tags.yaml`（`schema: sorane.classification.taxonomy.v1`、`extends` 継承対応）または `DesignSystems/<name>/tokens.yaml` の `classification.profile` / `classification.tags` を置くことで、独自タグ・色・プレフィックス・ポリシーを無改造で定義できる。未知タグも `TagCategory::Custom` として欠落させず保持する。
2. **統一メタデータスキーマ (`crates/ibis-formats/src/sensitivity.rs`)**:
   - `SensitivityLabel` に `profile`、`tags`、`distribution_scope`（配布範囲）、`distribution_purpose`（配布目的）、`handling_notice`（取扱注意）、`owner`（管理部門／担当課）、`contact`（連絡先）、`valid_until`（有効期限）、`effective_policy` を保持する。
   - OOXML（`docProps/custom.xml`: `Sensitivity`, `Sorane_SensitivityLevel`, `Sorane_ClassificationProfile`, `Sorane_ClassificationTags`, `Sorane_DistributionScope`, `Sorane_DistributionPurpose`, `Sorane_HandlingNotice`, `Sorane_Owner`, `Sorane_Contact`, `Sorane_ValidUntil`）、PDF（`/Info` 辞書 UTF-16BE）、Markdown（YAML frontmatter のブロックリスト／フロー配列および `格付`/`取扱制限`/`連絡先` 日本語キー含む）で一貫して読み書きする。
   - `SanitizeOptions::preserve_sensitivity_metadata`（既定 `true`）により、`doc_sanitize` 時に作成者・不要カスタムプロパティを除去しつつ分類・タグメタデータおよび Microsoft Purview `MSIP_Label_*` を温存する。
3. **Markdown テンプレート自動埋め込み & DesignSystem 連携 (`crates/ibis-formats/src/markdown.rs`, `markdown/slide_layout.rs`, `design_system.rs`)**:
   - Markdown → PPTX: ワークスペースの `.sorane/classification-tags.yaml` と `DesignSystems/<name>/tokens.yaml` を合成してタグを解決し、全スライド右上にタグ色反映ピル型バッジ（`sorane:classification-badge`、表紙スライドにも既定表示）と下部フッター帯（`sorane:classification-footer`、副次タグ `[完全性2] [複製禁止]`・配布範囲・目的・管理部門／連絡先を併記）を自動配置する。
   - Markdown → DOCX: `header` / `footer` のテンプレート変数（`{sensitivity}`, `{sensitivity_level}`, `{profile}`, `{tags}`, `{classification_tags}`, `{restriction_tags}`, `{filename_prefix}`, `{distribution_scope}`, `{distribution_purpose}`, `{handling_notice}`, `{owner}`, `{contact}`, `{valid_until}`, `{classification_banner}`）を展開し、DOCX ↔ Markdown 往復変換でも欠落しない。
4. **既存ファイルへの冪等適用・公開前クリーンアップ & デスクトップ UI / 配布ポリシー強制 (`crates/ibis-formats/src/{classification_stamp,pdf_banner_render,distribution}.rs`, `crates/ibis-pdf/src/page_ops.rs`, `ibis-office-shell/src/{read_file,status_bar,classification_dialog,infobar}.rs`)**:
   - `apply_classification_label` / `apply_classification_to_presentation` / `remove_classification_from_presentation` / `app_set_sensitivity_label` により、既存の `.docx` / `.pptx` / `.xlsx` / `.pdf` / `.md`（および編集中のインメモリ文書）へタグ／メタデータと視覚ラベルを冪等に適用・解除でき、`effective_policy` と `suggested_filename`（例: `【機２】...`）を返す。
   - **PDF 日本語・Unicode 視覚バナー描画 (`pdf_banner_render.rs` + `page_ops::apply_classification_overlay_pdf`)**: 日本語を含む分類タグ・配布範囲・目的・連絡先を PDF に押印する際、システムから埋め込み可能な日本語ゴシックフォント（`BIZ UDPGothic` / `Hiragino Sans` / `Yu Gothic` / `Noto Sans CJK JP` / `IPAexGothic` 等）を検出し、`krilla` でサブセット化された Type0/CIDFont＋`/ToUnicode` CMap を持つベクター角丸ピルバッジ＋フッター帯を Form XObject（`/XO_SoraneCL`）としてページへ冪等合成する（ページ回転 `/Rotate` 0/90/180/270 および混在ページサイズ対応、同一ページサイズ間でフォント・XObject 共有）。利用可能な日本語フォントが無い環境や WASM では自動的に ASCII フォールバックへ縮退し、公開前クリーンアップ時には `/XO_SoraneCL` と埋め込みサブセットフォントを完全に除去・GC する。
   - **公開前クリーンアップ (`remove_classification_label` / `strip_filename_prefix` / `app_export_public_copy` / デスクトップ GUI)**: 公開用コピーの作成時に Sorane 管理の分類メタデータと視覚ラベル（PPTX バッジ/フッター、DOCX ヘッダー/フッター、XLSX ヘッダー/フッター、PDF バナーストリームおよび `/XO_SoraneCL` 埋め込みフォント、Markdown frontmatter 分類キー）を除去し、同時に個人情報・隠しメタデータのサニタイズとファイル名プレフィックス（例: `【機１】`）の解除候補（`suggested_public_filename`）を返す。安全ガードとして、`Confidential` / `Restricted` や `block_external_ai` / `require_encryption` を持つ文書は `allow_confidential=true` を明示しない限り既定で拒否する。デスクトップ版では `ファイル > 公開用コピーを書き出し…` および分類ダイアログ内の「公開用コピーを保存…」から直接実行できる。
   - デスクトップアプリではファイル読込時（`read_file.rs`）に親ディレクトリの `.sorane/classification-tags.yaml` を自動探索して独自タグの色・DLP・暗号化ポリシーを反映する。ステータスバー右側の常設分類バッジ（未設定時も含む）または `ファイル > 分類・取扱ラベル…` から対話型ダイアログ（`classification_dialog.rs`）を開き、プロファイル切替・機密区分単一選択・取扱制限複数選択・配布情報入力・リアルタイムポリシープレビュー・推奨ファイル名プレフィックスへのリネーム・ラベル付き PDF 保存・ラベル解除を行える。
   - **配布ポリシー強制・自動分離署名 & デスクトップ配布ウィザード (`prepare_distribution_packages` / `app_export_distribution_package` / `distribution_dialog.rs`)**: `classification_profile` / `classification_tags`（およびワークスペースの `.sorane/classification-tags.yaml`）と宛先別の `distribution_scope` を各配布コピーへ自動焼付けする。`enforce_policy=true` 指定時は `require_encryption=true` なのに `encrypt=false` の配布をエラーで遮断する（`false` の場合は従来通り `manifest.policy_warnings` に警告を記録）。また `sign=true` または `sign_when_recommended=true`（`recommend_signature=true` となる NCO `完全性2` 等での自動発火）により、各配布コピーに対して Ed25519 分離署名（`SSHSIG` `.sig` または OpenPGP `.asc`）と検証用公開鍵（`distribution-signing-key.pub`/`.asc`）を自動出力し、`DistributionManifest` へ記録する。デスクトップ版では `ファイル > 配布パッケージを作成…` から宛先一覧（メール / DID / `age1...`・`ssh-ed25519` 公開鍵）・透かし・暗号化・ポリシー強制・推奨時自動署名・帯域外 `soraneSend` 鍵受け渡し JSON（`out-of-band-handoff/handoff-*.json`）を一括生成できる。デスクトップの機密保護 InfoBar にも副次タグ・配布範囲・目的・暗号化必須／電子署名推奨ヒントを併記する。

---

## 10. 情報公開用の不可逆 PDF 墨塗り（フォレンジック強化・決裁ワークフロー・一括処理・WASM ローカル実行）

単なる黒矩形の重ね描きではコピー＆ペーストや PDF テキスト抽出、サムネイル・`/ActualText`・ベクター図形・CropBox 外の隠し要素から元情報が露出する「墨塗り事故」が起きる。`soraneDocs` は文字・Form XObject・画像・ベクター図形・隠しメタデータまで不可逆に破壊し、書き出し直後に自動検証および第三者検品を行う情報公開（FOI）対応 PDF 墨塗りパイプラインを提供する。

1. **グリフ単位の外科的テキスト除去（横書き・縦書き `/Identity-V`・Standard 14 AFM 対応）(`crates/ibis-pdf/src/redaction.rs`, `page_ops.rs`)**:
   - Type0/CIDFont（2 バイト CID、横書き `/DW` + `/W` および縦書き `/Identity-V`・`/WMode 1`・`/DW2` + `/W2`）および 1 バイトフォント（`/Widths`・`/FirstChar`、および `/Widths` 省略時の Standard 14 Helvetica/Times AFM フォールバック）のメトリクスを解析し、`Tj` / `TJ` / `'` / `"` の文字列をグリフ境界ごとに計算する。
   - 墨塗り矩形と交差する文字コードだけをストリームから物理的に除去し、同じ行・同じ縦列の非墨塗り文字列は `TJ` のカーニング補正（1000 分の 1 em 単位）で元の位置を保ったまま残す。
2. **フォレンジック漏洩経路の徹底遮断 (`RedactionOptions::foi_default()`)**:
   - **Form XObject & スキャン画像ピクセル／透過マスク破壊**: `/Subtype /Form` の再帰墨塗り（共有 XObject のページ別複製含む）と、Raw/Flate（PNG 予測子含む）/JPEG に加え、役所スキャン文書で多用される `/CCITTFaxDecode`（Group 3/4 FAX 圧縮）・`/JBIG2Decode`（`/JBIG2Globals` 含む）・`/JPXDecode`（JPEG 2000）・`/LZWDecode`・1/2/4-bit・`/Indexed`・インライン画像（`BI...ID...EI`）の交差ピクセル黒塗り破壊を行う。さらに `/SMask`・`/Mask` を持つ透過画像では墨塗り領域のアルファ値も不透明（`255`）で破壊し、非墨塗り領域の透過を保ちつつ黒塗り下の文字・印影のシルエット残存を防ぐ。
   - **暗号化／パスワード付き PDF の自動復号と非暗号公開出力 (`PdfContainer::decrypt_to_unencrypted`)**: 閲覧パスワードまたは権限パスワード付きの内部資料（RC4-40/128・AES-128・AES-256 R6）を指定パスワードまたは空ユーザーパスワードで復号したうえで墨塗りし、単一リビジョンの非暗号公開 PDF として書き出す。
   - **ベクターパス（印影・手書き署名・図面注記）除去**: 墨塗り矩形と交差するパス描画（`m`/`l`/`c`/`v`/`y`/`h`/`re` + `S`/`f`/`B` 系）を物理的に削除する（クリッピングパス `W`/`W*` およびページ面積 75% 超の全面背景塗りは保持）。
   - **ページ内隠し要素・注釈・Marked Content・CropBox 外の完全パージ**: ページ辞書の `/Thumb`（縮小サムネイル画像）・`/Metadata`・`/PieceInfo`・`/B`・`/AA`・`/StructParents` 等、全 `/Annots`、Marked Content `BDC` および `/Resources /Properties` 内の `/ActualText`/`/Alt`/`/E`、さらに `/MediaBox \ /CropBox` 領域（表示外に切り抜かれた隠しテキスト・画像）を黒枠なしで不可逆除去し、単一リビジョンへ完全再書き出しする。
3. **法令・自治体条例プロファイル、決裁用半透明赤枠プレビュー PDF、編集案 & 不開示箇所一覧表 (`crates/ibis-formats/src/foi_workflow.rs`, `pdf_redaction.rs`)**:
   - **法令・条例プロファイル**: 組み込み 4 種（`jp-national-foi` 行政機関情報公開法 / `jp-appi` 個人情報保護法 / `tokyo-foi` 東京都情報公開条例 / `generic` 汎用）に加え、ワークスペースの `.sorane/foi-reasons.yaml`（`sorane.foi.reasons.v1`）を自動探索して PII 種別ごとの根拠条項コードを割り当てる。
   - **決裁確認用・半透明赤枠プレビュー PDF (`generate_foi_review_preview_pdf` / `generate_foi_review_vector_overlay_pdf` / `app_export_foi_review_pdf`)**: 確定前の決裁・法務レビュー向けに、原本のテキストを一切破壊せず半透明の赤塗り＋赤枠＋根拠条項バッジ＋ページ上部「決裁確認用・未確定プレビュー」警告バナーを重ねた確認用 PDF を生成する。Web/WASM やフォントレス環境では pure-`ibis-pdf`（`/ExtGState` 半透明赤塗り＋赤枠＋上部赤帯）へ自動フォールバックする。
   - **墨塗り編集案 (`.sorane-redact.json`, `sorane.docs.foi_redaction_project.v1`)**: 生の個人情報を含まず座標・種別・根拠条項・選択状態・原本 SHA-256 のみを保存し、修正や再読込・確定墨塗りへの適用時に原本変更（SHA-256 不一致）を検知できる。
   - **不開示箇所一覧表 (`render_foi_schedule_markdown`, `render_foi_schedule_csv`, `build_foi_schedule_xlsx`)**: 条項別集計と通番付き明細を Markdown・Excel 互換 UTF-8 BOM 付き CSV・`.xlsx`（数式インジェクション防止のリテラルセル）で出力する。
4. **必須の漏洩ゼロ検証、開示前第三者検品、一括処理 & デスクトップ／Web（WASM）UI（Office 文書ワンステップ対応）**:
   - **漏洩ゼロ検証 & 第三者検品 (`verify_redaction`, `inspect_foi_readiness`, `app_get_foi_readiness`)**: 白字理由ラベル印字前に `verify_redaction` で禁止語句 0 件・墨塗り矩形内残留文字 0 件を検証し、さらに `inspect_foi_readiness` で単一リビジョン・非暗号・`/Info`/XMP/`/Thumb`/`/PieceInfo`/添付/フォーム/しおり/構造ツリー/注釈/`/ActualText`/残留 PII の 8 項目を一括検品できる。
   - **一括フォルダ墨塗り (`execute_batch_pdf_redaction` / `app_export_foi_batch_redaction` / デスクトップ `ファイル > 一括 PDF 墨塗り（フォルダ）…`)**: 複数 PDF に対して一括墨塗り・漏洩ゼロ検証・開示前検品を実行し、墨塗り済み PDF・個別 `*.audit.json`・統合 `batch-summary.json`・統合 `non-disclosure-schedule.{csv,md,xlsx}` を出力する。
   - **Office 文書からのワンステップ墨塗り & デスクトップ／Web（WASM）ローカル完結 UI (`pdf_redaction_dialog.rs`, `ibis-office-pdf/src/editor.rs`)**: PDF だけでなく `.docx` / `.xlsx` / `.pptx` / `.jtd` / `.md` 等を開いた状態からそのまま `ファイル > 情報公開用の墨塗り（PDF）…` を起動でき、内部で自動 PDF 化して墨塗りダイアログへ直結する（デスクトップ・Web/WASM 両対応、原本ファイルは変更しない）。法令プロファイル切替チップ・候補ごとの根拠条項クリック切替・ページ上ドラッグ矩形指定＆ライブ赤枠プレビュー（PDF 時）・OCR 候補検出（デスクトップ）・編集案保存/読込・決裁用半透明赤枠プレビュー PDF 出力（デスクトップ＆WASM）・開示前検品・不開示箇所一覧表同時出力に対応し、Web 版（`docs.sorane.dev`）でも文書データをサーバへ一切送信せずブラウザ内 WASM で完結する。

---

## 11. 包括的情報漏洩対策（OOXML 盲点封じ・Content DLP / MCP DLP・ローカル残留対策・表データ匿名化）

1. **OOXML サニタイズ盲点封じと GUI サニタイズダイアログ (`crates/ibis-formats/src/sanitize/ooxml_hardening.rs`, `crates/ibis-office-shell/src/sanitize_dialog.rs`)**:
   - `<a:srcRect>` でトリミングされた JPEG/PNG/GIF/WebP 画像の見えない外枠ピクセルの不可逆クロップ（`crop_images_irreversibly`）、Excel ピボットキャッシュ／テーブル（`xl/pivotCache/*`, `xl/pivotTables/*`）、埋め込み OLE／添付パッケージ（`*/embeddings/*`）、PowerPoint 非表示スライド（`show="0"`）と専属ノート、スライド枠外図形、サムネイル（`docProps/thumbnail.*`）、プリンタ設定（`*/printerSettings/*`）、外部ブックリンク／DB 接続設定／クエリテーブル／非表示 `definedName`／Word 外部 `attachedTemplate` を検出・完全除去する。
   - デスクトップ／Web（WASM）の `ファイル > 送信前リスク検査とサニタイズ…`（`file.sanitize`）から潜在リスク一覧の確認と選択的無害化コピー書き出しを実行できる。
2. **コンテンツ DLP スキャナとローカル LLM／MCP DLP ガード (`crates/ibis-formats/src/content_dlp.rs`, `crates/ibis-office-shell/src/ai_dlp.rs`, `crates/ibis-doc-service/src/service.rs`)**:
   - **Content DLP (`scan_content_dlp`, `mask_content_dlp`)**: 秘密鍵 PEM、クラウド API キー、JWT、認証情報代入、マイナンバー（12 桁チェックディジット検証）、クレジットカード（Luhn 検証）、口座番号、メールアドレス、日本の電話番号を高精度で検出し、`[REDACTED:...]` へ決定論的マスクする。
   - **ローカルループバック LLM 判定と送信前プリフライト (`ai_dlp.rs`)**: `127.0.0.1` / `localhost` / `[::1]` 等のローカルループバックエンドポイントへの AI 送信はデータ外部送出を伴わないため機密文書・保護文書でも許可し、外部クラウド AI 送信時のみ PEM／API キーを含む送信を即座に遮断し、PII／JWT／認証情報は送信直前に自動マスクする（プロンプト・添付・文書コンテキスト・MCP ツール実行結果すべてに適用）。
   - **MCP サーバー側 DLP ガード (`McpDlpMode`)**: 既定値 `block_confidential` により、外部 AI エージェント（`ibis-mcp` CLI / HTTP）が機密文書（Confidential / Restricted）の本文・構造を読み取るツール呼び出しを `dlp_blocked` で拒否する。`--mcp-dlp-mode mask_pii_on_read` で読取返却 JSON 内の PII/秘密情報を自動マスクでき、`--allow-confidential-mcp`（または `allow_all`）で明示解除できる（現ポリシーは `app_get_dlp_policy` で確認）。
3. **ローカル残留・意図しない平文ダウングレード・履歴/クラッシュログ露出対策 (`crates/ibis-office-base/src/cache_cleanup.rs`, `crates/ibis-office-shell/src/{file_actions,host_editor,embed,recent_files,autorecover,backup_copy,backup_save,save,crash_report,chrome_defaults,start_view,app,read_file,editor}.rs`)**:
   - 一時作業ディレクトリを `new_work_dir` + `TempDirGuard` へ統一し、エラー時・クラッシュ時を含め `clean_stale_ephemeral_exports_in` により 1 時間超の残留エクスポート／印刷一時ディレクトリ（`print-*`, `export-*`, `ibisoffice-export-*`, `ibisoffice-html-*`, `ibisoffice-foi-src-*`）を 1 GiB 閾値未満でも自動削除する。
   - パスワード保護／`.age`／OpenPGP エンベロープ付き文書から HTML・PNG・GIF・テンプレート・マクロ除去・CSV 等へ暗号化なしで書き出す際、`confirm_plaintext_downgrade` がデスクトップ・Web（WASM）双方（`save_copy` / `browser_export_kind` / `export_workbook_html` を含む）で平文出力の確認ダイアログを表示する。
   - `.age`/`.gpg`/`.pgp` エンベロープ文書および `Restricted`・`極秘`・`読後廃棄`・`持出禁止`・`機密性3`・`TLP:RED` 文書は、`recent_files` 履歴への記録・AutoRecover スナップショット・`Unsaved_*` 保持（`should_skip_autorecover`）に加え、「常にバックアップコピーを作成」設定が有効でも `.wbk`/`.xlk`/`.xlsx` 自動バックアップ（`backup_copy.rs` / `backup_save.rs` / `save.rs`）を作成しない。メニューバー・スタート画面からは「履歴をすべて消去」（`file.recent.clear`）を直接実行でき、`crash_report.rs` は OS ホームパスと Content DLP PII/シークレットを自動スクラブしてから共有・コピーする。
4. **表データの統計的匿名化と `k`-匿名性／`l`-多様性検査 + GUI モーダル (`crates/ibis-formats/src/tabular_anonymize.rs`, `crates/ibis-doc-service/src/tools_anonymize.rs`, `crates/ibis-office-shell/src/tabular_anonymize_dialog.rs`)**:
   - `.csv`/`.tsv`/`.xlsx` の列ロール自動分類（直接識別子・準識別子・要配慮属性・非機密）および Content DLP スキャンに基づき、削除・マスク・CSPRNG 鍵付き SHA-256 仮名化・日付一般化（和暦 `令和`/`平成`/`昭和`/`大正`/`明治` 対応）・都道府県抽出（47 都道府県）・郵便番号上位桁・年齢階層・数値バケット化を実行し、`target_k` 未満の同値類行を自動抑止して匿名化後 `.csv`/`.xlsx`（数式インジェクション防止のリテラル文字列セル）と生 PII／ソルト非含有の監査 JSON（`sorane.docs.tabular_anonymization_audit.v1`）を書き出す。
   - デスクトップおよび Web（WASM）のワークブック編集画面から `ファイル > 表データの匿名化…`（`file.anonymize-table`）を開き、対象シート選択・`target_k`/`target_l` 調整・列単位の変換方式クリック切替・リアルタイム `k`/`l`/残留 DLP プレビュー・使い捨て CSPRNG ソルトによる別名保存を実行できる。




