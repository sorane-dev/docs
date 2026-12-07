---
type: base-view
title: リサーチ案件一覧（サンプル）
layout: table
group_by: status
columns:
  - key: title
    label: タイトル
  - key: kind
    label: 種別
  - key: status
    label: ステータス
  - key: organization
    label: 組織・取引先
  - key: amount
    label: 予算・金額
  - key: topic
    label: トピック
  - key: tags
    label: タグ
sort:
  - key: updated_at
    dir: desc
---

# リサーチ案件一覧

このフォルダを soraneDocs で開いて Live Base View（表・カード・ボード）や Data Health・Entity Resolution をそのまま試せます。
