# Spot Relay: サーバー疎結合・マルチテナント・オフライン対応フォーム回収プロトコル設計（PoC）

> **対象**: 現行 Spot v1 の設計。soraneSend への移行案は [連携設計](soranesend-integration.md#soranespot-のフォーム回収) を参照。
>
> **位置づけ**: [フォーム入力支援 × Vault × VC 統合設計書](vault-form-vc-architecture.md) とは独立したトランスポート・回収プロトコル検証。将来的に VC（SD-JWT / mDOC）を暗号化封筒のペイロード属性として同梱することは可能だが、本 PoC は **アプリ未インストールの PWA ブラウザ単体＋汎用リレー** で完結する。

---

## 1. 課題と設計原則

### 1.1 解決したい課題
1. **静的ホスト＋サーバー疎結合**: フォームの配信・入力を `docs.sorane.dev`（または `spot.docs.sorane.dev`）上の静的 PWA に置き、帳票や自治体（テナント）が増えても個別サーバーの構築・デプロイを不要にする。
2. **アプリインストール不要（PWA 完結）**: 避難時・オフライン環境でネイティブアプリを新規ダウンロードさせるのは非現実的。標準ブラウザ（iOS Safari / Android Chrome）だけで入力・暗号化・保存・提出が完結すること。
3. **オフライン・密集環境でのスケール（多対 1）**: 携帯回線や Wi-Fi が不安定・不通でも、**端末内キュー（IndexedDB）＋ 近接提出（QR / ローカル Wi-Fi AP HTTP）** にフォールバックでき、重複排除（冪等性）により二重送信しても破綻しないこと。
4. **マルチテナント・ゼロ知識リレー**: Cloudflare 上に汎用サーバー機能（Relay）を置く場合でも、サーバーは帳票スキーマや個人情報を一切解読せず、暗号化済み封筒をテナント別に冪等保管・引き渡しするだけに留める。

### 1.2 配置ドメインの整理（`spot.sorane.dev` 独立構成）
- **`spot.sorane.dev`（3 階層・専用 Worker）**:
  - Cloudflare の標準 Universal SSL（`*.sorane.dev`）でカバーされ、避難所向け超軽量 PWA として **Service Worker スコープ・IndexedDB オリジン・キャッシュ容量（数十 KB）を本体 WASM アプリ（`docs.sorane.dev` / `ibis.sorane.dev`）から完全分離** する。
  - 将来の汎用フォーム（`form.sorane.dev` 等）とは別用途・別ライフサイクルとして切り出しつつ、クライアントコードは相対パス基調でオリジン非依存に保つ。
  - リポジトリ内では `wrangler.spot.jsonc` と `worker/spot-entry.ts`（静的アセット `./www/spot`）で本体側 `wrangler.jsonc` を汚さず単独デプロイ・ローカル検証できる構成とする。

---

## 2. 全体アーキテクチャ（3 層分離）

```text
[避難者ブラウザ (汎用 1-page PWA)]
  │ 1. Form Manifest (JSON) を取得（SW でオフラインキャッシュ）
  │ 2. 入力値を圧縮 (deflate-raw) → 受付公開鍵で COSE_Encrypt0 暗号化
  │ 3. envelope_id = SHA-256(cose_bytes) を算出し IndexedDB にキュー保存
  │
  ├─ (Online)  ──POST /api/relay/v1/submit──▶ [Cloudflare 汎用リレー]
  ├─ (Offline) ──QR コード表示──────────────▶ [受付端末カメラ読取] ──(後刻同期)──▶ [Cloudflare 汎用リレー]
  └─ (LocalAP) ──POST http://192.168.x.x────▶ [受付ローカル HTTP] ──(後刻同期)──▶ [Cloudflare 汎用リレー]
                                                                                          │
                                                                                          ▼
                                                                           [受付・集計ビュー (秘密鍵で復号)]
```

---

## 3. データ・プロトコル仕様（PoC v1）

### 3.1 Form Manifest（静的 JSON / 自己完結 URL）
テナント（自治体・避難所・組織）と帳票の種類が増えても、この JSON を追加・URL 指定（`?manifest=<url>`、非圧縮 `?m=<base64url>`、または `deflate-raw` 圧縮 `?mz=<base64url>`）するだけで汎用 PWA がフォームを描画する。

- 標準サンプルは **個人単位（1人＝1行）** モデルとし、`claim_path`（将来の Wallet / Vault Form Assist 自動入力向けマッピング）、`input_helper`（代理入力者）、`group_id`（同行者引き継ぎ）を予約する。

```json
{
  "schema": "sorane.spot.form.v1",
  "tenant_id": "k1.<base64url(SHA-256(...))>",
  "tenant_label": "千代田区",
  "form_id": "evac-checkin",
  "version": "1.1.0",
  "title": "避難所受付票（個人単位・PoC）",
  "relay_url": "/api/relay/v1/submit",
  "inbox_url": "/api/relay/v1/inbox",
  "recipient_key": {
    "kty": "EC",
    "crv": "P-256",
    "kid": "k1.Xy3abc-evac-checkin-2026-11-29",
    "x": "...",
    "y": "..."
  },
  "fields": [
    { "id": "name", "label": "氏名", "type": "text", "required": true, "claim_path": "person.full_name" },
    { "id": "birth_date", "label": "生年月日", "type": "text", "claim_path": "person.birth_date" },
    { "id": "address", "label": "住所・居住地", "type": "text", "claim_path": "person.address" },
    { "id": "shelter", "label": "避難場所・拠点", "type": "text" },
    { "id": "needs", "label": "要配慮事項・必要な支援", "type": "textarea" },
    { "id": "input_helper", "label": "入力補助者・連絡窓口（代理入力時）", "type": "text" },
    { "id": "group_id", "label": "同行者グループID（任意）", "type": "text" }
  ]
}
```

### 3.2 暗号化封筒（COSE_Encrypt0 準拠エンベロープ）
- **暗号方式**: Web Crypto API 標準機能のみで実装可能な `ECDH-ES + HKDF-SHA256`（鍵合意）＋ `AES-256-GCM`（本文暗号化）。
- **COSE_Encrypt0（RFC 9052）構造**:
  - `protected`: CBOR マップ `{ 1 (alg): -29 (ECDH-ES + HKDF-256 / PoC 識別), 4 (kid): <recipient_kid> }`
  - `unprotected`: `{ -1 (epk): <送信側エフェメラル P-256 COSE_Key>, 5 (iv): <12-byte GCM IV> }`
  - `ciphertext`: AES-256-GCM 暗号文（16-byte tag 含む）
  - **External AAD**: `CBOR([ "sorane.spot.v1", tenant_id, form_id, version ])` を AAD にバインドし、別テナント・別帳票への差し替えを検知する。
  - **平文ペイロード**: `deflate-raw` 圧縮（または未圧縮フラグ付き）の JSON（`answers` + `verification: { method, trust_status }` + `submitted_at`）。
- **文字列表現**: `spot1:<base64url(COSE_Encrypt0_Tagged_CBOR)>`
  - テキスト 1 件あたり通常 **300〜900 文字程度** に収まり、**QR Version 1〜40（ECC L・最大 2,953 bytes）** の静止 QR コード 1 枚で表示・読み取り可能。
- **冪等 ID**: `envelope_id = hex(SHA-256(cose_bytes))`
  - どの経路（直接 POST / QR / ローカル AP）から何回届いても同一 `envelope_id` になり、サーバーおよび受付端末で自動的に重複排除される。

### 3.3 Cloudflare 汎用マルチテナントリレー API（Durable Objects SQLite）
Worker 側はテナント別 Durable Object（`SpotTenantRelay` / SQLite ストレージ）に `tenant_id` と `envelope_id` のみを保管し、**帳票スキーマや復号鍵を一切保持しない**。

| エンドポイント | 用途 | リクエスト / レスポンス |
| :--- | :--- | :--- |
| `POST /api/relay/v1/tenants` | （廃止）名前ベースのテナント登録 | 常に `410 tenant_registration_retired`。テナントは署名公開鍵から導出するため登録不要（§3.4） |
| `POST /api/relay/v1/submit` | 単発・バッチ提出 | `{ tenant_id, items: [{ envelope_id, form_id, envelope }] }` → `200 { accepted, duplicates }` |
| `GET /api/relay/v1/inbox` | 受付側の回収 | `?tenant_id=...&since=...`。**認証必須**: テナント署名（§3.4）、運用者トークン `Bearer <SPOT_RELAY_READ_TOKEN>`、または移行期間中の旧テナント閲覧トークンのいずれか → `{ tenant_id, items: [...] }`。未認証は常に `401` |

`POST /api/relay/v1/submit` は避難者（匿名）が使うため認証しない。封筒はテナントの受付公開鍵で暗号化済みで、リレーは中身を読めない。

### 3.4 Inbox の署名認証（非対称鍵）
以前は「未登録テナントの Inbox は `SPOT_RELAY_READ_TOKEN` 未設定なら誰でも読める」「未登録テナント名は誰でも先取り登録できる」という穴があった。現在は受付側が持つ**署名鍵ペア**で Inbox 閲覧を認証する。実装は `www/spot/relay-auth.ts`（クライアント・Worker 共通）。

- **鍵の分離**: 封筒復号用の ECDH P-256 鍵とは別に、署名専用の鍵ペアを生成する（同じ鍵を ECDH と署名に使い回さない）。受付鍵 JSON（`sorane.spot.receiver.v2`）に `private_jwk`（復号）と `signing_key`（署名）を並べて保存する。
- **アルゴリズム**: 既定は **Ed25519**（WebCrypto、Cloudflare Workers・主要ブラウザ・Node.js で利用可）。WebCrypto Ed25519 非対応ブラウザでは **ES256（ECDSA P-256 / SHA-256、署名は IEEE P1363 形式）** にフォールバックする。
- **テナント ID**: `tenant_id = "k1." + base64url(SHA-256("sorane.spot.tenant.v1" ‖ 0x00 ‖ alg ‖ 0x00 ‖ raw_public_key))`（46 文字）。秘密鍵の保持者以外は同じ ID の Inbox を読めないため、登録も先取りも不要になる。`alg` を含めるので、アルゴリズムを差し替えた鍵の取り違えも起きない。人間向けの名前はマニフェストの `tenant_label` に入れる。
- **リクエストヘッダー**:

  | ヘッダー | 内容 |
  | :--- | :--- |
  | `x-spot-alg` | `Ed25519` / `ES256`（将来 `ML-DSA-65` など） |
  | `x-spot-key` | base64url の生公開鍵（Ed25519: 32 B、ES256: 65 B 非圧縮点） |
  | `x-spot-timestamp` | UNIX 秒 |
  | `x-spot-nonce` | base64url 16〜64 文字の乱数 |
  | `x-spot-signature` | 下記正規化文字列への署名（base64url） |

- **正規化文字列**（`\n` 区切り）:
  ```text
  sorane.spot.relay.sig.v1
  <alg>
  <tenant_id>
  <METHOD>
  <path + query（送信した URL そのまま。since 等も署名対象）>
  <timestamp>
  <nonce>
  <base64url(SHA-256(body))（ボディなしは空文字）>
  ```
- **Worker の検証順**: `alg` が登録済み → 公開鍵長 → `hash(alg, pubkey) == tenant_id` → 時刻ずれ ±300 秒以内 → nonce 形式 → 署名検証 → nonce をテナント DO の `auth_nonces` テーブルに記録（TTL 600 秒、既出なら `401 replayed_nonce`）。失敗時は `401 { error: "unauthorized", reason }`。
- **運用者トークン**: `SPOT_RELAY_READ_TOKEN`（Worker secret）は全テナント共通の管理用オーバーライドとしてだけ残す。未設定でも未認証の閲覧は許可しない。

#### 移行（既存テナント）
- 名前ベースのテナントと、テナントごとの閲覧トークン（旧 `POST /tenants` で登録したもの）は**廃止**した。実運用のテナントがなかったため、移行期間は設けていない。Inbox を読めるのは、テナントの署名と運用者トークンだけ。
- 旧 `POST /tenants` は `410 tenant_registration_retired` を返す。Durable Object の旧 `tenant_meta` テーブルは参照しない（残っていても無害）。
- 名前ベースの旧 ID（`demo-city` など）宛ての封筒は、運用者トークンでのみ回収できる。

#### デモ（`sample-manifest.json`）
- サンプルマニフェストは `recipient_key` を持たない。この場合アプリはデモモードで動き、端末内でデモ用の署名鍵（`sorane.spot.poc.demo-signing-key.v1`）と ECDH 鍵を生成する。`tenant_id` は署名鍵から導出した `k1.` ID に実行時に置き換わる（JSON 上の `k1.local-demo` はプレースホルダー）。
- 同じ端末で「提出」と「Inbox 取得・復号」を試せる。鍵はリポジトリにコミットしない。

#### PQC への道筋
- `x-spot-alg` とアルゴリズム登録表（`SPOT_SIGNATURE_ALGORITHMS`）で暗号方式を差し替えられる。ML-DSA（FIPS 204）が WebCrypto（または Wasm 実装）で使えるようになったら、`ML-DSA-65` を登録するだけでワイヤ形式は変わらない。
- 移行期はハイブリッド `Ed25519+ML-DSA-65`（公開鍵・署名を連結し、両方の検証を必須にする合成署名）を推奨する。`alg` がテナント ID に含まれるので、PQC 鍵のテナントは別 ID になり、古典鍵のテナントへのダウングレードは起きない。
- ML-DSA-65 の公開鍵は約 1.9 KB、署名は約 3.3 KB なので、HTTP ヘッダーのサイズ上限に注意が要る。ヘッダーに収まらない場合は、署名と公開鍵をボディに載せる POST 版の Inbox エンドポイントを追加する（正規化文字列にはすでにボディハッシュ欄がある）。
- 封筒の暗号化（ECDH-ES）は別途 ML-KEM / X25519MLKEM768 ハイブリッドへの移行を検討する（ハーベスト・ナウ・ディクリプト・レイター対策は暗号化側のほうが優先度が高い）。

---

## 4. 密集環境でのスケーラビリティの根拠
1. **電波輻輳の回避**: ブラウザ間で BLE メッシュや P2P コネクションを張り合わない。無通信時は **QR（視認・空間分割）** または **ローカル Wi-Fi AP への短時間 HTTP POST** に逃がす。
2. **ペイロード極小化**: 圧縮＋CBOR により 1 件数百バイトに抑え、QR 1 枚 / HTTP 1 リクエストで完結する。
3. **完全冪等な Store-and-Forward**: オフライン中に複数回再試行したり、QR 提出と回線回復後の自動再送が重複しても、`envelope_id` により 1 件に集約される。
