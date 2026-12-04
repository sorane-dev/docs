// SPDX-License-Identifier: AGPL-3.0-only

use ibis_formats::{
    structured_preview::xml_references::{XmlPackage, package_uri, resolve, target_by_id},
    xbrl::schema_references,
};
use ibis_ooxml::zip::{EntryMeta, Writer};
use roxmltree::Document;
use url::Url;

fn package(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = Writer::new();
    for &(name, bytes) in members {
        writer.add(name, EntryMeta::new(), bytes).unwrap();
    }
    writer.finish().unwrap()
}

#[test]
fn follows_instance_schema_refs_and_cross_document_ids_inside_a_package() {
    let catalog = br#"
        <catalog xmlns="urn:oasis:names:tc:entity:xmlns:xml:catalog" xml:base="../">
          <rewriteURI uriStartString="https://taxonomy.example/" rewritePrefix="general/"/>
          <group xml:base="official/">
            <rewriteURI uriStartString="https://taxonomy.example/%32025/" rewritePrefix="2025/"/>
          </group>
          <uri name="https://taxonomy.example/2025/report.xsd" uri="custom/report.xsd"/>
        </catalog>"#;
    let instance = br#"
        <x:xbrl xmlns:x="http://www.xbrl.org/2003/instance"
                xmlns:link="http://www.xbrl.org/2003/linkbase"
                xmlns:xl="http://www.w3.org/1999/xlink" xml:base="https://taxonomy.example/">
          <link:schemaRef xml:base="2025/" xl:href="report.xsd"/>
        </x:xbrl>"#;
    let entry_schema = br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <xs:include schemaLocation="concepts.xsd"/>
        </xs:schema>"#;
    let concepts = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:m="urn:other">
          <xs:element m:id="概念" name="Wrong"/>
          <xs:element id="概念" name="Revenue"/>
        </xs:schema>"#;
    let bytes = package(&[
        ("Bundle/META-INF/catalog.xml", catalog),
        ("Bundle/reports/instance.xbrl", instance),
        ("Bundle/custom/report.xsd", entry_schema),
        ("Bundle/general/2025/concepts.xsd", b"less specific mapping"),
        ("Bundle/official/2025/concepts.xsd", concepts.as_bytes()),
    ]);
    let backend = XmlPackage::new(&bytes, Some("Bundle/META-INF/catalog.xml")).unwrap();
    let instance_uri = package_uri("Bundle/reports/instance.xbrl").unwrap();
    let (_, source) = backend.read(&instance_uri, 4096).unwrap().unwrap();
    let refs = schema_references(&source, &instance_uri).unwrap();
    assert_eq!(refs.len(), 1);
    let entry = &refs[0];
    let (physical_entry, data) = backend.read(entry, 4096).unwrap().unwrap();
    assert_eq!(physical_entry.path(), "/Bundle/custom/report.xsd");
    let parsed = Document::parse(std::str::from_utf8(&data).unwrap()).unwrap();
    let include = parsed.root_element().first_element_child().unwrap();
    let uri = resolve(include.attribute("schemaLocation").unwrap(), include, entry).unwrap();
    let reference = uri.join("#%E6%A6%82%E5%BF%B5").unwrap();
    let (physical_concepts, data) = backend.read(&reference, 4096).unwrap().unwrap();
    assert_eq!(
        physical_concepts.path(),
        "/Bundle/official/2025/concepts.xsd"
    );
    let parsed = Document::parse(std::str::from_utf8(&data).unwrap()).unwrap();
    let target = target_by_id(&parsed, &physical_concepts, Some((None, "id")))
        .unwrap()
        .unwrap();
    assert_eq!(target.attribute("name"), Some("Revenue"));
}

#[test]
fn loads_literal_member_names_and_reports_missing_resources() {
    let bytes = package(&[("reports/試験 #100%.xml", b"<data xml:id='self'/>")]);
    let backend = XmlPackage::new(&bytes, None).unwrap();
    let document = package_uri("reports/試験 #100%.xml").unwrap();
    let parsed = Document::parse("<data xml:id='self'/>").unwrap();
    let reference = resolve("#self", parsed.root_element(), &document).unwrap();
    let (location, data) = backend.read(&reference, 64).unwrap().unwrap();
    assert_eq!(location.fragment(), Some("self"));
    assert_eq!(data, b"<data xml:id='self'/>");
    assert!(target_by_id(&parsed, &location, None).unwrap().is_some());
    assert!(backend.read(&document, 1).is_err());
    assert!(
        backend
            .read(&document.join("missing.xml").unwrap(), 64)
            .unwrap()
            .is_none()
    );
    assert!(
        backend
            .read(
                &Url::parse("https://unmapped.example/test.xml").unwrap(),
                64
            )
            .is_err()
    );
    assert!(
        backend
            .read(&Url::parse("file:///test.xml").unwrap(), 64)
            .is_err()
    );
    assert!(
        backend
            .read(&document.join("encoded%2Fseparator.xml").unwrap(), 64)
            .is_err()
    );
}

#[test]
fn rejects_ambiguous_ids_and_nonlocal_catalog_targets() {
    let document = Document::parse("<root><item id='same'/><item xml:id='same'/></root>").unwrap();
    let uri = Url::parse("https://taxonomy.example/data.xml#same").unwrap();
    assert!(target_by_id(&document, &uri, Some((None, "id"))).is_err());
    let catalog = br#"<catalog xmlns="urn:oasis:names:tc:entity:xmlns:xml:catalog">
          <uri name="https://taxonomy.example/" uri="file:///schema.xsd"/>
        </catalog>"#;
    let bytes = package(&[("META-INF/catalog.xml", catalog)]);
    assert!(XmlPackage::new(&bytes, Some("META-INF/catalog.xml")).is_err());
}
