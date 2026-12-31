# FedRAMP CR26 実証ケースと汎用規則準拠パイプライン設計 (#645)

本設計書は、版管理された公開規則セットの取り込みから、Security Decision Record（SDR）の骨格生成、二層検証（JSON Schema 検証と規則充足検証）、人間可読版の再生成、証拠バンドル `manifest` 生成、`soraneSend` への提出・受領証束縛までを一貫したハッシュ連鎖で結ぶパイプラインの設計と、FedRAMP `CR26.v33` 実証アダプターの境界を定義する。

## 1. 中心概念（汎用コア）と制度固有アダプターの分離

本パイプラインは FedRAMP 専用に作らず、**制度横断の汎用コア**（[`crates/ibis-formats/src/compliance/core.rs`](../../crates/ibis-formats/src/compliance/core.rs)・[`schema.rs`](../../crates/ibis-formats/src/compliance/schema.rs)）と、**制度固有アダプター**（[`fedramp_cr26.rs`](../../crates/ibis-formats/src/compliance/fedramp_cr26.rs)）を明確に分離する。

| 層 | 所有モジュール | 責務（他制度への再利用性） |
| --- | --- | --- |
| **汎用コア** | `ibis-formats::compliance::core` / `schema` | Manifest SHA-256 フェイルクローズ検証、規則セット来歴 (`RulesetProvenance`)、SDR 骨格生成 (`generate_sdr_skeleton`)、規則改訂差分 (`diff_rulesets`) と既存 SDR 影響分析 (`assess_sdr_impact`)、二層検証 (`validate_sdr_two_layer`)、Web 公開ヘッダー検査 (`audit_web_publication_headers`)、決定論的 Markdown 生成 (`render_sdr_markdown`)、証拠バンドル Manifest (`EvidenceBundleManifest`)、提出/受領証束縛型 (`ComplianceSubmissionBinding` / `ComplianceReceiptRecord`) |
| **FedRAMP CR26 アダプター** | `ibis-formats::compliance::fedramp_cr26` | `CR26.v33` プロファイル JSON（初期対象: `20x Class A`）の取り込み、FedRAMP 規則セット / SDR 用 JSON Schema 定義、SDR の FedRAMP JSON 投影、合成テストフィクスチャ |
| **eDelivery 接続層** | `sorane-send-adapter` | `ComplianceSubmissionBinding` の `soraneSend` COSE Sign-then-Encrypt 封緘・開封（`AgilityPolicy::cnsa2_strict()` での `ML-DSA-87` + `ML-KEM-1024` 検証）、段階分離された `ComplianceReceiptRecord` 発行 |
| **長期信頼・検証層** | `sorane-trust`（将来接続境界） | 証拠バンドル `manifest`・受領証に対する外部署名（CMS/JAdES/COSE）、RFC 3161 タイムスタンプ（TSA）、長期検証（LTV） |

この分離により、日本の ISMAP、FISC、デジタル庁調達要件、e-Gov 手続き、EU CRA などの他制度へ展開する際は、新しい制度固有アダプターを追加するだけで汎用コア・検証基盤・`soraneSend` 束縛をそのまま再利用できる。

## 2. sorane ファミリー内の所有境界

1. **`soraneDocs`（本リポジトリ）**:
   - 版管理された規則セットのフェイルクローズ取り込み（manifest の SHA-256 と実ファイル不一致時は即座に中断）。
   - 機械可読 SDR（原本）の骨格生成・編集・規則更新時の差分影響表示。
   - **二層検証**: Layer 1（JSON Schema 構文・型・URI/日時/SHA-256 形式検証）と Layer 2（規則上の必須記載・証拠 URI・未実装理由・顧客リスクの充足検証）を独立に実行し、`rule_id` 単位で失敗箇所を報告。
   - 機械可読 SDR から人間可読 Markdown を決定論的に生成（規則版・プロファイル・生成日時・原本ハッシュを明記し、手編集による原本乖離を禁止）。DOCX/XLSX/PDF は原本にせず派生出力として扱う。
   - `EvidenceBundleManifest`（`sorane.compliance.evidence_bundle.v1`）生成（証拠は `uri-reference` / `embedded` を機密性・公開範囲に応じて選択可能）。
