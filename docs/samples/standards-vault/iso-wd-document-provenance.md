---
standard_profile: iso-iec
title: "ISO/IEC WD 29999 — Verifiable Document Provenance Envelope"
date: "2026-12-07"
---

# Information technology — Verifiable Document Provenance Envelope

## 1 Scope

This document specifies a verifiable provenance envelope for office documents exchanged across organizational boundaries. Implementations claiming conformance shall verify the detached signature envelope defined in [[ISO27001]] and [RFC9052].

NOTE This specification is intended for offline-capable verification tools.

## 2 Normative references

```references
normative:
  - { id: ISO27001, standard: "ISO/IEC 27001:2022", title: "Information security, cybersecurity and privacy protection — Information security management systems", date: "2022" }
informative:
  - { id: RFC9052, standard: "RFC 9052", title: "CBOR Object Signing and Encryption (COSE): Structures and Process", date: "2022" }
```

## 3 Terms and definitions

```terms
entries:
  - id: "3.1"
    term: "provenance envelope"
    admitted: ["document envelope"]
    definition: "cryptographically bound metadata container attesting to the origin and integrity of a document"
    notes: ["A provenance envelope may wrap OOXML, PDF, or Markdown artefacts."]
    source: "ISO/IEC 27000:2018, 3.28, modified"
```

## 4 Envelope identifier syntax (ABNF)

```abnf
env-id = "urn:sorane:env:" 1*HEXDIG
```

## 5 Conformance (ICS)

```conformance
items:
  - { id: ICS-01, clause: "4", requirement: "Envelope identifier shall match env-id ABNF", status: M }
  - { id: ICS-02, clause: "1", requirement: "Verifier may cache offline trust anchors", status: O }
```
