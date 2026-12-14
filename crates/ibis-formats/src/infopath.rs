//! Microsoft InfoPath (`.xml` form data & `.xsn` MS-CAB template) inspector, form layout SVG renderer, and Markdown exporter.

use std::collections::HashMap;

use roxmltree::Node;

use crate::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoPathField {
    pub path: String,
    pub label: String,
    pub value: String,
    pub xsd_type: Option<String>,
    pub required: bool,
    pub max_chars: Option<usize>,
    pub allowed_values: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoPathSummary {
    pub is_template_xsn: bool,
    pub form_name: String,
    pub root_element: Option<String>,
    pub root_namespace: Option<String>,
    pub solution_version: Option<String>,
    pub product_version: Option<String>,
    pub href: Option<String>,
    pub views: Vec<String>,
    pub cab_files: Vec<(String, usize)>,
    pub fields: Vec<InfoPathField>,
}

/// Returns true when `data` is an InfoPath form XML (`<?mso-infoPathSolution ...?>`)
/// or an InfoPath `.xsn` template (MS-CAB containing `manifest.xsf`).
pub fn is_infopath(data: &[u8]) -> bool {
    if data.starts_with(b"MSCF") {
        if let Ok(entries) = parse_cab_entries(data) {
            return entries
                .iter()
                .any(|e| e.name.eq_ignore_ascii_case("manifest.xsf"));
        }
        return false;
    }
    let head = String::from_utf8_lossy(&data[..data.len().min(2048)]);
    head.contains("mso-infoPathSolution")
        || head.contains("schemas.microsoft.com/office/infopath")
}

struct CabEntry {
    name: String,
    uncompressed_size: usize,
    folder_index: u16,
    folder_offset: usize,
}

struct CabFolder {
    data_offset: usize,
    num_blocks: u16,
    comp_type: u16,
}

fn u16_le(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(off..off + 2)?.try_into().ok()?))
}

fn u32_le(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(off..off + 4)?.try_into().ok()?))
}

fn parse_cab_entries(data: &[u8]) -> Result<Vec<CabEntry>, Error> {
    if !data.starts_with(b"MSCF") || data.len() < 36 {
        return Err(Error::new("Not a valid MS-CAB archive"));
    }
    let flags = u16_le(data, 30).unwrap_or(0);
    let coff_files = u32_le(data, 16).unwrap_or(0) as usize;
    let c_folders = u16_le(data, 26).unwrap_or(0) as usize;
    let c_files = u16_le(data, 28).unwrap_or(0) as usize;

    let mut pos = 36usize;
    if flags & 0x0004 != 0 {
        let cb_cf_header = u16_le(data, pos).unwrap_or(0) as usize;
        pos = pos.saturating_add(4 + cb_cf_header);
    }
    if flags & 0x0001 != 0 {
        // prevCabinet + prevDisk
        for _ in 0..2 {
            while pos < data.len() && data[pos] != 0 {
                pos += 1;
            }
            pos += 1;
        }
    }
    if flags & 0x0002 != 0 {
        for _ in 0..2 {
            while pos < data.len() && data[pos] != 0 {
                pos += 1;
            }
            pos += 1;
        }
    }

    let _ = (c_folders, pos);
    let mut fpos = coff_files;
    let mut entries = Vec::with_capacity(c_files.min(512));
    for _ in 0..c_files {
        if fpos + 16 > data.len() {
            break;
        }
        let cb_file = u32_le(data, fpos).unwrap_or(0) as usize;
        let uoff_folder_start = u32_le(data, fpos + 4).unwrap_or(0) as usize;
        let i_folder = u16_le(data, fpos + 8).unwrap_or(0);
        fpos += 16;
        let name_start = fpos;
        while fpos < data.len() && data[fpos] != 0 {
            fpos += 1;
        }
        let name = String::from_utf8_lossy(&data[name_start..fpos]).to_string();
        fpos += 1;
        entries.push(CabEntry {
            name,
            uncompressed_size: cb_file,
            folder_index: i_folder,
            folder_offset: uoff_folder_start,
        });
    }
    Ok(entries)
}

