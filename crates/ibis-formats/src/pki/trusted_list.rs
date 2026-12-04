// SPDX-License-Identifier: AGPL-3.0-only
//! View trust-list declarations without importing them into a trust store.

use base64::{Engine, engine::general_purpose::STANDARD};
use der::Decode;
use roxmltree::{Document, Node, ParsingOptions};
use x509_cert::Certificate;

use super::{Kind, MAX_ROWS, Object, objects, short};

const TSL_NS: &str = "http://uri.etsi.org/02231/v2#";
const MAX_XML_BYTES: usize = 8 * 1024 * 1024;
const MAX_CERTIFICATES: usize = 8;

pub(super) fn candidate(data: &[u8]) -> bool {
    let head = &data[..data.len().min(8192)];
    data.first() == Some(&b'<')
        && [b"TrustServiceStatusList".as_slice(), b"SecuritySettings"]
            .iter()
            .any(|needle| head.windows(needle.len()).any(|window| window == *needle))
}

pub(super) fn inspect(data: &[u8]) -> Result<Option<Object>, String> {
    if data.len() > MAX_XML_BYTES {
        return Err("Trust-list XML must be 8 MiB or smaller".into());
    }
    let text = std::str::from_utf8(data).map_err(|_| "Trust-list XML must be UTF-8")?;
    let doc = Document::parse_with_options(
        text,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 100_000,
            ..Default::default()
        },
    )
    .map_err(|err| err.to_string())?;
    let root = doc.root_element();
    if root.has_tag_name((TSL_NS, "TrustServiceStatusList")) {
        Ok(Some(etsi(root, data.len())))
    } else if root.has_tag_name("SecuritySettings")
        && root.tag_name().namespace().is_none()
        && child(root, "TrustedIdentities").is_some()
    {
        Ok(Some(adobe(root, data.len())))
    } else {
        Ok(None)
    }
}

fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    children(node, name).next()
}

fn children<'a, 'input>(
    node: Node<'a, 'input>,
    name: &str,
) -> impl Iterator<Item = Node<'a, 'input>> + Clone {
    node.children().filter(move |child| {
        child.is_element()
            && child.tag_name().name() == name
            && child.tag_name().namespace() == node.tag_name().namespace()
    })
}

fn value<'a>(node: Node<'a, '_>, path: &[&str]) -> &'a str {
    path.iter()
        .try_fold(node, |node, name| child(node, name))
        .and_then(|node| node.text())
        .unwrap_or_default()
        .trim()
}

fn etsi(root: Node<'_, '_>, size: usize) -> Object {
    let mut object = Object::new(Kind::TrustedList, "XML · declared trust services", size);
    for (label, path) in [
        ("List type", &["TSLType"][..]),
        ("Territory", &["SchemeTerritory"]),
        ("Sequence number", &["TSLSequenceNumber"]),
        ("List issue date", &["ListIssueDateTime"]),
        ("Next update", &["NextUpdate", "dateTime"]),
    ] {
        let field = child(root, "SchemeInformation")
            .map(|info| value(info, path))
            .unwrap_or_default();
        if !field.is_empty() {
            object.field(label, field);
        }
    }
    if let Some(info) = child(root, "SchemeInformation")
        && let Some(pointers) = child(info, "PointersToOtherTSL")
    {
        let pointers = children(pointers, "OtherTSLPointer");
        let table = object.table(
            "Pointers to other trusted lists",
            &["Location"],
            pointers.clone().count(),
        );
        for pointer in pointers.take(MAX_ROWS) {
            table
                .rows
                .push(vec![short(value(pointer, &["TSLLocation"]))]);
        }
    }
    if let Some(list) = child(root, "TrustServiceProviderList") {
        let mut service_rows = Vec::new();
        let mut history_rows = Vec::new();
        let mut services = 0;
        let mut histories = 0;
        for provider in children(list, "TrustServiceProvider") {
            let provider_name = value(provider, &["TSPInformation", "TSPName", "Name"]);
            let Some(entries) = child(provider, "TSPServices") else {
                continue;
            };
            for service in children(entries, "TSPService") {
                if let Some(info) = child(service, "ServiceInformation") {
                    services += 1;
                    if service_rows.len() < MAX_ROWS {
                        service_rows.push(
                            [
                                provider_name,
                                value(info, &["ServiceName", "Name"]),
                                value(info, &["ServiceTypeIdentifier"]),
                                value(info, &["ServiceStatus"]),
                                value(info, &["StatusStartingTime"]),
                            ]
                            .map(short)
                            .to_vec(),
                        );
                    }
                    if let Some(ids) = child(info, "ServiceDigitalIdentity") {
                        for id in children(ids, "DigitalId") {
                            add_certificate(
                                &mut object,
                                value(id, &["X509Certificate"]),
                                "ETSI service certificate",
                            );
                        }
                    }
                }
                if let Some(history) = child(service, "ServiceHistory") {
                    for entry in children(history, "ServiceHistoryInstance") {
                        histories += 1;
                        if history_rows.len() < MAX_ROWS {
                            history_rows.push(
                                [
                                    provider_name,
                                    value(entry, &["ServiceName", "Name"]),
                                    value(entry, &["ServiceTypeIdentifier"]),
                                    value(entry, &["ServiceStatus"]),
                                    value(entry, &["StatusStartingTime"]),
                                ]
                                .map(short)
                                .to_vec(),
                            );
                        }
                    }
                }
            }
        }
        let headers = &["Provider", "Service", "Type", "Status", "Status since"];
        object.table("Trust services", headers, services).rows = service_rows;
        if histories > 0 {
            object.table("Service history", headers, histories).rows = history_rows;
        }
    }
    object
}

fn adobe(root: Node<'_, '_>, size: usize) -> Object {
    let mut object = Object::new(
        Kind::AdobeTrustList,
        "XML · declared Adobe trust flags",
        size,
    );
    if let Some(ids) = child(root, "TrustedIdentities") {
        let identities = children(ids, "Identity");
        let mut rows = Vec::new();
        for entry in identities.clone().take(MAX_ROWS) {
            add_certificate(
                &mut object,
                value(entry, &["Certificate"]),
                "Adobe listed certificate",
            );
            rows.push(
                ["Root", "CertifiedDocuments", "DynamicContent", "JavaScript"]
                    .map(|flag| short(value(entry, &["Trust", flag])))
                    .to_vec(),
            );
        }
        object
            .table(
                "Trusted identities",
                &[
                    "Root",
                    "Certified documents",
                    "Dynamic content",
                    "JavaScript",
                ],
                identities.count(),
            )
            .rows = rows;
    }
    object
}

fn add_certificate(object: &mut Object, text: &str, source: &str) {
    if text.is_empty() || text.len() > 64 * 1024 || object.embedded.len() == MAX_CERTIFICATES {
        return;
    }
    let compact: String = text
        .chars()
        .filter(|ch| !ch.is_ascii_whitespace())
        .collect();
    if let Ok(bytes) = STANDARD.decode(compact)
        && let Ok(cert) = Certificate::from_der(&bytes)
    {
        object
            .embedded
            .push(objects::certificate(&cert, &bytes, source));
    }
}
