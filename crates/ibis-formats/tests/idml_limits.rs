// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/249)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use ibis_ooxml::zip::{EntryMeta, Writer};

fn idml(stories: &[usize]) -> Vec<u8> {
    let mut z = Writer::new();
    z.add("mimetype", EntryMeta::new(), b"application/vnd.adobe.indesign-idml-package").unwrap();
    z.add("designmap.xml", EntryMeta::new(), br#"<Document DOMVersion="18.0"/>"#).unwrap();
    for (i, len) in stories.iter().enumerate() {
        let story = format!(
            r#"<idPkg:Story xmlns:idPkg="http://ns.adobe.com/AdobeInDesign/idml/1.0/packaging"><Story><ParagraphStyleRange><CharacterStyleRange><Content>{}</Content></CharacterStyleRange></ParagraphStyleRange></Story></idPkg:Story>"#,
            "a".repeat(*len)
        );
        z.add(&format!("Stories/Story_{i}.xml"), EntryMeta::new(), story.as_bytes()).unwrap();
    }
    z.finish().unwrap()
}

#[test]
fn small_stories_are_read() {
    let summary = ibis_formats::idml::inspect_idml(&idml(&[10, 20])).unwrap();
    assert_eq!(summary.story_count, 2);
}

#[test]
fn a_story_that_expands_past_the_part_limit_is_refused() {
    // About 35 KB of deflate that expands to 33 MiB (one entry may declare up to 4 GiB).
    let data = idml(&[33 << 20]);
    assert!(data.len() < 1 << 20);
    let error = ibis_formats::idml::inspect_idml(&data).err().expect("refused");
    assert!(error.to_string().contains("Story_0.xml"), "{error}");
}

#[test]
fn stories_that_together_expand_past_the_total_limit_are_refused() {
    // Nine stories of 30 MiB each: each is under the part limit, together over the 256 MiB of the package.
    let error = ibis_formats::idml::inspect_idml(&idml(&[30 << 20; 9])).err().expect("refused");
    assert!(error.to_string().contains("Story_"), "{error}");
}
