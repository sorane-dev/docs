// SPDX-License-Identifier: AGPL-3.0-only
//! Explicit registration of sorane-only extract, preview, SVG, and tool-extension
//! metadata.
//!
//! Adding a format should mean a new module plus one row in this file (inserted
//! into the relevant walk-order lists). Callers in `extract.rs`,
//! `tools_extract.rs`, and the preview cluster in `save/mod.rs` walk these
//! lists rather than maintaining their own `if` chains or extension arrays.
//!
//! Walk orders match the historical sniff order, including special cases such
//! as Shapefile ZIP before the EPUB sniffer, GeoTIFF before IFC, and FGD
//! before CityGML. JTD is intentionally not registered here: extraction lives
//! in `ibis-jtd`, which depends on this crate.

use std::sync::OnceLock;

use crate::Error;

/// Markdown produced by a registered extractor.
#[derive(Debug, Clone)]
pub struct ExtractedMarkdown {
    pub format: &'static str,
    pub markdown: String,
    pub page_count: Option<usize>,
}

fn extracted(format: &'static str, markdown: String) -> ExtractedMarkdown {
    ExtractedMarkdown { format, markdown, page_count: None }
}

/// How `extract_to_markdown` historically recognized this format.
#[derive(Clone, Copy)]
pub enum ExtractHow {
    /// Extension is one of `FormatDesc::extensions`, or `sniff` is true.
    ExtOrSniff(fn(&[u8]) -> Result<String, Error>),
    /// Extension only (no sniff), as used by CAD and several word-processor formats.
    ExtOnly(fn(&[u8]) -> Result<String, Error>),
    /// Sniff only (FGD, so a `.gml` FGD file is not taken by CityGML).
    SniffOnly(fn(&[u8]) -> Result<String, Error>),
    /// Recognition or conversion that does not fit the patterns above.
    Custom(fn(Option<&str>, &[u8]) -> Result<Option<ExtractedMarkdown>, Error>),
}

/// How `export_svg` historically recognized this format.
#[derive(Clone, Copy)]
pub enum SvgHow {
    ExtOrSniff(fn(&[u8]) -> Result<String, Error>),
    ExtOnly(fn(&[u8]) -> Result<String, Error>),
    SniffOnly(fn(&[u8]) -> Result<String, Error>),
    Custom(fn(Option<&str>, &[u8]) -> Result<Option<String>, Error>),
}

/// How the `save/mod.rs` preview cluster historically recognized this format.
#[derive(Clone, Copy)]
pub enum PreviewHow {
    MarkdownOnly(fn(&[u8]) -> bool, fn(&[u8]) -> Result<String, Error>),
    MarkdownAndSvg(
        fn(&[u8]) -> bool,
        fn(&[u8]) -> Result<String, Error>,
        fn(&[u8]) -> Result<String, Error>,
    ),
    Custom(fn(&[u8]) -> Result<Option<(String, Option<String>)>, Error>),
}

/// One format's extract / preview / SVG / extension / MIME descriptor.
pub struct FormatDesc {
    pub id: &'static str,
    pub extensions: &'static [&'static str],
    /// MIME types recorded in `www/local-file.ts` `MIME_BY_EXT`, when present.
    pub mime_by_ext: &'static [(&'static str, &'static str)],
    /// Whether these extensions currently appear in the web open picker.
    pub web_open: bool,
    pub sniff: Option<fn(&[u8]) -> bool>,
    pub extract: Option<ExtractHow>,
    pub svg: Option<SvgHow>,
    pub preview: Option<PreviewHow>,
}

fn ext_matches(ext: Option<&str>, extensions: &[&str]) -> bool {
    ext.is_some_and(|e| extensions.iter().copied().any(|want| want == e))
}

impl FormatDesc {
    fn try_extract(&self, ext: Option<&str>, data: &[u8]) -> Result<Option<ExtractedMarkdown>, Error> {
        let Some(how) = self.extract else { return Ok(None) };
        match how {
            ExtractHow::ExtOrSniff(to_md) => {
                if ext_matches(ext, self.extensions) || self.sniff.is_some_and(|s| s(data)) {
                    Ok(Some(extracted(self.id, to_md(data)?)))
                } else {
                    Ok(None)
                }
            }
            ExtractHow::ExtOnly(to_md) => {
                if ext_matches(ext, self.extensions) {
                    Ok(Some(extracted(self.id, to_md(data)?)))
                } else {
                    Ok(None)
                }
            }
            ExtractHow::SniffOnly(to_md) => {
                if self.sniff.is_some_and(|s| s(data)) {
                    Ok(Some(extracted(self.id, to_md(data)?)))
                } else {
                    Ok(None)
                }
            }
            ExtractHow::Custom(func) => func(ext, data),
        }
    }

    fn try_export_svg(&self, ext: Option<&str>, data: &[u8]) -> Result<Option<String>, Error> {
        let Some(how) = self.svg else { return Ok(None) };
        match how {
            SvgHow::ExtOrSniff(to_svg) => {
                if ext_matches(ext, self.extensions) || self.sniff.is_some_and(|s| s(data)) {
                    to_svg(data).map(Some)
                } else {
                    Ok(None)
                }
            }
            SvgHow::ExtOnly(to_svg) => {
                if ext_matches(ext, self.extensions) {
                    to_svg(data).map(Some)
                } else {
                    Ok(None)
                }
            }
            SvgHow::SniffOnly(to_svg) => {
                if self.sniff.is_some_and(|s| s(data)) {
                    to_svg(data).map(Some)
                } else {
                    Ok(None)
                }
            }
            SvgHow::Custom(func) => func(ext, data),
        }
    }

    fn try_preview(&self, data: &[u8]) -> Result<Option<(String, Option<String>)>, Error> {
        let Some(how) = self.preview else { return Ok(None) };
        match how {
            PreviewHow::MarkdownOnly(sniff, to_md) => {
                if sniff(data) {
                    Ok(Some((to_md(data)?, None)))
                } else {
                    Ok(None)
                }
            }
            PreviewHow::MarkdownAndSvg(sniff, to_md, to_svg) => {
                if sniff(data) {
                    Ok(Some((to_md(data)?, to_svg(data).ok())))
                } else {
                    Ok(None)
                }
            }
            PreviewHow::Custom(func) => func(data),
        }
    }
}

fn extract_shp_zip(ext: Option<&str>, data: &[u8]) -> Result<Option<ExtractedMarkdown>, Error> {
    if ext == Some("zip") && crate::gis::is_shp_zip(data) {
        let markdown = crate::gis::to_markdown(data)?;
        Ok(Some(extracted("geo", markdown)))
    } else {
        Ok(None)
    }
}

fn preview_shp_zip(data: &[u8]) -> Result<Option<(String, Option<String>)>, Error> {
    if crate::gis::is_shp_zip(data) {
        crate::gis::preview_shp_zip(data).map(Some)
    } else {
        Ok(None)
    }
}

fn extract_hwp_bytes(data: &[u8]) -> Result<String, Error> {
    let opened = crate::hwp::open(data)?;
    crate::markdown::export_presentation_to_markdown(&opened.presentation)
}

fn extract_hwpx_bytes(data: &[u8]) -> Result<String, Error> {
    let opened = crate::hwpx::open(data)?;
    crate::markdown::export_presentation_to_markdown(&opened.presentation)
}

fn extract_wpd_bytes(data: &[u8]) -> Result<String, Error> {
    let opened = crate::wpd::open(data)?;
    crate::markdown::export_presentation_to_markdown(&opened.presentation)
}

fn extract_uot_bytes(data: &[u8]) -> Result<String, Error> {
    let opened = crate::uot::open(data)?;
    crate::markdown::export_presentation_to_markdown(&opened.presentation)
}

fn extract_markdown_file(ext: Option<&str>, data: &[u8]) -> Result<Option<ExtractedMarkdown>, Error> {
    if !ext_matches(ext, &["md", "markdown"]) {
        return Ok(None);
    }
    let markdown = std::str::from_utf8(data)
        .map_err(|_| Error::new("Markdown file is not valid UTF-8"))?
        .to_owned();
    Ok(Some(extracted("markdown", markdown)))
}

fn extract_geotiff(_ext: Option<&str>, data: &[u8]) -> Result<Option<ExtractedMarkdown>, Error> {
    let Some(markdown) = crate::production_image::geotiff::extract(data).map_err(Error::new)? else {
        return Ok(None);
    };
    Ok(Some(extracted("geotiff", markdown)))
}

fn extract_fgd(_ext: Option<&str>, data: &[u8]) -> Result<Option<ExtractedMarkdown>, Error> {
    if let Some(format) = crate::fgd::format_id(data) {
        Ok(Some(extracted(format, crate::fgd::to_markdown(data)?)))
    } else {
        Ok(None)
    }
}

