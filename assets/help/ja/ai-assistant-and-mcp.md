---
type: help
title: AI アシスタント・Agent Skills・MCP / ACP 連携
description: 内蔵 AI アシスタント、組み込みスキル、AGENTS.md / MEMORY.md、外部 ACP エージェント、MCP サーバーの使い方
tags: [help, ai, assistant, skills, mcp, acp]
help_version: 1
profile: sorane-okf/0.1
---

# AI アシスタント・Agent Skills・MCP / ACP 連携

[[help/index|← ヘルプ目次に戻る]]

soraneDocs は、文書編集・サンプル探索・電子申請・法制執務・データ分析を支援する **AI アシスタント** と、外部エージェントと連携する **MCP / ACP** を標準搭載しています。

## 1. 内蔵 AI アシスタント（Web / デスクトップ / モバイル）

- **文書を開く前（ランチャー状態）**：Vault 内ファイルの検索・オープン、内蔵サンプル（一太郎 `.jtd`・法令 `.lawtext`・Excel・Marp・Mermaid 等）の体験、新規 Markdown ノート作成、電子申請の開始をチャットから直接指示できます。
- 起動時のチャットで「サンプルを開く」または「Vault の文書」を選ぶと、AI 接続なしで一覧が表示されます。文書名のリンクを押すとアプリ内で開きます。Markdown リンクは、内蔵サンプルなら `[ナレッジノート](./help/samples/knowledge-note.md)`、開いているローカル Vault 内なら `[議事録](./vault/notes/minutes.md)` のように指定します。Web のサンプルやクラウド Vault には一覧が返すリンクを使えます。
- **文書を開いている状態**：DOCX / XLSX / PPTX / Markdown / Mermaid の読み取りと変更案の作成を行います。デスクトップ版ではすべての編集が **レビュー用の変更案（下書き）** として提示され、適用後も 1 回の Undo で戻せます。
- **対応接続先**：Web 版は GitHub Copilot、Google Gemini（OAuth）、OpenAI 互換 / Gemini / Claude の直接接続に対応。デスクトップ版はこれに加えて Amazon Bedrock（API キー / AWS SSO）にも対応します。

## 2. 組み込みスキルとワークスペーススキル（Agent Skills）

- soraneDocs には、ナビゲーション、電子申請、一太郎などの日本固有文書、法制執務、データ品質・VC 向けの **組み込みスキル** があらかじめ用意されています。
- 作業フォルダーを開くと、`.agents/skills/<名前>/SKILL.md` に配置した独自スキルも自動認識され、アシスタントから選択・参照できます。
- プロジェクト固有の運用ルールは `AGENTS.md`、継続メモは `MEMORY.md` としてフォルダー欄から明示的に有効化できます。

## 3. 外部 ACP エージェントと MCP サーバー

- **ACP エージェント**（macOS / Linux）：OpenCode、Claude Code（`claude-agent-acp`）、Gemini CLI、Codex 等を右サイドバーから接続し、開いている文書の下書き編集を任せられます。
- **MCP サーバー**：`ibisOffice --mcp --allow-dir <dir>` でファイル操作、`ibisOffice --mcp --assistant-workspace <dir>` で起動中 GUI のライブ Assistant と連携できます。MCP の `resources/list` と `prompts/list` からも soraneDocs のガイドとスキルを参照できます。


### Claude Code と同じ Amazon Bedrock に接続する

Claude Code が動いているターミナルから soraneDocs の実行ファイルを起動します。macOS でアプリが開いている場合は、終了してから次を実行してください。

```sh
/Applications/ibisOffice.app/Contents/MacOS/ibisOffice
```

アシスタントの「自動」を使うと、`CLAUDE_CODE_USE_BEDROCK=1` が設定されている場合に Bedrock に接続します。「設定 > AI」で Amazon Bedrock 接続を追加する場合は、AWS プロファイルを「自動」、リージョンと接続先 URL を空欄にします。モデルを選んでいなければ、接続テストと推論に `ANTHROPIC_MODEL` を使います。環境から取得した値は接続設定に保存されません。Finder から起動する場合は、必要に応じて AWS プロファイルやモデルを明示的に選んでください。
