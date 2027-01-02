// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Lightweight CLI for fetching, importing, and diffing FedRAMP CR26 rulesets.

mod clock;

use std::env;
use std::fs;
use std::path::Path;
use std::process::ExitCode;

use sorane_compliance::{
    Cr26ImportRequest, DEFAULT_CR26_MANIFEST_URL, DecisionRecord, RuleSetSnapshot, SkeletonOptions,
    assess_decision_record_impact, diff_rule_sets, generate_decision_record_skeleton,
    import_cr26_profile, to_fedramp_sdr_json,
};

fn usage() {
    eprintln!(
        "Usage:
  sorane-cr26 fetch --profile <20x-a|rev5-d|...> [options]
    --manifest-url <url>             (default: {DEFAULT_CR26_MANIFEST_URL})
    --minified                       Use minified profile JSON
    --expected-schema-sha256 <hex>   Pin expected rules schema SHA-256
    --fetched-at <rfc3339>           Override retrieval timestamp
    --out-dir <dir>                  Save manifest.json, profile.json, rules.schema.json, ruleset-snapshot.json
    --skeleton-out <path>            Write DecisionRecord skeleton JSON
    --sdr-out <path>                 Write projected FedRAMP SDR JSON
    --overview-uri <uri>             Overview URI for skeleton metadata

  sorane-cr26 import --manifest <path> --manifest-url <url> --profile <key> --profile-file <path> --schema <path> [options]
    --minified                       Treat profile-file as minified variant
    --expected-schema-sha256 <hex>   Pin expected rules schema SHA-256
    --fetched-at <rfc3339>           Override retrieval timestamp
    --out <path>                     Write snapshot JSON to file (defaults to stdout)

  sorane-cr26 diff --old <snapshot.json> --new <snapshot.json> [--decision-record <record.json>]"
    );
}