fn export_landxml_svg(_ext: Option<&str>, data: &[u8]) -> Result<Option<String>, Error> {
    if crate::landxml::is_landxml(data) {
        crate::landxml::to_svg(data)
    } else {
        Ok(None)
    }
}

fn preview_landxml(data: &[u8]) -> Result<Option<(String, Option<String>)>, Error> {
    if crate::landxml::is_landxml(data) {
        crate::landxml::preview(data).map(Some)
    } else {
        Ok(None)
    }
}

fn export_point_cloud_svg(ext: Option<&str>, data: &[u8]) -> Result<Option<String>, Error> {
    if ext_matches(ext, &["las", "laz"]) || crate::point_cloud::is_point_cloud(data) {
        crate::point_cloud::to_svg(data)
    } else {
        Ok(None)
    }
}

fn preview_point_cloud(data: &[u8]) -> Result<Option<(String, Option<String>)>, Error> {
    if crate::point_cloud::is_point_cloud(data) {
        crate::point_cloud::preview(data).map(Some)
    } else {
        Ok(None)
    }
}

fn export_geopackage_svg(ext: Option<&str>, data: &[u8]) -> Result<Option<String>, Error> {
    if ext_matches(ext, &["gpkg"]) || crate::geopackage::is_geopackage(data) {
        crate::geopackage::to_svg(data)
    } else {
        Ok(None)
    }
}

fn preview_geopackage(data: &[u8]) -> Result<Option<(String, Option<String>)>, Error> {
    if crate::geopackage::is_geopackage(data) {
        crate::geopackage::preview(data).map(Some)
    } else {
        Ok(None)
    }
}

fn extract_oasys(ext: Option<&str>, data: &[u8]) -> Result<Option<ExtractedMarkdown>, Error> {
    if ext_matches(ext, &["oas", "oa2"])
        || (ext == Some("bin") && crate::oasys::has_online_signature(data))
    {
        let text = crate::oasys::read(data).map_err(|e| Error::new(format!("{e:?}")))?;
        let opened = crate::oasys::open(&text).map_err(Error::new)?;
        let markdown = crate::markdown::export_presentation_to_markdown(&opened.presentation)?;
        Ok(Some(extracted("oasys", markdown)))
    } else {
        Ok(None)
    }
}

fn extract_dicom(_ext: Option<&str>, data: &[u8]) -> Result<Option<ExtractedMarkdown>, Error> {
    if let Some(markdown) = crate::dicom::input_to_markdown(data)? {
        Ok(Some(extracted("dicom", markdown)))
    } else {
        Ok(None)
    }
}

fn extract_archive(ext: Option<&str>, data: &[u8]) -> Result<Option<ExtractedMarkdown>, Error> {
    if ext_matches(ext, &["lzh", "7z"]) || crate::archive::is_lzh(data) || crate::archive::is_7z(data) {
        Ok(Some(extracted("archive", crate::archive::to_markdown(data)?)))
    } else {
        Ok(None)
    }
}

fn preview_fgd(data: &[u8]) -> Result<Option<(String, Option<String>)>, Error> {
    if crate::fgd::is_gsi_vector(data) {
        crate::fgd::preview(data).map(Some)
    } else {
        Ok(None)
    }
}

fn preview_archive(data: &[u8]) -> Result<Option<(String, Option<String>)>, Error> {
    if crate::archive::is_lzh(data) || crate::archive::is_7z(data) {
        Ok(Some((crate::archive::to_markdown(data)?, None)))
    } else {
        Ok(None)
    }
}

fn export_techdoc_svg(ext: Option<&str>, data: &[u8]) -> Result<Option<String>, Error> {
    if ext_matches(ext, &["ttf", "otf"]) || crate::techdoc::is_sfnt_font(data) {
        crate::techdoc::to_svg(data).map(Some)
    } else {
        Ok(None)
    }
}

fn sniff_archive(data: &[u8]) -> bool {
    crate::archive::is_lzh(data) || crate::archive::is_7z(data)
}

const SHP_ZIP: FormatDesc = FormatDesc {
    id: "geo",
    extensions: &["zip"],
    mime_by_ext: &[],
    web_open: true,
    sniff: Some(crate::gis::is_shp_zip),
    extract: Some(ExtractHow::Custom(extract_shp_zip)),
    svg: Some(SvgHow::SniffOnly(crate::gis::to_svg)),
    preview: Some(PreviewHow::Custom(preview_shp_zip)),
};

const EPUB: FormatDesc = FormatDesc {
    id: "epub",
    extensions: &["epub"],
    mime_by_ext: &[("epub", "application/epub+zip")],
    web_open: true,
    sniff: Some(crate::epub::is_epub),
    extract: Some(ExtractHow::ExtOrSniff(crate::epub::to_markdown)),
    svg: None,
    preview: None,
};

const HWP: FormatDesc = FormatDesc {
    id: "hwp",
    extensions: &["hwp"],
    mime_by_ext: &[],
    web_open: true,
    sniff: None,
    extract: Some(ExtractHow::ExtOnly(extract_hwp_bytes)),
    svg: None,
    preview: None,
};

const HWPX: FormatDesc = FormatDesc {
    id: "hwpx",
    extensions: &["hwpx"],
    mime_by_ext: &[],
    web_open: true,
    sniff: None,
    extract: Some(ExtractHow::ExtOnly(extract_hwpx_bytes)),
    svg: None,
    preview: None,
};

const WPD: FormatDesc = FormatDesc {
    id: "wpd",
    extensions: &["wpd", "wp6"],
    mime_by_ext: &[],
    web_open: true,
    sniff: None,
    extract: Some(ExtractHow::ExtOnly(extract_wpd_bytes)),
    svg: None,
    preview: None,
};

const UOT: FormatDesc = FormatDesc {
    id: "uot",
    extensions: &["uot"],
    mime_by_ext: &[],
    web_open: true,
    sniff: Some(crate::uot::is_uot),
    extract: Some(ExtractHow::ExtOrSniff(extract_uot_bytes)),
    svg: None,
    preview: None,
};

const MARKDOWN: FormatDesc = FormatDesc {
    id: "markdown",
    extensions: &["md", "markdown"],
    mime_by_ext: &[("md", "text/markdown"), ("markdown", "text/markdown")],
    web_open: true,
    sniff: None,
    extract: Some(ExtractHow::Custom(extract_markdown_file)),
    svg: None,
    preview: None,
};

const GEOTIFF: FormatDesc = FormatDesc {
    id: "geotiff",
    extensions: &["tif", "tiff"],
    mime_by_ext: &[("tif", "image/tiff"), ("tiff", "image/tiff")],
    web_open: true,
    sniff: None,
    extract: Some(ExtractHow::Custom(extract_geotiff)),
    svg: None,
    preview: None,
};

const IFC: FormatDesc = FormatDesc {
    id: "ifc",
    extensions: &["ifc"],
    mime_by_ext: &[],
    web_open: true,
    sniff: Some(crate::ifc::is_ifc),
    extract: Some(ExtractHow::ExtOrSniff(crate::ifc::to_markdown)),
    svg: Some(SvgHow::ExtOrSniff(crate::ifc::to_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(crate::ifc::is_ifc, crate::ifc::to_markdown, crate::ifc::to_svg)),
};

const GSI_DEM: FormatDesc = FormatDesc {
    id: "gsi-dem",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::gsi_dem::is_dem),
    extract: Some(ExtractHow::SniffOnly(crate::gsi_dem::to_markdown)),
    svg: Some(SvgHow::SniffOnly(crate::gsi_dem::to_svg)),
    preview: None,
};

const LANDXML: FormatDesc = FormatDesc {
    id: "landxml",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::landxml::is_landxml),
    extract: Some(ExtractHow::SniffOnly(crate::landxml::to_markdown)),
    svg: Some(SvgHow::Custom(export_landxml_svg)),
    preview: Some(PreviewHow::Custom(preview_landxml)),
};

const FGD: FormatDesc = FormatDesc {
    id: "fgd-gml",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::fgd::is_gsi_vector),
    extract: Some(ExtractHow::Custom(extract_fgd)),
    svg: Some(SvgHow::SniffOnly(crate::fgd::to_svg)),
    preview: Some(PreviewHow::Custom(preview_fgd)),
};

const KSJ_GEOJSON_ZIP: FormatDesc = FormatDesc {
    id: "ksj-geojson-zip",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::mlit_gis::is_geojson_zip),
    extract: Some(ExtractHow::SniffOnly(crate::mlit_gis::geojson_zip_markdown)),
    svg: Some(SvgHow::SniffOnly(crate::mlit_gis::geojson_zip_svg)),
    preview: Some(PreviewHow::Custom(crate::mlit_gis::geojson_zip_preview)),
};

