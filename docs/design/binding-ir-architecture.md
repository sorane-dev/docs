# 統一 Binding IR 設計書（実務電子申請からの逆算設計）

> **ステータス**: Phase 1〜3 完了（コア IR + XLSX/XML/PDF/DOCX + MCP + Vault & Form Assist UI 統合済み、2026-11-30）  
> **関連ドキュメント**: [フォーム入力支援 × Vault × VC 統合設計書](vault-form-vc-architecture.md) / [就労証明書の XLSX 受け渡しと項目対応](../employment-certificate-xlsx-ja.md) / [構造化データのプレビュー](../structured-data-preview.md) / [フォームテンプレートの書式と作り方](../form-template-ja.md) / [Excel フォームからの SD-JWT 生成計画](../xlsx-sd-jwt-plan.md) / [soraneForm で申請を準備して提出する](soraneform-applicant.md)

---

## 1. 背景と目的：なぜ統一 IR が必要か

`soraneDocs` / `ibisOffice` はすでに多くの「文書 ⇄ 構造化データ」機構を備えているが、用途ごとに 6 系統の実装・記法が並立し、**読む（Read / Extract）** と **書く（Write / Apply）** が分断されている。

| 既存機構 | 主な方向 | 対象形式 | 主な実装箇所 |
| --- | --- | --- | --- |
| OKF `form-mapping` | Write 中心 | XLSX（DOCX/PDF は別関数） | `crates/ibis-formats/src/form_assist.rs` |
| `docx_form` | Write 中心 | DOCX / MD / HTML / PDF/A | `crates/ibis-formats/src/form_template.rs` |
| `prefill`（MCP） | Write 中心 | XLSX（`DefinedName` のみ） | `crates/ibis-doc-service/src/tools_prefill.rs` |
| 就労証明書マッピング | Read 中心 | XLSX（A1 座標） | `scripts/employment-schema/mapping.json` |
| XML 表示定義 (`*.view.json`) | Read 中心 | XML | `crates/ibis-formats/src/structured_preview/xml_view.rs` |
| Excel SD-JWT バインディング | Read 中心 | XLSX（`claim.*`/`sd.*`） | `crates/ibis-doc-model/src/sd_jwt_binding.rs` |

実務の電子申請は「プロフィール → 1枚の様式」で終わらず、**誰かが出した文書（就労証明書 XLSX・控除証明書 XML・修了証 SD-JWT）を、別の申請書（保育利用申込・保険料控除申告書・入構申請書）へ転記・検証・再提出するリレー**である。

本設計では、独自複合文書フォーマット（Xfy 型）を作らずに、既存フォーマットの上に乗る **非侵襲・双方向の最小 IR（`BindingSpec`）** を定義し、**「読めた文書はそのまま次の申請書の入力ソースになり、埋めた様式はそのまま検証済み JSON / VC の出力源になる」** 一貫パイプラインを実現する。

---

## 2. リファレンス・ユースケース（実務からの逆算要件）

抽象仕様から入らず、以下の 4 つの実務ケースから IR の必須プリミティブを逆算した。

### ケース 1：年末調整（控除証明書 XML → 給与所得者の保険料控除申告書 PDF / XLSX）
- **流れ**: 保険会社・マイナポータルから受領した複数の `TEG800`（生命保険料控除証明書 XML）・`TEG810`（地震保険料控除証明書 XML）を開いて抽出し、国税庁の「給与所得者の保険料控除申告書」（入力用 PDF または社内 Excel 様式）へ転記する。
- **必須要件**:
  - 名前空間付き `XmlPath` と繰り返し `Group`（`<WCE00000>` 明細）の抽出。
  - **複数証憑の集約（`aggregate_payloads`）**: 複数 XML を 1 つの申請ペイロードへ束ねる。
  - **コード振り分け（`CodeMap` / Routing）**: `<kubun_CD>1</kubun_CD>` 等から一般生命保険／介護医療／個人年金／地震保険へ決定論的に振り分ける。
  - **固定枠スロットと枠超過検知（`SlotTable` / `SlotOverflow`）**: 紙由来様式の固定枠（例: 一般生命保険 4 枠、地震保険 2 枠）に対し、件数超過時は黙って切り捨てず `SlotOverflow` を返す。
  - 署名要素（`<ds:Signature>`）の存在と未検証状態の明示（`TrustLevel::DocSignedUnchecked`）。