fn next_arg(args: &[String], idx: &mut usize, flag: &str) -> Result<String, String> {
    *idx += 1;
    args.get(*idx)
        .cloned()
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn write_or_print(out_path: Option<&str>, json_str: &str) -> Result<(), String> {
    if let Some(p) = out_path {
        fs::write(p, json_str).map_err(|e| format!("failed to write {p}: {e}"))?;
    } else {
        println!("{json_str}");
    }
    Ok(())
}

fn run_fetch(args: &[String]) -> Result<(), String> {
    #[cfg(target_family = "wasm")]
    {
        let _ = args;
        return Err("online fetch is unavailable on wasm targets".to_string());
    }
    #[cfg(not(target_family = "wasm"))]
    {
        let mut profile: Option<String> = None;
        let mut manifest_url = DEFAULT_CR26_MANIFEST_URL.to_string();
        let mut minified = false;
        let mut expected_schema_sha256: Option<String> = None;
        let mut fetched_at: Option<String> = None;
        let mut out_dir: Option<String> = None;
        let mut skeleton_out: Option<String> = None;
        let mut sdr_out: Option<String> = None;
        let mut overview_uri = "https://example.invalid/cpo.json".to_string();

        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--profile" => profile = Some(next_arg(args, &mut i, "--profile")?),
                "--manifest-url" => manifest_url = next_arg(args, &mut i, "--manifest-url")?,
                "--minified" => minified = true,
                "--expected-schema-sha256" => {
                    expected_schema_sha256 =
                        Some(next_arg(args, &mut i, "--expected-schema-sha256")?)
                }
                "--fetched-at" => fetched_at = Some(next_arg(args, &mut i, "--fetched-at")?),
                "--out-dir" => out_dir = Some(next_arg(args, &mut i, "--out-dir")?),
                "--skeleton-out" => skeleton_out = Some(next_arg(args, &mut i, "--skeleton-out")?),
                "--sdr-out" => sdr_out = Some(next_arg(args, &mut i, "--sdr-out")?),
                "--overview-uri" => overview_uri = next_arg(args, &mut i, "--overview-uri")?,
                other => return Err(format!("unknown fetch flag: {other}")),
            }
            i += 1;
        }

        let profile_key = profile.ok_or_else(|| "--profile is required".to_string())?;
        let ts = fetched_at.unwrap_or_else(clock::now_rfc3339);

        let bundle = sorane_compliance::fetch_cr26_profile_online(
            &manifest_url,
            &profile_key,
            minified,
            expected_schema_sha256.as_deref(),
            &ts,
        )
        .map_err(|e| e.to_string())?;

        let snapshot_json =
            serde_json::to_string_pretty(&bundle.snapshot).map_err(|e| e.to_string())?;

        if let Some(dir) = out_dir.as_deref() {
            let dir_path = Path::new(dir);
            fs::create_dir_all(dir_path)
                .map_err(|e| format!("failed to create directory {dir}: {e}"))?;
            fs::write(dir_path.join("manifest.json"), &bundle.manifest_bytes)
                .map_err(|e| format!("failed to write manifest.json: {e}"))?;
            fs::write(dir_path.join("profile.json"), &bundle.profile_bytes)
                .map_err(|e| format!("failed to write profile.json: {e}"))?;
            fs::write(dir_path.join("rules.schema.json"), &bundle.schema_bytes)
                .map_err(|e| format!("failed to write rules.schema.json: {e}"))?;
            fs::write(dir_path.join("ruleset-snapshot.json"), &snapshot_json)
                .map_err(|e| format!("failed to write ruleset-snapshot.json: {e}"))?;
        }

        if skeleton_out.is_some() || sdr_out.is_some() {
            let record = generate_decision_record_skeleton(
                &bundle.snapshot,
                &SkeletonOptions {
                    version: "0.1.0".to_string(),
                    last_updated: ts.clone(),
                    update_source: "sorane-cr26".to_string(),
                    overview_uri,
                    selected_optional_rule_ids: None,
                },
            );
            if let Some(path) = skeleton_out.as_deref() {
                let text = serde_json::to_string_pretty(&record).map_err(|e| e.to_string())?;
                fs::write(path, text).map_err(|e| format!("failed to write {path}: {e}"))?;
            }
            if let Some(path) = sdr_out.as_deref() {
                let sdr = to_fedramp_sdr_json(&record);
                let text = serde_json::to_string_pretty(&sdr).map_err(|e| e.to_string())?;
                fs::write(path, text).map_err(|e| format!("failed to write {path}: {e}"))?;
            }
        }

        if out_dir.is_none() {
            println!("{snapshot_json}");
        } else {
            println!(
                "{}",
                serde_json::json!({
                    "release": bundle.snapshot.binding.release,
                    "profile": bundle.snapshot.binding.profile,
                    "profile_sha256": bundle.snapshot.binding.profile_sha256,
                    "rule_count": bundle.snapshot.rules.len(),
                    "out_dir": out_dir,
                })
            );
        }
        Ok(())
    }
}

