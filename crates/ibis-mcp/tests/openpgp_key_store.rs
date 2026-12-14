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
    let fingerprint = "E3770CDA59BC8397382461D9CEEA46AE76E24B12";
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
    let write_key = |tool, fingerprint: &str, read_only: bool| {
        let mut command = command();
        if read_only {
            command.arg("--read-only");
        }
        command
            .args(["--call", tool, "--args"])
            .arg(json!({"path": key_path, "fingerprint": fingerprint}).to_string())
            .output()
            .unwrap()
    };
    let register = |fingerprint: &str, read_only: bool| {
        write_key("app_add_openpgp_public_key", fingerprint, read_only)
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
    assert_eq!(verification["registered_key_status"], "valid_primary_key");
    assert!(verification["verification"]["trusted_signer_matched"].is_null());
    fs::write(&document, b"changed").unwrap();
    let verification = request("app_get_detached_signature", args.clone());
    assert_eq!(verification["registered_key_matched"], false);
    fs::write(&document, message).unwrap();

    let update = |read_only| write_key("app_update_openpgp_public_key", fingerprint, read_only);
    fs::write(
        &key_path,
        include_bytes!("fixtures/openpgp/revoked-sender.asc"),
    )
    .unwrap();
    assert!(!update(true).status.success());
    assert!(
        !write_key("app_update_openpgp_public_key", &"0".repeat(40), false)
            .status
            .success()
    );
    let result = update(false);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout).unwrap()["updated"],
        true
    );
    let revoked = request("app_get_detached_signature", args.clone());
    assert_eq!(revoked["registered_key_status"], "invalid_primary_key");
    assert_eq!(revoked["verification"]["crypto_valid"], true);
    assert_eq!(revoked["registered_key_matched"], false);
    assert!(
        revoked["verification"]["errors"]
            .to_string()
            .contains("revoked"),
        "{revoked}"
    );

    fs::write(&key_path, include_bytes!("fixtures/openpgp/sender.asc")).unwrap();
    let result = update(false);
    assert!(result.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout).unwrap()["updated"],
        false
    );
    assert_eq!(request("app_get_detached_signature", args), revoked);

    let exported = request(
        "app_export_openpgp_public_key",
        json!({"fingerprint": fingerprint}),
    );
    let exported = exported["public_key"].as_str().unwrap();
    let raw = ibis_formats::detached_sig::decode_ascii_armor(exported.as_bytes()).unwrap();
    let packets = ibis_formats::detached_sig::parse_openpgp_packets(&raw.body).unwrap();
    assert!(
        packets
            .iter()
            .any(|packet| packet.tag == 2 && packet.body.get(1) == Some(&0x20))
    );

    let remove = |fp: &str, read_only: bool| {
        let mut cmd = command();
        if read_only {
            cmd.arg("--read-only");
        }
        cmd.arg("--call")
            .arg("app_remove_openpgp_public_key")
            .arg("--args")
            .arg(json!({ "fingerprint": fp }).to_string())
            .output()
            .unwrap()
    };
    assert!(!remove(fingerprint, true).status.success());
    let removed = remove(fingerprint, false);
    assert!(
        removed.status.success(),
        "{}",
        String::from_utf8_lossy(&removed.stderr)
    );
    let removed_json = serde_json::from_slice::<Value>(&removed.stdout).unwrap();
    assert_eq!(removed_json["removed"], true);
    let remaining = request("app_list_openpgp_public_keys", json!({}));
    assert_eq!(remaining["keys"].as_array().unwrap().len(), 0);
    assert!(!remove(fingerprint, false).status.success());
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
        fs::write(
            &key_path,
            include_bytes!("fixtures/openpgp/subkey-primary-only.asc"),
        )
        .unwrap();
        let key_args = json!({"path": key_path, "fingerprint": fingerprint});
        service
            .call("app_add_openpgp_public_key", &key_args)
            .unwrap();
        let document_args = json!({"path": document, "registered_fingerprint": fingerprint});
        let before_update = service
            .call("app_get_detached_signature", &document_args)
            .unwrap();
        assert_eq!(before_update["registered_key_matched"], false);
        fs::write(&key_path, certificate).unwrap();
        let update = service
            .call("app_update_openpgp_public_key", &key_args)
            .unwrap();
        assert_eq!(update["updated"], true);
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
