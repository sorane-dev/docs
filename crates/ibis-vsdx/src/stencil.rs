// SPDX-License-Identifier: AGPL-3.0-only
//! Visio stencil (`.vssx`) master extraction.

use std::collections::HashMap;

use roxmltree::Document;

const EMU_PER_INCH: f64 = 914_400.0;
const MAX_VSSX_BYTES: usize = 32 * 1024 * 1024;
const MAX_XML_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VssxMaster {
    pub id: String,
    pub name: String,
    pub width_emu: i64,
    pub height_emu: i64,
    pub preset: &'static str,
    pub fill_hex: u32,
}

fn parse_hex_color(raw: &str) -> Option<u32> {
    let s = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        u32::from_str_radix(s, 16).ok()
    } else {
        None
    }
}

fn classify_master_preset(name: &str, has_ellipse: bool) -> &'static str {
    if has_ellipse {
        return "ellipse";
    }
    let lower = name.to_ascii_lowercase();
    if lower.contains("decision") || lower.contains("diamond") {
        "diamond"
    } else if lower.contains("terminator") || lower.contains("start") || lower.contains("end") || lower.contains("oval") {
        "ellipse"
    } else if lower.contains("data") || lower.contains("parallelogram") {
        "parallelogram"
    } else if lower.contains("round") || lower.contains("card") || lower.contains("cloud") || lower.contains("zone") {
        "roundRect"
    } else {
        "rect"
    }
}

