// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Deep OOXML leak-vector detection and sanitization hardening:
//! - Irreversible pixel cropping for `<a:srcRect>` cropped images
//! - Excel pivot cache & query/external-link/connection/hidden-name removal
//! - Embedded OLE/package object removal
//! - PowerPoint hidden slides (`show="0"`) & off-slide canvas object removal
//! - Document thumbnail (`docProps/thumbnail.*`) & printer settings removal
//! - Word remote/UNC `attachedTemplate` removal

use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;

use ibis_ooxml::{
    package::{Package, relationships_part, resolve},
    xml::{Document, NodeId},
};
use image::{ImageFormat, imageops};

use super::{RiskReport, SanitizeOptions, SanitizeResult};

const REL_IMAGE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image";

#[derive(Clone, Copy, Debug)]
struct CropFractions {
    l: i64,
    t: i64,
    r: i64,
    b: i64,
}

impl CropFractions {
    fn from_src_rect(doc: &Document, rect_id: NodeId) -> Self {
        let get = |attr: &str| {
            doc.attr(rect_id, attr)
                .and_then(|s| s.trim().parse::<i64>().ok())
                .unwrap_or(0)
                .clamp(0, 99_999)
        };
        Self {
            l: get("l"),
            t: get("t"),
            r: get("r"),
            b: get("b"),
        }
    }

    fn is_non_empty(&self) -> bool {
        (self.l > 0 || self.t > 0 || self.r > 0 || self.b > 0)
            && (self.l + self.r) < 100_000
            && (self.t + self.b) < 100_000
    }
}

fn attr_by_local<'a>(doc: &'a Document, id: NodeId, local: &str) -> Option<&'a str> {
    doc.attributes(id).iter().find_map(|a| {
        let name = a.name.rsplit_once(':').map_or(a.name.as_str(), |(_, l)| l);
        (name == local).then_some(a.value.as_str())
    })
}

fn attr_full_name_by_local(doc: &Document, id: NodeId, local: &str) -> Option<String> {
    doc.attributes(id).iter().find_map(|a| {
        let l = a.name.rsplit_once(':').map_or(a.name.as_str(), |(_, l)| l);
        (l == local).then(|| a.name.clone())
    })
}

fn rel_id_attr<'a>(doc: &'a Document, id: NodeId) -> Option<&'a str> {
    doc.attributes(id)
        .iter()
        .find_map(|a| {
            let (prefix, local) = a.name.rsplit_once(':')?;
            (!prefix.is_empty() && local == "id").then_some(a.value.as_str())
        })
        .or_else(|| doc.attr(id, "id"))
}

fn rel_id_attr_name(doc: &Document, id: NodeId) -> Option<String> {
    doc.attributes(id)
        .iter()
        .find_map(|a| {
            let (prefix, local) = a.name.rsplit_once(':')?;
            (!prefix.is_empty() && local == "id").then(|| a.name.clone())
        })
        .or_else(|| doc.attr(id, "id").map(|_| "id".to_string()))
}

fn is_crop_scan_xml(name: &str) -> bool {
    !name.contains("_rels")
        && name.ends_with(".xml")
        && (name.starts_with("word/")
            || (name.starts_with("ppt/slides/slide") && name.ends_with(".xml"))
            || (name.starts_with("xl/drawings/drawing") && name.ends_with(".xml")))
}

fn rels_source_for_rels_part(rels_part: &str) -> Option<String> {
    if rels_part == "_rels/.rels" {
        return Some(String::new());
    }
    let idx = rels_part.rfind("/_rels/")?;
    let prefix = &rels_part[..idx];
    let file_with_rels = &rels_part[idx + "/_rels/".len()..];
    let file = file_with_rels.strip_suffix(".rels")?;
    if prefix.is_empty() {
        Some(file.to_string())
    } else {
        Some(format!("{prefix}/{file}"))
    }
}

fn is_external_leak_rel(kind: &str, target: &str, external: bool) -> bool {
    let lower_target = target.trim().to_ascii_lowercase();
    let lower_kind = kind.to_ascii_lowercase();
    if lower_kind.ends_with("/attachedtemplate")
        || lower_kind.ends_with("/externallink")
        || lower_kind.ends_with("/externallinkpath")
        || lower_kind.ends_with("/connections")
        || lower_kind.ends_with("/querytable")
    {
        return true;
    }
    if external
        && (lower_target.starts_with("file:")
            || target.trim_start().starts_with("\\\\")
            || target.trim_start().starts_with("//"))
    {
        return true;
    }
    false
}

