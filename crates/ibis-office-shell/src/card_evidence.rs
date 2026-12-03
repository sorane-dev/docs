// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Local issuance and presentation of evidence derived from a physical card.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

use ibis_doc_model::SlideId;
use ibis_doc_model::sd_jwt::{
    Es256KeyPair, SdJwtOptions, base64url_decode, base64url_encode, issue_sd_jwt,
    list_sd_jwt_disclosure_paths, present_existing_sd_jwt,
};
use ibis_doc_model::sd_jwt_binding::{BoundClaim, ClaimValue, SheetClaimBindings};
use ibis_doc_model::sd_jwt_mdoc::{
    DeviceKeySigner, MdocOptions, P256PublicKey, ParsedIssuerSignedMdoc, issue_holder_bound_mdoc,
    issue_holder_bound_mdoc_with_public_key, present_holder_bound_mdoc,
};
use ring::{aead, pbkdf2};
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use x509_cert::{Certificate, der::Decode};
use zeroize::{Zeroize, Zeroizing};

use crate::jpki_card::CardTransport;

#[cfg(any(target_os = "macos", test))]
pub(crate) mod passkey;

pub(crate) const PASSKEY_EVIDENCE_HEADER: &[u8; 8] = b"SORID\x02\0\0";
const EVIDENCE_HEADER: &[u8; 8] = b"SORID\x01\0\0";
pub const MAX_EVIDENCE_BYTES: usize = 4 * 1024 * 1024;
const KDF_ITERATIONS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();

pub enum CardInput<'a> {
    MyNumber {
        pin: &'a str,
        retain_number: bool,
        portrait: crate::jpki_card::MyNumberPortrait<'a>,
    },
    DriverLicense {
        pin1: &'a str,
        pin2: Option<&'a str>,
    },
    Passport {
        number: &'a str,
        birth: &'a str,
        expiry: &'a str,
    },
}

pub struct Issuer {
    id: String,
    key: Es256KeyPair,
    certificate_chain: Vec<Vec<u8>>,
    certificate_not_after: OffsetDateTime,
}

impl Issuer {
    pub fn new(
        id: &str,
        private_jwk: &str,
        certificate_chain: Vec<Vec<u8>>,
    ) -> Result<Self, String> {
        let url = url::Url::parse(id).map_err(|_| "Invalid issuer identifier")?;
        if url.scheme() != "https"
            || url.host().is_none()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(
                "The issuer identifier must be an HTTPS URL without credentials or a fragment"
                    .into(),
            );
        }
        let key =
            Es256KeyPair::from_jwk_json(private_jwk).ok_or("Invalid issuer P-256 private JWK")?;
        if key == Es256KeyPair::demo_issuer_key() || key == Es256KeyPair::demo_holder_key() {
            return Err("A provisioned issuer key is required".into());
        }
        let mut spki = vec![4];
        spki.extend_from_slice(&key.x);
        spki.extend_from_slice(&key.y);
        let mut expires = OffsetDateTime::UNIX_EPOCH;
        for (index, der) in certificate_chain.iter().enumerate() {
            let certificate =
                Certificate::from_der(der).map_err(|_| "Invalid issuer certificate DER")?;
            if index == 0 {
                let public_key = certificate
                    .tbs_certificate
                    .subject_public_key_info
                    .subject_public_key;
                if public_key.as_bytes() != Some(spki.as_slice()) {
                    return Err("The document signer certificate and issuer key differ".into());
                }
                let validity = certificate.tbs_certificate.validity;
                let now = OffsetDateTime::now_utc().unix_timestamp() as u64;
                if !(validity.not_before.to_unix_duration().as_secs()
                    ..validity.not_after.to_unix_duration().as_secs())
                    .contains(&now)
                {
                    return Err(
                        "The document signer certificate is outside its validity period".into(),
                    );
                }
                expires = OffsetDateTime::from_unix_timestamp(
                    validity.not_after.to_unix_duration().as_secs() as i64,
                )
                .map_err(|_| "Invalid document signer certificate expiration")?;
            }
        }
        if certificate_chain.is_empty() {
            return Err("A document signer certificate is required".into());
        }
        Ok(Self {
            id: id.into(),
            key,
            certificate_chain,
            certificate_not_after: expires,
        })
    }

    /// Parses a self-contained single-file JSON issuer bundle (convenient for mobile file pickers):
    /// `{ "issuer": "https://...", "issuer_jwk": { ... } | "...", "signer_chain_der_b64": ["..."] }`.
    pub fn from_bundle_json(json_str: &str) -> Result<Self, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct IssuerBundle {
            issuer: String,
            issuer_jwk: serde_json::Value,
            signer_chain_der_b64: Vec<String>,
        }

        let bundle: IssuerBundle =
            serde_json::from_str(json_str).map_err(|e| format!("Invalid issuer bundle JSON: {e}"))?;
        let jwk_str = Zeroizing::new(match &bundle.issuer_jwk {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Object(_) => serde_json::to_string(&bundle.issuer_jwk)
                .map_err(|_| "Invalid issuer_jwk object".to_string())?,
            _ => return Err("issuer_jwk must be a JWK JSON object or string".into()),
        });
        let chain = bundle
            .signer_chain_der_b64
            .iter()
            .map(|b64| {
                let normalized = b64
                    .trim()
                    .replace('+', "-")
                    .replace('/', "_")
                    .trim_end_matches('=')
                    .to_string();
                base64url_decode(&normalized)
                    .ok_or_else(|| "Invalid base64 certificate in signer_chain_der_b64".to_string())
            })
            .collect::<Result<Vec<_>, _>>()?;
        Self::new(&bundle.issuer, &jwk_str, chain)
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
enum DocumentKind {
    MyNumber,
    DriverLicense,
    Passport,
}