const KSJ_JPGIS: FormatDesc = FormatDesc {
    id: "ksj-jpgis",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::mlit_gis::jpgis::is_jpgis),
    extract: Some(ExtractHow::SniffOnly(crate::mlit_gis::jpgis::to_markdown)),
    svg: Some(SvgHow::SniffOnly(crate::mlit_gis::jpgis::to_svg)),
    preview: Some(PreviewHow::Custom(crate::mlit_gis::jpgis::preview)),
};

const CITYGML: FormatDesc = FormatDesc {
    id: "citygml",
    extensions: &["gml", "citygml"],
    mime_by_ext: &[],
    web_open: true,
    sniff: Some(crate::citygml::is_citygml),
    extract: Some(ExtractHow::ExtOrSniff(crate::citygml::to_markdown)),
    svg: Some(SvgHow::ExtOrSniff(crate::citygml::to_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(
        crate::citygml::is_citygml,
        crate::citygml::to_markdown,
        crate::citygml::to_svg,
    )),
};

const PLATEAU_ZIP: FormatDesc = FormatDesc {
    id: "plateau-zip",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::citygml::plateau::is_package),
    extract: Some(ExtractHow::SniffOnly(crate::citygml::plateau::catalog)),
    svg: None,
    preview: Some(PreviewHow::MarkdownOnly(crate::citygml::plateau::is_package, crate::citygml::plateau::catalog)),
};

const MOJ_MAP: FormatDesc = FormatDesc {
    id: "moj-map",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::moj_map::is_moj_map),
    extract: Some(ExtractHow::SniffOnly(crate::moj_map::to_markdown)),
    svg: Some(SvgHow::SniffOnly(crate::moj_map::to_svg)),
    preview: Some(PreviewHow::Custom(|data| {
        if crate::moj_map::is_moj_map(data) {
            crate::moj_map::preview(data).map(Some)
        } else {
            Ok(None)
        }
    })),
};

const SIMA: FormatDesc = FormatDesc {
    id: "sima",
    extensions: &["sim"],
    mime_by_ext: &[],
    web_open: true,
    sniff: Some(crate::sima::is_sima),
    extract: Some(ExtractHow::ExtOrSniff(crate::sima::to_markdown)),
    svg: Some(SvgHow::ExtOrSniff(crate::sima::to_svg)),
    preview: Some(PreviewHow::Custom(|data| {
        if crate::sima::is_sima(data) {
            crate::sima::preview(data).map(Some)
        } else {
            Ok(None)
        }
    })),
};

const CLOUD_GIS: FormatDesc = FormatDesc {
    id: "cloud-gis",
    extensions: &["fgb", "pmtiles"],
    mime_by_ext: &[],
    web_open: true,
    sniff: Some(crate::cloud_gis::is_cloud_gis),
    extract: Some(ExtractHow::ExtOrSniff(crate::cloud_gis::to_markdown)),
    svg: Some(SvgHow::ExtOrSniff(crate::cloud_gis::to_svg)),
    preview: Some(PreviewHow::Custom(|data| {
        if crate::cloud_gis::is_cloud_gis(data) {
            crate::cloud_gis::preview(data).map(Some)
        } else {
            Ok(None)
        }
    })),
};

const JMA_COMMONS: FormatDesc = FormatDesc {
    id: "jma-commons",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::jma_commons::is_jma_or_commons),
    extract: Some(ExtractHow::SniffOnly(crate::jma_commons::to_markdown)),
    svg: None,
    preview: Some(PreviewHow::MarkdownOnly(crate::jma_commons::is_jma_or_commons, crate::jma_commons::to_markdown)),
};

const TRANSIT_EXT: FormatDesc = FormatDesc {
    id: "transit-ext",
    extensions: &["pb"],
    mime_by_ext: &[],
    web_open: true,
    sniff: Some(crate::transit_ext::is_transit_ext),
    extract: Some(ExtractHow::ExtOrSniff(crate::transit_ext::to_markdown)),
    svg: None,
    preview: Some(PreviewHow::MarkdownOnly(crate::transit_ext::is_transit_ext, crate::transit_ext::to_markdown)),
};

const IDML: FormatDesc = FormatDesc {
    id: "idml",
    extensions: &["idml"],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::idml::is_idml),
    extract: Some(ExtractHow::ExtOrSniff(crate::idml::to_markdown)),
    svg: Some(SvgHow::ExtOrSniff(crate::idml::to_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(crate::idml::is_idml, crate::idml::to_markdown, crate::idml::to_svg)),
};

const ETAX: FormatDesc = FormatDesc {
    id: "etax",
    extensions: &["etax", "xtx"],
    mime_by_ext: &[
        ("etax", "application/xml; charset=utf-8"),
        ("xtx", "application/xml; charset=utf-8"),
    ],
    web_open: true,
    sniff: Some(crate::etax::is_etax),
    extract: Some(ExtractHow::ExtOrSniff(crate::etax::to_markdown)),
    svg: Some(SvgHow::ExtOrSniff(crate::etax::to_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(
        crate::etax::is_etax,
        crate::etax::to_markdown,
        crate::etax::to_svg,
    )),
};

const EGOV_ZIP: FormatDesc = FormatDesc {
    id: "egov-zip",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::egov::is_egov_zip),
    extract: Some(ExtractHow::SniffOnly(crate::egov::to_markdown)),
    svg: Some(SvgHow::SniffOnly(crate::egov::to_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(
        crate::egov::is_egov_zip,
        crate::egov::to_markdown,
        crate::egov::to_svg,
    )),
};

const OFFICIAL_XML_ZIP: FormatDesc = FormatDesc {
    id: "official-xml-zip",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::egov::is_official_xml_package_zip),
    extract: Some(ExtractHow::SniffOnly(crate::egov::to_markdown)),
    svg: Some(SvgHow::SniffOnly(crate::egov::to_svg)),
    preview: Some(PreviewHow::Custom(
        crate::egov::preview_official_xml_package_zip,
    )),
};

const EGOV_XML: FormatDesc = FormatDesc {
    id: "egov-xml",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::egov::is_egov_xml),
    extract: Some(ExtractHow::SniffOnly(crate::egov::to_markdown)),
    svg: Some(SvgHow::SniffOnly(crate::egov::to_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(
        crate::egov::is_egov_xml,
        crate::egov::to_markdown,
        crate::egov::to_svg,
    )),
};

const MYNA_ZIP: FormatDesc = FormatDesc {
    id: "myna-zip",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::myna_xml::is_myna_zip),
    extract: Some(ExtractHow::SniffOnly(crate::myna_xml::to_markdown)),
    svg: Some(SvgHow::SniffOnly(crate::myna_xml::to_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(
        crate::myna_xml::is_myna_zip,
        crate::myna_xml::to_markdown,
        crate::myna_xml::to_svg,
    )),
};

const MYNA_XML: FormatDesc = FormatDesc {
    id: "myna-xml",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::myna_xml::is_myna_xml),
    extract: Some(ExtractHow::SniffOnly(crate::myna_xml::to_markdown)),
    svg: Some(SvgHow::SniffOnly(crate::myna_xml::to_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(
        crate::myna_xml::is_myna_xml,
        crate::myna_xml::to_markdown,
        crate::myna_xml::to_svg,
    )),
};

const JPO_XML: FormatDesc = FormatDesc {
    id: "jpo-xml",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::jpo_xml::is_jpo_xml),
    extract: Some(ExtractHow::SniffOnly(crate::jpo_xml::to_markdown)),
    svg: Some(SvgHow::SniffOnly(crate::jpo_xml::to_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(
        crate::jpo_xml::is_jpo_xml,
        crate::jpo_xml::to_markdown,
        crate::jpo_xml::to_svg,
    )),
};

const MS_PROJECT: FormatDesc = FormatDesc {
    id: "msproject",
    extensions: &["mpp", "mpx", "mspdi"],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::ms_project::is_ms_project),
    extract: Some(ExtractHow::ExtOrSniff(crate::ms_project::to_markdown)),
    svg: Some(SvgHow::ExtOrSniff(crate::ms_project::to_svg)),
    preview: Some(PreviewHow::Custom(crate::ms_project::preview)),
};

const INFOPATH: FormatDesc = FormatDesc {
    id: "infopath",
    extensions: &["xsn"],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::infopath::is_infopath),
    extract: Some(ExtractHow::ExtOrSniff(crate::infopath::to_markdown)),
    svg: Some(SvgHow::ExtOrSniff(crate::infopath::to_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(
        crate::infopath::is_infopath,
        crate::infopath::to_markdown,
        crate::infopath::to_svg,
    )),
};