fn extract_cab_files(data: &[u8]) -> Result<Vec<(String, Vec<u8>)>, Error> {
    if !data.starts_with(b"MSCF") || data.len() < 36 {
        return Err(Error::new("Not a valid MS-CAB archive"));
    }
    let flags = u16_le(data, 30).unwrap_or(0);
    let c_folders = u16_le(data, 26).unwrap_or(0) as usize;
    let mut pos = 36usize;
    let mut cb_cf_data = 0usize;
    if flags & 0x0004 != 0 {
        let cb_cf_header = u16_le(data, pos).unwrap_or(0) as usize;
        let cb_cf_folder = *data.get(pos + 2).unwrap_or(&0) as usize;
        cb_cf_data = *data.get(pos + 3).unwrap_or(&0) as usize;
        let _ = cb_cf_folder;
        pos = pos.saturating_add(4 + cb_cf_header);
    }
    if flags & 0x0001 != 0 {
        for _ in 0..2 {
            while pos < data.len() && data[pos] != 0 {
                pos += 1;
            }
            pos += 1;
        }
    }
    if flags & 0x0002 != 0 {
        for _ in 0..2 {
            while pos < data.len() && data[pos] != 0 {
                pos += 1;
            }
            pos += 1;
        }
    }

    let folder_reserved = if flags & 0x0004 != 0 {
        *data.get(38).unwrap_or(&0) as usize
    } else {
        0
    };

    let mut folders = Vec::with_capacity(c_folders);
    for _ in 0..c_folders {
        if pos + 8 > data.len() {
            break;
        }
        let coff_cab_start = u32_le(data, pos).unwrap_or(0) as usize;
        let c_cf_data = u16_le(data, pos + 4).unwrap_or(0);
        let type_compress = u16_le(data, pos + 6).unwrap_or(0);
        pos += 8 + folder_reserved;
        folders.push(CabFolder {
            data_offset: coff_cab_start,
            num_blocks: c_cf_data,
            comp_type: type_compress & 0x000f,
        });
    }

    let mut folder_buffers: Vec<Option<Vec<u8>>> = Vec::with_capacity(folders.len());
    for folder in &folders {
        let mut dpos = folder.data_offset;
        let mut buf = Vec::new();
        let mut ok = true;
        for _ in 0..folder.num_blocks {
            if dpos + 8 + cb_cf_data > data.len() {
                ok = false;
                break;
            }
            let cb_data = u16_le(data, dpos + 4).unwrap_or(0) as usize;
            let cb_uncomp = u16_le(data, dpos + 6).unwrap_or(0) as usize;
            let payload_start = dpos + 8 + cb_cf_data;
            let payload_end = payload_start + cb_data;
            if payload_end > data.len() {
                ok = false;
                break;
            }
            let payload = &data[payload_start..payload_end];
            match folder.comp_type {
                0 => buf.extend_from_slice(payload),
                1 => {
                    // MSZIP: 2-byte 'CK' signature + raw deflate
                    let deflate_slice = if payload.starts_with(b"CK") {
                        &payload[2..]
                    } else {
                        payload
                    };
                    if let Ok(decompressed) =
                        miniz_oxide::inflate::decompress_to_vec_with_limit(deflate_slice, 64 * 1024)
                    {
                        buf.extend_from_slice(&decompressed);
                    } else {
                        ok = false;
                        break;
                    }
                }
                _ => {
                    ok = false;
                    break;
                }
            }
            let _ = cb_uncomp;
            dpos = payload_end;
        }
        folder_buffers.push(if ok { Some(buf) } else { None });
    }

    let entries = parse_cab_entries(data)?;
    let mut out = Vec::new();
    for entry in entries {
        let content = folder_buffers
            .get(entry.folder_index as usize)
            .and_then(|opt| opt.as_ref())
            .and_then(|buf| {
                let end = entry.folder_offset.saturating_add(entry.uncompressed_size);
                buf.get(entry.folder_offset..end).map(|s| s.to_vec())
            })
            .unwrap_or_default();
        out.push((entry.name, content));
    }
    Ok(out)
}

fn parse_pi_attr(pi_data: &str, key: &str) -> Option<String> {
    let needle = format!("{key}=\"");
    if let Some(idx) = pi_data.find(&needle) {
        let rest = &pi_data[idx + needle.len()..];
        if let Some(end) = rest.find('"') {
            return Some(rest[..end].to_string());
        }
    }
    None
}

#[derive(Default)]
struct XsdFieldMeta {
    xsd_type: Option<String>,
    required: bool,
    max_chars: Option<usize>,
    allowed_values: Vec<String>,
}

