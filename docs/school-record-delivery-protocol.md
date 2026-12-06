# 指導要録送付を起点とした汎用電子申請・双方向メッセージング基盤仕様（案）

> この文書は学籍文書の業務ペイロードと検証を定義する。soraneDocs での暗号化配送は今後の連携対象とする。[soraneSend との分担](design/soranesend-integration.md)

## 1. 背景と目的

文部科学省・デジタル庁の「教育DXロードマップ（2025年6月）」「文部科学省 教育データ標準 5.1」「次世代校務DXガイドブック（2025年3月）」では、学校・自治体間における転学・進学時の法定手続（指導要録、健康診断票、在籍証明等）について、以下の要件が示されている。

1. **分散管理と相互連携**：国が一元データベースを持たず、各自治体・学校で分散管理されたデータを手続時にワンスオンリーで連携すること。
2. **主体・データの真正性**：送信校・送信者およびデータ内容が改ざんされていないことを検証できる認証基盤を用いること。
3. **非同一システム間の相互運用性**：校務支援システムのベンダー差異や未導入校（私立高校等を含む）をまたいで受け渡しできること。
4. **個人情報保護と教職員負担軽減**：誤送信・漏洩への不安を解消しつつ、生成AI（AI Agent）の活用により転記・確認・差し戻しの事務負担を減らすこと。

従来の「メール＋Excel/PDF 添付＋電話確認」という非構造化・分断された I/O に後付けで AI を載せるのではなく、**最初から AI Agent と人間（送信側担当・受信側担当・有人サポート窓口）が同じ構造化スレッド上で対話する双方向メッセージング基盤**を、`soraneDocs` の既存資産を束ねて構成する。

---

## 2. 既存資産との接続構成

