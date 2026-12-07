---
marp: true
theme: carbon
paginate: true
footer: "soraneDocs — Technical Design & Architecture Deck"
---

# Pure-Rust Document Architecture
## RFC & Design Review Deck — 100% Markdown / YAML

- **Git-diffable Source**: Architecture diagrams, ADRs, benchmarks, and code live in one Markdown file
- **Native Editable PPTX**: Every zone, card, arrow, bar, and code box is editable in PowerPoint
- **Pluggable CSP Icons**: Ready for `aws:*`, `gcp:*`, `azure:*`, `cf:*`, and `k8s:*` asset packs

:::notes
Welcome to the technical design review deck.
Every slide in this presentation is generated directly from Markdown/YAML with zero external binaries.
Speaker notes written inside :::notes blocks are exported to native PowerPoint notesSlide XML.
:::

---

# System Architecture (YAML `arch` + CSP Taxonomy)

```arch
title: Multi-Cloud Edge-to-Core Document Pipeline
zones:
  - id: edge
    label: Edge / Client
    color: orange
    nodes:
      - { id: web, label: Web App, sub: WebGPU + WASM, icon: browser }
      - { id: worker, label: API Worker, sub: Cloudflare Workers, icon: cf:workers }
  - id: compute
    label: Cloud Compute
    color: blue
    nodes:
      - { id: fn, label: Render Function, sub: AWS Lambda, icon: aws:lambda }
      - { id: k8s, label: Batch Cluster, sub: Kubernetes Pod, icon: k8s:pod }
  - id: data
    label: Analytics & Storage
    color: green
    nodes:
      - { id: s3, label: Artifact Store, sub: AWS S3, icon: aws:s3 }
      - { id: bq, label: Telemetry DW, sub: BigQuery, icon: gcp:bigquery }
edges:
  - web <-> worker: HTTPS
  - worker -> fn: gRPC
  - worker --> k8s: Queue
  - fn -> s3: PutObject
  - k8s --> bq: Stream
```

:::notes
Each node uses a provider-qualified icon reference (cf:workers, aws:lambda, k8s:pod, aws:s3, gcp:bigquery).
Today they render as crisp native CSP-colored badges; later, user-mounted official CSP SVG packs plug directly into the same schema.
:::

---

# ADR-012: Pure-Rust Native OOXML Layout Engine

```adr
id: ADR-012
title: Pure-Rust OOXML Auto-Layout & Native Shape Renderers
status: ACCEPTED
context: Engineering teams write RFCs and ADRs in Markdown, but manually rebuild slides in PowerPoint or draw.io for design reviews.
decision: Implement a pure-Rust auto-layout engine with YAML-declarative native shapes inside ibis-formats.
options:
  - name: Pure-Rust Native OOXML
    chosen: true
    pros: Zero external binaries, runs offline in browser WASM, 100% editable shapes in PowerPoint
    cons: Requires custom CJK text metrics and geometric diagnostics
  - name: Headless Chromium + Marp
    chosen: false
    pros: Full CSS Flexbox and Grid support out of the box
    cons: Heavy browser runtime, outputs non-editable raster or PDF slides
consequences: Full 16-slide walkthrough compiles in <20ms in WASM with 0 geometric layout warnings.
```

---

# Focused Code Walkthrough (`title` + `{lines}`)

```rust title="crates/ibis-formats/src/markdown/tech_slides.rs" {3,7-9}
pub struct CspIconRef {
    pub provider: Option<String>,
    pub service: String,
}

impl CspIconRef {
    pub fn parse(raw: &str) -> Self {
        let trimmed = raw.trim().to_ascii_lowercase();
        if let Some((p, s)) = trimmed.split_once(':') {
            Self { provider: Some(p.into()), service: s.into() }
        } else {
            Self { provider: None, service: trimmed }
        }
    }
}
```

---

# Reproducible CLI Verification (`terminal`)

```terminal title="zsh — sorane-dev/docs"
$ cargo test -p ibis-formats --lib markdown::tests::slide_auto_layout_
   Compiling ibis-formats v0.8.0
    Finished `test` profile [unoptimized + debuginfo] target(s) in 4.12s
running 11 tests
test markdown::tests::slide_auto_layout_tech_architecture_deck ... ok
test result: ok. 11 passed; 0 failed; 0 ignored
$ ibis-office --export ai-json www/samples/tech-architecture-showcase.md
✓ 6 slides verified — 0 geometric layout warnings
```

---

# Performance Benchmark (`bench`)

```bench
title: 16-Slide PPTX Generation Latency (Cold Start)
unit: ms
lower_is_better: true
items:
  - { label: "Headless Browser + PDF-to-PPTX", value: 420, baseline: true }
  - { label: "Node.js PPTXGen + Mermaid CLI", value: 185 }
  - { label: "soraneDocs Pure-Rust WASM", value: 18, highlight: true }
```

:::notes
Highlight the 23.3x cold-start speedup over headless browser pipelines.
Because everything is pure Rust, it runs identically on desktop, CLI, MCP server, and browser WASM.
:::

---

# Binary Frame Header (`bitfield`)

```bitfield
title: soraneDocs Envelope Header (32-bit aligned words)
bits: 32
fields:
  - { name: Version, bits: 4, color: blue, note: "v2" }
  - { name: Flags, bits: 4, color: orange, note: "enc/sig" }
  - { name: Msg Type, bits: 8, color: purple }
  - { name: Payload Length, bits: 16, color: green, note: "bytes" }
  - { name: Sequence ID, bits: 32, color: slate, note: "monotonic u32" }
```

---

# API Endpoint Contract (`api`)

```api
method: POST
path: /v1/slides/diagnose
status: "200 OK"
summary: Run pure-Rust geometric layout diagnostics on a Markdown presentation
request: |
  {
    "format": "marp",
    "theme": "carbon",
    "check": ["out_of_bounds", "shape_overlap", "text_overflow"]
  }
response: |
  {
    "slides": 8,
    "issues": [],
    "status": "clean"
  }
```