### ケース 2：保育利用申込（就労証明書 XLSX の作成 ⇄ 抽出 ⇄ 電子提出）
- **流れ**: 会社 HR がこども家庭庁の標準就労証明書 XLSX を作成（Write）→ 保護者が受領し会社証明部分のみを抽出（Read）→ 自治体への保育利用申込書（XLSX/PDF）または JSON / SD-JWT 提出へ渡す。
- **必須要件**:
  - **双方向性**: 同一の `BindingSpec` で入力補助（`plan_apply`）と抽出（`extract`）＋ Draft 2020-12 JSON Schema 生成（`to_json_schema`）を駆動する。
  - **日本帳票の複合 Codec**: 結合セル左上、分割日付（`SplitDateYmd`: `AA3/AF3/AI3`）、`□/☑` ラジオ（`RadioMark`）、和暦（`DateJa` / `SplitDateEra`）、分割桁（`SplitDigits`）。
  - **排他ブランチ（`OneOf`）**: 固定勤務（`fixed`）と変則勤務（`variable`）の排他判定と、両方記入／未記入時の `AmbiguousBranch` 検知。
  - **境界の明示（`BoundaryRules`）**: `excluded`（No.19 保護者記載欄 `B51:AK56` を抽出・上書き対象から除外）と `unsupported`（未対応雇用形態セルに記入があれば黙殺せず `UnsupportedOption` を返す）。

### ケース 3：法人・個人の反復申請（Vault プロフィール＋受領証憑 → 任意様式 XLSX / PDF）
- **流れ**: Vault の自社・本人プロフィールと受領済み VC（SD-JWT / mDOC）から、取引先登録シートや入構申請書へ差分レビュー付きで転記する。
- **必須要件**:
  - 設計時 AI による `BindingSpec` 下書き → 人間承認 → 実行時 Rust/WASM 決定論実行。
  - `Missing`（未入力）／`Undisclosed`（VC 提示に含まれない）／`Occupied`（既存値あり）／`Blocked`（数式・保護・非左上結合セル）の明確な区別。
  - `preview_id`（原本・入力・計画の SHA-256 束縛）付き 1-Undo 適用。

### ケース 4：学校・行政の一括帳票＋二面出力（個票 YAML/CSV → 指導要録・修了証）
- **流れ**: 1 つの個票データから、DOCX / HTML / PDF/A-2b の紙面と、後続システム向けの構造化 JSON / クレームを同時出力する。
- **必須要件**:
  - **1 項目 → 複数アンカー投影（Multi-Anchor）**: 1 つの `pupil.name` を複数箇所・複数様式へ反映。
  - 書記素ベースの `maxChars` 検証（1 文字でも超過すれば出力停止）。

---

## 3. IR の構成と 3 層分離

`crates/ibis-formats/src/binding_ir/` に以下の 3 層を分離して実装する。

```mermaid
flowchart LR
    subgraph Adapters["既存記法アダプタ (互換維持)"]
        A1["mapping.json (就労証明書)"]
        A2["*.view.json (XML表示定義)"]
        A3["*.form-map.md (OKF FormMapping)"]
        A4["form.yaml / claims.yaml (docx_form)"]
        A5["DefinedName claim.*/sd.*"]
    end

    subgraph IR["統一 Binding IR (binding_ir)"]
        Spec["BindingSpec\n(Matcher + Boundaries + Nodes)"]
        Schema["to_json_schema()\nDraft 2020-12"]
        Extract["extract()\nDoc -> DocumentPayload\n(JSON + Provenance + Diagnostics)"]
        Plan["plan_apply()\nPayload -> DiffPlan\n(preview_id + Guardrails + SlotOverflow)"]
        Apply["apply()\n1-Undo Command / New File"]
    end

    A1 & A2 & A3 & A4 & A5 --> Spec
    Spec --> Schema
    Spec --> Extract
    Extract -->|"aggregate / route"| Plan
    Spec --> Plan
    Plan --> Apply
```

### 3.1 コア型

1. **`BindingSpec`**:
   - `id`, `version`, `title`, `format`（`Xlsx` / `Docx` / `Pdf` / `Html` / `Markdown` / `Xml` / `Json` / `SdJwt` / `Mdoc`）, `capability`（`ReadOnly` / `ReadWrite`）
   - `matcher: DocumentMatcher`（`template_sha256`, `sheet`, `cell_anchors`, `xml_root`, `xml_namespaces`）
   - `boundaries: BoundaryRules`（`excluded: Vec<ExcludedRegion>`）
   - `nodes: Vec<BindingNode>`
