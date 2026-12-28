// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and Yuusuke9228 (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/252#issuecomment-7037009926)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! MS-OVBA `vbaProject.bin` reader and auto-macro (`Workbook_Open` / `Auto_Open`) eligibility
//! resolver hosted inside `ibis-vba-runtime` (GitHub issue #252).

use std::collections::HashSet;
use std::io::{Cursor, Read};

use crate::protocol::{ModuleSpec, ProjectSummary};

const MAX_PROJECT_BYTES: usize = 32 * 1024 * 1024;
const MAX_MODULES: usize = 256;
const MAX_SOURCE_BYTES: usize = 16 * 1024 * 1024;

/// Parsed VBA module ready for execution in `ibis-vba`.
#[derive(Clone, Debug)]
pub(crate) struct ParsedProjectModule {
    pub(crate) name: String,
    pub(crate) kind: String,
    pub(crate) source: String,
    pub(crate) compiled: ibis_vba::Module,
}

/// Read an MS-OVBA `vbaProject.bin` CFB container safely (bounded size, validates CFB first).
///
/// Supports both standard root-level Office `vbaProject.bin` (`/VBA/dir`) and Microsoft Access
/// `MSysAccessObjects` / `MSysAccessStorage` OLE2 containers where the VBA project is nested
/// under `/VBA/<ProjectName>/VBA/dir`.
pub(crate) fn read_vba_project(bytes: &[u8]) -> Result<Vec<ModuleSpec>, String> {
    if bytes.is_empty() || bytes.len() > MAX_PROJECT_BYTES {
        return Err("VBA project is empty or exceeds the import size limit".to_owned());
    }
    // Validate the outer CFB container first so malformed blobs never panic inside `ovba`.
    let mut cfb = cfb::CompoundFile::open(Cursor::new(bytes))
        .map_err(|e| format!("invalid vbaProject.bin compound file: {e}"))?;

    let (project_meta, owned) = if cfb.exists("/VBA/dir") {
        let meta = read_optional_stream(&mut cfb, "/PROJECT", 2 * 1024 * 1024)?;
        (meta, bytes.to_vec())
    } else if let Some(prefix) = find_nested_vba_project_prefix(&cfb) {
        let meta = read_optional_stream(&mut cfb, &format!("{prefix}/PROJECT"), 2 * 1024 * 1024)?;
        let repacked = repack_nested_vba_cfb(&mut cfb, &prefix)?;
        (meta, repacked)
    } else {
        let meta = read_optional_stream(&mut cfb, "/PROJECT", 2 * 1024 * 1024)?;
        (meta, bytes.to_vec())
    };

    let project = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        ovba::open_project(owned)
    }))
    .map_err(|_| "malformed VBA project directory".to_owned())?
    .map_err(|e| format!("failed to parse VBA project: {e}"))?;

    if project.modules.len() > MAX_MODULES {
        return Err("VBA project exceeds module count limit".to_owned());
    }

    let kind_map = decode_project_kinds(&project_meta, project.information.code_page);
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(project.modules.len());
    let mut total_source = 0usize;

    for module in &project.modules {
        let lower = module.name.to_ascii_lowercase();
        if !seen.insert(lower.clone()) {
            return Err(format!("duplicate VBA module name '{}'", module.name));
        }
        let source = project
            .module_source(&module.name)
            .map_err(|e| format!("failed to extract module '{}': {e}", module.name))?;
        total_source = total_source.saturating_add(source.len());
        if total_source > MAX_SOURCE_BYTES {
            return Err("VBA project total source exceeds safety limit".to_owned());
        }
        let kind = if matches!(module.module_type, ovba::ModuleType::Procedural) {
            "standard".to_owned()
        } else if lower == "thisworkbook" {
            "workbook".to_owned()
        } else if let Some(k) = kind_map.get(&lower) {
            k.clone()
        } else if lower.starts_with("form_") {
            "form".to_owned()
        } else if lower.starts_with("report_") {
            "report".to_owned()
        } else {
            "class".to_owned()
        };
        out.push(ModuleSpec {
            name: module.name.clone(),
            kind,
            source,
        });
    }
    Ok(out)
}