fn collect_xml_fields(
    node: Node<'_, '_>,
    prefix: &str,
    schema_types: &HashMap<String, XsdFieldMeta>,
    xsl_labels: &HashMap<String, String>,
    out: &mut Vec<InfoPathField>,
) {
    if out.len() >= 250 {
        return;
    }
    let name = node.tag_name().name();
    let path = if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}/{name}")
    };

    let elem_children: Vec<Node<'_, '_>> = node.children().filter(|n| n.is_element()).collect();
    if elem_children.is_empty() {
        let val = node.text().map(str::trim).unwrap_or("").to_string();
        if !val.is_empty() || !schema_types.is_empty() {
            let label = xsl_labels
                .get(name)
                .cloned()
                .unwrap_or_else(|| name.to_string());
            let meta = schema_types.get(name);
            out.push(InfoPathField {
                path,
                label,
                value: val,
                xsd_type: meta.and_then(|m| m.xsd_type.clone()),
                required: meta.is_some_and(|m| m.required),
                max_chars: meta.and_then(|m| m.max_chars),
                allowed_values: meta.map(|m| m.allowed_values.clone()).unwrap_or_default(),
            });
        }
        return;
    }

    for child in elem_children {
        collect_xml_fields(child, &path, schema_types, xsl_labels, out);
    }
}

fn parse_xsd_types(xsd_bytes: &[u8]) -> HashMap<String, XsdFieldMeta> {
    let mut map = HashMap::new();
    let Ok(text) = std::str::from_utf8(xsd_bytes) else {
        return map;
    };
    let Ok(doc) = crate::format_util::parse_xml_bounded(
        text.trim_start_matches('\u{FEFF}'),
        "InfoPath XSD",
        crate::format_util::DEFAULT_MAX_XML_BYTES,
        crate::format_util::DEFAULT_MAX_XML_NODES,
    ) else {
        return map;
    };
    for node in doc.descendants().filter(|n| n.is_element()) {
        if node.tag_name().name() == "element"
            && let Some(name) = node.attribute("name")
        {
            let mut meta = XsdFieldMeta {
                xsd_type: node.attribute("type").map(str::to_string),
                required: node.attribute("minOccurs").is_some_and(|v| v != "0"),
                ..Default::default()
            };
            if meta.xsd_type.is_none()
                && let Some(restr) = node
                    .descendants()
                    .find(|n| n.is_element() && n.tag_name().name() == "restriction")
            {
                meta.xsd_type = restr.attribute("base").map(str::to_string);
            }
            if let Some(max_len) = node
                .descendants()
                .find(|n| n.is_element() && n.tag_name().name() == "maxLength")
                .and_then(|n| n.attribute("value"))
                .and_then(|v| v.parse::<usize>().ok())
            {
                meta.max_chars = Some(max_len);
            }
            for en in node
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "enumeration")
            {
                if let Some(v) = en.attribute("value") {
                    meta.allowed_values.push(v.to_string());
                }
            }
            if meta.xsd_type.is_some()
                || meta.required
                || meta.max_chars.is_some()
                || !meta.allowed_values.is_empty()
            {
                map.insert(name.to_string(), meta);
            }
        }
    }
    map
}

fn node_plain_text(node: Node<'_, '_>) -> String {
    let mut out = String::new();
    for desc in node.descendants() {
        if desc.is_text() {
            if let Some(t) = desc.text() {
                let s = t.trim();
                if !s.is_empty() {
                    if !out.is_empty() {
                        out.push(' ');
                    }
                    out.push_str(s);
                }
            }
        }
    }
    out
}

fn parse_view_xsl_labels(xsl_bytes: &[u8], out: &mut HashMap<String, String>) {
    let Ok(text) = std::str::from_utf8(xsl_bytes) else {
        return;
    };
    let Ok(doc) = crate::format_util::parse_xml_bounded(
        text.trim_start_matches('\u{FEFF}'),
        "InfoPath XSL",
        crate::format_util::DEFAULT_MAX_XML_BYTES,
        crate::format_util::DEFAULT_MAX_XML_NODES,
    ) else {
        return;
    };
    for tr in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("tr"))
    {
        let cells: Vec<Node<'_, '_>> = tr
            .children()
            .filter(|n| {
                n.is_element()
                    && (n.tag_name().name().eq_ignore_ascii_case("td")
                        || n.tag_name().name().eq_ignore_ascii_case("th"))
            })
            .collect();
        for i in 1..cells.len() {
            let label = node_plain_text(cells[i - 1]);
            if label.is_empty() || label.chars().count() > 40 {
                continue;
            }
            for desc in cells[i].descendants().filter(|n| n.is_element()) {
                let binding = desc
                    .attributes()
                    .find(|a| a.name() == "binding" || a.name() == "select")
                    .map(|a| a.value());
                if let Some(b) = binding {
                    let leaf = b
                        .rsplit('/')
                        .next()
                        .unwrap_or(b)
                        .rsplit(':')
                        .next()
                        .unwrap_or(b)
                        .trim();
                    if !leaf.is_empty() {
                        out.entry(leaf.to_string()).or_insert_with(|| label.clone());
                    }
                }
            }
        }
    }
}

