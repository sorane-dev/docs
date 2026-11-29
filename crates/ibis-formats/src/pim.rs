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

fn decode_text_auto(data: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(data) {
        return s.to_string();
    }
    if data.windows(3).any(|w| w == b"\x1b$B" || w == b"\x1b(B" || w == b"\x1b$@") {
        return encoding_rs::ISO_2022_JP.decode(data).0.into_owned();
    }
    encoding_rs::SHIFT_JIS.decode(data).0.into_owned()
}

fn parse_ics(data: &[u8]) -> Vec<CalEvent> {
    let text = decode_text_auto(data);
    let mut events = Vec::new();
    let mut cur: Option<CalEvent> = None;

    for line in unfold_ical_lines(&text) {
        if line == "BEGIN:VEVENT" || line == "BEGIN:VTODO" {
            cur = Some(CalEvent {
                summary: String::new(),
                start: String::new(),
                end: String::new(),
                location: String::new(),
            });
        } else if line == "END:VEVENT" || line == "END:VTODO" {
            if let Some(ev) = cur.take() {
                events.push(ev);
            }
        } else if let Some(ev) = cur.as_mut() {
            if let Some((k, v)) = line.split_once(':') {
                let key = k.split(';').next().unwrap_or(k).trim();
                match key {
                    "SUMMARY" => ev.summary = v.trim().to_string(),
                    "DTSTART" => ev.start = v.trim().to_string(),
                    "DTEND" | "DUE" => ev.end = v.trim().to_string(),
                    "LOCATION" => ev.location = v.trim().to_string(),
                    _ => {}
                }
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
        } else if let Some(c) = cur.as_mut() {
            if let Some((k, v)) = line.split_once(':') {
                let key = k.split(';').next().unwrap_or(k).trim().to_ascii_uppercase();
                match key.as_str() {
                    "FN" => c.fn_name = v.trim().to_string(),
                    "ORG" => c.org = v.trim().replace(';', " / "),
                    "TITLE" => c.title = v.trim().to_string(),
                    "EMAIL" if c.email.is_empty() => c.email = v.trim().to_string(),
                    "TEL" if c.tel.is_empty() => c.tel = v.trim().to_string(),
                    _ => {}
                }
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

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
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
}