fn find_nested_vba_project_prefix(cfb: &cfb::CompoundFile<Cursor<&[u8]>>) -> Option<String> {
    for entry in cfb.walk() {
        if !entry.is_stream() {
            continue;
        }
        let path = entry.path().to_string_lossy().replace('\\', "/");
        if let Some(prefix) = path.strip_suffix("/VBA/dir")
            && !prefix.is_empty()
        {
            return Some(prefix.to_owned());
        }
    }
    None
}

fn repack_nested_vba_cfb(
    src: &mut cfb::CompoundFile<Cursor<&[u8]>>,
    prefix: &str,
) -> Result<Vec<u8>, String> {
    use std::io::Write as _;

    let vba_dir_prefix = format!("{prefix}/VBA/");
    let mut streams_to_copy: Vec<(String, String)> = Vec::new();
    for entry in src.walk() {
        if !entry.is_stream() {
            continue;
        }
        let path = entry.path().to_string_lossy().replace('\\', "/");
        if let Some(name) = path.strip_prefix(&vba_dir_prefix)
            && !name.is_empty()
            && !name.contains('/')
        {
            let dst_path = format!("/VBA/{name}");
            streams_to_copy.push((path, dst_path));
        } else if path == format!("{prefix}/PROJECT") {
            streams_to_copy.push((path, "/PROJECT".to_owned()));
        } else if path == format!("{prefix}/PROJECTwm") {
            streams_to_copy.push((path, "/PROJECTwm".to_owned()));
        }
        if streams_to_copy.len() > MAX_MODULES * 2 + 16 {
            return Err("nested VBA project exceeds stream count limit".to_owned());
        }
    }

    let mut dst = cfb::CompoundFile::create(Cursor::new(Vec::new()))
        .map_err(|e| format!("failed to create repacked VBA CFB: {e}"))?;
    dst.create_storage("/VBA")
        .map_err(|e| format!("failed to create /VBA storage: {e}"))?;

    let mut total_copied = 0usize;
    for (src_path, dst_path) in streams_to_copy {
        let data = read_optional_stream(src, &src_path, MAX_PROJECT_BYTES)?;
        total_copied = total_copied.saturating_add(data.len());
        if total_copied > MAX_PROJECT_BYTES {
            return Err("nested VBA project exceeds total byte limit".to_owned());
        }
        let mut out_stream = dst
            .create_stream(&dst_path)
            .map_err(|e| format!("failed to create stream {dst_path}: {e}"))?;
        out_stream
            .write_all(&data)
            .map_err(|e| format!("failed to write stream {dst_path}: {e}"))?;
    }
    dst.flush()
        .map_err(|e| format!("failed to flush repacked VBA CFB: {e}"))?;
    Ok(dst.into_inner().into_inner())
}

fn read_optional_stream(
    cfb: &mut cfb::CompoundFile<Cursor<&[u8]>>,
    path: &str,
    limit: usize,
) -> Result<Vec<u8>, String> {
    if !cfb.exists(path) {
        return Ok(Vec::new());
    }
    let stream = cfb
        .open_stream(path)
        .map_err(|e| format!("failed to open {path}: {e}"))?;
    let mut buf = Vec::new();
    stream
        .take((limit + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to read {path}: {e}"))?;
    if buf.len() > limit {
        return Err(format!("VBA stream {path} exceeds size limit"));
    }
    Ok(buf)
}

fn decode_project_kinds(
    raw: &[u8],
    code_page: u16,
) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    if raw.is_empty() {
        return map;
    }
    let text = codepage::to_encoding(code_page)
        .map(|enc| enc.decode_without_bom_handling(raw).0.into_owned())
        .unwrap_or_else(|| String::from_utf8_lossy(raw).into_owned());
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("Document=") {
            let name = rest.split('/').next().unwrap_or(rest).trim();
            let lower = name.to_ascii_lowercase();
            let kind = if lower == "thisworkbook" {
                "workbook"
            } else if lower.starts_with("form_") {
                "form"
            } else if lower.starts_with("report_") {
                "report"
            } else {
                "worksheet"
            };
            map.insert(lower, kind.to_owned());
        } else if let Some(rest) = line.strip_prefix("DocClass=") {
            let name = rest.split('/').next().unwrap_or(rest).trim();
            let lower = name.to_ascii_lowercase();
            let kind = if lower.starts_with("form_") {
                "form"
            } else if lower.starts_with("report_") {
                "report"
            } else {
                "class"
            };
            map.insert(lower, kind.to_owned());
        } else if let Some(rest) = line.strip_prefix("Class=") {
            map.insert(rest.trim().to_ascii_lowercase(), "class".to_owned());
        } else if let Some(rest) = line.strip_prefix("Module=") {
            map.insert(rest.trim().to_ascii_lowercase(), "standard".to_owned());
        }
    }
    map
}

