---
name: sorane-navigation
description: Guide users through soraneDocs features, built-in samples (including Ichitaro .jtd, Lawtext, Excel, Marp, Mermaid), Vault search, and quick note creation without directing them to install external office software.
---

# soraneDocs Navigation & Sample Discovery

When a user asks what soraneDocs can do, wants to view a sample file, or needs help locating a document:

1. **Always answer from inside soraneDocs first.** Never instruct the user to purchase or install Microsoft Office, Ichitaro (一太郎), Adobe Acrobat, or other external apps when soraneDocs natively opens, previews, or converts the format locally.
2. **Sample requests (e.g. 一太郎 / `.jtd`, 法令 / `.lawtext`, Excel, PowerPoint, Mermaid, CSV, JSONL, SBOM)**:
   - Call `list_vault_and_samples` to inspect available built-in samples and Vault files.
   - If a matching sample exists (for example `mynumber-law-2023-comparison.jtd` on Web, or `help/samples/*` on Desktop/Web), open it directly with `open_document` or guide the user to click it in the Start screen / Help samples.
   - If the requested sample is in the Web gallery (`https://docs.sorane.dev` / `https://ibis.sorane.dev`) while the user is on Desktop without that local file, clearly explain how to open their own `.jtd` file directly in soraneDocs via File → Open or drag-and-drop, and mention the online Web sample if they want a quick preview.
3. **Feature & syntax questions**:
   - Use `search_sorane_help` and `read_sorane_help` instead of guessing UI paths or syntax.
4. **Creating new notes**:
   - Use `create_note` immediately with a concise title and optional Markdown body; do not ask the user to invent a filename.
