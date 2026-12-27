// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Explicit PUP font selection without changing document text.
use gpui_kit::{SharedString, TextRun, TextSystem};
#[cfg(test)]
use std::ops::Range;
use crate::shell::variant_input::{Face, GJ_FAMILIES};

#[derive(Default)]
pub(crate) struct PupFonts {
    compatibility: Option<Face>,
    administrative: Option<Face>,
}
impl PupFonts {
    fn discover_from(ts: &TextSystem) -> Self {
        Self {
            compatibility: Face::find(ts, &["Ibis PUP Alias Test"]),
            administrative: Face::find(ts, GJ_FAMILIES),
        }
    }
    fn family(&self, ts: &TextSystem, run_family: &str, c: char) -> Option<SharedString> {
        let cp = c as u32;
        if !(0x100000..=0x10fffd).contains(&cp) {
            return None;
        }
        // If the run's own family belongs to a composite family (e.g. Bunsen Mincho / Gothic),
        // keep MJ/combining PUPs on its own primary face and route missing GJ PUPs to its own
        // matching GJ companion face so serif/sans design stays consistent.
        let gj_candidates = ibis_office_render::composite_fonts::gj_companions_for_primary(run_family);
        if !gj_candidates.is_empty() {
            if let Some(primary) = Face::find(ts, &[run_family])
                && primary.has(c)
            {
                return None;
            }
            let refs: Vec<&str> = gj_candidates.iter().map(String::as_str).collect();
            if let Some(gj) = Face::find(ts, &refs)
                && gj.has(c)
            {
                return Some(gj.family);
            }
        }
        // The compatibility face also holds combining-sequence PUPs outside
        // the Han range. Give it priority only for entries in its actual cmap.
        self.compatibility
            .as_ref()
            .filter(|f| f.has(c))
            .or_else(|| {
                (!(0x101000..=0x104295).contains(&cp))
                    .then(|| self.administrative.as_ref().filter(|f| f.has(c)))
                    .flatten()
            })
            .map(|f| f.family.clone())
    }
}
/// Local opt-in: Plane 16 PUA has no universal meaning. Restart after changing
/// fonts or this setting, since the sheet caches shaped lines.
pub(crate) fn enabled() -> bool {
    #[cfg(not(target_family = "wasm"))]
    {
        std::env::var_os("IBIS_ADMIN_PUP_MODE").is_some_and(|v| v == "1")
    }
    #[cfg(target_family = "wasm")]
    {
        false
    }
}

pub(crate) fn runs(ts: &TextSystem, text: &str, original: &[TextRun]) -> Vec<TextRun> {
    if !enabled()
        || !text
            .chars()
            .any(|c| (0x100000..=0x10fffd).contains(&(c as u32)))
    {
        return original.to_vec();
    }
    let fonts = PupFonts::discover_from(ts);
    split_runs(text, original, |run_family, c| fonts.family(ts, run_family, c))
}

fn split_runs(
    text: &str,
    original: &[TextRun],
    family: impl Fn(&str, char) -> Option<SharedString>,
) -> Vec<TextRun> {
    let mut result: Vec<TextRun> = Vec::new();
    let mut offset: usize = 0;
    for run in original {
        let Some(end) = offset.checked_add(run.len) else {
            return original.to_vec();
        };
        let Some(part) = text.get(offset..end) else {
            return original.to_vec();
        };
        for (at, c) in part.char_indices() {
            let followed_by_selector = text[offset + at + c.len_utf8()..]
                .chars()
                .next()
                .is_some_and(|v| matches!(v as u32, 0xfe00..=0xfe0f | 0xe0100..=0xe01ef));
            let mut next = run.clone();
            next.len = c.len_utf8();
            if !followed_by_selector {
                if let Some(name) = family(&run.font.family, c) {
                    next.font.family = name;
                }
            }
            if let Some(last) = result.last_mut() {
                let mut comparable = next.clone();
                comparable.len = last.len;
                if *last == comparable {
                    last.len += next.len;
                    continue;
                }
            }
            result.push(next);
        }
        offset = end;
    }
    if offset != text.len() {
        return original.to_vec();
    }
    result
}

#[cfg(test)]
fn display(
    text: &str,
    compat: impl Fn(char) -> Option<SharedString>,
    admin: impl Fn(char) -> Option<SharedString>,
) -> (String, Vec<(Range<usize>, SharedString)>) {
    let mut output = String::new();
    let mut out = Vec::new();
    for c in text.chars() {
        let cp = c as u32;
        let pup = (0x100000..=0x10fffd).contains(&cp);
        let family = if (0x101000..=0x104295).contains(&cp) {
            compat(c)
        } else if pup {
            compat(c).or_else(|| admin(c))
        } else {
            None
        };
        if pup && family.is_none() {
            // A PUA codepoint can mean something different in a different font.
            // Do not display an unrelated glyph as if it were administrative.
            output.push_str(&format!("⟦U+{cp:04X}⟧"));
        } else {
            let start = output.len();
            output.push(c);
            if let Some(family) = family {
                out.push((start..output.len(), family));
            }
        }
    }
    (output, out)
}

