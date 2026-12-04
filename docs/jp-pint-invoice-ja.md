# XLSXからJP PINT請求書を作る

国内向けの円建て商用請求書をUBL XMLへ変換できます。XLSXを開いて「ファイル → 書き出し → JP PINT請求書」を選びます。開発用CLIからも生成できます。

```sh
cargo run --locked -p ibis-formats --bin ibis-jp-pint -- invoice.xlsx invoice.xml
```

## 入力するシート

**Invoice** の A 列に項目名、B 列に値を入力します。見出し行は不要です。

| 項目名 | 入力例 |
| --- | --- |
| `number` | `SYN-001` |
| `issue_date` | `2026-12-04` |
| `due_date` | `2026-12-31` |
| `period_start` | `2026-11-01` |
| `period_end` | `2026-11-30` |
| `seller_name` | 合成商事 |
| `seller_registration` | `T1234567890123` |
| `buyer_name` | 合成物産 |
| `buyer_endpoint` | `3210987654321` |
| `tax_rounding` | `floor`（切捨て）、`half-up`（四捨五入）、`ceil`（切上げ）のいずれか |

**Lines** の第1行に次の見出しを置き、第2行から明細を入力します。

| item | quantity | unit_price_jpy | tax_rate |
| --- | ---: | ---: | ---: |
| 備品 | 1 | 105 | 10 |
| 飲料 | 1 | 107 | 8 |
| 非課税品 | 1 | 25 | 0 |

日付は ISO 形式の文字列で入力します。数量と税抜単価は整数です。数量の単位は個（H87）です。
税率は10、8、0を入力します。0は非課税（E）を表します。税額は税区分ごとの小計に対して1回丸めます。
数式のあるセル、指定外の列・項目、無効な値はエラーになります。
対応範囲はJP PINT Standard Invoiceの請求書（380）、JPY、国内の0188事業者です。値引き、前払、返品、修正請求書、外貨、配送は今後の範囲です。

生成したXMLは、交換先へ送る前に、[OpenPeppolのJP PINT 1.1.3の配布資産](https://docs.peppol.eu/poac/jp/pint-jp/)にある共通・日本向けの両方のSchematronで検証できます。元のXLSXには入力明細が残ります。
