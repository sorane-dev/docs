---
type: base-view
title: 自治体 FAQ データセット集約ベース（sorane-faq/0.1）
layout: table
group_by: status
columns:
  - faq_id
  - category
  - question
  - department
  - status
  - visibility
  - expires_at
  - updated_at
---

# 自治体 FAQ データセット集約ベース

各所管課の FAQ（`tax/`・`welfare/`・`resident/`）を `sorane-faq/0.1` 形式で一元集約し、以下へ単一ソースから同時出力します：
- **原課向け入出力**: 標準フォーマット互換 `.xlsx`（課別切り出し・差分インポート）
- **`soraneSites` 向け**: Schema.org `FAQPage` JSON-LD / サイト内検索＆RAG JSON インデックス
- **庁内・紙配布向け**: カテゴリ別 `.docx` / PDF ハンドブック
