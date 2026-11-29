# DID 名前解決（Alias Resolution）＆ 表記揺らぎ正規化設計書

> **ステータス**: Draft（設計策定 / 2026-11-29）  
> **関連ドキュメント**: [Distributed Document Delivery 設計書](distributed-document-delivery.md) / [シート正規化ソース設計](sheet-normalization-sources.md) / [名寄せ・データクレンジング Phase 1](data-cleansing-phase1.md)

---

## 1. 背景と目的

[Distributed Document Delivery 設計書](distributed-document-delivery.md) では、災害・リージョン断絶耐性を確保するため、ルート識別子としてサーバーやドメインに依存しない **鍵ベース DID（`did:jwk`）** を採用した。
しかし、`did:jwk:eyJrdHkiOiJFQyIs...` は人間が直接記憶・手入力するには不向きであり、実務の文書（Excel / Markdown / 申請書）には以下のような人間可読な識別子が記載される。

- **SNS / IdP アカウント**: GitHub ユーザー名、GitLab ユーザー名、Google Workspace メールアドレス
- **法人・組織情報**: 13 桁の法人番号、表記揺らぎを含む商号・自治体名・所在地
- **個人属性（基本 4 情報）**: 氏名・住所・生年月日・性別

本設計書では、これらの人間可読な識別子（**Alias**）から表記揺らぎを吸収して正規化キーを導出し、**なりすまし・辞書攻撃（プライバシー侵害）・災害時の単一障害点** を防ぎながら `did:jwk` および `EndpointManifest` へ解決する仕組みを定義する。

---

## 2. 設計原則（4 つの柱）

1. **Identity ≠ Alias（名前は入口、鍵が本体）**:
   - エイリアスは「鍵を探すための入口」に過ぎない。暗号化・署名検証・Inbox 認可のルート識別子は常に `did:jwk` とする。
2. **信頼レベル（Trust Level）の明示**:
   - エイリアスと `did:jwk` の紐づけには必ず検証根拠を伴う信頼レベル（`self_asserted` / `idp_verified` / `vc_attested`）を付与し、送信確認 UI に表示して取り違え・なりすましを防ぐ。
3. **基本 4 情報の非公開・ブラインド原則**:
   - 氏名・住所・生年月日・性別はエントロピーが低く、単純な `SHA-256` ハッシュでも総当たり（辞書攻撃）で容易に逆算される。**基本 4 情報に由来する識別子は公開ディレクトリに一切登録・検索させない**。
4. **災害耐性（TOFU キャッシュ / ピン留め）**:
   - 一度解決した `(Alias -> did:jwk, EndpointManifest, TrustLevel)` は送信側のローカル Vault（アドレス帳）にキャッシュする。災害時に名前解決ディレクトリや法人番号 DB が停止していても、キャッシュ済み `did:jwk` と生存リレー（Firebase / GitHub Drop / Google Drive Drop）で通信を継続できる。

---

## 3. 正規化エイリアス体系（`AliasKey`）

すべての解決対象は、接頭辞付きの正規化キー（`AliasKey`）へ変換してから解決する。

| 分類 | `AliasKey` 形式 | 正規化・導出元 | 公開検索可否 |
| :--- | :--- | :--- | :--- |
| **GitHub** | `github:<login>` | 小文字化・トリム済み GitHub ユーザー名 | 可（OAuth 検証済み） |
| **GitLab** | `gitlab:<host>:<username>` | ホスト名・ユーザー名を正規化（セルフホスト含む） | 可（OAuth 検証済み） |
| **Google** | `google:email:<email>`<br>`google:hd:<domain>` | 小文字化済みメール / Google Workspace `hd` クレーム | 可（OIDC `email_verified` 済み） |
| **法人（日本）** | `corp:jp:<13桁法人番号>` | 文書内商号・所在地を [`tools_reconcile.rs`](../../crates/ibis-doc-service/src/tools_reconcile.rs) / `FIELDMATCH` / ABR・法人番号データセットで 13 桁法人番号へ名寄せ | 可（g-Biz ID / VC / ドメイン裏付け必須） |
| **個人（基本4情報）** | `person:blind:<hmac_hex>` | 表記揺らぎ正規化済み基本 4 情報 ＋ 組織/テナント秘密 Pepper による `HMAC-SHA256` | **不可（ローカル Vault 照合または組織認証付き限定）** |

---

## 4. 表記揺らぎ正規化（Canonicalization）仕様

### 4.1 法人名・商号 → `corp:jp:<13桁法人番号>`
1. 文書内フィールド（`recipient_name`, `recipient_org`, `corporate_number` 等）を抽出。
2. 13 桁の法人番号が直接記載されている場合はチェックディジット（モジュラス 9 による最上位桁検査）を検証して確定。
3. 法人名のみが記載されている場合は、既存の [`reconcile_datasets.rs`](../../crates/ibis-office-xlsx/src/reconcile_datasets.rs) / `FIELDMATCH` 基盤を用い、以下の表記揺らぎを吸収して法人番号候補を提示・確定する：
   - 法人格略称の正規化（`（株）`, `(株)`, `㈱` → `株式会社` 等）
   - Unicode NFKC 正規化（全角英数・半角カナ・空白除去）
   - 異体字・旧字体正規化および所在地（ABR 町字 ID）との複合照合

### 4.2 基本 4 情報 → `person:blind:<hmac_hex>`
ローカル名簿（Vault）照合および組織内ブラインド索引で用いる正規化ルールは以下の通りとする。

1. **氏名 (`norm_name`)**:
   - NFKC 正規化、前後・中間の空白文字除去、カタカナ／ひらがな統一または異体字テーブル適用（既存クレンジング基盤準拠）。
