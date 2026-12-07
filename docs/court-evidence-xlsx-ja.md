# 案件データから証拠説明書を作成する

`court-evidence-xlsx.py` は、案件フォルダーの `case.json` から、裁判所のXLSX雛形の入力欄に転記します。知財高裁が案内する `shouko_setsumeisho_f3.xlsx` を取得し、雛形をそのまま指定します。 [裁判所の記載要領と雛形](https://www.courts.go.jp/ip/tetuduki/form/form_syosyou_deta/index.html)

```sh
python3 scripts/court-evidence-xlsx.py ./case/case.json \
  ./shouko_setsumeisho_f3.xlsx ./case/証拠説明書.xlsx
```

案件一覧に使う `exhibits` に、証拠説明書の項目を追加します。

```json
{
  "case": "架空の売買代金請求事件",
  "evidenceStatement": {
    "caption": "架空地方裁判所 令和8年（ワ）第123号",
    "issuedOn": "2026-12-04",
    "submittedBy": "原告訴訟代理人 弁護士 確認花子",
    "sequence": 1
  },
  "exhibits": [
    {
      "number": "甲1",
      "title": "売買契約書",
      "kind": "original",
      "createdOn": "2026-04-01",
      "creator": "原告・被告",
      "purpose": "両当事者が売買契約を締結した事実",
      "notes": "",
      "original": "原本/契約書.docx",
      "forFiling": "提出用/甲001 契約書.pdf"
    }
  ]
}
```

- `kind` は `original`（原本）、`copy`（写し）、`electronic`（電磁的記録）のいずれかです。標目には書面の区分に応じて原本・写しを追記します。
- `createdOn` を日付として入力すると、雛形の表示形式で表示され、日付順に並べ替えられます。作成日が分からない場合は `null` を指定し、備考に事情を記載します。
- `甲1` や `甲001` は `甲001` に揃います。枝番を含めて号証が重複していないか、提出用ファイルが案件内に存在するか、ファイル名の先頭が号証と一致するかを確認します。
- 対応する雛形の明細欄は9件です。10件以上の場合は、対象の明細を分けて通し番号を指定し、別ファイルとして生成してください。生成時は既存の出力を上書きしません。

出力をsoraneDocsで開き、記載内容と印刷プレビューを確認します。雛形に含まれる記載例は2枚目のシートにあります。提出用PDFには1枚目の証拠説明書を選びます。

## mints・TreeeSの提出用ファイルを準備する

同じ案件データから、提出前に確認するローカルZIPを作れます。提出先は、事件の案内に従って明示します。

```sh
python3 scripts/court-evidence-xlsx.py prepare ./case/case.json ./case/mints-review.zip \
  --portal mints --statement 証拠説明書.pdf

python3 scripts/court-evidence-xlsx.py prepare ./case/case.json ./case/treees-review.zip \
  --portal treees
```

mintsでは、事前に内容を確認した証拠説明書PDFを案件フォルダーに置き、`--statement` にフォルダーからの相対パスを指定します。ZIPの `statement/` にPDFが入り、`evidence/` には「証拠」欄に添付する個別ファイルが入ります。 [mintsの証拠提出手引](https://www.courts.go.jp/assets/koshin_071031_f3jyunbi_tebiki.pdf#page=28)

TreeeSでは、`treees-form.txt` の証拠番号・証拠の表示・作成年月日・立証趣旨・原本／写し・作成者・補足事項をフォームへ転記します。電磁的記録では原本／写しを空欄にします。紙を電子化した場合等の補足は、案件データの `notes` に記録します。 [TreeeSの証拠提出手引](https://www.courts.go.jp/assets/treees_tebiki.pdf#page=32)

TreeeSの画面で「原本に代え写し（画像情報）」を選ぶ明細には、`"kind": "copy"` と `"treeesImageSubstitution": true` を指定します。指定がなければ通常の「写し」のままです。ファイルの形式からこの区分を自動で判断せず、mints用ZIPではこの指定を受け付けません。

元データも提出する場合は、対象の明細に `"includeOriginalOutside": true` を指定します。その明細の `original` が `outside-record/` に入ります。ファイル形式は、書証か電磁的記録か、および記録領域か記録外かで確認します。各ファイルのパス、サイズとSHA-256は `manifest.json` に記録されます。

提出時はZIPを展開し、個別ファイルを公式画面の該当欄へ添付します。証拠番号のファイル内表記、標目と内容の一致、秘匿処理、容量の上限は提出画面と事件の指示に沿って確認してください。
