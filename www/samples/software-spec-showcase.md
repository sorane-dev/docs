---
title: soraneDocs ソフトウェア設計書・仕様書ショーケース
design_system: dads
---

# soraneDocs ソフトウェア設計書・仕様書ショーケース

本ドキュメントは、**Markdown だけで本格的なソフトウェア基本設計書・画面設計書・運用設計書を執筆し、そのまま Word（`.docx`）へネイティブ表・図表・赤ピン付き画面モックとして書き出せる** ことを示すエンジニア向けデモです（`https://docs.sorane.dev` でライブプレビュー・DOCX 出力・仕様自動診断が可能）。

## 1. 改版履歴・承認欄（`rev-history`）

```rev-history
revisions:
  - { version: "1.0", date: "2026-12-01", author: "Platform Eng", summary: "初版作成（要件・構成・画面項目定義）", approver: "Tech Lead" }
  - { version: "1.1", date: "2026-12-07", author: "DX 推進チーム", summary: "STRIDE 脅威モデル・SLO・RACI を追加", approver: "VP Eng" }
approvals:
  prepared: "設計担当"
  reviewed: "アーキテクト"
  approved: "責任者"
```

## 2. 要件一覧（トレーサビリティ起点）

| 要件 ID | 区分 | 要件内容 | 優先度 |
| --- | --- | --- | --- |
| REQ-001 | 画面・入力 | 申請者名（最大 60 文字・必須）とメールアドレスを入力検証できること | Must |
| REQ-002 | API・処理 | 申請データを受付 API へ送信し、受付番号を即時返却して完了画面へ遷移すること | Must |
| REQ-003 | 品質・運用 | API 可用性 99.9% および p99 レイテンシ 300ms 以下を維持すること | Should |
| REQ-004 | セキュリティ | 改ざん防止のため受付データへ電子署名（COSE / VC）を付与し監査証跡を残すこと | Must |

## 3. システム構成 & クレート構造（`arch` / `tree`）

```arch
title: "オンライン申請サブシステム構成"
zones:
  - id: edge
    label: "Edge / Web UI"
    nodes:
      - { id: browser, label: "docs.sorane.dev", sub: "WASM + Split Editor", icon: "browser" }
      - { id: worker, label: "Workers Edge", sub: "TLS + Rate Limit", icon: "cf:workers" }
  - id: core
    label: "Application Core"
    nodes:
      - { id: api, label: "Intake API", sub: "Validation + COSE Sign", icon: "api" }
  - id: data
    label: "Storage"
    nodes:
      - { id: db, label: "Vault / Ledger", sub: "Immutable Audit Log", icon: "db" }
edges:
  - "browser -> worker: HTTPS"
  - "worker -> api: RPC"
  - "api -> db: Write"
```

```tree title="crates/intake-service/"
crates/intake-service/
  src/
    lib.rs          # 公開エントリポイント
    handler.rs      # POST /api/v1/applications ハンドラ
    validator.rs    # 項目検証（REQ-001）
    signer.rs       # COSE / VC 電子署名（REQ-004）
  tests/
    acceptance.feature # Gherkin 受入シナリオ
```

## 4. 画面モック（`browser html annotate=true`）と画面項目定義（`ui-spec`）

`browser html annotate=true` で `data-spec-id="..."` に自動で赤ピンを重畳し、直下の `ui-spec` と `diagnose_markdown_specification` で 1 対 1 突合します。

```browser html annotate=true width=620 height=230
<div style="padding:18px;font-family:sans-serif;background:#f8fafc;border:1px solid #cbd5e1;border-radius:10px">
  <h3 style="margin:0 0 12px;color:#0f172a">オンライン申請入力（SCR-001）</h3>
  <div style="margin-bottom:10px">
    <label style="display:inline-block;width:120px;font-weight:700">申請者名 *</label>
    <input data-spec-id="F-01" type="text" value="山田 太郎" style="padding:6px 10px;border:1px solid #94a3b8;border-radius:6px;width:240px" />
  </div>
  <div style="margin-bottom:14px">
    <label style="display:inline-block;width:120px;font-weight:700">連絡先メール *</label>
    <input data-spec-id="F-02" type="email" value="applicant@example.jp" style="padding:6px 10px;border:1px solid #94a3b8;border-radius:6px;width:240px" />
  </div>
  <button data-spec-id="B-01" type="submit" style="background:#0017c1;color:#fff;border:none;padding:8px 18px;border-radius:6px;font-weight:700">申請を送信</button>
  <button data-spec-id="B-02" type="button" style="margin-left:10px;background:#e2e8f0;color:#1e293b;border:none;padding:8px 14px;border-radius:6px">下書き保存</button>
</div>
```

