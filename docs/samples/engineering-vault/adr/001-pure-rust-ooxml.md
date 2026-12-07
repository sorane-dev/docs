---
title: Pure-Rust OOXML Layout Engine
doc_type: adr
id: ADR-001
status: ACCEPTED
latency_ms: 18
context: Engineering teams write RFCs and ADRs in Markdown, but manually rebuild slides for reviews.
decision: Build a pure-Rust auto-layout engine with native editable PowerPoint shapes inside ibis-formats.
consequences: Cold-start PPTX generation runs in 18 ms in browser WASM with zero external binaries.
tags: [adr, architecture, rust]
---

# ADR-001: Pure-Rust OOXML Layout Engine

Adopted pure-Rust auto-layout so Markdown/YAML in Git compiles directly to editable `.pptx`.
