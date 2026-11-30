# 本人確認証跡の保存と提示 仕様（マイナンバーカード・運転免許証・パスポート / Passkey + JPKI 所持証明）

本ドキュメントは、`ibisOffice`（`docs`）における公的身分証（マイナンバーカード・運転免許証・パスポート）のカード読込、**本人確認証跡の保存と提示**（SD-JWT RFC 9901 / ISO/IEC 18013-5 mDOC 形式）、および Passkey を用いた Holder Binding / 所持証明の仕様をまとめたものです。

---

## 1. 全体アーキテクチャ

```text
[IC カード (PC/SC)]
  ├── マイナンバーカード (Card-AP / Surface-AP / JPKI-AP)
  ├── 運転免許証 (JPDL: DF1 / DF2)
  └── パスポート (ICAO 9303: BAC + Secure Messaging -> DG1 / DG2 / EF.SOD)
          │
          ▼ (APDU 読込・署名)
[ibis-office-shell::jpki_card]
          │
          ▼ (クレーム構造化 / SD-JWT VC 生成)
[ibis-doc-model::civ_dc]  ◄──  [www/sorane-webcrypto-vc.js] (WebAuthn Passkey + WebCrypto ES256)
          │
          ▼
[SD-JWT / mDOC (ISO 18013-5)] + [OID4VP direct_post / ワークシート表示]
```

### 実行環境ごとのカード読込経路
- **デスクトップ版 (`ibis-office-app`)**: `ibis-office-shell::jpki_card::pcsc_native` により OS の PC/SC（macOS `PCSC.framework` / Windows `winscard.dll`）へ直接接続して APDU を送受信する。
- **iOS 版 (`apps/ios` + `gpui-ios`)**: `CoreNFC`（`NFCTagReaderSession` + `NFCISO7816Tag`）を `ibis_ios_nfc_*` C FFI 経由で `IosNfcCardTransport` に接続する。
- **Android 版 (`apps/android` + `gpui-android`)**: `NfcAdapter.enableReaderMode` + `IsoDep.transceive` を `jni_bridge::nfc_*` 経由で `AndroidNfcCardTransport` に接続する。
- **ブラウザ版 (`www/`)**: 通常の HTTPS オリジンからはブラウザ制約上 PC/SC リーダへ直接接続できないため、Passkey 生成・Holder 鍵管理（WebCrypto IndexedDB）・OID4VP 送信を担い、カード読込結果はデスクトップ版・モバイル版・ローカルコンパニオン経由または QR 取り込みで連携する。

---

## 2. Passkey Holder Binding と JPKI 署名用電子証明書による所持証明（案 B）

標準的な OID4VP / RFC 9901 Verifier との相互運用性を保つため、**`cnf.jwk` と `kb+jwt` には標準の ES256（ECDSA P-256）鍵を使用**し、Passkey と Holder 鍵の紐付けはマイナンバーカードの **JPKI 署名用電子証明書** による署名として VC 内の選択的開示クレーム (`sd.holder_binding_proof`) に格納する。

### 2.1 信頼の連鎖（Chain of Trust）
1. **Holder 鍵 (`cnf.jwk`)**: WebCrypto（非抽出 IndexedDB）または OS キーチェーン上の ES256 鍵ペア。OID4VP 提示時の `kb+jwt` に署名する。
2. **Passkey (WebAuthn)**: `navigator.credentials.create` で生成（`alg: -7` / ES256）し、`credential_id`・`rp_id`・公開鍵 JWK を取得する。
3. **JPKI 署名用電子証明書による署名**:
   以下の正規 JSON（キー昇順・空白なし）の SHA-256 ハッシュを ASN.1 `DigestInfo` で包み、`JPKI-AP`（`EF 001B` 署名用 PIN → `EF 0017` → `80 2A 00 80`）で RSA-2048 署名する。

```json
{
  "holder_jwk_thumbprint": "<RFC 7638 SHA-256 thumbprint (base64url) of cnf.jwk>",
  "issued_at": 1700000000,
  "nonce": "<random nonce>",
  "passkey": {
    "credential_id": "<base64url>",
    "public_jwk": { "crv": "P-256", "kty": "EC", "x": "...", "y": "..." },
    "rp_id": "ibis.sorane.dev"
  },
  "purpose": "jpki-holder-passkey-binding"
}
```

- `purpose` を固定値 `"jpki-holder-passkey-binding"` とすることで、汎用署名オラクルとしての悪用を防止する。
- **プライバシー保護**: `sign_cert_der`（X.509 署名用電子証明書）の Subject には基本4情報が含まれるため、`holder_binding_proof` 全体を `_sd`（選択的開示対象）とし、本人紐付けが必要な提示時のみ開示する。

---

## 3. 各身分証の本人確認証跡クレーム仕様（SD-JWT / mDOC 共通）

いずれの身分証も、SD-JWT（`issue_*_sd_jwt`）および ISO/IEC 18013-5 mDOC（`issue_*_mdoc`）の両形式で保存・選択的開示できる。

