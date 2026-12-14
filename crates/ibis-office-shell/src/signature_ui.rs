// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Display bounded observations about the package that was opened.

use gpui_kit::*;
use ibis_formats::ibis_ooxml::signature::{
    Check, ContentTypeCheck, DigestAlgorithm, Inspection, RelationshipReference,
    SignatureAlgorithm, SignatureReport, Status,
    pki::{CertificatePolicyObservations, LocationExtension},
    xades::{XadesDigest, XadesIssuerSerial},
};
use crate::editor::BaseEditor;

impl BaseEditor {
    pub(crate) fn inspect_document_signatures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self.source.clone() else { return };
        self.set_status(crate::i18n::text("file.signature-inspect.checking").to_string(), cx);
        cx.spawn_in(window, async move |this, cx| {
            let worker_source = source.clone();
            let result = cx.background_executor().spawn(async move { worker_source.inspect_signatures() }).await;
            this.update(cx, |this, cx| {
                // A result for a previous document must not appear in a new one.
                if !this.has_document || !this.source.as_ref().is_some_and(|current| std::sync::Arc::ptr_eq(current, &source)) { return; }
                let message = match result {
                    Inspection::Malformed(_) => crate::i18n::text("file.signature-inspect.failed").to_string(),
                    Inspection::Unsigned => format_report(&[]),
                    Inspection::Signed(reports) => {
                        if reports.iter().any(|r| r.status == Status::Malformed) {
                            crate::i18n::text("file.signature-inspect.failed").to_string()
                        } else {
                            format_report(&reports)
                        }
                    }
                };
                this.show_alert(crate::i18n::text("file.signature-inspect.title"), message.into(), cx);
            }).ok();
        }).detach();
    }
}

