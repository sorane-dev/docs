# sorane-vc

`sorane-vc` is a thin extension crate built on top of [`ibis-vc`](../ibis-vc).

- **`ibis-vc`** owns core Verifiable Credential primitives and spreadsheet integration:
  - RFC 9901 SD-JWT & SD-JWT VC issuance, parsing, selective presentation, and verification (`verify`, `sd_jwt`, `sd_jwt_import`, `sd_jwt_schema`)
  - ISO/IEC 18013-5 mdoc / CBOR / COSE_Sign1 & COSE_Encrypt0 (`sd_jwt_mdoc`)
  - OpenID4VP 1.0 requests & `direct_post` validation (`direct_post`)
  - Worksheet `DefinedName` / `FormControl` claim bindings (`sd_jwt_binding`)
  - Dual native (`ring`) + WASM (`sha2` / `getrandom`) crypto backends
- **`sorane-vc`** adds soraneDocs-specific extensions only:
  - `civ_dc`: Japanese civic/identity claim schemas & issuance (`MyNumberCardClaims`, `DriversLicenseClaims`, `PassportClaims`, passkey holder-binding verification, UI claim trees)
  - `ecdsa_sd_2023`: W3C Data Integrity `ecdsa-sd-2023` selective-disclosure proofs
  - `sd_jwt_binding`: 8-variant `SdJwtTemplateKind` (delegating `Pid` & `Iso18013Mdl` to `ibis-vc` with Japanese words, plus 6 extra Japanese templates)
  - `p256_point`: NIST P-256 point arithmetic via `p256` (`sorane-identity` PACE helper)
  - `demo_issuer_key()` / `demo_holder_key()`: deterministic sandbox keys kept out of `ibis-vc` (K0072 D6-B)
