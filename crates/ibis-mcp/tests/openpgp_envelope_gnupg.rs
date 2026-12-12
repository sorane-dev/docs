// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

#![cfg(any(target_os = "macos", target_os = "linux"))]

use ibis_doc_service::{Limits, Service};
use serde_json::json;
use std::{fs, path::Path, process::Command};

fn gpg(home: &Path, args: &[&str]) -> Vec<u8> {
    let result = Command::new("gpg")
        .current_dir(home)
        .arg("--homedir")
        .arg(home)
        .args([
            "--no-options",
            "--batch",
            "--no-tty",
            "--pinentry-mode",
            "loopback",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "gpg {args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

#[test]
#[ignore = "requires GnuPG; run by MCP compatibility CI"]
fn gnupg_password_import_and_registered_recipient_export() {
    let fixture = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let document = home.path().join("message.txt");
    let message = b"Example OpenPGP document\n".repeat(64);
    fs::write(&document, &message).unwrap();
    gpg(
        home.path(),
        &[
            "--rfc4880",
            "--symmetric",
            "--cipher-algo",
            "AES256",
            "--compress-algo",
            "ZIP",
            "--passphrase",
            "test-password",
            "--output",
            "password.gpg",
            "message.txt",
        ],
    );
    gpg(
        home.path(),
        &[
            "--rfc4880",
            "--symmetric",
            "--armor",
            "--cipher-algo",
            "AES256",
            "--passphrase",
            "test-password",
            "--output",
            "password.asc",
            "message.txt",
        ],
    );
    let mut service = Service::new(&[fixture.path().to_owned()], false, Limits::default());
    service.set_openpgp_key_store(store.path().to_owned());
    let clear = fixture.path().join("clear.txt");
    for name in ["password.gpg", "password.asc"] {
        let encrypted = fixture.path().join(name);
        fs::copy(home.path().join(name), &encrypted).unwrap();
        let args = |pw: &str| json!({"path": encrypted, "output_path": clear, "password": pw});
        assert!(
            service
                .call("app_export_decrypted_envelope", &args("wrong"))
                .is_err()
        );
        assert!(!clear.exists());
        let result = service
            .call("app_export_decrypted_envelope", &args("test-password"))
            .unwrap();
        assert_eq!(result["format"], "OpenPGP-SEIPD-v1");
        assert_eq!(result["embedded_filename"], "message.txt");
        assert_eq!(fs::read(&clear).unwrap(), message);
        fs::remove_file(&clear).unwrap();
    }
    let mut tampered = fs::read(home.path().join("password.gpg")).unwrap();
    *tampered.last_mut().unwrap() ^= 1;
    let encrypted = fixture.path().join("tampered.gpg");
    fs::write(&encrypted, tampered).unwrap();
    assert!(
        service
            .call(
                "app_export_decrypted_envelope",
                &json!({"path": encrypted, "output_path": clear, "password": "test-password"})
            )
            .is_err()
    );
    assert!(!clear.exists());

    let source = fixture.path().join("message.txt");
    fs::write(&source, &message).unwrap();
    let uid = "Docs Recipient Fixture <recipient@example.test>";
    gpg(
        home.path(),
        &[
            "--passphrase",
            "",
            "--quick-generate-key",
            uid,
            "ed25519",
            "cert",
            "0",
        ],
    );
    let listing =
        String::from_utf8(gpg(home.path(), &["--with-colons", "--list-keys", uid])).unwrap();
    let id = listing
        .lines()
        .find(|line| line.starts_with("fpr:"))
        .unwrap()
        .split(':')
        .nth(9)
        .unwrap();
    let certificate_path = fixture.path().join("recipient.asc");
    fs::write(
        &certificate_path,
        gpg(home.path(), &["--armor", "--export", id]),
    )
    .unwrap();
    let registration = json!({"path": certificate_path, "fingerprint": id});
    service
        .call("app_add_openpgp_public_key", &registration)
        .unwrap();

    let output = fixture.path().join("recipient.asc.gpg");
    let encryption = json!({"path": source, "output_path": output, "registered_recipients": [id]});
    assert!(
        service
            .call("app_export_encrypted_envelope", &encryption)
            .is_err()
    );
    assert!(!output.exists());

    gpg(
        home.path(),
        &[
            "--passphrase",
            "",
            "--quick-add-key",
            id,
            "cv25519",
            "encr",
            "0",
        ],
    );
    let listing =
        String::from_utf8(gpg(home.path(), &["--with-colons", "--list-keys", uid])).unwrap();
    let encryption_id = listing
        .lines()
        .filter(|line| line.starts_with("fpr:"))
        .nth(1)
        .unwrap()
        .split(':')
        .nth(9)
        .unwrap();
    fs::write(
        &certificate_path,
        gpg(home.path(), &["--armor", "--export", id]),
    )
    .unwrap();
    service
        .call("app_update_openpgp_public_key", &registration)
        .unwrap();
    let result = service
        .call("app_export_encrypted_envelope", &encryption)
        .unwrap();
    assert_eq!(result["registered_recipients"], json!([id]));
    assert_eq!(result["encryption_fingerprints"], json!([encryption_id]));
    let ciphertext_name = output.file_name().unwrap().to_str().unwrap();
    fs::copy(&output, home.path().join(ciphertext_name)).unwrap();
    let plaintext = gpg(
        home.path(),
        &["--passphrase", "", "--decrypt", ciphertext_name],
    );
    assert_eq!(plaintext, message);
}
