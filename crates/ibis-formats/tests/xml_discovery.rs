// SPDX-License-Identifier: AGPL-3.0-only

use ibis_formats::structured_preview::xml_references::{discovery::discover, package_uri};
use std::collections::BTreeSet;
use url::Url;

#[test]
fn walks_cross_domain_definitions_and_keeps_dataset_links_on_demand() {
    let entry = package_uri("report.xbrl").unwrap();
    let mut fetched = BTreeSet::new();
    let graph = discover(entry.clone(), |url, _| {
        assert!(fetched.insert(url.clone()), "duplicate fetch: {url}");
        let bytes = match url.as_str() {
            "xml-package:///report.xbrl" => br#"<x:xbrl xmlns:x="http://www.xbrl.org/2003/instance" xmlns:l="http://www.xbrl.org/2003/linkbase" xmlns:xl="http://www.w3.org/1999/xlink"><l:schemaRef xl:href="https://publisher.example/schema.xsd"/></x:xbrl>"#.as_slice(),
            "https://publisher.example/schema.xsd" => br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:report">
                <xs:include schemaLocation="schema.xsd#self"/>
                <xs:import namespace="urn:location" schemaLocation="geo/location.xsd"/>
                <xs:element name="Amount" type="xs:decimal"><xs:annotation><xs:documentation xml:lang="en">Amount</xs:documentation></xs:annotation></xs:element>
            </xs:schema>"#,
            "https://publisher.example/geo/location.xsd" => br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                <xs:include xml:base="../" schemaLocation="schema.xsd"/>
                <xs:include schemaLocation="missing.xsd"/>
            </xs:schema>"#,
            "https://publisher.example/geo/missing.xsd" => return Ok(None),
            _ => panic!("unexpected URI: {url}"),
        };
        Ok(Some(bytes.to_vec()))
    });
    assert_eq!(fetched.len(), 4);
    assert_eq!(graph.documents.len(), 3);
    assert_eq!(graph.issues.len(), 1);
    let def = &graph.documents["https://publisher.example/schema.xsd"];
    assert_eq!(def.target_namespace.as_deref(), Some("urn:report"));
    assert_eq!(
        def.definitions[0].declared_type.as_deref(),
        Some("xs:decimal")
    );
    assert_eq!(def.definitions[0].labels[0].language.as_deref(), Some("en"));
    assert!(!graph.limit_reached);

    let uri = Url::parse("https://publisher.example/catalog.rdf").unwrap();
    let graph = discover(uri.clone(), |url, _| {
        if url.path() == "/catalog.rdf" {
            Ok(Some(br#"<r:RDF xmlns:r="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:o="http://www.w3.org/2002/07/owl#" xmlns:d="http://www.w3.org/ns/dcat#" xmlns:s="http://www.w3.org/2004/02/skos/core#">
              <o:Ontology><o:imports r:resource="ontology.rdf"/></o:Ontology>
              <s:Concept r:about="https://publisher.example/term"><s:prefLabel xml:lang="ja">Term</s:prefLabel><s:closeMatch r:resource="https://another.example/related"/></s:Concept>
              <d:Distribution><d:downloadURL r:resource="https://data.example/rows.csv"/></d:Distribution>
            </r:RDF>"#.to_vec()))
        } else {
            assert_eq!(url.path(), "/ontology.rdf");
            Ok(Some(b"<defs/>".to_vec()))
        }
    });
    let catalog = &graph.documents[uri.as_str()];
    assert_eq!(
        catalog
            .references
            .iter()
            .filter(|link| !link.dependency)
            .count(),
        2
    );
    assert_eq!(
        catalog.definitions[0].labels[0].language.as_deref(),
        Some("ja")
    );
}

#[test]
fn follows_jsonld_contexts_and_limits_recursive_discovery() {
    let uri = Url::parse("https://publisher.example/entry.jsonld").unwrap();
    let graph = discover(uri, |url, _| {
        let bytes = match url.path() {
            "/entry.jsonld" => br#"{"@context":["a.jsonld",{"@import":"b.jsonld","term":{"@id":"https://data.example/item"}}]}"#.as_slice(),
            "/a.jsonld" => br#"{"@context":"entry.jsonld"}"#,
            "/b.jsonld" => br#"{"@context":{"term":"https://data.example/item"}}"#,
            _ => panic!("unexpected context URI: {url}"),
        };
        Ok(Some(bytes.to_vec()))
    });
    assert_eq!(graph.documents.len(), 3);

    let uri = Url::parse("https://publisher.example/0").unwrap();
    let graph = discover(uri, |url, _| {
        let n: usize = url.path()[1..].parse().unwrap();
        Ok(Some(format!(r#"{{"@context":"{}"}}"#, n + 1).into_bytes()))
    });
    assert!(graph.limit_reached);
    assert_eq!(graph.documents.len(), 128);
}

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

#[test]
fn uses_the_effective_document_uri_after_a_redirect() {
    use ibis_formats::structured_preview::xml_references::discovery::{
        Resource, discover_with_sources,
    };

    let entry = Url::parse("https://publisher.example/start.xsd").unwrap();
    let graph = discover_with_sources(entry.clone(), |uri, _| {
        if uri == &entry {
            return Ok(Some(Resource {
                bytes: br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                    <xs:include schemaLocation="sibling.xsd"/>
                    <xs:include schemaLocation="https://["/>
                </xs:schema>"#
                    .to_vec(),
                effective_base: Some(
                    Url::parse("https://mirror.example/nested/final.xsd").unwrap(),
                ),
            }));
        }
        assert_eq!(uri.as_str(), "https://mirror.example/nested/sibling.xsd");
        Ok(Some(b"<defs/>".to_vec().into()))
    });
    assert_eq!(graph.documents.len(), 2);
    assert_eq!(graph.documents[entry.as_str()].warnings.len(), 1);
}
