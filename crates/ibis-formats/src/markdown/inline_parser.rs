// SPDX-License-Identifier: AGPL-3.0-only
use super::*;

// ============================================================================
// Inline parsing
// ============================================================================

pub(super) fn markdown_sequence(name: &str) -> Option<(&'static str, &'static str)> {
    [("equation", "Equation"), ("figure", "Figure"), ("table", "Table")]
        .into_iter()
        .find(|(markdown, _)| name.eq_ignore_ascii_case(markdown))
}

pub(super) fn markdown_bibliography_field(line: &str) -> Option<String> {
    if line == "::: bibliography" {
        return Some("BIBLIOGRAPHY".into());
    }
    let locale = line.strip_prefix("::: bibliography ")?.trim_start();
    locale.parse::<u16>().ok()?;
    Some(format!(r"BIBLIOGRAPHY \l {locale}"))
}

pub(super) fn format_markdown_bibliography(instruction: &str) -> Option<String> {
    let words = ibis_doc_model::flow_command::field_words(instruction);
    let [command, switches @ ..] = words.as_slice() else { return None };
    if !command.eq_ignore_ascii_case("BIBLIOGRAPHY") {
        return None;
    }
    match switches {
        [] => Some("::: bibliography".into()),
        [r"\l", locale] if locale.parse::<u16>().is_ok() => Some(format!("::: bibliography {locale}")),
        _ => None,
    }
}

pub(super) fn generated_bibliography_end(body: &[Block], start: usize) -> Option<usize> {
    for (index, block) in body.iter().enumerate().skip(start) {
        let Block::Paragraph(paragraph) = block else { return None };
        if index != start && paragraph.field_start.is_some() {
            return None;
        }
        if paragraph.field_end {
            return Some(index);
        }
    }
    None
}

/// A run that is not drawn (`w:vanish`) and holds a piece of the text as it was written: a comment, a style element, an anchor tag (K0188). A save writes it back as it was.
pub(super) fn hidden_raw_run(raw: &str, base: &RunFormat) -> FlowRun {
    FlowRun {
        kind: FlowRunKind::Text(raw.to_string()),
        style: FlowRunStyle::default(),
        format: RunFormat { hidden: Some(true), ..base.clone() },
        char_style: None,
        link: None,
        revision: None,
        show_field_code: false,
        field_locked: false,
        control: None,
    }
}

/// Where the inline math that opens just before `after` (the text after its `$`) closes: the byte index of the closing `$` in `after`. The one place that reads inline math (.md files,
/// pasted Markdown and the Markdown view all go through `parse_inlines`), #397:
/// - `$$` is not inline math, and a body of nothing but spaces or tabs is not a formula (`$ $`);
/// - spaces and tabs just inside either `$` are allowed (`$ \alpha $`), as MathJax reads it;
/// - a `\$` inside is the character, not the closing `$` (LaTeX's `\$`);
/// - a `$` followed by a digit does not close (`$20,000 and $30,000` and `$x$1` stay text, as in Pandoc and GitHub).
pub(super) fn inline_math_end(after: &str) -> Option<usize> {
    if after.starts_with('$') {
        return None;
    }
    let mut chars = after.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '$' => {
                if after[at + 1..].starts_with(|d: char| d.is_ascii_digit()) {
                    continue;
                }
                return if after[..at].trim_matches([' ', '\t']).is_empty() { None } else { Some(at) };
            }
            _ => {}
        }
    }
    None
}

pub(super) fn citation_tag(tag: &str) -> bool {
    !tag.is_empty() && tag.bytes().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'_' | b'-' | b'.'))
}

pub(super) fn citation_pages(pages: &str) -> bool {
    let number = |value: &str| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit());
    match pages.split_once(['-', '–']) {
        Some((first, last)) => number(first) && number(last),
        None => number(pages),
    }
}

pub(super) fn markdown_citation_instruction(value: &str) -> Option<String> {
    let mut sources = value.split(';').map(str::trim);
    let mut instruction = String::from("CITATION ");
    instruction.push_str(&markdown_citation_source(sources.next()?)?);
    for source in sources {
        instruction.push_str(r" \m ");
        instruction.push_str(&markdown_citation_source(source)?);
    }
    Some(instruction)
}

