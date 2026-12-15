# soraneDocs AI スタック構成と収束計画

本ドキュメントは、soraneDocs における AI 関連コードの 3 系統（UI／ターン実行、プロバイダ通信基盤、ヘッドレス文書サービス・MCP）の責務境界、重複・乖離箇所、および段階的な収束方針を整理する。実装分割の前提は [`crates/ibis-office-shell/src/ai_assistant/`](../../crates/ibis-office-shell/src/ai_assistant/mod.rs) に置く。

## 現状の 3 サーフェス構造

```mermaid
flowchart LR
    UI["ibis-office-shell/src/ai_assistant/<br/>サイドバー・開始カード・レビュー・ターン制御・内蔵ツール分岐"]
    AI["ibis-office-shell/src/ai/<br/>接続・鍵封印・HTTP/Bedrock通信・DLP判定・送信ログ"]
    SVC["ibis-doc-service + ibis-mcp<br/>単一ツールカタログ・ヘッドレス文書編集・MCP stdio/HTTP"]

    UI --> AI
    UI --> SVC
    SVC -->|"Live Link (desktop)"| UI
```

### 1. エディタ統合・エージェントループ（`crates/ibis-office-shell/src/ai_assistant/`）

旧来の単一モジュール（`ai_assistant.rs` 約 11,600 行）を次のサブモジュールに分離した領域であり、`BaseEditor` 上の状態・パネル描画・プロンプト組み立て・ターンループを司る。ハーネス生成の共通 SSOT は [`crates/sorane-github/src/assistant_harness.rs`](../../crates/sorane-github/src/assistant_harness.rs) にある（詳細は [AI アシスタント・ハーネス設計](ai-assistant-harness.md)）。

| サブモジュール | 主な責務 |
| --- | --- |
| `mod.rs` | `AiAssistantState` / `AssistantTurn` / `TextBudget`、共通コンテキスト構築、テスト |
| `panel_ui.rs` / `start_card.rs` | 右サイドバーパネルおよびスタート画面チャットカードの描画 |
| `desktop_run.rs` | デスクトップ／ネイティブ環境でのストリーミング送信とツール往復ループ |
| `browser_ai.rs` | WASM（ブラウザ）版のモデルカタログ取得、スコープ確認、ターン送信 |
| `connection_acp.rs` | 外部 ACP エージェント接続・プロンプト送信 |
| `mobile_voice.rs` | Android ローカルモデル・音声セッション／Gemini Live 連携 |
| `review.rs` | `AssistantReview`・差分適用・EDINET/レポート更新ハンドオフ |
| `launcher_analysis.rs` | 添付ファイル・分析データセット選択・ランチャーツール実行・試行検査 |
| `tools_dispatch.rs` / `tools_{xlsx,pptx,law}.rs` | エディタ内部ターンでの文書／表／スライド／法制執務ツール分岐 |

### 2. プロバイダ通信・認証・DLP 基盤（`crates/ibis-office-shell/src/ai/`）

エディタ UI から独立したプロトコル層として、各プロバイダ（OpenAI 互換・Anthropic・Gemini・GitHub Copilot・AWS Bedrock プロファイル／SSO）のリクエスト構築、SSE ストリーミング解釈、`key_seal.rs`（Web AES-GCM）、送信先判定（`client.rs` の `goes_to_this_computer` 等）、送信ログ（`send_log.rs`）、チャットカード部品（`chat.rs`, `chat_ui.rs`, `panel.rs`, `tools.rs`, `tool_words.rs`）を提供する。

### 3. ヘッドレス文書サービスと MCP（`crates/ibis-doc-service/`・`crates/ibis-mcp/`）

- [`crates/ibis-doc-service/`](../../crates/ibis-doc-service/src/lib.rs) は GPUI 非依存で `Service`・`catalog`・`DraftToolContext` および各形式（DOCX / XLSX / PPTX / PDF / Lawtext / オントロジー / 電子申請・Delivery）のツール実装を持つ。
- [`crates/ibis-mcp/`](../../crates/ibis-mcp/src/lib.rs) は MCP stdio/HTTP サーバ（`Server`, `protocol.rs`, `http.rs`, `stdio.rs`）として `ibis-doc-service` を公開し、起動中のエディタとは `live_link` で接続する。

## 重複と乖離の主な論点

1. **ツール引数定義と実行ロジックの二重化**: `ai_assistant/tools_{dispatch,xlsx,pptx,law}.rs` と `ai/tools.rs` が持つエディタ内ツール解釈の一部が、`ibis-doc-service` 側のツールカタログ・操作と個別に保守されており、エラー表現やパラメータ検証に差分が生じやすい。
2. **送信前ガード（DLP・レビュー・スコープ制限）の分散**: `ai/client.rs` の送信先検査、`ai/send_log.rs`、`ai_assistant/review.rs` の差分プレビュー、`browser_ai.rs` の `[文書]`／選択範囲確認が別々の経路に置かれている。
3. **ランタイム制御の並行実装**: Desktop（`desktop_run.rs`）・Browser（`browser_ai.rs`）・ACP（`connection_acp.rs`）・Voice（`mobile_voice.rs`）が、それぞれ中断フラグ、進捗通知、`TextBudget` による切り詰めを個別に実装している。

## 段階的収束計画

- **Phase 1（完了・Issue #578）**: モノリシックな `ai_assistant.rs` を機能別サブモジュールへ機械分割し、責務境界と既存テスト（`assistant_review_tests` 等）を保ったまま依存関係を可視化する。
- **Phase 2（文書ツール経路の統一）**: `ai_assistant/tools_*` に残存する文書・表計算・プレゼン操作を `ibis-doc-service` の `DraftToolContext` / 共通アダプタ経由へ段階的に寄せ、`catalog` を Desktop・Web・MCP 共通の単一ツール定義源とする。
- **Phase 3（ターン実行とガードの共通化）**: 送信前コンテキスト生成・添付抜粋・DLP 検査・キャンセル制御を共通の状態機械へ抽出し、トランスポート差分（ネイティブ HTTP / WASM `fetch` / ACP / Live Voice）だけをアダプタ側に閉じ込める。

## 非目標（スコープ外）

- GPUI に依存する UI 描画（`panel_ui.rs`, `start_card.rs`）を `ibis-doc-service` や `ibis-mcp` へ統合すること（ヘッドレス層の非 UI 原則を維持する）。
- `sorane-dev/send` が所有する配送プロトコル／リレー実装を本リポジトリへ取り込むこと（[soraneSend 統合境界](soranesend-integration.md) を維持する）。
- `ibis-mcp` stdio サーバにブラウザ向け WASM ワーカー／ローカル推論ランタイムを抱え込むこと。

## 関連ドキュメント

- [AI アシスタント・ハーネス設計](ai-assistant-harness.md)
- [フォーク機能差分](../fork-feature-differences.md)
- [soraneSend 統合境界](soranesend-integration.md)
