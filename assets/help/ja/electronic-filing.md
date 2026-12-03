---
type: help
title: 電子申請・Form Assist・文書配送・資格情報（VC）
description: Binding IR による帳票入力支援、建築確認申請（ICBA XML）、Spot、Delivery、SD-JWT/mDOC/OID4VP の使い方
tags: [help, electronic-filing, form-assist, delivery, vc]
help_version: 1
profile: sorane-okf/0.1
---

# 電子申請・Form Assist・文書配送・資格情報（VC）

[[help/index|← ヘルプ目次に戻る]]

soraneDocs は単なるオフィス文書ビューアではなく、**帳票入力・電子申請・安全な文書配送・検証可能な資格情報（VC）**までを一貫して端末内中心で扱える実務環境です。

## 1. Form Assist（統一 Binding IR による双方向入力支援）

DOCX・XLSX・PDF（AcroForm）・XML などの申請書・届出様式に対し、統一 **Binding IR** を通じて Vault 内のメモや構造化データから項目を差し込み・検証できます。

- **Web 版**：アシスタントから `start_electronic_filing` を起動するか、申請様式ファイルを開いて入力支援を進めます。
- **デスクトップ版**：対象の様式（DOCX / XLSX / PDF / XML）を開き、インスペクタや AI アシスタントから項目バインディングと差し込み結果を確認します。
- 既存のセル書式や罫線を保ったまま値だけを差し込み、提出前にプレビューできます。

## 2. 建築確認申請・行政手続ワークフロー

- 共通物件データの検証、確認申請書（DOCX）・建築工事届／省エネ仕様表（XLSX）への差し込みに対応しています。
- **ICBA 確認申請 XML** の双方向変換および補正差分比較、IFC からのメタデータ抽出に対応しています。

## 3. Spot 受付名簿・ゼロ知識文書配送（Delivery）

- **Spot Relay**：受付フォームから回収した JSON を `.sheet.md` テンプレート（`SORANE.JSONTABLE`・`FIELDMATCH`）で一覧・名寄せ・集計できます。サンプル `spot-roster-template.sheet.md` で体験できます。
- **Delivery**：エンドツーエンド暗号化（ポスト量子ハイブリッド鍵交換 X-Wing 等）により、指導要録や申請書類を安全に双方向配送できます。

## 4. 検証可能な資格情報（SD-JWT / mDOC / OID4VP・IC カード）

- **XLSX ワークシート連携**：`claim.*`（必須開示）と `sd.*` + `disclose.*`（選択的開示）をセルに紐付け、SD-JWT または ISO/IEC 18013-5 mDOC のプレビュー発行や OID4VP 提示トークン（KB-JWT）の準備ができます。
- **対応テンプレート**：`pid`（EUDI PID / JPKI）、`mdl`（運転免許証）、`employee`（社員証）、`enrollment`（在学証明書）、`completion`（修了証明書）。
- **提出前チェック**：提出前に `doc_inspect_risks` / `doc_sanitize`（隠しメタデータ・個人情報チェック）やデジタル庁「機械可読性チェック」で品質を確認できます。
