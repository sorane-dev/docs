// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::env;
use std::fs;
use std::path::Path;

use serde_json::Value;

fn rust_str(s: &str) -> String {
    format!("{s:?}")
}

fn emit_models(name: &str, arr: &[Value]) -> String {
    let mut out = format!("pub const {name}: [ModelSpec; {}] = [\n", arr.len());
    for item in arr {
        let id = item["id"].as_str().expect("model id");
        let filename = item["filename"].as_str().expect("model filename");
        let url = item["url"].as_str().expect("model url");
        let sha256 = item["sha256"].as_str().expect("model sha256");
        let size = item["approxSizeBytes"].as_u64().expect("model size");
        let desc_ja = item["descriptionJa"].as_str().expect("model descriptionJa");
        let desc_en = item["descriptionEn"].as_str().expect("model descriptionEn");
        out.push_str("    ModelSpec {\n");
        out.push_str(&format!("        id: {},\n", rust_str(id)));
        out.push_str(&format!("        filename: {},\n", rust_str(filename)));
        out.push_str(&format!("        url: {},\n", rust_str(url)));
        out.push_str(&format!("        sha256: {},\n", rust_str(sha256)));
        out.push_str(&format!("        approx_size_bytes: {size},\n"));
        out.push_str(&format!("        description_ja: {},\n", rust_str(desc_ja)));
        out.push_str(&format!("        description_en: {},\n", rust_str(desc_en)));
        out.push_str("    },\n");
    }
    out.push_str("];\n\n");
    out
}

fn emit_licenses(name: &str, arr: &[Value]) -> String {
    let mut out = format!("pub const {name}: [LicenseSpec; {}] = [\n", arr.len());
    for item in arr {
        let filename = item["filename"].as_str().expect("license filename");
        let upstream_url = item["upstreamUrl"].as_str().expect("license upstreamUrl");
        out.push_str("    LicenseSpec {\n");
        out.push_str(&format!("        filename: {},\n", rust_str(filename)));
        out.push_str(&format!("        raw_url: {},\n", rust_str(upstream_url)));
        out.push_str("    },\n");
    }
    out.push_str("];\n\n");
    out
}

fn main() {
    let manifest_dir = env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let manifest_path = Path::new(&manifest_dir).join("../../data/ml-models.json");
    println!("cargo:rerun-if-changed={}", manifest_path.display());

    let raw = fs::read_to_string(&manifest_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", manifest_path.display()));
    let json: Value = serde_json::from_str(&raw).expect("valid ml-models.json");

    let ocr = &json["ocr"];
    let asr = &json["asr"];

    let mut generated = String::new();
    generated.push_str(&format!(
        "pub const OCR_BASE_URL: &str = {};\n",
        rust_str(&format!("{}/", ocr["baseUrl"].as_str().unwrap()))
    ));
    generated.push_str(&format!(
        "pub const OCR_LICENSE_NAME: &str = {};\n",
        rust_str(ocr["licenseName"].as_str().unwrap())
    ));
    generated.push_str(&format!(
        "pub const OCR_LICENSE_URL: &str = {};\n",
        rust_str(ocr["licenseUrl"].as_str().unwrap())
    ));
    generated.push_str(&format!(
        "pub const DINOV3_LICENSE_URL: &str = {};\n\n",
        rust_str(ocr["dinov3LicenseUrl"].as_str().unwrap())
    ));

    generated.push_str(&format!(
        "pub const ASR_LICENSE_NAME: &str = {};\n",
        rust_str(asr["licenseName"].as_str().unwrap())
    ));
    generated.push_str(&format!(
        "pub const ASR_LICENSE_URL: &str = {};\n\n",
        rust_str(asr["licenseUrl"].as_str().unwrap())
    ));

    generated.push_str(&emit_models(
        "OCR_MODELS",
        ocr["models"].as_array().expect("ocr models array"),
    ));
    generated.push_str(&emit_licenses(
        "OCR_LICENSES",
        ocr["licenses"].as_array().expect("ocr licenses array"),
    ));
    generated.push_str(&emit_models(
        "ASR_MODELS",
        asr["models"].as_array().expect("asr models array"),
    ));
    generated.push_str(&emit_licenses(
        "ASR_LICENSES",
        asr["licenses"].as_array().expect("asr licenses array"),
    ));

    let out_dir = env::var("OUT_DIR").expect("OUT_DIR");
    let out_file = Path::new(&out_dir).join("models_gen.rs");
    fs::write(&out_file, generated).expect("write models_gen.rs");
}
