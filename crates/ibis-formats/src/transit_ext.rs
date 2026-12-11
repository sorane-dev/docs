// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust reader for public-transit realtime and European/international XML standards:
//! - GTFS-Realtime (`.pb`, Protobuf `FeedMessage`)
//! - NeTEx XML (`http://www.netex.org.uk/netex` `PublicationDelivery`)

use std::fmt::Write;


use crate::format_util::{
    DEFAULT_MAX_XML_BYTES, DEFAULT_MAX_XML_NODES, decode_xml_bytes, escape_md_cell,
    parse_xml_bounded,
};
use crate::{Error, Opened};

const NETEX_NS: &str = "http://www.netex.org.uk/netex";

pub fn is_netex_xml(data: &[u8]) -> bool {
    crate::format_util::matches_xml_root(data, |name, ns| {
        name == "PublicationDelivery" && ns == NETEX_NS
    })
}

// --- Minimal Protobuf wire decoder for GTFS-Realtime FeedMessage ---

fn read_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut val = 0u64;
    let mut shift = 0u32;
    while *pos < buf.len() && shift < 64 {
        let b = buf[*pos];
        *pos += 1;
        val |= u64::from(b & 0x7f) << shift;
        if (b & 0x80) == 0 {
            return Some(val);
        }
        shift += 7;
    }
    None
}

fn read_len_delimited<'a>(buf: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    let len = usize::try_from(read_varint(buf, pos)?).ok()?;
    let end = pos.checked_add(len)?;
    let slice = buf.get(*pos..end)?;
    *pos = end;
    Some(slice)
}

fn skip_field(buf: &[u8], pos: &mut usize, wire_type: u64) -> Option<()> {
    match wire_type {
        0 => {
            read_varint(buf, pos)?;
        }
        1 => {
            *pos = pos.checked_add(8)?;
            if *pos > buf.len() {
                return None;
            }
        }
        2 => {
            read_len_delimited(buf, pos)?;
        }
        5 => {
            *pos = pos.checked_add(4)?;
            if *pos > buf.len() {
                return None;
            }
        }
        _ => return None,
    }
    Some(())
}

struct GtfsRtHeader {
    version: String,
    timestamp: Option<u64>,
}

struct GtfsRtEntity {
    id: String,
    kind: &'static str,
}

fn parse_gtfs_rt_header(buf: &[u8]) -> Option<GtfsRtHeader> {
    let mut pos = 0usize;
    let mut version = None;
    let mut timestamp = None;
    while pos < buf.len() {
        let tag = read_varint(buf, &mut pos)?;
        let field = tag >> 3;
        let wire = tag & 0x07;
        match (field, wire) {
            (1, 2) => {
                let bytes = read_len_delimited(buf, &mut pos)?;
                let s = std::str::from_utf8(bytes).ok()?;
                version = Some(s.to_string());
            }
            (3, 0) => {
                timestamp = read_varint(buf, &mut pos);
            }
            _ => skip_field(buf, &mut pos, wire)?,
        }
    }
    Some(GtfsRtHeader {
        version: version?,
        timestamp,
    })
}

fn parse_gtfs_rt_entity(buf: &[u8]) -> Option<GtfsRtEntity> {
    let mut pos = 0usize;
    let mut id = None;
    let mut kind = "Other";
    while pos < buf.len() {
        let tag = read_varint(buf, &mut pos)?;
        let field = tag >> 3;
        let wire = tag & 0x07;
        match (field, wire) {
            (1, 2) => {
                let bytes = read_len_delimited(buf, &mut pos)?;
                let s = std::str::from_utf8(bytes).ok()?;
                id = Some(s.to_string());
            }
            (3, 2) => {
                kind = "TripUpdate";
                skip_field(buf, &mut pos, wire)?;
            }
            (4, 2) => {
                kind = "VehiclePosition";
                skip_field(buf, &mut pos, wire)?;
            }
            (5, 2) => {
                kind = "Alert";
                skip_field(buf, &mut pos, wire)?;
            }
            _ => skip_field(buf, &mut pos, wire)?,
        }
    }
    Some(GtfsRtEntity { id: id?, kind })
}

fn parse_gtfs_rt(buf: &[u8]) -> Option<(GtfsRtHeader, Vec<GtfsRtEntity>)> {
    if buf.is_empty() || buf.len() > 16 * 1024 * 1024 {
        return None;
    }
    let mut pos = 0usize;
    let mut header = None;
    let mut entities = Vec::new();
    while pos < buf.len() {
        let tag = read_varint(buf, &mut pos)?;
        let field = tag >> 3;
        let wire = tag & 0x07;
        match (field, wire) {
            (1, 2) => {
                let sub = read_len_delimited(buf, &mut pos)?;
                header = parse_gtfs_rt_header(sub);
            }
            (2, 2) => {
                let sub = read_len_delimited(buf, &mut pos)?;
                if let Some(ent) = parse_gtfs_rt_entity(sub)
                    && entities.len() < 1_000
                {
                    entities.push(ent);
                }
            }
            _ => skip_field(buf, &mut pos, wire)?,
        }
    }
    let hdr = header?;
    // Validate plausible GTFS-RT version string ("1.0" or "2.0")
    if !hdr.version.starts_with("1.") && !hdr.version.starts_with("2.") {
        return None;
    }
    Some((hdr, entities))
}