fn slide_size_emu(pkg: &Package) -> (i64, i64) {
    if pkg.contains("ppt/presentation.xml")
        && let Ok(doc) = pkg.xml("ppt/presentation.xml")
        && let Some(root) = doc.root_element()
        && let Some(sz) = doc.child(root, "sldSz")
    {
        let cx = doc
            .attr(sz, "cx")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(9_144_000);
        let cy = doc
            .attr(sz, "cy")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(6_858_000);
        if cx > 0 && cy > 0 {
            return (cx, cy);
        }
    }
    (9_144_000, 6_858_000)
}

fn ordered_pptx_slides(pkg: &Package) -> Vec<(usize, String, String)> {
    let mut out = Vec::new();
    let Ok(rels) = pkg.relationships("ppt/presentation.xml") else {
        return out;
    };
    let Ok(pres) = pkg.xml("ppt/presentation.xml") else {
        return out;
    };
    let Some(root) = pres.root_element() else {
        return out;
    };
    let Some(sld_id_lst) = pres.child(root, "sldIdLst") else {
        return out;
    };
    for (idx, sld_id) in pres.children_named(sld_id_lst, "sldId").enumerate() {
        let Some(rid) = rel_id_attr(&pres, sld_id) else {
            continue;
        };
        let Some(rel) = rels.iter().find(|r| r.id == rid) else {
            continue;
        };
        if let Some(target) = rel.target_part("ppt/presentation.xml") {
            out.push((idx + 1, rid.to_string(), target));
        }
    }
    out
}

fn shape_bbox_emu(doc: &Document, shape_id: NodeId) -> Option<(i64, i64, i64, i64)> {
    let xfrm = doc
        .child(shape_id, "spPr")
        .and_then(|p| doc.child(p, "xfrm"))
        .or_else(|| {
            doc.child(shape_id, "grpSpPr")
                .and_then(|p| doc.child(p, "xfrm"))
        })
        .or_else(|| doc.child(shape_id, "xfrm"))?;
    let off = doc.child(xfrm, "off")?;
    let ext = doc.child(xfrm, "ext")?;
    let x = doc.attr(off, "x")?.parse::<i64>().ok()?;
    let y = doc.attr(off, "y")?.parse::<i64>().ok()?;
    let cx = doc.attr(ext, "cx")?.parse::<i64>().ok()?;
    let cy = doc.attr(ext, "cy")?.parse::<i64>().ok()?;
    Some((x, y, cx, cy))
}

fn is_completely_off_slide(bbox: (i64, i64, i64, i64), slide_w: i64, slide_h: i64) -> bool {
    let (x, y, cx, cy) = bbox;
    let x2 = x.saturating_add(cx);
    let y2 = y.saturating_add(cy);
    x2 <= 0 || x >= slide_w || y2 <= 0 || y >= slide_h
}

