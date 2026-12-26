// SPDX-License-Identifier: AGPL-3.0-only

use ibis_doc_model::flow_command::all_paragraphs;
use ibis_formats::Kind;

use crate::shell::{
    i18n::text,
    infobar::InfoBarKind,
    scenario::{Scenario, button_probe, fixture},
};

pub(crate) fn all() -> Vec<(&'static str, fn())> {
    vec![
        (
            "shell::pki_opens_certificate_file_as_read_only",
            open_certificate,
        ),
        (
            "shell::pki_opens_signed_pdf_artifacts",
            open_signed_pdf_artifacts,
        ),
    ]
}

const SIGNATURE_FIXTURES: &str = "crates/ibis-pdf/tests/fixtures/signatures";

fn open_fixture(name: &str) -> Scenario {
    let path = fixture(&format!("{SIGNATURE_FIXTURES}/{name}"));
    let mut scenario = Scenario::start_view();
    scenario.update(|editor, window, cx| editor.open_path_or_raise(path, window, cx));
    scenario.turns(3, |_, _| true);
    scenario.settle();
    scenario.with(|editor, _| {
        assert!(!editor.loading, "{name} is still loading");
        assert!(
            editor.alert.is_none(),
            "{name} opened with an alert: {:?}",
            editor.alert
        );
        assert!(editor.has_document);
        assert_eq!(editor.file_name.as_deref(), Some(name));
    });
    scenario
}

fn assert_read_only_preview(scenario: &mut Scenario, expected: &[&str]) {
    scenario.with(|editor, _| {
        assert_eq!(editor.kind(), Kind::Document);
        assert!(editor.is_read_only());
        let flow = editor
            .presentation()
            .flow
            .as_ref()
            .expect("preview document");
        let contents = all_paragraphs(flow)
            .into_iter()
            .map(|paragraph| paragraph.text())
            .collect::<Vec<_>>()
            .join("\n");
        for value in expected {
            assert!(
                contents.contains(value),
                "Missing {value:?} in the PKI preview"
            );
        }
    });
}

fn open_certificate() {
    let mut scenario = open_fixture("synthetic-signing-cert.der");
    assert_read_only_preview(
        &mut scenario,
        &[
            "X.509 certificate",
            "Synthetic Test Signer",
            "D90164961E103C2B688371A14BF6F3CA66B7C40EB7C8589F934CE9938B0624D7",
            text("structured-preview.pki-observations").as_ref(),
        ],
    );
}

fn open_signed_pdf_artifacts() {
    let _probe = button_probe::Probe::new();
    let mut scenario = open_fixture("rsa-sha256.pdf");
    scenario.with(|editor, _| {
        assert_eq!(editor.kind(), Kind::Pdf);
        assert_eq!(editor.infobar_kind(), Some(InfoBarKind::DigitalSignature));
    });

    button_probe::click(&mut scenario, "infobar-btn-signature-inspect");
    scenario.with(|editor, _| {
        let (title, message) = editor.alert.as_ref().expect("PDF signature report");
        assert_eq!(title, &text("shell.signature.report.title"));
        assert!(message.contains("ETSI.CAdES.detached"));
        assert!(message.contains(text("shell.signature.pdf.cms.match").as_ref()));
        assert!(message.contains(text("shell.signature.report.pdf-notice").as_ref()));
    });

    button_probe::click(&mut scenario, "alert-open-signature-artifacts");
    let name = text("structured-preview.pki-artifacts");
    assert!(scenario.use_window_showing(|editor| editor.file_name.as_ref() == Some(&name)));
    assert_read_only_preview(
        &mut scenario,
        &[
            "PDF /Contents",
            "Synthetic PDF Signature Test",
            text("structured-preview.pki-observations").as_ref(),
        ],
    );
}