```ui-spec
screen_id: SCR-001
title: オンライン申請入力
route: /apply/new
roles: [citizen, clerk]
items:
  - { id: F-01, label: 申請者名, type: text, required: true, max_length: 60, validation: "全角・半角文字のみ", bind: "submitApplication.applicantName", req: REQ-001 }
  - { id: F-02, label: 連絡先メール, type: email, required: true, max_length: 120, validation: "RFC 5322 形式", bind: "submitApplication.email", req: REQ-001 }
  - { id: B-01, label: 申請を送信, type: button, action: "POST /api/v1/applications", next: SCR-002, req: REQ-002 }
  - { id: B-02, label: 下書き保存, type: button, action: "Local Vault Save", note: "オフライン一時保存", req: REQ-001 }
```

## 5. API 契約（`api`）と受入条件（`gherkin`）

```api
method: POST
path: /api/v1/applications
status: 201 Created
summary: オンライン申請を受理し、COSE 署名付き受付番号を発行する
request: '{"applicantName":"山田 太郎","email":"applicant@example.jp"}'
response: '{"receiptId":"RCPT-2026-0001","signed":true}'
```

```gherkin
# language: ja
機能: オンライン申請の受理と改ざん防止

  @REQ_001 @REQ_002 @REQ_004
  シナリオ: 正常な申請入力で受付番号が発行される
    前提 申請画面 SCR-001 を開いている
    もし 申請者名に "山田 太郎"、連絡先メールに "applicant@example.jp" を入力して送信する
    ならば 受付 API が 201 Created と COSE 署名付き受付番号を返し SCR-002 へ遷移する

  @REQ_003
  シナリオ: 高負荷時でも応答時間目標を満たす
    前提 100 RPS の負荷がかかっている
    ならば p99 レイテンシは 300ms 以下を維持する
```

## 6. アーキテクチャ決定記録（`adr`）

```adr
id: ADR-012
title: 仕様書の正本を Markdown + YAML ブロックに統一する
status: ACCEPTED
context: Word 設計書とコード・テスト仕様が乖離し、レビュー時の差分確認に膨大な工数がかかっていた
decision: Markdown を単一正本とし、DOCX 提出物と変更履歴（Track Changes）は soraneDocs から自動生成する
options:
  - { name: "Markdown 正本 + soraneDocs 自動生成", chosen: true, pros: "Git 差分・CI 診断・DOCX/PPTX 両対応", cons: "初回テンプレート整備が必要" }
  - { name: "Word 手動編集", chosen: false, pros: "既存慣習に近い", cons: "マージ衝突・要件追跡不能" }
consequences: CI で要件漏れ・画面項目不整合を 0 件に保ちつつ、提出用 Word も 1 コマンドで生成できる
```

## 7. セキュリティ脅威モデル（`stride`）・SLO（`slo`）・運用分担（`raci`）・計画（`roadmap`）

```stride
component: Intake API (/api/v1/applications)
threats:
  - { category: Spoofing, threat: 第三者によるなりすまし申請, severity: High, mitigation: マイナンバーカード / OIDC 認証, status: Mitigated }
  - { category: Tampering, threat: 提出後の申請内容改ざん, severity: High, mitigation: COSE 署名＋追記専用監査ログ（REQ-004）, status: Mitigated }
  - { category: DenialOfService, threat: 大量リクエストによる枯渇, severity: Medium, mitigation: Cloudflare Workers レート制限, status: Mitigated }
```

```slo
service: Intake API
window: 30d
objectives:
  - { name: 可用性, indicator: "非 5xx 応答率", target: "99.9%", budget: "43分/月", alert: "Burn rate > 6x (5m)" }
  - { name: 応答遅延, indicator: "POST /applications p99", target: "<= 300ms", budget: "0.1%", alert: "p99 > 300ms (10m)" }
```

```raci
roles: [DX推進課, 原課, 開発チーム, SRE]
tasks:
  - name: 要件定義・承認
    assignments: { DX推進課: A, 原課: R, 開発チーム: C, SRE: I }
  - name: 仕様診断・CI ゲート運用
    assignments: { DX推進課: I, 原課: I, 開発チーム: R, SRE: A }
  - name: 障害一次対応・ポストモーテム
    assignments: { DX推進課: C, 原課: I, 開発チーム: C, SRE: R }
```

```roadmap
title: "オンライン申請基盤 リリース計画"
periods: [Q1, Q2, Q3, Q4]
lanes:
  - name: "設計・契約"
    items:
      - { title: "要件・UI-Spec・API 契約確定", start: Q1, end: Q1, status: done, owner: "DX課" }
      - { title: "セキュリティ監査・STRIDE 検証", start: Q2, end: Q2, status: active, owner: "SRE" }
  - name: "実装・運用"
    items:
      - { title: "Intake API + COSE 署名実装", start: Q2, end: Q3, status: active, owner: "開発" }
      - { title: "本番切替・FAQ 連携公開", start: Q4, end: Q4, status: planned, owner: "全課" }
milestones:
  - { period: Q2, label: "β版リリース" }
  - { period: Q4, label: "本番 GA" }
```

## 8. プロトコル図（`ascii-art`）・状態遷移（`state-table`）・gRPC 契約（`protobuf`）・テストベクタ（`test-vectors`）

