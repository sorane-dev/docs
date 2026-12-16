// SPDX-License-Identifier: AGPL-3.0-only

use ibis_formats::{
    Kind,
    extract::{export_svg, extract_to_markdown},
    format_registry::{OpenBehavior, capabilities_for_extension, non_svg_format_id},
    geopackage, hdf5, production_image, save, structured_preview,
};

const MINIMAL_PNG: [u8; 75] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2, 8, 2,
    0, 0, 0, 253, 212, 154, 115, 0, 0, 0, 18, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 192, 0,
    194, 12, 255, 129, 0, 0, 31, 238, 5, 251, 11, 217, 104, 139, 0, 0, 0, 0, 73, 69, 78, 68, 174,
    66, 96, 130,
];

const MINIMAL_GEOTIFF: [u8; 250] = [
    73, 73, 42, 0, 8, 0, 0, 0, 12, 0, 0, 1, 4, 0, 1, 0, 0, 0, 2, 0, 0, 0, 1, 1, 4, 0, 1, 0, 0, 0,
    2, 0, 0, 0, 2, 1, 3, 0, 1, 0, 0, 0, 8, 0, 0, 0, 3, 1, 3, 0, 1, 0, 0, 0, 1, 0, 0, 0, 6, 1, 3, 0,
    1, 0, 0, 0, 1, 0, 0, 0, 17, 1, 4, 0, 1, 0, 0, 0, 246, 0, 0, 0, 21, 1, 3, 0, 1, 0, 0, 0, 1, 0,
    0, 0, 22, 1, 4, 0, 1, 0, 0, 0, 2, 0, 0, 0, 23, 1, 4, 0, 1, 0, 0, 0, 4, 0, 0, 0, 14, 131, 12,
    0, 3, 0, 0, 0, 158, 0, 0, 0, 130, 132, 12, 0, 6, 0, 0, 0, 182, 0, 0, 0, 175, 135, 3, 0, 8, 0,
    0, 0, 230, 0, 0, 0, 0, 0, 0, 0, 252, 169, 241, 210, 77, 98, 80, 63, 252, 169, 241, 210, 77, 98,
    80, 63, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 96, 97, 64, 0, 0, 0, 0, 0, 128, 65, 64, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0,
    1, 0, 0, 0, 1, 0, 0, 8, 0, 0, 1, 0, 230, 16, 10, 80, 160, 240,
];

#[cfg(feature = "hdf5")]
fn build_synthetic_hdf5() -> Vec<u8> {
    use hdf5_pure::{AttrValue, FileBuilder};
    let mut file = FileBuilder::new();
    file.set_attr("Satellite", AttrValue::String("GCOM-C | test".to_owned()));
    let mut group = file.create_group("Image_data");
    group
        .create_dataset("SST")
        .with_i32_data(&[100, 200, 300, 400])
        .with_shape(&[2, 2])
        .set_attr("Slope", AttrValue::F64(0.01))
        .set_attr("Unit", AttrValue::String("degree_Celsius".to_owned()));
    file.add_group(group.finish());
    file.finish().unwrap()
}

#[cfg(feature = "hdf5")]
#[test]
fn hdf5_matrix_open_extract_svg_guard_and_corrupt_header() {
    let caps = capabilities_for_extension("h5").expect("h5 capabilities");
    assert!(caps.desktop_open);
    assert!(caps.web_open);
    assert_eq!(caps.open_behavior, OpenBehavior::ReadOnlyPreview);
    assert!(caps.extract_markdown);
    assert!(!caps.export_svg);

    let bytes = build_synthetic_hdf5();
    assert!(hdf5::is_hdf5(&bytes));

    let extracted = extract_to_markdown(Some("h5"), &bytes).unwrap();
    assert_eq!(extracted.format, "hdf5");
    assert!(extracted.markdown.contains("/Image\\_data/SST"));
    assert!(extracted.markdown.contains("Slope"));
    assert!(extracted.markdown.contains("Satellite"));

    let opened = save::open(bytes.clone()).unwrap();
    assert_eq!(Kind::of(&opened.presentation), Kind::Document);
    assert!(opened.source.is_format_preview());

    assert_eq!(export_svg(Some("h5"), &bytes).unwrap(), None);
    assert_eq!(non_svg_format_id(Some("h5"), &bytes), Some("hdf5"));

    assert!(extract_to_markdown(Some("h5"), b"\x89HDF\r\n\x1a\n").is_err());
}