pub(super) fn markdown_citation_source(value: &str) -> Option<String> {
    let (source, pages) = value.split_once('#').map_or((value, None), |(source, pages)| (source, Some(pages)));
    let (tag, locale) = source.split_once(':').map_or((source, None), |(tag, locale)| (tag, Some(locale)));
    if !citation_tag(tag) || locale.is_some_and(|value| value.parse::<u16>().is_err())
        || pages.is_some_and(|value| !citation_pages(value))
    {
        return None;
    }
    let mut instruction = tag.to_owned();
    if let Some(locale) = locale {
        instruction.push_str(&format!(r" \l {locale}"));
    }
    if let Some(pages) = pages {
        instruction.push_str(&format!(r#" \p "{pages}""#));
    }
    Some(instruction)
}

pub(super) fn format_markdown_citation<'a>(mut tag: &'a str, switches: &[&'a str]) -> Option<String> {
    let mut marker = String::from("{{cite:");
    let mut start = 0;
    for (index, pair) in switches.chunks(2).enumerate() {
        if let [r"\m", next_tag] = pair {
            let end = index * 2;
            marker.push_str(&format_markdown_citation_source(tag, &switches[start..end])?);
            marker.push(';');
            tag = next_tag;
            start = end + 2;
        }
    }
    marker.push_str(&format_markdown_citation_source(tag, &switches[start..])?);
    marker.push_str("}}");
    Some(marker)
}

pub(super) fn format_markdown_citation_source(tag: &str, switches: &[&str]) -> Option<String> {
    fn unquote(value: &str) -> &str {
        value.strip_prefix('"').and_then(|value| value.strip_suffix('"')).unwrap_or(value)
    }
    let tag = unquote(tag);
    if !citation_tag(tag) {
        return None;
    }
    let mut locale = None;
    let mut pages = None;
    for pair in switches.chunks(2) {
        match pair {
            [r"\l", value] if locale.is_none() && value.parse::<u16>().is_ok() => locale = Some(*value),
            [r"\p", value] if pages.is_none() && citation_pages(unquote(value)) => pages = Some(unquote(value)),
            _ => return None,
        }
    }
    let mut marker = tag.to_owned();
    if let Some(locale) = locale {
        marker.push(':');
        marker.push_str(locale);
    }
    if let Some(pages) = pages {
        marker.push('#');
        marker.push_str(pages);
    }
    Some(marker)
}

pub(super) const PAGE_FIELDS: [(&str, &str); 4] = [
    ("page", "PAGE"),
    ("pages", "NUMPAGES"),
    ("section", "SECTION"),
    ("section-pages", "SECTIONPAGES"),
];

pub(super) fn markdown_page_field(value: &str) -> Option<String> {
    let (name, format) = value.split_once(':').map_or((value, None), |(name, format)| (name, Some(format)));
    if name == "page-ref" {
        let bookmark = format.filter(|name| is_word_bookmark(name))?;
        return Some(format!(r"PAGEREF {bookmark} \h"));
    }
    let (_, command) = PAGE_FIELDS.iter().find(|(label, _)| *label == name)?;
    match format {
        Some(format) if matches!(format, "Arabic" | "ROMAN" | "roman" | "ALPHABETIC" | "alphabetic") => {
            Some(format!(r"{command} \* {format}"))
        }
        None => Some((*command).to_owned()),
        _ => None,
    }
}

pub(super) fn format_markdown_page_field(words: &[&str]) -> Option<String> {
    let command = words.first()?;
    let (label, _) = PAGE_FIELDS.iter().find(|(_, keyword)| keyword.eq_ignore_ascii_case(command))?;
    match words {
        [_] => Some(format!("{{{{field:{label}}}}}")),
        [_, r"\*", format] if matches!(*format, "Arabic" | "ROMAN" | "roman" | "ALPHABETIC" | "alphabetic") => {
            Some(format!("{{{{field:{label}:{format}}}}}"))
        }
        _ => None,
    }
}

pub(super) fn format_markdown_page_ref(bookmark: &str, shown: &str, locked: bool) -> String {
    if !locked && is_word_bookmark(bookmark) {
        format!("{{{{field:page-ref:{bookmark}}}}}")
    } else {
        shown.to_owned()
    }
}

pub(super) fn markdown_inline_field(rest: &str) -> Option<(usize, String)> {
    let field = rest.strip_prefix("{{")?;
    let (token, _) = field.split_once("}}")?;
    let (kind, value) = token.split_once(':')?;
    let instruction = match kind {
        "seq" => format!("SEQ {}", markdown_sequence(value)?.1),
        "ref" if is_word_bookmark(value) => format!("REF {value} \\h"),
        "cite" => markdown_citation_instruction(value)?,
        "field" => markdown_page_field(value)?,
        _ => return None,
    };
    Some((token.len() + 4, instruction))
}

pub(super) fn format_markdown_inline_field(instruction: &str, shown: &str) -> String {
    let words = ibis_doc_model::flow_command::field_words(instruction);
    match words.as_slice() {
        [seq, name] if seq.eq_ignore_ascii_case("SEQ") => {
            markdown_sequence(name).map_or_else(|| shown.to_owned(), |(label, _)| format!("{{{{seq:{label}}}}}"))
        }
        [reference, name, r"\h"] if reference.eq_ignore_ascii_case("REF") && is_word_bookmark(name) => {
            format!("{{{{ref:{name}}}}}")
        }
        [citation, tag, switches @ ..] if citation.eq_ignore_ascii_case("CITATION") => {
            format_markdown_citation(tag, switches).unwrap_or_else(|| shown.to_owned())
        }
        _ => format_markdown_page_field(&words).unwrap_or_else(|| shown.to_owned()),
    }
}

pub(super) fn link_format(base: &RunFormat) -> RunFormat {
    let mut format = base.clone();
    format.color.get_or_insert(Rgb(0x0563C1));
    format.underline.get_or_insert(true);
    format
}

pub(super) struct MarkdownLink {
    pub(super) source: String,
    pub(super) link: Link,
}

pub(super) struct MarkdownReferenceImage {
    pub(super) source: String,
    pub(super) format: MediaFormat,
    pub(super) data: Arc<[u8]>,
    pub(super) alt_text: ibis_doc_model::AltText,
}

pub(super) fn markdown_reference_image_label(source: &str) -> Option<&str> {
    let after = source.strip_prefix("![")?;
    let close = find_matching_bracket(after)?;
    Some(&source[..close + 3])
}

pub(super) fn collect_markdown_links<'a>(
    source: &'a str,
    ctx: &mut ParseContext<'_>,
) -> std::borrow::Cow<'a, str> {
    use pulldown_cmark::{Event, LinkType, Options, Parser, Tag};

    if !source.contains('[') {
        return source.into();
    }
    let parser = Parser::new_ext(source, Options::ENABLE_TABLES | Options::ENABLE_FOOTNOTES | Options::ENABLE_MATH);
    let mut parser = parser.into_offset_iter();
    let mut references = 0;
    let mut unsupported_reference = false;
    let mut nested_reference_line = None;
    for (event, span) in parser.by_ref() {
        let (image, link_type, dest_url, title) = match event {
            Event::Start(Tag::Link { link_type, dest_url, title, .. }) => (false, link_type, dest_url, title),
            Event::Start(Tag::Image { link_type, dest_url, title, .. }) => (true, link_type, dest_url, title),
            _ => continue,
        };
        let reference = matches!(link_type, LinkType::Reference | LinkType::Collapsed | LinkType::Shortcut);
        let start = span.start;
        let mut end = span.end;
        if link_type == LinkType::Collapsed && !source[start..end].ends_with("[]") && source[end..].starts_with("[]") {
            end += 2;
        }
        let raw = &source[start..end];
        if image {
            if !reference {
                continue;
            }
            let label = (!raw.contains(['\r', '\n']) && !raw.starts_with("![[") && !source[..start].ends_with('['))
                .then(|| markdown_reference_image_label(raw)).flatten();
            let Some(key) = label else {
                unsupported_reference = true;
                continue;
            };
            let candidates = ctx.reference_images.entry(key.to_owned()).or_default();
            if candidates.iter().any(|entry| entry.source == raw) {
                continue;
            }
            let Some((format, data)) = decode_data_uri_image(&dest_url)
                .or_else(|| load_local_image(&dest_url, ctx.base_dir))
            else {
                unsupported_reference = true;
                continue;
            };
            // Keep the label in inline image context, even if it starts with a block marker.
            let inline_image = format!("{key}(about:blank)");
            let mut description = String::new();
            for event in Parser::new(&inline_image) {
                match event {
                    Event::Text(text) | Event::Code(text) => description.push_str(&text),
                    Event::SoftBreak | Event::HardBreak => description.push(' '),
                    _ => {}
                }
            }
            candidates.push(MarkdownReferenceImage {
                source: raw.to_owned(),
                format,
                data: data.into(),
                alt_text: ibis_doc_model::AltText { title: title.into_string(), description },
            });
            references += 1;
            continue;
        }
        let label = raw.strip_prefix('[').and_then(|after| {
            find_matching_bracket(after).map(|close| &raw[..close + 2])
        });
        let Some(label) = label.filter(|_| !raw.contains(['\r', '\n']) && !raw.starts_with("[[")) else {
            unsupported_reference |= reference;
            continue;
        };
        if reference {
            let line_start = source[..start].rfind('\n').map_or(0, |pos| pos + 1);
            let prefix = &source[line_start..start];
            let mut depth = 0usize;
            let mut escaped = false;
            for ch in prefix.chars() {
                if escaped {
                    escaped = false;
                    continue;
                }
                match ch {
                    '\\' => escaped = true,
                    '[' => depth += 1,
                    ']' => depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
            if depth > 0 {
                nested_reference_line = Some(line_start);
            }
            if nested_reference_line == Some(line_start) {
                unsupported_reference = true;
                continue;
            }
        }
        if reference && (
            label[1..label.len() - 1].contains('[')
                || source[..start].ends_with(['[', '!', '*', '_'])
                || (title.is_empty() && dest_url.contains(|ch: char| ch.is_whitespace() || matches!(ch, '(' | ')' | '<' | '>' | '\\')))
        ) {
            unsupported_reference = true;
            continue;
        }
        if !reference && !(link_type == LinkType::Inline && !title.is_empty()) {
            continue;
        }

        if reference {
            references += 1;
        }
        let link = if let Some(anchor) = dest_url.strip_prefix('#') {
            Link::Anchor(anchor.to_owned())
        } else {
            Link::Url(dest_url.into_string())
        };
        let link = if title.is_empty() { link } else { link.with_title(title.into_string()) };
        let candidates = ctx.markdown_links.entry(label.to_owned()).or_default();
        if !candidates.iter().any(|entry| entry.source == raw) {
            candidates.push(MarkdownLink { source: raw.to_owned(), link });
        }
    }
    for candidates in ctx.markdown_links.values_mut() {
        candidates.sort_by_key(|entry| std::cmp::Reverse(entry.source.len()));
    }
    for candidates in ctx.reference_images.values_mut() {
        candidates.sort_by_key(|entry| std::cmp::Reverse(entry.source.len()));
    }

    // Keep definitions if an unsupported reference may still use them.
    if references == 0 || unsupported_reference {
        return source.into();
    }
    let mut definitions: Vec<_> = parser.reference_definitions().iter().filter_map(|(_, definition)| {
        let span = &definition.span;
        let start = source[..span.start].rfind('\n').map_or(0, |pos| pos + 1);
        let end = source[span.end..].find('\n').map_or(source.len(), |pos| span.end + pos);
        (source[start..span.start].trim().is_empty() && source[span.end..end].trim().is_empty())
            .then_some(start..end)
    }).collect();
    definitions.sort_unstable_by_key(|span| span.start);
    let mut output = String::with_capacity(source.len());
    let mut end = 0;
    for span in definitions {
        if span.start >= end {
            output.push_str(&source[end..span.start]);
            end = span.end;
        }
    }
    output.push_str(&source[end..]);
    output.into()
}

pub(super) const MARKDOWN_ESCAPED_PUNCTUATION_STYLE: &str = "IbisMarkdownEscapedPunctuation";

pub(super) fn markdown_literal_punctuation(character: char, format: &RunFormat, ctx: &mut ParseContext<'_>) -> FlowRun {
    ctx.styles.styles.entry(MARKDOWN_ESCAPED_PUNCTUATION_STYLE.to_owned()).or_insert_with(|| FlowStyle {
        name: "Markdown escaped punctuation".to_owned(),
        kind: StyleKind::Character,
        ..FlowStyle::default()
    });
    let mut run = FlowRun::new(FlowRunKind::Text(character.to_string()), FlowRunStyle::default());
    run.format = format.clone();
    run.char_style = Some(MARKDOWN_ESCAPED_PUNCTUATION_STYLE.to_owned());
    run
}

pub(super) const MARKDOWN_LINK_START_STYLE: &str = "IbisMarkdownLinkStart";
pub(super) const MARKDOWN_EMPTY_LINK: u8 = 16;
pub(super) const MARKDOWN_HTML_LINK: u8 = 32;
pub(super) const MARKDOWN_INLINE_HTML_STYLE: &str = "IbisMarkdownInlineHtml";
pub(super) const MARKDOWN_EMPTY_LINK_TEXT: &str = "\u{200b}";

pub(super) fn markdown_link_start(style: Option<&str>) -> Option<u8> {
    style?.strip_prefix(MARKDOWN_LINK_START_STYLE)?.parse::<u8>().ok().filter(|flags| *flags < 64)
}

pub(super) fn apply_markdown_link(runs: &mut Vec<FlowRun>, link: Link, base: &RunFormat, previous: Option<&FlowRun>, ctx: &mut ParseContext<'_>) {
    let empty = runs.is_empty();
    if empty {
        let mut run = FlowRun::new(FlowRunKind::Text(MARKDOWN_EMPTY_LINK_TEXT.to_owned()), FlowRunStyle::default());
        run.format = link_format(base);
        runs.push(run);
    }
    if let Some(first) = runs.first_mut() {
        // Record emphasis inherited from outside the label separately.
        let flags = u8::from(base.bold == Some(true))
            | (u8::from(base.italic == Some(true)) << 1)
            | (u8::from(first.char_style.as_deref() == Some(MARKDOWN_ESCAPED_PUNCTUATION_STYLE)) << 2)
            | if empty { MARKDOWN_EMPTY_LINK } else { 0 }
            | if first.char_style.as_deref() == Some(MARKDOWN_INLINE_HTML_STYLE) { MARKDOWN_HTML_LINK } else { 0 };
        // A distinct first run keeps two adjacent links to the same address separate.
        let alternate = previous.and_then(|run| markdown_link_start(run.char_style.as_deref())) == Some(flags);
        let id = format!("{MARKDOWN_LINK_START_STYLE}{}", flags | (u8::from(alternate) << 3));
        ctx.styles.styles.entry(id.clone()).or_insert_with(|| FlowStyle {
            name: id.clone(),
            kind: StyleKind::Character,
            ..FlowStyle::default()
        });
        first.char_style = Some(id);
    }
    for run in runs {
        run.link = Some(link.clone());
    }
}

pub(super) fn append_markdown_html_runs(source: &str, format: &RunFormat, ctx: &mut ParseContext<'_>, runs: &mut Vec<FlowRun>) {
    ctx.styles.styles.entry(MARKDOWN_INLINE_HTML_STYLE.to_owned()).or_insert_with(|| FlowStyle {
        name: "Markdown inline HTML".to_owned(),
        kind: StyleKind::Character,
        ..FlowStyle::default()
    });
    let mut push = |kind| {
        let mut run = FlowRun::new(kind, FlowRunStyle::default());
        run.format = format.clone();
        run.char_style = Some(MARKDOWN_INLINE_HTML_STYLE.to_owned());
        runs.push(run);
    };
    for (index, line) in source.split('\n').enumerate() {
        if index != 0 {
            push(FlowRunKind::LineBreak);
        }
        if !line.is_empty() {
            push(FlowRunKind::Text(line.to_owned()));
        }
    }
}

#[derive(Default)]
pub(super) struct MarkdownInlineRanges {
    pub(super) emphasis: HashMap<usize, (usize, Option<usize>)>,
    pub(super) code: BTreeMap<usize, (usize, String)>,
    pub(super) literal: HashMap<usize, usize>,
    pub(super) html: HashMap<usize, usize>,
    pub(super) links: BTreeMap<usize, (usize, String, String)>,
    pub(super) images: HashMap<usize, (usize, String, ibis_doc_model::AltText)>,
}

pub(super) fn is_cjk_char(c: char) -> bool {
    matches!(
        c as u32,
        0x3040..=0x309F
            | 0x30A0..=0x30FF
            | 0x31F0..=0x31FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFF66..=0xFF9F
    )
}

pub(super) fn is_cjk_opening_punct(c: char) -> bool {
    matches!(
        c,
        '「' | '『' | '（' | '【' | '〔' | '〈' | '《' | '〝' | '“' | '‘' | '(' | '[' | '{' | '"' | '\''
    )
}

fn is_cjk_closing_punct(c: char) -> bool {
    matches!(
        c,
        '」' | '』' | '）' | '】' | '〕' | '〉' | '》' | '〟' | '”' | '’' | ')' | ']' | '}' | '"' | '\'' | '！' | '？' | '!' | '?' | '。' | '．' | '.'
    )
}

/// Build `"x " + text` with synthetic ASCII spaces around `*` runs where strict
/// CommonMark flanking rules fail for CJK text adjacent to opening/closing
/// punctuation (e.g. `日本語**「太字」**テスト` or `**申請書（様式第1号）**を提出`),
/// returning both the normalized string and a byte-offset table mapping each
/// byte index in the normalized string back to the original byte index in `text`.
pub(super) fn cjk_friendly_inline_with_map(text: &str) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(text.len() + 16);
    let mut map = Vec::with_capacity(text.len() + 17);
    // Force inline context, even for a label starting with a block marker.
    out.push_str("x ");
    map.push(0);
    map.push(0);

    if !text.contains('*') {
        out.push_str(text);
        map.extend(0..=text.len());
        return (out, map);
    }

    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Copy backtick code spans verbatim so `*` inside code is untouched.
        if bytes[i] == b'`' {
            let tick_start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let tick_len = i - tick_start;
            let mut close = None;
            let mut j = i;
            while j < bytes.len() {
                if bytes[j] == b'`' {
                    let s = j;
                    while j < bytes.len() && bytes[j] == b'`' {
                        j += 1;
                    }
                    if j - s == tick_len {
                        close = Some(j);
                        break;
                    }
                } else {
                    j += 1;
                }
            }
            let end = close.unwrap_or(i);
            out.push_str(&text[tick_start..end]);
            for idx in tick_start..end {
                map.push(idx);
            }
            i = end;
            continue;
        }

        if bytes[i] == b'*' {
            let run_start = i;
            while i < bytes.len() && bytes[i] == b'*' {
                i += 1;
            }
            let run_end = i;
            let prev_char = text[..run_start].chars().next_back();
            let next_char = text[run_end..].chars().next();

            if prev_char.is_some_and(is_cjk_char) && next_char.is_some_and(is_cjk_opening_punct) {
                out.push(' ');
                map.push(run_start);
            }
            out.push_str(&text[run_start..run_end]);
            for idx in run_start..run_end {
                map.push(idx);
            }
            if prev_char.is_some_and(is_cjk_closing_punct) && next_char.is_some_and(is_cjk_char) {
                out.push(' ');
                map.push(run_end);
            }
            continue;
        }

        let ch = text[i..].chars().next().unwrap();
        let ch_len = ch.len_utf8();
        out.push(ch);
        for idx in i..i + ch_len {
            map.push(idx);
        }
        i += ch_len;
    }
    map.push(text.len());
    (out, map)
}

