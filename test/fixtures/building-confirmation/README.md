# 建築確認申請 合成フィクスチャ

国土交通省の建築確認手続き（確認申請書・建築計画概要書、建築工事届 第40号様式、省エネ仕様基準 仕様表）を模した合成サンプルです。すべての氏名・事務所名・地名地番・登録番号は架空であり、実在の建築物や個人は含まれません。

- `sample-building.json`: 共通物件データスキーマ（`scripts/building-confirmation/building.schema.json`）に準拠した架空物件データ
- `confirm-application-template.docx`: `ibis.form.<ID>` プレーンテキストコンテンツコントロール付きの合成確認申請書・概要書テンプレート
- `confirm-application-form.json`: `docx_form` 互換のフォーム定義（`templateSha256` 付き）
- `confirm-application-record.json`: `sample-building.json` から生成した `docx_form` 差し込み用データ
- `work-notification-template.xlsx`: 建築工事届（第四十号様式・令和7年1月着工以降対応）模擬 XLSX テンプレート
- `energy-spec-template.xlsx`: 省エネ仕様基準 仕様表（木造戸建て住宅用）模擬 XLSX テンプレート

ライセンス: AGPL-3.0-only
