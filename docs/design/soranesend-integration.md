# soraneDocs と soraneSend の連携設計

soraneDocs は申請書の作成、入力支援、提出前の検証、提出する内容のプレビューを担当する。soraneSend は宛先の解決と検証、暗号化、配送、受領証の取得と検証を担当する。配信プロトコル、リレー、SDK、スキーマ、形式仕様は [sorane-dev/send](https://github.com/sorane-dev/send) を参照する。

学校書類の業務ペイロードと検証、OID4VP の Direct Post、文書のローカル事前検査は Docs 側に置く。Spot の現行フォームと `/api/relay/v1` は、受け付けを移行するまで現行実装を使う。

## soraneSpot のフォーム回収

soraneSpot は、フォームを配布し、インストール不要のブラウザーで回答を集める入口とする。soraneSend リポジトリに Spot の配布・受付と SDK の管理を寄せる構成を候補とする。公開ホスト名 `spot.sorane.dev` は継続できる。Docs は Send SDK 経由で、権限のある担当者が回収した回答を取り込み、検証し、名簿や帳票へ反映する。Web の Spot は TypeScript SDK、Docs デスクトップは Rust SDK を想定する。

| 用途 | 受付の設計 |
| --- | --- |
| 避難所名簿のような一方向の回収 | 帳票ごとに受付先を固定し、アカウント登録なしで提出する。保存済みの配布情報でオフライン入力を続けられるようにし、同じ暗号化済み回答を QR とオンライン経路で届けた場合も、一つの回答に集約する。 |
| 受付後に確認や差し戻しが必要な手続き | soraneSend の `Invite` や `Knock` を使い、提出者ごとの返信先を持つチャネルへ進む。本人確認が必要な手続きでは窓口ポリシーを適用する。 |

Spot v1 は短い `spot1:` 封筒、端末内キュー、QR 受け渡しを備える。Send の現行 Web 版には、フォーム受付全体を置き換える操作フローが揃っていない。Docs が生成した合成データの `spot1:` 封筒を Send の TypeScript 実装で復号し、封筒 ID が一致することを確認した。次は互換リレーから SDK で回答を回収し、Docs で名簿を復元する一連の回帰試験を作る。移行用の Spot v1 互換処理が必要なら Send 側で管理する。新形式へ変える前に、旧 QR と受付鍵、オフライン端末の未送信回答、回線復帰時の再送、QR の収容サイズ、重複排除と受領状態を検証する。[Spot v1 の仕様](spot-relay-protocol.md) · [Send のチャネル設計](https://github.com/sorane-dev/send/blob/main/docs/design/did-management-and-social-graph-ja.md)

## 電子申請との連携

1. Docs が書類を検証し、提出書類、添付、申請種別をプレビューする。
2. 利用者が窓口を選び、Send SDK でその鍵と配信先を検証する。OID4VP の `client_id` と配信用の宛先 DID は、窓口の信頼済み設定や署名付き情報によって照合する。
3. 利用者が宛先と送信内容を確認してから送る。申請書や資格情報は URL、クリップボード、外部モデルへの入力に載せない。
4. Docs は送信した書類をローカルの受付記録に関連付ける。リレーによる保管、相手の受領、行政側の申請受付結果を別々に表示する。

最初は合成書類を使い、デスクトップで宛先確認、単一の提出、受領証の検証を通す。差し戻しと再提出は窓口側の手続き・応答形式が決まってから接続する。Web 版は Send の TypeScript 実装から公開したブラウザー向け SDK を使う。鍵へのアクセスと送信確認はクライアントごとに設計する。

## Rust SDK の配布

試作段階は `sorane-dev/send` の検証済み Git コミットを Cargo で固定する。別ワークスペースで `463642b` の `send-client` を Git 依存として解決し、macOS からローカルリレーへの合成メッセージ送信、受信・復号、受領通知まで確認した。公開版には、利用者向けの薄い `sorane-send` クレートを crates.io で配布する構成を候補とする。公開 API は宛先確認、暗号化送信、受領証検証を中心にする。Docs 側には、それを呼び出すアダプターと申請の業務ロジックを置く。

検証対象の `send-client` は `send-types`、`send-crypto`、`send-relay-core` に依存する。本番ライブラリがリレー側から利用しているのは URL とホストの検査である。これをクライアントとリレーが共有できる箇所へ移し、配布対象からリレー本体・ストレージ・CLI を分離する。crates.io 向けパッケージの実行時依存も同レジストリで解決できるようにし、CI で外部利用者と同じ配布物をビルドする。現状の `cargo publish -p send-client --dry-run` は、crates.io に `send-crypto` が見つからず停止する。公開前にライセンス、MSRV、対応 OS、公開 API のバージョン方針を明記する。[Cargo の依存関係仕様](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html#local-paths-in-published-crates)

## 旧リレーの運用切り替え

旧 Docs リレーの `/api/delivery/v1` と独立した Send リレーは異なるストレージを参照する。旧 URL の利用状況と保持すべきデータを調べ、利用者に新しい配信先を案内し、必要なデータの移行または保全を決めてから切り替える。署名済み Manifest の URL やレコードは、旧 URL の転送だけで移行できない。Spot と共有している Durable Object の名前と SQLite の既存データを保全する。
