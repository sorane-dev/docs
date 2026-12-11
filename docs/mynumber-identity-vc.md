# IC カードから本人確認証跡を作成・提示する

Docs は PC/SC リーダーを使ってマイナンバーカード、IC 運転免許証、IC パスポートを読み取り、同じ読取結果から SD-JWT VC と mdoc の証跡を作成できます。取得した項目と提示用秘密鍵は暗号化した `.sorid` ファイルに保存します。提示時は開示する項目を確認し、取引ごとの nonce に署名した VP を生成します。

## macOS 版 Docs で読み取る

1. Docs の開始画面または **ファイル** メニューで **IC カードを読み取る…** を選び、PC/SC リーダーにカードを1枚置きます。
2. カードの種類が表示されたら、暗証番号または旅券の MRZ を入力します。将来の提出に備えて個人番号を保存する場合は **個人番号を証跡に保存する** を選びます。顔写真だけ取得するときは、照合番号 B を入力するか、本人の利用で **自分のカードの個人番号を写真の読取にだけ使う** を選びます。後者では暗証番号で読み取った個人番号を、写真を取得した後に破棄します。
3. 発行者設定、秘密鍵、証明書を格納したフォルダーを選びます。設定ファイル名が `scan.json` と異なる場合は **詳細設定を表示** から入力します。
4. **Passkey で保護して保存…** を押し、保存先フォルダーを選びます。macOS の画面で Passkey を作成または選択し、本人確認を済ませると Docs がカードを読み取り、証跡を暗号化して開きます。
5. 次回は **ファイル → 開く** から `.sorid` を選び、保存時に使った Passkey で本人確認します。

暗号化した証跡は、毎回 macOS のフォルダー選択画面で保存場所を選びます。読取画面の **詳細設定を表示** にある **Wallet フォルダーを設定…（任意）** を使うと、そのフォルダーが保存画面の初期表示になります。**Wallet フォルダーの設定を解除** で macOS の既定動作に戻ります。提示用の VP ファイルは提示ごとに保存先を選びます。