2. **`BindingNode`**:
   - `Field(FieldBinding)`: `path`（ドット区切り正規パス）, `label`, `anchors: Vec<Anchor>`, `codec: Codec`, `owner`, `constraints`, `unsupported_anchors`
   - `Group(GroupBinding)`: 繰り返し要素（XML `WCE00000` や JSON 配列）→ オブジェクト配列へ抽出
   - `SlotTable(SlotTableBinding)`: 紙由来様式の固定枠スロット（`slots: Vec<SlotRow>`）。抽出時は非空スロットを読み、適用時は先頭から順に割り当て、**件数 > スロット数なら `DiagnosticKind::SlotOverflow` を発火して切り捨てない**
   - `OneOf(OneOfBinding)`: 排他ブランチ（`discriminator_path`, `branches`）。抽出時は 1 ブランチのみ記入されていることを検証し、0 件または 2 件以上なら `DiagnosticKind::AmbiguousBranch`
3. **`Anchor`**（形式ごとの座標・差し込み口）:
   - `XlsxCell(String)` / `XlsxRange(String)` / `XlsxDefinedName(String)` / `XlsxControl(String)`
   - `DocxSdt(String)` / `PdfAcroField(String)` / `TemplateMarker(String)` / `XmlPath(Vec<String>)` / `JsonPointer(String)`
4. **`Codec`**（非チューリング完全・閉じた決定論的変換器集合）:
   - `Text { preserve_leading_zeros: bool }`
   - `Integer` / `Bool` / `Constant { value: String }`
   - `DateIso` / `DateJa`
   - `SplitDateYmd`（年・月・日 3 アンカー。XLSX セル列にも XML `<g:yyyy>/<g:mm>/<g:dd>` にも共通適用）
   - `SplitDateEra { has_era_anchor: bool }`
   - `RadioMark { checked: String, unchecked: String, options: BTreeMap<String, Anchor> }`
   - `SplitDigits { lengths: Vec<usize> }`
   - `CodeMap { map: BTreeMap<String, String>, fallback_raw: bool }`
5. **`DocumentPayload` & `DiffPlan` & `Crosswalk`**:
   - `DocumentPayload`: 正規 JSON ツリー（`data: serde_json::Value`）に加え、フィールド単位の `provenance`（`source_id`, `source_sha256`, `anchor`, `trust: TrustLevel`）および `diagnostics` を保持。複数証憑は `aggregate_payloads` で来歴を保ったまま結合する。
   - `Crosswalk`: 統一オントロジーを強制せず、別スキーマ間のパス対応（`claims.yaml` 等）を来歴付きで写像する `apply_crosswalk`。
   - `DiffPlan`: フィールドごとの変更前後、ステータス（`Ready`, `Occupied`, `MissingSource`, `BlockedTarget`, `InvalidValue`, `Overflow`, `NeedsReview`）、`preview_id`（原本・Spec・計画の SHA-256）、`diagnostics` を保持。

---

## 4. 「現代版 Xfy」に堕ちないためのガードレール

1. **IR をチューリング完全にしない**: 任意式・スクリプト・レイアウト定義は入れない。Codec は監査可能な有限集合に閉じ、視覚レイアウトは元の XLSX / DOCX / HTML / PDF に委ねる。
2. **統一オントロジーを強制しない**: 各 `BindingSpec` の `path` はその様式固有（または公開スキーマ準拠）のままでよく、様式間の項目対応は薄い `Crosswalk` / 別名層に分離する。
3. **AI は設計時コンパイラ、Rust/WASM は実行時ランタイム**: 未知の様式に対して AI が `BindingSpec` 案を下書きし、人間が実サンプルの `extract` / `plan_apply` 結果を見て承認した後は、オフライン・決定論で動作する。

---

## 5. 段階的統合ロードマップ

- **Phase 1（完了）**:
  - `crates/ibis-formats/src/binding_ir/` にコア IR・Draft 2020-12 Schema 生成・XLSX 双方向エンジン・XML 抽出エンジン・複数ペイロード集約（`aggregate_payloads`）・Crosswalk（`apply_crosswalk`）・既存 5 記法アダプタ（`mapping.json`, `*.view.json`, `FormMapping`, `docx_form` の `form.yaml` / `claims.yaml`）を実装。
  - **ベンチマーク A（就労証明書 XLSX 双方向ラウンドトリップ＋境界検査）** と **ベンチマーク B（e-Tax TEG800/TEG810 XML 集約 → 保険料控除申告書 XLSX 固定枠スロット＋枠超過検知）** を実証。
