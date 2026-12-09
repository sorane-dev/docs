---
type: help
title: AI Assistant, Agent Skills & MCP / ACP Integration
description: Using the built-in AI Assistant, built-in and workspace skills, AGENTS.md / MEMORY.md, external ACP agents, and MCP server
tags: [help, ai, assistant, skills, mcp, acp]
help_version: 1
profile: sorane-okf/0.1
---

# AI Assistant, Agent Skills & MCP / ACP Integration

[[help/index|← Back to Help Index]]

soraneDocs includes a built-in **AI Assistant** for document editing, sample exploration, electronic filing, legislative drafting, and data analysis, along with **MCP** and **ACP** integration for external agents.

## 1. Built-in AI Assistant (Web / Desktop / Mobile)

- **Launcher mode (before opening a file)**: Search and open Vault documents, launch built-in samples (including Ichitaro `.jtd`, Lawtext, Excel, Marp, and Mermaid), create new Markdown notes, and start electronic filing directly from chat.
- Select **Open a sample** or **Vault documents** in the startup chat to list files without an AI connection. Select a document link to open it in the app. Use `[Knowledge Note](./help/samples/knowledge-note.md)` for a built-in sample or `[Minutes](./vault/notes/minutes.md)` for a file in the current local Vault. Web samples and cloud Vault files use the links provided by the list.
- **Document mode**: Inspect and propose edits for DOCX, XLSX, PPTX, Markdown, and Mermaid. On Desktop, all edits are staged as **draft proposals for review** and apply as a single Undo step.
- **Providers**: Web supports GitHub Copilot, Google Gemini (OAuth), and direct OpenAI-compatible / Gemini / Claude connections; Desktop additionally supports Amazon Bedrock (API key / AWS SSO).

## 2. Built-in & Workspace Agent Skills

- soraneDocs ships with **built-in skills** for navigation, electronic filing, Japanese legacy documents (Ichitaro/OASYS/DocuWorks), legislative drafting, and data quality / VC workflows.
- When a folder is open, workspace skills under `.agents/skills/<name>/SKILL.md` are discovered automatically. You can also opt in to workspace `AGENTS.md` and `MEMORY.md`.

## 3. External ACP Agents & MCP Server

- **ACP Agents** (macOS / Linux): Connect OpenCode, Claude Code (`claude-agent-acp`), Gemini CLI, or Codex from the Assistant sidebar to propose reviewed edits on the open document.
- **MCP Server**: Run `ibisOffice --mcp --allow-dir <dir>` for file operations or `--assistant-workspace <dir>` for the live GUI bridge. MCP `resources/list` and `prompts/list` also expose soraneDocs guides and built-in skills.


### Connect to the same Amazon Bedrock setup as Claude Code

Launch the soraneDocs executable from the terminal where Claude Code works. On macOS, quit the running app first, then run:

```sh
/Applications/ibisOffice.app/Contents/MacOS/ibisOffice
```

The Assistant's automatic selection uses Bedrock when `CLAUDE_CODE_USE_BEDROCK=1` is set. To add a named Amazon Bedrock connection under **Settings > AI**, leave the profile on **Automatic** and leave the region and endpoint URL blank. If you have not selected a model, connection tests and prompts use `ANTHROPIC_MODEL`. Values resolved from the environment are used at runtime. When starting from Finder, select an AWS profile and model explicitly if needed.