const PUBLISHER: FormatDesc = FormatDesc {
    id: "publisher",
    extensions: &["pub"],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::publisher::is_publisher),
    extract: Some(ExtractHow::ExtOrSniff(crate::publisher::to_markdown)),
    svg: Some(SvgHow::ExtOrSniff(crate::publisher::to_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(
        crate::publisher::is_publisher,
        crate::publisher::to_markdown,
        crate::publisher::to_svg,
    )),
};

const CAD: FormatDesc = FormatDesc {
    id: "cad",
    extensions: &["dxf", "sfc", "p21", "jww", "p2z", "sfz"],
    mime_by_ext: &[],
    web_open: true,
    sniff: Some(crate::cad::is_cad),
    extract: Some(ExtractHow::ExtOnly(crate::cad::to_markdown)),
    svg: Some(SvgHow::ExtOnly(crate::cad::to_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(crate::cad::is_cad, crate::cad::to_markdown, crate::cad::to_svg)),
};

const GIS: FormatDesc = FormatDesc {
    id: "geo",
    extensions: &["geojson", "shp", "dbf", "kml", "kmz", "gpx"],
    mime_by_ext: &[],
    web_open: true,
    sniff: Some(crate::gis::is_gis),
    extract: Some(ExtractHow::ExtOrSniff(crate::gis::to_markdown)),
    svg: Some(SvgHow::ExtOrSniff(crate::gis::to_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(crate::gis::is_gis, crate::gis::to_markdown, crate::gis::to_svg)),
};

const VSD: FormatDesc = FormatDesc {
    id: "vsd",
    extensions: &["vsd"],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::vsd::is_vsd),
    extract: Some(ExtractHow::ExtOrSniff(crate::vsd::to_markdown)),
    svg: Some(SvgHow::ExtOrSniff(crate::vsd::to_svg)),
    preview: None,
};

const ONENOTE: FormatDesc = FormatDesc {
    id: "onenote",
    extensions: &["one", "onepkg", "onetoc2"],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::onenote::is_onenote),
    extract: Some(ExtractHow::ExtOrSniff(crate::onenote::to_markdown)),
    svg: Some(SvgHow::ExtOrSniff(crate::onenote::to_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(
        crate::onenote::is_onenote,
        crate::onenote::to_markdown,
        crate::onenote::to_svg,
    )),
};

const IWORK: FormatDesc = FormatDesc {
    id: "iwork",
    extensions: &["pages", "numbers", "key"],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::iwork::is_iwork),
    extract: Some(ExtractHow::ExtOrSniff(crate::iwork::to_markdown)),
    svg: None,
    preview: None,
};

const MODEL3D: FormatDesc = FormatDesc {
    id: "model3d",
    extensions: &["stl", "obj", "glb"],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::model3d::is_model3d),
    extract: Some(ExtractHow::ExtOrSniff(crate::model3d::to_markdown)),
    svg: Some(SvgHow::ExtOrSniff(crate::model3d::to_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(
        crate::model3d::is_model3d,
        crate::model3d::to_markdown,
        crate::model3d::to_svg,
    )),
};

const PIM: FormatDesc = FormatDesc {
    id: "pim",
    extensions: &["ics", "vcf", "p7s"],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::pim::is_pim_or_sig),
    extract: Some(ExtractHow::ExtOrSniff(crate::pim::to_markdown)),
    svg: Some(SvgHow::ExtOrSniff(crate::pim::to_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(
        crate::pim::is_pim_or_sig,
        crate::pim::to_markdown,
        crate::pim::to_svg,
    )),
};

const DIAGRAM: FormatDesc = FormatDesc {
    id: "diagram",
    extensions: &["drawio", "dio", "dot"],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::diagram::is_diagram),
    extract: Some(ExtractHow::ExtOrSniff(crate::diagram::to_markdown)),
    svg: Some(SvgHow::ExtOrSniff(crate::diagram::to_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(
        crate::diagram::is_diagram,
        crate::diagram::to_markdown,
        crate::diagram::to_svg,
    )),
};

const BPMN: FormatDesc = FormatDesc {
    id: "bpmn",
    extensions: &["bpmn"],
    mime_by_ext: &[("bpmn", "application/xml")],
    web_open: true,
    sniff: Some(crate::bpmn::is_bpmn),
    extract: Some(ExtractHow::ExtOrSniff(crate::bpmn::to_markdown)),
    svg: Some(SvgHow::ExtOrSniff(crate::bpmn::to_svg)),
    preview: Some(PreviewHow::MarkdownOnly(crate::bpmn::is_bpmn, crate::bpmn::to_markdown)),
};

const XBRL: FormatDesc = FormatDesc {
    id: "xbrl",
    extensions: &["xbrl"],
    mime_by_ext: &[("xbrl", "application/xbrl+xml")],
    web_open: true,
    sniff: Some(crate::xbrl::is_xbrl),
    extract: Some(ExtractHow::ExtOrSniff(crate::xbrl::to_markdown)),
    svg: Some(SvgHow::ExtOrSniff(crate::xbrl::to_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(crate::xbrl::is_xbrl, crate::xbrl::to_markdown, crate::xbrl::to_svg)),
};

const IXBRL: FormatDesc = FormatDesc {
    id: "ixbrl",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::xbrl::is_inline_xbrl),
    extract: Some(ExtractHow::SniffOnly(crate::xbrl::inline_or_tdnet_to_markdown)),
    svg: None,
    preview: Some(PreviewHow::MarkdownOnly(crate::xbrl::is_inline_xbrl, crate::xbrl::inline_or_tdnet_to_markdown)),
};

const TDNET_ZIP: FormatDesc = FormatDesc {
    id: "tdnet-zip",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::xbrl::is_tdnet_zip),
    extract: Some(ExtractHow::SniffOnly(crate::xbrl::inline_or_tdnet_to_markdown)),
    svg: None,
    preview: Some(PreviewHow::MarkdownOnly(crate::xbrl::is_tdnet_zip, crate::xbrl::inline_or_tdnet_to_markdown)),
};

const JP_PINT_XML: FormatDesc = FormatDesc {
    id: "jp-pint",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::jp_pint::is_ubl_invoice),
    extract: Some(ExtractHow::SniffOnly(crate::jp_pint::to_markdown)),
    svg: None,
    preview: Some(PreviewHow::MarkdownOnly(crate::jp_pint::is_ubl_invoice, crate::jp_pint::to_markdown)),
};

const SDMX: FormatDesc = FormatDesc {
    id: "sdmx",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::sdmx::is_sdmx_or_estat),
    extract: Some(ExtractHow::SniffOnly(crate::sdmx::to_markdown)),
    svg: None,
    preview: Some(PreviewHow::MarkdownOnly(crate::sdmx::is_sdmx_or_estat, crate::sdmx::to_markdown)),
};

const ISO20022: FormatDesc = FormatDesc {
    id: "iso20022",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::iso20022::is_iso20022_xml),
    extract: Some(ExtractHow::SniffOnly(crate::iso20022::to_markdown)),
    svg: None,
    preview: Some(PreviewHow::MarkdownOnly(crate::iso20022::is_iso20022_xml, crate::iso20022::to_markdown)),
};

const XBRL_OIM: FormatDesc = FormatDesc {
    id: "xbrl-oim",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::xbrl_oim::is_xbrl_oim),
    extract: Some(ExtractHow::SniffOnly(crate::xbrl_oim::to_markdown)),
    svg: None,
    preview: Some(PreviewHow::MarkdownOnly(crate::xbrl_oim::is_xbrl_oim, crate::xbrl_oim::to_markdown)),
};

const XVCD: FormatDesc = FormatDesc {
    id: "xvcd",
    extensions: &["xvcd"],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::xvcd::is_xvcd),
    extract: Some(ExtractHow::ExtOrSniff(crate::xvcd::to_markdown)),
    svg: Some(SvgHow::ExtOrSniff(crate::xvcd::to_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(
        crate::xvcd::is_xvcd,
        crate::xvcd::to_markdown,
        crate::xvcd::to_svg,
    )),
};

const OPEN_DATA: FormatDesc = FormatDesc {
    id: "open-data",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::open_data::is_open_data),
    extract: Some(ExtractHow::SniffOnly(crate::open_data::to_markdown)),
    svg: None,
    preview: Some(PreviewHow::MarkdownOnly(crate::open_data::is_open_data, crate::open_data::to_markdown)),
};

