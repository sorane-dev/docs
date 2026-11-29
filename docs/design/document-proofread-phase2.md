# 文書・スライド向け文章校正・表記ゆれチェック（Phase 2）設計仕様

最終更新: 2026-11-28

## 1. 背景と目的

既存のスペルチェック（`crates/ibis-office-shell/src/spelling.rs`）は macOS の `NSSpellChecker` に依存しており、Wasm（`ibis.sorane.dev`）・Linux・Windows では動作しない。
Phase 1（[data-cleansing-phase1.md](data-cleansing-phase1.md)）で構築した Wasm・オフライン完結の正規化基盤を拡張し、Word・Markdown・スライド等の文書向けに **「決定論的・高速・誤検知の少ない日本語ルールベース校正＆表記ゆれチェック」** を提供する。

将来的には Phase 3 として、デスクトップ版の AI アシスタント（`ai_tools.rs`）による文脈依存のリライト提案とも同じ `ProofreadFinding` 形式で統合する。

---

## 2. アーキテクチャ

- **`crates/ibis-doc-model/src/doc_proofread.rs`（純粋 Rust / Wasm 完結コア）**
  - 外部形態素解析辞書やネットワーク通信を必要とせず、`wasm32-unknown-unknown` 上で軽量・高速に動作する。
  - 入力は汎用的な段落/ブロック列（`&[&str]` または `(block_id, &str)`）とし、`FlowDocument`（Word / Markdown）や `Presentation`（PowerPoint）から共通利用できる。
- **診断モデル（`ProofreadFinding`）**
  - `rule_id`: ルール識別子（例：`proofread.punctuation_mix`, `proofread.style_mix`, `proofread.bracket_mismatch`, `proofread.variant_consistency`, `proofread.redundant`, `proofread.ranuki`, `proofread.hygiene`）
  - `severity`: `CleanseSeverity`（`Info` / `Warning` / `Error`）を Phase 1（`data_cleanse.rs`）と共有
  - `block_index`: 対象段落・ブロックのインデックス
  - `start` / `end`: ブロック内文字オフセット（`char` 単位）
  - `matched`: 指摘箇所の文字列
  - `suggestion`: 任意の置換候補（`Option<String>`）
  - `message`: 利用者向けの説明

---

## 3. Phase 2 校正ルール仕様（オフライン完結）

1. **文字ハイジーン（`data_cleanse` 共有）**
   - ゼロ幅スペース・NBSP・制御文字の混入、NFD（濁点分離）の検出と除去/NFC 修正候補の提示。
2. **句読点の混在検出（`proofread.punctuation_mix`）**
   - 文書全体で「、。」系と「，．」系の出現数を集計し、多数派スタイルと異なる句読点を含む箇所を指摘（統一候補を提示）。
3. **文体（敬体・常体）の混在検出（`proofread.style_mix`）**
   - 段落末の「です・ます調」と「だ・である調」を集計し、文書内で混在している場合に少数派の段落を指摘する。
4. **括弧・引用符の対応チェック（`proofread.bracket_mismatch`）**
   - `「」`, `『』`, `（）`, `()`, `【】` の開き・閉じ不整合を段落単位で検出する。
5. **表記ゆれ検出（`proofread.variant_consistency`）**
   - 文書内の代表的な日本語表記ゆれグループ（例：`サーバー`/`サーバ`、`ユーザー`/`ユーザ`、`行う`/`行なう`、`ください`/`下さい`、`できる`/`出来る` 等）について、複数表記が混在する場合に多数派表記への統一を提案する。
6. **冗長表現・重言の検出（`proofread.redundant`）**
   - 「まず最初に」「一番最初」「約〜くらい」「頭痛が痛い」「後で後悔」等の代表的な重言・冗長表現を検出し、簡潔な修正候補を提示する。
7. **ら抜き言葉の検出（`proofread.ranuki`）**
   - 五段動詞の可能形を誤検知しないよう、代表的な一段・カ変動詞のら抜き表現（「食べれる」「見れる」「来れる」「寝れる」「起きれる」「考えれる」等）に限定して検出し、「〜られる」の候補を提示する。

---

## 4. 段階的実装ステップ

1. **Step 1**: `crates/ibis-doc-model/src/doc_proofread.rs` の純粋 Rust コア実装＋単体テスト＋Wasm ビルド確認。
2. **Step 2**: `ibis-office-docx` / `ibis-office-shell` の校閲サイドバーへの統合、および英語オフラインスペルチェック（`harper` 等）の接続検討。
