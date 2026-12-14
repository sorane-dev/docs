// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Verifiable Credentials extensions for soraneDocs built over [`ibis_vc`]:
//! Japanese civic/identity claims (`civ_dc`), W3C `ecdsa-sd-2023`, 6 extra worksheet presets,
//! P-256 point arithmetic (`p256_point`), and sandbox `demo_*_key` fixtures.

pub mod civ_dc;
pub mod ecdsa_sd_2023;
pub mod p256_point;
pub mod sd_jwt_binding;

pub mod sd_jwt {
    pub use crate::p256_point::{
        p256_base_mul_uncompressed, p256_point_add_uncompressed, p256_point_mul_uncompressed,
    };
    pub use crate::{demo_holder_key, demo_issuer_key};
    pub use ibis_vc::sd_jwt::*;
}

pub use ibis_vc::{direct_post, sd_jwt_import, sd_jwt_mdoc, sd_jwt_schema, verify};

/// Fixed deterministic sandbox issuer key for demos and non-production previews.
pub fn demo_issuer_key() -> Es256KeyPair {
    Es256KeyPair::from_secret_bytes(sha256(b"ibis-office-sd-jwt-demo-issuer-es256-v1"))
        .expect("valid demo issuer scalar")
}

/// Fixed deterministic sandbox holder key for demos and non-production previews.
pub fn demo_holder_key() -> Es256KeyPair {
    Es256KeyPair::from_secret_bytes(sha256(b"ibis-office-sd-jwt-demo-holder-es256-v1"))
        .expect("valid demo holder scalar")
}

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
pub use ibis_vc::direct_post::{DirectPostUriError, ValidatedDirectPostUri, validate_direct_post_uri};
pub use ibis_vc::sd_jwt::{
    DcqlCredentialQuery, DcqlCredentialSet, Es256KeyPair, Es256VerifyingKey,
    ExistingSdJwtPresentation, JwsSigner, JwsVerifier, KeyBindingJwtOutput,
    MYNUMBER_OFFICIAL_MDOC_DOCTYPE, Oid4vpRequest, PLACEHOLDER_VERIFIER_CLIENT_ID, PresentRefusal,
    PreparedExternalSdJwtPresentation, SdJwtDisclosure, SdJwtOptions, SdJwtOutput,
    SplitWalletPartition, assemble_kb_jwt_from_raw_sig, assemble_kb_jwt_from_sig_bytes,
    base64url_decode, base64url_encode, build_kb_jwt_signing_input,
    build_kb_jwt_signing_input_with_alg, hmac_sha256, issue_kb_jwt, issue_kb_jwt_with_signer,
    issue_sd_jwt, issue_sd_jwt_with_signer, issue_sheet_sd_jwt, list_sd_jwt_disclosure_paths,
    percent_encode_form_component, prepare_existing_sd_jwt_for_external_signer,
    present_existing_sd_jwt, random_bytes, sha256, verify_es256, verify_jws_with_verifier,
};
pub use ibis_vc::sd_jwt_import::{
    CborValue, ParsedClaim, ParsedCredential, ParsedCredentialFormat, cose_sign1_to_be_signed,
    decode_cbor, encode_cbor, parse_mdoc_bytes, parse_mdoc_bytes_with_verifier, parse_mdoc_text,
    parse_mdoc_text_with_verifier, parse_sd_jwt, parse_single_mdoc_bytes,
    parse_single_mdoc_bytes_with_verifier, parse_single_mdoc_text, unwrap_cose_sign1_array,
    verify_cose_sign1,
};
pub use ibis_vc::sd_jwt_mdoc::{
    COSE_ALG_A256GCM, COSE_ENCRYPT0_TAG, CoseDeviceKey, CoseDeviceVerifier, CoseEncrypt0,
    CoseSigner, DeviceKeySigner, MdocOptions, MdocOutput, P256PublicKey, ParsedIssuerSignedMdoc,
    cose_encrypt0_aad, cose_encrypt0_protected_a256gcm, cose_int, decode_cose_encrypt0,
    der_ecdsa_p256_to_raw, encode_cose_encrypt0, is_cose_encrypt0, issue_holder_bound_mdoc,
    issue_holder_bound_mdoc_with_public_key, issue_mdoc, issue_mdoc_with_signer,
    issue_sheet_mdoc, parse_issuer_signed_mdoc, present_holder_bound_mdoc,
    present_holder_bound_mdoc_with_signer, sign1_agile, verify_mdoc_device_signature,
    verify_mdoc_device_signature_with_verifier,
};
pub use ibis_vc::sd_jwt_schema::{
    SdJwtSchema, SdJwtSchemaClaim, SdJwtSchemaTableColumn, SdJwtSchemaValueType,
};
pub use ibis_vc::verify::{Expectation, SdJwtVerification, VerifyFailure, verify_mdoc, verify_sd_jwt};
pub use p256_point::{
    p256_base_mul_uncompressed, p256_point_add_uncompressed, p256_point_mul_uncompressed,
};
pub use sd_jwt_binding::{
    BindingSource, BoundClaim, ClaimValue, DiscloseBinding, SdJwtTemplateKind, SheetClaimBindings,
    TEMPLATE_ISSUER, TemplateWords, abs_cell_ref, bind_range_as_sd_claim_commands,
    build_sd_jwt_template_commands, clear_sd_jwt_bindings_commands, extract_sheet_claims,
    slide_sheet_formula_prefix,
};