IETF RFC 互換の ASCII 図を Pure-Rust SVG へ自動昇格し、状態遷移表（到達性検証付き）・Protobuf 契約・署名テストベクタまで 1 つの Markdown 正本で記述できます。

```ascii-art
+-------------+   HTTPS POST   +-------------+   COSE Sign   +-------------+
|   Browser   | -------------> |  Intake API | ------------> | Audit Vault |
+-------------+                +-------------+               +-------------+
```

```state-table
initial: Draft
states: [Draft, Submitted, Verified, Completed, Rejected]
events: [submit, verify_ok, verify_ng, finalize]
transitions:
  - { from: Draft, event: submit, to: Submitted, action: "受付番号採番 (REQ-002)" }
  - { from: Submitted, event: verify_ok, to: Verified, action: "COSE 署名検証成功 (REQ-004)" }
  - { from: Submitted, event: verify_ng, to: Rejected, action: "エラー通知返却" }
  - { from: Verified, event: finalize, to: Completed, action: "監査ログ確定" }
```

```protobuf
syntax = "proto3";
package sorane.intake.v1;

service IntakeService {
  rpc SubmitApplication(SubmitApplicationRequest) returns (ReceiptResponse);
}

message SubmitApplicationRequest {
  string applicant_name = 1; // 申請者名 (REQ-001)
  string email = 2;          // 連絡先メール (REQ-001)
}

message ReceiptResponse {
  string receipt_id = 1;     // 受付番号 (REQ-002)
  bytes cose_signature = 2;  // COSE_Sign1 署名 (REQ-004)
}
```

```test-vectors
suite: Intake COSE_Sign1 Verification
algorithm: Ed25519 / SHA-256
vectors:
  - id: TV-001
    description: "正常な申請ペイロードに対する署名検証 (REQ-004)"
    input: "a101275820736f72616e652d696e74616b652d7631"
    key: "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
    expected: "VALID (RCPT-2026-0001)"
  - id: TV-002
    description: "ペイロード 1bit 改ざん時の拒否検証 (REQ-004)"
    input: "a101275820736f72616e652d696e74616b652d7632"
    key: "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
    expected: "REJECT (ERR_INVALID_SIGNATURE)"
```

## 9. API ワークフロー（`arazzo preview`）と OpenSLO（`openslo preview`）

OpenAPI / Event 契約を跨ぐ一連の申請受付フロー（REQ-001, REQ-002）を Arazzo 1.0.1 の遷移図（`arazzo preview layout=diagram`）として可視化し、受付 API の稼働率・応答時間目標を `openslo preview` で構造化表へ展開します。

```arazzo preview layout=diagram alt="申請受付ワークフロー遷移図"
arazzo: "1.0.1"
info:
  title: Intake Submission & Verification Workflows
  version: "1.0.0"
  summary: End-to-end applicant submission (REQ-001) and receipt verification (REQ-002).
sourceDescriptions:
  - name: intakeApi
    type: openapi
    url: https://api.example.org/intake-openapi.yaml
workflows:
  - workflowId: submitAndVerifyIntake
    summary: Validate application payload and issue COSE-signed receipt
    steps:
      - stepId: submitApplication
        description: Submit application form fields (REQ-001)
        operationId: $sourceDescriptions.intakeApi.submitApplication
        successCriteria:
          - condition: $statusCode == 201
        outputs:
          receiptId: $response.body.receipt_id
      - stepId: verifyReceipt
        description: Verify COSE_Sign1 receipt signature (REQ-002)
        operationId: $sourceDescriptions.intakeApi.verifyReceipt
        parameters:
          - name: receiptId
            in: path
            value: $steps.submitApplication.outputs.receiptId
        successCriteria:
          - condition: $statusCode == 200
        onSuccess:
          - name: complete
            type: end
```

```openslo preview
apiVersion: openslo/v1
kind: Service
metadata:
  name: intake-api
  displayName: Electronic Intake API
spec:
  description: Applicant form submission and COSE receipt signing service.
---
apiVersion: openslo/v1
kind: SLI
metadata:
  name: intake-availability-sli
  displayName: Intake Availability SLI
spec:
  description: Ratio of successful 2xx/3xx intake requests to total requests.
  ratioMetric:
    counter: true
    good:
      metricSource:
        type: Prometheus
        spec:
          query: sum(rate(http_requests_total{service="intake",code=~"2..|3.."}[5m]))
    total:
      metricSource:
        type: Prometheus
        spec:
          query: sum(rate(http_requests_total{service="intake"}[5m]))
---
apiVersion: openslo/v1
kind: SLO
metadata:
  name: intake-availability-slo
  displayName: Intake API Availability Target
spec:
  service: intake-api
  indicatorRef: intake-availability-sli
  budgetingMethod: Occurrences
  timeWindow:
    - duration: 28d
      isRolling: true
  objectives:
    - displayName: Availability 99.95% (REQ-001)
      target: 0.9995
      value: 1
```
