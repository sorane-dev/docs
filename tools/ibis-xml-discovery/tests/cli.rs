// SPDX-License-Identifier: AGPL-3.0-only

#[cfg(not(target_family = "wasm"))]
#[test]
fn command_reads_local_files_and_an_embedded_catalog_offline() {
    use ibis_ooxml::zip::{EntryMeta, Writer};
    use std::{fs, process::Command};

    let folder = tempfile::tempdir().unwrap();
    let schema = br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
        <xs:import namespace="urn:codes"/>
    </xs:schema>"#;
    let catalog = br#"<catalog xmlns="urn:oasis:names:tc:entity:xmlns:xml:catalog">
        <uri name="urn:codes" uri="../codes.xsd"/>
    </catalog>"#;
    let mut writer = Writer::new();
    for (name, bytes) in [
        ("report.xsd", schema.as_slice()),
        ("META-INF/catalog.xml", catalog.as_slice()),
        ("codes.xsd", b"<defs/>".as_slice()),
    ] {
        writer.add(name, EntryMeta::new(), bytes).unwrap();
    }
    let path = folder.path().join("definitions.zip");
    fs::write(&path, writer.finish().unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_ibis-xml-discovery"))
        .arg("report.xsd")
        .arg("--zip")
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["documents"]["urn:codes"]["root"], "defs");
    assert_eq!(report["issues"].as_object().unwrap().len(), 0);

    fs::write(folder.path().join("report.xsd"), schema).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_ibis-xml-discovery"))
        .arg(folder.path().join("report.xsd"))
        .output()
        .unwrap();
    assert!(output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(report["issues"]["urn:codes"].is_string());
}
