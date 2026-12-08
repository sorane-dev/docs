---
standard_profile: itu-t
title: "Contribution on Verifiable Document Exchange Profile for X.509 / PKI"
date: "2026-12-07"
---

# Contribution on Verifiable Document Exchange Profile

```itu-header
sg: "SG17"
question: "Q11/17"
document_id: "SG17-C-042"
source: "sorane-dev (Japan)"
title: "Profile for offline verifiable document provenance using ITU-T X.509"
purpose: "Proposal"
contact: "standards@sorane.dev"
date: "2026-12-07"
keywords: ["X.509", "document provenance", "offline verification"]
```

## 1. Summary

This contribution proposes a lightweight ASN.1 attribute profile referencing [[ITU-X509]] for binding document integrity digests to organizational X.509 trust chains.

## 2. ASN.1 Module Excerpt

```asn1
DocumentProvenance ::= SEQUENCE {
    profileVersion INTEGER (1..255),
    mediaType      UTF8String,
    digestValue    OCTET STRING
}
```

## 3. References

```references
normative:
  - { id: ITU-X509, standard: "ITU-T X.509", title: "Information technology — Open Systems Interconnection — The Directory: Public-key and attribute certificate frameworks", date: "2019" }
```
