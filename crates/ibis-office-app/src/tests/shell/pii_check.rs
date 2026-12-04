// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! GitHub issue #246: 校閲 > 個人情報の消し忘れの検査… (`review.pii-check`) on the three screens: a menu line that runs `ibis_formats::pii_preflight` over the open document and
//! shows what it found in a message box.

use super::Scenario;
use crate::shell::chrome::MenuEntry;
use ibis_doc_model::Command;

pub(crate) fn all() -> Vec<(&'static str, fn())> {
    vec![
        ("shell::pii_check_is_a_review_line_on_the_three_screens", is_in_every_review_menu),
        ("shell::pii_check_lists_notes_hidden_slides_and_numbers_of_a_presentation", presentation_findings),
        ("shell::pii_check_says_so_when_a_workbook_is_clean", clean_workbook),
        ("shell::pii_check_takes_out_notes_comments_and_hidden_slides_and_undoes", remove_and_undo),
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        ("shell::submission_copy_reviews_the_prepared_docx", submission_copy_reviews_the_prepared_docx),
    ]
}

fn has_item(entries: &[MenuEntry], id: &str) -> bool {
    entries.iter().any(|e| match e {
        MenuEntry::Item(i) => i.id == id,
        MenuEntry::Submenu(s) => has_item(&s.items, id),
        _ => false,
    })
}

/// Every screen's menus have the line (it is placed by the menu table), and choosing it opens the message box.
fn is_in_every_review_menu() {
    for file in ["test/editing/docx-report.docx", "test/editing/xlsx-compatibility-v1.xlsx", "test/benchmark/earnings-presentation.pptx"] {
        let mut s = Scenario::open(file);
        let found = s.with(|e, _| e.menu_bar_menus().menus.iter().any(|(_, entries)| has_item(entries, "review.pii-check")));
        assert!(found, "{file}: 校閲 has the PII check");
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        {
            let submission_copy = s.with(|e, _| {
                e.menu_bar_menus().menus.iter().any(|(_, entries)| has_item(entries, "submission-copy.title"))
            });
            assert_eq!(submission_copy, !file.ends_with(".pptx"), "{file}: submission copy menu");
        }
        s.menu("review.pii-check");
        assert!(s.with(|e, _| e.alert.is_some() || e.ask.is_some()), "{file}: the check shows its answer in a message box");
    }
}

/// A slide's notes, a hidden slide and a 12-digit number in a text box are each a line of the message.
fn presentation_findings() {
    let mut s = Scenario::open("test/editing/pptx-plan.pptx");
    s.update(|e, _, cx| {
        let slide = e.current_slide;
        e.run(vec![Command::SetNotes { slide, notes: "患者 山田太郎".into() }], cx);
    });
    let (message, count) = s.with(|e, _| e.pii_check_message());
    assert!(count >= 1, "the notes are found: {message}");
    assert!(message.contains("ノート"), "the notes are named: {message}");
}

fn clean_workbook() {
    let mut s = Scenario::open("test/editing/xlsx-compatibility-v1.xlsx");
    let (message, count) = s.with(|e, _| e.pii_check_message());
    assert_eq!(count, 0, "{message}");
    assert!(message.contains("見つかりませんでした"), "{message}");
}

/// 取り除く… asks once more; yes takes out the notes as one step, and undo brings them all back.
fn remove_and_undo() {
    let mut s = Scenario::open("test/editing/pptx-plan.pptx");
    let slides_before = s.with(|e, _| e.presentation().slides.len());
    s.update(|e, _, cx| {
        let slide = e.current_slide;
        e.run(vec![Command::SetNotes { slide, notes: "患者 山田太郎".into() }], cx);
    });
    s.menu("review.pii-check");
    assert!(s.with(|e, _| e.ask.is_some()), "the box offers 取り除く…");
    s.update(|e, _, cx| e.answer_ask(true, cx));
    assert!(s.with(|e, _| e.ask.is_some()), "it asks once more before taking anything out");
    let undo_before = s.with(|e, _| e.document.undo_len());
    s.update(|e, _, cx| e.answer_ask(true, cx));
    assert!(s.with(|e, _| e.presentation().slides.iter().all(|x| x.notes.is_empty() && x.comments.is_empty() && !x.hidden)));
    assert_eq!(s.with(|e, _| e.document.undo_len()), undo_before + 1, "one undo step");
    assert!(s.with(|e, _| e.pii_check_message().1) == 0, "nothing is left to find");
    s.update(|e, _, cx| { e.document.undo(); });
    assert!(s.with(|e, _| e.presentation().slides.iter().any(|x| !x.notes.is_empty())), "undo brings the notes back");
    assert_eq!(s.with(|e, _| e.presentation().slides.len()), slides_before);
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn submission_copy_reviews_the_prepared_docx() {
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("saved.docx");
    let bytes = ibis_formats::markdown::import_markdown_to_docx_bytes(
        b"# Submission\n\n[Link label](https://example.invalid/source)\n",
    ).unwrap();
    std::fs::write(&original, &bytes).unwrap();

    let mut s = Scenario::open(original.to_str().unwrap());
    let opened = s.with(|e, _| e.file_path().unwrap());
    review_submission_copy(&mut s);
    s.update(|e, _, cx| e.answer_ask(false, cx));
    assert!(s.with(|e, _| e.ask.is_none() && e.file_path().as_ref() == Some(&opened)));
    assert_eq!(std::fs::read(&opened).unwrap(), bytes);

    review_submission_copy(&mut s);
    s.update(|e, _, cx| e.answer_ask(true, cx));
    let output = directory.path().join("submission.docx");
    s.answer_new_path_prompt(Some(output.clone()));
    for _ in 0..200 {
        if output.exists() { break; }
        s.wait(20);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let copy = ibis_formats::open(std::fs::read(&output).unwrap()).unwrap();
    let markdown = ibis_formats::markdown::export_presentation_to_markdown(&copy.presentation).unwrap();
    assert!(markdown.contains("Link label") && !markdown.contains("example.invalid"));
    assert!(s.with(|e, _| !e.is_dirty() && e.file_path().as_ref() == Some(&opened)));
    assert_eq!(std::fs::read(&opened).unwrap(), bytes);
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn review_submission_copy(s: &mut Scenario) {
    s.menu("submission-copy.title");
    for _ in 0..200 {
        if s.with(|e, _| e.ask.is_some() || e.alert.is_some()) { break; }
        s.wait(20);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    s.with(|e, _| {
        let dialog = e.ask.as_ref().expect("prepared copy reviewed before opening the save picker");
        assert!(dialog.message.contains("saved.docx"));
        assert!(!e.is_dirty());
    });
}
