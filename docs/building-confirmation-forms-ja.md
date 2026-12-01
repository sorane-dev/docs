# 建築確認申請の共通物件データと様式一括生成

国土交通省の建築確認（令和7年4月 4号特例縮小・省エネ基準適合義務化、令和8年4月 確認申請書等の様式改正）に対応し、単一の物件データから複数の法定様式・添付書類へ一括差し込みおよび検証を行うための設計と試作手順をまとめます。

## 対象様式と役割分担

| 様式 | 形式 | 主な利用場面 | 連携方式 |
| :--- | :--- | :--- | :--- |
| 確認申請書（第一〜六面）・建築計画概要書・委任状 | DOCX | 自治体・検査機関配布の Word 様式への転記、補正時の再出力 | `docx_form`（[form-template-ja.md](form-template-ja.md)） |
| 建築工事届（施行規則第40号様式・令和7年1月着工以降対応） | XLSX | 電子申請時の統計提出用 Excel（結合セル・入力規則・印刷範囲保持） | セル番地マッピング + Prefill（[employment-certificate-xlsx-ja.md](employment-certificate-xlsx-ja.md) と同型） |
| 省エネ仕様基準 仕様表 | XLSX | 木造戸建て住宅等の仕様基準適合確認（UA値・ηAC値・地域区分等） | セル番地マッピング + Prefill + A4/A3 印刷確認 |

## 共通物件データスキーマ

[building.schema.json](../scripts/building-confirmation/building.schema.json) で以下の項目を定義しています。

- `application`: 申請区分（`new` / `amendment`）、提出先、提出日
- `applicant`: 建築主の氏名・住所
- `designer`: 建築士区分（一級/二級/木造）、登録番号、氏名、事務所名
- `site`: 敷地の地名地番、用途地域、防火地域区分、敷地面積（m²）
- `building`: 建物名称、主要用途コード（5桁）・用途名、工事種別、構造、地上/地下階数、建築面積、延べ面積、最高高さ、着工・完了予定日、工事費予定額（千円）
- `energy`: 適合確認区分（仕様基準/標準計算/省エネ適判）、地域区分（1〜8）、UA値、ηAC値

検証では型・列挙値に加え、着工日 ≦ 完了予定日などの項目間整合性も検査します。

## 実行と検証コマンド

合成フィクスチャ（[test/fixtures/building-confirmation/](../test/fixtures/building-confirmation/README.md)）を使った確認手順は次のとおりです。

```sh
# 1. 共通物件データのバリデーション
python3 scripts/building-confirmation/pilot.py validate \
  test/fixtures/building-confirmation/sample-building.json

# 2. docx_form 用 record.json の生成
python3 scripts/building-confirmation/pilot.py to-docx-record \
  test/fixtures/building-confirmation/sample-building.json \
  /tmp/confirm-record.json

# 3. 建築工事届 XLSX への Prefill と抽出突合
python3 scripts/building-confirmation/pilot.py prefill-xlsx \
  test/fixtures/building-confirmation/work-notification-template.xlsx \
  test/fixtures/building-confirmation/sample-building.json \
  scripts/building-confirmation/work_notification_mapping.json \
  /tmp/work-notification-filled.xlsx

python3 scripts/building-confirmation/pilot.py extract-xlsx \
  /tmp/work-notification-filled.xlsx \
  scripts/building-confirmation/work_notification_mapping.json

# 4. 単体テストの実行
python3 -m unittest discover -s scripts/building-confirmation -p "test_*.py"
```

## 運用上の留意点

- **様式改定への追従**: 自治体・特定行政庁や指定確認検査機関ごとにセル位置や独自様式が異なるため、改定版を適用する際は `work_notification_mapping.json` / `energy_spec_mapping.json` のセル番地と見出しを照合したうえで運用してください。
- **実在サンプルの非公開**: 実際の建築確認申請書や図面 PDF は Git 管理対象に含めず、リポジトリ内の回帰テストには合成フィクスチャのみを使用します。