2. **`soraneSend`（`sorane-dev/send` + `crates/sorane-send-adapter`）**:
   - `ComplianceSubmissionBinding`（`sorane.send.compliance_submission.v1`）を COSE 封筒の `doc_sha256` へ `bundle_manifest_sha256` として束縛し、規則版・プロファイル・スキーマハッシュ・検証結果を改ざん検知可能な形で配送する。
   - `ComplianceReceiptRecord`（`sorane.send.compliance_receipt.v1`）は **`ComplianceProofStage`** を必須とし、以下の 3 段階を厳密に区別する（混同禁止）:
     - `received`: リレーまたは受信者が暗号化パッケージを受領したこと。
     - `validated`: 固定された規則版・スキーマに対して二層検証を実施した結果。
     - `submitted`: 対象審査・受付ワークフローへの正式提出が受理されたこと。
3. **`sorane-trust`**:
   - リレー受領時刻に依存しない長期証拠性が必要なフェーズで、Manifest に対する組織署名（`ML-DSA-87` / JAdES / CAdES）および RFC 3161 タイムスタンプ・LTV 検証を担う。

## 3. 未決事項の設計判断（MVP 確定事項）

`#645` に挙げられた 7 項目の未決事項に対する MVP 時点の判断を以下に明文化する。

| 未決事項 | MVP の決定 | 根拠 |
| --- | --- | --- |
| 1. 最初の対象プロファイル（`20x Class A` vs `Rev5 Class D`） | **`20x Class A`** を採用 | FedRAMP 20x は機械可読・継続的証拠提出を前提とした規則構造であり、SDR・Manifest・Web 互換性検証との親和性が高い。`Rev5 Class D` は同一コア上の追加プロファイルとして後続対応可能。 |
| 2. SDR 原本形式（FedRAMP JSON 直接 vs 中間表現） | **汎用 `SecurityDecisionRecord`（正規化 JSON）を原本とし、アダプターが FedRAMP JSON を投影** | 制度固有スキーマの細部変更から内部モデルを守りつつ、正規化 JSON 自体が FedRAMP SDR Schema に適合する設計にすることで二重保守を避ける。 |
| 3. 証拠の同梱 vs URI 参照 | **`EvidenceMode::{UriReference, Embedded}` の両対応（既定は `UriReference` + SHA-256 固定）** | 公開提出では機密ログを含めず URI + 取得日時 + SHA-256 に留め、限定審査提出では `Embedded`（Base64 同梱）へ切り替えられるようにする。 |
| 4. OSCAL の位置づけ | **MVP 対象外（将来的にアダプター層の入出力変換オプションとして扱う）** | CR26 の一次表現は JSON + JSON Schema であり、OSCAL を前提にすると不要な変換負債が増える。 |
| 5. 規則更新時の差分確認と既存 SDR 影響表示 | **MVP に含める**（`diff_rulesets` / `assess_sdr_impact` 実装済み） | 規則改訂（追加・削除・文面変更・`force` 昇格）の追跡こそが「どの規則版で判断したか」を保つ中核であるため。 |
| 6. 署名・タイムスタンプ・長期検証の必須段階 | **送信・受領段階は `soraneSend` の COSE 署名（`ML-DSA-87`）を必須とし、RFC 3161 TSA / LTV は正式提出（`Submitted`）フェーズで `sorane-trust` 連携により必須化** | ドラフト・事前検証段階の運用摩擦を避けつつ、正式提出の長期検証要件を段階的に満たす。 |
| 7. 日本の制度へ一般化する最初の対象 | **ISMAP（政府情報システムのためのセキュリティ評価制度）** | 統制基準が版管理された規則一覧＋言明書＋監査証拠の構造を持ち、CR26 の汎用コアへ最も自然に写像できるため。 |

## 4. テストと合成データの原則

- 本実装のテストおよびサンプルは 100% 合成データ（`example.invalid` ドメイン・架空の `SYN-20X-0001` システム）のみを使用し、実在事業者の機密情報・実運用証跡を一切含まない。
- ローカル検証範囲:
  - `cargo test --locked -p ibis-formats --lib compliance::`（SHA-256 不一致フェイルクローズ、二層検証分離、`rule_id` 単位エラー報告、規則改訂差分・影響評価、Web ヘッダー監査、Markdown 決定論生成、Evidence Bundle Manifest 生成）
  - `cargo test --locked -p sorane-send-adapter`（CNSA 2.0 厳格プロファイル `ML-DSA-87` + `ML-KEM-1024` による `ComplianceSubmissionBinding` の COSE 封緘・開封および段階分離された `ComplianceReceiptRecord` 検証）
