// SPDX-License-Identifier: AGPL-3.0-only
//! RFC 3161 request, response and embedded TSTInfo fields.

use cms::content_info::ContentInfo;
use der::{
    Decode, Sequence, Tag, Tagged,
    asn1::{Any, BitString, ObjectIdentifier, OctetString, Uint},
};
use x509_cert::{ext::Extensions, spki::AlgorithmIdentifierOwned};

use super::{Kind, Object, algorithm, content_info, hex, oid_label};

pub(super) const TST_INFO: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.16.1.4");

#[derive(Sequence)]
struct Imprint {
    hash_algorithm: AlgorithmIdentifierOwned,
    hashed_message: OctetString,
}

#[derive(Sequence)]
struct Request {
    version: u8,
    message_imprint: Imprint,
    req_policy: Option<ObjectIdentifier>,
    nonce: Option<Uint>,
    #[asn1(default = "Default::default")]
    cert_req: bool,
    #[asn1(context_specific = "0", tag_mode = "IMPLICIT", optional = "true")]
    extensions: Option<Extensions>,
}

#[derive(Sequence)]
struct Status {
    status: u8,
    free_text: Option<Vec<String>>,
    fail_info: Option<BitString>,
}

#[derive(Sequence)]
struct Response {
    status: Status,
    token: Option<ContentInfo>,
}

#[derive(Sequence)]
struct TokenInfo {
    version: u8,
    policy: ObjectIdentifier,
    message_imprint: Imprint,
    serial_number: Uint,
    gen_time: Any,
    accuracy: Option<Accuracy>,
    #[asn1(default = "Default::default")]
    ordering: bool,
    nonce: Option<Uint>,
    #[asn1(context_specific = "0", tag_mode = "EXPLICIT", optional = "true")]
    tsa: Option<GeneralName>,
    #[asn1(context_specific = "1", tag_mode = "IMPLICIT", optional = "true")]
    extensions: Option<Extensions>,
}

use x509_cert::ext::pkix::name::GeneralName;

#[derive(Sequence)]
struct Accuracy {
    seconds: Option<u32>,
    #[asn1(context_specific = "0", tag_mode = "IMPLICIT", optional = "true")]
    millis: Option<u16>,
    #[asn1(context_specific = "1", tag_mode = "IMPLICIT", optional = "true")]
    micros: Option<u16>,
}

pub(super) fn decode(data: &[u8], extension: &str) -> Option<Object> {
    if let Ok(value) = Request::from_der(data)
        && value.version == 1
        && !value.message_imprint.hashed_message.as_bytes().is_empty()
    {
        let mut object = Object::new(Kind::TimestampRequest, "File bytes", data.len());
        imprint(&mut object, &value.message_imprint);
        if let Some(policy) = value.req_policy {
            object.field("Requested policy", oid_label(policy));
        }
        if let Some(nonce) = value.nonce {
            object.field("Nonce (hex)", hex(nonce.as_bytes()));
        }
        object.field("Certificates requested", value.cert_req);
        super::extensions(
            &mut object,
            value.extensions.as_ref(),
            "Time-stamp request extensions",
        );
        return Some(object);
    }
    if let Ok(value) = Response::from_der(data)
        && (value
            .token
            .as_ref()
            .is_some_and(|token| token.content_type == super::SIGNED_DATA)
            || extension.eq_ignore_ascii_case("tsr"))
    {
        let mut object = Object::new(Kind::TimestampResponse, "File bytes", data.len());
        object.field(
            "PKI status",
            match value.status.status {
                0 => "granted",
                1 => "grantedWithMods",
                2 => "rejection",
                3 => "waiting",
                4 => "revocationWarning",
                5 => "revocationNotification",
                _ => "Unknown status",
            },
        );
        object.field("PKI status code", value.status.status);
        if let Some(values) = value.status.free_text {
            for value in values.iter().take(8) {
                object.field("Status text", value.as_str());
            }
        }
        if let Some(bits) = value.status.fail_info {
            object.field("Failure information (hex)", hex(bits.raw_bytes()));
        }
        if let Some(token) = value.token {
            let encoded_len = der::Encode::encoded_len(&token)
                .ok()
                .and_then(|length| usize::try_from(length).ok())
                .unwrap_or_default();
            object
                .embedded
                .push(content_info(token, encoded_len, "TimeStampResp token"));
        }
        return Some(object);
    }
    token_info(data)
}

pub(super) fn token_info(data: &[u8]) -> Option<Object> {
    let token = TokenInfo::from_der(data).ok()?;
    if token.version != 1 || token.gen_time.tag() != Tag::GeneralizedTime {
        return None;
    }
    // RFC 3161 permits decimal fractions in genTime, which DER GeneralizedTime
    // in RustCrypto 0.7 cannot represent. Display the encoded value literally.
    let time = std::str::from_utf8(token.gen_time.value()).ok()?;
    let mut object = Object::new(
        Kind::TimestampToken,
        "TSTInfo · timestamp claims",
        data.len(),
    );
    object.field("Policy", oid_label(token.policy));
    object.field("Serial number (hex)", hex(token.serial_number.as_bytes()));
    object.field("Generation time (encoded)", time);
    imprint(&mut object, &token.message_imprint);
    object.field("Ordering asserted", token.ordering);
    if let Some(nonce) = token.nonce {
        object.field("Nonce (hex)", hex(nonce.as_bytes()));
    }
    if let Some(tsa) = token.tsa {
        object.field("Time-stamping authority", super::general_name(&tsa));
    }
    if let Some(accuracy) = token.accuracy {
        object.field(
            "Accuracy",
            format!(
                "{} s · {} ms · {} µs",
                accuracy.seconds.unwrap_or_default(),
                accuracy.millis.unwrap_or_default(),
                accuracy.micros.unwrap_or_default()
            ),
        );
    }
    super::extensions(&mut object, token.extensions.as_ref(), "TSTInfo extensions");
    Some(object)
}

fn imprint(object: &mut Object, imprint: &Imprint) {
    object.field(
        "Message imprint algorithm",
        algorithm(&imprint.hash_algorithm),
    );
    object.field(
        "Message imprint (hex)",
        hex(imprint.hashed_message.as_bytes()),
    );
}