pub(super) fn markdown_inline_ranges(text: &str) -> MarkdownInlineRanges {
    use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};
    let mut ranges = MarkdownInlineRanges::default();
    if !text.contains(['*', '_', '`', '[', '<']) {
        return ranges;
    }
    let (inline, map) = cjk_friendly_inline_with_map(text);
    let mut stack = Vec::new();
    let mut outer = None;
    let mut images = Vec::new();
    for (event, span) in Parser::new(&inline).into_offset_iter() {
        match event {
            Event::Start(tag @ (Tag::Strong | Tag::Emphasis)) => {
                let delimiter = if tag == Tag::Strong { 2 } else { 1 };
                let native = inline.as_bytes()[span.start] == b'*' && !stack.contains(&delimiter);
                if stack.is_empty() {
                    outer = Some((span.start, span.end, native.then_some(delimiter)));
                } else if !native && let Some((_, _, delimiter)) = &mut outer {
                    // Word can express bold and italic together, but not two
                    // nested layers of the same formatting. Preserve the markup.
                    *delimiter = None;
                }
                stack.push(delimiter);
            }
            Event::End(TagEnd::Strong | TagEnd::Emphasis) => {
                stack.pop();
                if stack.is_empty() && let Some((start, end, delimiter)) = outer.take() {
                    ranges.emphasis.insert(map[start], (map[end], delimiter));
                }
            }
            Event::InlineHtml(_) if is_preserved_html_block(&inline[span.clone()]) => {
                ranges.html.insert(map[span.start], map[span.end]);
            }
            Event::Start(Tag::Link { link_type: LinkType::Autolink | LinkType::Email, .. })
                if inline[span.clone()].contains('`') =>
            {
                ranges.literal.insert(map[span.start], map[span.end]);
            }
            Event::Start(Tag::Link { link_type: LinkType::Inline, dest_url, title, .. }) => {
                ranges.links.insert(map[span.start], (map[span.end], dest_url.into_string(), title.into_string()));
            }
            Event::Start(Tag::Image { dest_url, title, .. }) => {
                images.push(map[span.start]);
                ranges.images.insert(map[span.start], (map[span.end], dest_url.into_string(), ibis_doc_model::AltText {
                    title: title.into_string(),
                    description: String::new(),
                }));
            }
            Event::End(TagEnd::Image) => { images.pop(); }
            Event::Text(text) if !images.is_empty() => {
                for start in &images {
                    ranges.images.get_mut(start).unwrap().2.description.push_str(&text);
                }
            }
            Event::SoftBreak | Event::HardBreak if !images.is_empty() => {
                for start in &images {
                    ranges.images.get_mut(start).unwrap().2.description.push(' ');
                }
            }
            Event::Code(code) => {
                for start in &images {
                    ranges.images.get_mut(start).unwrap().2.description.push_str(&code);
                }
                ranges.code.insert(map[span.start], (map[span.end], code.into_string()));
            }
            _ => {}
        }
    }
    ranges
}

