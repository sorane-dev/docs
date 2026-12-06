---
ibis-workbook: true
---

<!-- ibis-sheet: Raw -->

# Raw

| record_id | source_ts | payload_json |
| --- | --- | --- |
| demo-001 | 2026-11-26T10:00:00Z | {"answers":{"name":"山田 太郎","birth_date":"1985-04-12","phone":"090-1111-2222","address":"東京都千代田区霞が関1-1-1","shelter":"第一小","needs":"アレルギー対応","input_helper":"","group_id":"grp-a1b2"},"verification":{"method":"self_asserted","trust_status":"unverified"},"submitted_at":"2026-11-26T10:00:00Z"} |
| demo-002 | 2026-11-26T10:02:00Z | {"answers":{"name":"山田 花子","birth_date":"2018-09-03","phone":"090-1111-2222","address":"東京都千代田区霞が関1-1-1","shelter":"第一小","needs":"","input_helper":"山田 太郎","group_id":"grp-a1b2"},"verification":{"method":"self_asserted","trust_status":"unverified"},"submitted_at":"2026-11-26T10:02:00Z"} |
| demo-003 | 2026-11-26T10:12:00Z | {"answers":{"name":"髙橋 一郎","birth_date":"1952-11-20","phone":"090-3333-4444","address":"東京都千代田区永田町2-2-2","shelter":"第二中","needs":"常備薬","input_helper":"","group_id":""},"verification":{"method":"mdoc_dc_api","trust_status":"verified"},"submitted_at":"2026-11-26T10:12:00Z"} |

<!-- ibis-sheet: 一覧 -->

# 一覧

| 記録ID | 氏名 | 生年月日 | 携帯電話番号 | 住所 | 拠点 | 要配慮事項 | 入力補助者 | グループID | 本人確認 | 提出時刻 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| record_id | answers.name | answers.birth_date | answers.phone | answers.address | answers.shelter | answers.needs | answers.input_helper | answers.group_id | verification.trust_status | submitted_at |
| <!-- xlsx-formula:{"formula":"=FILTER(Raw!A2:A1000,Raw!A2:A1000\u003c\u003e\"\",\"\")","spill":"A3"} --> | <!-- xlsx-formula:{"formula":"=SORANE.JSONTABLE(FILTER(Raw!C2:C1000,Raw!C2:C1000\u003c\u003e\"\",\"\"),B2:K2)","spill":"B3"} --> | | | | | | | | | |

<!-- ibis-sheet: 突合・抽出 -->

# 突合・抽出

| 対象氏名 | 基準氏名 | 判定 |
| --- | --- | ---: |
| <!-- xlsx-formula:{"formula":"=FILTER(一覧!B3:B1001,一覧!B3:B1001\u003c\u003e\"\",\"\")","spill":"A2"} --> | 高橋 一郎 | <!-- xlsx-formula:{"formula":"=IF(A2=\"\",\"\",SORANE.FIELDMATCH(A2#,B2,\"name\"))","spill":"C2"} --> |

<!-- ibis-sheet: 集計 -->

# 集計

| 拠点 | 人数 | 本人確認済 |
| --- | ---: | ---: |
| <!-- xlsx-formula:{"formula":"=UNIQUE(FILTER(一覧!F3:F1001,一覧!F3:F1001\u003c\u003e\"\",\"\"))","spill":"A2"} --> | <!-- xlsx-formula:{"formula":"=MAP(A2#,LAMBDA(site,IF(site=\"\",\"\",COUNTIF(一覧!F3:F1001,site))))","spill":"B2"} --> | <!-- xlsx-formula:{"formula":"=MAP(A2#,LAMBDA(site,IF(site=\"\",\"\",COUNTIFS(一覧!F3:F1001,site,一覧!J3:J1001,\"verified\"))))","spill":"C2"} --> |
