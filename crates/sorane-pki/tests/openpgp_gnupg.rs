// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

#![cfg(unix)]

use sorane_pki::detached_sig::{
    export_openpgp_ed25519_public_key, sign_openpgp_ed25519_detached, verify_openpgp_detached,
};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

fn gpg(home: &Path, args: &[&str]) -> Vec<u8> {
    let output = Command::new("gpg")
        .current_dir(home)
        .args(["--no-options", "--homedir"])
        .arg(home)
        .args(["--batch", "--no-tty"])
        .args(args)
        .output()
        .expect("GnuPG must be installed for the interoperability test");
    assert!(
        output.status.success(),
        "gpg {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
#[ignore = "requires GnuPG; exercised explicitly in MCP compatibility CI"]
fn detached_signatures_interoperate_in_both_directions() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    fs::set_permissions(home, fs::Permissions::from_mode(0o700)).unwrap();
    let document = b"OpenPGP interoperability test\n";
    let seed = [42; 32];
    let (key, _) =
        export_openpgp_ed25519_public_key(&seed, "Docs Fixture <docs@example.test>", 1_700_000_000)
            .unwrap();
    let (signature, _) = sign_openpgp_ed25519_detached(document, &seed, 1_700_000_000).unwrap();
    fs::write(home.join("document.txt"), document).unwrap();
    fs::write(home.join("docs.asc"), &key).unwrap();
    fs::write(home.join("docs.sig"), signature).unwrap();

    gpg(home, &["--import", "docs.asc"]);
    gpg(home, &["--verify", "docs.sig", "document.txt"]);

    let uid = "GnuPG Fixture <gnupg@example.test>";
    gpg(
        home,
        &[
            "--pinentry-mode",
            "loopback",
            "--passphrase",
            "",
            "--quick-generate-key",
            uid,
            "ed25519",
            "sign",
            "0",
        ],
    );
    let external_key = gpg(home, &["--armor", "--export", uid]);
    gpg(
        home,
        &[
            "--pinentry-mode",
            "loopback",
            "--passphrase",
            "",
            "--local-user",
            uid,
            "--output",
            "gnupg.sig",
            "--detach-sign",
            "document.txt",
        ],
    );
    let external_signature = fs::read(home.join("gnupg.sig")).unwrap();
    let verification = verify_openpgp_detached(document, &external_signature, Some(&external_key));
    assert!(verification.crypto_valid, "{verification:?}");
    let tampered = verify_openpgp_detached(b"changed", &external_signature, Some(&external_key));
    assert!(!tampered.crypto_valid);
    let wrong_key = verify_openpgp_detached(document, &external_signature, Some(key.as_bytes()));
    assert!(!wrong_key.crypto_valid);
}