// limit-ok: the text nests at most as the tests of limits_nesting.rs show (quotes, lists, emphasis nested 20,000 deep are read in 2 MiB)
pub(super) fn parse_inlines(text: &str, ctx: &mut ParseContext<'_>, base_fmt: &RunFormat) -> Vec<FlowRun> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut i = 0;
    let inline = markdown_inline_ranges(text);
    let bracket_matches = if text.contains('[') && text.contains(']') {
        let mut matches = HashMap::new();
        let mut stack = Vec::new();
        let mut escaped = false;
        for (pos, ch) in text.char_indices() {
            if inline.code.range(..=pos).next_back().is_some_and(|(_, (end, _))| pos < *end) {
                continue;
            }
            if escaped {
                escaped = false;
                continue;
            }
            match ch {
                '\\' => escaped = true,
                '[' => stack.push(pos),
                ']' => {
                    if let Some(open) = stack.pop() {
                        matches.insert(open, pos);
                    }
                }
                _ => {}
            }
        }
        matches
    } else {
        HashMap::new()
    };
    let last_gt = text.rfind('>');

    let flush_plain = |plain: &mut String, out: &mut Vec<FlowRun>, fmt: &RunFormat| {
        if !plain.is_empty() {
            out.push(FlowRun {
                kind: FlowRunKind::Text(std::mem::take(plain)),
                style: FlowRunStyle::default(),
                format: fmt.clone(),
                char_style: None,
                link: None,
                revision: None,
                show_field_code: false,
                field_locked: false,
                control: None,
            });
        }
    };

    let mut open_anchors = 0usize;
    while i < text.len() {
        let rest = &text[i..];
        let bytes = text.as_bytes();

        if let Some(length) = [XLSX_FORMULA_CELL_MARKER, XLSX_FORMAT_CELL_MARKER].into_iter()
            .find_map(|marker| {
                let (payload, _) = rest.strip_prefix(marker)?.split_once(XLSX_CELL_MARKER_END)?;
                Some(marker.len() + payload.len() + XLSX_CELL_MARKER_END.len())
            })
        {
            plain.push_str(&rest[..length]);
            i += length;
            continue;
        }

        if let Some(comment) = rest.strip_prefix(LAW_SENTENCE_COMMENT)
            && let Some((payload, _)) = comment.split_once(" -->")
        {
            i += LAW_SENTENCE_COMMENT.len() + payload.len() + " -->".len();
            continue;
        }

        // An anchor `<a name="x">` / `<a id="x">` and its `</a>`: kept as written in hidden runs, not drawn; the text between them is drawn (K0188 A3).
        if bytes[i] == b'<' {
            let len = match hidden::anchor_tag(rest) {
                Some((len, _)) => {
                    open_anchors += 1;
                    len
                }
                None if open_anchors > 0 => {
                    let closing = hidden::closing_anchor_len(rest);
                    if closing > 0 {
                        open_anchors -= 1;
                    }
                    closing
                }
                None => 0,
            };
            if len > 0 {
                flush_plain(&mut plain, &mut out, base_fmt);
                out.push(hidden_raw_run(&rest[..len], base_fmt));
                i += len;
                continue;
            }
        }

        if let Some((size, body)) = rest.strip_prefix(FORM_RUN_SIZE).and_then(|s| s.split_once(" -->"))
            && let Ok(size) = size.parse::<u32>()
            && (1..=14400).contains(&size)
            && let Some((quoted, _)) = body.split_once(FORM_RUN_END)
            && !quoted.contains(FORM_RUN_SIZE)
        {
            flush_plain(&mut plain, &mut out, base_fmt);
            let format = RunFormat { size: Some(size), ..base_fmt.clone() };
            out.extend(parse_inlines(quoted, ctx, &format));
            i += rest.len() - body.len() + quoted.len() + FORM_RUN_END.len();
            continue;
        }

        // A comment or a style element inside a line: kept as written in a hidden run, not drawn (K0188). A space that follows one that comes after a space goes with it.
        if bytes[i] == b'<' {
            let mut len = hidden::span_len(rest);
            if len > 0 {
                if plain.ends_with(' ') && rest[len..].starts_with(' ') {
                    len += 1;
                }
                flush_plain(&mut plain, &mut out, base_fmt);
                out.push(hidden_raw_run(&rest[..len], base_fmt));
                i += len;
                continue;
            }
        }

        // Escape sequence `\*`, `\[`, etc.
        if bytes[i] == b'\\' && i + 1 < text.len() {
            let next_ch = text[i + 1..].chars().next().unwrap();
            if next_ch.is_ascii_punctuation() {
                flush_plain(&mut plain, &mut out, base_fmt);
                out.push(markdown_literal_punctuation(next_ch, base_fmt, ctx));
                i += 1 + next_ch.len_utf8();
                continue;
            }
        }

        if let Some((id, _)) = rest.strip_prefix("{{form:").and_then(|body| body.split_once("}}"))
            && crate::form_template::valid_field_id(id)
        {
            flush_plain(&mut plain, &mut out, base_fmt);
            let mut run = FlowRun::new(
                FlowRunKind::PlainText { text: "…".into(), placeholder: false },
                FlowRunStyle::default(),
            );
            run.format = base_fmt.clone();
            run.control = Some(Box::new(ibis_doc_model::ControlInfo {
                tag: format!("{}{id}", crate::form_template::PREFIX),
                ..Default::default()
            }));
            out.push(run);
            i += "{{form:".len() + id.len() + "}}".len();
            continue;
        }

        if let Some((consumed, instruction)) = markdown_inline_field(rest) {
            flush_plain(&mut plain, &mut out, base_fmt);
            let kind = if instruction == "PAGE" {
                FlowRunKind::PageNumber
            } else if let Some(bookmark) = instruction.strip_prefix("PAGEREF ").and_then(|rest| rest.strip_suffix(r" \h")) {
                FlowRunKind::PageRef { bookmark: bookmark.to_owned(), shown: "?".into() }
            } else {
                FlowRunKind::Field { instruction, shown: "?".into() }
            };
            let mut run = FlowRun::new(kind, FlowRunStyle::default());
            run.format = base_fmt.clone();
            out.push(run);
            i += consumed;
            continue;
        }

        // CriticMarkup Insertion: `{++text++}`
        if let Some(after) = rest.strip_prefix("{++") {
            if let Some(end) = after.find("++}") {
                flush_plain(&mut plain, &mut out, base_fmt);
                let inner = &after[..end];
                let (author, body) = split_critic_author(inner);
                let mut runs = parse_inlines(body, ctx, base_fmt);
                for r in &mut runs {
                    r.revision = Some(Revision {
                        kind: RevisionKind::Insert,
                        author: author.clone(),
                        date: "2026-01-01T00:00:00Z".to_string(),
                        also: None,
                    });
                }
                out.extend(runs);
                i += 3 + end + 3;
                continue;
            }
        }

        // CriticMarkup Deletion: `{--text--}`
        if let Some(after) = rest.strip_prefix("{--") {
            if let Some(end) = after.find("--}") {
                flush_plain(&mut plain, &mut out, base_fmt);
                let inner = &after[..end];
                let (author, body) = split_critic_author(inner);
                let mut runs = parse_inlines(body, ctx, base_fmt);
                for r in &mut runs {
                    r.revision = Some(Revision {
                        kind: RevisionKind::Delete,
                        author: author.clone(),
                        date: "2026-01-01T00:00:00Z".to_string(),
                        also: None,
                    });
                }
                out.extend(runs);
                i += 3 + end + 3;
                continue;
            }
        }

        // CriticMarkup Substitution: `{~~old~>new~~}` (with optional `author:` prefix)
        if let Some(after) = rest.strip_prefix("{~~") {
            if let Some(end) = after.find("~~}") {
                let inner = &after[..end];
                if let Some((raw_old, new_part)) = inner.split_once("~>") {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let (author, old_part) = split_critic_author(raw_old);
                    let mut del_runs = parse_inlines(old_part, ctx, base_fmt);
                    for r in &mut del_runs {
                        r.revision = Some(Revision {
                            kind: RevisionKind::Delete,
                            author: author.clone(),
                            date: "2026-01-01T00:00:00Z".to_string(),
                            also: None,
                        });
                    }
                    let mut ins_runs = parse_inlines(new_part, ctx, base_fmt);
                    for r in &mut ins_runs {
                        r.revision = Some(Revision {
                            kind: RevisionKind::Insert,
                            author: author.clone(),
                            date: "2026-01-01T00:00:00Z".to_string(),
                            also: None,
                        });
                    }
                    out.extend(del_runs);
                    out.extend(ins_runs);
                    i += 3 + end + 3;
                    continue;
                }
            }
        }

        // CriticMarkup Highlight: `{==text==}` (supports nested `{++...++}`, `{--...--}`, `{~~...~~}`)
        if let Some(after) = rest.strip_prefix("{==") {
            if let Some(end) = after.find("==}") {
                flush_plain(&mut plain, &mut out, base_fmt);
                let inner = &after[..end];
                let mut hl_fmt = base_fmt.clone();
                hl_fmt.highlight = Some(Some(ibis_doc_model::Rgb(0xFF_F1_76)));
                let runs = parse_inlines(inner, ctx, &hl_fmt);
                out.extend(runs);
                i += 3 + end + 3;
                continue;
            }
        }

        // CriticMarkup Comment: `{>>author: comment<<}`
        if let Some(after) = rest.strip_prefix("{>>") {
            if let Some(end) = after.find("<<}") {
                flush_plain(&mut plain, &mut out, base_fmt);
                let inner = after[..end].trim();
                let (author, comment_text) = split_critic_author(inner);
                let cid = ctx.fresh_comment_id();
                let mut cp = FlowParagraph {
                    id: ctx.fresh_id(),
                    style: ctx
                        .styles
                        .paragraph_style_named("annotation text")
                        .map(str::to_string)
                        .or_else(|| ctx.styles.default_paragraph.clone()),
                    runs: vec![FlowRun::new(
                        FlowRunKind::Text(comment_text.to_string()),
                        FlowRunStyle::default(),
                    )],
                    ..FlowParagraph::default()
                };
                cp.resolve(&ctx.styles);
                let initials: String = author.chars().take(2).collect();
                ctx.comments.push(Comment {
                    id: cid,
                    author,
                    initials,
                    date: "2026-01-01T00:00:00Z".to_string(),
                    blocks: vec![Block::Paragraph(cp)],
                    parent: None,
                    done: false,
                    para_id: Some(format!(
                        "{:08X}",
                        0x1C00_0000u32.wrapping_add(cid.wrapping_mul(0x0001_0101)) & 0x7FFF_FFFF
                    )),
                });
                // Wrap the preceding run in CommentStart..CommentEnd if available.
                let start_run = FlowRun {
                    kind: FlowRunKind::CommentStart(cid),
                    style: FlowRunStyle::default(),
                    format: RunFormat::default(),
                    char_style: None,
                    link: None,
                    revision: None,
                    show_field_code: false,
                    field_locked: false,
                    control: None,
                };
                let end_run = FlowRun {
                    kind: FlowRunKind::CommentEnd(cid),
                    style: FlowRunStyle::default(),
                    format: RunFormat::default(),
                    char_style: None,
                    link: None,
                    revision: None,
                    show_field_code: false,
                    field_locked: false,
                    control: None,
                };
                let ref_run = FlowRun::new(FlowRunKind::CommentRef(cid), FlowRunStyle::default());
                if let Some(last) = out.pop() {
                    out.push(start_run);
                    out.push(last);
                    out.push(end_run);
                    out.push(ref_run);
                } else {
                    out.push(start_run);
                    out.push(end_run);
                    out.push(ref_run);
                }
                i += 3 + end + 3;
                continue;
            }
        }

        // Japanese Ruby: `{漢字|かんじ}`
        if let Some(after) = rest.strip_prefix('{') {
            if let Some(close) = after.find('}') {
                let inner = &after[..close];
                if !inner.contains('\n')
                    && let Some((base, ruby)) = inner.split_once('|')
                    && !base.is_empty()
                    && !ruby.is_empty()
                {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    out.push(FlowRun {
                        kind: FlowRunKind::Ruby {
                            base: base.to_string(),
                            text: ruby.to_string(),
                            align: RubyAlign::DistributeSpace,
                            size: 0,
                            raise: 0,
                            font: None,
                        },
                        style: FlowRunStyle::default(),
                        format: base_fmt.clone(),
                        char_style: None,
                        link: None,
                        revision: None,
                        show_field_code: false,
                        field_locked: false,
                        control: None,
                    });
                    i += 1 + close + 1;
                    continue;
                }
            }
        }

        // Narou / Aozora Ruby: `｜漢字《かんじ》`
        if let Some(after) = rest.strip_prefix('｜') {
            if let Some(open_rt) = after.find('《') {
                if !after[open_rt + '《'.len_utf8()..].starts_with('《') {
                    if let Some(close_rt) = after[open_rt + '《'.len_utf8()..].find('》') {
                        let base = &after[..open_rt];
                        let ruby = &after[open_rt + '《'.len_utf8()..open_rt + '《'.len_utf8() + close_rt];
                        if !base.is_empty() && !ruby.is_empty() {
                            flush_plain(&mut plain, &mut out, base_fmt);
                            out.push(FlowRun {
                                kind: FlowRunKind::Ruby {
                                    base: base.to_string(),
                                    text: ruby.to_string(),
                                    align: RubyAlign::DistributeSpace,
                                    size: 0,
                                    raise: 0,
                                    font: None,
                                },
                                style: FlowRunStyle::default(),
                                format: base_fmt.clone(),
                                char_style: None,
                                link: None,
                                revision: None,
                                show_field_code: false,
                                field_locked: false,
                                control: None,
                            });
                            i += '｜'.len_utf8() + open_rt + '《'.len_utf8() + close_rt + '》'.len_utf8();
                            continue;
                        }
                    }
                }
            }
        }

        // Emphasis dots: `《《強調》》`
        if let Some(after) = rest.strip_prefix("《《") {
            if let Some(end) = after.find("》》") {
                let inner = &after[..end];
                if !inner.is_empty() {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let mut fmt = base_fmt.clone();
                    fmt.emphasis = Some(EmphasisMark::Dot);
                    out.extend(parse_inlines(inner, ctx, &fmt));
                    i += "《《".len() + end + "》》".len();
                    continue;
                }
            }
        }

        if let Some((length, path, width, height)) = obsidian::image_embed(rest)
            && let Some((format, data)) = load_local_image(path, ctx.base_dir)
        {
            flush_plain(&mut plain, &mut out, base_fmt);
            let size = resolve_image_size(&data, format, width, height);
            let media = ctx.fresh_media_id();
            ctx.media.push(Media { id: media, format, data: data.into() });
            let mut run = FlowRun::new(
                FlowRunKind::Picture { media, size, look: PictureLook::default() },
                FlowRunStyle::default(),
            );
            run.format = base_fmt.clone();
            out.push(run);
            i += length;
            continue;
        }

        if !ctx.reference_images.is_empty()
            && let Some(key) = markdown_reference_image_label(rest)
            && let Some(image) = ctx.reference_images.get(key)
                .and_then(|candidates| candidates.iter().find(|entry| rest.starts_with(&entry.source)))
        {
            let (len, format, data, alt_text) = (
                image.source.len(), image.format, image.data.clone(), image.alt_text.clone(),
            );
            flush_plain(&mut plain, &mut out, base_fmt);
            let size = resolve_image_size(&data, format, None, None);
            let media = ctx.fresh_media_id();
            ctx.media.push(Media { id: media, format, data });
            let look = PictureLook { alt_text, ..PictureLook::default() };
            let mut run = FlowRun::new(FlowRunKind::Picture { media, size, look }, FlowRunStyle::default());
            run.format = base_fmt.clone();
            out.push(run);
            i += len;
            continue;
        }

        // Images without available media still retain their Markdown source.
        if let Some((end, url, alt_text)) = inline.images.get(&i) {
            let mut total_consumed = end - i;
            let mut explicit_w: Option<Emu> = None;
            let mut explicit_h: Option<Emu> = None;
            let mut anchor = None;
            let mut look = PictureLook { alt_text: alt_text.clone(), ..PictureLook::default() };
            let mut title_only = false;
            let after_paren = &text[*end..];
            if let Some(attr_open) = after_paren.strip_prefix('{') {
                if let Some(attr_close) = attr_open.find('}') {
                    let attr_str = &attr_open[..attr_close];
                    for part in attr_str.split_whitespace() {
                        if let Some(w) = part
                            .strip_prefix("width=")
                            .and_then(|s| parse_length_emu(s, UnitlessLength::Millimeters))
                            .filter(|w| *w > 0)
                        {
                            explicit_w = Some(w);
                        } else if let Some(h) = part
                            .strip_prefix("height=")
                            .and_then(|s| parse_length_emu(s, UnitlessLength::Millimeters))
                            .filter(|h| *h > 0)
                        {
                            explicit_h = Some(h);
                        } else if let Some(encoded) = part.strip_prefix(picture_anchor::ATTRIBUTE) {
                            anchor = picture_anchor::decode(encoded);
                        } else if let Some(crop) = part.strip_prefix("docx-crop=").and_then(parse_picture_crop) {
                            look.crop = crop;
                        } else if let Some((rotation, flip_h, flip_v)) =
                            part.strip_prefix("docx-transform=").and_then(parse_picture_transform)
                        {
                            look.rotation = rotation;
                            look.flip_h = flip_h;
                            look.flip_v = flip_v;
                        } else if let Some((bright, contrast)) =
                            part.strip_prefix("docx-lum=").and_then(|value| value.split_once(','))
                                .and_then(|(bright, contrast)| {
                                    let bright: i32 = bright.parse().ok()?;
                                    let contrast: i32 = contrast.parse().ok()?;
                                    (-100_000..=100_000).contains(&bright)
                                        .then_some(())?;
                                    (-100_000..=100_000).contains(&contrast)
                                        .then_some((bright, contrast))
                                })
                        {
                            look.luminance = Some((bright, contrast));
                        } else if let Some((dark, light)) =
                            part.strip_prefix("docx-duotone=").and_then(|value| value.split_once(','))
                                .and_then(|(dark, light)| Some((parse_hex_rgb(dark)?, parse_hex_rgb(light)?)))
                        {
                            look.duotone = Some((dark, light));
                        } else if let Some(clear) = part.strip_prefix("docx-clear=").and_then(parse_hex_rgb) {
                            look.clear = Some(clear);
                        } else if let Some(opacity) = part.strip_prefix("docx-opacity=")
                            .and_then(|value| value.parse().ok()).filter(|value| (0..=100_000).contains(value))
                        {
                            look.effects.opacity = Some(opacity);
                        } else if let Some(saturation) = part.strip_prefix("docx-saturation=")
                            .and_then(|value| value.parse().ok()).filter(|value| (0..=400_000).contains(value))
                        {
                            look.effects.saturation = Some(saturation);
                        } else if let Some(threshold) = part.strip_prefix("docx-bilevel=")
                            .and_then(|value| value.parse().ok()).filter(|value| (0..=100_000).contains(value))
                        {
                            look.effects.bilevel = Some(threshold);
                        } else if part == "docx-grayscale=true" {
                            look.effects.grayscale = true;
                        } else if let Some(title) = part.strip_prefix("docx-title=")
                            .and_then(decode_base64).and_then(|bytes| String::from_utf8(bytes).ok())
                        {
                            look.alt_text.title = title;
                        } else if part == "docx-alt=title" {
                            title_only = true;
                        } else if part == "docx-decorative=true" {
                            look.decorative = true;
                        }
                    }
                    total_consumed += 1 + attr_close + 1;
                }
            }
            if let Some((format, data)) = decode_data_uri_image(url).or_else(|| load_local_image(url, ctx.base_dir)) {
                let img_size = resolve_image_size(&data, format, explicit_w, explicit_h);
                flush_plain(&mut plain, &mut out, base_fmt);
                let media_id = ctx.fresh_media_id();
                ctx.media.push(Media {
                    id: media_id,
                    format,
                    data: data.into(),
                });
                if title_only {
                    look.alt_text.title = std::mem::take(&mut look.alt_text.description);
                }
                if look.alt_text.description.is_empty() && look.alt_text.title.is_empty() {
                    // #417 D6: empty alt text `![](...)` marks the image as decorative (`a1611:decorative`).
                    look.decorative = true;
                }
                let kind = if let Some(anchor) = anchor {
                    let mut picture = ibis_doc_model::Picture::new(media_id);
                    picture.alt_text = look.alt_text;
                    picture.decorative = look.decorative;
                    picture.crop = look.crop;
                    picture.luminance = look.luminance;
                    picture.duotone = look.duotone;
                    picture.clear = look.clear;
                    picture.effects = look.effects;
                    let mut shape = Shape::new(
                        ctx.fresh_shape_id(),
                        EmuRect::new(anchor.offset_x, anchor.offset_y, img_size.width, img_size.height),
                        ShapeKind::Picture(picture),
                    );
                    shape.floating = Some(anchor);
                    shape.rotation = look.rotation;
                    shape.flip_h = look.flip_h;
                    shape.flip_v = look.flip_v;
                    FlowRunKind::Shape(Box::new(shape))
                } else {
                    FlowRunKind::Picture { media: media_id, size: img_size, look }
                };
                out.push(FlowRun {
                    kind,
                    style: FlowRunStyle::default(),
                    format: base_fmt.clone(),
                    char_style: None,
                    link: None,
                    revision: None,
                    show_field_code: false,
                    field_locked: false,
                    control: None,
                });
                i += total_consumed;
                continue;
            }
            plain.push_str(&rest[..total_consumed]);
            i += total_consumed;
            continue;
        }


        // Footnote reference: `[^id]`
        if let Some(after) = rest.strip_prefix("[^") {
            if let Some(close) = after.find(']') {
                let label = &after[..close];
                if !label.is_empty()
                    && !label.contains(' ')
                    && !after[close + 1..].starts_with(':')
                    && ctx
                        .defined_footnote_labels
                        .as_ref()
                        .is_none_or(|defs| defs.contains(label))
                {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let id = ctx.footnote_id_for(label);
                    let mut fmt = base_fmt.clone();
                    fmt.position = Some(VerticalPosition::Superscript);
                    out.push(FlowRun {
                        kind: FlowRunKind::NoteRef {
                            endnote: markdown_endnote_id(label).is_some(),
                            id,
                        },
                        style: FlowRunStyle::default(),
                        format: fmt,
                        char_style: None,
                        link: None,
                        revision: None,
                        show_field_code: false,
                        field_locked: false,
                        control: None,
                    });
                    i += 2 + close + 1;
                    continue;
                }
            }
        }

        // Span attributes or Link: `[text]{.tcy}` / `[text]{.em}` / `[text](url)`
        if let Some(after_open) = rest.strip_prefix('[') {
            if let Some(close_bracket) = bracket_matches.get(&i).map(|&close_pos| close_pos - (i + 1)) {
                let inner_text = &after_open[..close_bracket];
                let after_bracket = &after_open[close_bracket + 1..];

                // `[text]{.tcy}` or `[text]{.em}`
                if let Some(attr_after) = after_bracket.strip_prefix('{') {
                    if let Some(attr_close) = attr_after.find('}') {
                        let attr_body = attr_after[..attr_close].trim();
                        if matches!(attr_body, ".tcy" | "tcy") {
                            flush_plain(&mut plain, &mut out, base_fmt);
                            let mut fmt = base_fmt.clone();
                            fmt.tate_chu_yoko = Some(true);
                            out.extend(parse_inlines(inner_text, ctx, &fmt));
                            i += 1 + close_bracket + 1 + 1 + attr_close + 1;
                            continue;
                        } else if matches!(attr_body, ".em" | ".emphasis" | "em") {
                            flush_plain(&mut plain, &mut out, base_fmt);
                            let mut fmt = base_fmt.clone();
                            fmt.emphasis = Some(EmphasisMark::Dot);
                            out.extend(parse_inlines(inner_text, ctx, &fmt));
                            i += 1 + close_bracket + 1 + 1 + attr_close + 1;
                            continue;
                        }
                    }
                }

                let label = &rest[..close_bracket + 2];
                if !after_bracket.starts_with(':')
                    && let Some(entry) = ctx.markdown_links.get(label)
                    .and_then(|candidates| candidates.iter().find(|entry| rest.starts_with(&entry.source)))
                {
                    let link = entry.link.clone();
                    let len = entry.source.len();
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let mut runs = parse_inlines(inner_text, ctx, &link_format(base_fmt));
                    apply_markdown_link(&mut runs, link, base_fmt, out.last(), ctx);
                    out.extend(runs);
                    i += len;
                    continue;
                }

                if let Some((end, target, title)) = inline.links.get(&i) {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let link = if let Some(anchor) = target.strip_prefix('#') {
                        Link::Anchor(anchors::link_target(anchor))
                    } else {
                        Link::Url(target.clone())
                    };
                    let link = if title.is_empty() { link } else { link.with_title(title.clone()) };
                    let mut runs = parse_inlines(inner_text, ctx, &link_format(base_fmt));
                    apply_markdown_link(&mut runs, link, base_fmt, out.last(), ctx);
                    out.extend(runs);
                    i = *end;
                    continue;
                }
                if after_bracket.starts_with("(<")
                    && last_gt.is_none_or(|pos| i + 1 + close_bracket + 2 > pos)
                {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    out.push(markdown_literal_punctuation('[', base_fmt, ctx));
                    i += 1;
                    continue;

                }
            }
        }

        if rest.starts_with("[[") && !text[..i].ends_with(['!', '[']) {
            let link = obsidian::local_link(rest).map(|(len, anchor, label)| {
                let escaped = if is_word_bookmark(anchor) {
                    anchor.to_owned()
                } else {
                    percent_encoding::utf8_percent_encode(anchor, percent_encoding::NON_ALPHANUMERIC)
                        .to_string()
                };
                (len, Link::Anchor(escaped), label)
            }).or_else(|| obsidian::file_link(rest).map(|(len, target, label)| {
                (len, Link::Url(format!("[[{target}]]")), label)
            }));
            if let Some((len, link, label)) = link {
                flush_plain(&mut plain, &mut out, base_fmt);
                let mut run = FlowRun::new(FlowRunKind::Text(label.into()), FlowRunStyle::default());
                run.format = link_format(base_fmt);
                run.link = Some(link);
                out.push(run);
                i += len;
                continue;
            }
        }

        if let Some((len, _, label)) = myst::reference(rest) {
            flush_plain(&mut plain, &mut out, base_fmt);
            let mut run = FlowRun::new(FlowRunKind::Text(rest[..len].into()), FlowRunStyle::default());
            run.format = base_fmt.clone();
            run.link = Some(Link::Anchor(format!("{PENDING_MYST_REFERENCE}{label}")));
            out.push(run);
            i += len;
            continue;
        }

        if let Some(&end) = inline.html.get(&i) {
            flush_plain(&mut plain, &mut out, base_fmt);
            append_markdown_html_runs(&text[i..end], base_fmt, ctx, &mut out);
            i = end;
            continue;
        }
        if let Some(&end) = inline.literal.get(&i) {
            plain.push_str(&text[i..end]);
            i = end;
            continue;
        }
        if let Some((end, code)) = inline.code.get(&i) {
            flush_plain(&mut plain, &mut out, base_fmt);
            let mut format = base_fmt.clone();
            format.font = Some("Consolas".to_owned());
            format.h_ansi_font = Some("Consolas".to_owned());
            format.east_asian_font = Some("ＭＳ ゴシック".to_owned());
            format.highlight = Some(Some(Rgb(0xF2F4F8)));
            let mut run = FlowRun::new(FlowRunKind::Text(code.clone()), FlowRunStyle::default());
            run.format = format;
            out.push(run);
            i = *end;
            continue;
        }
        if bytes[i] == b'`' {
            let run_len = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            flush_plain(&mut plain, &mut out, base_fmt);
            let mut run = markdown_literal_punctuation('`', base_fmt, ctx);
            if run_len > 1 {
                run.kind = FlowRunKind::Text("`".repeat(run_len));
            }
            out.push(run);
            i += run_len;
            continue;
        }

        // Inline math: `$math$`
        if let Some(after) = rest.strip_prefix('$')
            && !after.starts_with('$')
        {
            let mut search_from = 0usize;
            let mut found_end = None;
            while let Some(rel) = after[search_from..].find('$') {
                let candidate = search_from + rel;
                let abs_pos = i + 1 + candidate;
                if inline
                    .code
                    .range(..=abs_pos)
                    .next_back()
                    .is_some_and(|(_, (end, _))| abs_pos < *end)
                {
                    search_from = candidate + 1;
                    continue;
                }
                found_end = Some(candidate);
                break;
            }
            if let Some(end) = found_end {
                let latex = &after[..end];
                if !latex.is_empty() && !latex.starts_with(' ') && !latex.ends_with(' ') {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let math = parse_latex(latex);
                    out.push(FlowRun {
                        kind: FlowRunKind::Math {
                            math,
                            display: false,
                            ole: None,
                        },
                        style: FlowRunStyle::default(),
                        format: base_fmt.clone(),
                        char_style: None,
                        link: None,
                        revision: None,
                        show_field_code: false,
                        field_locked: false,
                        control: None,
                    });
                    i += 1 + end + 1;
                    continue;
                }
            }
        }

        // Inline math: `$math$` (#397: spaces just inside the dollars are allowed, as in MathJax; see `inline_math_end`).
        if let Some(after) = rest.strip_prefix('$') {
            if let Some(end) = inline_math_end(after) {
                flush_plain(&mut plain, &mut out, base_fmt);
                let math = parse_latex(after[..end].trim_matches([' ', '\t']));
                out.push(FlowRun {
                    kind: FlowRunKind::Math { math, display: false, ole: None },
                    style: FlowRunStyle::default(),
                    format: base_fmt.clone(),
                    char_style: None,
                    link: None,
                    revision: None,
                    show_field_code: false,
                    field_locked: false,
                    control: None,
                });
                i += 1 + end + 1;
                continue;
            }
        }

        if let Some(&(end, delimiter)) = inline.emphasis.get(&i) {
            if let Some(delimiter) = delimiter {
                flush_plain(&mut plain, &mut out, base_fmt);
                let mut fmt = base_fmt.clone();
                if delimiter == 2 {
                    fmt.bold = Some(true);
                } else {
                    fmt.italic = Some(true);
                }
                out.extend(parse_inlines(&text[i + delimiter..end - delimiter], ctx, &fmt));
            } else {
                plain.push_str(&text[i..end]);
            }
            i = end;
            continue;
        }

        // Strikethrough: `~~text~~`
        if let Some(after) = rest.strip_prefix("~~") {
            if let Some(end) = find_unescaped_markdown_delimiter(after, "~~") {
                if end > 0 {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let mut fmt = base_fmt.clone();
                    fmt.strike = Some(true);
                    out.extend(parse_inlines(&after[..end], ctx, &fmt));
                    i += 2 + end + 2;
                    continue;
                }
            }
        }

        // Underline: `++text++`
        if let Some(after) = rest.strip_prefix("++") {
            if let Some(end) = find_unescaped_markdown_delimiter(after, "++") {
                if end > 0 {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let mut fmt = base_fmt.clone();
                    fmt.underline = Some(true);
                    out.extend(parse_inlines(&after[..end], ctx, &fmt));
                    i += 2 + end + 2;
                    continue;
                }
            }
        }

        // Highlight: `==text==`
        if let Some(after) = rest.strip_prefix("==") {
            if let Some(end) = find_unescaped_markdown_delimiter(after, "==") {
                if end > 0 {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let mut fmt = base_fmt.clone();
                    fmt.highlight = Some(Some(Rgb(0xFFFF00)));
                    out.extend(parse_inlines(&after[..end], ctx, &fmt));
                    i += 2 + end + 2;
                    continue;
                }
            }
        }

        // Superscript: `^text^`
        if let Some(after) = rest.strip_prefix('^') {
            if let Some(end) = find_unescaped_markdown_delimiter(after, "^") {
                if end > 0 && !after[..end].contains(' ') {
                    flush_plain(&mut plain, &mut out, base_fmt);
                    let mut fmt = base_fmt.clone();
                    fmt.position = Some(VerticalPosition::Superscript);
                    out.extend(parse_inlines(&after[..end], ctx, &fmt));
                    i += 1 + end + 1;
                    continue;
                }
            }
        }

        // Subscript: `~text~`
        if let Some(after) = rest.strip_prefix('~') {
            if !after.starts_with('~') {
                if let Some(end) = find_unescaped_markdown_delimiter(after, "~") {
                    if end > 0 && !after[..end].contains(' ') {
                        flush_plain(&mut plain, &mut out, base_fmt);
                        let mut fmt = base_fmt.clone();
                        fmt.position = Some(VerticalPosition::Subscript);
                        out.extend(parse_inlines(&after[..end], ctx, &fmt));
                        i += 1 + end + 1;
                        continue;
                    }
                }
            }
        }

        let ch = rest.chars().next().unwrap();
        plain.push(ch);
        i += ch.len_utf8();
    }

    flush_plain(&mut plain, &mut out, base_fmt);
    out
}