2. **生年月日 (`norm_birth`)**:
   - 和暦（明治/大正/昭和/平成/令和、略号 `M/T/S/H/R`）・区切り記号（`/`, `.`, `年月日`）をすべて ISO 8601 `YYYY-MM-DD` へ変換。
3. **住所 (`norm_addr`)**:
   - NFKC 正規化、漢数字→算用数字変換、`丁目・番地・号` のハイフン統一、可能であれば ABR（アドレス・ベース・レジストリ）の町字 ID ＋ 街区/住居番号へ正規化。
4. **性別 (`norm_sex`)**:
   - 表記揺らぎ（`男`/`M`/`1`、`女`/`F`/`2` 等）を標準コード（`1`: 男性, `2`: 女性, `9`: 適用不能/その他）へ統一。
5. **ブラインド識別子導出**:
   ```text
   canonical_bytes = CBOR(["sorane.person.v1", norm_name, norm_birth, norm_addr, norm_sex])
   blind_id = hex(HMAC-SHA256(key = tenant_pepper, msg = canonical_bytes))
   alias_key = "person:blind:" + blind_id
   ```
   - `tenant_pepper` は自治体・避難所・組織ごとに発行する 256-bit 秘密鍵であり、外部へ公開しない。これにより、異なる組織間で同一人物の `person:blind:*` が相関せず、かつリレー DB 漏洩時も辞書攻撃に耐える。

---

## 5. 解決フローと信頼モデル（なりすまし防止）

```mermaid
flowchart LR
    Input["文書内記載<br/>例: (株)そらね / tanaka@city.lg.jp / 基本4情報"] --> Norm["1. 表記揺らぎ正規化<br/>(FIELDMATCH / ABR / 4情報正規化)"]
    Norm --> Key["2. AliasKey 導出<br/>corp:jp:... / google:email:... / person:blind:..."]
    Key --> Cache{"3. ローカル Vault<br/>キャッシュ確認"}
    Cache -- "Hit (災害時含む)" --> Pin["ピン留め済み did:jwk + Manifest"]
    Cache -- "Miss (平時)" --> Dir["4. Alias Resolver API<br/>(/api/delivery/v1/aliases/resolve)"]
    Dir --> Verify["5. 信頼レベル & Attestation 検証<br/>(idp_verified / vc_attested)"]
    Verify --> Pin
    Pin --> Send["6. recipient_did 確定 & COSE 暗号化"]
```

### 5.1 信頼レベル（Trust Level）と裏付け要件
| Trust Level | 登録可能な Alias | 必須となる暗号学的裏付け（Attestation） | UI での扱い |
| :--- | :--- | :--- | :--- |
| **`vc_attested`** | `corp:jp:*`, `person:blind:*`, 各種 | 公的 VC（デジタル認証アプリ SD-JWT/mDOC、商業登記 VC、Domain Linkage VC）＋ Holder-Binding | 緑バッジ（公的証明済み名称・法人番号を表示） |
| **`idp_verified`** | `github:*`, `gitlab:*`, `google:*`, `corp:jp:*` | GitHub/GitLab OAuth、Google Workspace `hd` OIDC ID Token、g-Biz ID OIDC | 青バッジ（認証済みアカウント・組織ドメインを表示） |
| **`self_asserted`** | 任意（ローカル連絡先等） | 本人の `did:jwk` による `COSE_Sign1` 署名のみ | 警告付き表示（初回対面・QR 交換時の TOFU 用） |

> **原則**: `corp:jp:<法人番号>` を公開ディレクトリに登録する場合、`self_asserted` は拒否し、最低でも `idp_verified`（g-Biz ID 等）または `vc_attested` を必須とする。これにより第三者による法人番号の乗っ取り登録を防止する。

---

## 6. Relay API 拡張仕様（`/api/delivery/v1/aliases`）

既存の [`worker/delivery-relay.ts`](../../worker/delivery-relay.ts) の `/api/delivery/v1/accounts*` と後方互換を保ちつつ、複数エイリアス対応の汎用エンドポイントを追加する。

| エンドポイント | 認証 | 動作 |
| :--- | :--- | :--- |
| `POST /api/delivery/v1/aliases/bind` | IdP トークン / OIDC ID Token / 検証済み VC ＋ Manifest `COSE_Sign1` | `alias_key` と `did:jwk`（`EndpointManifest`）を `trust_level`・`display_name`・`attestation` 付きで登録 |
| `GET /api/delivery/v1/aliases/resolve?alias=...` | `person:blind:*` はテナント認証必須。その他は公開 | `did`, `trust_level`, `verified_name`, `org_domain`, `manifest` を返却 |
| `DELETE /api/delivery/v1/aliases/bind` | ルート鍵 `did:jwk` チャレンジ署名 | 鍵ローテーションや退職・異動時にエイリアス紐づけを解除 |

---

## 7. 段階的実装ステップ

1. **Step 1（正規化モジュール）**: `www/spot/alias-resolver.ts` を作成し、法人番号チェックディジット検証・基本 4 情報正規化（和暦→西暦・NFKC・空白/記号統一）・`HMAC-SHA256` ブラインド導出を実装する。
2. **Step 2（Relay API & 永続ストア拡張）**: [`worker/delivery-relay.ts`](../../worker/delivery-relay.ts)、Cloudflare DO、Firestore、`node:sqlite` コンテナストアに `aliases` テーブル/コレクションを追加し、`/api/delivery/v1/aliases/*` を実装する。
3. **Step 3（`SoraneWorkspace` / Vault 名寄せ統合）**: [`tools_reconcile.rs`](../../crates/ibis-doc-service/src/tools_reconcile.rs) の `FIELDMATCH` 結果（法人番号・ABR 住所）からワンクリックで `AliasKey` を解決し、ローカル Vault アドレス帳へキャッシュする導線を接続する。
