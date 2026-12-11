//! PIM & signature formats: iCalendar (`.ics`), vCard (`.vcf`), and PKCS#7/CMS (`.p7s`).

use crate::Error;

const SIGNED_DATA_OID: [u8; 11] = [
    0x06, 0x09, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x02,
];

/// Returns true when `data` is `.ics`, `.vcf`, or `.p7s` DER SignedData.
pub fn is_pim_or_sig(data: &[u8]) -> bool {
    is_ics(data) || is_vcf(data) || is_p7s(data)
}

pub fn is_ics(data: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&data[..data.len().min(2048)]);
    head.contains("BEGIN:VCALENDAR")
}

pub fn is_vcf(data: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&data[..data.len().min(2048)]);
    head.contains("BEGIN:VCARD")
}

pub fn is_p7s(data: &[u8]) -> bool {
    data.starts_with(b"\x30")
        && data.len() >= 16
        && data[..data.len().min(128)]
            .windows(SIGNED_DATA_OID.len())
            .any(|w| w == SIGNED_DATA_OID)
}

#[derive(Debug, Clone)]
struct CalEvent {
    summary: String,
    start: String,
    end: String,
    location: String,
}

fn unfold_ical_lines(text: &str) -> Vec<String> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut lines: Vec<String> = Vec::new();
    for raw in text.lines() {
        let l = raw.trim_end_matches('\r');
        if (l.starts_with(' ') || l.starts_with('\t')) && !lines.is_empty() {
            lines.last_mut().unwrap().push_str(&l[1..]);
        } else {
            lines.push(l.to_string());
        }
    }
    lines
}

fn split_pim_content_line(line: &str) -> Option<(&str, &str)> {
    let mut in_quotes = false;
    for (idx, b) in line.bytes().enumerate() {
        match b {
            b'"' => in_quotes = !in_quotes,
            b':' if !in_quotes => return Some((&line[..idx], &line[idx + 1..])),
            _ => {}
        }
    }
    None
}

fn unescape_pim_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n' | 'N') => out.push(' '),
                Some(c @ ('\\' | ',' | ';')) => out.push(c),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out.trim().to_string()
}

fn unescape_vcard_org(s: &str) -> String {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n' | 'N') => cur.push(' '),
                Some(c @ ('\\' | ',' | ';')) => cur.push(c),
                Some(other) => {
                    cur.push('\\');
                    cur.push(other);
                }
                None => cur.push('\\'),
            }
        } else if ch == ';' {
            let trimmed = cur.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    let trimmed = cur.trim();
    if !trimmed.is_empty() {
        parts.push(trimmed.to_string());
    }
    parts.join(" / ")
}

use crate::format_util::{decode_text_auto, escape_xml};

fn parse_ics(data: &[u8]) -> Vec<CalEvent> {
    let text = decode_text_auto(data);
    let mut events = Vec::new();
    let mut cur: Option<CalEvent> = None;
    let mut alarm_depth = 0usize;

    for line in unfold_ical_lines(&text) {
        if line.eq_ignore_ascii_case("BEGIN:VEVENT") || line.eq_ignore_ascii_case("BEGIN:VTODO") {
            cur = Some(CalEvent {
                summary: String::new(),
                start: String::new(),
                end: String::new(),
                location: String::new(),
            });
            alarm_depth = 0;
        } else if line.eq_ignore_ascii_case("END:VEVENT") || line.eq_ignore_ascii_case("END:VTODO") {
            if let Some(ev) = cur.take() {
                events.push(ev);
            }
            alarm_depth = 0;
        } else if line.eq_ignore_ascii_case("BEGIN:VALARM") {
            alarm_depth += 1;
        } else if line.eq_ignore_ascii_case("END:VALARM") {
            alarm_depth = alarm_depth.saturating_sub(1);
        } else if alarm_depth == 0
            && let Some(ev) = cur.as_mut()
            && let Some((k, v)) = split_pim_content_line(&line)
        {
            let key = k
                .split(';')
                .next()
                .unwrap_or(k)
                .trim()
                .to_ascii_uppercase();
            match key.as_str() {
                "SUMMARY" => ev.summary = unescape_pim_text(v),
                "DTSTART" => ev.start = v.trim().to_string(),
                "DTEND" | "DUE" => ev.end = v.trim().to_string(),
                "LOCATION" => ev.location = unescape_pim_text(v),
                _ => {}
            }
        }
    }
    events
}

