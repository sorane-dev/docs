// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Verifiable Credentials (SD-JWT VC, ISO mDoc/CBOR, ECDSA-SD-2023), OID4VP 1.0,
//! Japanese identity claims (MyNumber / Driver's License / Passport), and
//! spreadsheet claim-binding engine for soraneDocs.

pub mod civ_dc;
pub mod ecdsa_sd_2023;
pub mod sd_jwt;
pub mod sd_jwt_binding;
pub mod sd_jwt_import;
pub mod sd_jwt_mdoc;
pub mod sd_jwt_schema;

pub use civ_dc::{
    BindingProofVerification, DRIVERS_LICENSE_MDOC_DOCTYPE, DRIVERS_LICENSE_MDOC_NAMESPACE,
    DRIVERS_LICENSE_VC_DEFAULT_VCT, DriversLicenseClaims, HOLDER_PASSKEY_BINDING_PURPOSE,
    HolderPasskeyBindingPayload, HolderPasskeyBindingProof, MYNUMBER_MDOC_DOCTYPE,
    MYNUMBER_MDOC_NAMESPACE, MYNUMBER_VC_DEFAULT_VCT, MyNumberCardClaims, PASSPORT_MDOC_DOCTYPE,
    PASSPORT_MDOC_NAMESPACE, PASSPORT_VC_DEFAULT_VCT, PassportClaims, SHA256_DIGEST_INFO_PREFIX,
    VcCredentialSummary, VcTreeNode, build_vc_claim_tree, build_vc_claim_tree_from_parsed,
    claim_display_label, compute_p256_jwk_thumbprint, credential_type_label,
    extract_rsa_pubkey_from_x509_der, issue_drivers_license_mdoc, issue_drivers_license_sd_jwt,
    issue_mynumber_mdoc, issue_mynumber_sd_jwt, issue_passport_mdoc, issue_passport_sd_jwt,
    rsa_public_jwk, sha256_digest_info, summarize_vc_claim_value, verify_rsa_pkcs1v15_sha256,
};
pub use ecdsa_sd_2023::{
    DATA_INTEGRITY_PROOF_TYPE, ECDSA_SD_2023_CRYPTOSUITE, EcdsaSd2023BaseProof,
    EcdsaSd2023DerivedProof, EcdsaSd2023ProofOptions, EcdsaSd2023Verification,
    derive_ecdsa_sd_2023_proof, issue_civ_ecdsa_sd_2023, issue_ecdsa_sd_2023_base_proof,
    verify_ecdsa_sd_2023_derived_proof,
};
pub use sd_jwt::{
    DcqlCredentialQuery, DcqlCredentialSet, Es256KeyPair, Es256VerifyingKey,
    ExistingSdJwtPresentation, JwsSigner, JwsVerifier, KeyBindingJwtOutput, Oid4vpRequest,
    PLACEHOLDER_VERIFIER_CLIENT_ID, PreparedExternalSdJwtPresentation, SdJwtDisclosure,
    SdJwtOptions, SdJwtOutput, SplitWalletPartition, assemble_kb_jwt_from_raw_sig,
    assemble_kb_jwt_from_sig_bytes, base64url_decode, base64url_encode, build_kb_jwt_signing_input,
    build_kb_jwt_signing_input_with_alg, hmac_sha256, issue_kb_jwt, issue_kb_jwt_with_signer,
    issue_sd_jwt, issue_sd_jwt_with_signer, issue_sheet_sd_jwt, list_sd_jwt_disclosure_paths,
    p256_base_mul_uncompressed, p256_point_add_uncompressed, p256_point_mul_uncompressed,
    percent_encode_form_component, prepare_existing_sd_jwt_for_external_signer,
    present_existing_sd_jwt, sha256, verify_es256, verify_jws_with_verifier,
};
pub use sd_jwt_binding::{
    BindingSource, BoundClaim, ClaimValue, DiscloseBinding, SdJwtTemplateKind, SheetClaimBindings,
    bind_range_as_sd_claim_commands, build_sd_jwt_template_commands, extract_sheet_claims,
};
pub use sd_jwt_import::{
    CborValue, ParsedClaim, ParsedCredential, ParsedCredentialFormat, decode_cbor, encode_cbor,
    parse_mdoc_bytes, parse_mdoc_text, parse_sd_jwt, unwrap_cose_sign1_array,
};
pub use sd_jwt_mdoc::{
    CoseDeviceKey, CoseDeviceVerifier, CoseSigner, MdocOptions, MdocOutput, issue_mdoc,
    issue_mdoc_with_signer, issue_sheet_mdoc, verify_mdoc_device_signature_with_verifier,
};
pub use sd_jwt_schema::{
    SdJwtSchema, SdJwtSchemaClaim, SdJwtSchemaTableColumn, SdJwtSchemaValueType,
};