pub(super) fn inspect_ooxml_hardening(
    pkg: &Package,
    part_names: &[String],
    report: &mut RiskReport,
) {
    // 1. Cropped images (<a:srcRect> inside <a:blipFill>)
    for name in part_names {
        if is_crop_scan_xml(name)
            && let Ok(doc) = pkg.xml(name)
        {
            for id in doc.descendants(Document::ROOT) {
                if doc.local_name(id) == "blipFill"
                    && let Some(src_rect) = doc.child(id, "srcRect")
                    && CropFractions::from_src_rect(&doc, src_rect).is_non_empty()
                {
                    report.cropped_images_count += 1;
                }
            }
        }
    }

    // 2. Hidden PPTX slides & off-slide canvas objects
    if pkg.contains("ppt/presentation.xml") {
        let (slide_w, slide_h) = slide_size_emu(pkg);
        let slides = ordered_pptx_slides(pkg);
        if !slides.is_empty() {
            for (num, _rid, target) in slides {
                if let Ok(sdoc) = pkg.xml(&target)
                    && let Some(root) = sdoc.root_element()
                {
                    if matches!(sdoc.attr(root, "show"), Some("0" | "false")) {
                        report.hidden_slides.push(num);
                    }
                    if let Some(c_sld) = sdoc.child(root, "cSld")
                        && let Some(sp_tree) = sdoc.child(c_sld, "spTree")
                    {
                        for child in sdoc.elements(sp_tree) {
                            if matches!(
                                sdoc.local_name(child),
                                "sp" | "pic" | "graphicFrame" | "cxnSp" | "grpSp"
                            ) && let Some(bbox) = shape_bbox_emu(&sdoc, child)
                                && is_completely_off_slide(bbox, slide_w, slide_h)
                            {
                                report.off_slide_objects_count += 1;
                            }
                        }
                    }
                }
            }
        } else {
            // Fallback for minimal slide fixtures without sldIdLst
            for (idx, name) in part_names
                .iter()
                .filter(|n| n.starts_with("ppt/slides/slide") && n.ends_with(".xml"))
                .enumerate()
            {
                if let Ok(sdoc) = pkg.xml(name)
                    && let Some(root) = sdoc.root_element()
                {
                    if matches!(sdoc.attr(root, "show"), Some("0" | "false")) {
                        report.hidden_slides.push(idx + 1);
                    }
                    if let Some(c_sld) = sdoc.child(root, "cSld")
                        && let Some(sp_tree) = sdoc.child(c_sld, "spTree")
                    {
                        for child in sdoc.elements(sp_tree) {
                            if matches!(
                                sdoc.local_name(child),
                                "sp" | "pic" | "graphicFrame" | "cxnSp" | "grpSp"
                            ) && let Some(bbox) = shape_bbox_emu(&sdoc, child)
                                && is_completely_off_slide(bbox, slide_w, slide_h)
                            {
                                report.off_slide_objects_count += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    // 3. Thumbnails & printer settings
    report.has_thumbnail = part_names
        .iter()
        .any(|n| n.starts_with("docProps/thumbnail."));
    report.printer_settings_parts = part_names
        .iter()
        .filter(|n| n.contains("/printerSettings/"))
        .cloned()
        .collect();

    // 4. External links, DB connections, query tables, external template relationships
    let mut ext_set: BTreeSet<String> = BTreeSet::new();
    for name in part_names {
        if ((name.starts_with("xl/externalLinks/")
            || name.starts_with("xl/queryTables/"))
            && !name.contains("_rels"))
            || name == "xl/connections.xml"
        {
            ext_set.insert(name.clone());
        }
        if name.ends_with(".rels")
            && let Some(source) = rels_source_for_rels_part(name)
            && let Ok(rels) = pkg.relationships(&source)
        {
            for rel in rels {
                if is_external_leak_rel(&rel.kind, &rel.target, rel.external) {
                    ext_set.insert(format!(
                        "{}: {}",
                        if source.is_empty() { "package" } else { &source },
                        rel.target
                    ));
                }
            }
        }
    }
    report.external_link_parts = ext_set.into_iter().collect();

    // 5. Hidden definedNames in xl/workbook.xml
    if pkg.contains("xl/workbook.xml")
        && let Ok(wb) = pkg.xml("xl/workbook.xml")
        && let Some(root) = wb.root_element()
        && let Some(defs) = wb.child(root, "definedNames")
    {
        for def in wb.children_named(defs, "definedName") {
            if matches!(wb.attr(def, "hidden"), Some("1" | "true")) {
                let dname = wb.attr(def, "name").unwrap_or("(unnamed)").to_string();
                report.hidden_defined_names.push(dname);
            }
        }
    }
}

pub(super) fn sanitize_ooxml_hardening(
    pkg: &mut Package,
    opts: &SanitizeOptions,
    res: &mut SanitizeResult,
) -> Result<(), String> {
    if opts.remove_thumbnails_and_printer_settings {
        strip_thumbnails_and_printer_settings(pkg, res)?;
    }
    if opts.remove_pivot_caches {
        strip_pivot_caches(pkg, res)?;
    }
    if opts.remove_embedded_objects {
        strip_embedded_objects(pkg, res)?;
    }
    if opts.remove_hidden_slides && pkg.contains("ppt/presentation.xml") {
        strip_hidden_slides(pkg, res)?;
    }
    if opts.remove_off_slide_objects && pkg.contains("ppt/presentation.xml") {
        strip_off_slide_objects(pkg, res)?;
    }
    if opts.remove_external_links_and_connections {
        strip_external_links_and_connections(pkg, res)?;
    }
    if opts.crop_images_irreversibly {
        crop_images_irreversibly(pkg, res)?;
    }
    Ok(())
}

fn strip_part_and_override(pkg: &mut Package, name: &str) -> Result<(), String> {
    if pkg.contains(name) {
        pkg.remove(name);
    }
    pkg.remove_override(name).map_err(|e| e.to_string())?;
    Ok(())
}

fn strip_thumbnails_and_printer_settings(
    pkg: &mut Package,
    res: &mut SanitizeResult,
) -> Result<(), String> {
    let parts: Vec<String> = pkg.names().map(str::to_string).collect();
    for p in &parts {
        if p.starts_with("docProps/thumbnail.") || p.contains("/printerSettings/") {
            strip_part_and_override(pkg, p)?;
            res.removed_thumbnails_and_printer_settings += 1;
        }
    }
    let rels_parts: Vec<String> = pkg
        .names()
        .filter(|n| n.ends_with(".rels"))
        .map(str::to_string)
        .collect();
    let mut removed_printer_rids_by_sheet: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for rpart in rels_parts {
        let Some(source) = rels_source_for_rels_part(&rpart) else {
            continue;
        };
        let mut drop_ids = Vec::new();
        if let Ok(doc) = pkg.xml(&rpart)
            && let Some(root) = doc.root_element()
        {
            for rel in doc.children_named(root, "Relationship") {
                let kind = doc.attr(rel, "Type").unwrap_or("");
                if kind.ends_with("/thumbnail") || kind.ends_with("/printerSettings") {
                    if let Some(id) = doc.attr(rel, "Id") {
                        drop_ids.push((id.to_string(), kind.ends_with("/printerSettings")));
                    }
                }
            }
        }
        if !drop_ids.is_empty() {
            let doc = pkg.xml_mut(&rpart).map_err(|e| e.to_string())?;
            if let Some(root) = doc.root_element() {
                let to_detach: Vec<NodeId> = doc
                    .children_named(root, "Relationship")
                    .filter(|&rel| {
                        doc.attr(rel, "Id")
                            .is_some_and(|id| drop_ids.iter().any(|(d, _)| d == id))
                    })
                    .collect();
                for node in to_detach {
                    doc.detach(node);
                }
            }
            for (id, is_printer) in drop_ids {
                if is_printer {
                    removed_printer_rids_by_sheet
                        .entry(source.clone())
                        .or_default()
                        .insert(id);
                }
            }
        }
    }
    for (sheet_part, dropped_rids) in removed_printer_rids_by_sheet {
        if pkg.contains(&sheet_part)
            && let Ok(doc) = pkg.xml_mut(&sheet_part)
        {
            for id in doc.descendants(Document::ROOT) {
                if doc.local_name(id) == "pageSetup"
                    && let Some(attr_name) = rel_id_attr_name(doc, id)
                    && doc
                        .attr(id, &attr_name)
                        .is_some_and(|val| dropped_rids.contains(val))
                {
                    doc.remove_attr(id, &attr_name);
                }
            }
        }
    }
    Ok(())
}

fn strip_pivot_caches(pkg: &mut Package, res: &mut SanitizeResult) -> Result<(), String> {
    let parts: Vec<String> = pkg.names().map(str::to_string).collect();
    for p in &parts {
        if p.starts_with("xl/pivotCache/") || p.starts_with("xl/pivotTables/") {
            strip_part_and_override(pkg, p)?;
            if !p.contains("_rels") {
                res.removed_pivot_caches += 1;
            }
        }
    }
    if pkg.contains("xl/workbook.xml")
        && let Ok(wb) = pkg.xml_mut("xl/workbook.xml")
        && let Some(root) = wb.root_element()
    {
        let caches: Vec<NodeId> = wb.children_named(root, "pivotCaches").collect();
        for c in caches {
            wb.detach(c);
        }
    }
    let rels_parts: Vec<String> = pkg
        .names()
        .filter(|n| n.ends_with(".rels"))
        .map(str::to_string)
        .collect();
    for rpart in rels_parts {
        if let Ok(doc) = pkg.xml_mut(&rpart)
            && let Some(root) = doc.root_element()
        {
            let to_detach: Vec<NodeId> = doc
                .children_named(root, "Relationship")
                .filter(|&rel| {
                    doc.attr(rel, "Type").is_some_and(|t| {
                        t.ends_with("/pivotCacheDefinition")
                            || t.ends_with("/pivotCacheRecords")
                            || t.ends_with("/pivotTable")
                    })
                })
                .collect();
            for node in to_detach {
                doc.detach(node);
            }
        }
    }
    Ok(())
}

fn strip_embedded_objects(pkg: &mut Package, res: &mut SanitizeResult) -> Result<(), String> {
    let parts: Vec<String> = pkg.names().map(str::to_string).collect();
    for p in &parts {
        if p.starts_with("xl/embeddings/")
            || p.starts_with("word/embeddings/")
            || p.starts_with("ppt/embeddings/")
        {
            strip_part_and_override(pkg, p)?;
            res.removed_embedded_objects += 1;
        }
    }
    let rels_parts: Vec<String> = pkg
        .names()
        .filter(|n| n.ends_with(".rels"))
        .map(str::to_string)
        .collect();
    let mut removed_rids: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for rpart in rels_parts {
        let Some(source) = rels_source_for_rels_part(&rpart) else {
            continue;
        };
        if let Ok(doc) = pkg.xml_mut(&rpart)
            && let Some(root) = doc.root_element()
        {
            let to_detach: Vec<(NodeId, Option<String>)> = doc
                .children_named(root, "Relationship")
                .filter(|&rel| {
                    let is_ole_type = doc.attr(rel, "Type").is_some_and(|t| {
                        t.ends_with("/oleObject") || t.ends_with("/package")
                    });
                    let target_emb = doc
                        .attr(rel, "Target")
                        .is_some_and(|t| t.contains("embeddings/"));
                    is_ole_type || target_emb
                })
                .map(|rel| (rel, doc.attr(rel, "Id").map(str::to_string)))
                .collect();
            for (node, rid) in to_detach {
                if let Some(id) = rid {
                    removed_rids.entry(source.clone()).or_default().insert(id);
                }
                doc.detach(node);
            }
        }
    }
    for (source_part, rids) in removed_rids {
        if !source_part.is_empty()
            && pkg.contains(&source_part)
            && let Ok(doc) = pkg.xml_mut(&source_part)
        {
            let to_detach: Vec<NodeId> = doc
                .descendants(Document::ROOT)
                .into_iter()
                .filter(|&id| {
                    matches!(doc.local_name(id), "oleObj" | "oleObject" | "object")
                        && rel_id_attr(doc, id).is_some_and(|rid| rids.contains(rid))
                })
                .collect();
            for node in to_detach {
                doc.detach(node);
            }
        }
    }
    Ok(())
}

fn strip_hidden_slides(pkg: &mut Package, res: &mut SanitizeResult) -> Result<(), String> {
    let slides = ordered_pptx_slides(pkg);
    let mut hidden = Vec::new();
    let mut visible_notes: BTreeMap<String, usize> = BTreeMap::new();
    let mut slide_notes: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for (_num, rid, target) in &slides {
        let mut notes_for_slide = Vec::new();
        if let Ok(srels) = pkg.relationships(target) {
            for rel in srels {
                if rel.kind.ends_with("/notesSlide")
                    && let Some(np) = rel.target_part(target)
                {
                    notes_for_slide.push(np);
                }
            }
        }
        let is_hidden = pkg
            .xml(target)
            .ok()
            .and_then(|d| {
                d.root_element()
                    .map(|r| matches!(d.attr(r, "show"), Some("0" | "false")))
            })
            .unwrap_or(false);
        if is_hidden {
            hidden.push((rid.clone(), target.clone()));
        } else {
            for np in &notes_for_slide {
                *visible_notes.entry(np.clone()).or_insert(0) += 1;
            }
        }
        slide_notes.insert(target.clone(), notes_for_slide);
    }

    if hidden.is_empty() {
        return Ok(());
    }

    {
        let pres = pkg.xml_mut("ppt/presentation.xml").map_err(|e| e.to_string())?;
        if let Some(root) = pres.root_element()
            && let Some(lst) = pres.child(root, "sldIdLst")
        {
            let ids_to_remove: Vec<NodeId> = pres
                .children_named(lst, "sldId")
                .filter(|&n| {
                    rel_id_attr(pres, n)
                        .is_some_and(|rid| hidden.iter().any(|(hrid, _)| hrid == rid))
                })
                .collect();
            for node in ids_to_remove {
                pres.detach(node);
            }
        }
    }

    for (rid, slide_part) in hidden {
        pkg.remove_relationship("ppt/presentation.xml", &rid)
            .map_err(|e| e.to_string())?;
        let srels = relationships_part(&slide_part);
        strip_part_and_override(pkg, &srels)?;
        strip_part_and_override(pkg, &slide_part)?;
        res.removed_hidden_slides += 1;

        if let Some(notes) = slide_notes.get(&slide_part) {
            for np in notes {
                if visible_notes.get(np).copied().unwrap_or(0) == 0 && pkg.contains(np) {
                    let nrels = relationships_part(np);
                    strip_part_and_override(pkg, &nrels)?;
                    strip_part_and_override(pkg, np)?;
                }
            }
        }
    }
    Ok(())
}

fn strip_off_slide_objects(pkg: &mut Package, res: &mut SanitizeResult) -> Result<(), String> {
    let (slide_w, slide_h) = slide_size_emu(pkg);
    let slide_parts: Vec<String> = pkg
        .names()
        .filter(|n| n.starts_with("ppt/slides/slide") && n.ends_with(".xml"))
        .map(str::to_string)
        .collect();
    for sp in slide_parts {
        if !pkg.contains(&sp) {
            continue;
        }
        let doc = pkg.xml_mut(&sp).map_err(|e| e.to_string())?;
        let Some(root) = doc.root_element() else {
            continue;
        };
        let Some(c_sld) = doc.child(root, "cSld") else {
            continue;
        };
        let Some(sp_tree) = doc.child(c_sld, "spTree") else {
            continue;
        };
        let to_remove: Vec<NodeId> = doc
            .elements(sp_tree)
            .filter(|&child| {
                matches!(
                    doc.local_name(child),
                    "sp" | "pic" | "graphicFrame" | "cxnSp" | "grpSp"
                ) && shape_bbox_emu(doc, child)
                    .is_some_and(|bbox| is_completely_off_slide(bbox, slide_w, slide_h))
            })
            .collect();
        for node in to_remove {
            doc.detach(node);
            res.removed_off_slide_objects += 1;
        }
    }
    Ok(())
}

fn strip_external_links_and_connections(
    pkg: &mut Package,
    res: &mut SanitizeResult,
) -> Result<(), String> {
    let parts: Vec<String> = pkg.names().map(str::to_string).collect();
    for p in &parts {
        if p.starts_with("xl/externalLinks/")
            || p.starts_with("xl/queryTables/")
            || p == "xl/connections.xml"
        {
            strip_part_and_override(pkg, p)?;
            if !p.contains("_rels") {
                res.removed_external_links += 1;
            }
        }
    }
    if pkg.contains("xl/workbook.xml")
        && let Ok(wb) = pkg.xml_mut("xl/workbook.xml")
        && let Some(root) = wb.root_element()
    {
        let ext_refs: Vec<NodeId> = wb.children_named(root, "externalReferences").collect();
        for node in ext_refs {
            wb.detach(node);
            res.removed_external_links += 1;
        }
        if let Some(defs) = wb.child(root, "definedNames") {
            let hidden_defs: Vec<NodeId> = wb
                .children_named(defs, "definedName")
                .filter(|&d| matches!(wb.attr(d, "hidden"), Some("1" | "true")))
                .collect();
            for d in hidden_defs {
                wb.detach(d);
                res.removed_external_links += 1;
            }
            if wb.children_named(defs, "definedName").next().is_none() {
                wb.detach(defs);
            }
        }
    }
    if pkg.contains("word/settings.xml")
        && let Ok(settings) = pkg.xml_mut("word/settings.xml")
        && let Some(root) = settings.root_element()
    {
        let attached: Vec<NodeId> = settings.children_named(root, "attachedTemplate").collect();
        for node in attached {
            settings.detach(node);
            res.removed_external_links += 1;
        }
    }
    let rels_parts: Vec<String> = pkg
        .names()
        .filter(|n| n.ends_with(".rels"))
        .map(str::to_string)
        .collect();
    for rpart in rels_parts {
        if let Ok(doc) = pkg.xml_mut(&rpart)
            && let Some(root) = doc.root_element()
        {
            let to_detach: Vec<NodeId> = doc
                .children_named(root, "Relationship")
                .filter(|&rel| {
                    let kind = doc.attr(rel, "Type").unwrap_or("");
                    let target = doc.attr(rel, "Target").unwrap_or("");
                    let external = doc
                        .attr(rel, "TargetMode")
                        .is_some_and(|m| m.eq_ignore_ascii_case("External"));
                    is_external_leak_rel(kind, target, external)
                })
                .collect();
            for node in to_detach {
                doc.detach(node);
                res.removed_external_links += 1;
            }
        }
    }
    Ok(())
}

fn crop_images_irreversibly(pkg: &mut Package, res: &mut SanitizeResult) -> Result<(), String> {
    // Count how many relationship entries across all .rels point to each resolved target part.
    let mut media_ref_counts: BTreeMap<String, usize> = BTreeMap::new();
    let rels_parts: Vec<String> = pkg
        .names()
        .filter(|n| n.ends_with(".rels"))
        .map(str::to_string)
        .collect();
    for rpart in &rels_parts {
        let Some(source) = rels_source_for_rels_part(rpart) else {
            continue;
        };
        if let Ok(rels) = pkg.relationships(&source) {
            for rel in rels {
                if !rel.external
                    && let Some(target) = rel.target_part(&source)
                {
                    *media_ref_counts.entry(target).or_insert(0) += 1;
                }
            }
        }
    }

    let xml_parts: Vec<String> = pkg
        .names()
        .filter(|n| is_crop_scan_xml(n))
        .map(str::to_string)
        .collect();

    let mut next_cropped_seq = 1usize;
    let mut replaced_sources: BTreeSet<String> = BTreeSet::new();

    for xml_part in xml_parts {
        // Count how many elements inside this xml_part use each rId.
        let (crops_needed, mut rid_use_counts) = {
            let Ok(doc) = pkg.xml(&xml_part) else {
                continue;
            };
            let mut rid_counts: BTreeMap<String, usize> = BTreeMap::new();
            let mut ops: Vec<(NodeId, NodeId, String, CropFractions)> = Vec::new();
            for id in doc.descendants(Document::ROOT) {
                if let Some(embed_rid) = attr_by_local(&doc, id, "embed") {
                    *rid_counts.entry(embed_rid.to_string()).or_insert(0) += 1;
                }
                if doc.local_name(id) == "blipFill"
                    && let Some(blip_id) = doc.child(id, "blip")
                    && let Some(src_rect_id) = doc.child(id, "srcRect")
                {
                    let frac = CropFractions::from_src_rect(&doc, src_rect_id);
                    if frac.is_non_empty()
                        && let Some(rid) = attr_by_local(&doc, blip_id, "embed")
                    {
                        ops.push((blip_id, src_rect_id, rid.to_string(), frac));
                    }
                }
            }
            (ops, rid_counts)
        };

        if crops_needed.is_empty() {
            continue;
        }

        let Ok(rels) = pkg.relationships(&xml_part) else {
            continue;
        };
        let xml_dir = xml_part.rsplit_once('/').map_or("", |(d, _)| d);

        for (blip_id, src_rect_id, old_rid, frac) in crops_needed {
            let Some(rel) = rels.iter().find(|r| !r.external && r.id == old_rid) else {
                continue;
            };
            let Some(orig_media_part) = rel.target_part(&xml_part) else {
                continue;
            };
            let Ok(raw_media) = pkg.read(&orig_media_part) else {
                continue;
            };
            let Ok(decoded) = image::load_from_memory(&raw_media) else {
                continue;
            };

            let w_px = decoded.width();
            let h_px = decoded.height();
            if w_px == 0 || h_px == 0 {
                continue;
            }
            let x = ((w_px as u64 * frac.l as u64) / 100_000)
                .min(w_px.saturating_sub(1) as u64) as u32;
            let y = ((h_px as u64 * frac.t as u64) / 100_000)
                .min(h_px.saturating_sub(1) as u64) as u32;
            let cw = ((w_px as u64 * (100_000 - frac.l - frac.r) as u64 + 50_000) / 100_000)
                .max(1)
                .min((w_px - x) as u64) as u32;
            let ch = ((h_px as u64 * (100_000 - frac.t - frac.b) as u64 + 50_000) / 100_000)
                .max(1)
                .min((h_px - y) as u64) as u32;

            let cropped = imageops::crop_imm(&decoded, x, y, cw, ch).to_image();
            let dyn_cropped = image::DynamicImage::ImageRgba8(cropped);

            let orig_lower = orig_media_part.to_ascii_lowercase();
            let use_jpeg = orig_lower.ends_with(".jpg") || orig_lower.ends_with(".jpeg");
            let mut out_bytes = Vec::new();
            if use_jpeg {
                let rgb = image::DynamicImage::ImageRgb8(dyn_cropped.to_rgb8());
                rgb.write_to(&mut Cursor::new(&mut out_bytes), ImageFormat::Jpeg)
                    .map_err(|e| format!("failed to re-encode cropped JPEG {orig_media_part}: {e}"))?;
            } else {
                dyn_cropped
                    .write_to(&mut Cursor::new(&mut out_bytes), ImageFormat::Png)
                    .map_err(|e| format!("failed to re-encode cropped PNG {orig_media_part}: {e}"))?;
            }

            let can_overwrite_in_place = media_ref_counts.get(&orig_media_part).copied().unwrap_or(0) <= 1
                && rid_use_counts.get(&old_rid).copied().unwrap_or(0) <= 1
                && (use_jpeg || orig_lower.ends_with(".png"));

            if can_overwrite_in_place {
                pkg.set_bytes(&orig_media_part, out_bytes);
                let doc = pkg.xml_mut(&xml_part).map_err(|e| e.to_string())?;
                doc.detach(src_rect_id);
                res.cropped_images_count += 1;
            } else {
                let media_dir = orig_media_part
                    .rsplit_once('/')
                    .map_or("media", |(d, _)| d);
                let ext = if use_jpeg { "jpg" } else { "png" };
                let mime = if use_jpeg { "image/jpeg" } else { "image/png" };
                let mut new_media_part;
                loop {
                    new_media_part = format!("{media_dir}/cropped_{next_cropped_seq}.{ext}");
                    next_cropped_seq += 1;
                    if !pkg.contains(&new_media_part) {
                        break;
                    }
                }
                pkg.set_bytes(&new_media_part, out_bytes);
                if pkg.content_type(&new_media_part).map_err(|e| e.to_string())?.is_none() {
                    pkg.set_override(&new_media_part, mime)
                        .map_err(|e| e.to_string())?;
                }
                let rel_target = make_relative_target(xml_dir, &new_media_part);
                let new_rid = pkg
                    .add_relationship(&xml_part, REL_IMAGE, &rel_target, false)
                    .map_err(|e| e.to_string())?;

                // Update XML to reference new_rid and remove <a:srcRect>.
                let doc = pkg.xml_mut(&xml_part).map_err(|e| e.to_string())?;
                if let Some(attr_name) = attr_full_name_by_local(doc, blip_id, "embed") {
                    doc.set_attr(blip_id, &attr_name, &new_rid);
                }
                doc.detach(src_rect_id);

                if let Some(cnt) = rid_use_counts.get_mut(&old_rid) {
                    *cnt = cnt.saturating_sub(1);
                }
                if let Some(mcnt) = media_ref_counts.get_mut(&orig_media_part) {
                    *mcnt = mcnt.saturating_sub(1);
                }
                replaced_sources.insert(orig_media_part);
                res.cropped_images_count += 1;
            }
        }
    }

    // Prune any original media part whose remaining references all vanished after re-binding.
    for src_media in replaced_sources {
        let still_referenced = is_part_referenced_in_package(pkg, &src_media);
        if !still_referenced {
            strip_part_and_override(pkg, &src_media)?;
        }
    }

    // Silence `resolve` unused import warning if all callers resolve cleanly:
    let _ = resolve("", "");
    Ok(())
}

fn make_relative_target(from_dir: &str, to_part: &str) -> String {
    if from_dir.is_empty() {
        return to_part.to_string();
    }
    let from_segs: Vec<&str> = from_dir.split('/').collect();
    let to_segs: Vec<&str> = to_part.split('/').collect();
    let mut common = 0usize;
    while common < from_segs.len()
        && common < to_segs.len()
        && from_segs[common] == to_segs[common]
    {
        common += 1;
    }
    let mut parts = Vec::new();
    for _ in common..from_segs.len() {
        parts.push("..");
    }
    parts.extend_from_slice(&to_segs[common..]);
    parts.join("/")
}

fn is_part_referenced_in_package(pkg: &Package, target_part: &str) -> bool {
    let rels_parts: Vec<String> = pkg
        .names()
        .filter(|n| n.ends_with(".rels"))
        .map(str::to_string)
        .collect();
    for rpart in rels_parts {
        let Some(source) = rels_source_for_rels_part(&rpart) else {
            continue;
        };
        let Ok(rels) = pkg.relationships(&source) else {
            continue;
        };
        let matching_rids: BTreeSet<String> = rels
            .into_iter()
            .filter(|r| !r.external && r.target_part(&source).as_deref() == Some(target_part))
            .map(|r| r.id)
            .collect();
        if matching_rids.is_empty() {
            continue;
        }
        // Check if source XML still uses any of those rIds; if not an XML part, assume referenced.
        if source.is_empty() || !pkg.contains(&source) {
            return true;
        }
        let Ok(doc) = pkg.xml(&source) else {
            return true;
        };
        let used = doc.descendants(Document::ROOT).into_iter().any(|id| {
            doc.attributes(id).iter().any(|a| {
                let l = a.name.rsplit_once(':').map_or(a.name.as_str(), |(_, l)| l);
                matches!(l, "embed" | "id" | "link" | "blip")
                    && matching_rids.contains(a.value.as_str())
            })
        });
        if used {
            return true;
        }
    }
    false
}