impl DocumentKind {
    // These identifiers describe locally issued read evidence. Verifiers must
    // configure trust in the issuer and these claim profiles.
    fn vct(self) -> &'static str {
        match self {
            Self::MyNumber => "urn:sorane:card-evidence:mynumber:1",
            Self::DriverLicense => "urn:sorane:card-evidence:jpdl:1",
            Self::Passport => "urn:sorane:card-evidence:mrtd:1",
        }
    }

    fn mdoc(self) -> MdocOptions {
        let identifier = match self {
            Self::MyNumber => "dev.sorane.card-evidence.mynumber.1",
            Self::DriverLicense => "dev.sorane.card-evidence.jpdl.1",
            Self::Passport => "dev.sorane.card-evidence.mrtd.1",
        };
        MdocOptions {
            doc_type: identifier.into(),
            name_space: identifier.into(),
        }
    }

    fn from_mdoc_doctype(doc_type: &str) -> Option<Self> {
        match doc_type {
            "dev.sorane.card-evidence.mynumber.1" => Some(Self::MyNumber),
            "dev.sorane.card-evidence.jpdl.1" => Some(Self::DriverLicense),
            "dev.sorane.card-evidence.mrtd.1" => Some(Self::Passport),
            _ => None,
        }
    }

    fn title_key(self) -> &'static str {
        match self {
            Self::MyNumber => "card-evidence.my-number-card",
            Self::DriverLicense => "card-evidence.driver-license",
            Self::Passport => "card-evidence.passport",
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Record {
    kind: DocumentKind,
    expires: i64,
    holder: [u8; 32],
    sd_jwt: String,
    issuer_signed: Vec<u8>,
}

impl Drop for Record {
    fn drop(&mut self) {
        self.holder.zeroize();
        self.sd_jwt.zeroize();
        self.issuer_signed.zeroize();
    }
}

pub fn capture(
    transport: &mut dyn CardTransport,
    input: CardInput<'_>,
    issuer: &Issuer,
    passphrase: &str,
) -> Result<Vec<u8>, String> {
    if passphrase.chars().count() < 12 {
        return Err("Use an evidence passphrase of at least 12 characters".into());
    }
    seal(&read_record(transport, input, issuer)?, passphrase)
}

#[cfg(target_os = "macos")]
pub(crate) fn capture_with_passkey(
    transport: &mut dyn CardTransport,
    input: CardInput<'_>,
    issuer: &Issuer,
    binding: &passkey::Binding,
    key: &[u8; 32],
) -> Result<(Vec<u8>, CardEvidencePreview), String> {
    let record = read_record(transport, input, issuer)?;
    let bytes = passkey::seal(&record, binding, key)?;
    let mut preview = preview_record(record)?;
    preview.passkey_digest = Some(passkey_digest(&bytes));
    Ok((bytes, preview))
}

#[cfg(target_os = "macos")]
pub(crate) fn preview_with_passkey(
    bytes: &[u8],
    binding: &passkey::Binding,
    key: &[u8; 32],
) -> Result<CardEvidencePreview, String> {
    let mut preview = preview_record(passkey::open(bytes, binding, key)?)?;
    preview.passkey_digest = Some(passkey_digest(bytes));
    Ok(preview)
}

#[cfg(target_os = "macos")]
pub(crate) fn passkey_digest(bytes: &[u8]) -> [u8; 32] {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .try_into()
        .expect("SHA-256 output length")
}

#[cfg(target_os = "macos")]
pub(crate) fn present_with_passkey(
    bytes: &[u8],
    binding: &passkey::Binding,
    key: &[u8; 32],
    request: &PresentationRequest<'_>,
) -> Result<String, String> {
    present_record(passkey::open(bytes, binding, key)?, request)
}

fn read_card_claims(
    transport: &mut dyn CardTransport,
    input: CardInput<'_>,
) -> Result<(DocumentKind, Vec<BoundClaim>, &'static str), String> {
    let hidden = BTreeSet::new();
    match input {
        CardInput::MyNumber {
            pin,
            retain_number,
            portrait,
        } => {
            let claims = crate::jpki_card::read_mynumber_attributes(
                transport,
                pin,
                retain_number,
                portrait,
            )?;
            Ok((
                DocumentKind::MyNumber,
                claims.to_bound_claims(Some(&hidden)),
                "card_read",
            ))
        }
        CardInput::DriverLicense { pin1, pin2 } => {
            let claims = crate::jpdl_card::read_drivers_license(transport, pin1, pin2)?;
            Ok((
                DocumentKind::DriverLicense,
                claims.to_bound_claims(Some(&hidden)),
                "card_read",
            ))
        }
        CardInput::Passport {
            number,
            birth,
            expiry,
        } => {
            let claims = crate::passport_card::read_passport(transport, number, birth, expiry)?;
            if claims.sod_dg_hashes_verified == Some(false) {
                return Err("The passport data groups do not match the Security Object".into());
            }
            let assurance = if claims.sod_csca_chain_valid == Some(true)
                && claims.sod_dsc_signature_valid == Some(true)
                && claims.sod_dg_hashes_verified == Some(true)
            {
                "icao_passive_authentication"
            } else {
                "card_read"
            };
            Ok((
                DocumentKind::Passport,
                claims.to_bound_claims(Some(&hidden)),
                assurance,
            ))
        }
    }
}

fn read_record(
    transport: &mut dyn CardTransport,
    input: CardInput<'_>,
    issuer: &Issuer,
) -> Result<Record, String> {
    let (kind, mut claims, assurance) = read_card_claims(transport, input)?;
    issue_record(kind, &mut claims, assurance, issuer)
}

/// Reads a physical card into an ephemeral, memory-only preview without issuing or saving any file.
pub(crate) fn preview_from_card_read(
    transport: &mut dyn CardTransport,
    input: CardInput<'_>,
) -> Result<CardEvidencePreview, String> {
    let (kind, claims, assurance) = read_card_claims(transport, input)?;
    if claims.is_empty() {
        return Err("The card contained no identity claims".into());
    }
    let now = OffsetDateTime::now_utc();
    let mut fields = serde_json::Map::new();
    let mut number = None;
    let mut photo = None;
    for claim in claims {
        collect_preview_claim(&claim.path_str, &claim.value, true, &mut fields, &mut number, &mut photo)?;
    }
    fields.insert(
        "card_read_at".into(),
        serde_json::Value::Number(now.unix_timestamp().into()),
    );
    Ok(CardEvidencePreview {
        #[cfg(target_os = "macos")]
        passkey_digest: None,
        ephemeral: true,
        cose_mdoc: false,
        title_key: kind.title_key(),
        issuer: crate::i18n::text("card-evidence.ephemeral-issuer").to_string(),
        expires_at: crate::i18n::text("card-evidence.ephemeral-expires").to_string(),
        expired: false,
        assurance_key: assurance_i18n_key(assurance),
        fields,
        number,
        photo,
    })
}

/// Reads a physical card, issues an ISO/IEC 18013-5 `IssuerSigned` mDOC bound ONLY to the hardware
/// holder's public key, and encrypts it at rest as RFC 9052 `COSE_Encrypt0` (`A256GCM`).
pub(crate) fn capture_cose_mdoc(
    transport: &mut dyn CardTransport,
    input: CardInput<'_>,
    issuer: &Issuer,
    holder_public_key: &P256PublicKey,
    storage_key: &[u8; 32],
    storage_kid: &[u8],
) -> Result<(Vec<u8>, CardEvidencePreview), String> {
    let (kind, mut claims, assurance) = read_card_claims(transport, input)?;
    let issued = OffsetDateTime::now_utc();
    let expires = issuer.certificate_not_after;
    if expires <= issued || claims.is_empty() {
        return Err(
            "The signer certificate has expired or the card contained no identity claims".into(),
        );
    }
    for (path, value) in [
        ("issuer", ClaimValue::String(issuer.id.clone())),
        ("source_assurance", ClaimValue::String(assurance.into())),
        ("card_read_at", ClaimValue::Int(issued.unix_timestamp())),
    ] {
        claims.push(BoundClaim {
            path: vec![path.into()],
            path_str: path.into(),
            selective: false,
            disclose: true,
            value,
            source: claims[0].source.clone(),
        });
    }
    let bindings = SheetClaimBindings {
        slide: SlideId(0),
        claims,
        disclosures: BTreeMap::new(),
    };
    let salts: Vec<[u8; 16]> = (0..bindings.claims.len())
        .map(|_| random())
        .collect::<Result<_, _>>()?;
    let signed_at = issued
        .format(&Rfc3339)
        .map_err(|_| "Invalid issuance time")?;
    let expires_at = expires
        .format(&Rfc3339)
        .map_err(|_| "Invalid expiration time")?;
    let issuer_signed = Zeroizing::new(issue_holder_bound_mdoc_with_public_key(
        &bindings,
        &kind.mdoc(),
        &issuer.key,
        holder_public_key,
        &issuer.certificate_chain,
        [&signed_at, &expires_at],
        &salts,
    )?);
    let sealed = crate::cose_mdoc_store::seal_issuer_signed_mdoc(
        &issuer_signed,
        storage_key,
        storage_kid,
    )?;
    let parsed = ibis_doc_model::sd_jwt_mdoc::parse_issuer_signed_mdoc(&issuer_signed)?;
    let preview = preview_from_parsed_mdoc(parsed)?;
    Ok((sealed, preview))
}

fn issue_record(
    kind: DocumentKind,
    claims: &mut Vec<BoundClaim>,
    assurance: &str,
    issuer: &Issuer,
) -> Result<Record, String> {
    let issued = OffsetDateTime::now_utc();
    let expires = issuer.certificate_not_after;
    if expires <= issued || claims.is_empty() {
        return Err(
            "The signer certificate has expired or the card contained no identity claims".into(),
        );
    }
    let holder = loop {
        if let Some(key) = Es256KeyPair::from_secret_bytes(random()?) {
            break key;
        }
    };
    for (path, value) in [
        ("source_assurance", ClaimValue::String(assurance.into())),
        ("card_read_at", ClaimValue::Int(issued.unix_timestamp())),
    ] {
        claims.push(BoundClaim {
            path: vec![path.into()],
            path_str: path.into(),
            selective: false,
            disclose: true,
            value,
            source: claims[0].source.clone(),
        });
    }
    let bindings = SheetClaimBindings {
        slide: SlideId(0),
        claims: std::mem::take(claims),
        disclosures: BTreeMap::new(),
    };
    let salts: Vec<[u8; 16]> = (0..bindings.claims.len())
        .map(|_| random())
        .collect::<Result<_, _>>()?;
    let salt_overrides = bindings
        .claims
        .iter()
        .zip(&salts)
        .map(|(claim, salt)| (claim.path_str.clone(), base64url_encode(salt)))
        .collect();
    let options = SdJwtOptions {
        default_iss: Some(issuer.id.clone()),
        default_vct: Some(kind.vct().into()),
        default_iat: Some(issued.unix_timestamp()),
        default_exp: Some(expires.unix_timestamp()),
        holder_public_jwk: Some(holder.to_public_jwk()),
        salt_overrides,
        ..Default::default()
    };
    let sd_jwt = issue_sd_jwt(&bindings, &options, &issuer.key).sd_jwt_all;
    // Generate distinct salts so a disclosure in one format cannot be used
    // to test for the presence of that value in the other format.
    let salts: Vec<[u8; 16]> = (0..bindings.claims.len())
        .map(|_| random())
        .collect::<Result<_, _>>()?;
    let signed_at = issued
        .format(&Rfc3339)
        .map_err(|_| "Invalid issuance time")?;
    let expires_at = expires
        .format(&Rfc3339)
        .map_err(|_| "Invalid expiration time")?;
    let issuer_signed = issue_holder_bound_mdoc(
        &bindings,
        &kind.mdoc(),
        &issuer.key,
        &holder,
        &issuer.certificate_chain,
        [&signed_at, &expires_at],
        &salts,
    )?;
    Ok(Record {
        kind,
        expires: expires.unix_timestamp(),
        holder: holder.d,
        sd_jwt,
        issuer_signed,
    })
}

pub enum PresentationFormat {
    SdJwt,
    Mdoc,
}

pub struct PresentationRequest<'a> {
    pub format: PresentationFormat,
    pub credential_id: &'a str,
    pub client_id: &'a str,
    pub nonce: &'a str,
    pub response_uri: &'a str,
    pub claims: &'a BTreeSet<String>,
    pub number_purpose: Option<&'a str>,
}

