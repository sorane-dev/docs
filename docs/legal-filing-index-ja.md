# 提出書類と裁判例の参照を案件フォルダーで確認する

soraneDocsで開く案件フォルダーに、委任状・準備書面・証拠説明書・提出控えを置きます。証拠の原本と提出用の複製には個別のファイル名を付けます。裁判例は入手したPDFと出典URLを記録します。 [裁判所の証拠提出手引](https://www.courts.go.jp/assets/koshin_071031_f3jyunbi_tebiki.pdf#page=28) · [裁判例検索](https://www.courts.go.jp/hanrei/search1/index.html)

次のような `case.json` を同じフォルダーに保存します。名称と事件番号は架空です。引用例のURL、ページ、文言は利用する裁判例に合わせて入力します。

```json
{
  "case": "架空の売買代金請求事件",
  "documents": [
    {"role": "訴訟委任状", "file": "委任状.pdf"},
    {"role": "訴状", "file": "訴状.pdf"},
    {"role": "証拠説明書", "file": "証拠説明書.pdf"},
    {"role": "提出控え", "file": "提出控え.pdf"}
  ],
  "exhibits": [
    {
      "number": "甲1",
      "title": "売買契約書",
      "original": "原本/契約書.docx",
      "forFiling": "提出用/甲1.pdf"
    }
  ],
  "mandates": [
    {
      "id": "委任状-1",
      "principal": "架空商事株式会社",
      "agent": "代理太郎",
      "scope": "第一審での訴訟行為",
      "file": "委任状.pdf",
      "startsOn": "2026-12-04",
      "endsOn": "2027-12-03",
      "noticeReceipts": []
    }
  ],
  "citations": [
    {
      "caseNumber": "令和8年（例）第1号",
      "court": "架空地方裁判所",
      "judgmentDate": "2026-12-04",
      "file": "判例/判決.pdf",
      "sourceUrl": "https://example.com/judgment.pdf",
      "page": 1,
      "quote": "引用する文言"
    }
  ]
}
```

```sh
python3 scripts/legal-filing-index.py /path/to/case/case.json --office /path/to/ibisOffice
```

JSONの出力は、案件内の各ファイルのSHA-256と、指定ページの抽出テキストに一致した引用を表示します。ページ番号はPDF内の1始まりの番号です。URLは出典として記録し、取得済みPDFの内容を照合します。スキャンのため本文を抽出できない箇所は画像を確認してください。提出可否と原本・提出用コピーの内容の同一性は、提出する人が確認します。

委任の開始日、終了日、撤回日（任意の `revokedOn`）、届出・通知の控え（任意の `noticeReceipts`）を添えられます。`--as-of YYYY-MM-DD` を指定すると、指定日時点の記録上の期間と撤回状況を確認できます。署名、代理権、裁判所やGビズID側の登録状態の確認は、それぞれの記録・サービスから行います。
