# 標準 mdoc（COSE）＋ OS ハードウェア鍵による本人確認証跡・スマホ搭載カード統合設計

> **ステータス**: Step 1 着手（コア暗号・COSE_Encrypt0・外部署名者抽象の実装）  
> **関連ドキュメント**: [IC カードから本人確認証跡を作成・提示する](../mynumber-identity-vc.md) / [Phase 4 設計書（Web・モバイル・レシピ）](phase4-web-mobile-vc.md) / [Vault × フォーム入力支援 × VC 統合設計書](vault-form-vc-architecture.md)

---

## 1. 背景と設計原則

soraneDocs はデスクトップ（macOS / Linux / Windows）およびモバイル（Android / iOS）の双方で、物理 IC カード（マイナンバーカード・運転免許証・パスポート）およびスマホ搭載マイナンバーカード（Apple ウォレット / Google ウォレット）由来の本人確認データを扱う必要がある。

従来の `.sorid` コンテナ（`SORID\x01` / `SORID\x02`）は macOS / CLI 向けに「SD-JWT + mdoc + Holder 秘密鍵（生バイト）」を独自 AEAD ファイルへまとめて保存する設計だったが、Apple Wallet・Google Wallet・EUDI Wallet（ARF）の国際標準モデルに合わせ、**macOS を含む全プラットフォームで「標準 ISO/IEC 18013-5 mdoc（COSE）＋ OS ハードウェア鍵隔離 ＋ RFC 9052 `COSE_Encrypt0` 暗号化保管」**へ統一する。

### 確定した 4 原則

1. **クレデンシャル種別による保存境界の明確化**
   - **スマホ搭載マイナンバーカード（カード代替電磁的記録：`org.iso.23220.1.jp.mnc`）**: **非保存**。Apple ウォレット / Google ウォレットのセキュアエレメント（SE）内原本を複製・再 VC 化せず、提示時に OS Wallet から Verifier へ直接提出する（方式 A）。
   - **物理 IC カード（マイナンバーカード・運転免許証・パスポート）**: **「いつ・どの手段で本人確認読取を行ったか」の本人確認済証**（`dev.sorane.card-evidence.*`）として暗号化保存し、毎回かざす負担を避けつつ **Selective Disclosure** で必要項目のみ提示できるようにする（発行者設定がない場合は非保存の一時閲覧も可）。
   - **その他 VC（就労証明書・資格証など）**: 従来どおり Vault（`credentials/*.sd-jwt`, `*.mdoc`）に保管する。
2. **秘密鍵（Device Key）のファイル非格納・ハードウェア隔離**
   - mdoc の `MSO.deviceKeyInfo.deviceKey` には **OS ハードウェア鍵の公開鍵** だけを埋め込む。
   - 秘密鍵本体はファイルに一切書き出さず、macOS / iOS では **Secure Enclave**、Android では **AndroidKeyStore（StrongBox / TEE）** に非抽出 P-256 鍵として生成し、提示時の `DeviceAuthentication`（COSE_Sign1）署名のみを [`DeviceKeySigner`](../../crates/ibis-doc-model/src/sd_jwt_mdoc.rs) 経由で実行する。
3. **保管時の PII 暗号化は標準の `COSE_Encrypt0`（RFC 9052）**
   - ISO/IEC 18013-5 の `IssuerSigned`（CBOR / `COSE_Sign1`）は署名であって秘匿ではないため、氏名・住所・生年月日・顔写真・個人番号を含む保管物は **RFC 9052 `COSE_Encrypt0`（CBOR Tag 16, `alg = 3` / `A256GCM`）** で暗号化してアプリ保護領域へ保存する。
   - 暗号鍵は OS ハードウェア鍵（Secure Enclave / Keychain / AndroidKeyStore 生体認証保護）でラップする。
4. **レガシー `.sorid` の後方互換**
   - 既存の `.sorid`（`SORID\x01` パスフレーズ保護・`SORID\x02` Passkey PRF 保護）は読み取り・閲覧・提示の互換サポートを維持しつつ、新規発行・保管は本設計の `COSE_Encrypt0` ラップ mdoc へ移行する。

