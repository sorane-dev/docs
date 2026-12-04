# soraneForm の公開 Excel 様式への適合性

2026-12-04 に公開原本 5 件を取得し、[soraneForm 仕様案](soraneform-applicant.md)と既存の Binding IR で試した。5 件とも、代表的な記入欄を指定して、合成値の差分確認・別名保存・再抽出までできた。申請全体を扱うには、**記載主体と証拠、複数シートと選択欄、条件付き添付、正式な提出経路**の表現が必要になる。

## 様式ごとの確認結果

| 様式 | soraneDocs MCP で確認した動作 | 申請全体を扱うために残る要件 |
| --- | --- | --- |
| こども家庭庁 就労証明書・標準様式（2026-08-05 掲載更新） | 「標準的な様式」の発行事業所 `Z4`、本人氏名 `I19`、証明日 `AA3/AF3/AI3` を記入し再抽出。書式上の固定／変則勤務には既存の `OneOf`、選択セルには `RadioMark` を利用できる。[既存の項目対応](../employment-certificate-xlsx-ja.md) | 企業が証明する欄と保護者の No.19（`B51:AK56`）を分ける。企業側の入力・発行と、保護者側の受領・添付を別の操作にする。既存の就労マッピングは雇用形態の一部と勤務時間等を対象とする。 [公式配布元](https://www.cfa.go.jp/policies/hoiku/shugyoshomeisho) |
| 墨田区 令和9年用 教育・保育給付認定申請書兼保育施設（入所・転所）申込書 | 表の保護者氏名 `E10` を記入し再抽出。表46、裏84のフォームコントロールがあり、表の文字入力後も130件のコントロール定義と描画関連4部品がバイト一致。実際の `Check Box 1` を Binding IR の `xlsx_control` で操作すると `invalid_value`。 | 表裏の項目を1件として確認する。児童2枠・各7希望を繰り返しとして扱い、裏の外勤／自営／就学等に応じて本人ごとの添付を求める。表の令和9年表記と、裏 `A2` に残る令和6年表記を確認事項に出す。個人番号の欄、配布されている別紙の同意書、窓口の記入欄を識別する。 [公式配布元](https://www.city.sumida.lg.jp/kosodate_kyouiku/kosodate_site/azukeru/hoikuen/nyuuen/riyou_annai/a.html) |
| 千葉市 児童手当認定請求書 | 「様式第2号 （確定）」で請求者 `H8` と児童氏名2件 `E31/E34` を記入し再抽出。高校生年代までの4枠に5件を渡すと `slot_overflow` で反映を止める。大学生年代の欄は別に2枠。記載例シートと非表示の新旧対照表が同居する。 | 請求者・配偶者・児童を別の主体として表し、口座名義や条件付き項目を扱う。個人番号は対象手続と目的を確認し、モデルやログに渡さない。市が記入する※欄は除外する。郵送用の自筆・記名押印と、電子申請のマイナポータルへの案内を出し分ける。 [申請書](https://www.city.chiba.jp/kodomomirai/kodomomirai/kateishien/download.html)・[提出案内](https://www.city.chiba.jp/kodomomirai/kodomomirai/kateishien/jidouteate2.html) |
| 千葉市 子ども医療費助成受給券再交付申請書 | 子ども氏名 `Q14` と申請者氏名 `Q17` を記入し再抽出。1シートで、数式・フォームコントロールなし。再交付理由は `Q24:BZ27` 内の印刷済み文言に丸を付ける方式。 | 「紛失／汚損／その他」の論理値を持ち、紙の丸印と「その他」の補足を再現するか、手書きに残す箇所として表示する。同居／別居による住所の条件、紙提出の自筆・記名押印を案内する。 [公式配布元](https://www.city.chiba.jp/kodomomirai/kodomomirai/kateishien/download.html) |
| 福岡県 道路占用許可申請書類・様式1〜4 | 入力用シートの申請者 `C7` を記入し再抽出。「申請書」の `K10` に値が投影され、`K10` への直接適用は `blocked_target`。保存前後で、入力用以外の5シートにある数式のセル番地と式が一致。 | 入力用シート、計算結果の出力4枚、編集不可の参照シートを区別する。占用物6枠、数量の小数第2位までの扱い、日付または「許可日」を表現する。位置図・平面図・断面図・交通規制図・現況写真等の条件付き添付、窓口提出と部数を扱う。 [公式配布・提出案内](https://www.pref.fukuoka.lg.jp/contents/douroyoushiki2.html) |

### 誤記入につながるアンカーの挙動

墨田区の表シートを指定したプランに裏面を表すつもりで `申込書（裏）!C33` を渡すと、調査時のビルドはシート修飾子を使わず、**表の `C33` にある「生年月日」**を既存値として返した。この再現はプレビューまで。修正後の Binding IR はシート修飾付きの直接セルアンカーを拒否する。変換案は1シートにつき1つの `BindingSpec` とシート内 A1 参照に限定し、シート名と番地を別々に検証する。将来の複数シート対応は、申請全体を1件として確認・適用し、式や事務欄、注記、例示シートに書き込まないことを要件にする。 `owner` は既存 Binding IR の項目メタデータであり、申請者・証明者ごとの書込み権限は soraneForm 側で強制する必要がある。

## 仕様案に追加したい項目

1. **記載主体と証拠**。属性の対象者、入力する人、証明する人を表し、係の記入欄も区別する。就労の事実は勤務先が発行した資料に結び付け、保護者は受領した原本と対象者を確認して添付する。保護者自身の氏名や住所などは、本人が選んだ情報から記入候補を出せる。
2. **同じ申請に属するシートと出力**。記入シート・参照シート・印刷シートを指定する。単純な複数欄や分割日付、固定枠、別シート参照の数式を活用し、コントロールや印刷された選択肢の操作が必要な欄は、対応可否と人が記入する場所を提示する。
3. **項目を起点とした必要物**。例えば外勤を選んだ保護者には就労証明書、自営ならさらに事業を確認する資料を求める。添付の種類、対象者、件数、受け入れる形式、必要となる条件を宣言する。選択肢の判断を AI の推測だけで確定しない。
4. **手続が認める提出方法**。公式フォームへの案内、印刷・郵送・窓口、提出先が対応する場合の soraneSend を表す。提出経路ごとに、必要な本人確認、署名・押印、提出ファイル、受付の確認方法を持つ。今回の公開案内で soraneSend を受付経路として確認できた手続はなかった。

次の申請者ウォークスルーは **墨田区の保育利用申込＋勤務先から受け取った就労証明書**を候補とする。保護者氏名の候補、2人分の勤務先証明の取り違え防止、外勤のときだけの添付要求、未対応チェック欄の明示を一連で確認できる。元の様式を活用して小さく通す場合は **千葉市の再交付申請書**で、本人・子どもの区別と、紙の選択・記名に引き継ぐ項目まで確認できる。

## 検証条件と取得記録

空の XLSX を soraneDocs のローカル MCP に読み込み、手で選んだアンカーに架空値を `app_get_binding_plan` → `app_apply_binding_plan` → `app_save_document` で適用。別名ファイルを開き直して `app_get_binding_extract` で照合した。Microsoft Excel 上での表示・印刷、フォームコントロールの操作、Assistant による自動マッピングや Wallet 実機、実際の行政提出は確認範囲外。原本および検証用 XLSX は作業ディレクトリに保管し、Git への収録は下記の URL とハッシュのみ。

| 原本 | SHA-256 |
| --- | --- |
| [就労証明書 XLSX](https://www.cfa.go.jp/assets/contents/node/basic_page/field_ref_resources/8d3237c0-5ca3-4dce-85ef-5497c83505f7/f6153d79/20260804_policies_hoiku_shugyoshomeisho_16.xlsx) | `cd73f518e477d062d0eb1c8434224ae4b9340add233c68894a3e76156621a7fd` |
| [保育利用申込 XLSX](https://www.city.sumida.lg.jp/kosodate_kyouiku/kosodate_site/azukeru/hoikuen/nyuuen/riyou_annai/a.files/R9moushikomisyo.xlsx) | `27312c0967f6817eea22301b2eaaddf77e60c37b737f82c1a3b86de3dfa16c22` |
| [児童手当認定請求 XLSX](https://www.city.chiba.jp/kodomomirai/kodomomirai/kateishien/documents/youshiki2_ninteiseikyuusyo.xlsx) | `0dda27a8acd2d68d7aca7a25bd77cd2db2f8efe7881b8314b8b587dcc89f17c4` |
| [医療費助成受給券再交付 XLSX](https://www.city.chiba.jp/kodomomirai/kodomomirai/kateishien/documents/excel4.xlsx) | `20fd7f09a7c04bed4f1b08947c534a369eeb2ad2ee85a341d2887264711ddec9` |
| [道路占用許可申請 XLSX](https://www.pref.fukuoka.lg.jp/uploaded/life/819273_62902861_misc.xlsx) | `c9560423cbb9438e8d311827fb35d7fac3d08b3b1077318c3f75276a84632a7a` |

## 墨田区様式での申請者ウォークスルー

同じ公開原本を使う[申請者画面の試作](../../scripts/walkthrough-childcare-soraneform.mjs)を追加した。公開原本の XLSX を `childcare.xlsx`、標準就労証明書を `employment.xlsx` として作業用ディレクトリに置く。スクリプトは表に父・母・児童、裏に同居親族の氏名を提案し、表裏を別々の BindingSpec で適用する。裏の `C33` に記入した後、表の `C33` が元の値のままであることを再読込して確認する。

両保護者を外勤とした合成シナリオを選んだ。勤務先が作成した原本の代わりに、標準様式に架空の発行事業所、氏名と生年月日を記入した2件を試用開始時に作成する。添付選択では、証明書の氏名と生年月日を選択先の保護者と照合する。添付不足や取り違えがある状態では確認画面へ進めない。試験提出では、申請書と証明書2件を一つの ZIP にまとめて暗号化し、ZIP と各 XLSX のハッシュを受取側で照合する。

```sh
npm ci
./node_modules/.bin/tsc --target es2022 --module esnext --moduleResolution bundler \
  --lib es2022,dom,dom.iterable --strict --skipLibCheck \
  www/spot/delivery-envelope.ts www/spot/delivery-client.ts worker/delivery-relay.ts
node scripts/walkthrough-childcare-soraneform.mjs /path/to/public-blanks /path/to/ibisOffice
```

表示されたループバック URL で操作できる。自動検証には `npx playwright-core install chromium` で Chromium を用意し、上のコマンドに `--test` を付ける。試験用の ZIP は最終確認画面からダウンロードできる。元の XLSX や試験用の個別ファイルはコミットしない。

ブラウザ試作の項目対応は事前指定で、Wallet は合成プロフィールを使う。証明書の照合は対象者の取り違えを検出する試験で、勤務先による発行や本人性を検証するものではない。Excel の外勤チェックは記入せず、デモの確認画面に未記入箇所を示す。実際の申請時は別紙の同意書等も公式案内で確認する。実 Wallet、soraneDocs の Assistant 画面での変換、墨田区への正式提出は未実施。

## Assistant の変換案を承認して保存する

[ネイティブ Assistant での試行](../../scripts/capture-childcare-soraneform-proposal.mjs)では、soraneDocs で公開されている未記入の様式を開き、Assistant ソケットから依頼を送る。ローカルの固定応答プロバイダーが Assistant の実際の `xlsx_get_cells` で表の `C9` と裏の `B31` を読み取り、確認用の表と JSON を返す。原本のハッシュを照合し、Assistant の返答から取り出した JSON だけを新しいファイルへ保存する。LLM の推論品質はこの試験の対象外。

```sh
node scripts/capture-childcare-soraneform-proposal.mjs \
  /path/to/public-blanks/childcare.xlsx /path/to/new-proposal.json /path/to/ibisOffice
node scripts/walkthrough-childcare-soraneform.mjs \
  /path/to/public-blanks /path/to/ibisOffice --proposal /path/to/new-proposal.json
```

承認画面はローカルのブラウザ試作にあり、実原本の見出しとセル位置を提案と並べる。試験応答は父氏名の位置を意図的に `E11` とし、修正前は保存を拒否、結合範囲の左上 `E10` に直して承認できることを確認する。裏面の項目に表シートを指定した場合も拒否する。申請者が承認できる範囲はこの版で確認済みの4欄。事務・個人番号欄は含めず、外勤チェックは手入力と表示する。

承認すると、新しい soraneForm JSON を作業フォルダーに保存する。画面からダウンロードでき、「開き直して記入候補を確認する」で保存済みファイルと原本の版を照合して、表裏の記入と提出に使用する。提出用メタデータの `template_sha256` は承認・再読込した JSON を指す。自動検証では2番目のコマンドで `--proposal` の前に `--test` を指定すると、位置・シートの修正、保存と再読込、添付、試験提出と受取側の照合を通す。