- **Phase 2（完了）**:
  - **PDF AcroForm 双方向バックエンド**（`crates/ibis-formats/src/binding_ir/pdf.rs`）と **DOCX `FlowDocument` 双方向バックエンド**（`crates/ibis-formats/src/binding_ir/docx.rs`、同一タグ複数箇所への一括投影対応）を実装。複数セクション `SlotTable` のロスレス双方向抽出（`filter_equals` タグ復元）とネイティブ PDF `MaxLen` / `SlotOverflow` 検証をベンチマーク D・E で実証。
  - **`ibis-doc-service` MCP ツール統合**（`crates/ibis-doc-service/src/tools_binding.rs`）に `commandNamingRule A` 準拠の 5 ツールを追加し、`crates/ibis-doc-service/tests/binding_ir_mcp.rs` で E2E 検証：
    - `app_get_binding_schema`（Read: BindingSpec / 互換アダプタ → Draft 2020-12 Schema）
    - `app_get_binding_extract`（Read: 開いている XLSX/DOCX または許可フォルダ内の XML/PDF → 来歴付き `DocumentPayload`）
    - `app_get_binding_plan`（Read: 単一・複数集約ペイロード → `preview_id`・`SlotOverflow`/`TooLong` 付き `DiffPlan`）
    - `app_apply_binding_plan`（Edit: `preview_id` 検証付き 1-Undo 適用）
    - `app_export_binding_pdf`（File: `preview_id` 検証付き AcroForm PDF 増分保存、既存ファイル上書き拒否）
- **Phase 3（完了：Vault & Form Assist UI 接続）**:
  - `crates/ibis-formats/src/binding_ir/vault.rs` に `VaultExtractedSource`・`load_vault_binding_spec`・`extract_vault_source_bytes`・`aggregate_vault_sources`・`score_binding_spec_for_sheet` を実装。
  - `ibis-office-shell`（デスクトップ Vault `MarkdownIndex` / `Folder`）および `sorane-workspace`（WASM Vault `Folder`）で `*.binding.json` / `*.view.json` / `*mapping.json` と対応する `.xml` / `.xlsx` / `.pdf` 証憑を自動インデックス。
  - `form_assist.rs` に `FieldProvenance::ExtractedDocument` と `evaluate_*_with_sources`（解決優先度: **VC > 抽出証憑（XML/XLSX/PDF） > Vault プロフィール > 既定値**）を追加。
  - `SoraneWorkspace` の Form Assist パネルに「抽出証憑」サマリー・アセット一覧・来歴バッジ（XML 署名未検証の明示含む）を統合し、XLSX / DOCX / PDF いずれのフォーム適用にも自動連携。ベンチマーク F で実証済み。

## 申請テンプレートを soraneSend で使う

1. soraneDocs で元のブックを開き、対象シートを選ぶ。「フォーム入力支援」の「申請テンプレートの下書きを作成」を押す。
2. 原本と照合し、`.procedure.md` の `intake_fields` に申請者が記入する項目を残す。必須条件や選択肢、審査担当の `review_fields` を編集する。申請者への公開案内は `applicant_guide` に、項目ごとの記入例や注意は `input_help` に記載する。[申請テンプレートの作り方と書式](https://github.com/sorane-dev/send/blob/main/docs/procedure-template-ja.md)
3. soraneSend の読み込み画面で保存したファイルを選び、「申請者として試す」で入力欄と確認画面を確認する。添付の受け取りや締切による受付停止が必須の場合は、対応する受付方法を用意する。台帳に登録して Spot の受付招待を発行し、主催者確認コードを申請者に案内する。[soraneSend の読み込み画面](https://send.sorane.dev/app/#procedure-template)
4. 申請者は Spot のチャットで案内を尋ねながら回答する。一覧形式のフォームにも切り替えられる。確認画面で主催者確認コードと回答を照合し、本人が承認すると暗号化して送信する。

候補は対象シートに一致するフォーム対応表、名前付きセル、既知の見出しの順に調べる。元のブックとセルの入力値は Docs に残る。フォームのパターンに合わない欄や他シートの項目は、原本を見ながら下書きに追記する。MCP では `app_get_procedure_template_draft` で同じ下書きを取得できる。

下書きの新規作成ごとに新しい手続き ID が割り当てられる。既存の手続きを改版するときは、保存済みの `.procedure.md` を開き、`id` を保って `version` を更新する。