/// Compile a list of [`ModuleSpec`] entries and resolve eligible auto-macros (`Workbook_Open`,
/// `Auto_Open`).
pub(crate) fn compile_modules(
    specs: &[ModuleSpec],
) -> Result<(Vec<ParsedProjectModule>, ProjectSummary), String> {
    // limit-ok: specs count bounded by MAX_MODULES (256)
    let mut parsed = Vec::with_capacity(specs.len());
    let mut summary = ProjectSummary::default();
    let mut auto_open_hits: Vec<String> = Vec::new();

    for spec in specs {
        let cleaned = strip_vba_attributes(&spec.source);
        let compiled = ibis_vba::parse_module(&cleaned)
            .map_err(|e| format!("{}: {e}", spec.name))?;
        summary.modules.push(spec.name.clone());

        let is_workbook = spec.kind.eq_ignore_ascii_case("workbook")
            || spec.name.eq_ignore_ascii_case("thisworkbook");
        let is_standard = spec.kind.eq_ignore_ascii_case("standard");

        if is_workbook && has_eligible_zero_arg_sub(&cleaned, "workbook_open", true) {
            summary.has_workbook_open = true;
        }
        if is_standard && has_eligible_zero_arg_sub(&cleaned, "auto_open", false) {
            auto_open_hits.push(spec.name.clone());
        }

        parsed.push(ParsedProjectModule {
            name: spec.name.clone(),
            kind: spec.kind.clone(),
            source: cleaned,
            compiled,
        });
    }

    match auto_open_hits.len() {
        0 => {}
        1 => summary.auto_open_module = Some(auto_open_hits[0].clone()),
        _ => summary.auto_open_ambiguous = true,
    }

    Ok((parsed, summary))
}