/// Parses Visio `.vssx` stencil masters from `visio/masters/masters.xml` and `masterN.xml`.
pub fn parse_vssx_masters(bytes: &[u8]) -> Result<Vec<VssxMaster>, String> {
    if bytes.len() > MAX_VSSX_BYTES {
        return Err("VSSX stencil exceeds 32 MiB limit".into());
    }
    let archive = ibis_formats::zip::Archive::new(bytes)
        .map_err(|_| "Invalid VSSX archive".to_string())?;

    let masters_xml_bytes = archive
        .read_bounded("visio/masters/masters.xml", MAX_XML_BYTES)
        .map_err(|e| format!("Failed to read visio/masters/masters.xml: {e}"))?
        .ok_or_else(|| "Missing visio/masters/masters.xml in VSSX".to_string())?;
    let masters_xml = std::str::from_utf8(&masters_xml_bytes)
        .map_err(|_| "visio/masters/masters.xml is not UTF-8".to_string())?;
    let masters_doc = Document::parse(masters_xml)
        .map_err(|_| "Invalid XML in visio/masters/masters.xml".to_string())?;

    let mut rel_targets: HashMap<String, String> = HashMap::new();
    if let Ok(Some(rels_bytes)) = archive.read_bounded("visio/masters/_rels/masters.xml.rels", MAX_XML_BYTES)
        && let Ok(rels_xml) = std::str::from_utf8(&rels_bytes)
        && let Ok(rels_doc) = Document::parse(rels_xml)
    {
        for rel in rels_doc.descendants().filter(|n| n.tag_name().name() == "Relationship") {
            if let (Some(id), Some(target)) = (rel.attribute("Id"), rel.attribute("Target")) {
                let normalized = if target.starts_with("visio/") {
                    target.to_owned()
                } else {
                    format!("visio/masters/{}", target.trim_start_matches("./"))
                };
                rel_targets.insert(id.to_owned(), normalized);
            }
        }
    }

    let mut out = Vec::new();
    for m in masters_doc.descendants().filter(|n| n.tag_name().name() == "Master") {
        if m.attribute("Hidden") == Some("1") {
            continue;
        }
        let id = m.attribute("ID").unwrap_or("").trim().to_owned();
        let name = m
            .attribute("Name")
            .or_else(|| m.attribute("NameU"))
            .unwrap_or("Shape")
            .trim()
            .to_owned();
        if id.is_empty() || name.is_empty() {
            continue;
        }

        let mut width_emu = 1_800_000i64;
        let mut height_emu = 900_000i64;
        let mut fill_hex = 0x4472c4u32;
        let mut has_ellipse = false;

        let rel_id = m
            .descendants()
            .find(|n| n.tag_name().name() == "Rel")
            .and_then(|n| n.attribute(("http://schemas.openxmlformats.org/officeDocument/2006/relationships", "id")).or_else(|| n.attribute("r:id")));
        let candidate_path = rel_id
            .and_then(|rid| rel_targets.get(rid))
            .cloned()
            .unwrap_or_else(|| format!("visio/masters/master{id}.xml"));

        if let Ok(Some(m_bytes)) = archive.read_bounded(&candidate_path, MAX_XML_BYTES)
            && let Ok(m_xml) = std::str::from_utf8(&m_bytes)
            && let Ok(m_doc) = Document::parse(m_xml)
        {
            for cell in m_doc.descendants().filter(|n| n.tag_name().name() == "Cell") {
                let cname = cell.attribute("N").unwrap_or("");
                let cval = cell.attribute("V").unwrap_or("");
                match cname {
                    "Width" => {
                        if let Ok(inches) = cval.parse::<f64>()
                            && inches.is_finite()
                            && inches > 0.05
                        {
                            width_emu = ((inches * EMU_PER_INCH) as i64).clamp(450_000, 6_000_000);
                        }
                    }
                    "Height" => {
                        if let Ok(inches) = cval.parse::<f64>()
                            && inches.is_finite()
                            && inches > 0.05
                        {
                            height_emu = ((inches * EMU_PER_INCH) as i64).clamp(300_000, 4_500_000);
                        }
                    }
                    "FillForegnd" => {
                        if let Some(hex) = parse_hex_color(cval) {
                            fill_hex = hex;
                        }
                    }
                    _ => {}
                }
            }
            has_ellipse = m_doc.descendants().any(|n| n.tag_name().name() == "Ellipse");
        }

        let preset = classify_master_preset(&name, has_ellipse);
        out.push(VssxMaster {
            id,
            name,
            width_emu,
            height_emu,
            preset,
            fill_hex,
        });
        if out.len() >= 120 {
            break;
        }
    }

    if out.is_empty() {
        return Err("No masters found in VSSX stencil".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_ooxml::zip::{EntryMeta, Writer};

    #[test]
    fn parses_vssx_masters_and_dimensions() {
        let mut zw = Writer::new();
        zw.add(
            "visio/masters/masters.xml",
            EntryMeta::new(),
            br##"<?xml version="1.0" encoding="UTF-8"?>
<Masters xmlns="http://schemas.microsoft.com/office/visio/2012/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <Master ID="1" Name="Gateway" NameU="Gateway">
    <Rel r:id="rId1"/>
  </Master>
  <Master ID="2" Name="Decision" NameU="Decision"/>
</Masters>"##,
        )
        .unwrap();
        zw.add(
            "visio/masters/_rels/masters.xml.rels",
            EntryMeta::new(),
            br##"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Target="master1.xml"/>
</Relationships>"##,
        )
        .unwrap();
        zw.add(
            "visio/masters/master1.xml",
            EntryMeta::new(),
            br##"<?xml version="1.0" encoding="UTF-8"?>
<MasterContents xmlns="http://schemas.microsoft.com/office/visio/2012/main">
  <Shapes><Shape ID="1">
    <Cell N="Width" V="2.0"/>
    <Cell N="Height" V="1.0"/>
    <Cell N="FillForegnd" V="#EA8A00"/>
  </Shape></Shapes>
</MasterContents>"##,
        )
        .unwrap();
        let buf = zw.finish().unwrap();

        let masters = parse_vssx_masters(&buf).unwrap();
        assert_eq!(masters.len(), 2);
        assert_eq!(masters[0].name, "Gateway");
        assert_eq!(masters[0].width_emu, 1_828_800);
        assert_eq!(masters[0].fill_hex, 0xEA8A00);
        assert_eq!(masters[1].preset, "diamond");
    }
}
