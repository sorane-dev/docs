# 日本郵便の雛形からe内容証明のDOCXを作成する

「かんたん差出し」「差出し」用の公式雛形とUTF-8の本文テキストから、新しいDOCXを作成します。横書きは `template01.docx`、縦書きは `template02.docx` を使用します。 [日本郵便の公式雛形](https://www.post.japanpost.jp/service/send/domestic/web/electronic-certified-mail/download.html)

```sh
python3 scripts/compose-e-certified-mail.py template01.docx notice.txt notice.docx
```

本文テキストの改行は段落になり、空行と行頭・行末の空白も保持します。本文中の使用できない文字は行番号とともに表示します。DOCXの用紙・余白・文字方向・行グリッドや、本文以外のパッケージ部品は公式雛形の設定を保持します。既存のファイルは上書きしません。

soraneDocsで出力を開いて本文を確認し、Webゆうびんの公式プレビューで、最終文面、ページ数、差出人・宛先を確認します。日本郵便による作成環境・内容の確認が必要です。この手順は単通の本文作成を対象としています。 [日本郵便の作成規定](https://www.post.japanpost.jp/service/send/domestic/web/electronic-certified-mail/)
