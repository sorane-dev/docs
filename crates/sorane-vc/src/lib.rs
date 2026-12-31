// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Verifiable Credentials extensions for soraneDocs built over [`ibis_vc`]:
//! Japanese civic/identity claims (`civ_dc`), W3C `ecdsa-sd-2023`,
//! P-256 point arithmetic (`p256_point`), and sandbox `demo_*_key` fixtures.

#![forbid(unsafe_code)]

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

pub use ibis_vc::*;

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
pub use p256_point::{
    p256_base_mul_uncompressed, p256_point_add_uncompressed, p256_point_mul_uncompressed,
};
pub use sd_jwt_binding::{
    BindingSource, BoundClaim, ClaimValue, DiscloseBinding, SdJwtTemplateKind, SheetClaimBindings,
    TEMPLATE_ISSUER, TemplateWords, abs_cell_ref, bind_range_as_sd_claim_commands,
    build_sd_jwt_template_commands, clear_sd_jwt_bindings_commands, extract_sheet_claims,
    slide_sheet_formula_prefix,
};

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