/// Inspects an InfoPath `.xml` form or `.xsn` template package.
pub fn inspect_infopath(data: &[u8]) -> Result<InfoPathSummary, Error> {
    if data.starts_with(b"MSCF") {
        let entries = parse_cab_entries(data)?;
        let cab_files: Vec<(String, usize)> = entries
            .iter()
            .map(|e| (e.name.clone(), e.uncompressed_size))
            .collect();
        let extracted = extract_cab_files(data).unwrap_or_default();
        let find_file = |target: &str| -> Option<&[u8]> {
            extracted
                .iter()
                .find(|(n, b)| n.eq_ignore_ascii_case(target) && !b.is_empty())
                .map(|(_, b)| b.as_slice())
        };

        let mut form_name = "InfoPath テンプレート (.xsn)".to_string();
        let mut solution_version = None;
        let mut views = Vec::new();

        if let Some(xsf_bytes) = find_file("manifest.xsf") {
            if let Ok(xsf_str) = std::str::from_utf8(xsf_bytes) {
                if let Ok(doc) = crate::format_util::parse_xml_bounded(
                    xsf_str.trim_start_matches('\u{FEFF}'),
                    "InfoPath manifest.xsf",
                    crate::format_util::DEFAULT_MAX_XML_BYTES,
                    crate::format_util::DEFAULT_MAX_XML_NODES,
                ) {
                    let root = doc.root_element();
                    if let Some(name) = root.attribute("name").filter(|s| !s.is_empty()) {
                        form_name = name.to_string();
                    }
                    solution_version = root.attribute("solutionVersion").map(str::to_string);
                    for v in doc
                        .descendants()
                        .filter(|n| n.is_element() && n.tag_name().name() == "view")
                    {
                        if let Some(vn) = v.attribute("name") {
                            views.push(vn.to_string());
                        }
                    }
                }
            }
        }

        let schema_types = find_file("myschema.xsd")
            .map(parse_xsd_types)
            .unwrap_or_default();

        let mut xsl_labels = HashMap::new();
        for (name, bytes) in &extracted {
            if name.to_ascii_lowercase().ends_with(".xsl") && !bytes.is_empty() {
                parse_view_xsl_labels(bytes, &mut xsl_labels);
            }
        }

        let mut fields = Vec::new();
        let mut root_element = None;
        let mut root_namespace = None;
        if let Some(tmpl_bytes) = find_file("template.xml") {
            if let Ok(tmpl_str) = std::str::from_utf8(tmpl_bytes) {
                if let Ok(doc) = crate::format_util::parse_xml_bounded(
                    tmpl_str.trim_start_matches('\u{FEFF}'),
                    "InfoPath template.xml",
                    crate::format_util::DEFAULT_MAX_XML_BYTES,
                    crate::format_util::DEFAULT_MAX_XML_NODES,
                ) {
                    let r = doc.root_element();
                    root_element = Some(r.tag_name().name().to_string());
                    root_namespace = r.tag_name().namespace().map(str::to_string);
                    collect_xml_fields(
                        r,
                        "",
                        &schema_types,
                        &xsl_labels,
                        &mut fields,
                    );
                }
            }
        }

        return Ok(InfoPathSummary {
            is_template_xsn: true,
            form_name,
            root_element,
            root_namespace,
            solution_version,
            product_version: None,
            href: None,
            views,
            cab_files,
            fields,
        });
    }

    let text = crate::format_util::decode_xml_bytes(data);
    let clean = crate::format_util::strip_external_doctype(&text);
    let doc = crate::format_util::parse_xml_bounded(
        &clean,
        "InfoPath XML",
        crate::format_util::DEFAULT_MAX_XML_BYTES,
        crate::format_util::DEFAULT_MAX_XML_NODES,
    )?;

    let mut solution_version = None;
    let mut product_version = None;
    let mut href = None;
    let root_el = doc.root_element();
    let root_element = Some(root_el.tag_name().name().to_string());
    let root_namespace = root_el.tag_name().namespace().map(str::to_string);
    let mut form_name = root_el.tag_name().name().to_string();

    for node in doc.root().children() {
        if let Some(pi) = node.pi() {
            if pi.target == "mso-infoPathSolution" {
                let data_str = pi.value.unwrap_or("");
                solution_version = parse_pi_attr(data_str, "solutionVersion");
                product_version = parse_pi_attr(data_str, "productVersion");
                href = parse_pi_attr(data_str, "href");
                if let Some(n) = parse_pi_attr(data_str, "name").filter(|s| !s.is_empty()) {
                    form_name = n;
                }
            }
        }
    }

    let schema_types = HashMap::new();
    let xsl_labels = HashMap::new();
    let mut fields = Vec::new();
    collect_xml_fields(
        root_el,
        "",
        &schema_types,
        &xsl_labels,
        &mut fields,
    );

    Ok(InfoPathSummary {
        is_template_xsn: false,
        form_name,
        root_element,
        root_namespace,
        solution_version,
        product_version,
        href,
        views: Vec::new(),
        cab_files: Vec::new(),
        fields,
    })
}