pub fn is_gtfs_rt(data: &[u8]) -> bool {
    // Reject text formats quickly
    if data.starts_with(b"<") || data.starts_with(b"{") || data.starts_with(b"PK\x03\x04") {
        return false;
    }
    parse_gtfs_rt(data).is_some()
}

pub fn is_transit_ext(data: &[u8]) -> bool {
    is_netex_xml(data) || is_gtfs_rt(data)
}

fn render_netex(data: &[u8]) -> Result<String, Error> {
    let text = decode_xml_bytes(data);
    let doc = parse_xml_bounded(
        &text,
        "NeTEx XML",
        DEFAULT_MAX_XML_BYTES,
        DEFAULT_MAX_XML_NODES,
    )?;
    let root = doc.root_element();
    let ts = root
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "PublicationTimestamp")
        .and_then(|n| n.text())
        .unwrap_or("-");
    let participant = root
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "ParticipantRef")
        .and_then(|n| n.text())
        .unwrap_or("-");
    let lines = root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "Line")
        .count();
    let stops = root
        .descendants()
        .filter(|n| n.is_element() && matches!(n.tag_name().name(), "StopPlace" | "ScheduledStopPoint"))
        .count();

    let mut md = String::from("# NeTEx (Network Timetable Exchange) XML\n\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(md, "| 公開日時 | `{}` |", escape_md_cell(ts));
    let _ = writeln!(md, "| 事業者参照 (ParticipantRef) | `{}` |", escape_md_cell(participant));
    let _ = writeln!(md, "| 路線 (Line) 数 | {} |", lines);
    let _ = writeln!(md, "| 停留所 / 駅数 | {} |", stops);
    Ok(md)
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    if is_netex_xml(data) {
        return render_netex(data);
    }
    let (hdr, entities) =
        parse_gtfs_rt(data).ok_or_else(|| Error::new("Not a valid GTFS-Realtime Protobuf"))?;
    let trip_updates = entities.iter().filter(|e| e.kind == "TripUpdate").count();
    let vehicles = entities
        .iter()
        .filter(|e| e.kind == "VehiclePosition")
        .count();
    let alerts = entities.iter().filter(|e| e.kind == "Alert").count();

    let mut md = String::from("# GTFS-Realtime フィード (`.pb`)\n\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(md, "| GTFS-RT バージョン | `{}` |", escape_md_cell(&hdr.version));
    if let Some(ts) = hdr.timestamp {
        let _ = writeln!(md, "| タイムスタンプ (Unix) | `{ts}` |");
    }
    let _ = writeln!(md, "| エンティティ数 | {} 件 |", entities.len());
    let _ = writeln!(md, "| TripUpdate / VehiclePosition / Alert | {trip_updates} / {vehicles} / {alerts} |");

    if !entities.is_empty() {
        md.push_str("\n## エンティティ一覧 (先頭 50 件)\n\n| Entity ID | 種別 |\n| --- | --- |\n");
        for e in entities.iter().take(50) {
            let _ = writeln!(md, "| `{}` | `{}` |", escape_md_cell(&e.id), e.kind);
        }
    }
    Ok(md)
}

pub fn open(data: &[u8]) -> Result<Opened, Error> {
    let md = to_markdown(data)?;
    crate::markdown::open_markdown(md.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gtfs_rt_protobuf_and_netex_xml() {
        // FeedMessage { header: { gtfs_realtime_version: "2.0", timestamp: 1700000000 }, entity: [{ id: "E1", vehicle: {} }] }
        let mut hdr = Vec::new();
        hdr.extend_from_slice(&[0x0a, 0x03, b'2', b'.', b'0']); // field 1 string "2.0"
        hdr.extend_from_slice(&[0x18, 0x80, 0x88, 0xde, 0xaa, 0x06]); // field 3 varint

        let mut ent = Vec::new();
        ent.extend_from_slice(&[0x0a, 0x02, b'E', b'1']); // field 1 id "E1"
        ent.extend_from_slice(&[0x22, 0x00]); // field 4 vehicle (empty bytes)

        let mut msg = Vec::new();
        msg.push(0x0a);
        msg.push(hdr.len() as u8);
        msg.extend_from_slice(&hdr);
        msg.push(0x12);
        msg.push(ent.len() as u8);
        msg.extend_from_slice(&ent);

        assert!(is_gtfs_rt(&msg));
        let md = to_markdown(&msg).unwrap();
        assert!(md.contains("2.0"));
        assert!(md.contains("VehiclePosition"));
        assert!(md.contains("E1"));

        let netex = r#"<?xml version="1.0" encoding="UTF-8"?>
<PublicationDelivery xmlns="http://www.netex.org.uk/netex" version="1.0">
  <PublicationTimestamp>2026-12-10T00:00:00Z</PublicationTimestamp>
  <ParticipantRef>JP-BUS-01</ParticipantRef>
</PublicationDelivery>"#
        .as_bytes();
        assert!(is_netex_xml(netex));
        assert!(to_markdown(netex).unwrap().contains("JP-BUS-01"));
    }

    #[test]
    fn rejects_overflowing_protobuf_varint_length_without_panic() {
        // Field 1 (wire type 2 = length-delimited) with varint length = u64::MAX
        let crafted = [
            0x0a, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01, 0x41,
        ];
        assert!(!is_gtfs_rt(&crafted));
        assert!(to_markdown(&crafted).is_err());
    }
}
