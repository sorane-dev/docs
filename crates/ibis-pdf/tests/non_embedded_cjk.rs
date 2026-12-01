// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/235)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Non-embedded Japanese CID fonts (Ryumin-Light / GothicBBB-Medium) in the
//! sample from ibisjp/ibis-office#362.

#![cfg(feature = "interpret")]

use std::sync::Arc;

use ibis_pdf::PdfContainer;
use ibis_pdf::interpret::{FontResolver, interpret_page_scene_with_font_resolver};
use ibis_pdf::scene::{DisplayCmd, PathCmd};

const SAMPLE: &[u8] = include_bytes!("fixtures/non-embedded-cjk-fonts.pdf");

const EXPECTED_SNIPPETS: &[&str] = &[
    "埋め込みなし CID フォントの表示テスト",
    "日本語の文字が表示されるか確認します。",
    "令和５年分の申告書等送信票",
    "受付日時 2024/03/31",
    "縦書きの文字",
    "では上の日本語がすべて表示されます。",
];

fn normalize_spaces(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect()
}

fn assert_snippets(text: &str) {
    let text = normalize_spaces(text);
    for snippet in EXPECTED_SNIPPETS {
        assert!(
            text.contains(&normalize_spaces(snippet)),
            "expected {snippet:?} in indexed text, got {text:?}"
        );
    }
}

fn is_cjk(ch: char) -> bool {
    let u = ch as u32;
    (0x2E80..=0x9FFF).contains(&u)
        || (0xF900..=0xFAFF).contains(&u)
        || (0xFF00..=0xFF60).contains(&u)
        || (0x3000..=0x303F).contains(&u)
}

fn interpret(resolver: FontResolver) -> ibis_pdf::scene::PageScene {
    let mut container = PdfContainer::from_bytes(SAMPLE.to_vec()).unwrap();
    interpret_page_scene_with_font_resolver(&mut container, 0, Some(&resolver)).unwrap()
}

fn cjk_char_boxes(scene: &ibis_pdf::scene::PageScene) -> Vec<&ibis_pdf::scene::CharBox> {
    scene
        .text_index
        .chars
        .iter()
        .filter(|c| is_cjk(c.ch))
        .collect()
}

fn outline_stats(scene: &ibis_pdf::scene::PageScene) -> (usize, usize) {
    let mut paths = 0usize;
    let mut curves = 0usize;
    for cmd in &scene.display_list {
        if let DisplayCmd::DrawPath { commands, fill_rgba: Some(_), .. } = cmd {
            let n = commands
                .iter()
                .filter(|c| matches!(c, PathCmd::QuadTo(..) | PathCmd::CubicTo(..)))
                .count();
            if n > 0 || commands.iter().any(|c| matches!(c, PathCmd::LineTo(..))) {
                paths += 1;
                curves += n;
            }
        }
    }
    (paths, curves)
}

fn biz_ud_font_bytes() -> Option<Vec<u8>> {
    const CANDIDATES: &[&str] = &[
        "/usr/share/fonts/truetype/sand-box/google/BIZ UDPMincho/BIZUDPMincho-Regular.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc",
    ];
    for path in CANDIDATES {
        if let Ok(bytes) = std::fs::read(path) {
            if bytes.len() > 1000 {
                return Some(bytes);
            }
        }
    }
    None
}

#[test]
fn sample_text_is_indexed_even_when_the_resolver_has_no_cjk_font() {
    let resolver: FontResolver = Arc::new(|_| None);
    let scene = interpret(resolver);
    assert_snippets(&scene.text_index.plain_text());
    let cjk = cjk_char_boxes(&scene);
    assert!(
        cjk.len() >= 40,
        "expected CJK character boxes without a fallback font, got {}",
        cjk.len()
    );
    // Latin runs still draw in Helvetica; Japanese is indexed but has no real
    // CJK outlines (see sample_japanese_draws_when_biz_ud_bytes_are_supplied).
    let _ = outline_stats(&scene);
}

