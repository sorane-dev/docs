// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Conformance test against `C2SP/CCTV` age test vectors (`target/age-cctv/testdata`).
//! Run `scripts/test-data/fetch-age-cctv.sh` first, then run with `--ignored`.

use sha2::{Digest, Sha256};

fn parse_cctv_vector(raw: &[u8]) -> Option<(String, Option<String>, Option<String>, bool, &[u8])> {
    let sep = raw.windows(2).position(|w| w == b"\n\n")?;
    let header = std::str::from_utf8(&raw[..sep]).ok()?;
    let body = &raw[sep + 2..];
    let mut expect = String::new();
    let mut identity = None;
    let mut payload_sha256 = None;
    let mut armored = false;
    for line in header.lines() {
        if let Some(v) = line.strip_prefix("expect: ") {
            expect = v.trim().to_owned();
        } else if let Some(v) = line.strip_prefix("identity: ") {
            identity = Some(v.trim().to_owned());
        } else if let Some(v) = line.strip_prefix("payload: ") {
            payload_sha256 = Some(v.trim().to_owned());
        } else if line.trim() == "armored: yes" {
            armored = true;
        }
    }
    Some((expect, identity, payload_sha256, armored, body))
}

fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[test]
#[ignore = "needs target/age-cctv/testdata: run scripts/test-data/fetch-age-cctv.sh"]
fn c2sp_cctv_age_vectors_baseline() {
    let root = std::env::var_os("IBIS_AGE_CCTV")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/age-cctv")
        });
    let dir = root.join("testdata");
    assert!(
        dir.is_dir(),
        "{} missing (run scripts/test-data/fetch-age-cctv.sh)",
        dir.display()
    );

    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no CCTV age vectors found");

    let mut panics = Vec::new();
    let mut success_total = 0usize;
    let mut success_passed = 0usize;
    let mut failure_total = 0usize;
    let mut failure_rejected = 0usize;
    let mut success_failures = Vec::new();
    let mut failure_accepted = Vec::new();

    for path in &files {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let raw = std::fs::read(path).unwrap_or_else(|e| panic!("{name}: {e}"));
        let Some((expect, identity, payload_sha256, _armored, body)) = parse_cctv_vector(&raw) else {
            continue;
        };
        let Some(identity) = identity else {
            // Skip passphrase-only (scrypt) vectors; sorane-pki age_crypto targets X25519/PQ identities.
            continue;
        };

        let res = std::panic::catch_unwind(|| sorane_pki::age_crypto::decrypt_age(body, &identity));
        if expect == "success" {
            success_total += 1;
            match res {
                Err(_) => panics.push(name),
                Ok(Ok(pt)) => {
                    let digest = to_hex(&Sha256::digest(&pt));
                    if payload_sha256.as_deref() == Some(digest.as_str()) {
                        success_passed += 1;
                    } else {
                        success_failures.push(format!(
                            "{name}\tsha256 mismatch: got {digest}, expected {:?}",
                            payload_sha256
                        ));
                    }
                }
                Ok(Err(err)) => success_failures.push(format!("{name}\t{err}")),
            }
        } else {
            failure_total += 1;
            match res {
                Err(_) => panics.push(name),
                Ok(Err(_)) => failure_rejected += 1,
                Ok(Ok(_)) => failure_accepted.push(format!("{name}\t{expect}")),
            }
        }
    }

    std::fs::write(root.join("success_failures.tsv"), success_failures.join("\n")).unwrap();
    std::fs::write(root.join("failure_accepted.tsv"), failure_accepted.join("\n")).unwrap();
    eprintln!(
        "C2SP/CCTV age: success {success_passed}/{success_total}, failure rejected {failure_rejected}/{failure_total}, panics {}",
        panics.len()
    );

    assert!(panics.is_empty(), "CCTV age panics: {panics:?}");
    // 16/24 pass against `sorane-trust-artifacts`: 5 vectors use unsupported hybrid draft stanzas,
    // and 3 vectors (`stream_257_chunks*`, `stream_258_chunks`) exceed `MAX_AGE_INPUT_BYTES` (16 MiB).
    let unexpected_failures: Vec<&String> = success_failures
        .iter()
        .filter(|line| {
            !line.ends_with("\tage input exceeds size limit")
                && !line.ends_with("\tno matching recipient stanza for supplied identity")
        })
        .collect();
    assert!(
        unexpected_failures.is_empty(),
        "unexpected CCTV age failure reasons: {unexpected_failures:?}"
    );
    assert!(
        success_passed >= 16,
        "CCTV age success regression: {success_passed}/{success_total}"
    );
    assert!(
        failure_rejected >= 96,
        "CCTV age failure rejection regression: {failure_rejected}/{failure_total}"
    );
}