#[test]
fn geopackage_matrix_preview_svg_snapshot_parity_and_xlsx_roundtrip() {
    let caps = capabilities_for_extension("gpkg").expect("gpkg capabilities");
    assert!(caps.desktop_open);
    assert!(caps.web_open);
    assert_eq!(caps.open_behavior, OpenBehavior::ReadOnlyPreview);
    assert!(caps.extract_markdown);
    assert!(caps.export_svg);

    let data = include_bytes!("data/preview.gpkg");
    assert!(geopackage::is_geopackage(data));

    let extracted = extract_to_markdown(Some("gpkg"), data).unwrap();
    assert_eq!(extracted.format, "geopackage");
    assert!(extracted.markdown.contains("Road &#124; lines"));
    assert!(extracted.markdown.contains("EPSG:4326"));

    let svg = export_svg(Some("gpkg"), data).unwrap().expect("geopackage svg");
    assert!(svg.contains("139.000000,-35.000000 140.000000,-36.000000"));
    assert_eq!(non_svg_format_id(Some("gpkg"), data), None);

    let opened = save::open(data.to_vec()).unwrap();
    assert_eq!(Kind::of(&opened.presentation), Kind::Document);
    assert!(opened.source.is_format_preview());

    // Build a Web Worker GeoPackageSnapshotPayload directly and test both render_snapshot and XLSX workbook save.
    use base64::Engine as _;
    let mut wkb = b"GP\0\x01".to_vec();
    wkb.extend(4326i32.to_le_bytes());
    wkb.push(1);
    wkb.extend(2u32.to_le_bytes());
    wkb.extend(2u32.to_le_bytes());
    for xy in [139.0f64, 35.0, 140.0, 36.0] {
        wkb.extend(xy.to_le_bytes());
    }
    let snapshot = geopackage::GeoPackageSnapshotPayload {
        contents: vec![geopackage::GeoPackageContentEntry {
            name: "roads".to_string(),
            kind: "features".to_string(),
            identifier: Some("Roads".to_string()),
            srs_id: Some(4326),
            authority: Some("EPSG".to_string()),
            code: Some(4326),
            bounds: [Some(139.0), Some(35.0), Some(140.0), Some(36.0)],
        }],
        contents_truncated: false,
        layers: vec![geopackage::GeoPackageLayerPayload {
            name: "roads".to_string(),
            srs_id: Some(4326),
            geometry_type: Some("LINESTRING".to_string()),
            error: false,
            blobs: vec![Some(base64::engine::general_purpose::STANDARD.encode(&wkb))],
            truncated: false,
        }],
    };
    let (snap_md, snap_svg) = geopackage::render_snapshot(&snapshot).unwrap();
    assert!(snap_md.contains("| roads | Roads | features | EPSG:4326 | 139, 35, 140, 36 |"));
    assert!(snap_svg.expect("snapshot svg").contains("139.000000,-35.000000 140.000000,-36.000000"));

    let workbook = geopackage::open_workbook_from_snapshot(&snapshot).unwrap();
    assert_eq!(Kind::of(&workbook.presentation), Kind::Workbook);
    assert!(!workbook.source.is_format_preview());
    let xlsx_bytes = workbook
        .source
        .save(&workbook.presentation, save::SaveOptions::default())
        .unwrap();
    let reopened = save::open(xlsx_bytes).unwrap();
    assert_eq!(Kind::of(&reopened.presentation), Kind::Workbook);
}

