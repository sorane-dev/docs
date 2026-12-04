// SPDX-License-Identifier: AGPL-3.0-only
//! View declarations in a trust list, including bounded pages of its relationships.

use base64::{Engine, engine::general_purpose::STANDARD};
use der::{Decode, asn1::ObjectIdentifier};
use roxmltree::Node;
use sha2::{Digest, Sha256};
use x509_cert::Certificate;

use super::{
    Kind, MAX_ROWS, MAX_TRUST_LIST_BYTES, Object, Table, TrustCertificate, TrustPath, hex, objects,
    short,
};

const TSL_NS: &str = "http://uri.etsi.org/02231/v2#";
const COMMON_NAME: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.5.4.3");
const MAX_CERTIFICATES_PER_PATH: usize = 8;

pub(super) fn candidate(data: &[u8]) -> bool {
    let head = &data[..data.len().min(16 * 1024)];
    sorane_format_kit::matches_xml_root(head, |name, namespace| {
        (name == "TrustServiceStatusList" && namespace == TSL_NS)
            || (name == "SecuritySettings" && namespace.is_empty())
    })
}

pub(super) fn inspect(data: &[u8], query: &str, start: usize) -> Result<Option<Object>, String> {
    if data.len() > MAX_TRUST_LIST_BYTES {
        return Err("Trust-list XML must be 8 MiB or smaller".into());
    }
    let text = std::str::from_utf8(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data))
        .map_err(|_| "Trust-list XML must be UTF-8".to_string())?;
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: 100_000,
        ..roxmltree::ParsingOptions::default()
    };
    let doc = roxmltree::Document::parse_with_options(text, options)
        .map_err(|error| error.to_string())?;
    let root = doc.root_element();
    let filter = Filter::new(query, start);
    if root.has_tag_name((TSL_NS, "TrustServiceStatusList")) {
        Ok(Some(etsi(root, data.len(), &filter)))
    } else if root.tag_name().name() == "SecuritySettings"
        && root.tag_name().namespace().is_none()
        && let Some(ids) = child(root, "TrustedIdentities")
    {
        Ok(Some(adobe(ids, data.len(), &filter)))
    } else {
        Ok(None)
    }
}

struct Filter {
    text: String,
    fingerprint: Option<String>,
    start: usize,
}

impl Filter {
    fn new(query: &str, start: usize) -> Self {
        let query = query.trim();
        let normalized: String = query
            .chars()
            .filter(|ch| !ch.is_ascii_whitespace() && *ch != ':')
            .collect();
        Self {
            text: query.to_lowercase(),
            fingerprint: (normalized.len() == 64
                && normalized.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| normalized.to_ascii_uppercase()),
            start,
        }
    }

    fn matches(&self, fields: &[&str], certs: &[CertificateEntry]) -> bool {
        if let Some(hash) = &self.fingerprint {
            return certs.iter().any(|cert| cert.hash == *hash);
        }
        self.text.is_empty()
            || fields
                .iter()
                .any(|field| field.to_lowercase().contains(&self.text))
            || certs
                .iter()
                .any(|cert| cert.subject.to_lowercase().contains(&self.text))
    }

