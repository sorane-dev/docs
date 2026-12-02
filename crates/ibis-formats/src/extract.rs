// SPDX-License-Identifier: AGPL-3.0-only
//! Unified read-only Markdown extraction across supported document formats.

use crate::{Error, markdown::export_presentation_to_markdown};

#[derive(Debug, Clone)]
pub struct ExtractedMarkdown {
    pub format: &'static str,
    pub markdown: String,
    pub page_count: Option<usize>,
}

pub fn extract_to_markdown(extension: Option<&str>, data: &[u8]) -> Result<ExtractedMarkdown, Error> {
    let ext = extension.map(str::to_ascii_lowercase);
    if ext.as_deref() == Some("gpkg") || crate::geopackage::is_geopackage(data) {
        let markdown = crate::geopackage::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "geopackage", markdown, page_count: None });
    }
    if ext.as_deref() == Some("zip") && crate::gis::is_shp_zip(data) {
        let markdown = crate::gis::dataset_to_markdown(&crate::gis::parse_shp_zip(data)?);
        return Ok(ExtractedMarkdown { format: "geo", markdown, page_count: None });
    }


    if matches!(ext.as_deref(), Some("jtd" | "jtt" | "jttc")) {
        // JTD parsing lives in ibis-jtd, which itself depends on this crate's
        // Error and model types, so it cannot be called from here. Callers
        // that can depend on both crates route JTD through ibis_jtd::read
        // plus markdown::export_presentation_to_markdown (as the doc-service
        // extract tool does), the same split as ibis_formats::read.
        return Err(Error::new(crate::JTD_MESSAGE));
    }

    if matches!(ext.as_deref(), Some("epub")) || crate::epub::is_epub(data) {
        let markdown = crate::epub::to_markdown(data)?;
        return Ok(ExtractedMarkdown {
            format: "epub",
            markdown,
            page_count: None,
        });
    }

    if matches!(ext.as_deref(), Some("hwp")) {
        let opened = crate::hwp::open(data)?;
        let markdown = export_presentation_to_markdown(&opened.presentation)?;
        return Ok(ExtractedMarkdown {
            format: "hwp",
            markdown,
            page_count: None,
        });
    }

    if matches!(ext.as_deref(), Some("hwpx")) {
        let opened = crate::hwpx::open(data)?;
        let markdown = export_presentation_to_markdown(&opened.presentation)?;
        return Ok(ExtractedMarkdown {
            format: "hwpx",
            markdown,
            page_count: None,
        });
    }

    if matches!(ext.as_deref(), Some("wpd" | "wp6")) {
        let opened = crate::wpd::open(data)?;
        let markdown = export_presentation_to_markdown(&opened.presentation)?;
        return Ok(ExtractedMarkdown {
            format: "wpd",
            markdown,
            page_count: None,
        });
    }

    if matches!(ext.as_deref(), Some("uot")) || crate::uot::is_uot(data) {
        let opened = crate::uot::open(data)?;
        let markdown = export_presentation_to_markdown(&opened.presentation)?;
        return Ok(ExtractedMarkdown {
            format: "uot",
            markdown,
            page_count: None,
        });
    }

    if matches!(ext.as_deref(), Some("md" | "markdown")) {
        let markdown = std::str::from_utf8(data)
            .map_err(|_| Error::new("Markdown file is not valid UTF-8"))?
            .to_owned();
        return Ok(ExtractedMarkdown {
            format: "markdown",
            markdown,
            page_count: None,
        });
    }

    if let Some(markdown) = crate::production_image::geotiff::extract(data).map_err(Error::new)? {
        return Ok(ExtractedMarkdown { format: "geotiff", markdown, page_count: None });
    }
    if matches!(ext.as_deref(), Some("ifc")) || crate::ifc::is_ifc(data) {
        let markdown = crate::ifc::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "ifc", markdown, page_count: None });
    }
    if crate::gsi_dem::is_dem(data) {
        let markdown = crate::gsi_dem::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "gsi-dem", markdown, page_count: None });
    }
    if crate::landxml::is_landxml(data) {
        let markdown = crate::landxml::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "landxml", markdown, page_count: None });
    }
    if let Some(format) = crate::fgd::format_id(data) {
        let markdown = crate::fgd::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format, markdown, page_count: None });
    }
    if matches!(ext.as_deref(), Some("gml" | "citygml")) || crate::citygml::is_citygml(data) {
        let markdown = crate::citygml::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "citygml", markdown, page_count: None });
    }
    if matches!(ext.as_deref(), Some("idml")) || crate::idml::is_idml(data) {
        let markdown = crate::idml::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "idml", markdown, page_count: None });
    }
    if matches!(ext.as_deref(), Some("etax" | "xtx")) || crate::etax::is_etax(data) {
        let markdown = crate::etax::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "etax", markdown, page_count: None });
    }
    if matches!(ext.as_deref(), Some("mpp" | "mpx" | "mspdi")) || crate::ms_project::is_ms_project(data) {
        let markdown = crate::ms_project::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "msproject", markdown, page_count: None });
    }
    if matches!(ext.as_deref(), Some("xsn")) || crate::infopath::is_infopath(data) {
        let markdown = crate::infopath::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "infopath", markdown, page_count: None });
    }
    if matches!(ext.as_deref(), Some("pub")) || crate::publisher::is_publisher(data) {
        let markdown = crate::publisher::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "publisher", markdown, page_count: None });
    }
    if matches!(ext.as_deref(), Some("dxf" | "sfc" | "p21" | "jww")) {
        let markdown = crate::cad::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "cad", markdown, page_count: None });
    }
    if matches!(ext.as_deref(), Some("geojson" | "shp" | "dbf" | "kml" | "kmz" | "gpx")) || crate::gis::is_gis(data) {
        let markdown = crate::gis::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "geo", markdown, page_count: None });
    }
    if matches!(ext.as_deref(), Some("vsd")) || crate::vsd::is_vsd(data) {
        let markdown = crate::vsd::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "vsd", markdown, page_count: None });
    }
    if matches!(ext.as_deref(), Some("one" | "onepkg" | "onetoc2")) || crate::onenote::is_onenote(data) {
        let markdown = crate::onenote::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "onenote", markdown, page_count: None });
    }
    if matches!(ext.as_deref(), Some("pages" | "numbers" | "key")) || crate::iwork::is_iwork(data) {
        let markdown = crate::iwork::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "iwork", markdown, page_count: None });
    }
    if matches!(ext.as_deref(), Some("stl" | "obj" | "glb")) || crate::model3d::is_model3d(data) {
        let markdown = crate::model3d::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "model3d", markdown, page_count: None });
    }
    if matches!(ext.as_deref(), Some("ics" | "vcf" | "p7s")) || crate::pim::is_pim_or_sig(data) {
        let markdown = crate::pim::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "pim", markdown, page_count: None });
    }
    if matches!(ext.as_deref(), Some("drawio" | "dio" | "dot")) || crate::diagram::is_diagram(data) {
        let markdown = crate::diagram::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "diagram", markdown, page_count: None });
    }
    if matches!(ext.as_deref(), Some("xbrl")) || crate::xbrl::is_xbrl(data) {
        let markdown = crate::xbrl::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "xbrl", markdown, page_count: None });
    }
    if matches!(ext.as_deref(), Some("tex" | "adoc" | "rst" | "ttf" | "otf")) || crate::techdoc::is_techdoc_or_font(data) {
        let markdown = crate::techdoc::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "techdoc", markdown, page_count: None });
    }
    if matches!(ext.as_deref(), Some("oas" | "oa2"))
        || (matches!(ext.as_deref(), Some("bin")) && crate::oasys::has_online_signature(data))
    {
        let opened = crate::oasys::open(data, "OASYS text preview").map_err(Error::new)?;
        let markdown = export_presentation_to_markdown(&opened.presentation)?;
        return Ok(ExtractedMarkdown {
            format: "oasys",
            markdown,
            page_count: None,
        });
    }

    if let Some(markdown) = crate::dicom::input_to_markdown(data)? {
        return Ok(ExtractedMarkdown {
            format: "dicom",
            markdown,
            page_count: None,
        });
    }

    if matches!(ext.as_deref(), Some("lzh" | "7z")) || crate::archive::is_lzh(data) || crate::archive::is_7z(data) {
        let markdown = crate::archive::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "archive", markdown, page_count: None });
    }
    if matches!(ext.as_deref(), Some("eml" | "msg" | "mbox" | "dat")) || crate::email::is_email(data) {
        let markdown = crate::email::to_markdown(data)?;
        return Ok(ExtractedMarkdown { format: "email", markdown, page_count: None });
    }

    if ext.as_deref() == Some("zip") {
        if crate::gtfs::is_gtfs(data) {
            let markdown = crate::gtfs::to_markdown(data)?;
            return Ok(ExtractedMarkdown { format: "gtfs", markdown, page_count: None });
        }
        return Err(Error::new("ZIP archive does not match a supported extraction format"));
    }

    let opened = crate::open(data.to_vec())?;
    let format = match crate::Kind::of(&opened.presentation) {
        crate::Kind::Workbook => "workbook",
        crate::Kind::Document => "document",
        crate::Kind::Presentation => "presentation",
        crate::Kind::Pdf => "pdf",
    };
    let page_count = if format == "presentation" {
        Some(opened.presentation.slides.len())
    } else {
        None
    };
    let markdown = export_presentation_to_markdown(&opened.presentation)?;
    Ok(ExtractedMarkdown {
        format,
        markdown,
        page_count,
    })
}

