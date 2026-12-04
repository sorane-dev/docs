// SPDX-License-Identifier: AGPL-3.0-only
//! Bounded ASN.1 structure for showing original byte ranges and BER diagnostics.

use der::asn1::ObjectIdentifier;
use serde::Serialize;

const MAX_DEPTH: usize = 32;
const MAX_NODES: usize = 250_000;
pub(super) const MAX_VISIBLE_NODES: usize = 256;

#[derive(Clone, Debug, Serialize)]
pub struct Node {
    pub depth: usize,
    pub class: &'static str,
    pub tag: u32,
    pub name: &'static str,
    pub constructed: bool,
    pub offset: usize,
    pub value_offset: usize,
    pub value_length: usize,
    pub end: usize,
    pub indefinite_length: bool,
    pub value: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Tree {
    pub nodes: Vec<Node>,
    pub node_count: usize,
    pub issue: Option<Issue>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Issue {
    pub offset: usize,
    pub message: &'static str,
}

fn issue(offset: usize, message: &'static str) -> Issue {
    Issue { offset, message }
}

pub(super) fn parse(data: &[u8]) -> Tree {
    let mut tree = Tree {
        nodes: Vec::new(),
        node_count: 0,
        issue: None,
    };
    tree.issue = walk(data, 0, data.len(), 0, false, &mut tree).err();
    tree
}

fn walk(
    data: &[u8],
    mut cursor: usize,
    limit: usize,
    depth: usize,
    indefinite: bool,
    tree: &mut Tree,
) -> Result<usize, Issue> {
    if depth > MAX_DEPTH {
        return Err(issue(cursor, "ASN.1 depth limit reached"));
    }
    while cursor < limit {
        if data[cursor..limit].starts_with(&[0, 0]) {
            return if indefinite {
                Ok(cursor + 2)
            } else {
                Err(issue(cursor, "Unexpected end-of-contents marker"))
            };
        }
        if tree.node_count == MAX_NODES {
            return Err(issue(cursor, "ASN.1 node limit reached"));
        }
        let offset = cursor;
        let first = data[cursor];
        cursor += 1;
        let class =
            ["Universal", "Application", "Context-specific", "Private"][(first >> 6) as usize];
        let constructed = first & 0x20 != 0;
        let mut tag = u32::from(first & 31);
        if tag == 0 && first >> 6 == 0 {
            return Err(issue(offset, "Invalid universal tag zero"));
        }
        if tag == 31 {
            tag = 0;
            loop {
                let byte = take(data, &mut cursor, limit)?;
                if tag == 0 && byte == 0x80 {
                    return Err(issue(offset, "Non-minimal ASN.1 tag"));
                }
                tag = tag
                    .checked_mul(128)
                    .and_then(|n| n.checked_add(u32::from(byte & 127)))
                    .ok_or_else(|| issue(offset, "ASN.1 tag exceeds supported range"))?;
                if byte & 128 == 0 {
                    break;
                }
            }
            if tag < 31 {
                return Err(issue(offset, "Non-minimal ASN.1 tag"));
            }
        }
        let length_byte = take(data, &mut cursor, limit)?;
        let node_indefinite = length_byte == 128;
        let mut length = usize::from(length_byte & 127);
        if node_indefinite && !constructed {
            return Err(issue(offset, "Indefinite length on a primitive value"));
        }
        if length_byte > 128 {
            let octets = length;
            length = 0;
            if length_byte == 255 {
                return Err(issue(offset, "Reserved ASN.1 length byte"));
            }
            for _ in 0..octets {
                let byte = take(data, &mut cursor, limit)?;
                length = length
                    .checked_mul(256)
                    .and_then(|n| n.checked_add(usize::from(byte)))
                    .ok_or_else(|| issue(offset, "ASN.1 length exceeds supported range"))?;
            }
        }
        let end = cursor
            .checked_add(length)
            .filter(|&end| end <= limit)
            .ok_or_else(|| issue(offset, "ASN.1 value extends past its container"))?;
        tree.node_count += 1;
        let index = tree.nodes.len();
        if index < MAX_VISIBLE_NODES {
            tree.nodes.push(Node {
                depth,
                class,
                tag,
                name: tag_name(first >> 6, tag),
                constructed,
                offset,
                value_offset: cursor,
                value_length: length,
                end,
                indefinite_length: node_indefinite,
                value: (!constructed).then(|| display_value(first >> 6, tag, &data[cursor..end])),
            });
        }
        cursor = if node_indefinite {
            let result = walk(data, cursor, limit, depth + 1, true, tree)?;
            if index < MAX_VISIBLE_NODES {
                let node = &mut tree.nodes[index];
                node.end = result;
                node.value_length = result - node.value_offset - 2;
            }
            result
        } else {
            if constructed {
                walk(data, cursor, end, depth + 1, false, tree)?;
            }
            end
        };
    }
    if indefinite {
        Err(issue(cursor, "Missing ASN.1 end-of-contents marker"))
    } else {
        Ok(cursor)
    }
}

fn take(data: &[u8], cursor: &mut usize, limit: usize) -> Result<u8, Issue> {
    if *cursor == limit {
        return Err(issue(*cursor, "Truncated ASN.1 tag or length"));
    }
    let byte = data[*cursor];
    *cursor += 1;
    Ok(byte)
}

fn tag_name(class: u8, tag: u32) -> &'static str {
    if class != 0 {
        return "Tagged value";
    }
    match tag {
        1 => "BOOLEAN",
        2 => "INTEGER",
        3 => "BIT STRING",
        4 => "OCTET STRING",
        5 => "NULL",
        6 => "OBJECT IDENTIFIER",
        10 => "ENUMERATED",
        12 => "UTF8String",
        16 => "SEQUENCE",
        17 => "SET",
        18 => "NumericString",
        19 => "PrintableString",
        20 => "TeletexString",
        22 => "IA5String",
        23 => "UTCTime",
        24 => "GeneralizedTime",
        26 => "VisibleString",
        28 => "UniversalString",
        30 => "BMPString",
        _ => "Universal value",
    }
}

fn display_value(class: u8, tag: u32, data: &[u8]) -> String {
    if class == 0 {
        match tag {
            1 if data.len() == 1 => return (data[0] != 0).to_string(),
            5 if data.is_empty() => return "NULL".into(),
            6 => {
                if let Ok(oid) = ObjectIdentifier::from_bytes(data) {
                    return super::oid_label(oid);
                }
            }
            12 | 18 | 19 | 22 | 23 | 24 | 26 => {
                if let Ok(value) = std::str::from_utf8(data) {
                    return super::short(value);
                }
            }
            _ => {}
        }
    }
    super::hex(data)
}