impl PresentationRequest<'_> {
    pub(crate) fn validate_number_purpose(&self) -> Result<(), String> {
        if self.claims.contains("my_number")
            && self
                .number_purpose
                .is_none_or(|purpose| purpose.trim().is_empty())
        {
            return Err(crate::i18n::text("card-presentation.purpose-required").to_string());
        }
        Ok(())
    }
}

/// Display data for one unlocked or ephemeral card record.
pub(crate) struct CardEvidencePreview {
    #[cfg(target_os = "macos")]
    pub passkey_digest: Option<[u8; 32]>,
    pub ephemeral: bool,
    pub cose_mdoc: bool,
    pub title_key: &'static str,
    pub issuer: String,
    pub expires_at: String,
    pub expired: bool,
    pub assurance_key: &'static str,
    pub fields: serde_json::Map<String, serde_json::Value>,
    pub number: Option<Zeroizing<String>>,
    pub photo: Option<Portrait>,
}

pub(crate) struct Portrait {
    pub media_type: String,
    pub bytes: Zeroizing<Vec<u8>>,
}

fn assurance_i18n_key(value: &str) -> &'static str {
    match value {
        "icao_passive_authentication" => "card-evidence.assurance-passport",
        "card_read" => "card-evidence.assurance-read",
        _ => "card-evidence.assurance-unknown",
    }
}