/// Renders an extended/engineering/DTP/GIS/CAD/BIM/PIM/3D format to SVG if supported.
pub fn export_svg(extension: Option<&str>, data: &[u8]) -> Result<Option<String>, Error> {
    let ext = extension.map(str::to_ascii_lowercase);
    if ext.as_deref() == Some("gpkg") || crate::geopackage::is_geopackage(data) {
        return crate::geopackage::to_svg(data);
    }
    if matches!(ext.as_deref(), Some("ifc")) || crate::ifc::is_ifc(data) {
        return crate::ifc::to_svg(data).map(Some);
    }
    if crate::gsi_dem::is_dem(data) {
        return crate::gsi_dem::to_svg(data).map(Some);
    }
    if crate::landxml::is_landxml(data) {
        return crate::landxml::to_svg(data);
    }
    if crate::fgd::is_gsi_vector(data) {
        return crate::fgd::to_svg(data).map(Some);
    }
    if matches!(ext.as_deref(), Some("gml" | "citygml")) || crate::citygml::is_citygml(data) {
        return crate::citygml::to_svg(data).map(Some);
    }
    if matches!(ext.as_deref(), Some("idml")) || crate::idml::is_idml(data) {
        return crate::idml::to_svg(data).map(Some);
    }
    if matches!(ext.as_deref(), Some("mpp" | "mpx" | "mspdi")) || crate::ms_project::is_ms_project(data) {
        return crate::ms_project::to_svg(data).map(Some);
    }
    if matches!(ext.as_deref(), Some("xsn")) || crate::infopath::is_infopath(data) {
        return crate::infopath::to_svg(data).map(Some);
    }
    if matches!(ext.as_deref(), Some("pub")) || crate::publisher::is_publisher(data) {
        return crate::publisher::to_svg(data).map(Some);
    }
    if matches!(ext.as_deref(), Some("dxf" | "sfc" | "p21" | "jww")) {
        return crate::cad::to_svg(data).map(Some);
    }
    if matches!(ext.as_deref(), Some("geojson" | "shp" | "dbf" | "kml" | "kmz" | "gpx")) || crate::gis::is_gis(data) {
        return crate::gis::to_svg(data).map(Some);
    }
    if matches!(ext.as_deref(), Some("vsd")) || crate::vsd::is_vsd(data) {
        return crate::vsd::to_svg(data).map(Some);
    }
    if matches!(ext.as_deref(), Some("one" | "onepkg" | "onetoc2")) || crate::onenote::is_onenote(data) {
        return crate::onenote::to_svg(data).map(Some);
    }
    if matches!(ext.as_deref(), Some("stl" | "obj" | "glb")) || crate::model3d::is_model3d(data) {
        return crate::model3d::to_svg(data).map(Some);
    }
    if matches!(ext.as_deref(), Some("ics" | "vcf" | "p7s")) || crate::pim::is_pim_or_sig(data) {
        return crate::pim::to_svg(data).map(Some);
    }
    if matches!(ext.as_deref(), Some("drawio" | "dio" | "dot")) || crate::diagram::is_diagram(data) {
        return crate::diagram::to_svg(data).map(Some);
    }
    if matches!(ext.as_deref(), Some("xbrl")) || crate::xbrl::is_xbrl(data) {
        return crate::xbrl::to_svg(data).map(Some);
    }
    if matches!(ext.as_deref(), Some("ttf" | "otf")) || crate::techdoc::is_sfnt_font(data) {
        return crate::techdoc::to_svg(data).map(Some);
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_markdown_csv_and_blank_ooxml() {
        let md = extract_to_markdown(Some("md"), b"# Title\n\nBody\n").unwrap();
        assert_eq!(md.format, "markdown");
        assert!(md.markdown.contains("# Title"));

        let csv = extract_to_markdown(Some("csv"), b"code,name\nA01,Tokyo\n").unwrap();
        assert_eq!(csv.format, "workbook");
        assert!(csv.markdown.contains("A01"));

        let docx = crate::blank_file(crate::Kind::Document).unwrap();
        let doc_res = extract_to_markdown(Some("docx"), &docx).unwrap();
        assert_eq!(doc_res.format, "document");

        assert!(extract_to_markdown(Some("jtd"), b"not a jtd").is_err());
    }
}
