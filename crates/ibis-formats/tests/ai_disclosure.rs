// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use ibis_formats::{ai_disclosure, design_system_lint, markdown, save};

const SOURCE: &str = r#"---
type: article
profile: sorane-okf/0.2
title: AI disclosure
digitalSourceType: compositeWithTrainedAlgorithmicMedia  # IPTC
aiDisclosureNote: "AI drafted this & the author edited it."
aiSystems:
  - name: Example Model
    version: "1.0"
    provider: Example
euAiLabel: partially-modified
---

本文です。
"#;

#[test]
fn docx_custom_properties_and_markdown_preserve_the_disclosure() {
    let source = markdown::open_markdown(SOURCE.as_bytes().to_vec()).unwrap();
    let bytes = source
        .source
        .save(&source.presentation, Default::default())
        .unwrap();
    let reopened = save::open(bytes).unwrap();
    let flow = reopened.presentation.flow.as_ref().unwrap();
    let disclosure = ai_disclosure::from_properties(&flow.properties).unwrap();
    assert_eq!(
        disclosure.uri(),
        "http://cv.iptc.org/newscodes/digitalsourcetype/compositeWithTrainedAlgorithmicMedia"
    );
    assert_eq!(disclosure.systems[0].provider.as_deref(), Some("Example"));
    assert_eq!(disclosure.label.as_deref(), Some("partially-modified"));
    let restored = markdown::export_markdown(flow, &reopened.presentation.media);
    assert!(
        restored.contains("digitalSourceType: compositeWithTrainedAlgorithmicMedia  # IPTC"),
        "{restored}"
    );
    assert_eq!(restored.matches("aiSystems:").count(), 1, "{restored}");
    assert!(
        restored.contains("AI drafted this & the author edited it."),
        "{restored}"
    );
    assert!(restored.contains("本文です。"), "{restored}");

    // A document with named Office properties can also be exported to Markdown
    // without an ibisOffice original-frontmatter property.
    let mut only_properties = (**flow).clone();
    only_properties
        .properties
        .custom
        .retain(|p| !p.name.starts_with("ibisOffice."));
    let text = markdown::export_markdown(&only_properties, &[]);
    let again = markdown::open_markdown(text.into_bytes()).unwrap();
    let props = &again.presentation.flow.as_ref().unwrap().properties;
    assert_eq!(ai_disclosure::from_properties(props), Some(disclosure));

    let undeclared = markdown::open_markdown(b"Only body.".to_vec()).unwrap();
    assert!(
        ai_disclosure::from_properties(&undeclared.presentation.flow.unwrap().properties).is_none()
    );
}

#[test]
fn design_system_lint_rejects_invalid_ai_disclosure() {
    for (frontmatter, key) in [
        ("digitalSourceType: fake", "digitalSourceType"),
        ("euAiLabel: fully-generated", "digitalSourceType"),
        (
            "digitalSourceType: algorithmicMedia\naiSystems: [{name: 123}]",
            "aiSystems",
        ),
        (
            "digitalSourceType: humanEdits\neuAiLabel: unknown",
            "euAiLabel",
        ),
        (
            "digitalSourceType: trainedAlgorithmicMedia\naiSystems: [",
            "frontmatter",
        ),
    ] {
        let text = format!("---\n{frontmatter}\n---\n\nBody.");
        let report = design_system_lint::lint_markdown_document(&text, None, None).unwrap();
        assert!(
            report.diagnostics.iter().any(|d| {
                d.code == "DS-GOV-AI-DISCLOSURE"
                    && d.severity == design_system_lint::LintSeverity::Error
                    && d.message.starts_with(key)
            }),
            "{report:?}"
        );
    }
    let valid = design_system_lint::lint_markdown_document(SOURCE, None, None).unwrap();
    assert!(
        valid
            .diagnostics
            .iter()
            .all(|d| d.code != "DS-GOV-AI-DISCLOSURE"),
        "{valid:?}"
    );
}

#[test]
fn template_can_place_the_disclosure_without_duplicate_markdown_body() {
    use ibis_doc_model::Block;
    let root = tempfile::tempdir().unwrap();
    let design_system = root.path().join("DesignSystems/disclosure");
    std::fs::create_dir_all(&design_system).unwrap();
    std::fs::write(design_system.join("tokens.yaml"), "name: disclosure\n").unwrap();
    let body_text = |blocks: &[Block]| {
        blocks
            .iter()
            .filter_map(|block| match block {
                Block::Paragraph(p) => Some(p.text()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    for placement in ["cover", "colophon", "footer"] {
        std::fs::write(
            design_system.join("styles.yaml"),
            format!("document:\n  ai_disclosure_placement: {placement}\n"),
        )
        .unwrap();
        let input = SOURCE.replacen(
            "---\n",
            "---\ndesign_system: disclosure\ndoc_template: guideline\nlang: ja\n",
            1,
        );
        let opened = markdown::open_markdown_with_design_system_dirs(
            input.into_bytes(),
            Some(root.path()),
            None,
        )
        .unwrap();
        let flow = opened.presentation.flow.as_ref().unwrap();
        let (body, footer) = (body_text(&flow.body), body_text(&flow.footer));
        if placement == "footer" {
            assert!(footer.contains("一部にAIを使用"), "{footer}");
            assert!(!body.contains("一部にAIを使用"), "{body}");
        } else {
            assert!(
                body.contains("一部にAIを使用 — AI drafted this"),
                "{placement}: {body}"
            );
            assert!(!footer.contains("一部にAIを使用"), "{footer}");
        }
        let restored = markdown::export_markdown(flow, &opened.presentation.media);
        assert!(!restored.contains("一部にAIを使用"), "{restored}");
        assert!(restored.contains("aiDisclosureNote:"), "{restored}");
    }
}