fn format_report(reports: &[SignatureReport]) -> String {
    let mut message = crate::i18n::text("file.signature-inspect.boundary").to_string();
    if reports.is_empty() {
        message.push_str("\n\n");
        message.push_str(&crate::i18n::text("file.signature-inspect.none"));
        return message;
    }
    for (index, report) in reports.iter().take(8).enumerate() {
        let value = match (&report.signature_algorithm, &report.signature_value) {
            (Some(SignatureAlgorithm::RsaSha1 { key_bits }), Some(Check::Match)) => crate::i18n::format(
                "file.signature-inspect.legacy-signature-match",
                &[("bits", &key_bits.to_string())],
            ),
            (Some(SignatureAlgorithm::RsaSha1 { key_bits }), Some(Check::Mismatch)) => crate::i18n::format(
                "file.signature-inspect.legacy-signature-differs",
                &[("bits", &key_bits.to_string())],
            ),
            (Some(SignatureAlgorithm::RsaPssSha256), Some(Check::Match)) => {
                crate::i18n::text("file.signature-inspect.pss-match").to_string()
            }
            (Some(SignatureAlgorithm::RsaPssSha256), Some(Check::Mismatch)) => {
                crate::i18n::text("file.signature-inspect.pss-differs").to_string()
            }
            (Some(SignatureAlgorithm::EcdsaP384), Some(Check::Match)) => {
                crate::i18n::text("file.signature-inspect.ecdsa384-match").to_string()
            }
            (Some(SignatureAlgorithm::EcdsaP384), Some(Check::Mismatch)) => {
                crate::i18n::text("file.signature-inspect.ecdsa384-differs").to_string()
            }
            (Some(SignatureAlgorithm::EcdsaP256), Some(Check::Match)) => {
                crate::i18n::text("file.signature-inspect.ecdsa-match").to_string()
            }
            (Some(SignatureAlgorithm::EcdsaP256), Some(Check::Mismatch)) => {
                crate::i18n::text("file.signature-inspect.ecdsa-differs").to_string()
            }
            (_, Some(Check::Match)) => crate::i18n::text("file.signature-inspect.matches").to_string(),
            (_, Some(Check::Mismatch)) => crate::i18n::text("file.signature-inspect.differs").to_string(),
            _ => crate::i18n::text("file.signature-inspect.unknown").to_string(),
        };
        let object_ref = report.references.iter().find(|r| !r.in_manifest && r.is_package_object);
        let object = match object_ref.map(|r| (&r.digest_algorithm, &r.check)) {
            Some((Some(DigestAlgorithm::Sha1), Check::Match)) => "file.signature-inspect.legacy-match",
            Some((Some(DigestAlgorithm::Sha1), Check::Mismatch)) => "file.signature-inspect.legacy-differs",
            Some((_, Check::Match)) => "file.signature-inspect.matches",
            Some((_, Check::Mismatch)) => "file.signature-inspect.differs",
            _ => "file.signature-inspect.unknown",
        };
        let mut matching = 0usize;
        let mut legacy = 0usize;
        let mut legacy_differing = 0usize;
        let mut differing = 0usize;
        let mut unknown = 0usize;
        for reference in report.references.iter().filter(|r| r.in_manifest) {
            match (&reference.digest_algorithm, &reference.check, reference.content_type) {
                (Some(DigestAlgorithm::Sha1), Check::Match, Some(ContentTypeCheck::Matches)) => legacy += 1,
                (Some(DigestAlgorithm::Sha1), Check::Mismatch, _) => legacy_differing += 1,
                (_, Check::Match, Some(ContentTypeCheck::Matches)) => matching += 1,
                (_, Check::Mismatch | Check::PartMissing, _)
                | (_, _, Some(ContentTypeCheck::Differs | ContentTypeCheck::Missing)) => differing += 1,
                _ => unknown += 1,
            }
        }
        let number = (index + 1).to_string();
        let object = crate::i18n::text(object);
        let matching = matching.to_string(); let legacy = legacy.to_string(); let legacy_differing = legacy_differing.to_string(); let differing = differing.to_string(); let unknown = unknown.to_string();
        message.push_str("\n\n");
        message.push_str(&crate::i18n::format("file.signature-inspect.entry", &[("number", &number), ("value", &value), ("object", &object), ("matching", &matching), ("legacy", &legacy), ("legacy_differing", &legacy_differing), ("differing", &differing), ("unknown", &unknown)]));
        message.push_str("\n");
        match &report.certificate_policies {
            Some(CertificatePolicyObservations::Present { critical, total, truncated, repeated_oid_entries_inspected, qualifier_entries_inspected, examples, .. }) => {
                let status = crate::i18n::text(if *critical { "file.signature-inspect.extension-critical" } else { "file.signature-inspect.extension-parsed" });
                let total = total.to_string();
                let repeated = repeated_oid_entries_inspected.to_string();
                let qualifiers = qualifier_entries_inspected.to_string();
                let examples = examples.join(", ");
                let limit = crate::i18n::text(if *truncated { "file.signature-inspect.policy-truncated" } else { "file.signature-inspect.policy-complete" });
                message.push_str(&crate::i18n::format("file.signature-inspect.policies", &[("status", &status), ("total", &total), ("repeated", &repeated), ("qualifiers", &qualifiers), ("examples", &examples), ("limit", &limit)]));
            }
            Some(CertificatePolicyObservations::Absent) => message.push_str(&crate::i18n::text("file.signature-inspect.policies-absent")),
            _ => message.push_str(&crate::i18n::text("file.signature-inspect.policies-unavailable")),
        }
        if let Some(hints) = &report.certificate_locations {
            let status = |extension: &LocationExtension| crate::i18n::text(match extension {
                LocationExtension::Absent => "file.signature-inspect.extension-absent",
                LocationExtension::Parsed { critical: false } => "file.signature-inspect.extension-parsed",
                LocationExtension::Parsed { critical: true } => "file.signature-inspect.extension-critical",
                LocationExtension::Unsupported => "file.signature-inspect.unknown",
            });
            let aia = status(&hints.aia); let crldp = status(&hints.crl_distribution_points);
            let ocsp = hints.ocsp.total_uris.to_string(); let issuer = hints.ca_issuers.total_uris.to_string(); let crl = hints.crl.total_uris.to_string();
            let omitted = hints.ocsp.omitted_uris.saturating_add(hints.ca_issuers.omitted_uris).saturating_add(hints.crl.omitted_uris).to_string();
            let other = hints.ocsp.non_uri_names.saturating_add(hints.ca_issuers.non_uri_names).saturating_add(hints.crl.non_uri_names).saturating_add(hints.other_aia_methods).saturating_add(hints.other_crl_points).to_string();
            let scoped = hints.scoped_crl_points.to_string(); let alternate = hints.alternate_crl_issuer_points.to_string();
            message.push_str("\n");
            message.push_str(&crate::i18n::format("file.signature-inspect.locations", &[("aia", &aia), ("crldp", &crldp), ("ocsp", &ocsp), ("issuer", &issuer), ("crl", &crl), ("omitted", &omitted), ("other", &other), ("scoped", &scoped), ("alternate", &alternate)]));
        } else {
            message.push_str("\n");
            message.push_str(&crate::i18n::text("file.signature-inspect.locations-unavailable"));
        }
        if let Some(inventory) = &report.manifest_inventory {
            let entries = inventory.entries.to_string(); let unlisted = inventory.unlisted.to_string();
            let ambiguous = inventory.ambiguous_entries.to_string(); let unresolved = inventory.unresolved_references.to_string();
            message.push_str("\n");
            message.push_str(&crate::i18n::format("file.signature-inspect.inventory", &[("entries", &entries), ("unlisted", &unlisted), ("ambiguous", &ambiguous), ("unresolved", &unresolved)]));
        }
        let mut selected = 0usize; let mut unselected = 0usize; let mut unmatched = 0usize; let mut whole = 0usize; let mut unavailable = 0usize; let mut filtered = 0usize;
        for reference in report.references.iter().filter(|r| r.in_manifest) {
            match &reference.relationship_reference {
                Some(RelationshipReference::Filtered(selection)) => {
                    filtered += 1;
                    selected = selected.saturating_add(selection.selected);
                    unselected = unselected.saturating_add(selection.unselected);
                    unmatched = unmatched.saturating_add(selection.unmatched_id_selectors).saturating_add(selection.unmatched_type_selectors);
                }
                Some(RelationshipReference::WholePart) => whole += 1,
                Some(RelationshipReference::Unsupported) => unavailable += 1,
                None => (),
            }
        }
        if filtered + whole + unavailable > 0 {
            let filtered = filtered.to_string(); let selected = selected.to_string(); let unselected = unselected.to_string(); let unmatched = unmatched.to_string(); let whole = whole.to_string(); let unavailable = unavailable.to_string();
            message.push_str("\n");
            message.push_str(&crate::i18n::format("file.signature-inspect.relationships", &[("filtered", &filtered), ("selected", &selected), ("unselected", &unselected), ("unmatched", &unmatched), ("whole", &whole), ("unavailable", &unavailable)]));
        }
        let additional: Vec<_> = report.references.iter().filter(|r| !r.in_manifest && !r.is_package_object).collect();
        if !additional.is_empty() {
            let mut matching = 0usize;
            let mut legacy = 0usize;
            let mut differing = 0usize;
            let mut legacy_differing = 0usize;
            let mut unknown = 0usize;
            for reference in &additional {
                match (&reference.digest_algorithm, &reference.check) {
                    (Some(DigestAlgorithm::Sha1), Check::Match) => legacy += 1,
                    (Some(DigestAlgorithm::Sha1), Check::Mismatch) => legacy_differing += 1,
                    (_, Check::Match) => matching += 1,
                    (_, Check::Mismatch | Check::PartMissing) => differing += 1,
                    _ => unknown += 1,
                }
            }
            let matching = matching.to_string(); let legacy = legacy.to_string(); let differing = differing.to_string();
            let legacy_differing = legacy_differing.to_string(); let unknown = unknown.to_string();
            message.push_str("\n");
            message.push_str(&crate::i18n::format("file.signature-inspect.additional-refs", &[("matching", &matching), ("legacy", &legacy), ("differing", &differing), ("legacy_differing", &legacy_differing), ("unknown", &unknown)]));
            let mut cert_matching = 0usize; let mut cert_differing = 0usize; let mut cert_weak = 0usize; let mut cert_weak_differing = 0usize; let mut cert_unknown = 0usize;
            for reference in &additional {
                match reference.xades.as_ref().map(|x| &x.certificate_digest) {
                    Some(XadesDigest::Matches) => cert_matching += 1,
                    Some(XadesDigest::Differs) => cert_differing += 1,
                    Some(XadesDigest::LegacySha1 { matches: true }) => cert_weak += 1,
                    Some(XadesDigest::LegacySha1 { matches: false }) => cert_weak_differing += 1,
                    Some(XadesDigest::Unsupported) => cert_unknown += 1,
                    None => (),
                }
            }
            if cert_matching + cert_differing + cert_weak + cert_weak_differing + cert_unknown > 0 {
                let matching = cert_matching.to_string(); let differing = cert_differing.to_string(); let weak = cert_weak.to_string(); let weak_differing = cert_weak_differing.to_string(); let unknown = cert_unknown.to_string();
                message.push_str("\n");
                message.push_str(&crate::i18n::format("file.signature-inspect.xades-cert", &[("matching", &matching), ("differing", &differing), ("weak", &weak), ("weak_differing", &weak_differing), ("unknown", &unknown)]));
            }
            let mut exact = 0usize; let mut name_diff = 0usize; let mut serial_diff = 0usize; let mut absent = 0usize; let mut unsupported = 0usize;
            for reference in &additional {
                match reference.xades.as_ref().map(|x| &x.issuer_serial) {
                    Some(XadesIssuerSerial::Compared { issuer_der_equal: true, serial_equal: true }) => exact += 1,
                    Some(XadesIssuerSerial::Compared { issuer_der_equal: false, .. }) => name_diff += 1,
                    Some(XadesIssuerSerial::Compared { issuer_der_equal: true, serial_equal: false }) => serial_diff += 1,
                    Some(XadesIssuerSerial::Absent) => absent += 1,
                    Some(XadesIssuerSerial::Unsupported) => unsupported += 1,
                    None => (),
                }
            }
            if exact + name_diff + serial_diff + absent + unsupported > 0 {
                let exact = exact.to_string(); let name_diff = name_diff.to_string(); let serial_diff = serial_diff.to_string(); let absent = absent.to_string(); let unsupported = unsupported.to_string();
                message.push_str("\n");
                message.push_str(&crate::i18n::format("file.signature-inspect.xades-issuer", &[("exact", &exact), ("name_diff", &name_diff), ("serial_diff", &serial_diff), ("absent", &absent), ("unsupported", &unsupported)]));
            }
        }
    }
    if reports.len() > 8 { message.push_str("\n\n"); message.push_str(&crate::i18n::text("file.signature-inspect.truncated")); }
    message
}