| 役割 | 機能 | `soraneDocs` 内の対応資産 |
| --- | --- | --- |
| **様式・構造化データ** | 指導要録フィールド定義（型・`maxChars`・`templateSha256`）と DOCX/HTML/PDF 差し込み | [`docs/form-template-ja.md`](form-template-ja.md), [`test/fixtures/docx-form/full-school-record/`](../test/fixtures/docx-form/full-school-record/README.md) |
| **誤送信・PII 点検** | 非表示シート・メモ・他生徒データの混入検知 | [`crates/ibis-formats/src/pii_preflight.rs`](../crates/ibis-formats/src/pii_preflight.rs) |
| **ゼロ知識配送・主体認証** | `did:jwk` 署名、COSE Sign1 検証、OIDC / VC / Passkey エイリアスバインド | [soraneSend プロトコル](https://github.com/sorane-dev/send/blob/main/docs/design/distributed-document-delivery-ja.md) |
| **台帳取り込み・整形** | 受領データの表計算展開、名寄せ（`FIELDMATCH`）、JSON/XML/CSV 変換 | [`crates/ibis-formats/src/structured_preview/workbook.rs`](../crates/ibis-formats/src/structured_preview/workbook.rs), [`crates/ibis-office-xlsx/src/reconcile_datasets.rs`](../crates/ibis-office-xlsx/src/reconcile_datasets.rs) |

---

## 3. 送付パッケージと 2 段階検証フロー（Step 1）

### 3.1 送付パッケージ構造（暗号化 `DeliveryEnvelope` ペイロード）

soraneSend 連携では、暗号化エンベロープの業務ペイロードに以下の JSON バンドルを格納する。

```json
{
  "schema": "sorane.delivery.payload.v1",
  "threadId": "thr_01J...",
  "procedure": "school-record-transfer",
  "sender": {
    "schoolCode": "C101100000001",
    "boardCode": "011002",
    "aliasDid": "did:jwk:...",
    "attestationRef": "vc-digest-..."
  },
  "recipient": {
    "schoolCode": "D101100000042",
    "bucket": "recipient-bucket-id"
  },
  "form": {
    "id": "elementary-school-record-full",
    "version": 1,
    "templateSha256": "81e7e6416dc47c0d39ddda0d3abc635d2e19d12fd8aff7dd2099137f423376e1",
    "standardProfile": "mext-edu-data-standard-5.1"
  },
  "record": {
    "pupil": {
      "name": "...",
      "kana": "..."
    },
    "nextSchool": {
      "code": "D101100000042",
      "name": "..."
    }
  }
}
```

- **標準化と様式の両立**：`record` は構造化データとして受信側の台帳・校務支援システムへ直接取り込める。同時に `form.templateSha256` で検証されたひな型を用いれば、受信側で即座に様式 1・2（DOCX / HTML / PDF）をレンダリングできる。

### 3.2 送信前ゲート（送信校 Agent）

1. **スキーマ・字数検証**：`form.yaml` に基づき、必須項目・型（`text` / `nonnegative-integer` / `date-ja`）・`maxChars`（表示書式適用後の書記素数上限、切り捨て禁止）を検証する。
2. **宛先・対象生徒整合チェック**：`record.nextSchool`（進学先学校コード・学校名）と `recipient.schoolCode` の一致を確認し、誤送信を防ぐ。
3. **PII・混入検査**：`pii_preflight` 相当の検査を行い、別生徒の情報や下書きメモ・隠し領域が残っていないかを確認したうえで、送信校の署名と暗号化を施しリレーへ投入する。

### 3.3 受信後ゲート（受信校 Agent）

1. **主体・真正性検証**：エンベロープ署名および `AliasBindingRecord`（学校コード・教育委員会コードを含む組織証明）を検証する。
2. **入学予定者名簿との照合**：受信校側の名簿（スプレッドシート等）と氏名・生年月日・カナ等を照合し（`FIELDMATCH` / 異体字正規化を併用）、取り込み先レコードを特定する。
3. **自動振り分け**：不備・不一致がなければ受領確定候補として台帳反映へ進め、不足や曖昧さがあれば **第 4 章の双方向スレッド** へ確認カードを起票する。

---

## 4. 確認・差し戻し・有人介入の双方向メッセージ仕様（Step 2）

単発のファイル送信＋Ack に留めず、同一の `threadId` に紐づく**型付きメッセージ（Structured Card）**をゼロ知識リレー上でやり取りする。

### 4.1 メッセージ種別（`MessageKind`）

| `kind` | 発信元 | 内容と役割 |
| --- | --- | --- |
| `submission` | 送信校 | 初回送付または修正再送の `record` ペイロードと署名。 |
| `validation_report` | AI Agent | 自動点検結果（`passed` / `needs_review` / `rejected`）と、該当 `fieldId`・理由コードのリスト。 |
| `clarification_request` | 受信校（Agent / 担当） | 特定の `fieldId` をピン留めした確認・修正依頼カード。送信校側は該当項目だけをフォーム UI で修正して返せる。 |
| `handoff` | Agent / 担当者 | AI 間で解決しない制度差・外字表記・特記事項の扱いを、コールセンター／教育委員会／教務の有人担当者へ引き継ぐ通知（対象 `threadId` への権限スコープ付き鍵共有）。 |
| `acceptance` | 受信校 | 受領および台帳取り込みの完了を示す署名付きレシート。送信校の送付済台帳に自動記録される。 |

### 4.2 スレッド状態遷移

```mermaid
stateDiagram-v2
    [*] --> Draft
    Draft --> Submitted: "送信前ゲート通過・暗号化送付"
    Submitted --> Accepted: "受信後ゲート通過・受領確定"
    Submitted --> NeedsClarification: "不備または照会カード返送"
    NeedsClarification --> Escalated: "有人サポート・教育委員会へ引継"
    Escalated --> NeedsClarification: "有人判断・確認依頼送付"
    NeedsClarification --> Resubmitted: "該当項目を修正して再送"
    Resubmitted --> Accepted: "再検証通過・受領確定"
    Accepted --> [*]
```

### 4.3 有人介入（コールセンター／教育委員会）の設計原則

- **コンテキストの再入力ゼロ**：有人担当者が `handoff` でスレッドに参加した時点で、それまでの `validation_report`・該当 `fieldId` の値・やり取り履歴が構造化された状態で共有される（電話での聞き直しをなくす）。
- **最小権限の開示**：スレッドに紐づく鍵共有・選択的開示（SD-JWT）により、確認に必要な項目・期間に絞って有人窓口へ参照権限を付与できる。

---

## 5. 汎用電子申請インフラへの展開

本仕様は指導要録（`procedure: "school-record-transfer"`）を最初の具体例としているが、`form`（スキーマ）と `record`（構造化データ）と `threadId`（双方向確認＋有人エスカレーション）の 3 層構造により、健康診断票・就学援助・一般の自治体電子申請／調査票回収へそのまま横展開できる。また、確定した `record` は最初から標準スキーマに準拠しているため、集計結果のオープンデータ公開にも変換コストなしで接続できる。
