# soraneDocs AI アシスタント・ハーネス設計

## 背景と課題

AI アシスタントが「一太郎（`.jtd`）のサンプルを見たい」といった依頼に対し、soraneDocs 自身の機能や内蔵サンプルではなく、一太郎のインストール手順のような汎用チャット応答を返してしまう問題があった。主な原因は次の 3 点だった。

1. **Web 既定経路での System Prompt / ツール欠落**：`BrowserProvider::GitHubCopilot` でツール送信が無効化されていた際、`role: "system"` メッセージ自体がフィルタで削除されていた。また、`worker/github-vault.ts` や `www/sorane-github-vault.js`（Direct OpenAI / Gemini / Anthropic）でも `tools` が転送されていなかった。
2. **プロンプトの断片化**：Desktop・Web・ACP・音声（Gemini Live / Android）・MCP サーバーに短い固定文が分散しており、文書編集だけでなく一太郎等のレガシー形式、電子申請（Form Assist / Binding IR / 建築確認）、Delivery、VC、法制執務、機械可読性チェックといった soraneDocs 全体の自己認識が共有されていなかった。
3. **内蔵リソース・サンプル・スキルへの導線不足**：既存の `assets/help/` や `www/samples/` を AI がオンデマンドで検索・参照できず、組み込みスキルや MCP `resources` / `prompts` も未整備だった。

## 4 層アーキテクチャ

```mermaid
flowchart TD
    L0["Layer 0: 伝達経路<br/>全プロバイダで system / tools を確実に転送"]
    L1["Layer 1: 常駐コア・ハーネス<br/>soraneDocs の正体 / Anti-Generic 規範 / 5 大機能領域 / ルーティング"]
    L2["Layer 2: 動的ランタイム・コンテキスト<br/>Surface / 開いている文書 / 有効ツール群 / サンプル索引 / スキル一覧"]
    L3["Layer 3: オンデマンド知識・スキル・MCP<br/>search_sorane_help & read_sorane_help / Built-in Skills / MCP resources & prompts"]

    L0 --> L1 --> L2 --> L3
```

### Single Source of Truth（SSOT）

プラットフォーム非依存の `crates/sorane-github/src/assistant_harness.rs` を中核とし、次の資産を一元管理する。

- **内蔵ヘルプ**（`assets/help/{ja,en}/*.md`）：`electronic-filing.md`・`ai-assistant-and-mcp.md` を追加し、`scripts/sync-help-assets.mjs` で `worker/help-content.ts` と同期。人間向けヘルプと AI 参照ガイドを同一ソースで保つ。
- **組み込み Agent Skills**（`assets/skills/<name>/SKILL.md`）：
  - `sorane-navigation`
  - `electronic-filing`
  - `japanese-documents`
  - `legislative-drafting`
  - `data-quality-and-vc`
- **共通ハーネス生成 API**：`build_system_prompt`・`build_acp_prompt_prefix`・`mcp_server_instructions`・`voice_system_instruction`。

### 各サーフェスへの組み込み

| サーフェス | 組み込み箇所 | 挙動 |
| --- | --- | --- |
| Web（WASM） | `ai_assistant.rs` (`begin_browser_turn`), `ai_client.rs`, `worker/github-vault.ts`, `worker/google-vault.ts`, `www/sorane-github-vault.js` | 全 5 プロバイダで `system` と `tools` を転送。サンプル索引（一太郎 `.jtd` 含む）＋ヘルプ検索・スキル一覧ツールを利用可能。 |
| Desktop / Mobile | `ai_assistant.rs` (`submit_desktop_assistant`, `load_assistant_skill`, `execute_launcher_tool`) | 文書未オープン・DOCX・XLSX・PPTX の全モードで共通ハーネスを注入し、ターン毎に動的コンテキストを更新。組み込みスキルはフォルダー未選択時でも選択可能。 |
| 外部 ACP エージェント | `ai_assistant.rs` (`submit_acp_prompt`) | `build_acp_prompt_prefix` を先頭に付与し、soraneDocs の対応形式と下書きレビュー前提を共有。 |
| 音声アシスタント | `www/sorane-gemini-live.js`, `ai_assistant.rs` (`android_live_setup_json`) | soraneDocs アイデンティティ・外部ソフト案内禁止ルール・音声ツール手順を反映。 |
| MCP サーバー | `crates/ibis-mcp/src/protocol.rs`, `.agents/skills/ibis-office/SKILL.md` | `instructions` を刷新し、`resources/list`・`resources/read`（`sorane://harness/overview`, `sorane://samples/catalog`, `sorane://skills/*`, `sorane://help/*`）および `prompts/list`・`prompts/get` を提供。 |

### 追加したオンデマンドツール

`launcher_tool_definitions()`（Web・Desktop 共通）に次の 3 ツールを追加し、`list_vault_and_samples` と `open_document` も内蔵ヘルプ・サンプル（`help/...`, `help/samples/...`）に対応させた。

- `search_sorane_help`: 内蔵ヘルプ・サンプル・組み込みスキルをキーワード検索
- `read_sorane_help`: 指定ガイド（`help/...`）または組み込みスキル（`skill:<name>`）の本文取得
- `list_sorane_skills`: 組み込みスキル＋ワークスペーススキルの一覧取得

## 検証項目

- `cargo test -p sorane-github --lib`: 組み込みスキル検証、Anti-Generic 規範、一太郎／電子申請ガイド検索
- `cargo test -p ibis-mcp`: `server/discover`、`resources/list`・`resources/read`、`prompts/list`・`prompts/get`
- `cargo test -p ibis-office-shell --lib`: `filter_browser_outbound_messages` の `system` 保持、ランチャー／ハーネスツール定義
- `npm run test:web`: `worker/github-vault.ts` の Copilot `system`・`tools` 転送および `purpose: "completion"` 時の除外

## 関連設計

- [soraneDocs AI スタック構成と収束計画](ai-stack-convergence.md)