### 3.1 マイナンバーカード
- SD-JWT `vct`: `urn:jp:go:digital:mynumber-card:v1`
- mDOC `docType` / `nameSpace`: `jp.go.digital.mynumber.1`
| クレーム (`sd.*`) | 取得元 AP / EF | 内容 |
|---|---|---|
| `name`, `address`, `birth_date`, `gender` | Card-AP `EF 0002` (4桁 PIN) | 基本4情報テキスト |
| `my_number` | Card-AP `EF 0001` (4桁 PIN) | 12桁個人番号 |
| `face_photo` | Surface-AP `EF 0002` (`DF27`, 12桁個人番号) | `{ data: base64url, media_type: "image/jp2" \| "image/jpeg" }` |
| `surface_name_image`, `surface_address_image` | Surface-AP `DF25`, `DF26` | 券面記載の氏名・住所画像 (PNG) |
| `surface_public_key` | Surface-AP `DF24` (Tag `90`/`91`) | 券面署名検証用 RSA-2048 公開鍵 JWK |
| `surface_signature`, `surface_cv_cert`, `surface_issuer_info` | Surface-AP `DF28`, `EF 0004`, `EF 0003` | 券面 RSA 署名・CV 証明書・発行者情報 |
| `jpki_auth_cert`, `jpki_sign_cert`, `*_ca_cert` | JPKI-AP `EF 000A` / `0001` / `000B` / `0002` | X.509 電子証明書 (DER base64url) |
| `holder_binding_proof` | JPKI-AP `EF 0017` 署名 | 上記 2.1 の Passkey + Holder 鍵所持証明 |

> **注意**: 券面署名 (`DF28`) および CV 証明書 (`EF 0004`) の J-LIS Root CA までの完全なチェーン検証には非公開の CA 証明書が必要なため、VC には生データ・公開鍵・署名・CV 証明書を証拠項目として格納する。

### 3.2 運転免許証
- SD-JWT `vct`: `urn:jp:go:npa:drivers-license:v1`
- mDOC `docType` / `nameSpace`: `org.iso.18013.5.1.mDL` / `jp.go.npa.drivers_license.1`
- **AID**: `DF1` (`A0 00 00 02 31 01 ...`), `DF2` (`A0 00 00 02 31 02 ...`)
- **認証**: PIN1（4桁: 記載事項 `DF1/EF01`・署名 `DF1/EF07`）、PIN2（4桁: 本籍 `DF1/EF02`・顔写真 `DF2/EF01`）
- **主なクレーム (`sd.*`)**:
  - `name`, `kana_name`, `birth_date`, `address`, `issue_date`, `expiry_date`, `color_class`, `psc_name`, `license_number`, `conditions` (`DF1/EF01`)
  - `registered_domicile` (本籍: `DF1/EF02`)
  - `face_photo` (`DF2/EF01`, JPEG2000)
  - `electronic_signature` (`DF1/EF07`, `DF1/EF01 || DF1/EF02 || DF2/EF01` に対する RSA-2048 署名)

### 3.3 パスポート / ICAO 9303 ePassport
- SD-JWT `vct`: `urn:icao:9303:epassport:v1`
- mDOC `docType` / `nameSpace`: `org.icao.9303.1.mrtd` / `org.icao.9303.1`
- **AID**: `A0 00 00 02 47 10 01`
- **認証**: **PACE (ECDH-GM-AES-CBC-CMAC-256 / 128, P-256)** を優先試行し、非対応カードでは MRZ（旅券番号 + 生年月日 + 有効期限）から SHA-1 で導出した鍵による **BAC (3DES-CBC + Retail MAC)** へ自動フォールバック。認証後は ISO 7816-4 Secure Messaging (`CLA=0C`) で通信する。
- **主なクレーム (`sd.*`)**:
  - `auth_protocol` (`"PACE"` / `"BAC"`)
  - `document_number`, `issuing_state`, `nationality`, `surname`, `given_names`, `birth_date`, `gender`, `expiry_date` (`EF.DG1`)
  - `face_photo` (`EF.DG2`, JPEG / JPEG2000)
  - `birth_place`, `personal_number` (`EF.DG11`)、`issue_date`, `issuing_authority` (`EF.DG12`)
  - `ef_dg14`, `ef_dg15`（Chip / Active Authentication 公開鍵）
  - `ef_sod`, `sod_hash_algorithm`, `sod_dg_hashes_verified`, `sod_dsc_signature_valid`（`EF.SOD` Passive Authentication 検証結果）

---

## 4. 実装ファイル一覧
- モデル・証跡発行・RSA 検証: [crates/ibis-doc-model/src/civ_dc.rs](file:///Users/masanork/repo/docs/crates/ibis-doc-model/src/civ_dc.rs)
- シートテンプレート: [crates/ibis-doc-model/src/sd_jwt_binding.rs](file:///Users/masanork/repo/docs/crates/ibis-doc-model/src/sd_jwt_binding.rs)
- カード読込 (PC/SC・APDU・BAC): [crates/ibis-office-shell/src/jpki_card.rs](file:///Users/masanork/repo/docs/crates/ibis-office-shell/src/jpki_card.rs)
- ブラウザ Passkey / WebCrypto ブリッジ: [www/sorane-webcrypto-vc.js](file:///Users/masanork/repo/docs/www/sorane-webcrypto-vc.js)
- UI パネル: [crates/ibis-office-xlsx/src/sd_jwt_panel.rs](file:///Users/masanork/repo/docs/crates/ibis-office-xlsx/src/sd_jwt_panel.rs)