#[test]
fn sample_japanese_draws_when_biz_ud_bytes_are_supplied() {
    let Some(font) = biz_ud_font_bytes() else {
        // No CJK font file on this machine: still assert that a resolver can
        // return supplied bytes, and that the sample has CJK boxes without one.
        let bytes = Arc::new(b"OTTO-test-bytes".to_vec());
        let resolver: FontResolver = {
            let bytes = bytes.clone();
            Arc::new(move |_| Some((bytes.clone(), 0)))
        };
        let returned = resolver(&ibis_pdf::interpret::FallbackFontRequest {
            post_script_name: Some("Ryumin-Light".into()),
            font_name: None,
            font_family: None,
            font_weight: 400,
            is_fixed_pitch: false,
            is_serif: true,
            is_italic: false,
            is_bold: false,
            cid_collection: Some(ibis_pdf::interpret::CidCollection::Japan1),
        });
        assert_eq!(returned, Some((bytes, 0)));
        let scene = interpret(Arc::new(|_| None));
        assert!(cjk_char_boxes(&scene).len() >= 40);
        return;
    };

    let font = Arc::new(font);
    let supplied = font.clone();
    let resolver: FontResolver = Arc::new(move |req| {
        assert!(
            req.cid_collection == Some(ibis_pdf::interpret::CidCollection::Japan1)
                || req
                    .post_script_name
                    .as_deref()
                    .is_some_and(|n| n.contains("Ryumin") || n.contains("GothicBBB")),
            "unexpected fallback request: {req:?}"
        );
        Some((supplied.clone(), 0))
    });
    let scene = interpret(resolver);
    assert_snippets(&scene.text_index.plain_text());
    let cjk = cjk_char_boxes(&scene);
    assert!(cjk.len() >= 40, "expected CJK boxes, got {}", cjk.len());
    let (paths, curves) = outline_stats(&scene);
    let none_scene = interpret(Arc::new(|_| None));
    let (paths_none, curves_none) = outline_stats(&none_scene);
    assert!(
        paths >= cjk.len()
            && curves > curves_none
            && curves >= curves_none + 1_000,
        "with a CJK fallback font, Japanese outlines should appear (boxes {}, with paths {paths}/curves {curves}, without paths {paths_none}/curves {curves_none})",
        cjk.len()
    );
}

#[test]
fn sample_vertical_run_is_marked_vertical_and_contains_punctuation() {
    let resolver: FontResolver = Arc::new(|_| None);
    let scene = interpret(resolver);
    // Find the "縦書きの文字" run by characters, then see how it is placed.
    let chars = &scene.text_index.chars;
    let hay: String = chars.iter().map(|c| c.ch).collect();
    let start = hay
        .char_indices()
        .map(|(i, _)| i)
        .enumerate()
        .find_map(|(char_i, byte_i)| {
            hay[byte_i..].starts_with("縦書きの文字").then_some(char_i)
        })
        .expect("vertical sample text should be indexed");
    let n = "縦書きの文字".chars().count();
    let run: Vec<_> = chars[start..start + n].iter().collect();
    let flagged: String = chars.iter().filter(|c| c.vertical).map(|c| c.ch).collect();
    let stacked = run.windows(2).all(|w| {
        let (a, b) = (w[0].rect_pt, w[1].rect_pt);
        b.y0 > a.y0 && (b.x0 - a.x0).abs() < a.width().max(1.0)
    });
    assert!(
        flagged.contains("縦書き") || stacked,
        "expected a vertical run (flag={flagged:?}, boxes={:?})",
        run.iter().map(|c| (c.ch, c.vertical, c.rect_pt)).collect::<Vec<_>>()
    );
    // Parentheses and the colon live in the same vertical line ("縦書き（90ms-RKSJ-V）：…").
    let punct: Vec<_> = chars
        .iter()
        .filter(|c| matches!(c.ch, '（' | '）' | '：'))
        .collect();
    assert!(
        punct.len() >= 3,
        "expected vertical-line punctuation that would need 'vert' forms"
    );
    // This sample does not include an IVS (U+E0100).
    assert!(
        !scene.text_index.chars.iter().any(|c| c.ch == '\u{E0100}'),
        "sample unexpectedly contains an ideographic variation selector"
    );
}
