---
type: base-view
title: Engineering Architecture Review Vault
layout: table
group_by: status
columns:
  - title
  - doc_type
  - status
  - latency_ms
---

# Engineering Architecture Review Vault

ADRs, incident postmortems, benchmark records, and a full-stack Markdown deck in one Vault:
- [`markdown-expressiveness-showcase.md`](./markdown-expressiveness-showcase.md) — `brand.yaml`・`vars:`・`<!-- _agenda -->`・`arch`（`tour:`＋`trace:`）・`wordcloud`・`roadmap`・`code-morph`・`quiz`・`:::notes`・`:::handout` を 1 ファイルで体験できる表現力ショーケース
- Run `generate_tech_review_deck` to synthesize a native editable Marp / PPTX technical review deck automatically.
