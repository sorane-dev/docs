# ICBA 建築行政共用データベース XML ブリッジ仕様

住宅 CAD や「確認申請プログラム」が出力する確認申請データ（ICBA 建築行政共用データベースシステム インターフェース規定準拠の XML）と、共通物件データ JSON・Word/Excel 様式（建築工事届・省エネ仕様表等）を相互連携するためのブリッジ仕様です。

## 連携パイプライン

```text
CAD / 確認申請プログラム (ICBA XML)
        │
        ▼  icba_xml.py from-xml / bridge-xlsx
共通物件データ JSON (building.schema.json)
   ├──▶ 確認申請書・建築計画概要書 (DOCX / docx_form)
   ├──▶ 建築工事届 第40号様式 (XLSX Prefill)
   └──▶ 省エネ仕様基準 仕様表 (XLSX Prefill)
```

## 主なコマンド

```sh
# 1. XML → 共通物件 JSON 変換（スキーマ検証付き）
python3 scripts/building-confirmation/icba_xml.py from-xml \
  test/fixtures/building-confirmation/sample-icba-application.xml \
  /tmp/building.json

# 2. 共通物件 JSON → XML 書き出し
python3 scripts/building-confirmation/icba_xml.py to-xml \
  test/fixtures/building-confirmation/sample-building.json \
  /tmp/application.xml

# 3. 補正前後の XML 項目差分比較
python3 scripts/building-confirmation/icba_xml.py diff \
  /tmp/before.xml /tmp/after.xml

# 4. XML から直接 建築工事届 XLSX を生成
python3 scripts/building-confirmation/icba_xml.py bridge-xlsx \
  test/fixtures/building-confirmation/sample-icba-application.xml \
  test/fixtures/building-confirmation/work-notification-template.xlsx \
  scripts/building-confirmation/work_notification_mapping.json \
  /tmp/work-notification-from-xml.xlsx
```

## 実環境 XSD 適用時の拡張ポイント

- 本 PoC では共通物件データと 1:1 対応する論理 XML 構造（[icba_xml.py](../scripts/building-confirmation/icba_xml.py)）を対象にしています。
- 実際の ICBA インターフェース規定書（XSD 版数ごと）に接続する際は、XSD 要素名・コード表（用途コード・構造コード・防火区分）のマッピングテーブルを差し替えることで既存の DOCX/XLSX ブリッジをそのまま流用できます。