#[derive(Debug, Clone, Default)]
struct VCardEntry {
    fn_name: String,
    org: String,
    title: String,
    email: String,
    tel: String,
}

fn parse_vcf(data: &[u8]) -> Vec<VCardEntry> {
    let text = decode_text_auto(data);
    let mut out = Vec::new();
    let mut cur: Option<VCardEntry> = None;
    for line in unfold_ical_lines(&text) {
        if line.eq_ignore_ascii_case("BEGIN:VCARD") {
            cur = Some(VCardEntry::default());
        } else if line.eq_ignore_ascii_case("END:VCARD") {
            if let Some(c) = cur.take() {
                out.push(c);
            }
        } else if let Some(c) = cur.as_mut()
            && let Some((k, v)) = split_pim_content_line(&line)
        {
            let prop = k.split(';').next().unwrap_or(k).trim();
            let prop_no_group = prop.rsplit_once('.').map_or(prop, |(_, name)| name);
            let key = prop_no_group.to_ascii_uppercase();
            match key.as_str() {
                "FN" => c.fn_name = unescape_pim_text(v),
                "ORG" => c.org = unescape_vcard_org(v),
                "TITLE" => c.title = unescape_pim_text(v),
                "EMAIL" if c.email.is_empty() => c.email = unescape_pim_text(v),
                "TEL" if c.tel.is_empty() => c.tel = unescape_pim_text(v),
                _ => {}
            }
        }
    }
    out
}