#[test]
fn production_image_matrix_open_docx_save_geotiff_and_guards() {
    for ext in ["png", "heic", "exr", "psd"] {
        let caps = capabilities_for_extension(ext).expect(ext);
        assert!(caps.desktop_open);
        assert!(caps.web_open);
        assert_eq!(caps.open_behavior, OpenBehavior::ConfirmationDocument);
        assert!(!caps.extract_markdown);
        assert!(!caps.export_svg);
        assert_eq!(non_svg_format_id(Some(ext), b""), Some("production-image"));
    }

    let tif_caps = capabilities_for_extension("tif").expect("tif capabilities");
    assert!(tif_caps.desktop_open);
    assert!(tif_caps.web_open);
    assert_eq!(tif_caps.open_behavior, OpenBehavior::ConfirmationDocument);
    assert!(tif_caps.extract_markdown);
    assert!(!tif_caps.export_svg);
    assert_eq!(non_svg_format_id(Some("tif"), &MINIMAL_GEOTIFF), Some("geotiff"));

    let png_opened = production_image::open(Some("png"), &MINIMAL_PNG)
        .unwrap()
        .expect("png opens");
    assert_eq!(Kind::of(&png_opened.presentation), Kind::Document);
    assert!(!png_opened.source.is_format_preview());
    let docx_bytes = png_opened
        .source
        .save(&png_opened.presentation, save::SaveOptions::default())
        .unwrap();
    let docx_reopened = save::open(docx_bytes).unwrap();
    assert_eq!(Kind::of(&docx_reopened.presentation), Kind::Document);

    let tif_opened = production_image::open(Some("tif"), &MINIMAL_GEOTIFF)
        .unwrap()
        .expect("geotiff opens");
    assert_eq!(Kind::of(&tif_opened.presentation), Kind::Document);
    let tif_extracted = extract_to_markdown(Some("tif"), &MINIMAL_GEOTIFF).unwrap();
    assert_eq!(tif_extracted.format, "geotiff");
    assert!(tif_extracted.markdown.contains("2 × 2"));
    assert!(tif_extracted.markdown.contains("EPSG:4326"));

    // Size limit guard (128 MiB + 1 byte) fails before decoding.
    let oversized = vec![0u8; 128 * 1024 * 1024 + 1];
    assert!(production_image::open(Some("png"), &oversized).is_err());

    #[cfg(feature = "pro-image")]
    {
        use std::io::Cursor;
        let pixels = image::Rgba32FImage::from_pixel(1, 1, image::Rgba([0.25, 0.5, 1.0, 1.0]));
        let mut exr = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba32F(pixels)
            .write_to(&mut exr, image::ImageFormat::OpenExr)
            .unwrap();
        let (exr_opened, exposure) = production_image::open_with_exposure(Some("exr"), exr.get_ref())
            .unwrap()
            .expect("exr opens");
        assert_eq!(Kind::of(&exr_opened.presentation), Kind::Document);
        let exposure = exposure.expect("exr exposure state");
        assert!(!exposure.preview_png(1).unwrap().is_empty());

        use ag_psd::psd::{ColorMode, ImageResources, PixelData, Psd, VersionInfo, WriteOptions};
        let psd = Psd {
            width: 1.0,
            height: 1.0,
            color_mode: Some(ColorMode::Rgb),
            bits_per_channel: Some(8.0),
            image_data: Some(PixelData {
                width: 1,
                height: 1,
                data: vec![10, 20, 30, 255],
            }),
            image_resources: Some(ImageResources {
                version_info: Some(VersionInfo::default()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let no_composite = ag_psd::write_psd(&psd, &WriteOptions::default());
        assert!(matches!(
            production_image::open(Some("psd"), &no_composite),
            Err(err) if err.contains("Maximize Compatibility")
        ));

        let heic = include_bytes!("fixtures/preview-chart.heic");
        let heic_opened = production_image::open(Some("heic"), heic)
            .unwrap()
            .expect("heic opens");
        assert_eq!(Kind::of(&heic_opened.presentation), Kind::Document);
    }
}

#[test]
fn xml_matrix_generic_specialist_xml_view_and_security_guards() {
    let xml_caps = capabilities_for_extension("xml").expect("xml capabilities");
    assert!(xml_caps.desktop_open);
    assert!(xml_caps.web_open);
    assert_eq!(xml_caps.open_behavior, OpenBehavior::ReadOnlyPreview);
    assert!(xml_caps.extract_markdown);
    assert!(!xml_caps.export_svg);

    let etax_caps = capabilities_for_extension("etax").expect("etax capabilities");
    assert!(etax_caps.desktop_open);
    assert!(etax_caps.web_open);
    assert_eq!(etax_caps.open_behavior, OpenBehavior::ReadOnlyPreview);
    assert!(etax_caps.extract_markdown);

    let generic_xml = include_bytes!("../../../test/fixtures/structured-preview/training.xml");
    let extracted_generic = extract_to_markdown(Some("xml"), generic_xml).unwrap();
    assert_eq!(extracted_generic.format, "xml");
    assert!(extracted_generic.markdown.contains("安全研修"));
    assert!(extracted_generic.markdown.contains("00123"));
    assert_eq!(non_svg_format_id(Some("xml"), generic_xml), Some("xml"));

    let specialist_xml =
        include_bytes!("../../../test/fixtures/structured-preview/etax/life-insurance.xml");
    let extracted_specialist = extract_to_markdown(Some("xml"), specialist_xml).unwrap();
    assert_ne!(extracted_specialist.format, "xml");
    assert!(!extracted_specialist.markdown.is_empty());

    let custom_xml = br#"<?xml version="1.0"?><Report xmlns="urn:example:report"><Title>Sample Report</Title><Total>42</Total></Report>"#;
    let custom_def = br#"{"version":1,"title":"Custom Report","root":{"namespace":"urn:example:report","name":"Report"},"entries":[{"kind":"field","path":["Title"],"label":"Title"},{"kind":"field","path":["Total"],"label":"Total"}]}"#;
    let viewed = structured_preview::xml_view::read(custom_xml, custom_def).unwrap();
    assert_eq!(viewed.format, "XML");
    assert!(viewed.fields.iter().any(|f| f.name == "Title" && f.value == "Sample Report"));
    assert!(viewed.fields.iter().any(|f| f.name == "Total" && f.value == "42"));

    // Nesting guard (> 256 levels).
    let deep = format!("{}{}", "<a>".repeat(300), "</a>".repeat(300));
    assert!(structured_preview::read("xml", deep.as_bytes()).is_err());
    assert!(extract_to_markdown(Some("xml"), deep.as_bytes()).is_err());

    // DTD guard.
    let dtd = br#"<!DOCTYPE note [<!ENTITY xxe SYSTEM "file:///etc/passwd">]><note>&xxe;</note>"#;
    assert!(structured_preview::xml_view::read(dtd, custom_def).is_err());
    assert!(structured_preview::read("xml", dtd).is_err());
    assert!(extract_to_markdown(Some("xml"), dtd).is_err());

    // Size limit guard (> 1 MiB).
    let mut big_xml = String::from("<root>");
    big_xml.push_str(&"x".repeat(1024 * 1024));
    big_xml.push_str("</root>");
    assert_eq!(
        structured_preview::read("xml", big_xml.as_bytes()).err().as_deref(),
        Some(structured_preview::SIZE_LIMIT_ERROR)
    );
}