    fn add(&self, table: &mut Table, fields: &[&str], certs: &[CertificateEntry]) -> bool {
        if !self.matches(fields, certs) {
            return false;
        }
        let index = table.total;
        table.total += 1;
        table.start = self.start.min(table.total);
        if index < self.start || table.rows.len() == MAX_ROWS {
            return false;
        }
        table
            .rows
            .push(fields.iter().map(|value| short(value)).collect());
        true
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

fn table(title: &'static str, headers: &[&'static str]) -> Table {
    Table {
        title,
        headers: headers.to_vec(),
        total: 0,
        start: 0,
        rows: Vec::new(),
    }
}

fn etsi(root: Node<'_, '_>, size: usize, filter: &Filter) -> Object {
    let mut object = Object::new(Kind::TrustedList, "XML · declared trust services", size);
    let scheme = child(root, "SchemeInformation");
    let territory = scheme
        .map(|node| value(node, &["SchemeTerritory"]))
        .unwrap_or_default();
    let root_label = if territory.is_empty() {
        "ETSI Trusted List"
    } else {
        territory
    };
    for (label, path) in [
        ("List type", &["TSLType"][..]),
        ("Territory", &["SchemeTerritory"]),
        ("Sequence number", &["TSLSequenceNumber"]),
        ("List issue date", &["ListIssueDateTime"]),
        ("Next update", &["NextUpdate", "dateTime"]),
    ] {
        let field = scheme.map(|info| value(info, path)).unwrap_or_default();
        if !field.is_empty() {
            object.field(label, field);
        }
    }
    if let Some(pointers) = scheme.and_then(|info| child(info, "PointersToOtherTSL")) {
        let mut links = table(
            "Pointers to other trusted lists",
            &["Location", "Territory"],
        );
        for pointer in children(pointers, "OtherTSLPointer") {
            let location = value(pointer, &["TSLLocation"]);
            let target = child(pointer, "AdditionalInformation")
                .into_iter()
                .flat_map(|info| children(info, "OtherInformation"))
                .map(|node| value(node, &["SchemeTerritory"]))
                .find(|territory| !territory.is_empty())
                .unwrap_or_default();
            let certs = child(pointer, "ServiceDigitalIdentities")
                .map(certificates)
                .unwrap_or_default();
            if filter.add(&mut links, &[location, target], &certs) {
                add_path(
                    &mut object,
                    &[
                        root_label,
                        if target.is_empty() { location } else { target },
                    ],
                    certs,
                    "ETSI list pointer certificate",
                    Some(location),
                );
            }
        }
        object.tables.push(links);
    }
    if let Some(list) = child(root, "TrustServiceProviderList") {
        let headers = &["Provider", "Service", "Type", "Status", "Status since"];
        let mut services = table("Trust services", headers);
        let mut histories = table("Service history", headers);
        for provider in children(list, "TrustServiceProvider") {
            let provider_name = value(provider, &["TSPInformation", "TSPName", "Name"]);
            let Some(entries) = child(provider, "TSPServices") else {
                continue;
            };
            for service in children(entries, "TSPService") {
                let info = child(service, "ServiceInformation");
                if let Some(info) = info {
                    add_service(
                        &mut object,
                        filter,
                        &mut services,
                        info,
                        root_label,
                        provider_name,
                        "",
                    );
                }
                if let Some(history) = child(service, "ServiceHistory") {
                    let current_name = info
                        .map(|node| value(node, &["ServiceName", "Name"]))
                        .unwrap_or_default();
                    for entry in children(history, "ServiceHistoryInstance") {
                        add_service(
                            &mut object,
                            filter,
                            &mut histories,
                            entry,
                            root_label,
                            provider_name,
                            current_name,
                        );
                    }
                }
            }
        }
        object.tables.extend([services, histories]);
    }
    object
}

fn add_service(
    object: &mut Object,
    filter: &Filter,
    table: &mut Table,
    node: Node<'_, '_>,
    root: &str,
    provider: &str,
    current_name: &str,
) {
    let name = value(node, &["ServiceName", "Name"]);
    let name = if name.is_empty() { current_name } else { name };
    let status = value(node, &["ServiceStatus"]);
    let since = value(node, &["StatusStartingTime"]);
    let certs = certificates(node);
    if filter.add(
        table,
        &[
            provider,
            name,
            value(node, &["ServiceTypeIdentifier"]),
            status,
            since,
        ],
        &certs,
    ) {
        let steps = [root, provider, name, since];
        add_path(object, &steps, certs, "ETSI service certificate", None);
    }
}

fn adobe(ids: Node<'_, '_>, size: usize, filter: &Filter) -> Object {
    let mut object = Object::new(
        Kind::AdobeTrustList,
        "XML · declared Adobe trust flags",
        size,
    );
    let mut identities = table(
        "Trusted identities",
        &[
            "Subject",
            "SHA-256",
            "Root",
            "Certified documents",
            "Dynamic content",
            "JavaScript",
        ],
    );
    for entry in children(ids, "Identity") {
        let cert = CertificateEntry::decode(value(entry, &["Certificate"]));
        let (subject, hash) = cert
            .as_ref()
            .map(|cert| (cert.subject.as_str(), cert.hash.as_str()))
            .unwrap_or_default();
        let [root, docs, dynamic, js] =
            ["Root", "CertifiedDocuments", "DynamicContent", "JavaScript"]
                .map(|flag| value(entry, &["Trust", flag]));
        if filter.add(
            &mut identities,
            &[subject, hash, root, docs, dynamic, js],
            cert.as_slice(),
        ) {
            add_path(
                &mut object,
                &["Adobe trust list"],
                cert.into_iter().collect(),
                "Adobe listed certificate",
                None,
            );
        }
    }
    object.tables.push(identities);
    object
}

struct CertificateEntry {
    bytes: Vec<u8>,
    cert: Certificate,
    subject: String,
    hash: String,
}

impl CertificateEntry {
    fn decode(text: &str) -> Option<Self> {
        if text.is_empty() || text.len() > 64 * 1024 {
            return None;
        }
        let compact: Vec<u8> = text
            .bytes()
            .filter(|byte| !byte.is_ascii_whitespace())
            .collect();
        let bytes = STANDARD.decode(compact).ok()?;
        let cert = Certificate::from_der(&bytes).ok()?;
        let subject = cert.tbs_certificate.subject.to_string();
        let hash = hex(&Sha256::digest(&bytes));
        Some(Self {
            bytes,
            cert,
            subject,
            hash,
        })
    }
}

fn certificates(node: Node<'_, '_>) -> Vec<CertificateEntry> {
    children(node, "ServiceDigitalIdentity")
        .flat_map(|ids| children(ids, "DigitalId"))
        .filter_map(|id| CertificateEntry::decode(value(id, &["X509Certificate"])))
        .collect()
}

fn add_path(
    object: &mut Object,
    steps: &[&str],
    certs: Vec<CertificateEntry>,
    source: &str,
    published_location: Option<&str>,
) {
    let mut path = TrustPath {
        steps: steps
            .iter()
            .filter(|step| !step.is_empty())
            .map(|step| short(step))
            .collect(),
        published_location: published_location
            .filter(|location| !location.is_empty() && location.len() <= 8192)
            .map(str::to_owned),
        certificates: Vec::new(),
    };
    for cert in certs.into_iter().take(MAX_CERTIFICATES_PER_PATH) {
        let embedded = object
            .trust_paths
            .iter()
            .flat_map(|path| &path.certificates)
            .chain(&path.certificates)
            .find(|existing| existing.sha256 == cert.hash)
            .map(|existing| existing.embedded)
            .unwrap_or_else(|| {
                let index = object.embedded.len();
                object
                    .embedded
                    .push(objects::certificate(&cert.cert, &cert.bytes, source));
                index
            });
        path.certificates.push(TrustCertificate {
            subject: short(&cert.subject),
            common_name: cert
                .cert
                .tbs_certificate
                .subject
                .0
                .iter()
                .rev()
                .flat_map(|rdn| rdn.0.iter())
                .find(|attribute| attribute.oid == COMMON_NAME)
                .map(|attribute| {
                    let name = attribute.to_string();
                    short(name.strip_prefix("CN=").unwrap_or(&name))
                }),
            sha256: cert.hash,
            embedded,
        });
    }
    object.trust_paths.push(path);
}