fn collect_preview_claim(
    path: &str,
    value: &ClaimValue,
    selective: bool,
    fields: &mut serde_json::Map<String, serde_json::Value>,
    number: &mut Option<Zeroizing<String>>,
    photo: &mut Option<Portrait>,
) -> Result<(), String> {
    match path {
        "my_number" => {
            *number = value.as_str().map(|v| Zeroizing::new(v.to_owned()));
        }
        "face_photo" => {
            *photo = value.as_object().and_then(|obj| {
                let media_type = obj.get("media_type")?.as_str()?.to_owned();
                let bytes = base64url_decode(obj.get("data")?.as_str()?)?;
                Some(Portrait {
                    media_type,
                    bytes: Zeroizing::new(bytes),
                })
            });
        }
        "source_assurance" | "issuer" => {}
        "card_read_at" => {
            fields.insert(
                path.to_string(),
                serde_json::from_str(&value.to_json()).map_err(|_| "Invalid evidence read time")?,
            );
        }
        "surface_name_image" | "surface_address_image" => {
            fields.insert(
                path.to_string(),
                serde_json::Value::String(
                    crate::i18n::text("card-evidence.image-field").to_string(),
                ),
            );
        }
        _ if selective => {
            fields.insert(
                path.to_string(),
                serde_json::from_str(&value.to_json()).map_err(|_| "Invalid evidence claim value")?,
            );
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn is_evidence_file(bytes: &[u8]) -> bool {
    (52..=MAX_EVIDENCE_BYTES).contains(&bytes.len()) && bytes.starts_with(EVIDENCE_HEADER)
}

pub(crate) fn preview(evidence: &[u8], passphrase: &str) -> Result<CardEvidencePreview, String> {
    let record =
        open(evidence, passphrase).map_err(|_| crate::read_file::WRONG_PASSWORD.to_owned())?;
    preview_record(record)
}

/// Decrypts an RFC 9052 `COSE_Encrypt0` mDOC credential and builds its display preview directly
/// from `IssuerSigned` CBOR (without any duplicate SD-JWT copy).
pub(crate) fn preview_from_cose_mdoc(
    cose_bytes: &[u8],
    storage_key: &[u8; 32],
) -> Result<CardEvidencePreview, String> {
    let (_, parsed) = crate::cose_mdoc_store::open_issuer_signed_mdoc(cose_bytes, storage_key)?;
    preview_from_parsed_mdoc(parsed)
}

fn preview_from_parsed_mdoc(parsed: ParsedIssuerSignedMdoc) -> Result<CardEvidencePreview, String> {
    let kind = DocumentKind::from_mdoc_doctype(&parsed.doc_type)
        .ok_or("Unsupported mDOC card evidence docType")?;
    let mut fields = serde_json::Map::new();
    let mut number = None;
    let mut photo = None;
    let mut issuer = None;
    let mut assurance = "card-evidence.assurance-unknown";
    for claim in parsed.claims {
        match claim.path.as_str() {
            "source_assurance" => {
                if let Some(val) = claim.value.as_str() {
                    assurance = assurance_i18n_key(val);
                }
            }
            "issuer" => {
                issuer = claim.value.as_str().map(ToOwned::to_owned);
            }
            _ => {
                collect_preview_claim(
                    &claim.path,
                    &claim.value,
                    true,
                    &mut fields,
                    &mut number,
                    &mut photo,
                )?;
            }
        }
    }
    let expires_at = parsed
        .valid_until
        .ok_or("Missing mDOC validityInfo.validUntil")?;
    let expired = OffsetDateTime::parse(&expires_at, &Rfc3339)
        .map(|exp| OffsetDateTime::now_utc() >= exp)
        .map_err(|_| "Invalid mDOC validUntil timestamp")?;
    Ok(CardEvidencePreview {
        #[cfg(target_os = "macos")]
        passkey_digest: None,
        ephemeral: false,
        cose_mdoc: true,
        title_key: kind.title_key(),
        issuer: issuer.unwrap_or_else(|| parsed.doc_type.clone()),
        expires_at,
        expired,
        assurance_key: assurance,
        fields,
        number,
        photo,
    })
}

fn preview_record(record: Record) -> Result<CardEvidencePreview, String> {
    use ibis_doc_model::sd_jwt_import::parse_sd_jwt;

    let parsed = parse_sd_jwt(&record.sd_jwt, None)?;
    if parsed.digests_total != parsed.digests_verified || parsed.vct_or_doctype != record.kind.vct()
    {
        return Err("Card evidence claims do not match the stored credential".into());
    }
    let mut fields = serde_json::Map::new();
    let mut number = None;
    let mut photo = None;
    let mut assurance = "card-evidence.assurance-unknown";
    for claim in parsed.claims {
        if claim.path == "source_assurance" {
            if let Some(val) = claim.value.as_str() {
                assurance = assurance_i18n_key(val);
            }
        } else {
            collect_preview_claim(
                &claim.path,
                &claim.value,
                claim.selective,
                &mut fields,
                &mut number,
                &mut photo,
            )?;
        }
    }
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let expires_at = OffsetDateTime::from_unix_timestamp(record.expires)
        .map_err(|_| "Invalid evidence expiration")?
        .format(&Rfc3339)
        .map_err(|_| "Invalid evidence expiration")?;
    Ok(CardEvidencePreview {
        #[cfg(target_os = "macos")]
        passkey_digest: None,
        ephemeral: false,
        cose_mdoc: false,
        title_key: record.kind.title_key(),
        issuer: parsed.issuer.ok_or("Missing evidence issuer")?,
        expires_at,
        expired: now >= record.expires,
        assurance_key: assurance,
        fields,
        number,
        photo,
    })
}

/// Creates an OpenID4VP 1.0 DCQL `vp_token` JSON value from a stored `COSE_Encrypt0` mDOC using
/// an external hardware [`DeviceKeySigner`] (Secure Enclave / AndroidKeyStore).
pub fn present_cose_mdoc(
    cose_bytes: &[u8],
    storage_key: &[u8; 32],
    request: &PresentationRequest<'_>,
    signer: &dyn DeviceKeySigner,
) -> Result<String, String> {
    let endpoint =
        url::Url::parse(request.response_uri).map_err(|_| "Invalid verifier response URI")?;
    if endpoint.scheme() != "https"
        || endpoint.host().is_none()
        || endpoint.fragment().is_some()
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || request.client_id.trim().is_empty()
        || request.nonce.trim().is_empty()
        || request.credential_id.trim().is_empty()
        || request.claims.is_empty()
    {
        return Err("Specify a credential ID, verifier client ID, fresh nonce, HTTPS response URI and claim identifiers".into());
    }
    if !matches!(request.format, PresentationFormat::Mdoc) {
        return Err("COSE mDOC credentials can only be presented in mdoc format".into());
    }
    request.validate_number_purpose()?;
    let (_, parsed) = crate::cose_mdoc_store::open_issuer_signed_mdoc(cose_bytes, storage_key)?;
    let kind = DocumentKind::from_mdoc_doctype(&parsed.doc_type)
        .ok_or("Unsupported mDOC card evidence docType")?;
    let valid_until = parsed
        .valid_until
        .as_deref()
        .ok_or("Missing mDOC validUntil")?;
    let expires = OffsetDateTime::parse(valid_until, &Rfc3339)
        .map_err(|_| "Invalid mDOC expiration timestamp")?;
    if OffsetDateTime::now_utc() >= expires {
        return Err("Card evidence has expired; scan the card again".into());
    }
    let mut selected = request.claims.clone();
    selected.extend(["source_assurance".into(), "card_read_at".into()]);
    let device_response = crate::cose_mdoc_store::present_sealed_mdoc(
        cose_bytes,
        storage_key,
        &kind.mdoc(),
        &selected,
        request.client_id,
        request.nonce,
        request.response_uri,
        signer,
    )?;
    let token = base64url_encode(&device_response);
    serde_json::to_string(&BTreeMap::from([(request.credential_id, vec![token])]))
        .map_err(|_| "Could not encode vp_token".into())
}

/// Lists the available claim identifiers, without printing the values.
pub fn claim_names(evidence: &[u8], passphrase: &str) -> Result<Vec<String>, String> {
    let record = open(evidence, passphrase)?;
    Ok(list_sd_jwt_disclosure_paths(&record.sd_jwt)?
        .into_iter()
        .map(|(path, _)| path)
        .collect())
}

/// Creates the OpenID4VP 1.0 DCQL vp_token JSON value for a single credential.
/// The caller supplies transaction parameters obtained from the receiving verifier.
pub fn present(
    evidence: &[u8],
    passphrase: &str,
    request: &PresentationRequest<'_>,
) -> Result<String, String> {
    present_record(open(evidence, passphrase)?, request)
}

fn present_record(record: Record, request: &PresentationRequest<'_>) -> Result<String, String> {
    let endpoint =
        url::Url::parse(request.response_uri).map_err(|_| "Invalid verifier response URI")?;
    if endpoint.scheme() != "https"
        || endpoint.host().is_none()
        || endpoint.fragment().is_some()
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || request.client_id.trim().is_empty()
        || request.nonce.trim().is_empty()
        || request.credential_id.trim().is_empty()
        || request.claims.is_empty()
    {
        return Err("Specify a credential ID, verifier client ID, fresh nonce, HTTPS response URI and claim identifiers".into());
    }
    let now = OffsetDateTime::now_utc().unix_timestamp();
    if now >= record.expires {
        return Err("Card evidence has expired; scan the card again".into());
    }
    request.validate_number_purpose()?;
    let holder =
        Es256KeyPair::from_secret_bytes(record.holder).ok_or("Invalid evidence holder key")?;
    let token = match request.format {
        PresentationFormat::SdJwt => {
            let selected: Vec<_> = request.claims.iter().cloned().collect();
            let output = present_existing_sd_jwt(
                &record.sd_jwt,
                Some(&selected),
                request.client_id,
                request.nonce,
                now,
                &holder,
            )?;
            if output.holder_cnf_matches != Some(true)
                || output.disclosed_paths.len() != selected.len()
            {
                return Err(
                    "A requested claim is unavailable or the holder key does not match".into(),
                );
            }
            output.kb.vp_token
        }
        PresentationFormat::Mdoc => {
            let mut selected = request.claims.clone();
            selected.extend(["source_assurance".into(), "card_read_at".into()]);
            base64url_encode(&present_holder_bound_mdoc(
                &record.issuer_signed,
                &record.kind.mdoc(),
                &selected,
                request.client_id,
                request.nonce,
                request.response_uri,
                &holder,
            )?)
        }
    };
    serde_json::to_string(&BTreeMap::from([(request.credential_id, vec![token])]))
        .map_err(|_| "Could not encode vp_token".into())
}

fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| "OS random generator unavailable")?;
    Ok(bytes)
}

fn key(passphrase: &str, salt: &[u8]) -> Result<aead::LessSafeKey, String> {
    let mut key = Zeroizing::new([0; 32]);
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        KDF_ITERATIONS,
        salt,
        passphrase.as_bytes(),
        &mut *key,
    );
    aead::UnboundKey::new(&aead::AES_256_GCM, &*key)
        .map(aead::LessSafeKey::new)
        .map_err(|_| "Could not initialize evidence encryption".into())
}