fn run_import(args: &[String]) -> Result<(), String> {
    let mut manifest_path: Option<String> = None;
    let mut manifest_url = DEFAULT_CR26_MANIFEST_URL.to_string();
    let mut profile: Option<String> = None;
    let mut profile_file: Option<String> = None;
    let mut schema_path: Option<String> = None;
    let mut minified = false;
    let mut expected_schema_sha256: Option<String> = None;
    let mut fetched_at: Option<String> = None;
    let mut out_path: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--manifest" => manifest_path = Some(next_arg(args, &mut i, "--manifest")?),
            "--manifest-url" => manifest_url = next_arg(args, &mut i, "--manifest-url")?,
            "--profile" => profile = Some(next_arg(args, &mut i, "--profile")?),
            "--profile-file" => profile_file = Some(next_arg(args, &mut i, "--profile-file")?),
            "--schema" => schema_path = Some(next_arg(args, &mut i, "--schema")?),
            "--minified" => minified = true,
            "--expected-schema-sha256" => {
                expected_schema_sha256 =
                    Some(next_arg(args, &mut i, "--expected-schema-sha256")?)
            }
            "--fetched-at" => fetched_at = Some(next_arg(args, &mut i, "--fetched-at")?),
            "--out" => out_path = Some(next_arg(args, &mut i, "--out")?),
            other => return Err(format!("unknown import flag: {other}")),
        }
        i += 1;
    }

    let manifest_p = manifest_path.ok_or_else(|| "--manifest is required".to_string())?;
    let profile_key = profile.ok_or_else(|| "--profile is required".to_string())?;
    let profile_p = profile_file.ok_or_else(|| "--profile-file is required".to_string())?;
    let schema_p = schema_path.ok_or_else(|| "--schema is required".to_string())?;

    let manifest_bytes =
        fs::read(&manifest_p).map_err(|e| format!("failed to read {manifest_p}: {e}"))?;
    let profile_bytes =
        fs::read(&profile_p).map_err(|e| format!("failed to read {profile_p}: {e}"))?;
    let schema_bytes =
        fs::read(&schema_p).map_err(|e| format!("failed to read {schema_p}: {e}"))?;
    let ts = fetched_at.unwrap_or_else(clock::now_rfc3339);

    let snapshot = import_cr26_profile(&Cr26ImportRequest {
        manifest_bytes: &manifest_bytes,
        manifest_url: &manifest_url,
        profile_key: &profile_key,
        profile_bytes: &profile_bytes,
        use_minified: minified,
        schema_bytes: &schema_bytes,
        expected_schema_sha256: expected_schema_sha256.as_deref(),
        fetched_at: &ts,
    })
    .map_err(|e| e.to_string())?;

    let text = serde_json::to_string_pretty(&snapshot).map_err(|e| e.to_string())?;
    write_or_print(out_path.as_deref(), &text)
}

fn run_diff(args: &[String]) -> Result<(), String> {
    let mut old_path: Option<String> = None;
    let mut new_path: Option<String> = None;
    let mut record_path: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--old" => old_path = Some(next_arg(args, &mut i, "--old")?),
            "--new" => new_path = Some(next_arg(args, &mut i, "--new")?),
            "--decision-record" => {
                record_path = Some(next_arg(args, &mut i, "--decision-record")?)
            }
            other => return Err(format!("unknown diff flag: {other}")),
        }
        i += 1;
    }

    let old_p = old_path.ok_or_else(|| "--old is required".to_string())?;
    let new_p = new_path.ok_or_else(|| "--new is required".to_string())?;
    let old_snap: RuleSetSnapshot =
        serde_json::from_slice(&fs::read(&old_p).map_err(|e| format!("{old_p}: {e}"))?)
            .map_err(|e| format!("invalid {old_p}: {e}"))?;
    let new_snap: RuleSetSnapshot =
        serde_json::from_slice(&fs::read(&new_p).map_err(|e| format!("{new_p}: {e}"))?)
            .map_err(|e| format!("invalid {new_p}: {e}"))?;

    let diff = diff_rule_sets(&old_snap, &new_snap);
    let mut out = serde_json::json!({ "diff": diff });
    if let Some(rec_p) = record_path {
        let rec: DecisionRecord =
            serde_json::from_slice(&fs::read(&rec_p).map_err(|e| format!("{rec_p}: {e}"))?)
                .map_err(|e| format!("invalid {rec_p}: {e}"))?;
        let impacts = assess_decision_record_impact(&diff, &rec);
        out["impacts"] = serde_json::to_value(impacts).map_err(|e| e.to_string())?;
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "--help" | "-h" | "help") {
        usage();
        return ExitCode::SUCCESS;
    }
    let result = match args[0].as_str() {
        "fetch" => run_fetch(&args[1..]),
        "import" => run_import(&args[1..]),
        "diff" => run_diff(&args[1..]),
        other => Err(format!("unknown subcommand '{other}'")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}