use crate::format_util::escape_xml;

/// Renders an InfoPath form or template as a visual form-card SVG preview.
pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    let summary = inspect_infopath(data)?;
    let visible_fields: Vec<&InfoPathField> = summary.fields.iter().take(24).collect();
    if visible_fields.is_empty() {
        return Ok(crate::format_util::SvgCanvas::empty_placeholder());
    }

    let vw = 760.0;
    let header_h = 48.0;
    let row_h = 34.0;
    let pad = 20.0;
    let vh = header_h + visible_fields.len() as f64 * row_h + pad * 2.0;
    let badge = if summary.is_template_xsn {
        "InfoPath XSN"
    } else {
        "InfoPath Form"
    };

    let mut canvas = crate::format_util::SvgCanvas::new(vw, vh, "#f8fafc").with_header(
        &format!("[{badge}] {} ({} 項目)", summary.form_name, summary.fields.len()),
        38.0,
        "#0f172a",
    );
    let out = canvas.body_mut();

    for (idx, f) in visible_fields.iter().enumerate() {
        let y = header_h + pad + idx as f64 * row_h;
        let label_txt: String = f.label.chars().take(24).collect();
        let val_txt: String = if f.value.is_empty() {
            f.xsd_type
                .as_deref()
                .map(|t| format!("({t})"))
                .unwrap_or_else(|| "(未入力)".to_string())
        } else {
            f.value.chars().take(46).collect()
        };
        let val_color = if f.value.is_empty() {
            "#94a3b8"
        } else {
            "#0f172a"
        };

        out.push_str(&format!(
            "<rect x=\"20\" y=\"{y:.1}\" width=\"210\" height=\"26\" rx=\"3\" fill=\"#e2e8f0\"/>\n\
             <text x=\"28\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\" fill=\"#334155\">{}</text>\n\
             <rect x=\"236\" y=\"{y:.1}\" width=\"504\" height=\"26\" rx=\"3\" fill=\"#ffffff\" stroke=\"#cbd5e1\" stroke-width=\"1\"/>\n\
             <text x=\"246\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"11\" fill=\"{val_color}\">{}</text>\n",
            y + 17.0,
            escape_xml(&label_txt),
            y + 17.0,
            escape_xml(&val_txt)
        ));
    }

    Ok(canvas.finish())
}