pub(super) fn find_unescaped_markdown_delimiter(text: &str, delimiter: &str) -> Option<usize> {
    text.match_indices(&delimiter[..1]).map(|(index, _)| index).find(|&index| {
        text[index..].starts_with(delimiter) && !ends_with_markdown_break_escape(&text[..index])
    })
}

pub(super) fn find_matching_bracket(s: &str) -> Option<usize> {
    find_matching_bracket_outside(s, |_| false)
}

pub(super) fn find_matching_bracket_outside(s: &str, ignored: impl Fn(usize) -> bool) -> Option<usize> {
    let mut depth = 1usize;
    let mut escaped = false;
    for (idx, ch) in s.char_indices() {
        if ignored(idx) {
            continue;
        }
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

pub(super) fn split_critic_author(s: &str) -> (String, &str) {
    if let Some((author, rest)) = s.split_once(':') {
        let a = author.trim();
        if !a.is_empty() && a.len() <= 32 && !a.contains('\n') {
            return (a.to_string(), rest.trim());
        }
    }
    ("Author".to_string(), s)
}

pub(super) fn decode_data_uri_image(uri: &str) -> Option<(MediaFormat, Vec<u8>)> {
    let after_data = uri.strip_prefix("data:image/")?;
    let (mime_sub, b64) = after_data.split_once(";base64,")?;
    let format = match mime_sub.to_ascii_lowercase().as_str() {
        "png" => MediaFormat::Png,
        "jpeg" | "jpg" => MediaFormat::Jpeg,
        "gif" => MediaFormat::Gif,
        "bmp" => MediaFormat::Bmp,
        "tiff" => MediaFormat::Tiff,
        "webp" => MediaFormat::Webp,
        "svg+xml" | "svg" => MediaFormat::Svg,
        "x-emf" | "emf" => MediaFormat::Emf,
        "x-wmf" | "wmf" => MediaFormat::Wmf,
        _ => return None,
    };
    let bytes = decode_base64(b64.trim())?;
    Some((format, bytes))
}

/// Locate the enclosing Obsidian Vault root (a directory containing `.obsidian/`) for `base_dir`.
#[cfg(not(target_family = "wasm"))]
pub(super) fn find_obsidian_vault_root(base_dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let mut current = std::fs::canonicalize(base_dir).ok()?;
    for _ in 0..16 {
        if current.join(".obsidian").is_dir() {
            return Some(current);
        }
        if !current.pop() {
            break;
        }
    }
    None
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn obsidian_attachment_folder(vault_root: &std::path::Path) -> Option<String> {
    let app_json = vault_root.join(".obsidian").join("app.json");
    let raw = std::fs::read_to_string(app_json).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    value
        .get("attachmentFolderPath")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn resolve_confined_file(
    candidate: &std::path::Path,
    boundary: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let canon = std::fs::canonicalize(candidate).ok()?;
    if canon.starts_with(boundary) && canon.is_file() {
        Some(canon)
    } else {
        None
    }
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn find_image_in_vault(
    vault_root: &std::path::Path,
    canon_base: &std::path::Path,
    file_name: &str,
) -> Option<std::path::PathBuf> {
    use std::cmp::Reverse;

    const MAX_ENTRIES: usize = 10_000;
    let target_lower = file_name.to_lowercase();
    let mut exact = Vec::new();
    let mut ci = Vec::new();
    let mut remaining = MAX_ENTRIES;
    let mut dirs = vec![vault_root.to_path_buf()];

    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if remaining == 0 {
                break;
            }
            remaining -= 1;
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if name_str.starts_with('.') || name_str.starts_with("~$") {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            let path = entry.path();
            if file_type.is_dir() {
                dirs.push(path);
            } else if file_type.is_file() {
                if name_str == file_name {
                    exact.push(path);
                } else if exact.is_empty() && name_str.to_lowercase() == target_lower {
                    ci.push(path);
                }
            }
        }
        if remaining == 0 {
            break;
        }
    }

    let candidates = if !exact.is_empty() { exact } else { ci };
    if candidates.is_empty() {
        return None;
    }
    let base_rel = canon_base.strip_prefix(vault_root).unwrap_or(std::path::Path::new(""));
    let base_parts: Vec<&std::ffi::OsStr> = base_rel.iter().collect();
    candidates
        .into_iter()
        .filter_map(|path| resolve_confined_file(&path, vault_root))
        .max_by_key(|canon| {
            let rel = canon.strip_prefix(vault_root).unwrap_or(std::path::Path::new(""));
            let parent = rel.parent().unwrap_or(std::path::Path::new(""));
            let same_dir = parent == base_rel;
            let common = base_parts
                .iter()
                .zip(parent.iter())
                .take_while(|(a, b)| **a == *b)
                .count();
            let depth = rel.components().count();
            (same_dir, common, Reverse(depth))
        })
}

/// Load a relative local image path against `base_dir` (non-WASM only, confined within `base_dir`
/// or the enclosing Obsidian Vault root when present).
/// A picture the Markdown names (`load_local_image`): the Marp deck reads its pictures as the document does (GitHub #404).
pub(crate) fn load_image_file(url: &str, base_dir: Option<&std::path::Path>) -> Option<(MediaFormat, Vec<u8>)> {
    load_local_image(url, base_dir)
}

/// Resolve an image reference (data URI, in-memory asset map, or path relative to `base_dir`)
/// and register it in `presentation` as media, returning `(MediaId, natural_size_emu)`.
pub(super) fn load_slide_image_media(
    src: &str,
    base_dir: Option<&std::path::Path>,
    in_memory: Option<&std::collections::BTreeMap<String, Vec<u8>>>,
    presentation: &mut Presentation,
) -> Option<(MediaId, EmuSize)> {
    let clean = src.trim();
    if clean.is_empty() {
        return None;
    }
    let (format, bytes) = if clean.starts_with("data:image/") {
        decode_data_uri_image(clean)?
    } else if let Some(map) = in_memory
        && let Some(raw) = map.get(clean)
    {
        let fmt = detect_image_format(raw, std::path::Path::new(clean)).unwrap_or_else(|| {
            if raw.windows(4).any(|w| w.eq_ignore_ascii_case(b"<svg")) {
                MediaFormat::Svg
            } else {
                MediaFormat::Png
            }
        });
        (fmt, raw.clone())
    } else {
        load_image_file(clean, base_dir)?
    };
    let size = if format == MediaFormat::Svg {
        let (pw, ph) = parse_svg_dimensions(&String::from_utf8_lossy(&bytes));
        EmuSize::new(
            (pw as Emu * 9_525).max(EMU_PER_PT * 10),
            (ph as Emu * 9_525).max(EMU_PER_PT * 10),
        )
    } else if infer_image_dimensions_px(&bytes, format).is_some() {
        resolve_image_size(&bytes, format, None, None)
    } else if let Ok(img) = image::load_from_memory(&bytes) {
        let (pw, ph) = (img.width(), img.height());
        let max_w = 5 * EMU_PER_INCH;
        let mut w = pw as Emu * 9_525;
        let mut h = ph as Emu * 9_525;
        if w > max_w && w > 0 {
            h = ((h as f64) * (max_w as f64) / (w as f64)).round() as Emu;
            w = max_w;
        }
        EmuSize::new(w.max(EMU_PER_PT * 10), h.max(EMU_PER_PT * 10))
    } else {
        resolve_image_size(&bytes, format, None, None)
    };
    let mid = presentation.add_media(format, bytes);
    Some((mid, size))
}
#[cfg(not(target_family = "wasm"))]
pub(super) fn load_local_image(url: &str, base_dir: Option<&std::path::Path>) -> Option<(MediaFormat, Vec<u8>)> {
    let base_dir = base_dir?;
    let clean = url.split(['?', '#']).next().unwrap_or(url).trim();
    if clean.is_empty()
        || clean.starts_with("http://")
        || clean.starts_with("https://")
        || clean.starts_with("data:")
        || clean.starts_with("file:")
    {
        return None;
    }
    let rel = std::path::Path::new(clean);
    if rel.is_absolute() {
        return None;
    }
    let canon_base = std::fs::canonicalize(base_dir).ok()?;
    let mut resolved = resolve_confined_file(&base_dir.join(rel), &canon_base);

    if resolved.is_none()
        && let Some(vault_root) = find_obsidian_vault_root(&canon_base)
    {
        // 1. Relative to the note inside the vault (e.g. `../attachments/pic.png`).
        resolved = resolve_confined_file(&base_dir.join(rel), &vault_root);

        // 2. Configured Obsidian attachmentFolderPath in `.obsidian/app.json`.
        if resolved.is_none()
            && let Some(folder) = obsidian_attachment_folder(&vault_root)
        {
            let folder_base = if folder == "/" {
                vault_root.clone()
            } else if let Some(sub) = folder.strip_prefix("./") {
                canon_base.join(sub)
            } else if folder == "." {
                canon_base.clone()
            } else {
                vault_root.join(folder.trim_start_matches('/'))
            };
            resolved = resolve_confined_file(&folder_base.join(rel), &vault_root);
        }

        // 3. Vault-root relative path (e.g. `![[assets/pic.png]]` or root-level `![[pic.png]]`).
        if resolved.is_none() {
            resolved = resolve_confined_file(&vault_root.join(rel), &vault_root);
        }

        // 4. Bare file name resolved anywhere inside the vault (nearest folder preferred).
        if resolved.is_none() && !clean.contains('/') && !clean.contains('\\') {
            resolved = find_image_in_vault(&vault_root, &canon_base, clean);
        }
    }

    let canon_file = resolved?;
    let bytes = std::fs::read(&canon_file).ok()?;
    let format = detect_image_format(&bytes, &canon_file)?;
    Some((format, bytes))
}

#[cfg(target_family = "wasm")]
pub(super) fn load_local_image(_url: &str, _base_dir: Option<&std::path::Path>) -> Option<(MediaFormat, Vec<u8>)> {
    None
}

pub(super) fn detect_image_format(bytes: &[u8], path: &std::path::Path) -> Option<MediaFormat> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(MediaFormat::Png);
    }
    if bytes.starts_with(b"\xFF\xD8\xFF") {
        return Some(MediaFormat::Jpeg);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(MediaFormat::Gif);
    }
    if bytes.starts_with(b"BM") {
        return Some(MediaFormat::Bmp);
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some(MediaFormat::Webp);
    }
    if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        return Some(MediaFormat::Tiff);
    }
    let ext = path.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("png") => Some(MediaFormat::Png),
        Some("jpg" | "jpeg") => Some(MediaFormat::Jpeg),
        Some("gif") => Some(MediaFormat::Gif),
        Some("bmp") => Some(MediaFormat::Bmp),
        Some("webp") => Some(MediaFormat::Webp),
        Some("tif" | "tiff") => Some(MediaFormat::Tiff),
        Some("svg") => Some(MediaFormat::Svg),
        Some("emf") => Some(MediaFormat::Emf),
        Some("wmf") => Some(MediaFormat::Wmf),
        _ => None,
    }
}

