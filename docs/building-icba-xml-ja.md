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

## 対応 XSD 版と項目・コードマッピング

| XSD 版 (`--xsd-version` / `xsd_version`) | 名前空間 / ルート要素 | 用途 |
| --- | --- | --- |
| `synthetic-v1` (既定) | `urn:icba:kenchiku:shinsei:v1` / `ConfirmationApplication` | 共通物件データと 1:1 対応する合成 XML |
| `icba-2025-v1` | `urn:icba:kenchiku:shinsei:2025:v1` / `KenchikuKakuninShinsei` | 2025年4月改正対応の建築確認申請・建築工事届・省エネ仕様基準マッピング |

### `icba-2025-v1` の対象様式・コード表

- 対象様式: 確認申請書（建築物）、建築工事届（第40号様式）、省エネ仕様基準 仕様表
- 主なコード表マッピング:
  - 申請種別 (`ShinseiShubetsuCode`): `01` → `new`、`02` → `amendment`
  - 設計者資格 (`ShikakuCode`): `1` → `一級`、`2` → `二級`、`3` → `木造`
  - 防火地域 (`BokaChiikiCode`): `00` → `指定なし`、`01` → `防火地域`、`02` → `準防火地域`
  - 工事種別 (`KojiShubetsuCode`): `1` → `新築`、`2` → `増築`、`3` → `改築`、`4` → `移転`
  - 構造 (`KozoCode`): `01` → `木造`、`02` → `鉄骨造`、`03` → `鉄筋コンクリート造`、`04` → `鉄骨鉄筋コンクリート造`
  - 省エネ判定方法 (`ShoeneHanteiMethodCode`): `1` → `仕様基準`、`2` → `標準計算`、`3` → `省エネ適判`
- 対象の版・要素・コードに一致しない場合は暗黙のフォールバックを行わず、未対応の版・要素名・コード値を含むエラーを返します。
- 実申請ソフトでの交換確認が未実施の項目（別紙・工作物・昇降機・設備詳細等）は対象外であり、確認結果が得られた段階で対応範囲を更新します。