const SCHOLARLY_XML: FormatDesc = FormatDesc {
    id: "scholarly-xml",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::scholarly_xml::is_scholarly_xml),
    extract: Some(ExtractHow::SniffOnly(crate::scholarly_xml::to_markdown)),
    svg: None,
    preview: Some(PreviewHow::MarkdownOnly(crate::scholarly_xml::is_scholarly_xml, crate::scholarly_xml::to_markdown)),
};

const TECHDOC: FormatDesc = FormatDesc {
    id: "techdoc",
    extensions: &["tex", "adoc", "rst", "ttf", "otf"],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::techdoc::is_techdoc_or_font),
    extract: Some(ExtractHow::ExtOrSniff(crate::techdoc::to_markdown)),
    svg: Some(SvgHow::Custom(export_techdoc_svg)),
    preview: Some(PreviewHow::MarkdownAndSvg(
        crate::techdoc::is_techdoc_or_font,
        crate::techdoc::to_markdown,
        crate::techdoc::to_svg,
    )),
};

const ARCHIVE: FormatDesc = FormatDesc {
    id: "archive",
    extensions: &["lzh", "7z"],
    mime_by_ext: &[],
    web_open: true,
    sniff: Some(sniff_archive),
    extract: Some(ExtractHow::Custom(extract_archive)),
    svg: None,
    preview: Some(PreviewHow::Custom(preview_archive)),
};

const EMAIL: FormatDesc = FormatDesc {
    id: "email",
    extensions: &["msg", "mbox", "dat"],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::email::is_legacy_email),
    extract: Some(ExtractHow::ExtOrSniff(crate::email::to_markdown)),
    svg: None,
    preview: Some(PreviewHow::MarkdownOnly(crate::email::is_legacy_email, crate::email::to_markdown)),
};

const CALS_XML: FormatDesc = FormatDesc {
    id: "cals-xml",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::cals_xml::is_cals_xml),
    extract: Some(ExtractHow::SniffOnly(crate::cals_xml::to_markdown)),
    svg: None,
    preview: Some(PreviewHow::MarkdownOnly(crate::cals_xml::is_cals_xml, crate::cals_xml::to_markdown)),
};

const GTFS: FormatDesc = FormatDesc {
    id: "gtfs",
    extensions: &[],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::gtfs::is_gtfs),
    extract: Some(ExtractHow::SniffOnly(crate::gtfs::to_markdown)),
    svg: None,
    preview: Some(PreviewHow::MarkdownOnly(crate::gtfs::is_gtfs, crate::gtfs::to_markdown)),
};

const ACCESS: FormatDesc = FormatDesc {
    id: "access",
    extensions: &["mdb", "accdb", "mde", "accde"],
    mime_by_ext: &[],
    web_open: true,
    sniff: Some(crate::access::is_access),
    extract: Some(ExtractHow::SniffOnly(crate::access::to_markdown)),
    svg: None,
    preview: Some(PreviewHow::MarkdownOnly(crate::access::is_access, crate::access::to_markdown)),
};

const LEGACY_DB: FormatDesc = FormatDesc {
    id: "legacy-db",
    extensions: &["bson", "edb", "pst", "ost"],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::legacy_db::is_legacy_db),
    extract: Some(ExtractHow::SniffOnly(crate::legacy_db::to_markdown)),
    svg: None,
    preview: Some(PreviewHow::MarkdownOnly(crate::legacy_db::is_legacy_db, crate::legacy_db::to_markdown)),
};

fn export_just_legacy_svg(_ext: Option<&str>, data: &[u8]) -> Result<Option<String>, Error> {
    if crate::just_legacy::is_hanako(data) {
        crate::just_legacy::to_svg(data).map(Some)
    } else {
        Ok(None)
    }
}

const JUST_LEGACY: FormatDesc = FormatDesc {
    id: "just-legacy",
    extensions: &["jsd", "jst", "jhd", "jhb"],
    mime_by_ext: &[],
    web_open: false,
    sniff: Some(crate::just_legacy::is_just_legacy),
    extract: Some(ExtractHow::SniffOnly(crate::just_legacy::to_markdown)),
    svg: Some(SvgHow::Custom(export_just_legacy_svg)),
    preview: None,
};

const OASYS: FormatDesc = FormatDesc {
    id: "oasys",
    extensions: &["oas", "oa2"],
    mime_by_ext: &[
        ("oas", "application/vnd.fujitsu.oasys"),
        ("oa2", "application/vnd.fujitsu.oasys2"),
    ],
    web_open: true,
    sniff: None,
    extract: Some(ExtractHow::Custom(extract_oasys)),
    svg: None,
    preview: None,
};

const DICOM: FormatDesc = FormatDesc {
    id: "dicom",
    extensions: &["dcm", "dicom"],
    mime_by_ext: &[],
    web_open: false,
    sniff: None,
    extract: Some(ExtractHow::Custom(extract_dicom)),
    svg: None,
    preview: None,
};

const POINT_CLOUD: FormatDesc = FormatDesc {
    id: "point-cloud",
    extensions: &["las", "laz"],
    mime_by_ext: &[],
    web_open: true,
    sniff: Some(crate::point_cloud::is_point_cloud),
    extract: Some(ExtractHow::ExtOrSniff(crate::point_cloud::to_markdown)),
    svg: Some(SvgHow::Custom(export_point_cloud_svg)),
    preview: Some(PreviewHow::Custom(preview_point_cloud)),
};

const GEOPACKAGE: FormatDesc = FormatDesc {
    id: "geopackage",
    extensions: &["gpkg"],
    mime_by_ext: &[("gpkg", "application/geopackage+sqlite3")],
    web_open: true,
    sniff: Some(crate::geopackage::is_geopackage),
    extract: Some(ExtractHow::ExtOrSniff(crate::geopackage::to_markdown)),
    svg: Some(SvgHow::Custom(export_geopackage_svg)),
    preview: Some(PreviewHow::Custom(preview_geopackage)),
};

const HDF5: FormatDesc = FormatDesc {
    id: "hdf5",
    extensions: &["h5", "hdf5", "he5"],
    mime_by_ext: &[
        ("h5", "application/x-hdf"),
        ("hdf5", "application/x-hdf"),
        ("he5", "application/x-hdf"),
    ],
    web_open: true,
    sniff: Some(crate::hdf5::is_hdf5),
    extract: Some(ExtractHow::ExtOrSniff(crate::hdf5::to_markdown)),
    svg: None,
    preview: Some(PreviewHow::MarkdownOnly(crate::hdf5::is_hdf5, crate::hdf5::to_markdown)),
};

const PKI: FormatDesc = FormatDesc {
    id: "pki",
    extensions: crate::pki::EXTENSIONS,
    mime_by_ext: &[],
    web_open: true,
    sniff: None,
    extract: None,
    svg: None,
    preview: None,
};

/// Extract walk order: the historical `extract_to_markdown` chain after the JTD guard.
pub static EXTRACT_ORDER: &[&FormatDesc] = &[
    &SHP_ZIP, &KSJ_GEOJSON_ZIP, &EGOV_ZIP, &MYNA_ZIP, &TDNET_ZIP, &XBRL_OIM, &MOJ_MAP, &EPUB, &HWP, &HWPX, &WPD, &UOT, &MARKDOWN, &GEOTIFF, &IFC, &GSI_DEM, &POINT_CLOUD, &LANDXML,
    &FGD, &KSJ_JPGIS, &CITYGML, &PLATEAU_ZIP, &SIMA, &CLOUD_GIS, &JMA_COMMONS, &TRANSIT_EXT, &IDML, &ETAX, &EGOV_XML, &MYNA_XML, &JPO_XML, &JP_PINT_XML, &ISO20022, &SDMX, &OPEN_DATA, &SCHOLARLY_XML, &IXBRL, &MS_PROJECT, &INFOPATH, &XVCD, &PUBLISHER, &GEOPACKAGE, &HDF5, &CAD, &GIS, &VSD, &ONENOTE,
    &IWORK, &MODEL3D, &PIM, &BPMN, &DIAGRAM, &XBRL, &TECHDOC, &CALS_XML, &GTFS, &JUST_LEGACY, &ACCESS, &LEGACY_DB, &OASYS, &DICOM, &ARCHIVE, &EMAIL, &OFFICIAL_XML_ZIP,
];

/// SVG walk order: the historical `export_svg` chain.
pub static SVG_ORDER: &[&FormatDesc] = &[
    &SHP_ZIP, &KSJ_GEOJSON_ZIP, &MOJ_MAP, &SIMA, &CLOUD_GIS, &IFC, &GSI_DEM, &POINT_CLOUD, &LANDXML, &FGD, &KSJ_JPGIS, &CITYGML, &IDML, &MS_PROJECT, &INFOPATH, &PUBLISHER, &GEOPACKAGE, &CAD,
    &GIS, &VSD, &ONENOTE, &MODEL3D, &PIM, &BPMN, &DIAGRAM, &XBRL, &TECHDOC, &JUST_LEGACY,
];

