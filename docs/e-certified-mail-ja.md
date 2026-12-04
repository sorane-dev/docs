# e内容証明の差出し前にファイルを点検する

初回の差出しには、Webゆうびんでの利用登録と支払方法の準備が必要です。料金後納を使う場合は、日本郵便の案内で事前承認の条件を確認します。登録・支払い・差出しは日本郵便の公式画面で行います。 [日本郵便の利用手順](https://www.post.japanpost.jp/service/send/domestic/web/electronic-certified-mail/) · [料金後納の案内](https://www.post.japanpost.jp/question/electronic-certified-mail/)

日本郵便から、横書き・縦書き・差込差出しのうち使用する DOCX 雛形を取得します。差込差出しの場合は同じ ZIP に入っている `template03.csv` も使います。soraneDocs で編集した DOCX は別名で保存し、編集前の雛形と比較します。 [日本郵便の雛形と操作説明書](https://www.post.japanpost.jp/service/send/domestic/web/electronic-certified-mail/download.html)

```sh
python3 scripts/check-e-certified-mail.py notice.docx --document-template template01.docx
```

差込差出しでは、利用した DOCX 雛形に加えて CSV 雛形も指定します。

```sh
python3 scripts/check-e-certified-mail.py notice.docx \
  --document-template template03_A4縦.docx --csv recipients.csv --csv-template template03.csv
```

DOCX は各セクションの用紙サイズ・余白・文字方向、本文の図・表などの要素、JIS X 0208で表せない文字の候補を調べます。CSV は Shift-JIS として読み込み、列数、先頭20列のヘッダー、件数、郵便番号の桁を確認します。検査結果には段落や列の位置を表示します。終了コードは、検査範囲で指摘なしが 0、指摘ありが 1、入力の読み取りエラーが 2 です。

差出前は、Webゆうびんの公式画面で、差し込まれた各宛先の文面とページ数を確認します。このスクリプトには組版・文字サイズ・装飾の検査、DOCX の差し込みフィールドと CSV 列の照合、CSV の個別項目規則の検査は含まれていません。 [日本郵便の作成規定](https://www.post.japanpost.jp/service/send/domestic/web/electronic-certified-mail/)


差出し後は、実際にアップロードしたDOCX・CSV、受付や追跡の情報、返送された謄本を案件フォルダーに保存します。配達証明を申し込んだときは、届いた証明書も同じ場所で管理できます。 [日本郵便の配達証明の説明](https://www.post.japanpost.jp/question/664.html)
