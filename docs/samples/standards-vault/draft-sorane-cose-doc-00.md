---
standard_profile: ietf-rfc
docname: draft-sorane-cose-doc-00
title: "COSE Detached Provenance Envelopes for Office Documents"
abbrev: "COSE Doc Provenance"
category: std
ipr: trust200902
date: "2026-12-07"
area: Security
workgroup: COSE Working Group
authors:
  - fullname: "Masanori K."
    initials: "M."
    surname: "K."
    organization: "sorane-dev"
    email: "standards@sorane.dev"
---

# COSE Detached Provenance Envelopes for Office Documents

## Abstract

This document defines a compact CBOR/COSE envelope for carrying verifiable provenance and integrity proofs alongside OOXML, PDF, and Markdown documents.

## 1. Conventions and Terminology

The key words MUST, MUST NOT, REQUIRED, SHALL, SHALL NOT, SHOULD, SHOULD NOT, RECOMMENDED, NOT RECOMMENDED, MAY, and OPTIONAL in this document are to be interpreted as described in BCP 14 [[RFC2119]] [[RFC8174]] when, and only when, they appear in all capitals, as shown here.

## 2. Envelope Header Format

Every sender MUST encode the 32-bit framing prefix in network byte order as specified below.

```bitfield
bits: 32
fields:
  - { name: "Version", bits: 4 }
  - { name: "Flags", bits: 4 }
  - { name: "Profile", bits: 8 }
  - { name: "PayloadLen", bits: 16 }
```

## 3. CDDL Schema

```cddl
doc-envelope = {
  1 => uint,
  2 => tstr,
  3 => bstr,
}
```

## 4. Security Considerations

Verifiers MUST validate the digest over the exact serialized bytes before presenting trust indicators to end users as recommended in [RFC9052].

## 5. IANA Considerations

```iana
registry: "COSE Document Envelope Profiles"
entries:
  - { value: "1", name: "ooxml-detached-v1", description: "Detached COSE proof for OOXML packages", reference: "This document" }
  - { value: "2", name: "pdf-detached-v1", description: "Detached COSE proof for PDF/A files", reference: "This document" }
```

## 6. References

```references
normative:
  - { id: RFC2119, standard: "RFC 2119", title: "Key words for use in RFCs to Indicate Requirement Levels", date: "1997" }
  - { id: RFC8174, standard: "RFC 8174", title: "Ambiguity of Uppercase vs Lowercase in RFC 2119 Key Words", date: "2017" }
informative:
  - { id: RFC9052, standard: "RFC 9052", title: "CBOR Object Signing and Encryption (COSE): Structures and Process", date: "2022" }
```