/// Preview-cluster walk order in `save/mod.rs` (email … archive). Earlier
/// dedicated `open()` arms (EPUB, UOT, iWork, Publisher, MS Project, Visio, …)
/// are left in place so this does not rewrite that chain.
pub static PREVIEW_ORDER: &[&FormatDesc] = &[
    &EMAIL, &ETAX, &EGOV_ZIP, &EGOV_XML, &MYNA_ZIP, &MYNA_XML, &JPO_XML, &JP_PINT_XML, &ISO20022, &SDMX, &XBRL_OIM, &OPEN_DATA, &SCHOLARLY_XML, &IXBRL, &TDNET_ZIP, &MOJ_MAP, &SIMA, &CLOUD_GIS, &JMA_COMMONS, &TRANSIT_EXT, &POINT_CLOUD, &LANDXML, &FGD, &KSJ_JPGIS, &CITYGML, &PLATEAU_ZIP, &IFC, &IDML, &MS_PROJECT, &INFOPATH, &XVCD, &ONENOTE,
    &MODEL3D, &BPMN, &DIAGRAM, &XBRL, &TECHDOC, &PIM, &PUBLISHER, &CALS_XML, &GEOPACKAGE, &HDF5, &CAD, &SHP_ZIP, &KSJ_GEOJSON_ZIP, &GIS,
    &GTFS, &ACCESS, &LEGACY_DB, &ARCHIVE, &OFFICIAL_XML_ZIP,
];

/// All descriptors, including picker-only entries such as OASYS.
pub static FORMATS: &[&FormatDesc] = &[
    &SHP_ZIP, &KSJ_GEOJSON_ZIP, &EGOV_ZIP, &MYNA_ZIP, &TDNET_ZIP, &XBRL_OIM, &MOJ_MAP, &EPUB, &HWP, &HWPX, &WPD, &UOT, &MARKDOWN, &GEOTIFF, &IFC, &GSI_DEM, &POINT_CLOUD, &LANDXML,
    &FGD, &KSJ_JPGIS, &CITYGML, &PLATEAU_ZIP, &SIMA, &CLOUD_GIS, &JMA_COMMONS, &TRANSIT_EXT, &IDML, &ETAX, &EGOV_XML, &MYNA_XML, &JPO_XML, &JP_PINT_XML, &ISO20022, &SDMX, &OPEN_DATA, &SCHOLARLY_XML, &IXBRL, &MS_PROJECT, &INFOPATH, &XVCD, &PUBLISHER, &GEOPACKAGE, &HDF5, &CAD, &GIS, &VSD, &ONENOTE,
    &IWORK, &MODEL3D, &PIM, &BPMN, &DIAGRAM, &XBRL, &TECHDOC, &ARCHIVE, &EMAIL, &CALS_XML, &GTFS, &JUST_LEGACY,
    &ACCESS, &LEGACY_DB, &OASYS, &DICOM, &PKI, &OFFICIAL_XML_ZIP,
];

/// Allow-list used by the doc-service extract tools, in the order shown in
/// `unsupported_format` error messages. Extensions from new registry rows that
/// are not already listed are appended.
const TOOL_EXTRACTABLE_EXTENSIONS: &[&str] = &[
    "pdf", "jtd", "jtt", "jttc", "oas", "oa2", "hwp", "hwpx", "wpd", "wp6", "uot", "epub",
    "odt", "ott", "ods", "ots", "odp", "otp", "docx", "docm", "dotx", "dotm", "doc", "dot",
    "xlsx", "xlsm", "xlsb", "xls", "xltx", "xltm", "xlk", "csv", "tsv", "tab",
    "pptx", "pptm", "ppsx", "ppsm", "potx", "potm", "ppt", "pps", "pot", "md", "markdown",
    "dcm", "dicom", "json", "ifc", "gml", "citygml", "idml", "etax", "xtx",
    "mpp", "mpx", "mspdi", "xsn", "xml", "dxf", "sfc", "p21", "jww",
    "las", "laz", "gpkg", "h5", "hdf5", "he5", "geojson", "shp", "dbf", "zip", "pub", "kml", "kmz", "gpx", "vsd",
    "one", "onepkg", "onetoc2", "pages", "numbers", "key", "stl", "obj", "glb",
    "ics", "vcf", "p7s", "lzh", "7z", "eml", "msg", "mbox", "dat",
    "drawio", "dio", "xbrl", "tex", "adoc", "rst", "ttf", "otf", "tif", "tiff",
    "jsd", "jst", "jhd", "jhb", "mdb", "accdb", "mde", "accde", "bson", "edb", "pst", "ost",
    "sim", "fgb", "pmtiles", "pb", "xvcd",
];

/// Extensions accepted by `app_get_document_markdown` and `app_get_document_structure`.
pub fn extractable_extensions() -> &'static [&'static str] {
    static LIST: OnceLock<Vec<&'static str>> = OnceLock::new();
    LIST.get_or_init(|| {
        let mut list = TOOL_EXTRACTABLE_EXTENSIONS.to_vec();
        for fmt in EXTRACT_ORDER {
            for ext in fmt.extensions {
                if !list.iter().any(|e| *e == *ext) {
                    list.push(*ext);
                }
            }
        }
        list
    })
    .as_slice()
}

/// Recognize the named ZIP distributions supported by both extract tools.
pub fn is_extractable_zip(data: &[u8]) -> bool {
    data.starts_with(b"PK\x03\x04")
        && (crate::gis::is_shp_zip(data)
            || crate::gsi_dem::is_dem(data)
            || crate::fgd::is_gsi_vector(data)
            || crate::gtfs::is_gtfs(data)
            || crate::mlit_gis::jpgis::is_jpgis(data)
            || crate::mlit_gis::is_geojson_zip(data)
            || crate::citygml::plateau::is_package(data)
            || crate::egov::is_egov_zip(data)
            || crate::myna_xml::is_myna_zip(data)
            || crate::xbrl::is_tdnet_zip(data)
            || crate::xbrl_oim::is_xbrl_oim_zip(data)
            || crate::moj_map::is_moj_map_zip(data)
            || crate::egov::is_official_xml_package_zip(data))
}

/// Walk [`EXTRACT_ORDER`] and return the first match.
pub fn extract_registered(
    ext: Option<&str>,
    data: &[u8],
) -> Result<Option<ExtractedMarkdown>, Error> {
    for fmt in EXTRACT_ORDER {
        if let Some(extracted) = fmt.try_extract(ext, data)? {
            return Ok(Some(extracted));
        }
    }
    Ok(None)
}

/// Walk [`SVG_ORDER`] and return the first match.
pub fn export_svg(ext: Option<&str>, data: &[u8]) -> Result<Option<String>, Error> {
    for fmt in SVG_ORDER {
        if let Some(svg) = fmt.try_export_svg(ext, data)? {
            return Ok(Some(svg));
        }
    }
    Ok(None)
}

/// XML document and schema extensions shared by the GUI opener and code-tree inspector.
pub const XML_DOCUMENT_EXTENSIONS: &[&str] = &[
    "xml", "bpmn", "xbrl", "mspdi", "etax", "xtx", "gml", "citygml", "kml", "gpx",
];

/// Whether `ext` names an XML-family document handled by the XML preview/code-tree pipeline.
pub fn is_xml_document_extension(ext: &str) -> bool {
    XML_DOCUMENT_EXTENSIONS
        .iter()
        .any(|candidate| ext.eq_ignore_ascii_case(candidate))
}

/// How opening a format behaves in interactive GUI editors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenBehavior {
    /// Editable native Office, Markdown, ODF, delimited text, or converted editable document/workbook.
    EditableNative,
    /// Standalone production/medical raster image opened as an editable confirmation `.docx`.
    ConfirmationDocument,
    /// Read-only preview document (structured preview, GIS/CAD/HDF5/GeoPackage/XML report, PKI).
    ReadOnlyPreview,
    /// Read-only fixed-layout viewer (PDF, OFD, XPS, DocuWorks, Ichitaro).
    FixedLayoutViewer,
}

/// Shared capability matrix entry across Desktop, Web, CLI, and MCP.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatCapabilities {
    pub desktop_open: bool,
    pub web_open: bool,
    pub open_behavior: OpenBehavior,
    pub extract_markdown: bool,
    pub export_svg: bool,
}

