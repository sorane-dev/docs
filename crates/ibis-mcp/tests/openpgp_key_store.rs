// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn cli_registration_is_visible_to_mcp_verification() {
    let files = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let document = files.path().join("document.txt");
    let key_path = files.path().join("key.asc");
    let message = b"Example document\n";
    // GnuPG 2.5.24 generated the Ed25519 key and signature in an isolated keyring.
    let fingerprint = "A53A6B5DFC5D09E9FF1A02F45F82127F49E8EA87";
    fs::write(&document, message).unwrap();
    fs::write(
        document.with_extension("txt.asc"),
        include_bytes!("fixtures/openpgp/document.txt.asc"),
    )
    .unwrap();
    fs::write(&key_path, include_bytes!("fixtures/openpgp/sender.asc")).unwrap();

    let command = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ibisOffice-mcp"));
        command
            .arg("--allow-dir")
            .arg(files.path())
            .arg("--openpgp-key-store")
            .arg(store.path());
        command
    };
    let register = |fingerprint: &str, read_only: bool| {
        let mut command = command();
        if read_only {
            command.arg("--read-only");
        }
        command
            .args(["--call", "app_add_openpgp_public_key", "--args"])
            .arg(json!({"path": key_path, "fingerprint": fingerprint}).to_string())
            .output()
            .unwrap()
    };
    assert!(!register(&"0".repeat(40), false).status.success());
    assert!(!register(fingerprint, true).status.success());
    let result = register(&fingerprint.to_ascii_lowercase(), false);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout).unwrap()["added"],
        true
    );
    let duplicate = register(fingerprint, false);
    assert!(duplicate.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&duplicate.stdout).unwrap()["added"],
        false
    );

    let modified_export = include_str!("fixtures/openpgp/sender.asc").replacen(
        "\n\n",
        "\nComment: distinct export\n\n",
        1,
    );
    fs::write(&key_path, modified_export).unwrap();
    assert!(!register(fingerprint, false).status.success());

    let request = |tool, args| {
        let mut child = command()
            .arg("--read-only")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(
            child.stdin.take().unwrap(),
            "{}",
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}})
        ).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let response = serde_json::from_slice::<Value>(&output.stdout).unwrap();
        assert_eq!(response["result"]["isError"], false, "{response}");
        response["result"]["structuredContent"].clone()
    };
    let keys = request("app_list_openpgp_public_keys", json!({}));
    assert_eq!(keys["keys"].as_array().unwrap().len(), 1);
    assert_eq!(keys["keys"][0]["primary"]["fingerprint"], fingerprint);
    let args = json!({"path": document, "registered_fingerprint": fingerprint});
    let verification = request("app_get_detached_signature", args.clone());
    assert_eq!(verification["registered_key_matched"], true);
    assert_eq!(verification["verification"]["crypto_valid"], true);
    assert!(verification["verification"]["trusted_signer_matched"].is_null());
    fs::write(&document, b"changed").unwrap();
    let verification = request("app_get_detached_signature", args);
    assert_eq!(verification["registered_key_matched"], false);
}

#[test]
fn registered_key_checks_gnupg_signing_subkey_and_certificate_status() {
    use ibis_doc_service::{Limits, Service};

    let files = tempfile::tempdir().unwrap();
    let document = files.path().join("subkey-document.txt");
    let key_path = files.path().join("subkey-sender.asc");
    fs::write(&document, b"Example document\n").unwrap();
    fs::write(
        document.with_extension("txt.asc"),
        include_bytes!("fixtures/openpgp/subkey-document.txt.asc"),
    )
    .unwrap();

    // GnuPG 2.5.24 exported the same primary key in three certificate states.
    let fingerprint = "044F45AFB5EEB4879F84A5F5BF03BC6B58FBACA8";
    let signer = "CE530F3478F0D4FF1A38FD131A3E1E880DE2CCD8";
    for (certificate, expected_error) in [
        (include_str!("fixtures/openpgp/subkey-sender.asc"), None),
        (
            include_str!("fixtures/openpgp/subkey-expired-sender.asc"),
            Some("expired"),
        ),
        (
            include_str!("fixtures/openpgp/subkey-revoked-sender.asc"),
            Some("revoked"),
        ),
    ] {
        let store = tempfile::tempdir().unwrap();
        let mut service = Service::new(&[files.path().to_owned()], false, Limits::default());
        service.set_openpgp_key_store(store.path().to_owned());
        fs::write(&key_path, certificate).unwrap();
        service
            .call(
                "app_add_openpgp_public_key",
                &json!({"path": key_path, "fingerprint": fingerprint}),
            )
            .unwrap();
        let result = service
            .call(
                "app_get_detached_signature",
                &json!({"path": document, "registered_fingerprint": fingerprint}),
            )
            .unwrap();
        assert_eq!(result["registered_primary_fingerprint"], fingerprint);
        assert_eq!(result["verification"]["key_fingerprint"], signer);
        assert_eq!(result["verification"]["crypto_valid"], true);
        assert_eq!(result["registered_key_matched"], expected_error.is_none());
        if let Some(error) = expected_error {
            assert_eq!(result["registered_key_status"], "invalid_signing_subkey");
            assert!(
                result["verification"]["errors"].to_string().contains(error),
                "{result}"
            );
        } else {
            assert_eq!(result["registered_key_status"], "valid_signing_subkey");
        }
    }
}