/// Strip MS-OVBA file-header `Attribute VB_*` lines that are not part of runnable module body.
pub(crate) fn strip_vba_attributes(source: &str) -> String {
    // limit-ok: source already validated against MAX_SOURCE_BYTES
    let mut out = String::with_capacity(source.len());
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed
            .as_bytes()
            .get(..10)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"attribute "))
        {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Check whether `source` declares a zero-argument `Sub <target>()` (for `Auto_Open`, must NOT be
/// `Private`; for `Workbook_Open`, Excel allows both `Private Sub Workbook_Open()` and `Sub`).
fn has_eligible_zero_arg_sub(source: &str, target_lower: &str, allow_private: bool) -> bool {
    for raw in source.lines() {
        let line = raw.split('\'').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        let rest = if let Some(r) = lower.strip_prefix("public sub ") {
            r
        } else if let Some(r) = lower.strip_prefix("sub ") {
            r
        } else if allow_private {
            if let Some(r) = lower.strip_prefix("private sub ") {
                r
            } else {
                continue;
            }
        } else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(after_name) = rest.strip_prefix(target_lower) else {
            continue;
        };
        let after_name = after_name.trim_start();
        if after_name.starts_with("()") || after_name.is_empty() {
            return true;
        }
        if let Some(inside) = after_name.strip_prefix('(').and_then(|s| s.split(')').next())
            && inside.trim().is_empty() {
                return true;
            }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_vba_attributes_handles_multibyte_utf8_at_byte_ten() {
        // Byte 10 falls inside the fourth Japanese character ('マ': bytes 9..12) and inside
        // "Private Sub コマンド46_Click()" when prefixed with multibyte comments.
        let src = concat!(
            "Attribute VB_Name = \"Form_テスト\"\n",
            "Attribute VB_PredeclaredId = True\n",
            "Option Compare Database\n",
            "'日本語マクロの注釈\n",
            "Sub コマンド1_Click()\n",
            "    Dim 漢字 As String\n",
            "    漢字 = \"テスト\"\n",
            "End Sub\n",
        );
        let stripped = strip_vba_attributes(src);
        assert!(!stripped.contains("Attribute "));
        assert!(stripped.contains("'日本語マクロの注釈"));
        assert!(stripped.contains("Option Compare Database"));

        let specs = vec![ModuleSpec {
            name: "Form_テスト".to_owned(),
            kind: "class".to_owned(),
            source: src.to_owned(),
        }];
        let (parsed, summary) = compile_modules(&specs).expect("Access module compiles cleanly");
        assert_eq!(parsed.len(), 1);
        assert!(parsed[0].compiled.compare_database());
        assert_eq!(summary.modules, vec!["Form_テスト".to_owned()]);
    }

    #[test]
    fn read_vba_project_unwraps_nested_access_cfb() {
        use std::io::Write as _;

        // Build a synthetic root vbaProject.bin first, then nest it under `/VBA/VBAProject/`
        // like Microsoft Access `MSysAccessObjects` / `MSysAccessStorage`.
        let root_bin = crate::vbe_tools::write_vba_project_bin(&[
            ModuleSpec {
                name: "StdMod".to_owned(),
                kind: "standard".to_owned(),
                source: "Option Compare Database\nPublic Function Hello() As String\n    Hello = \"ok\"\nEnd Function\n".to_owned(),
            },
            ModuleSpec {
                name: "Form_Main".to_owned(),
                kind: "class".to_owned(),
                source: "Option Compare Database\nPrivate Sub Btn_Click()\n    Me!Out = \"clicked\"\nEnd Sub\n".to_owned(),
            },
            ModuleSpec {
                name: "Report_Summary".to_owned(),
                kind: "class".to_owned(),
                source: "Option Compare Database\nPrivate Sub Report_Open()\nEnd Sub\n".to_owned(),
            },
        ])
        .expect("synthetic vbaProject.bin");

        let mut src_cfb = cfb::CompoundFile::open(Cursor::new(root_bin.as_slice()))
            .expect("open synthetic root cfb");
        let mut nested = cfb::CompoundFile::create(Cursor::new(Vec::new()))
            .expect("create nested access cfb");
        nested.create_storage("/VBA").expect("create /VBA");
        nested
            .create_storage("/VBA/VBAProject")
            .expect("create /VBA/VBAProject");
        nested
            .create_storage("/VBA/VBAProject/VBA")
            .expect("create /VBA/VBAProject/VBA");

        let paths: Vec<String> = src_cfb
            .walk()
            .filter(|e| e.is_stream())
            .map(|e| e.path().to_string_lossy().replace('\\', "/"))
            .collect();
        for p in paths {
            let mut buf = Vec::new();
            src_cfb
                .open_stream(&p)
                .expect("open src stream")
                .read_to_end(&mut buf)
                .expect("read src stream");
            if p == "/PROJECT" {
                let text = String::from_utf8_lossy(&buf)
                    .replace("Class=Form_", "DocClass=Form_")
                    .replace("Class=Report_", "DocClass=Report_");
                buf = text.into_bytes();
            }
            let dst_path = format!("/VBA/VBAProject{p}");
            nested
                .create_stream(&dst_path)
                .expect("create nested stream")
                .write_all(&buf)
                .expect("write nested stream");
        }
        nested.flush().expect("flush nested cfb");
        let nested_bytes = nested.into_inner().into_inner();

        let modules = read_vba_project(&nested_bytes).expect("nested Access CFB reads cleanly");
        assert_eq!(modules.len(), 3);
        let by_name: std::collections::HashMap<&str, &str> = modules
            .iter()
            .map(|m| (m.name.as_str(), m.kind.as_str()))
            .collect();
        assert_eq!(by_name.get("StdMod"), Some(&"standard"));
        assert_eq!(by_name.get("Form_Main"), Some(&"form"));
        assert_eq!(by_name.get("Report_Summary"), Some(&"report"));
    }
}