/// Compute unified open/extract/SVG capabilities for `extension` from the crate's single sources of truth.
pub fn capabilities_for_extension(extension: &str) -> Option<FormatCapabilities> {
    let e = extension.trim().trim_start_matches('.').to_ascii_lowercase();
    if e.is_empty() {
        return None;
    }
    let in_kind = crate::Kind::from_extension(&e);
    let is_prod_img = crate::production_image::supports_extension(&e);
    let is_structured = crate::structured_preview::supports_extension(&e);
    let in_registry = FORMATS
        .iter()
        .find(|fmt| fmt.extensions.iter().any(|cand| cand.eq_ignore_ascii_case(&e)))
        .copied();
    if in_kind.is_none() && !is_prod_img && !is_structured && in_registry.is_none() {
        return None;
    }

    let desktop_open = crate::Kind::OPENABLE_EXTENSIONS
        .iter()
        .any(|cand| cand.eq_ignore_ascii_case(&e))
        || crate::production_image::DIALOG_ONLY_EXTENSIONS
            .iter()
            .any(|cand| cand.eq_ignore_ascii_case(&e))
        || is_structured
        || in_registry.is_some();

    let is_web_editable_or_viewer = matches!(
        e.as_str(),
        "docx"
            | "docm"
            | "dotx"
            | "dotm"
            | "doc"
            | "dot"
            | "xlsx"
            | "xlsm"
            | "xlsb"
            | "xls"
            | "xltx"
            | "xltm"
            | "xlk"
            | "csv"
            | "tsv"
            | "tab"
            | "pptx"
            | "pptm"
            | "ppsx"
            | "ppsm"
            | "potx"
            | "potm"
            | "ppt"
            | "pps"
            | "pot"
            | "odt"
            | "ott"
            | "odp"
            | "otp"
            | "ods"
            | "ots"
            | "md"
            | "markdown"
            | "lawtext"
            | "dcm"
            | "dicom"
            | "pdf"
            | "ofd"
            | "xps"
            | "oxps"
            | "xdw"
            | "xbd"
            | "vsdx"
            | "jtd"
            | "jtt"
            | "jttc"
            | "mdbx"
            | "sqlite"
            | "sqlite3"
            | "db"
    );
    let web_open = is_prod_img
        || is_xml_document_extension(&e)
        || in_registry.is_some_and(|fmt| fmt.web_open)
        || (is_structured && !matches!(e.as_str(), "sarif" | "tf" | "tfvars"))
        || is_web_editable_or_viewer;

    let open_behavior = if is_prod_img {
        OpenBehavior::ConfirmationDocument
    } else if matches!(
        e.as_str(),
        "pdf" | "ofd" | "xps" | "oxps" | "xdw" | "xbd" | "jtd" | "jtt" | "jttc"
    ) {
        OpenBehavior::FixedLayoutViewer
    } else if matches!(
        e.as_str(),
        "mdb" | "accdb" | "mde" | "accde" | "mdbx" | "sqlite" | "sqlite3" | "db" | "dbf"
    ) {
        OpenBehavior::EditableNative
    } else if is_xml_document_extension(&e)
        || is_structured
        || crate::pki::recognizes_extension(&e)
        || in_registry.is_some_and(|fmt| {
            fmt.preview.is_some()
                && !matches!(
                    fmt.id,
                    "epub" | "uot" | "hwp" | "hwpx" | "wpd" | "iwork" | "just-legacy" | "access" | "legacy-db"
                )
        })
        || matches!(e.as_str(), "oas" | "oa2" | "vsd")
    {
        OpenBehavior::ReadOnlyPreview
    } else {
        OpenBehavior::EditableNative
    };

    let extract_markdown = e == "xml"
        || extractable_extensions()
            .iter()
            .any(|cand| cand.eq_ignore_ascii_case(&e));
    let export_svg = SVG_ORDER
        .iter()
        .any(|fmt| fmt.extensions.iter().any(|cand| cand.eq_ignore_ascii_case(&e)));

    Some(FormatCapabilities {
        desktop_open,
        web_open,
        open_behavior,
        extract_markdown,
        export_svg,
    })
}

/// XML preview walk order offered by the shared document opener. Prefer
/// schema-specific reports and drawings before falling back to the generic XML tree.
pub static XML_PREVIEW_ORDER: &[&FormatDesc] = &[
    &LANDXML, &FGD, &KSJ_JPGIS, &CITYGML, &MOJ_MAP, &JMA_COMMONS, &TRANSIT_EXT, &MS_PROJECT,
    &INFOPATH, &XVCD, &XBRL, &ETAX, &EGOV_XML, &MYNA_XML, &JPO_XML, &JP_PINT_XML, &ISO20022,
    &SDMX, &OPEN_DATA, &SCHOLARLY_XML, &IXBRL, &CALS_XML, &GIS, &BPMN, &DIAGRAM,
];

/// Identify a recognized non-SVG format so `--export svg` can report an explicit
/// unsupported-output error instead of falling through to CAD/DXF parsing.
pub fn non_svg_format_id(ext: Option<&str>, data: &[u8]) -> Option<&'static str> {
    let ext_low = ext.map(str::to_ascii_lowercase);
    let ext = ext_low.as_deref();
    for fmt in FORMATS {
        if fmt.svg.is_some() {
            continue;
        }
        if fmt.sniff.is_some_and(|sniff| sniff(data)) {
            return Some(fmt.id);
        }
        if !fmt.extensions.is_empty()
            && fmt.id != "archive"
            && ext_matches(ext, fmt.extensions)
            && (fmt.sniff.is_none() || ext_matches(ext, &["h5", "hdf5", "he5"]))
        {
            return Some(fmt.id);
        }
    }
    if ext.is_some_and(crate::production_image::supports_extension) {
        return Some("production-image");
    }
    if ext == Some("xml")
        && data
            .strip_prefix(b"\xef\xbb\xbf")
            .unwrap_or(data)
            .iter()
            .copied()
            .find(|b| !b.is_ascii_whitespace())
            == Some(b'<')
    {
        return Some("xml");
    }
    None
}

/// XML profiles offered by the shared document opener. Prefer schema-specific
/// reports and drawings before falling back to the generic XML tree.
pub(crate) fn preview_xml(data: &[u8]) -> Result<Option<(String, Option<String>)>, Error> {
    for format in XML_PREVIEW_ORDER {
        if let Some(preview) = format.try_preview(data)? {
            return Ok(Some(preview));
        }
    }
    Ok(None)
}

/// Walk [`PREVIEW_ORDER`] and return markdown plus an optional SVG.
pub fn preview_markdown_and_svg(data: &[u8]) -> Result<Option<(String, Option<String>)>, Error> {
    for fmt in PREVIEW_ORDER {
        if let Some(preview) = fmt.try_preview(data)? {
            return Ok(Some(preview));
        }
    }
    Ok(None)
}