#[cfg(test)]
mod tests {
    use super::{display, split_runs};
    use gpui_kit::{TextRun, font};
    #[test]
    fn splits_without_changing_utf8_or_decorations() {
        let text = "A\u{101000}高\u{10de92}Z";
        let first = TextRun {
            len: "A\u{101000}".len(),
            font: font("source"),
            ..Default::default()
        };
        let second = TextRun {
            len: "高\u{10de92}Z".len(),
            font: font("other"),
            underline: Some(Default::default()),
            ..Default::default()
        };
        let result = split_runs(text, &[first, second], |_, c| match c {
            '\u{101000}' => Some("compat".into()),
            '\u{10de92}' => Some("admin".into()),
            _ => None,
        });
        let mut pos = 0;
        let spans: Vec<_> = result
            .iter()
            .map(|r| {
                let start = pos;
                pos += r.len;
                (
                    &text[start..pos],
                    r.font.family.as_ref(),
                    r.underline.is_some(),
                )
            })
            .collect();
        assert_eq!(
            spans,
            vec![
                ("A", "source", false),
                ("\u{101000}", "compat", false),
                ("高", "other", true),
                ("\u{10de92}", "admin", true),
                ("Z", "other", true)
            ]
        );
        assert_eq!(pos, text.len());
    }
    #[test]
    fn keeps_mj_pup_on_bunsen_primary_and_routes_gj_pup_to_matching_style() {
        let text = "漢\u{101000}\u{10de92}漢\u{101000}\u{10de92}";
        let mincho = TextRun {
            len: "漢\u{101000}\u{10de92}".len(),
            font: font("Bunsen Mincho"),
            ..Default::default()
        };
        let gothic = TextRun {
            len: "漢\u{101000}\u{10de92}".len(),
            font: font("Bunsen Gothic"),
            ..Default::default()
        };
        let result = split_runs(text, &[mincho, gothic], |run_family, c| match (run_family, c) {
            // MJ PUP is already in the Bunsen primary face -> None keeps the primary face.
            ("Bunsen Mincho" | "Bunsen Gothic", '\u{101000}') => None,
            // GJ PUP routes to the matching serif/sans GJ companion face.
            ("Bunsen Mincho", '\u{10de92}') => Some("Bunsen Mincho GJ Face".into()),
            ("Bunsen Gothic", '\u{10de92}') => Some("Bunsen Gothic GJ Face".into()),
            _ => None,
        });
        let mut pos = 0;
        let spans: Vec<_> = result
            .iter()
            .map(|r| {
                let start = pos;
                pos += r.len;
                (&text[start..pos], r.font.family.as_ref())
            })
            .collect();
        assert_eq!(
            spans,
            vec![
                ("漢\u{101000}", "Bunsen Mincho"),
                ("\u{10de92}", "Bunsen Mincho GJ Face"),
                ("漢\u{101000}", "Bunsen Gothic"),
                ("\u{10de92}", "Bunsen Gothic GJ Face"),
            ]
        );
    }
    #[test]
    fn leaves_invalid_boundaries_and_variation_sequences_untouched() {
        let text = "\u{101000}\u{e0100}";
        let run = TextRun {
            len: text.len(),
            font: font("original"),
            ..Default::default()
        };
        assert_eq!(
            split_runs(text, &[run.clone()], |_, c| (c == '\u{101000}')
                .then(|| "target".into())),
            vec![run.clone()]
        );
        let bad = TextRun { len: 1, ..run };
        assert_eq!(
            split_runs(text, &[bad.clone()], |_, _| Some("target".into())),
            vec![bad]
        );
    }
    #[test]
    fn chooses_only_known_pups_and_keeps_original_offsets() {
        let text = "A\u{101000}高\u{10de92}\u{101001}\u{f0000}";
        let (rendered, spans) = display(
            text,
            |c| (c == '\u{101000}').then(|| "compat".into()),
            |c| (c == '\u{10de92}').then(|| "admin".into()),
        );
        assert_eq!(spans.len(), 2);
        assert_eq!(&rendered[spans[0].0.clone()], "\u{101000}");
        assert_eq!(spans[0].1.as_ref(), "compat");
        assert_eq!(&rendered[spans[1].0.clone()], "\u{10de92}");
        assert_eq!(spans[1].1.as_ref(), "admin");
    }
    #[test]
    fn untrusted_or_missing_pua_is_shown_as_codepoint() {
        let (rendered, spans) = display("x\u{101000}y\u{10de92}", |_| None, |_| None);
        assert_eq!(rendered, "x⟦U+101000⟧y⟦U+10DE92⟧");
        assert!(spans.is_empty());
    }
    #[test]
    fn combining_pup_uses_compatibility_face_by_coverage() {
        let (text, spans) = display(
            "x\u{10022a}\u{10de92}",
            |c| (c == '\u{10022a}').then(|| "compat".into()),
            |c| (c == '\u{10de92}').then(|| "admin".into()),
        );
        assert_eq!(text, "x\u{10022a}\u{10de92}");
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].1.as_ref(), "compat");
        assert_eq!(spans[1].1.as_ref(), "admin");
    }
}
