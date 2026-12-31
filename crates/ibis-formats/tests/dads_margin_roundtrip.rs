// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! DADS guideline templates must keep the same rendered Markdown after a second DOCX round trip.
//! Twip rounding used to rewrite 18 mm as 17.99 mm and then add the template's 22 mm bottom margin.

fn roundtrip_html(raw: Vec<u8>, base_dir: Option<&std::path::Path>) -> (String, String) {
    let opened0 = ibis_formats::markdown::open_markdown_with_base_dir(raw, base_dir).unwrap();
    let docx1 = opened0
        .source
        .save(&opened0.presentation, ibis_formats::SaveOptions::default())
        .unwrap();
    let open1 = ibis_formats::open(docx1).unwrap();
    let md1 = ibis_formats::markdown::export_presentation_to_markdown(&open1.presentation).unwrap();

    let opened1 = ibis_formats::markdown::open_markdown_with_base_dir(md1.as_bytes().to_vec(), base_dir).unwrap();
    let docx2 = opened1
        .source
        .save(&opened1.presentation, ibis_formats::SaveOptions::default())
        .unwrap();
    let open2 = ibis_formats::open(docx2).unwrap();
    let md2 = ibis_formats::markdown::export_presentation_to_markdown(&open2.presentation).unwrap();
    (
        ibis_formats::markdown::normalised_gfm_html(&md1),
        ibis_formats::markdown::normalised_gfm_html(&md2),
    )
}

#[test]
fn dads_guideline_templates_keep_margins_on_second_docx_roundtrip() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/templates");
    for name in ["dads-ds-guideline.md", "dads-ds-guideline-draft.md"] {
        let path = dir.join(name);
        let raw = std::fs::read(&path).unwrap();
        let (h1, h2) = roundtrip_html(raw, path.parent());
        assert_eq!(h1, h2, "{name}: HTML changed on the second DOCX round trip");
        assert!(
            !h1.contains("margin_bottom: 22mm") || h2.contains("margin_bottom: 22mm"),
            "{name}: margin_bottom appeared only after the second pass"
        );
    }
}