macOS 15 以降と PRF 対応の Passkey プロバイダーが必要です。配布版は `dev.sorane.docs` の Associated Domains 対応プロビジョニングプロファイルで署名し、`docs.sorane.dev` で Apple の関連付けファイルを配信します。Passkey PRF の結果からファイルごとの保護鍵を導出し、その鍵で証跡を暗号化するランダムな鍵を包みます。復号には保存時の Passkey が必要です。[Apple の Passkey 対応](https://developer.apple.com/documentation/authenticationservices/supporting-passkeys)

## 開発用カード診断ツール

文書への電子署名（初回署名・連署および `/DSS` 埋め込みを含む）には [Docs の署名画面・`sorane-card`](signature-inspection.md#sign-a-file-with-a-my-number-card)を利用できます。本人確認のためのカード登録と必要な項目の提示には [soraneSend のモバイル Wallet](https://github.com/sorane-dev/send)も利用できます。

カードリーダーや資格情報発行を試験する場合は、ソースから開発用の `sorane-card` をビルドします。

```sh
cargo build --locked -p ibis-office-shell --bin sorane-card
target/debug/sorane-card readers
target/debug/sorane-card scan scan.json identity.sorid
target/debug/sorane-card claims identity.sorid
target/debug/sorane-card present identity.sorid request.json vp.json
```

Linux では PC/SC サービスと `libpcsclite.so.1` が必要です。複数のリーダーがある場合は `readers` に表示されるリーダー名を設定してください。

### 読取と保存

`scan.json` にカード種別と証跡の発行者を指定します。発行者秘密鍵は EC P-256 の JWK、証明書は DER で、先頭の証明書の公開鍵が JWK に一致する必要があります。パスは `scan.json` のディレクトリを基準に解決します。

```json
{
  "card": "my_number",
  "issuer": "https://issuer.example",
  "issuer_jwk": "issuer-private.jwk",
  "signer_chain": ["document-signer.der", "issuer-intermediate.der"]
}
```

| `card` | 入力 | 取得する項目 |
| --- | --- | --- |
| `my_number` | 券面事項入力補助用の数字4桁 | 基本4情報。`retain_number: true` の指定と確認で個人番号を暗号化保存。`read_surface: true` で顔写真を取得。顔写真だけを指定した場合は照合番号 B を入力。`photo_with_number: true` を併用すると、本人の利用で個人番号を写真の読取に一時使用 |
| `driver_license` | 暗証番号1。 `use_license_pin2: true` で暗証番号2も使用 | 氏名、住所、免許証番号、生年月日、交付日・有効期限、条件など。暗証番号2がある場合は本籍と顔写真。対象は独立した IC 運転免許証 |
| `passport` | MRZ の旅券番号、生年月日、有効期限 | ICAO DG1 の氏名、国籍、旅券番号など。読める場合は DG2 の顔写真、DG11・DG12 の追加項目、DG14・DG15、EF.SOD |

旅券の PACE は ECDH-GM の AES-128／256 と P-256 または brainpoolP512r1 に対応します。カードが PACE を広告している場合はその認証結果を使用し、PACE を広告していない旧式の旅券では BAC を使用します。

日付項目にはカード上の表記を保持します。マイナンバーカードの生年月日は `YYYYMMDD`、免許証の日付は元号コードを含む7桁、旅券の DG1 の日付は `YYMMDD` です。

端末から PIN、MRZ、保存用パスフレーズを非表示で入力します。`.sorid` は PBKDF2-HMAC-SHA-256 と AES-256-GCM で保護されます。証跡の有効期間は読取時刻から発行者証明書の有効期限までです。

`source_assurance` はカードの読取結果を表します。旅券のデータグループのハッシュ、DSC の署名、同梱の信頼リストまでの証明書チェーンの検証が揃えば `icao_passive_authentication` になります。それ以外のカード読取は `card_read` です。VP は設定した発行者の証跡であり、検証者は発行者、証明書チェーンおよび次のプロファイルを信頼設定します。

| 証跡 | SD-JWT VC の `vct` | mdoc の `docType` と名前空間 |
| --- | --- | --- |
| マイナンバーカード | `urn:sorane:card-evidence:mynumber:1` | `dev.sorane.card-evidence.mynumber.1` |
| 運転免許証 | `urn:sorane:card-evidence:jpdl:1` | `dev.sorane.card-evidence.jpdl.1` |
| パスポート | `urn:sorane:card-evidence:mrtd:1` | `dev.sorane.card-evidence.mrtd.1` |

### 保存した証跡を閲覧する

デスクトップ版の **ファイル → 開く** から `.sorid` を選びます。コマンドラインで保存した証跡を開くときは保存時のパスフレーズを入力します。証跡の種類、発行者、有効期限、取得時の検証状態が表示されます。項目ツリーで入れ子の値を確認できます。検索や一括展開、選択項目のパスを確認するには **ツリー操作を表示** を押します。

個人番号と顔写真は開いたときに伏せられます。**個人番号を表示**、**顔写真を表示**を押すと、そのウィンドウで確認できます。閲覧に使うツリーは読み取り専用です。

### VP を作成する

Passkey で保存した証跡を Docs で開き、**提示を作成…** から検証者の要求 JSON を選びます。形式、検証者 ID、応答先 URL、開示項目を確認してください。個人番号を開示する場合は、要求の `number_purpose` に示された今回の提出目的も確認します。保存先を選んで Passkey で本人確認すると、要求ファイルの拡張子を除いた名前に `.vp.json` を付けて保存します。検証者への送信は別の操作です。

コマンドラインではパスフレーズ形式の証跡を使います。検証者から受け取った取引の値を `request.json` に指定します。`credential_id` は DCQL の credential query ID です。`claims` に指定できる名前は `claims` コマンドで確認できます。

```json
{
  "format": "mdoc",
  "credential_id": "identity",
  "client_id": "x509_san_dns:verifier.example",
  "nonce": "<検証者の nonce>",
  "response_uri": "https://verifier.example/response",
  "claims": ["name", "birth_date"]
}
```

`format` は `sd_jwt` または `mdoc` です。受領者と開示項目を端末上で確認した後、`present` が VP を含む `vp_token` の JSON 値を書き出します。SD-JWT には RFC 9901 の `kb+jwt`、mdoc には OpenID4VP 1.0 の暗号化なしリダイレクト用 SessionTranscript に結び付く `deviceSignature` を付けます。どちらの形式でも読取時刻と検証状態が含まれます。このコマンドの処理範囲は VP ファイルの作成までです。

### マイナンバーを提出する場合

個人番号を含む VP を作るには、組織の管理者など信頼できる経路で確認した検証者 ID と応答先 URL を、Docs のアプリデータ内の `ibisOffice/card-evidence/trusted-verifiers.json` に登録します。検証者から届く要求 JSON とは別のファイルです。アプリデータは `IBIS_DATA_DIR` の指定先、または macOS ではアプリが使用するホームディレクトリの `Library/Application Support` です。

```json
[
  {
    "client_id": "x509_san_dns:verifier.example",
    "response_uri": "https://verifier.example/response"
  }
]
```


コマンドラインで将来の提出に備えて個人番号を保管する場合は、`scan.json` の `retain_number` を `true` にして端末で保存を確認します。読み取った12桁は文字列として暗号化保存されます。従来の `number_purpose` を指定した読取設定でも、保存を確認すると個人番号を含む証跡を作れます。提出時は `claims` に `my_number` を追加し、`request.json` の `number_purpose` に今回の法令に基づく事務を指定します。端末で提出目的、受領者と開示項目を確認すると、番号を含む VP を作成できます。個人番号を含む出力ファイルも特定個人情報として扱ってください。[個人情報保護委員会の研修資料](https://www.ppc.go.jp/files/pdf/mynumber_kensyuu.pdf#page=18)

## 自動回帰テスト

macOS の Desktop CI では、合成カードの読取から Passkey 保護の `.sorid` を保存し、
別プロセスで開き直して SD-JWT を提示する流れを確認します。保存と提示の取り消し、誤った解除情報、
開示項目、署名と取引ごとの nonce を検証します。カードリーダー、Passkey 認証器、
OS のダイアログはテスト用の応答を使います。

```sh
cargo test --locked -p ibis-office-app --features scenarios --test scenarios -- shell::native_card_evidence_roundtrip
```

## 仕様

- [RFC 9901 Selective Disclosure for JSON Web Tokens](https://www.rfc-editor.org/rfc/rfc9901.html)
- [OpenID for Verifiable Presentations 1.0](https://openid.net/specs/openid-4-verifiable-presentations-1_0-final.html)
- [ICAO Doc 9303 Part 11 Security Mechanisms for MRTDs](https://www.icao.int/publications/documents/9303_p11_cons_en.pdf)
