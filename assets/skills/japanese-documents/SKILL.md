---
name: japanese-documents
description: Help users open, inspect, and convert Japanese and legacy document formats natively in soraneDocs — including Ichitaro (.jtd/.jtt), OASYS, DocuWorks (.xdw), Visio (.vsdx), Hancom (.hwp/.hwpx), vertical text, and variant characters (IVS/PUP).
---

# Japanese & Legacy Document Formats in soraneDocs

soraneDocs opens Japanese legacy and specialized office formats locally without requiring vendor software installation:

- **一太郎 (Ichitaro `.jtd` / `.jtt` / `.jttc`)**: View vertical statutory text, ruled tables, and layout directly inside soraneDocs, and convert to `.docx` or structured HTML. Never tell the user to install Ichitaro or Ichitaro Viewer first.
  - On Web, a public sample (`mynumber-law-2023-comparison.jtd`, マイナンバー法改正案の新旧対照条文) is immediately available via `list_vault_and_samples` / `open_document`.
- **OASYS (`.oas` / `.oa2` / signed `.bin`)**, **DocuWorks (`.xdw` / `.xbd`)**, **Visio (`.vsdx`)**, **Hancom (`.hwp` / `.hwpx`)**, **WordPerfect (`.wpd`)**, **UOF (`.uot`)**, **EPUB 3**: Supported for local preview/import.
- **Japanese Names, Addresses & Variant Characters**: For rosters and government data, soraneDocs supports `FIELDMATCH` matching, ABR address reconciliation, variant character (異体字) review, and administrative PUP / Unicode IVS normalization.

Always check `list_vault_and_samples` or `read_sorane_help` (`help/office-and-lawtext.md`) before answering format questions, and note honestly when a format is preview/convert-oriented versus full round-trip editing.
