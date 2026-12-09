---
title: Signed Document Provenance Protocol (IETF Internet-Draft / Standards Showcase)
standard_body: IETF
docname: draft-sorane-cose-doc-00
author: Sorane Standards Working Group
date: 2026-12-08
---

# Signed Document Provenance Protocol Showcase

本ドキュメントは、**Markdown だけで IETF Internet-Draft / ISO・IEC / ITU-T 国際標準仕様書を執筆し、そのまま Word（`.docx`）および提出用 `xml2rfc v3` XML へ変換できる** ことを示すショーケースです（`https://docs.sorane.dev` でライブプレビュー・自動診断・XML 書き出しが可能）。

## 1. Introduction and Requirements Language

This specification defines a compact COSE-based provenance envelope for verifying office documents across heterogeneous viewers [[RFC9052]].

The key words "MUST", "MUST NOT", "REQUIRED", "SHALL", "SHALL NOT", "SHOULD", "SHOULD NOT", "RECOMMENDED", "NOT RECOMMENDED", "MAY", and "OPTIONAL" in this document are to be interpreted as described in BCP 14 [[RFC2119]] [[RFC8174]] when, and only when, they appear in all capitals, as shown here.

## 2. Terminology (`terms`)

```terms
- id: TERM-01
  term: Provenance Envelope
  definition: A CBOR-encoded container binding a document digest to a COSE_Sign1 signature and issuer metadata.
  note: Compliant with ISO/IEC 10241-1 terminological entry structure.
- id: TERM-02
  term: Verifier
  definition: A relying party implementation that validates the Provenance Envelope before rendering trust indicators.
```

## 3. Packet Header Format (`bitfield`) and Protocol Flow (`ascii-art`)

The binary framing header MUST follow the 32-bit aligned layout below (rendered as vector SVG in DOCX/Web and as a 72-column ASCII diagram in `xml2rfc v3`):

```bitfield
bits: 32
fields:
  - { name: "Version", bits: 4 }
  - { name: "Flags", bits: 4 }
  - { name: "Alg ID", bits: 8 }
  - { name: "Payload Length", bits: 16 }
  - { name: "Document SHA-256 Digest Prefix (32 bits)", bits: 32 }
```

The end-to-end verification sequence is illustrated below (auto-upgraded from RFC-compatible ASCII art to Pure-Rust SVG):

```ascii-art
+-------------+   COSE Envelope   +-------------+   Trust Check   +-------------+
|   Issuer    | ----------------> |  Verifier   | --------------> |  Trust List |
+-------------+                   +-------------+                 +-------------+
```

## 4. Conformance Requirements (`conformance`) and Test Vectors (`test-vectors`)

```conformance
profile: Core Verifier Profile v1
items:
  - { id: CONF-01, clause: "3", requirement: "Parse 32-bit framing header and reject unknown Version", status: M, support: Yes }
  - { id: CONF-02, clause: "5", requirement: "Verify COSE_Sign1 Ed25519 signature per [[RFC9052]]", status: M, support: Yes }
  - { id: CONF-03, clause: "6", requirement: "Validate optional timestamp token", status: O, support: Optional }
```

```test-vectors
suite: COSE Provenance Envelope v1
algorithm: Ed25519 / SHA-256
vectors:
  - id: TV-STD-01
    description: "Valid COSE_Sign1 envelope with Version=1"
    input: "10010020a101275820736f72616e652d636f7365"
    key: "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
    expected: "VALID"
  - id: TV-STD-02
    description: "Modified payload digest MUST be rejected"
    input: "10010020a101275820736f72616e652d636f7366"
    key: "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
    expected: "REJECT"
```

## 5. Security Considerations

Verifiers MUST validate the COSE signature and certificate chain before displaying any authenticity badge. Implementations MUST reject envelopes whose Version field is unsupported or whose SHA-256 digest does not match the canonical document bytes [[RFC9052]].

## 6. IANA Considerations (`iana`)

```iana
registry: Media Types
action: Register new media type for Provenance Envelope
entries:
  - { code: "application/cose-doc+cbor", description: "Signed Document Provenance Envelope", reference: "This document" }
```

## 7. References (`references`)

```references
- id: RFC2119
  kind: normative
  title: Key words for use in RFCs to Indicate Requirement Levels
- id: RFC8174
  kind: normative
  title: Ambiguity of Uppercase vs Lowercase in RFC 2119 Key Words
- id: RFC9052
  kind: normative
  title: CBOR Object Signing and Encryption (COSE) Structures and Process
```