fn scan_der_cns(der: &[u8]) -> Vec<String> {
    let mut cns = Vec::new();
    let mut i = 0usize;
    while i + 7 < der.len() {
        if der[i..i + 5] == [0x06, 0x03, 0x55, 0x04, 0x03] {
            let tag = der[i + 5];
            if matches!(tag, 0x0c | 0x13 | 0x16) {
                let len_byte = der[i + 6];
                if len_byte < 0x80 {
                    let len = len_byte as usize;
                    let start = i + 7;
                    if start + len <= der.len() {
                        if let Ok(s) = std::str::from_utf8(&der[start..start + len]) {
                            cns.push(s.to_string());
                        }
                        i = start + len;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
    cns
}

/// Renders an `.ics` or `.vcf` card SVG preview.
pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    if is_ics(data) {
        let events = parse_ics(data);
        if events.is_empty() {
            return Ok(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 600"></svg>"#.to_string());
        }
        let visible: Vec<&CalEvent> = events.iter().take(12).collect();
        let vw = 700.0;
        let vh = 56.0 + visible.len() as f64 * 42.0 + 20.0;
        let mut out = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {vw:.1} {vh:.1}\" width=\"{vw:.0}\" height=\"{vh:.0}\">\n\
             <rect width=\"100%\" height=\"100%\" fill=\"#f8fafc\"/>\n\
             <rect x=\"0\" y=\"0\" width=\"{vw:.1}\" height=\"36\" fill=\"#0284c7\"/>\n\
             <text x=\"16\" y=\"23\" font-family=\"sans-serif\" font-size=\"13\" font-weight=\"bold\" fill=\"#ffffff\">[iCalendar] 予定一覧 ({} 件)</text>\n",
            events.len()
        );
        for (idx, ev) in visible.iter().enumerate() {
            let y = 52.0 + idx as f64 * 42.0;
            out.push_str(&format!(
                "<rect x=\"18\" y=\"{y:.1}\" width=\"664\" height=\"34\" rx=\"4\" fill=\"#ffffff\" stroke=\"#bae6fd\" stroke-width=\"1\"/>\n\
                 <text x=\"28\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\" fill=\"#0369a1\">{}</text>\n\
                 <text x=\"200\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"11\" fill=\"#0f172a\">{}</text>\n",
                y + 21.0,
                escape_xml(&ev.start.chars().take(16).collect::<String>()),
                y + 21.0,
                escape_xml(&ev.summary.chars().take(36).collect::<String>())
            ));
        }
        out.push_str("</svg>\n");
        return Ok(out);
    }

    if is_vcf(data) {
        let cards = parse_vcf(data);
        if cards.is_empty() {
            return Ok(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 600"></svg>"#.to_string());
        }
        let visible: Vec<&VCardEntry> = cards.iter().take(10).collect();
        let vw = 680.0;
        let vh = 56.0 + visible.len() as f64 * 62.0 + 20.0;
        let mut out = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {vw:.1} {vh:.1}\" width=\"{vw:.0}\" height=\"{vh:.0}\">\n\
             <rect width=\"100%\" height=\"100%\" fill=\"#f8fafc\"/>\n\
             <rect x=\"0\" y=\"0\" width=\"{vw:.1}\" height=\"36\" fill=\"#0f766e\"/>\n\
             <text x=\"16\" y=\"23\" font-family=\"sans-serif\" font-size=\"13\" font-weight=\"bold\" fill=\"#ffffff\">[vCard] 連絡先 ({} 件)</text>\n",
            cards.len()
        );
        for (idx, c) in visible.iter().enumerate() {
            let y = 52.0 + idx as f64 * 62.0;
            out.push_str(&format!(
                "<rect x=\"18\" y=\"{y:.1}\" width=\"644\" height=\"52\" rx=\"5\" fill=\"#ffffff\" stroke=\"#99f6e4\" stroke-width=\"1.2\"/>\n\
                 <text x=\"30\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"12\" font-weight=\"bold\" fill=\"#0f172a\">{}  ({})</text>\n\
                 <text x=\"30\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"10\" fill=\"#475569\">{}  {}</text>\n",
                y + 21.0,
                escape_xml(&c.fn_name),
                escape_xml(&c.org),
                y + 40.0,
                escape_xml(&c.email),
                escape_xml(&c.tel)
            ));
        }
        out.push_str("</svg>\n");
        return Ok(out);
    }

    Ok(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 600"></svg>"#.to_string())
}

/// Renders `.ics`, `.vcf`, or `.p7s` as structured Markdown.
pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    if is_ics(data) {
        let events = parse_ics(data);
        let mut out = String::from("# iCalendar 予定表 (`.ics`)\n\n");
        out.push_str("| 開始 | 終了 | 件名 | 場所 |\n| --- | --- | --- | --- |\n");
        for ev in &events {
            out.push_str(&format!(
                "| {} | {} | {} | {} |\n",
                ev.start,
                ev.end,
                ev.summary.replace('|', "\\|"),
                ev.location.replace('|', "\\|")
            ));
        }
        return Ok(out);
    }

    if is_vcf(data) {
        let cards = parse_vcf(data);
        let mut out = String::from("# vCard 連絡先 (`.vcf`)\n\n");
        out.push_str("| 氏名 | 組織 | 役職 | メール | 電話 |\n| --- | --- | --- | --- | --- |\n");
        for c in &cards {
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                c.fn_name.replace('|', "\\|"),
                c.org.replace('|', "\\|"),
                c.title.replace('|', "\\|"),
                c.email,
                c.tel
            ));
        }
        return Ok(out);
    }

    if is_p7s(data) {
        let cns = scan_der_cns(data);
        let mut out = String::from("# PKCS#7 / CMS 電子署名 (`.p7s`)\n\n");
        out.push_str(&format!("- **サイズ**: {} bytes\n", data.len()));
        out.push_str("- **形式**: CMS SignedData (OID `1.2.840.113549.1.7.2`)\n");
        if !cns.is_empty() {
            out.push_str("\n## 検出された証明書 CN\n\n");
            for cn in cns {
                out.push_str(&format!("- {cn}\n"));
            }
        }
        return Ok(out);
    }

    Err(Error::new("Unsupported PIM or signature format"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ics_vcf_and_p7s() {
        let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:定例会議\r\nDTSTART:20260401T100000Z\r\nDTEND:20260401T110000Z\r\nLOCATION:第1会議室\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        assert!(is_ics(ics.as_bytes()));
        assert!(to_svg(ics.as_bytes()).unwrap().contains("定例会議"));

        let vcf = "BEGIN:VCARD\r\nFN:山田花子\r\nORG:総務部\r\nEMAIL:hanako@example.jp\r\nTEL:03-1234-5678\r\nEND:VCARD\r\n";
        assert!(is_vcf(vcf.as_bytes()));
        assert!(to_markdown(vcf.as_bytes()).unwrap().contains("山田花子"));

        let mut p7s = vec![0x30, 0x20];
        p7s.extend_from_slice(&SIGNED_DATA_OID);
        p7s.extend_from_slice(&[0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x06, b'S', b'i', b'g', b'n', b'e', b'r']);
        assert!(is_p7s(&p7s));
        assert!(to_markdown(&p7s).unwrap().contains("Signer"));

        let (sjis_bytes, _, _) = encoding_rs::SHIFT_JIS.encode("BEGIN:VCARD\r\nFN:佐藤次郎\r\nEND:VCARD\r\n");
        assert!(to_markdown(&sjis_bytes).unwrap().contains("佐藤次郎"));
    }

    #[test]
    fn handles_rfc5545_and_rfc6350_folding_unescaping_params_and_valarm() {
        let ics = concat!(
            "\u{FEFF}BEGIN:VCALENDAR\r\n",
            "begin:vevent\r\n",
            "summary;ALTREP=\"http://example.com:8080/event\";LANGUAGE=ja:企画\\, 確認\r\n",
            " 会議\\; 第1回\\n報告\r\n",
            "dtstart;TZID=\"Asia/Tokyo\":20261211T090000\r\n",
            "dtend;TZID=Asia/Tokyo:20261211T100000\r\n",
            "location:本館\\, 3F\\\\A\r\n",
            "BEGIN:VALARM\r\n",
            "ACTION:DISPLAY\r\n",
            "SUMMARY:アラームで上書きしないこと\r\n",
            "END:VALARM\r\n",
            "end:vevent\r\n",
            "END:VCALENDAR\r\n"
        );
        let md = to_markdown(ics.as_bytes()).unwrap();
        assert!(md.contains("企画, 確認会議; 第1回 報告"), "got: {md}");
        assert!(md.contains("本館, 3F\\A"), "got: {md}");
        assert!(!md.contains("アラームで上書きしないこと"), "got: {md}");
        assert!(md.contains("20261211T090000"), "got: {md}");

        let vcf = concat!(
            "BEGIN:VCARD\r\n",
            "VERSION:3.0\r\n",
            "FN:鈴木\\, 太郎\r\n",
            "ORG:株式会社テスト\\;本社;開発部\r\n",
            "item1.EMAIL;TYPE=WORK:taro@example.jp\r\n",
            "item2.TEL;TYPE=CELL:\r\n",
            "\t090-0000-0000\r\n",
            "END:VCARD\r\n"
        );
        let vcf_md = to_markdown(vcf.as_bytes()).unwrap();
        assert!(vcf_md.contains("鈴木, 太郎"), "got: {vcf_md}");
        assert!(vcf_md.contains("株式会社テスト;本社 / 開発部"), "got: {vcf_md}");
        assert!(vcf_md.contains("taro@example.jp"), "got: {vcf_md}");
        assert!(vcf_md.contains("090-0000-0000"), "got: {vcf_md}");
    }
}