/// Renders an InfoPath form or template as structured Markdown.
pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let s = inspect_infopath(data)?;
    let kind_label = if s.is_template_xsn {
        "Microsoft InfoPath テンプレート (`.xsn`)"
    } else {
        "Microsoft InfoPath フォームデータ (`.xml`)"
    };
    let mut out = format!("# {}\n\n", s.form_name);
    out.push_str("## フォーム概要\n\n");
    out.push_str("| 項目 | 内容 |\n| --- | --- |\n");
    out.push_str(&format!("| 種別 | {kind_label} |\n"));
    if let Some(sv) = &s.solution_version {
        out.push_str(&format!("| solutionVersion | `{sv}` |\n"));
    }
    if let Some(pv) = &s.product_version {
        out.push_str(&format!("| productVersion | `{pv}` |\n"));
    }
    if let Some(href) = &s.href {
        out.push_str(&format!("| テンプレート参照 | `{href}` |\n"));
    }
    if !s.views.is_empty() {
        out.push_str(&format!("| 定義ビュー | {} |\n", s.views.join(", ")));
    }
    out.push('\n');

    if !s.cab_files.is_empty() {
        out.push_str("## テンプレート収録ファイル (`.xsn` CAB)\n\n");
        out.push_str("| ファイル名 | サイズ (bytes) |\n| --- | ---: |\n");
        for (name, sz) in &s.cab_files {
            out.push_str(&format!("| `{name}` | {sz} |\n"));
        }
        out.push('\n');
    }

    if !s.fields.is_empty() {
        out.push_str("## フォーム項目一覧\n\n");
        out.push_str("| 項目パス | 値 | スキーマ型 |\n| --- | --- | --- |\n");
        for f in &s.fields {
            out.push_str(&format!(
                "| `{}` | {} | {} |\n",
                f.path.replace('|', "\\|"),
                f.value.replace('|', "\\|").replace(['\r', '\n'], " "),
                f.xsd_type.as_deref().unwrap_or("")
            ));
        }
    }

    Ok(out)
}

fn text_cell(s: &str) -> ibis_doc_model::CellValue {
    ibis_doc_model::CellValue::Text(s.to_string().into())
}

/// Open an InfoPath form XML or `.xsn` template as a multi-sheet XLSX workbook.
pub fn open_workbook(data: &[u8]) -> Result<crate::Opened, Error> {
    let s = inspect_infopath(data)?;
    crate::workbook_assembly::assemble(|tpl| {
        let mut sheets = Vec::new();
        let mut info_rows = vec![vec![text_cell("項目"), text_cell("値")]];
        info_rows.push(vec![text_cell("フォーム名"), text_cell(&s.form_name)]);
        info_rows.push(vec![
            text_cell("種別"),
            text_cell(if s.is_template_xsn {
                "InfoPath テンプレート (.xsn CAB)"
            } else {
                "InfoPath フォーム XML"
            }),
        ]);
        if let Some(sv) = &s.solution_version {
            info_rows.push(vec![text_cell("solutionVersion"), text_cell(sv)]);
        }
        if let Some(pv) = &s.product_version {
            info_rows.push(vec![text_cell("productVersion"), text_cell(pv)]);
        }
        if !s.views.is_empty() {
            info_rows.push(vec![text_cell("定義ビュー"), text_cell(&s.views.join(", "))]);
        }
        sheets.push((
            "概要".to_string(),
            crate::workbook_assembly::table_sheet(tpl, info_rows)?,
        ));

        let mut field_rows = vec![vec![
            text_cell("パス"),
            text_cell("ラベル"),
            text_cell("値"),
            text_cell("XSD型"),
        ]];
        for f in &s.fields {
            field_rows.push(vec![
                text_cell(&f.path),
                text_cell(&f.label),
                text_cell(&f.value),
                text_cell(f.xsd_type.as_deref().unwrap_or("")),
            ]);
        }
        sheets.push((
            "フィールド".to_string(),
            crate::workbook_assembly::table_sheet(tpl, field_rows)?,
        ));

        if !s.cab_files.is_empty() {
            let mut cab_rows = vec![vec![text_cell("ファイル名"), text_cell("サイズ (bytes)")]];
            for (name, sz) in &s.cab_files {
                cab_rows.push(vec![
                    text_cell(name),
                    ibis_doc_model::CellValue::Number(*sz as f64),
                ]);
            }
            sheets.push((
                "CAB構成".to_string(),
                crate::workbook_assembly::table_sheet(tpl, cab_rows)?,
            ));
        }
        Ok(sheets)
    })
}