/// Open any tabular, e-filing, financial, or geospatial ledger format directly as an
/// editable multi-sheet XLSX workbook when supported.
pub fn open_tabular_workbook(data: &[u8]) -> Result<Option<crate::Opened>, Error> {
    if crate::jp_pint::is_ubl_invoice(data) {
        return crate::jp_pint::invoice_to_workbook(data).map(Some);
    }
    if crate::iso20022::is_iso20022_xml(data) {
        return crate::iso20022::open_workbook(data).map(Some);
    }
    if crate::xbrl_oim::is_xbrl_oim(data) {
        return crate::xbrl_oim::open_workbook(data).map(Some);
    }
    if crate::sdmx::is_sdmx_or_estat(data) {
        return crate::sdmx::open_workbook(data).map(Some);
    }
    if crate::myna_xml::is_myna_xml(data) || crate::myna_xml::is_myna_zip(data) {
        return crate::myna_xml::open_workbook(data).map(Some);
    }
    if crate::cals_xml::is_cals_xml(data) {
        return crate::cals_xml::open_workbook(data).map(Some);
    }
    if crate::infopath::is_infopath(data) {
        return crate::infopath::open_workbook(data).map(Some);
    }
    if crate::xvcd::is_xvcd(data) {
        return crate::xvcd::open_workbook(data).map(Some);
    }
    if crate::sima::is_sima(data) {
        return crate::sima::open_workbook(data).map(Some);
    }
    if crate::ms_project::is_ms_project(data) {
        return crate::ms_project::open_workbook(data).map(Some);
    }
    if crate::access::is_access(data) {
        return crate::access::open_workbook(data).map(Some);
    }
    if crate::gis::is_dbf(data) {
        return crate::gis::open_dbf_workbook(data).map(Some);
    }
    if crate::legacy_db::is_legacy_db(data) {
        return crate::legacy_db::open_workbook(data).map(Some);
    }
    if crate::xbrl::is_xbrl(data) {
        return crate::xbrl::open_workbook(data).map(Some);
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL_FILE_TS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../www/local-file.ts");

    #[test]
    fn extractable_extensions_cover_registered_formats_and_keep_current_order() {
        let list = extractable_extensions();
        assert_eq!(&list[..TOOL_EXTRACTABLE_EXTENSIONS.len()], TOOL_EXTRACTABLE_EXTENSIONS);
        assert_eq!(&list[TOOL_EXTRACTABLE_EXTENSIONS.len()..], &["p2z", "sfz", "bpmn"]);
        for fmt in EXTRACT_ORDER {
            for ext in fmt.extensions {
                assert!(
                    list.contains(ext),
                    "extract format {} extension .{ext} is missing from the tool allow-list",
                    fmt.id
                );
            }
        }
    }

    #[test]
    fn shapefile_zip_keeps_the_same_layers_in_open_and_extract() {
        let mut point = vec![0_u8; 128];
        point[0..4].copy_from_slice(&9994_u32.to_be_bytes());
        point[24..28].copy_from_slice(&64_u32.to_be_bytes());
        point[28..32].copy_from_slice(&1000_u32.to_le_bytes());
        point[32..36].copy_from_slice(&1_u32.to_le_bytes());
        point[100..104].copy_from_slice(&1_u32.to_be_bytes());
        point[104..108].copy_from_slice(&10_u32.to_be_bytes());
        point[108..112].copy_from_slice(&1_u32.to_le_bytes());
        point[112..120].copy_from_slice(&139_f64.to_le_bytes());
        point[120..128].copy_from_slice(&35_f64.to_le_bytes());
        let mut writer = ibis_ooxml::zip::Writer::new();
        for name in ["road.shp", "river.shp"] {
            writer.add(name, ibis_ooxml::zip::EntryMeta::new(), &point).unwrap();
        }
        let zip = writer.finish().unwrap();
        let (preview, svg) = preview_markdown_and_svg(&zip).unwrap().unwrap();
        let extracted = crate::extract::extract_to_markdown(Some("ZIP"), &zip).unwrap();
        assert_eq!(extracted.format, "geo");
        assert_eq!(extracted.markdown, preview);
        assert!(preview.contains("## road.shp") && preview.contains("## river.shp"));
        assert_eq!(crate::extract::export_svg(Some("zip"), &zip).unwrap(), svg);
        assert_eq!(svg.unwrap().matches("<circle ").count(), 2);
        assert!(crate::save::open(zip).is_ok());
    }

    #[test]
    fn local_file_ts_lists_web_open_extensions_and_matching_mimes() {
        let source = std::fs::read_to_string(LOCAL_FILE_TS).expect("www/local-file.ts");
        assert!(
            source.contains("export const OPEN_EXTENSIONS")
                && source.contains("OPEN_FILE_GROUPS.flatMap"),
            "www/local-file.ts should derive OPEN_EXTENSIONS from OPEN_FILE_GROUPS"
        );
        let mut open = parse_ts_group_extensions(&source, "FILE_HANDLER_GROUPS");
        open.extend(parse_ts_group_extensions(&source, "OPEN_FILE_GROUPS"));
        let mimes = parse_ts_mime_map(&source);
        for fmt in FORMATS {
            if fmt.web_open {
                for ext in fmt.extensions {
                    assert!(
                        open.iter().any(|e| e == ext),
                        "format {} extension .{ext} is marked web_open but missing from FILE_HANDLER_GROUPS/OPEN_FILE_GROUPS in www/local-file.ts",
                        fmt.id
                    );
                }
            }
            for (ext, mime) in fmt.mime_by_ext {
                match mimes.iter().find(|(e, _)| e == ext) {
                    Some((_, ts_mime)) => assert_eq!(
                        ts_mime, mime,
                        "MIME for .{ext} differs between format_registry and www/local-file.ts"
                    ),
                    None => panic!(
                        "format {} documents MIME {mime} for .{ext}, but MIME_BY_EXT in www/local-file.ts has no entry",
                        fmt.id
                    ),
                }
            }
        }
    }

    fn parse_ts_group_extensions(source: &str, name: &str) -> Vec<String> {
        let start = source
            .find(&format!("const {name}"))
            .unwrap_or_else(|| panic!("{name} not found"));
        let after = &source[start..];
        let open = after.find('[').expect("array start");
        let close = after[open..]
            .find("\n];")
            .map(|rel| open + rel)
            .expect("array end");
        let mut out = Vec::new();
        let mut rest = &after[open..close];
        while let Some(q1) = rest.find('\'') {
            let after_q1 = &rest[q1 + 1..];
            let Some(q2) = after_q1.find('\'') else {
                break;
            };
            let token = &after_q1[..q2];
            if let Some(ext) = token.strip_prefix('.') {
                out.push(ext.to_string());
            }
            rest = &after_q1[q2 + 1..];
        }
        out
    }

    fn parse_ts_mime_map(source: &str) -> Vec<(String, String)> {
        let start = source.find("const MIME_BY_EXT").expect("MIME_BY_EXT not found");
        let after = &source[start..];
        let open = after.find('{').expect("map start");
        let close = after.find("};").expect("map end");
        let mut out = Vec::new();
        for line in after[open + 1..close].lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('/') {
                continue;
            }
            let Some(colon) = line.find(':') else { continue };
            let key = line[..colon].trim().trim_end_matches(',').to_string();
            let Some(q1) = line[colon..].find('\'') else { continue };
            let rest = &line[colon + q1 + 1..];
            let Some(q2) = rest.find('\'') else { continue };
            out.push((key, rest[..q2].to_string()));
        }
        out
    }

    #[test]
    fn open_tabular_workbook_dispatches_across_formats() {
        let iso = br#"<?xml version="1.0" encoding="UTF-8"?><Document xmlns="urn:iso:std:iso:20022:tech:xsd:pain.001.001.03"><CstmrCdtTrfInitn><GrpHdr><MsgId>M1</MsgId></GrpHdr></CstmrCdtTrfInitn></Document>"#;
        assert!(open_tabular_workbook(iso).unwrap().is_some());

        let oim = br#"{"documentInfo":{"documentType":"https://xbrl.org/2021/xbrl-json"},"facts":{}}"#;
        assert!(open_tabular_workbook(oim).unwrap().is_some());

        assert!(open_tabular_workbook(b"plain text").unwrap().is_none());
    }

    #[test]
    fn xml_preview_order_entries_are_registered_previews() {
        for fmt in XML_PREVIEW_ORDER {
            assert!(
                fmt.preview.is_some(),
                "XML_PREVIEW_ORDER entry {} has no preview hook",
                fmt.id
            );
            assert!(
                FORMATS.iter().any(|candidate| std::ptr::eq(*candidate, *fmt)),
                "XML_PREVIEW_ORDER entry {} is missing from FORMATS",
                fmt.id
            );
        }
    }

    #[test]
    fn capabilities_for_extension_matches_representative_formats() {
        let h5 = capabilities_for_extension("h5").expect("h5");
        assert!(h5.desktop_open && h5.web_open && h5.extract_markdown && !h5.export_svg);
        assert_eq!(h5.open_behavior, OpenBehavior::ReadOnlyPreview);

        let gpkg = capabilities_for_extension(".GPKG").expect("gpkg");
        assert!(gpkg.desktop_open && gpkg.web_open && gpkg.extract_markdown && gpkg.export_svg);
        assert_eq!(gpkg.open_behavior, OpenBehavior::ReadOnlyPreview);

        let heic = capabilities_for_extension("heic").expect("heic");
        assert!(heic.desktop_open && heic.web_open && !heic.extract_markdown && !heic.export_svg);
        assert_eq!(heic.open_behavior, OpenBehavior::ConfirmationDocument);

        let png = capabilities_for_extension("png").expect("png");
        assert!(png.desktop_open && png.web_open && !png.extract_markdown && !png.export_svg);
        assert_eq!(png.open_behavior, OpenBehavior::ConfirmationDocument);

        let xml = capabilities_for_extension("xml").expect("xml");
        assert!(xml.desktop_open && xml.web_open && xml.extract_markdown && !xml.export_svg);
        assert_eq!(xml.open_behavior, OpenBehavior::ReadOnlyPreview);

        let etax = capabilities_for_extension("etax").expect("etax");
        assert!(etax.desktop_open && etax.web_open && etax.extract_markdown && !etax.export_svg);
        assert_eq!(etax.open_behavior, OpenBehavior::ReadOnlyPreview);

        assert_eq!(capabilities_for_extension("doesnotexist"), None);
    }
}