---

## 2. 全体アーキテクチャ（3 層分離）

```mermaid
flowchart TB
    subgraph L1["Layer 1: クレデンシャル表現（標準 ISO/IEC 18013-5 mdoc）"]
        Phys["物理カード本人確認済証<br/>dev.sorane.card-evidence.{mynumber,jpdl,mrtd}.1<br/>(IssuerSigned CBOR / COSE_Sign1)"]
        MobileID["スマホ搭載マイナンバーカード（非保存）<br/>org.iso.23220.1.jp.mnc<br/>(Apple Wallet / Google Wallet SE 原本)"]
        OtherVC["その他 VC（就労証明書等）<br/>Vault credentials/*.sd-jwt, *.mdoc"]
    end

    subgraph L2["Layer 2: ハードウェア鍵隔離（DeviceKeySigner）"]
        SE["macOS / iOS: Secure Enclave<br/>(kSecAttrTokenIDSecureEnclave + Touch/Face ID)"]
        AKS["Android: AndroidKeyStore<br/>(StrongBox / TEE + 生体認証)"]
        Fallback["Linux / Windows / Test:<br/>OS キーチェーン / ソフトウェアフォールバック"]
    end

    subgraph L3["Layer 3: 保管時暗号化（RFC 9052 COSE_Encrypt0）"]
        Store["COSE_Encrypt0 (Tag 16, A256GCM)<br/>protected: {1: 3}, unprotected: {4: kid, 5: iv}<br/>external_aad: sorane-docs:mdoc-store:v1"]
    end

    Phys --> Store
    Phys -. "公開鍵のみ MSO.deviceKeyInfo に焼込" .-> L2
    L2 -->|"DeviceAuthentication COSE_Sign1 署名"| Present["OpenID4VP 1.0 提示層"]
    MobileID -->|"方式 A: Verifier セッション束縛"| Present
    OtherVC -->|"dcql_query 複数クレデンシャル合成"| Present
```

---

## 3. クレデンシャル保管フォーマット（RFC 9052 `COSE_Encrypt0`）

物理カード読取後の本人確認済証は、平文の `IssuerSigned` CBOR バイト列をそのまま保存せず、以下の RFC 9052 `COSE_Encrypt0` 構造に包んで保存する。

```text
CBOR Tag 16 (COSE_Encrypt0) [
  protected:   bstr .cbor { 1: 3 }              ; alg = A256GCM (RFC 9052 Table 10)
  unprotected: { 4: bstr(kid), 5: bstr(iv_12) } ; 鍵識別子 + 96-bit ランダム IV
  ciphertext:  bstr                             ; AES-256-GCM(key, iv, aad = Enc_structure, pt = IssuerSigned CBOR)
]

Enc_structure = [
  "Encrypt0",
  bstr(protected),
  bstr("sorane-docs:mdoc-store:v1")             ; ドメイン分離用 external_aad
]
```

- **なぜ `IssuerSigned` のみで完結できるか**:
  - 従来の `.sorid` はプレビュー用に SD-JWT を重複保存していたが、[`parse_issuer_signed_mdoc`](../../crates/ibis-doc-model/src/sd_jwt_mdoc.rs) により `IssuerSigned`（CBOR）から直接クレーム・MSO ダイジェスト検証結果・有効期限・`deviceKey`・`x5chain` を抽出できる。
  - これにより 1 つの標準 mdoc から **閲覧（個人番号・顔写真は既定マスク）** と **選択的開示 `DeviceResponse` 生成** の双方を賄える。

---

## 4. スマホ搭載マイナンバーカードとの統合（方式 A：分離ウォレット・セッション束縛）

スマホ搭載マイナンバーカード（iPhone: Apple ウォレット / Android: Google ウォレット）は、端末 SE 内の mdoc 原本が Verifier の公開鍵（HPKE / JWE）および `SessionTranscript`（Verifier の `origin` / `client_id` / `nonce`）に束縛されて出力されるため、soraneDocs が中身を復号・保存せずとも次の流れで他の VC と束ねて提示できる。