pub(crate) fn infer_image_dimensions_px(data: &[u8], format: MediaFormat) -> Option<(u32, u32)> {
    match format {
        MediaFormat::Png if data.len() >= 24 && data.starts_with(b"\x89PNG\r\n\x1a\n") => {
            let w = u32::from_be_bytes(data[16..20].try_into().ok()?);
            let h = u32::from_be_bytes(data[20..24].try_into().ok()?);
            (w > 0 && h > 0).then_some((w, h))
        }
        MediaFormat::Gif if data.len() >= 10 && (data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")) => {
            let w = u16::from_le_bytes(data[6..8].try_into().ok()?) as u32;
            let h = u16::from_le_bytes(data[8..10].try_into().ok()?) as u32;
            (w > 0 && h > 0).then_some((w, h))
        }
        MediaFormat::Bmp if data.len() >= 26 && data.starts_with(b"BM") => {
            let w = i32::from_le_bytes(data[18..22].try_into().ok()?).unsigned_abs();
            let h = i32::from_le_bytes(data[22..26].try_into().ok()?).unsigned_abs();
            (w > 0 && h > 0).then_some((w, h))
        }
        _ => None,
    }
}

pub(super) fn resolve_image_size(data: &[u8], format: MediaFormat, explicit_w: Option<Emu>, explicit_h: Option<Emu>) -> EmuSize {
    match (explicit_w, explicit_h) {
        (Some(w), Some(h)) => EmuSize::new(w, h),
        (Some(w), None) => {
            let h = infer_image_dimensions_px(data, format)
                .map(|(pw, ph)| ((w as f64) * (ph as f64) / (pw as f64)).round() as Emu)
                .unwrap_or(w * 2 / 3);
            EmuSize::new(w, h.max(EMU_PER_PT * 10))
        }
        (None, Some(h)) => {
            let w = infer_image_dimensions_px(data, format)
                .map(|(pw, ph)| ((h as f64) * (pw as f64) / (ph as f64)).round() as Emu)
                .unwrap_or(h * 3 / 2);
            EmuSize::new(w.max(EMU_PER_PT * 10), h)
        }
        (None, None) => {
            if let Some((pw, ph)) = infer_image_dimensions_px(data, format) {
                // Assume 96 DPI (9525 EMU per px), capped to 5 inches wide.
                let max_w = 5 * EMU_PER_INCH;
                let mut w = pw as Emu * 9_525;
                let mut h = ph as Emu * 9_525;
                if w > max_w {
                    h = ((h as f64) * (max_w as f64) / (w as f64)).round() as Emu;
                    w = max_w;
                }
                EmuSize::new(w.max(EMU_PER_PT * 10), h.max(EMU_PER_PT * 10))
            } else {
                EmuSize::new(3 * EMU_PER_INCH, 2 * EMU_PER_INCH)
            }
        }
    }
}

pub(super) fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let cleaned: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace() && *b != b'=')
        .collect();
    let mut out = Vec::with_capacity(cleaned.len() * 3 / 4);
    let mut chunks = cleaned.chunks(4);
    for chunk in &mut chunks {
        match chunk.len() {
            4 => {
                let (a, b, c, d) = (val(chunk[0])?, val(chunk[1])?, val(chunk[2])?, val(chunk[3])?);
                out.push((a << 2) | (b >> 4));
                out.push((b << 4) | (c >> 2));
                out.push((c << 6) | d);
            }
            3 => {
                let (a, b, c) = (val(chunk[0])?, val(chunk[1])?, val(chunk[2])?);
                out.push((a << 2) | (b >> 4));
                out.push((b << 4) | (c >> 2));
            }
            2 => {
                let (a, b) = (val(chunk[0])?, val(chunk[1])?);
                out.push((a << 2) | (b >> 4));
            }
            _ => return None,
        }
    }
    Some(out)
}

pub(crate) fn encode_base64(data: &[u8]) -> String {
    ibis_ooxml::base64::encode(data)
}