fn seal(record: &Record, passphrase: &str) -> Result<Vec<u8>, String> {
    let salt: [u8; 16] = random()?;
    let nonce: [u8; 12] = random()?;
    let mut bytes =
        Zeroizing::new(serde_json::to_vec(record).map_err(|_| "Could not encode evidence")?);
    if bytes.len() + 52 > MAX_EVIDENCE_BYTES {
        return Err("Card evidence exceeds the supported file size".into());
    }
    key(passphrase, &salt)?
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(EVIDENCE_HEADER),
            &mut *bytes,
        )
        .map_err(|_| "Could not encrypt evidence")?;
    Ok([EVIDENCE_HEADER.as_slice(), &salt, &nonce, &bytes].concat())
}

fn open(bytes: &[u8], passphrase: &str) -> Result<Record, String> {
    if bytes.len() < 52 || bytes.len() > MAX_EVIDENCE_BYTES || !bytes.starts_with(EVIDENCE_HEADER) {
        return Err("Invalid or unsupported card evidence file".into());
    }
    let mut buffer = Zeroizing::new(bytes[36..].to_vec());
    let payload = key(passphrase, &bytes[8..24])?
        .open_in_place(
            aead::Nonce::try_assume_unique_for_key(&bytes[24..36])
                .map_err(|_| "Invalid encryption nonce")?,
            aead::Aad::from(EVIDENCE_HEADER),
            &mut buffer,
        )
        .map_err(|_| "Incorrect passphrase or damaged card evidence")?;
    serde_json::from_slice(payload).map_err(|_| "Invalid card evidence contents".into())
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub fn list_pcsc_readers_native() -> Result<Vec<String>, String> {
    crate::jpki_card::pcsc_native::PcscCardTransport::list_readers()
}

pub fn issue_sd_jwt_from_card_claims(
    claims: Vec<BoundClaim>,
    holder: &crate::vc_transport::LoadedKey,
    issuer: &crate::vc_transport::LoadedKey,
    now_unix: i64,
) -> (String, usize) {
    let count = claims.len();
    let bindings = SheetClaimBindings {
        slide: SlideId(0),
        claims,
        disclosures: BTreeMap::new(),
    };
    let mut opts = SdJwtOptions::default();
    opts.default_iat = Some(now_unix);
    opts.holder_public_jwk = Some(holder.key.to_public_jwk());
    let out = ibis_doc_model::issue_sd_jwt(&bindings, &opts, &issuer.key);
    (out.sd_jwt_all, count)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub fn read_card_to_sd_jwt_native(
    reader_name: Option<&str>,
    input: CardInput<'_>,
) -> Result<(String, usize), String> {
    let mut transport = crate::jpki_card::pcsc_native::PcscCardTransport::connect(reader_name)?;
    let hidden = BTreeSet::new();
    let claims = match input {
        CardInput::MyNumber {
            pin,
            retain_number,
            portrait,
        } => {
            let c = crate::jpki_card::read_mynumber_attributes(
                &mut transport,
                pin,
                retain_number,
                portrait,
            )?;
            c.to_bound_claims(Some(&hidden))
        }
        CardInput::DriverLicense { pin1, pin2 } => {
            let c = crate::jpdl_card::read_drivers_license(&mut transport, pin1, pin2)?;
            c.to_bound_claims(Some(&hidden))
        }
        CardInput::Passport {
            number,
            birth,
            expiry,
        } => {
            let c = crate::passport_card::read_passport(&mut transport, number, birth, expiry)?;
            c.to_bound_claims(Some(&hidden))
        }
    };
    let holder = crate::vc_transport::load_or_create_holder_key();
    let issuer = crate::vc_transport::load_issuer_key()
        .unwrap_or_else(crate::vc_transport::LoadedKey::sandbox_issuer);
    let now = OffsetDateTime::now_utc().unix_timestamp();
    Ok(issue_sd_jwt_from_card_claims(claims, &holder, &issuer, now))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_doc_model::sd_jwt::{base64url_decode, sha256, verify_es256};
    use ibis_doc_model::sd_jwt_import::{CborValue, decode_cbor, encode_cbor, parse_sd_jwt};

    const PASSPHRASE: &str = "synthetic card fixture passphrase";
    const NUMBER: &str = "000000000000";
    const PURPOSE: &str = "synthetic statutory purpose fixture";

    #[derive(Default)]
    struct MyNumberFixture {
        pin_verified: bool,
        number_reads: usize,
        surface_pin_reference: u8,
        surface_verified: bool,
    }

    impl CardTransport for MyNumberFixture {
        fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>, String> {
            let mut result = match apdu {
                [0, 0xa4, 4, 0x0c, 10, aid @ ..] if aid == crate::jpki_card::AID_CARD_AP => vec![],
                [0, 0xa4, 4, 0x0c, 10, aid @ ..] if aid == crate::jpki_card::AID_SURFACE_AP => {
                    vec![]
                }
                [0, 0xa4, 2, 0x0c, 2, 0, 0x11] => vec![],
                [0, 0xa4, 2, 0x0c, 2, 0, reference @ (0x12 | 0x13)] => {
                    self.surface_pin_reference = *reference;
                    vec![]
                }
                [0, 0x20, 0, 0x80, 14, code @ ..]
                    if self.surface_pin_reference == 0x12 && code == b"90010120350001" =>
                {
                    self.surface_verified = true;
                    vec![]
                }
                [0, 0x20, 0, 0x80, 12, code @ ..]
                    if self.surface_pin_reference == 0x13 && code == NUMBER.as_bytes() =>
                {
                    self.surface_verified = true;
                    vec![]
                }
                [0, 0xa4, 2, 0x0c, 2, 0, 2] if self.surface_verified => vec![],
                [0, 0xb0, 0, 0, 16] if self.surface_verified => {
                    vec![
                        0xff, 0x20, 11, 0xdf, 0x27, 4, 0xff, 0xd8, 0xff, 0xd9, 0xdf, 0x2a, 1, b'Z',
                    ]
                }
                [0, 0x20, 0, 0x80, 4, b'1', b'2', b'3', b'4'] => {
                    self.pin_verified = true;
                    vec![]
                }
                [0, 0xb0, 0x81, 0, 0] if self.pin_verified => {
                    self.number_reads += 1;
                    [
                        vec![0xff, 0x10, 15, 0xdf, 0x11, 12],
                        NUMBER.as_bytes().to_vec(),
                    ]
                    .concat()
                }
                [0, 0xb0, 0x82, 0, 0] if self.pin_verified => {
                    let mut fields = Vec::new();
                    for (tag, value) in [
                        (0x22, "試験 太郎"),
                        (0x23, "架空住所"),
                        (0x24, "19900101"),
                        (0x25, "1"),
                    ] {
                        fields.extend([0xdf, tag, value.len() as u8]);
                        fields.extend_from_slice(value.as_bytes());
                    }
                    [vec![0xff, 0x20, fields.len() as u8], fields].concat()
                }
                _ => return Err("Unexpected command in synthetic My Number APDU transcript".into()),
            };
            result.extend([0x90, 0]);
            Ok(result)
        }
    }

    fn token(result: Result<String, String>) -> String {
        let value: BTreeMap<String, Vec<String>> = serde_json::from_str(&result.unwrap()).unwrap();
        value["identity"][0].clone()
    }

    #[test]
    fn card_portrait_preserves_only_the_selected_number_claim() {
        use crate::jpki_card::MyNumberPortrait;
        for (retain, use_number, portrait) in [
            (false, false, MyNumberPortrait::CodeB("90010120350001")),
            (false, true, MyNumberPortrait::UseMyNumber),
            (true, true, MyNumberPortrait::UseMyNumber),
        ] {
            let mut card = MyNumberFixture::default();
            let claims =
                crate::jpki_card::read_mynumber_attributes(&mut card, "1234", retain, portrait)
                    .unwrap();
            assert_eq!(card.number_reads, usize::from(use_number));
            assert_eq!(
                card.surface_pin_reference,
                if use_number { 0x13 } else { 0x12 }
            );
            assert_eq!(claims.my_number.as_deref(), retain.then_some(NUMBER));
            assert_eq!(claims.face_photo_media_type.as_deref(), Some("image/jpeg"));
            assert!(claims.surface_additional_code.is_none());
        }
        let mut card = MyNumberFixture::default();
        assert!(
            crate::jpki_card::read_mynumber_attributes(
                &mut card,
                "1234",
                false,
                MyNumberPortrait::CodeB("")
            )
            .is_err()
        );
        assert!(!card.pin_verified);
        assert_eq!(card.number_reads, 0);
    }

    #[test]
    fn passkey_evidence_wraps_the_card_record_and_authenticates_the_envelope() {
        let key = Es256KeyPair::from_secret_bytes([7; 32]).unwrap();
        let issuer = Issuer::new(
            "https://issuer.example",
            &key.to_private_jwk_json(),
            vec![include_bytes!("../test/identity/signer.der").to_vec()],
        )
        .unwrap();
        let mut card = MyNumberFixture::default();
        let record = read_record(
            &mut card,
            CardInput::MyNumber {
                pin: "1234",
                retain_number: true,
                portrait: crate::jpki_card::MyNumberPortrait::None,
            },
            &issuer,
        )
        .unwrap();
        let binding = passkey::Binding::new(vec![7, 6, 5]).unwrap();
        let prf = [9; 32];
        let bytes = passkey::seal(&record, &binding, &prf).unwrap();
        assert!(passkey::binding(&bytes).unwrap() == binding);
        #[cfg(target_os = "macos")]
        {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("test.sorid");
            std::fs::write(&path, &bytes).unwrap();
            assert_eq!(
                crate::read_file::read_file(&path).err().as_deref(),
                Some(crate::read_file::NEEDS_CARD_PASSKEY)
            );
        }
        #[cfg(target_os = "macos")]
        {
            let claims = BTreeSet::from(["my_number".into()]);
            let mut request = PresentationRequest {
                format: PresentationFormat::SdJwt,
                credential_id: "identity",
                client_id: "x509_san_dns:verifier.example",
                nonce: "synthetic-verifier-nonce",
                response_uri: "https://verifier.example/response",
                claims: &claims,
                number_purpose: Some("  "),
            };
            for format in [PresentationFormat::SdJwt, PresentationFormat::Mdoc] {
                request.format = format;
                assert!(present_with_passkey(&bytes, &binding, &prf, &request).is_err());
            }
            request.format = PresentationFormat::SdJwt;
            request.number_purpose = Some(PURPOSE);
            let sd_jwt = token(present_with_passkey(&bytes, &binding, &prf, &request));
            let parsed = parse_sd_jwt(&sd_jwt, Some(&issuer.key.to_public_jwk_json())).unwrap();
            assert_eq!(parsed.signature_valid, Some(true));
            assert_eq!(parsed.kb_sd_hash_valid, Some(true));
            assert!(parsed.claims.iter().any(|claim| {
                claim.path == "my_number" && claim.value.as_str() == Some(NUMBER)
            }));
            assert!(parsed.claims.iter().all(|claim| claim.path != "address"));

            request.format = PresentationFormat::Mdoc;
            let mdoc = token(present_with_passkey(&bytes, &binding, &prf, &request));
            let response = decode_cbor(&base64url_decode(&mdoc).unwrap()).unwrap();
            let document = &response.map_get("documents").unwrap().as_array().unwrap()[0];
            assert!(document.map_get("issuerSigned").is_some());
            assert!(document.map_get("deviceSigned").is_some());
            assert!(present_with_passkey(&bytes, &binding, &[8; 32], &request).is_err());
        }
        assert_ne!(passkey::seal(&record, &binding, &prf).unwrap(), bytes);
        assert!(
            !bytes
                .windows(NUMBER.len())
                .any(|window| window == NUMBER.as_bytes())
        );
        let decrypted = passkey::open(&bytes, &binding, &prf).unwrap();
        let mut legacy = serde_json::to_value(&decrypted).unwrap();
        legacy["number_purpose"] = serde_json::json!("a former purpose");
        let legacy: Record = serde_json::from_value(legacy).unwrap();
        let claims = BTreeSet::from(["my_number".into()]);
        let request = PresentationRequest {
            format: PresentationFormat::Mdoc,
            credential_id: "identity",
            client_id: "x509_san_dns:verifier.example",
            nonce: "legacy-record-test",
            response_uri: "https://verifier.example/response",
            claims: &claims,
            number_purpose: Some(PURPOSE),
        };
        assert!(present_record(legacy, &request).is_ok());
        assert_eq!(decrypted.sd_jwt, record.sd_jwt);
        assert_eq!(decrypted.issuer_signed, record.issuer_signed);
        assert_eq!(decrypted.holder, record.holder);
        let preview = preview_record(decrypted).unwrap();
        assert_eq!(preview.fields["name"], "試験 太郎");
        assert_eq!(
            preview.number.as_ref().map(|value| value.as_str()),
            Some(NUMBER)
        );
        assert!(passkey::open(&bytes, &binding, &[8; 32]).is_err());
        let mut damaged = bytes.clone();
        for index in [0, 10, 13, 45, 57, 69, bytes.len() - 1] {
            damaged[index] ^= 1;
            assert!(passkey::open(&damaged, &binding, &prf).is_err());
            damaged[index] ^= 1;
        }
        damaged.truncate(100);
        assert!(passkey::binding(&damaged).is_err());
    }

    #[test]
    fn card_ap_number_can_be_retained_and_disclosed_only_explicitly() {
        let key = Es256KeyPair::from_secret_bytes([7; 32]).unwrap();
        let cert = include_bytes!("../test/identity/signer.der");
        let issuer = Issuer::new(
            "https://issuer.example",
            &key.to_private_jwk_json(),
            vec![cert.to_vec()],
        )
        .unwrap();
        let mut card = MyNumberFixture::default();
        let evidence = capture(
            &mut card,
            CardInput::MyNumber {
                pin: "1234",
                retain_number: false,
                portrait: crate::jpki_card::MyNumberPortrait::None,
            },
            &issuer,
            PASSPHRASE,
        )
        .unwrap();
        assert_eq!(card.number_reads, 0);
        assert!(
            !claim_names(&evidence, PASSPHRASE)
                .unwrap()
                .contains(&"my_number".into())
        );

        let evidence = capture(
            &mut card,
            CardInput::MyNumber {
                pin: "1234",
                retain_number: true,
                portrait: crate::jpki_card::MyNumberPortrait::None,
            },
            &issuer,
            PASSPHRASE,
        )
        .unwrap();
        assert_eq!(card.number_reads, 1);
        assert!(
            !evidence
                .windows(NUMBER.len())
                .any(|window| window == NUMBER.as_bytes())
        );
        let unlocked = preview(&evidence, PASSPHRASE).unwrap();
        assert_eq!(unlocked.title_key, "card-evidence.my-number-card");
        assert_eq!(unlocked.issuer, "https://issuer.example");
        assert_eq!(unlocked.assurance_key, "card-evidence.assurance-read");
        assert_eq!(unlocked.fields["name"], "試験 太郎");
        assert!(unlocked.fields.get("my_number").is_none());
        assert_eq!(unlocked.number.as_deref().map(String::as_str), Some(NUMBER));
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("test.sorid");
            std::fs::write(&path, &evidence).unwrap();
            assert!(
                matches!(crate::read_file::read_file(&path), Err(err) if err == crate::read_file::NEEDS_PASSWORD)
            );
            assert!(
                matches!(crate::read_file::read_file_with(&path, Some("wrong")), Err(err) if err == crate::read_file::WRONG_PASSWORD)
            );
            let loaded = crate::read_file::read_file_with(&path, Some(PASSPHRASE)).unwrap();
            assert!(loaded.structured_preview);
            assert!(loaded.structured_bytes.is_none());
            assert!(loaded.password.is_none());
            assert_eq!(loaded.card_evidence.unwrap().fields["name"], "試験 太郎");
        }
        let mut damaged = evidence.clone();
        *damaged.last_mut().unwrap() ^= 1;
        assert!(claim_names(&damaged, PASSPHRASE).is_err());
        assert!(claim_names(&evidence, "incorrect passphrase").is_err());

        let name_only = BTreeSet::from(["name".into()]);
        let number = BTreeSet::from(["my_number".into()]);
        let request = PresentationRequest {
            format: PresentationFormat::SdJwt,
            credential_id: "identity",
            client_id: "x509_san_dns:verifier.example",
            nonce: "synthetic-verifier-nonce",
            response_uri: "https://verifier.example/response",
            claims: &name_only,
            number_purpose: None,
        };

        let sd_jwt = token(present(&evidence, PASSPHRASE, &request));
        let parsed = parse_sd_jwt(&sd_jwt, Some(&issuer.key.to_public_jwk_json())).unwrap();
        assert_eq!(parsed.signature_valid, Some(true));
        assert_eq!(parsed.kb_sd_hash_valid, Some(true));
        assert!(
            parsed
                .claims
                .iter()
                .any(|claim| claim.path == "name" && claim.value.as_str() == Some("試験 太郎"))
        );
        assert!(
            parsed
                .claims
                .iter()
                .all(|claim| claim.path != "my_number" && claim.path != "address")
        );
        let record = open(&evidence, PASSPHRASE).unwrap();
        let holder = Es256KeyPair::from_secret_bytes(record.holder).unwrap();
        let kb = sd_jwt.rsplit_once('~').unwrap().1;
        let (message, signature) = kb.rsplit_once('.').unwrap();
        let sig = base64url_decode(signature).unwrap().try_into().unwrap();
        assert!(verify_es256(&holder.x, &holder.y, message.as_bytes(), &sig));
        let kb = base64url_decode(message.split('.').nth(1).unwrap()).unwrap();
        let kb: serde_json::Value = serde_json::from_slice(&kb).unwrap();
        assert_eq!(kb["nonce"], request.nonce);
        assert_eq!(kb["aud"], request.client_id);

        for format in [PresentationFormat::SdJwt, PresentationFormat::Mdoc] {
            assert!(
                present(
                    &evidence,
                    PASSPHRASE,
                    &PresentationRequest {
                        format,
                        claims: &number,
                        number_purpose: None,
                        ..request
                    }
                )
                .is_err()
            );
        }
        let disclosed = token(present(
            &evidence,
            PASSPHRASE,
            &PresentationRequest {
                format: PresentationFormat::SdJwt,
                claims: &number,
                number_purpose: Some(PURPOSE),
                ..request
            },
        ));
        let parsed = parse_sd_jwt(&disclosed, Some(&issuer.key.to_public_jwk_json())).unwrap();
        assert!(
            parsed
                .claims
                .iter()
                .any(|claim| claim.path == "my_number" && claim.value.as_str() == Some(NUMBER))
        );

        let mdoc = token(present(
            &evidence,
            PASSPHRASE,
            &PresentationRequest {
                format: PresentationFormat::Mdoc,
                claims: &number,
                number_purpose: Some(PURPOSE),
                ..request
            },
        ));
        let response = decode_cbor(&base64url_decode(&mdoc).unwrap()).unwrap();
        let document = &response.map_get("documents").unwrap().as_array().unwrap()[0];
        let issuer_signed = document.map_get("issuerSigned").unwrap();
        let profile = record.kind.mdoc();
        let items = issuer_signed
            .map_get("nameSpaces")
            .unwrap()
            .map_get(&profile.name_space)
            .unwrap()
            .as_array()
            .unwrap();
        let mut found_number = false;
        for item in items {
            let CborValue::Tag(24, encoded) = item else {
                panic!("unwrapped mdoc item")
            };
            let item = decode_cbor(encoded.as_bytes().unwrap()).unwrap();
            match item
                .map_get("elementIdentifier")
                .unwrap()
                .as_text()
                .unwrap()
            {
                "my_number" => {
                    assert_eq!(
                        item.map_get("elementValue").unwrap().as_text(),
                        Some(NUMBER)
                    );
                    found_number = true;
                }
                "source_assurance" | "card_read_at" => {}
                other => panic!("Unrequested mdoc disclosure {other}"),
            }
        }
        assert!(found_number);

        let device = document.map_get("deviceSigned").unwrap();
        let device_namespaces = device.map_get("nameSpaces").unwrap();
        let sign1 = device
            .map_get("deviceAuth")
            .unwrap()
            .map_get("deviceSignature")
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(sign1[2], CborValue::Null);
        let text = |value: &str| CborValue::Text(value.into());
        let info = encode_cbor(&CborValue::Array(vec![
            text(request.client_id),
            text(request.nonce),
            CborValue::Null,
            text(request.response_uri),
        ]));
        let transcript = CborValue::Array(vec![
            CborValue::Null,
            CborValue::Null,
            CborValue::Array(vec![
                text("OpenID4VPHandover"),
                CborValue::Bytes(sha256(&info).to_vec()),
            ]),
        ]);
        let authentication = CborValue::Array(vec![
            text("DeviceAuthentication"),
            transcript,
            text(&profile.doc_type),
            device_namespaces.clone(),
        ]);
        let tagged = CborValue::Tag(24, Box::new(CborValue::Bytes(encode_cbor(&authentication))));
        let message = encode_cbor(&CborValue::Array(vec![
            text("Signature1"),
            sign1[0].clone(),
            CborValue::Bytes(vec![]),
            CborValue::Bytes(encode_cbor(&tagged)),
        ]));
        let signature = sign1[3].as_bytes().unwrap().try_into().unwrap();
        assert!(verify_es256(&holder.x, &holder.y, &message, &signature));
        assert!(!verify_es256(
            &issuer.key.x,
            &issuer.key.y,
            &message,
            &signature
        ));
    }

    #[test]
    fn cose_mdoc_capture_preview_and_hardware_signed_presentation() {
        use ibis_doc_model::sd_jwt_mdoc::{DeviceKeySigner, verify_mdoc_device_signature};

        let issuer_key = Es256KeyPair::from_secret_bytes([7; 32]).unwrap();
        let cert = include_bytes!("../test/identity/signer.der");
        let bundle_json = serde_json::json!({
            "issuer": "https://issuer.example",
            "issuer_jwk": serde_json::from_str::<serde_json::Value>(&issuer_key.to_private_jwk_json()).unwrap(),
            "signer_chain_der_b64": [ibis_doc_model::sd_jwt::base64url_encode(cert)],
        })
        .to_string();
        let issuer = Issuer::from_bundle_json(&bundle_json).unwrap();

        let hw_key = Es256KeyPair::from_secret_bytes([21; 32]).unwrap();
        let hw_pub = hw_key.public_key().unwrap();
        let storage_key = [42u8; 32];
        let mut card = MyNumberFixture::default();
        let (sealed, captured_preview) = capture_cose_mdoc(
            &mut card,
            CardInput::MyNumber {
                pin: "1234",
                retain_number: true,
                portrait: crate::jpki_card::MyNumberPortrait::None,
            },
            &issuer,
            &hw_pub,
            &storage_key,
            b"test-storage-kid",
        )
        .unwrap();
        assert!(captured_preview.cose_mdoc);
        assert!(!captured_preview.ephemeral);
        assert!(ibis_doc_model::sd_jwt_mdoc::is_cose_encrypt0(&sealed));
        assert!(
            !sealed
                .windows(NUMBER.len())
                .any(|window| window == NUMBER.as_bytes())
        );

        let preview = preview_from_cose_mdoc(&sealed, &storage_key).unwrap();
        assert!(preview.cose_mdoc);
        assert!(!preview.ephemeral);
        assert_eq!(preview.title_key, "card-evidence.my-number-card");
        assert_eq!(preview.issuer, "https://issuer.example");
        assert_eq!(preview.assurance_key, "card-evidence.assurance-read");
        assert_eq!(preview.fields["name"], "試験 太郎");
        assert_eq!(preview.number.as_deref().map(String::as_str), Some(NUMBER));
        assert!(preview_from_cose_mdoc(&sealed, &[99u8; 32]).is_err());

        let name_only = BTreeSet::from(["name".into()]);
        let request = PresentationRequest {
            format: PresentationFormat::Mdoc,
            credential_id: "identity",
            client_id: "x509_san_dns:verifier.example",
            nonce: "cose-mdoc-nonce",
            response_uri: "https://verifier.example/response",
            claims: &name_only,
            number_purpose: None,
        };
        let mdoc_b64 = token(present_cose_mdoc(&sealed, &storage_key, &request, &hw_key));
        let device_response = base64url_decode(&mdoc_b64).unwrap();
        let verified_pub = verify_mdoc_device_signature(
            &device_response,
            request.client_id,
            request.nonce,
            request.response_uri,
        )
        .unwrap();
        assert_eq!(verified_pub, hw_pub);
        assert!(
            verify_mdoc_device_signature(
                &device_response,
                request.client_id,
                "wrong-nonce",
                request.response_uri,
            )
            .is_err()
        );

        let number_only = BTreeSet::from(["my_number".into()]);
        assert!(
            present_cose_mdoc(
                &sealed,
                &storage_key,
                &PresentationRequest {
                    format: PresentationFormat::Mdoc,
                    claims: &number_only,
                    number_purpose: None,
                    ..request
                },
                &hw_key,
            )
            .is_err()
        );
        assert!(
            present_cose_mdoc(
                &sealed,
                &storage_key,
                &PresentationRequest {
                    format: PresentationFormat::Mdoc,
                    claims: &number_only,
                    number_purpose: Some(PURPOSE),
                    ..request
                },
                &hw_key,
            )
            .is_ok()
        );
        assert!(
            present_cose_mdoc(
                &sealed,
                &storage_key,
                &PresentationRequest {
                    format: PresentationFormat::SdJwt,
                    ..request
                },
                &hw_key,
            )
            .is_err()
        );
    }

    #[test]
    fn ephemeral_card_read_preview_does_not_require_issuer_bundle() {
        let mut card = MyNumberFixture::default();
        let preview = preview_from_card_read(
            &mut card,
            CardInput::MyNumber {
                pin: "1234",
                retain_number: false,
                portrait: crate::jpki_card::MyNumberPortrait::None,
            },
        )
        .unwrap();
        assert!(preview.ephemeral);
        assert!(!preview.cose_mdoc);
        assert_eq!(preview.title_key, "card-evidence.my-number-card");
        assert_eq!(preview.assurance_key, "card-evidence.assurance-read");
        assert_eq!(preview.fields["name"], "試験 太郎");
        assert!(preview.number.is_none());
    }
}