```mermaid
sequenceDiagram
    participant Verifier as 提出先 (Verifier)
    participant OSWallet as OS Wallet / SE (org.iso.23220.1.jp.mnc)
    participant Docs as soraneDocs (Vault VC / 本人確認済証 mdoc)

    Verifier->>Docs: 1. 提出要求 (tx_id, client_id, nonce, dcql_query)
    Note over Docs: org.iso.23220.1.jp.mnc はローカル保存を探さず<br/>OS Wallet / Digital Credentials API へ委譲
    Docs->>OSWallet: 2a. Verify with Wallet (iOS) / Credential Manager DC API (Android)
    OSWallet-->>Verifier: 2b. 暗号化 mdoc DeviceResponse (SE DeviceAuth + IACA→DS→MSO)
    Docs-->>Verifier: 3. 他 VC (SD-JWT+KB / mdoc) を同一 client_id / nonce・tx_id で direct_post
    Note over Verifier: 同一セッションで両方検証・属性突合して受理
```

- **Android での発展形**: OpenID4VP 1.0 の複数クレデンシャル `dcql_query`（`credentials` 配列＋`credential_sets`）と Credential Manager Holder API により、同一トランザクション内でのマルチクレデンシャル提示へ段階的に統合できる。
- **iOS での考慮**: Safari 26 / `IdentityDocumentServices` は `org-iso-mdoc`（ISO 18013-7 Annex C）中心であり、Apple ウォレットの Verify with Wallet API も Apple 審査付き Entitlement とサーバ復号が前提のため、方式 A（セッション束縛）を共通ベースラインとする。

---

## 5. 段階的実装ロードマップ

| ステップ | スコープ | 主な変更対象 | 完了条件 |
| :--- | :--- | :--- | :--- |
| **Step 1（実装済）** | コア暗号・外部署名者抽象・`COSE_Encrypt0` 保管基盤・設計書 | `crates/ibis-doc-model/src/{sd_jwt_mdoc.rs, civ_dc.rs}`, `crates/ibis-office-shell/src/cose_mdoc_store.rs`, `docs/design/mdoc-hardware-wallet-architecture.md` | 公開鍵のみでの mdoc 発行、外部 `DeviceKeySigner`（DER→raw 変換含む）による `DeviceResponse` 署名＆検証、`IssuerSigned` 直接パース、`COSE_Encrypt0` 暗号化／復号・改ざん検知の全テストが通過すること |
| **Step 2（実装済）** | Android / iOS 物理カード NFC 配線 ＋ ハードウェア鍵ブリッジ | `apps/android/src/dev/sorane/docs/IbisActivity.java`, `apps/ios/main.m`, `crates/gpui-{android,ios}/`, `crates/ibis-office-shell/src/{mobile_card_scan.rs, card_evidence.rs, read_file.rs, structured_code_view.rs, start_view.rs, mobile_viewer.rs}` | モバイル UI から物理 3 カードを NFC 読取し、OS ハードウェア鍵に紐づく `COSE_Encrypt0` mdoc として保存（または非保存一時閲覧）→ 閲覧・選択的開示 VP 生成ができること |
| **Step 3（実装済）** | macOS 版の Secure Enclave + `COSE_Encrypt0` 統一 ＋ 複数 VC DCQL 束ね提示 | `crates/ibis-office-shell/src/{card_evidence/passkey_mac.m, cose_mdoc_store.rs, card_scan_dialog.rs, card_presentation_dialog.rs}`, `crates/ibis-doc-service/src/{wallet_dcql.rs, tools_wallet.rs}`, `crates/ibis-doc-model/src/sd_jwt.rs` | macOS 新規保存を Secure Enclave + `COSE_Encrypt0` へ統一（`.sorid` 読込・提示互換維持）、OpenID4VP 1.0 複数クレデンシャル DCQL・`credential_sets`・mDOC `deviceSignature` 検証・方式 A 分割のテストが通過すること |