impl InfoPathSummary {
    /// Convert extracted InfoPath form fields and XSD types into a unified `BindingSpec`.
    pub fn to_binding_spec(&self) -> crate::binding_ir::BindingSpec {
        use std::collections::BTreeMap;

        use crate::binding_ir::{
            Anchor, BindingNode, BindingSpec, BoundaryRules, Capability, Codec, Constraints,
            DocumentFormat, DocumentMatcher, FieldBinding, XmlRootMatcher,
        };
        let nodes = self
            .fields
            .iter()
            .map(|f| {
                let codec = match f.xsd_type.as_deref() {
                    Some(t) if t.ends_with("integer") || t.ends_with("int") || t.ends_with("long") => {
                        Codec::Integer
                    }
                    Some(t) if t.ends_with("boolean") => Codec::Bool,
                    Some(t) if t.ends_with("date") => Codec::DateIso,
                    _ => Codec::Text {
                        preserve_leading_zeros: false,
                    },
                };
                let segs: Vec<String> = f
                    .path
                    .split('/')
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                BindingNode::Field(FieldBinding {
                    path: f.path.trim_start_matches('/').replace('/', "."),
                    label: f.label.clone(),
                    anchors: vec![Anchor::XmlPath(segs)],
                    codec,
                    owner: None,
                    constraints: Constraints {
                        required: f.required,
                        max_chars: f.max_chars,
                        min_int: None,
                        max_int: None,
                        allowed_values: f.allowed_values.clone(),
                    },
                    unsupported_anchors: Vec::new(),
                })
            })
            .collect();

        let xml_root = self.root_element.as_ref().map(|name| XmlRootMatcher {
            namespace: self.root_namespace.clone().unwrap_or_default(),
            name: name.clone(),
            attributes: BTreeMap::new(),
            elements: Vec::new(),
        });

        BindingSpec {
            id: format!("infopath:{}", self.form_name),
            version: self
                .solution_version
                .clone()
                .unwrap_or_else(|| "1.0.0".to_string()),
            title: self.form_name.clone(),
            format: DocumentFormat::Xml,
            capability: Capability::ReadWrite,
            matcher: DocumentMatcher {
                xml_root,
                ..Default::default()
            },
            boundaries: BoundaryRules::default(),
            nodes,
        }
    }
}

