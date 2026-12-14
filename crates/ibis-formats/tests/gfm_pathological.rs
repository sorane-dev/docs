// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Runs `github/cmark-gfm`'s `test/pathological_tests.py` inputs against `open_markdown`
//! to verify there are no panics, stack overflows, or quadratic blowups.
//! Run `scripts/test-data/fetch-gfm-spec.sh` first, then run with `--ignored`.

use std::time::{Duration, Instant};

#[test]
#[ignore = "needs target/gfm/pathological_tests.py: run scripts/test-data/fetch-gfm-spec.sh"]
fn cmark_gfm_pathological_inputs_complete_without_panic_or_blowup() {
    let path = std::env::var_os("IBIS_GFM_PATHOLOGICAL")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/gfm/pathological_tests.py")
        });
    assert!(path.exists(), "{}: run scripts/test-data/fetch-gfm-spec.sh", path.display());

    // Extract `(name, input)` pairs from `pathological_tests.py` using Python 3
    // with a stub `cmark` module so `hash_collisions()` and all expressions evaluate cleanly.
    let script = r#"
import importlib.util, json, sys, types
cmark_stub = types.ModuleType("cmark")
cmark_stub.CMark = object
sys.modules["cmark"] = cmark_stub
spec = importlib.util.spec_from_file_location("pathological_tests", sys.argv[1])
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)
out = [{"name": k, "input": v[0]} for k, v in mod.pathological.items()]
print(json.dumps(out))
"#;
    let output = std::process::Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(&path)
        .output()
        .expect("python3 must be available to load pathological_tests.py");
    assert!(
        output.status.success(),
        "python3 failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let cases: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let cases = cases.as_array().expect("array of pathological cases");
    assert!(!cases.is_empty(), "no pathological cases loaded");

    // Generous per-case budget in unoptimized debug builds; catches O(n^2) blowups.
    let budget = Duration::from_secs(20);
    let mut slow = Vec::new();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let input = case["input"].as_str().unwrap();
        let start = Instant::now();
        let res = std::panic::catch_unwind(|| {
            ibis_formats::markdown::open_markdown(input.as_bytes().to_vec())
        });
        let elapsed = start.elapsed();
        assert!(res.is_ok(), "panic on pathological case '{name}'");
        eprintln!("{:>7.1} ms  {name}", elapsed.as_secs_f64() * 1000.0);
        if elapsed > budget {
            slow.push(format!("{name}: {:.2}s", elapsed.as_secs_f64()));
        }
    }

    assert!(
        slow.is_empty(),
        "Pathological cases exceeded {budget:?} budget:\n{}",
        slow.join("\n")
    );
}
