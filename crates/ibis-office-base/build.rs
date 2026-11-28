// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let brand_path = manifest_dir.join("../../brand.json");
    println!("cargo:rerun-if-changed={}", brand_path.display());

    let raw = fs::read_to_string(&brand_path).unwrap_or_else(|e| {
        panic!("Failed to read {}: {e}", brand_path.display());
    });

    let fields = [
        ("PRODUCT_NAME", "productName"),
        ("SHORT_NAME", "shortName"),
        ("WORDMARK_PREFIX", "wordmarkPrefix"),
        ("WORDMARK_ACCENT", "wordmarkAccent"),
        ("USER_AGENT", "userAgent"),
        ("DEFAULT_REPO_NAME", "defaultRepoName"),
        ("BUNDLE_ID", "bundleId"),
        ("URL", "url"),
        ("PRIMARY_COLOR", "primaryColor"),
        ("UPSTREAM_POWERED_BY", "upstreamPoweredBy"),
        ("UPSTREAM_PROJECT_URL", "upstreamProjectUrl"),
    ];

    let mut out = String::from("// Auto-generated from brand.json by build.rs. Do not edit manually.\n");
    for (const_name, json_key) in fields {
        let val = extract_json_string(&raw, json_key).unwrap_or_else(|| {
            panic!("Missing string field \"{json_key}\" in {}", brand_path.display());
        });
        out.push_str(&format!("pub const {const_name}: &str = {:?};\n", val));
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("brand_generated.rs"), out).expect("write brand_generated.rs");
}

fn extract_json_string(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let key_pos = json.find(&needle)?;
    let rest = &json[key_pos + needle.len()..];
    let colon_pos = rest.find(':')?;
    let after_colon = rest[colon_pos + 1..].trim_start();
    if !after_colon.starts_with('"') {
        return None;
    }
    let mut chars = after_colon[1..].chars();
    let mut val = String::new();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(val),
            '\\' => match chars.next()? {
                '"' => val.push('"'),
                '\\' => val.push('\\'),
                '/' => val.push('/'),
                'n' => val.push('\n'),
                'r' => val.push('\r'),
                't' => val.push('\t'),
                other => val.push(other),
            },
            other => val.push(other),
        }
    }
    None
}