/// Inspect an InfoPath XML or `.xsn` template and synthesize a `BindingSpec`.
pub fn inspect_to_binding_spec(data: &[u8]) -> Result<crate::binding_ir::BindingSpec, Error> {
    Ok(inspect_infopath(data)?.to_binding_spec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_uncompressed_cab(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut payload = Vec::new();
        let mut file_offsets = Vec::new();
        for &(_, content) in files {
            file_offsets.push((payload.len() as u32, content.len() as u32));
            payload.extend_from_slice(content);
        }
        let header_size = 36u32;
        let folder_size = 8u32;
        let coff_files = header_size + folder_size;
        let mut files_table = Vec::new();
        for (idx, &(name, _)) in files.iter().enumerate() {
            let (uoff, cb) = file_offsets[idx];
            files_table.extend_from_slice(&cb.to_le_bytes());
            files_table.extend_from_slice(&uoff.to_le_bytes());
            files_table.extend_from_slice(&0u16.to_le_bytes()); // folder 0
            files_table.extend_from_slice(&0u16.to_le_bytes()); // date
            files_table.extend_from_slice(&0u16.to_le_bytes()); // time
            files_table.extend_from_slice(&0u16.to_le_bytes()); // attribs
            files_table.extend_from_slice(name.as_bytes());
            files_table.push(0);
        }
        let data_offset = coff_files + files_table.len() as u32;
        let cb_cab = data_offset + 8 + payload.len() as u32;

        let mut out = Vec::new();
        out.extend_from_slice(b"MSCF");
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&cb_cab.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&coff_files.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.push(3);
        out.push(1);
        out.extend_from_slice(&1u16.to_le_bytes()); // 1 folder
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // setID
        out.extend_from_slice(&0u16.to_le_bytes()); // iCabinet

        // CFFOLDER
        out.extend_from_slice(&data_offset.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // 1 block
        out.extend_from_slice(&0u16.to_le_bytes()); // compType = NONE

        out.extend_from_slice(&files_table);

        // CFDATA
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        out.extend_from_slice(&payload);
        out
    }

    #[test]
    fn parses_infopath_form_xml_to_markdown_and_svg() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<?mso-infoPathSolution solutionVersion="1.0.0.5" productVersion="15.0.0" name="出張旅費申請書" href="file:///trip.xsn"?>
<my:myFields xmlns:my="http://schemas.microsoft.com/office/infopath/2003/myXSD/2026">
  <my:applicant>山田太郎</my:applicant>
  <my:department>総務課</my:department>
  <my:amount>15800</my:amount>
</my:myFields>"#;

        assert!(is_infopath(xml.as_bytes()));
        let summary = inspect_infopath(xml.as_bytes()).expect("inspect xml");
        assert_eq!(summary.form_name, "出張旅費申請書");
        assert_eq!(summary.fields.len(), 3);

        let md = to_markdown(xml.as_bytes()).expect("md");
        assert!(md.contains("出張旅費申請書"));
        assert!(md.contains("山田太郎"));

        let svg = to_svg(xml.as_bytes()).expect("svg");
        assert!(svg.contains("[InfoPath Form] 出張旅費申請書"));
        assert!(svg.contains("山田太郎"));
    }

    #[test]
    fn parses_infopath_xsn_cab_template() {
        let manifest = r#"<?xml version="1.0" encoding="UTF-8"?>
<xsf:xDocumentClass xmlns:xsf="http://schemas.microsoft.com/office/infopath/2003/solutionDefinition" name="経費精算テンプレート" solutionVersion="2.0.0.1">
  <xsf:views default="View 1"><xsf:view name="View 1"/></xsf:views>
</xsf:xDocumentClass>"#;
        let xsd = r#"<?xml version="1.0" encoding="UTF-8"?>
<xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema">
  <xsd:element name="expenseDate" type="xsd:date" minOccurs="1"/>
  <xsd:element name="totalYen" type="xsd:integer"/>
  <xsd:element name="category" minOccurs="1">
    <xsd:simpleType>
      <xsd:restriction base="xsd:string">
        <xsd:maxLength value="32"/>
        <xsd:enumeration value="旅費"/>
        <xsd:enumeration value="備品"/>
      </xsd:restriction>
    </xsd:simpleType>
  </xsd:element>
</xsd:schema>"#
            .as_bytes();
        let tmpl = r#"<?xml version="1.0" encoding="UTF-8"?>
<myFields><expenseDate>2026-04-01</expenseDate><totalYen/><category>旅費</category></myFields>"#
            .as_bytes();
        let view_xsl = r#"<?xml version="1.0" encoding="UTF-8"?>
<xsl:stylesheet xmlns:xsl="http://www.w3.org/1999/XSL/Transform" xmlns:xd="http://schemas.microsoft.com/office/infopath/2003">
  <table>
    <tr><td>精算日</td><td><span xd:binding="my:expenseDate"/></td></tr>
    <tr><td>合計金額</td><td><span xd:binding="my:totalYen"/></td></tr>
  </table>
</xsl:stylesheet>"#;

        let cab = build_uncompressed_cab(&[
            ("manifest.xsf", manifest.as_bytes()),
            ("myschema.xsd", xsd),
            ("template.xml", tmpl),
            ("view1.xsl", view_xsl.as_bytes()),
        ]);
        assert!(is_infopath(&cab));
        let summary = inspect_infopath(&cab).expect("inspect xsn");
        assert!(summary.is_template_xsn);
        assert_eq!(summary.views, vec!["View 1"]);
        assert_eq!(summary.fields.len(), 3);
        assert_eq!(summary.fields[0].label, "精算日");
        assert!(summary.fields[0].required);
        assert_eq!(summary.fields[1].label, "合計金額");
        assert_eq!(summary.fields[1].xsd_type.as_deref(), Some("xsd:integer"));
        assert_eq!(summary.fields[2].max_chars, Some(32));
        assert_eq!(summary.fields[2].allowed_values, vec!["旅費", "備品"]);

        let svg = to_svg(&cab).expect("xsn svg");
        assert!(svg.contains("[InfoPath XSN]"));
        assert!(svg.contains("合計金額"));
        assert!(svg.contains("(xsd:integer)"));

        let wb = open_workbook(&cab).expect("xsn workbook");
        let names: Vec<_> = wb
            .presentation
            .slides
            .iter()
            .filter_map(|s| s.name.as_deref())
            .collect();
        assert_eq!(names, vec!["概要", "フィールド", "CAB構成"]);

        let spec = inspect_to_binding_spec(&cab).expect("binding spec");
        assert_eq!(spec.nodes.len(), 3);
        assert_eq!(
            spec.matcher.xml_root.as_ref().map(|r| r.name.as_str()),
            Some("myFields")
        );
        assert!(matches!(
            &spec.nodes[1],
            crate::binding_ir::BindingNode::Field(f) if matches!(f.codec, crate::binding_ir::Codec::Integer)
        ));
        if let crate::binding_ir::BindingNode::Field(cat) = &spec.nodes[2] {
            assert!(cat.constraints.required);
            assert_eq!(cat.constraints.max_chars, Some(32));
            assert_eq!(cat.constraints.allowed_values, vec!["旅費", "備品"]);
        } else {
            panic!("expected Field");
        }
    }
}
