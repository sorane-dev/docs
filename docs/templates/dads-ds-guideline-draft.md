---
design_system: dads
doc_template: ds-guideline
ds_number: DS-000.1
series: デジタル社会推進標準ガイドライン
title: ○○システム ユーザビリティ要件仕様書（素案）
subtitle: Usability Requirements Specification (Working Draft)
date: 2026年（令和8年）6月1日
organization: デジタル庁 サービスデザイン検討ワーキンググループ
normative_status: Normative
status: draft
version: "v0.3"
draft_label: "DRAFT  検討中 (v0.3)"
sensitivity: confidential
classification_tags: ["関係者限り", "複製禁止"]
distribution_scope: 関係府省庁 担当者および受託事業者（守秘義務契約締結済み）
distribution_purpose: ガイドライン改定案の事前意見照会および技術レビュー
handling_notice: 本ドラフトは検討中の素案であり、承認前の外部共有・転載を禁じます。
classification_owner: サービスデザイン統括班
classification_contact: design-review@example.go.jp
valid_until: "2026-09-30"
---

::: toc

# 1 概要

本文書は、デジタル社会推進標準ガイドライン群の一部として検討中の規定文書（Normative）のドラフト雛形です。YAML フロントマターに `status: draft` および `sensitivity` / `distribution_scope` 等を記述するだけで、表紙に **Normative バッジ**・**DRAFT バッジ**・**機密性ラベル**・**取扱注意カード** が自動配置され、2ページ目以降のヘッダーおよび斜め透かしにも反映されます。

## 1.1 本文書の位置づけと規範性

本文書における「〜しなければならない（MUST）」「〜すべきである（SHOULD）」「〜してもよい（MAY）」の表現は、RFC 2119 に準拠した規範レベルを示します。

> [!WARNING] ドラフト文書に関する注意
> 本文書はワーキンググループ内の意見照会用ドラフト（v0.3）です。確定版では要件番号および適合基準が変更される場合があります。

## 1.2 適用範囲

| 対象区分 | 適用範囲 | 適合期限 |
| :--- | :--- | :--- |
| 新規構築システム | 基本設計着手前の全行政手続システム | 2026年度第3四半期以降 |
| 既存改修システム | 大規模UI改修を伴う機能群 | 次期更改時 |

# 2 必須要件（Normative）

## 2.1 インタフェース設計の必須要件

| 要件ID | 規範レベル | 要件内容 | 検証方法 |
| :--- | :---: | :--- | :--- |
| REQ-UX-001 | MUST | すべての入力フォームに明確なラベルとエラー回復手順を提示しなければならない | 自動検査＋目視レビュー |
| REQ-UX-002 | MUST | キーボードのみで主要手続を完結できなければならない | アクセシビリティ検証 |
| REQ-UX-003 | SHOULD | 処理完了までに3秒以上要する場合は進捗状態を表示すべきである | 結合テスト |

## 2.2 公開前レビュー・承認フロー

```mermaid
flowchart LR
  Draft["ドラフト作成\n(status: draft / confidential)"] --> Review["関係者レビュー\n(意見照会)"]
  Review --> Revise["指摘反映・機密区分見直し"]
  Revise --> Publish["公開版発行\n(status削除 / sensitivity: public)"]
```

## 2.3 改訂履歴（ドラフト）

| 日付 | 版 | 変更内容 | 担当 |
| :--- | :---: | :--- | :--- |
| 2026年5月10日 | v0.1 | 骨子案作成 | 事務局 |
| 2026年5月22日 | v0.2 | 第2章 必須要件表を追加 | 設計班 |
| 2026年6月1日 | v0.3 | 意見照会向けに機密性ラベル・取扱注意を付与 | 統括班 |
