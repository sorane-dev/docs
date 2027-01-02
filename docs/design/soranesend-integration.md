# soraneDocs と soraneSend の連携設計

soraneDocs は申請書の作成、入力支援、提出前の検証、提出する内容のプレビューを担当する。soraneSend は宛先の解決と検証、暗号化、配送、受領証の取得と検証を担当する。配信プロトコル、リレー、SDK、スキーマ、形式仕様は [sorane-dev/send](https://github.com/sorane-dev/send) を参照する。

暗号化文書の帯域外パスワード受け渡し（`sorane.docs.key_handoff.v1`）と多層情報漏洩対策の設計は [soraneDocs 情報漏洩対策・高エントロピー暗号化・鍵受け渡し設計](document-leak-prevention-and-key-handoff.md) を参照する。

学校書類の業務ペイロードと検証、OID4VP の Direct Post、文書のローカル事前検査は Docs 側に置く。Spot の現行フォームと `/api/relay/v1` は、受け付けを移行するまで現行実装を使う。

版付き規則セット（FedRAMP CR26 等）の決定記録・証拠バンドル manifest と `soraneSend` 提出物・受領証（`sorane.send.compliance_submission.v1` / `sorane.send.compliance_receipt.v1`）の束縛設計については [版付き規則セット・決定記録・証拠バンドル・受領証アーキテクチャ (CR26 PoC)](versioned-ruleset-decision-evidence-cr26.md) を参照する。

## soraneSpot のフォーム回収

soraneSpot は、フォームを配布し、インストール不要のブラウザーで回答を集める入口とする。soraneSend リポジトリに Spot の配布・受付と SDK の管理を寄せる構成を候補とする。公開ホスト名 `spot.sorane.dev` は継続できる。Docs は Send SDK 経由で、権限のある担当者が回収した回答を取り込み、検証し、名簿や帳票へ反映する。Web の Spot は TypeScript SDK、Docs デスクトップは Rust SDK を想定する。

| 用途 | 受付の設計 |
| --- | --- |
| 避難所名簿のような一方向の回収 | 帳票ごとに受付先を固定し、アカウント登録なしで提出する。保存済みの配布情報でオフライン入力を続けられるようにし、同じ暗号化済み回答を QR とオンライン経路で届けた場合も、一つの回答に集約する。 |
| 受付後に確認や差し戻しが必要な手続き | soraneSend の `Invite` や `Knock` を使い、提出者ごとの返信先を持つチャネルへ進む。本人確認が必要な手続きでは窓口ポリシーを適用する。 |

現行 Spot の短い回答用 QR、端末内キュー、オフライン時の受け渡しは、新しい実装でも提供する。新しい帳票、受付鍵、配布 QR で試験し、オンライン提出、オフラインでの QR 受け渡し、回線復帰後の再送から、Send SDK による回収と Docs の名簿出力まで通す。同じ暗号化済み回答を複数の経路で渡した場合は一件に集約する。旧 Spot v1 の QR・受付鍵・未送信回答の引き継ぎは移行の条件に含めない。[現行 Spot v1 の仕様](spot-relay-protocol.md) · [Send のチャネル設計](https://github.com/sorane-dev/send/blob/main/docs/design/did-management-and-social-graph-ja.md)

## 電子申請との連携

1. Docs が書類を検証し、提出書類、添付、申請種別をプレビューする。
2. 利用者が窓口を選び、Send SDK でその鍵と配信先を検証する。OID4VP の `client_id` と配信用の宛先 DID は、窓口の信頼済み設定や署名付き情報によって照合する。
3. 利用者が宛先と送信内容を確認してから送る。申請書や資格情報は URL、クリップボード、外部モデルへの入力に載せない。
4. Docs は送信した書類をローカルの受付記録に関連付ける。リレーによる保管、相手の受領、行政側の申請受付結果を別々に表示する。

最初は合成書類を使い、デスクトップで宛先確認、単一の提出、受領証の検証を通す。差し戻しと再提出は窓口側の手続き・応答形式が決まってから接続する。Web 版は Send の TypeScript 実装から公開したブラウザー向け SDK を使う。鍵へのアクセスと送信確認はクライアントごとに設計する。

## Rust SDK の配布

試作段階は `sorane-dev/send` の検証済み Git コミットを Cargo で固定する。`crates/sorane-send-adapter` にて `caf637b` の `send-client`・`send-crypto`・`send-types` を Git 依存として接続し、`KeyHandoffEnvelope`（`sorane.send.docs_submission.v1`）を `AgilityPolicy::cnsa2_strict()`（`ML-DSA-87` + `ML-KEM-1024`）下で COSE Sign-then-Encrypt 封緘・開封する回帰テスト、および `ComplianceReceiptCredential`（W3C VC v2.0 + COSE_Sign1、規則セット/スキーマ/証拠バンドル SHA-256 拘束、`received` / `verified` / `formally_submitted` 3 段階分離）の発行・検証ブリッジ回帰テストを通している。公開版には、利用者向けの薄い `sorane-send` クレートを crates.io で配布する構成を候補とする。公開 API は宛先確認、暗号化送信、受領証検証を中心にする。Docs 側には、それを呼び出すアダプターと申請の業務ロジックを置く。

検証対象の `send-client` は `send-types`、`send-crypto`、`send-relay-core` に依存する。本番ライブラリがリレー側から利用しているのは URL とホストの検査である。これをクライアントとリレーが共有できる箇所へ移し、配布対象からリレー本体・ストレージ・CLI を分離する。crates.io 向けパッケージの実行時依存も同レジストリで解決できるようにし、CI で外部利用者と同じ配布物をビルドする。現状の `cargo publish -p send-client --dry-run` は、crates.io に `send-crypto` が見つからず停止する。公開前にライセンス、MSRV、対応 OS、公開 API のバージョン方針を明記する。[Cargo の依存関係仕様](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html#local-paths-in-published-crates)

## 旧リレーの運用切り替え

Docs の旧配信 API `/api/delivery/v1` は終了する。新規配信は独立した Send リレーを使う。旧 URL の転送や旧データの移行を切り替えの条件に含めない。現在の Spot が使用する Durable Object の構成と保存済みデータは、Docs の配信 API の終了とは別に管理する。

## 暗号アジリティーと PQC 連携方針

`sorane-dev/send`（`crates/send-crypto` および `protocol/crypto-agility.ts`）は、すでに `AgilityPolicy`（`preferred` / `allowed` / `verify-only` / `denied`）、`ML-DSA-65` / `ML-DSA-87`、`ML-KEM-1024`、soraneSpot `COSE_Encrypt0` 向けの `X-Wing` ハイブリッド KEM、および CNSA 2.0 厳格プロファイルを実装済みである（[crypto-agility-and-fire-drill-ja.md](https://github.com/sorane-dev/send/blob/main/docs/design/crypto-agility-and-fire-drill-ja.md)）。

この所有境界に基づき、暗号アジリティーと PQC 対応は次のように分担する。

- **soraneSend 側が担う領域**: 配信封筒・Spot `COSE_Encrypt0` の `X-Wing` / `ML-KEM-1024` 化、リレー・レシートの `ML-DSA` 署名、`AgilityPolicy` による暗号ライフサイクル制御、OID4VP JAR / ホルダー鍵束縛の PQC 対応。Docs 側の旧 `/api/relay/v1`（[`www/spot/cose-envelope.ts`](../../www/spot/cose-envelope.ts)）には独自の PQC KEM を重複実装せず、Send SDK への移行によってこれらを取り込む。
- **soraneDocs 側が担う領域**:
  - アプリ更新マニフェスト（[`crates/ibis-office-updater/src/signed_manifest.rs`](../../crates/ibis-office-updater/src/signed_manifest.rs)）の `Ed25519+ML-DSA-65` ハイブリッド署名検証と `alg` ダウングレード防止。
  - PDF CMS 署名・検証（[`crates/ibis-pdf/src/signature_cms.rs`](../../crates/ibis-pdf/src/signature_cms.rs)、[`signing.rs`](../../crates/ibis-pdf/src/signing.rs)）の `ML-DSA-87` / 任意ハッシュ範囲への対応。
  - VC 発行基盤（[`crates/sorane-vc/src/sd_jwt.rs`](../../crates/sorane-vc/src/sd_jwt.rs) の `JwsSigner`）とクロスデバイス QR エンベロープ（[`www/sorane-webcrypto-vc.ts`](../../www/sorane-webcrypto-vc.ts) の `v: 2` HKDF-SHA256 導出）のアルゴリズム抽象化。

