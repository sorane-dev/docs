// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! ISO 15930 PDF/X (PDF/X-1a:2001, PDF/X-3:2002, PDF/X-4, PDF/X-4p) stamping and preflight inspection.

use crate::{
    CosDict, CosObj, CosString, Error, ObjectId, PdfContainer, Result, StreamData,
    xref::decode_stream_bytes_with_limit,
};

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const PDFXID: &str = "http://www.npes.org/pdfx/ns/id/";
const PDFX_LEGACY: &str = "http://ns.adobe.com/pdfx/1.3/";
const PDF_NS: &str = "http://ns.adobe.com/pdf/1.3/";
const DC_NS: &str = "http://purl.org/dc/elements/1.1/";
const XMP_NS: &str = "http://ns.adobe.com/xap/1.0/";
const METADATA_LIMIT: usize = 1024 * 1024;
const CONTENT_STREAM_LIMIT: usize = 32 * 1024 * 1024;

/// Supported ISO 15930 PDF/X conformance levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PdfXStandard {
    /// ISO 15930-1: CMYK/Gray only, no RGB, no transparency, ICC embedding optional.
    X1a2001,
    /// ISO 15930-3: CMYK/Gray/device-independent RGB, no transparency, ICC embedding optional.
    X32002,
    /// ISO 15930-7: CMYK/RGB/Gray, transparency allowed, embedded ICC output intent mandatory.
    X4,
    /// ISO 15930-7: CMYK/RGB/Gray, transparency allowed, external ICC output intent reference.
    X4p,
}

impl PdfXStandard {
    /// Canonical CLI `--export` format names.
    pub const CLI_FORMATS: [(&'static str, PdfXStandard); 4] = [
        ("pdfx-1a", PdfXStandard::X1a2001),
        ("pdfx-3", PdfXStandard::X32002),
        ("pdfx-4", PdfXStandard::X4),
        ("pdfx-4p", PdfXStandard::X4p),
    ];

    pub fn from_cli_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "pdfx-1a" | "pdfx-1a:2001" | "pdf/x-1a" | "pdf/x-1a:2001" => Some(Self::X1a2001),
            "pdfx-3" | "pdfx-3:2002" | "pdf/x-3" | "pdf/x-3:2002" => Some(Self::X32002),
            "pdfx-4" | "pdf/x-4" => Some(Self::X4),
            "pdfx-4p" | "pdf/x-4p" => Some(Self::X4p),
            _ => None,
        }
    }

    pub const fn cli_name(self) -> &'static str {
        match self {
            Self::X1a2001 => "pdfx-1a",
            Self::X32002 => "pdfx-3",
            Self::X4 => "pdfx-4",
            Self::X4p => "pdfx-4p",
        }
    }

    /// Official ISO 15930 `GTS_PDFXVersion` string.
    pub const fn version_label(self) -> &'static str {
        match self {
            Self::X1a2001 => "PDF/X-1a:2001",
            Self::X32002 => "PDF/X-3:2002",
            Self::X4 => "PDF/X-4",
            Self::X4p => "PDF/X-4p",
        }
    }

    /// Legacy `/Info /GTS_PDFXConformance` string (PDF/X-1a and PDF/X-3 only).
    pub const fn conformance_label(self) -> Option<&'static str> {
        match self {
            Self::X1a2001 => Some("PDF/X-1a:2001"),
            Self::X32002 => Some("PDF/X-3:2002"),
            Self::X4 | Self::X4p => None,
        }
    }

    /// Target PDF header version (`%PDF-1.4` for X-1a/X-3, `%PDF-1.6` for X-4/X-4p).
    pub const fn pdf_version(self) -> &'static str {
        match self {
            Self::X1a2001 | Self::X32002 => "1.4",
            Self::X4 | Self::X4p => "1.6",
        }
    }

    pub const fn allows_rgb(self) -> bool {
        !matches!(self, Self::X1a2001)
    }

    pub const fn allows_transparency(self) -> bool {
        matches!(self, Self::X4 | Self::X4p)
    }

    pub const fn requires_embedded_icc(self) -> bool {
        matches!(self, Self::X4)
    }

    pub const fn uses_external_icc_ref(self) -> bool {
        matches!(self, Self::X4p)
    }
}

/// Parameters for stamping PDF/X output intents, page boxes, `/Info`, and XMP onto a PDF container.
#[derive(Clone, Debug)]
pub struct PdfXStampOptions {
    pub standard: PdfXStandard,
    /// Standard output condition identifier (e.g. `"JC200103"`, `"FOGRA39"`, `"CGATS TR 001"`).
    pub output_condition_identifier: String,
    /// Human-readable output condition description (e.g. `"Japan Color 2001 Coated"`).
    pub output_condition: Option<String>,
    /// Registry URL (default `"http://www.color.org"`).
    pub registry_name: String,
    /// `/Info` string inside `/OutputIntent`.
    pub info: String,
    /// Raw 4-channel CMYK ICC profile bytes to embed (mandatory for PDF/X-4; optional for X-1a/X-3;
    /// used to compute profile checksum/name metadata for X-4p without embedding).
    pub icc_profile: Option<Vec<u8>>,
    /// Whether to embed `icc_profile` as `/DestOutputProfile` (ignored for X-4 where always true,
    /// and X-4p where always external reference).
    pub embed_icc_profile: bool,
    /// Optional external profile URL(s) for PDF/X-4p `/DestOutputProfileRef /URLs`.
    pub external_icc_url: Option<String>,
    /// Document title for `/Info /Title` and XMP `dc:title`.
    pub title: String,
    /// Bleed margin in points (when > 0 and a page lacks `/TrimBox`, `/TrimBox` is inset from `/MediaBox`).
    pub bleed_pt: f32,
}

impl PdfXStampOptions {
    pub fn with_defaults(standard: PdfXStandard, title: impl Into<String>) -> Self {
        Self {
            standard,
            output_condition_identifier: "JC200103".to_string(),
            output_condition: Some("Japan Color 2001 Coated".to_string()),
            registry_name: "http://www.color.org".to_string(),
            info: "Japan Color 2001 Coated".to_string(),
            icc_profile: None,
            embed_icc_profile: standard.requires_embedded_icc(),
            external_icc_url: None,
            title: title.into(),
            bleed_pt: 0.0,
        }
    }
}

/// Stamp ISO 15930 PDF/X structures (`/OutputIntents`, `/TrimBox`, `/BleedBox`, `/Info`, XMP)
/// onto `pdf`, removing or rejecting disallowed interactive features.
pub fn stamp_pdf_x(pdf: &mut PdfContainer, opts: &PdfXStampOptions) -> Result<()> {
    if pdf.is_encrypted() {
        return Err(Error::new(format!(
            "{}: encrypted PDFs are prohibited",
            opts.standard.version_label()
        )));
    }
    if opts.standard.requires_embedded_icc() && opts.icc_profile.is_none() {
        return Err(Error::new(format!(
            "{}: an embedded CMYK ICC profile is mandatory",
            opts.standard.version_label()
        )));
    }
    if opts.output_condition_identifier.trim().is_empty() {
        return Err(Error::new(format!(
            "{}: OutputConditionIdentifier must not be empty",
            opts.standard.version_label()
        )));
    }

    let (catalog_id, mut catalog) = pdf.catalog()?;

    // PDF/X forbids outlines/actions/JavaScript/interactive forms.
    catalog.remove(b"Outlines");
    catalog.remove(b"OpenAction");
    catalog.remove(b"AA");
    catalog.remove(b"AcroForm");

    // Ensure every page has /TrimBox (and /BleedBox when bleed_pt > 0) and no link/interactive /Annots.
    let page_ids = collect_page_ids(pdf, &catalog)?;
    if page_ids.is_empty() {
        return Err(Error::new(format!(
            "{}: document has no pages",
            opts.standard.version_label()
        )));
    }
    for page_id in page_ids {
        let mut page_dict = match pdf.resolve(page_id)? {
            CosObj::Dict(d) => d,
            _ => continue,
        };
        page_dict.remove(b"Annots");
        page_dict.remove(b"AA");
        if let Some(media) = page_dict
            .get(b"MediaBox")
            .and_then(|o| pdf.deref(o).ok())
            .and_then(|o| parse_box_array(&o))
        {
            if page_dict.get(b"TrimBox").is_none() && page_dict.get(b"ArtBox").is_none() {
                let inset = opts.bleed_pt.max(0.0);
                let (x0, y0, x1, y1) = if inset > 0.0
                    && (media[2] - media[0]) > inset * 2.0
                    && (media[3] - media[1]) > inset * 2.0
                {
                    (media[0] + inset, media[1] + inset, media[2] - inset, media[3] - inset)
                } else {
                    (media[0], media[1], media[2], media[3])
                };
                page_dict.set(b"TrimBox".to_vec(), box_array(x0, y0, x1, y1));
            }
            if opts.bleed_pt > 0.0 && page_dict.get(b"BleedBox").is_none() {
                page_dict.set(
                    b"BleedBox".to_vec(),
                    box_array(media[0], media[1], media[2], media[3]),
                );
            }
        }
        pdf.set_object(page_id, CosObj::Dict(page_dict));
    }

    // Build /OutputIntent dictionary (/S /GTS_PDFX).
    let mut oi = CosDict::new();
    oi.set(b"Type".to_vec(), CosObj::Name(b"OutputIntent".to_vec()));
    oi.set(b"S".to_vec(), CosObj::Name(b"GTS_PDFX".to_vec()));
    oi.set(
        b"OutputConditionIdentifier".to_vec(),
        CosObj::Str(CosString::Literal(
            opts.output_condition_identifier.as_bytes().to_vec(),
        )),
    );
    if let Some(cond) = &opts.output_condition
        && !cond.trim().is_empty()
    {
        oi.set(
            b"OutputCondition".to_vec(),
            CosObj::Str(CosString::Literal(cond.as_bytes().to_vec())),
        );
    }
    oi.set(
        b"RegistryName".to_vec(),
        CosObj::Str(CosString::Literal(opts.registry_name.as_bytes().to_vec())),
    );
    oi.set(
        b"Info".to_vec(),
        CosObj::Str(CosString::Literal(opts.info.as_bytes().to_vec())),
    );

    if opts.standard.uses_external_icc_ref() {
        let mut profile_ref = CosDict::new();
        let profile_name = opts
            .output_condition
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&opts.output_condition_identifier);
        profile_ref.set(
            b"ProfileName".to_vec(),
            CosObj::Str(CosString::Literal(profile_name.as_bytes().to_vec())),
        );
        if let Some(icc) = &opts.icc_profile {
            use md5::Digest as _;
            let digest: [u8; 16] = md5::Md5::digest(icc).into();
            profile_ref.set(b"CheckSum".to_vec(), CosObj::Str(CosString::Hex(digest.to_vec())));
            if icc.len() >= 12 {
                profile_ref.set(
                    b"ICCVersion".to_vec(),
                    CosObj::Str(CosString::Hex(icc[8..12].to_vec())),
                );
            }
        }
        let url = opts
            .external_icc_url
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("https://www.color.org/registry/index.xalter");
        let mut url_spec = CosDict::new();
        url_spec.set(b"FS".to_vec(), CosObj::Name(b"URL".to_vec()));
        url_spec.set(
            b"F".to_vec(),
            CosObj::Str(CosString::Literal(url.as_bytes().to_vec())),
        );
        profile_ref.set(b"URLs".to_vec(), CosObj::Array(vec![CosObj::Dict(url_spec)]));
        let ref_id = pdf.alloc_object(CosObj::Dict(profile_ref));
        oi.set(b"DestOutputProfileRef".to_vec(), CosObj::Ref(ref_id));
    } else if (opts.standard.requires_embedded_icc() || opts.embed_icc_profile)
        && let Some(icc) = &opts.icc_profile
    {
        let compressed = miniz_oxide::deflate::compress_to_vec_zlib(icc, 6);
        let mut icc_dict = CosDict::new();
        icc_dict.set(b"N".to_vec(), CosObj::Int(4));
        icc_dict.set(b"Alternate".to_vec(), CosObj::Name(b"DeviceCMYK".to_vec()));
        icc_dict.set(b"Filter".to_vec(), CosObj::Name(b"FlateDecode".to_vec()));
        icc_dict.set(b"Length".to_vec(), CosObj::Int(compressed.len() as i64));
        let icc_id = pdf.alloc_object(CosObj::Stream {
            dict: icc_dict,
            data: StreamData::Owned {
                bytes: compressed,
                encoded: true,
            },
        });
        oi.set(b"DestOutputProfile".to_vec(), CosObj::Ref(icc_id));
    }

    let oi_id = pdf.alloc_object(CosObj::Dict(oi));
    catalog.set(b"OutputIntents".to_vec(), CosObj::Array(vec![CosObj::Ref(oi_id)]));

    // Update or create /Info dictionary with GTS_PDFXVersion, GTS_PDFXConformance, /Trapped /False, /Title.
    let existing_info_id = pdf
        .revisions()
        .last()
        .and_then(|r| r.trailer.get_ref(b"Info"));
    let mut info_dict = match existing_info_id {
        Some(id) => match pdf.resolve(id)? {
            CosObj::Dict(d) => d,
            _ => CosDict::new(),
        },
        None => CosDict::new(),
    };
    info_dict.set(
        b"GTS_PDFXVersion".to_vec(),
        CosObj::Str(CosString::Literal(
            opts.standard.version_label().as_bytes().to_vec(),
        )),
    );
    if let Some(conf) = opts.standard.conformance_label() {
        info_dict.set(
            b"GTS_PDFXConformance".to_vec(),
            CosObj::Str(CosString::Literal(conf.as_bytes().to_vec())),
        );
    } else {
        info_dict.remove(b"GTS_PDFXConformance");
    }
    info_dict.set(b"Trapped".to_vec(), CosObj::Name(b"False".to_vec()));
    if !opts.title.trim().is_empty() && info_dict.get(b"Title").is_none() {
        info_dict.set(
            b"Title".to_vec(),
            CosObj::Str(CosString::Literal(opts.title.as_bytes().to_vec())),
        );
    }
    if info_dict.get(b"CreationDate").is_none() {
        info_dict.set(
            b"CreationDate".to_vec(),
            CosObj::Str(CosString::Literal(b"D:20260101000000Z".to_vec())),
        );
    }
    if info_dict.get(b"ModDate").is_none() {
        let created = info_dict
            .get(b"CreationDate")
            .cloned()
            .unwrap_or_else(|| CosObj::Str(CosString::Literal(b"D:20260101000000Z".to_vec())));
        info_dict.set(b"ModDate".to_vec(), created);
    }
    match existing_info_id {
        Some(id) => pdf.set_object(id, CosObj::Dict(info_dict)),
        None => {
            let id = pdf.alloc_object(CosObj::Dict(info_dict));
            pdf.set_trailer_info(id);
        }
    }

    // Stamp XMP metadata with pdfxid:GTS_PDFXVersion + pdf:Trapped + dc:title.
    let xmp_bytes = build_pdfx_xmp(pdf, &catalog, opts)?;
    let mut meta_dict = CosDict::new();
    meta_dict.set(b"Type".to_vec(), CosObj::Name(b"Metadata".to_vec()));
    meta_dict.set(b"Subtype".to_vec(), CosObj::Name(b"XML".to_vec()));
    meta_dict.set(b"Length".to_vec(), CosObj::Int(xmp_bytes.len() as i64));
    let meta_id = pdf.alloc_object(CosObj::Stream {
        dict: meta_dict,
        data: StreamData::Owned {
            bytes: xmp_bytes,
            encoded: false,
        },
    });
    catalog.set(b"Metadata".to_vec(), CosObj::Ref(meta_id));
    pdf.set_object(catalog_id, CosObj::Dict(catalog));
    Ok(())
}

/// One compliance check result produced by [`inspect_pdf_x`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PdfXCheckItem {
    pub id: &'static str,
    pub passed: bool,
    pub detail: String,
}

/// Full preflight inspection report for a PDF/X document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PdfXReport {
    pub standard: Option<PdfXStandard>,
    pub declared_version: Option<String>,
    pub output_condition_identifier: Option<String>,
    pub has_embedded_icc: bool,
    pub has_external_icc_ref: bool,
    pub page_count: usize,
    pub passed: bool,
    pub checks: Vec<PdfXCheckItem>,
}

/// Inspect a PDF's ISO 15930 PDF/X compliance (structure, metadata, boxes, fonts, colorspaces, transparency).
pub fn inspect_pdf_x(bytes: &[u8], expected: Option<PdfXStandard>) -> Result<PdfXReport> {
    let mut pdf = PdfContainer::from_bytes(bytes.to_vec())?;
    let header_version = parse_pdf_header_version(bytes);
    let mut checks = Vec::new();

    // 1. Not encrypted
    let not_encrypted = !pdf.is_encrypted();
    checks.push(PdfXCheckItem {
        id: "not_encrypted",
        passed: not_encrypted,
        detail: if not_encrypted {
            "PDF is not encrypted".into()
        } else {
            "PDF/X forbids encryption".into()
        },
    });
    if !not_encrypted {
        return Ok(PdfXReport {
            standard: expected,
            declared_version: None,
            output_condition_identifier: None,
            has_embedded_icc: false,
            has_external_icc_ref: false,
            page_count: 0,
            passed: false,
            checks,
        });
    }

    let (_, catalog) = pdf.catalog()?;

    // 2. Identification in XMP and /Info
    let info_dict = pdf
        .revisions()
        .last()
        .and_then(|r| r.trailer.get(b"Info").cloned())
        .and_then(|o| pdf.deref(&o).ok())
        .and_then(|o| match o {
            CosObj::Dict(d) => Some(d),
            _ => None,
        });
    let info_version = info_dict
        .as_ref()
        .and_then(|d| d.get(b"GTS_PDFXVersion"))
        .and_then(|o| pdf.deref(o).ok())
        .and_then(|o| match o {
            CosObj::Str(s) => Some(s.to_text_lossy()),
            _ => None,
        });
    let xmp_version = read_xmp_pdfx_version(&mut pdf, &catalog)?;
    let declared_version = xmp_version.clone().or(info_version.clone());
    let detected_standard = declared_version
        .as_deref()
        .and_then(PdfXStandard::from_cli_name);
    let target = expected.or(detected_standard);

    let id_ok = match (target, &declared_version) {
        (Some(std), Some(ver)) => ver == std.version_label(),
        (None, Some(_)) => true,
        _ => false,
    };
    checks.push(PdfXCheckItem {
        id: "pdfx_identification",
        passed: id_ok,
        detail: match (&declared_version, target) {
            (Some(ver), Some(std)) if ver == std.version_label() => {
                format!("Declared {ver}")
            }
            (Some(ver), Some(std)) => {
                format!("Declared {ver}, expected {}", std.version_label())
            }
            (Some(ver), None) => format!("Declared {ver}"),
            (None, _) => "Missing GTS_PDFXVersion in XMP and /Info".into(),
        },
    });

    // 3. PDF header version
    let version_ok = match (target, header_version.as_deref()) {
        (Some(PdfXStandard::X1a2001 | PdfXStandard::X32002), Some(v)) => {
            matches!(v, "1.3" | "1.4")
        }
        (Some(PdfXStandard::X4 | PdfXStandard::X4p), Some(v)) => {
            matches!(v, "1.4" | "1.5" | "1.6")
        }
        (None, Some(_)) => true,
        _ => false,
    };
    checks.push(PdfXCheckItem {
        id: "pdf_version",
        passed: version_ok,
        detail: format!("PDF header version {}", header_version.as_deref().unwrap_or("unknown")),
    });

    // 4. /Info /Trapped key
    let trapped_ok = info_dict
        .as_ref()
        .and_then(|d| d.get(b"Trapped"))
        .and_then(|o| pdf.deref(o).ok())
        .is_some_and(|o| matches!(o, CosObj::Name(ref n) if n == b"True" || n == b"False"));
    checks.push(PdfXCheckItem {
        id: "trapped_key",
        passed: trapped_ok,
        detail: if trapped_ok {
            "/Info /Trapped is explicitly set".into()
        } else {
            "/Info /Trapped must be /True or /False".into()
        },
    });

    // 5. Trailer /ID
    let has_trailer_id = pdf
        .revisions()
        .last()
        .and_then(|r| r.trailer.get(b"ID"))
        .is_some_and(|o| matches!(o, CosObj::Array(a) if a.len() == 2));
    checks.push(PdfXCheckItem {
        id: "trailer_id",
        passed: has_trailer_id,
        detail: if has_trailer_id {
            "Trailer /ID present".into()
        } else {
            "Missing trailer /ID array".into()
        },
    });

    // 6. OutputIntent (/S /GTS_PDFX) and ICC profile rules
    let mut output_condition_identifier = None;
    let mut has_gts_pdfx_oi = false;
    let mut has_embedded_icc = false;
    let mut has_external_icc_ref = false;
    if let Some(intents) = catalog
        .get(b"OutputIntents")
        .and_then(|o| pdf.deref(o).ok())
        .and_then(|o| match o {
            CosObj::Array(a) => Some(a),
            _ => None,
        })
    {
        for item in intents {
            if let Ok(CosObj::Dict(d)) = pdf.deref(&item)
                && matches!(d.get(b"S"), Some(CosObj::Name(n)) if n == b"GTS_PDFX")
            {
                has_gts_pdfx_oi = true;
                if let Some(oci) = d
                    .get(b"OutputConditionIdentifier")
                    .and_then(|o| pdf.deref(o).ok())
                    .and_then(|o| match o {
                        CosObj::Str(s) => Some(s.to_text_lossy()),
                        _ => None,
                    })
                {
                    output_condition_identifier = Some(oci);
                }
                if let Some(prof) = d.get(b"DestOutputProfile")
                    && matches!(pdf.deref(prof), Ok(CosObj::Stream { .. }))
                {
                    has_embedded_icc = true;
                }
                if let Some(pref) = d.get(b"DestOutputProfileRef")
                    && matches!(pdf.deref(pref), Ok(CosObj::Dict(_)))
                {
                    has_external_icc_ref = true;
                }
            }
        }
    }
    let oi_ok = has_gts_pdfx_oi
        && output_condition_identifier
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        && match target {
            Some(PdfXStandard::X4) => has_embedded_icc,
            Some(PdfXStandard::X4p) => has_external_icc_ref,
            _ => true,
        };
    checks.push(PdfXCheckItem {
        id: "output_intent",
        passed: oi_ok,
        detail: if !has_gts_pdfx_oi {
            "Missing /GTS_PDFX OutputIntent".into()
        } else if target == Some(PdfXStandard::X4) && !has_embedded_icc {
            "PDF/X-4 requires embedded /DestOutputProfile ICC stream".into()
        } else if target == Some(PdfXStandard::X4p) && !has_external_icc_ref {
            "PDF/X-4p requires /DestOutputProfileRef".into()
        } else {
            format!(
                "OutputIntent {} (embedded_icc={has_embedded_icc}, external_ref={has_external_icc_ref})",
                output_condition_identifier.as_deref().unwrap_or("?")
            )
        },
    });

    // 7. Page boxes & forbidden interactive elements
    let page_ids = collect_page_ids(&mut pdf, &catalog)?;
    let mut missing_trim_pages = 0usize;
    let mut forbidden_interactive = Vec::new();
    if catalog.get(b"Outlines").is_some() {
        forbidden_interactive.push("Catalog /Outlines");
    }
    if catalog.get(b"OpenAction").is_some() {
        forbidden_interactive.push("Catalog /OpenAction");
    }
    if catalog.get(b"AcroForm").is_some() {
        forbidden_interactive.push("Catalog /AcroForm");
    }
    let mut unembedded_fonts = Vec::new();
    let mut transparency_hits = Vec::new();
    let mut rgb_hits = Vec::new();

    for (idx, &page_id) in page_ids.iter().enumerate() {
        let Ok(CosObj::Dict(page_dict)) = pdf.resolve(page_id) else {
            continue;
        };
        if page_dict.get(b"TrimBox").is_none() && page_dict.get(b"ArtBox").is_none() {
            missing_trim_pages += 1;
        }
        if let Some(annots) = page_dict
            .get(b"Annots")
            .and_then(|o| pdf.deref(o).ok())
            .and_then(|o| match o {
                CosObj::Array(a) => Some(a),
                _ => None,
            })
            && !annots.is_empty()
        {
            forbidden_interactive.push("Page /Annots");
        }
        inspect_page_resources(
            &mut pdf,
            &page_dict,
            idx + 1,
            &mut unembedded_fonts,
            &mut transparency_hits,
            &mut rgb_hits,
        )?;
        inspect_page_content_stream(&mut pdf, &page_dict, idx + 1, &mut rgb_hits)?;
    }

    checks.push(PdfXCheckItem {
        id: "page_boxes",
        passed: !page_ids.is_empty() && missing_trim_pages == 0,
        detail: if missing_trim_pages == 0 {
            format!("All {} page(s) declare /TrimBox or /ArtBox", page_ids.len())
        } else {
            format!("{missing_trim_pages} page(s) missing /TrimBox or /ArtBox")
        },
    });
    checks.push(PdfXCheckItem {
        id: "no_forbidden_interactive",
        passed: forbidden_interactive.is_empty(),
        detail: if forbidden_interactive.is_empty() {
            "No forbidden annotations, outlines, or actions".into()
        } else {
            forbidden_interactive.sort_unstable();
            forbidden_interactive.dedup();
            format!("Forbidden PDF/X elements: {}", forbidden_interactive.join(", "))
        },
    });
    checks.push(PdfXCheckItem {
        id: "fonts_embedded",
        passed: unembedded_fonts.is_empty(),
        detail: if unembedded_fonts.is_empty() {
            "All fonts embedded".into()
        } else {
            unembedded_fonts.sort();
            unembedded_fonts.dedup();
            format!("Unembedded fonts: {}", unembedded_fonts.join(", "))
        },
    });

    // 9. Transparency rule (disallowed in PDF/X-1a and PDF/X-3)
    let trans_ok = target.is_none_or(|s| s.allows_transparency()) || transparency_hits.is_empty();
    checks.push(PdfXCheckItem {
        id: "transparency_rule",
        passed: trans_ok,
        detail: if target.is_none_or(|s| s.allows_transparency()) {
            format!("Transparency allowed (found {} feature(s))", transparency_hits.len())
        } else if transparency_hits.is_empty() {
            "No prohibited transparency detected".into()
        } else {
            format!("Prohibited transparency: {}", transparency_hits.join("; "))
        },
    });

    // 10. Color space rule (RGB disallowed in PDF/X-1a)
    let color_ok = target.is_none_or(|s| s.allows_rgb()) || rgb_hits.is_empty();
    checks.push(PdfXCheckItem {
        id: "colorspace_rule",
        passed: color_ok,
        detail: if target.is_none_or(|s| s.allows_rgb()) {
            "RGB/CMYK color spaces permitted".into()
        } else if rgb_hits.is_empty() {
            "No prohibited RGB colors detected (CMYK/Gray only)".into()
        } else {
            format!("Prohibited RGB colors in PDF/X-1a: {}", rgb_hits.join("; "))
        },
    });

    let passed = checks.iter().all(|c| c.passed);
    Ok(PdfXReport {
        standard: target,
        declared_version,
        output_condition_identifier,
        has_embedded_icc,
        has_external_icc_ref,
        page_count: page_ids.len(),
        passed,
        checks,
    })
}

fn parse_pdf_header_version(bytes: &[u8]) -> Option<String> {
    let rest = bytes.strip_prefix(b"%PDF-")?;
    let end = rest
        .iter()
        .position(|b| *b == b'\r' || *b == b'\n')
        .unwrap_or(rest.len().min(8));
    std::str::from_utf8(&rest[..end])
        .ok()
        .map(|s| s.trim().to_string())
}

fn collect_page_ids(pdf: &mut PdfContainer, catalog: &CosDict) -> Result<Vec<ObjectId>> {
    let Some(pages_ref) = catalog.get_ref(b"Pages") else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    let mut stack = vec![pages_ref];
    let mut visited = std::collections::HashSet::new();
    while let Some(id) = stack.pop() {
        if !visited.insert(id) {
            continue;
        }
        let CosObj::Dict(dict) = pdf.resolve(id)? else {
            continue;
        };
        match dict.get(b"Type") {
            Some(CosObj::Name(t)) if t == b"Page" => out.push(id),
            Some(CosObj::Name(t)) if t == b"Pages" => {
                if let Some(CosObj::Array(kids)) = dict.get(b"Kids").and_then(|o| pdf.deref(o).ok())
                {
                    for kid in kids.into_iter().rev() {
                        if let CosObj::Ref(kid_id) = kid {
                            stack.push(kid_id);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

fn parse_box_array(obj: &CosObj) -> Option<[f32; 4]> {
    let CosObj::Array(items) = obj else {
        return None;
    };
    if items.len() != 4 {
        return None;
    }
    let num = |o: &CosObj| match o {
        CosObj::Int(i) => Some(*i as f32),
        CosObj::Real(f) => Some(*f as f32),
        _ => None,
    };
    Some([
        num(&items[0])?,
        num(&items[1])?,
        num(&items[2])?,
        num(&items[3])?,
    ])
}

fn box_array(x0: f32, y0: f32, x1: f32, y1: f32) -> CosObj {
    CosObj::Array(vec![
        CosObj::Real(f64::from(x0)),
        CosObj::Real(f64::from(y0)),
        CosObj::Real(f64::from(x1)),
        CosObj::Real(f64::from(y1)),
    ])
}

fn build_pdfx_xmp(
    pdf: &mut PdfContainer,
    catalog: &CosDict,
    opts: &PdfXStampOptions,
) -> Result<Vec<u8>> {
    let existing = match catalog.get(b"Metadata") {
        None => None,
        Some(obj) => match pdf.deref(obj)? {
            CosObj::Stream { dict, data } => {
                let bytes = decode_stream_bytes_with_limit(
                    &dict,
                    &data,
                    pdf.raw_bytes(),
                    METADATA_LIMIT,
                )?;
                String::from_utf8(bytes).ok()
            }
            _ => None,
        },
    };

    let version = escape_xml(opts.standard.version_label());
    let mut desc = format!(
        r#"<rdf:Description rdf:about="" xmlns:pdfxid="{PDFXID}" xmlns:pdf="{PDF_NS}" xmlns:dc="{DC_NS}" xmlns:xmp="{XMP_NS}">"#,
    );
    desc.push_str(&format!("<pdfxid:GTS_PDFXVersion>{version}</pdfxid:GTS_PDFXVersion>"));
    if let Some(conf) = opts.standard.conformance_label() {
        let conf_esc = escape_xml(conf);
        desc.push_str(&format!(
            r#"<pdfx:GTS_PDFXVersion xmlns:pdfx="{PDFX_LEGACY}">{version}</pdfx:GTS_PDFXVersion><pdfx:GTS_PDFXConformance xmlns:pdfx="{PDFX_LEGACY}">{conf_esc}</pdfx:GTS_PDFXConformance>"#,
        ));
    }
    desc.push_str("<pdf:Trapped>False</pdf:Trapped>");
    if !opts.title.trim().is_empty() {
        let title_esc = escape_xml(&opts.title);
        desc.push_str(&format!(
            r#"<dc:title><rdf:Alt><rdf:li xml:lang="x-default">{title_esc}</rdf:li></rdf:Alt></dc:title>"#
        ));
    }
    desc.push_str("</rdf:Description>");

    let xml = if let Some(raw_xml) = existing {
        let mut xml = raw_xml.strip_prefix('\u{feff}').unwrap_or(&raw_xml).to_owned();
        if let Ok(doc) = roxmltree::Document::parse(&xml)
            && let Some(rdf) = doc.descendants().find(|n| n.has_tag_name((RDF, "RDF")))
        {
            let range = rdf.range();
            let elem = &xml[range.clone()];
            if let Some(close) = elem.rfind("</") {
                let pos = range.start + close;
                xml.insert_str(pos, &desc);
            }
            xml
        } else {
            fresh_xmp_packet(&desc)
        }
    } else {
        fresh_xmp_packet(&desc)
    };
    roxmltree::Document::parse(&xml)
        .map_err(|e| Error::new(format!("invalid PDF/X XMP packet: {e}")))?;
    Ok(xml.into_bytes())
}

fn fresh_xmp_packet(description: &str) -> String {
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
         <rdf:RDF xmlns:rdf=\"{RDF}\">\n\
         {description}\n\
         </rdf:RDF>\n\
         </x:xmpmeta>\n\
         <?xpacket end=\"w\"?>"
    )
}

fn read_xmp_pdfx_version(pdf: &mut PdfContainer, catalog: &CosDict) -> Result<Option<String>> {
    let Some(metadata) = catalog.get(b"Metadata") else {
        return Ok(None);
    };
    let CosObj::Stream { dict, data } = pdf.deref(metadata)? else {
        return Ok(None);
    };
    let bytes = decode_stream_bytes_with_limit(&dict, &data, pdf.raw_bytes(), METADATA_LIMIT)?;
    let Ok(xml) = std::str::from_utf8(&bytes) else {
        return Ok(None);
    };
    let Ok(doc) = roxmltree::Document::parse(xml.trim_start_matches('\u{feff}')) else {
        return Ok(None);
    };
    for node in doc.descendants() {
        if node.is_element() {
            if let Some(v) = node
                .attribute((PDFXID, "GTS_PDFXVersion"))
                .or_else(|| node.attribute((PDFX_LEGACY, "GTS_PDFXVersion")))
            {
                let v = v.trim();
                if !v.is_empty() {
                    return Ok(Some(v.to_string()));
                }
            }
            if node.has_tag_name((PDFXID, "GTS_PDFXVersion"))
                || node.has_tag_name((PDFX_LEGACY, "GTS_PDFXVersion"))
            {
                let text: String = node
                    .children()
                    .filter(|c| c.is_text())
                    .filter_map(|c| c.text())
                    .collect();
                let text = text.trim();
                if !text.is_empty() {
                    return Ok(Some(text.to_string()));
                }
            }
        }
    }
    Ok(None)
}

fn inspect_page_resources(
    pdf: &mut PdfContainer,
    page_dict: &CosDict,
    page_num: usize,
    unembedded_fonts: &mut Vec<String>,
    transparency_hits: &mut Vec<String>,
    rgb_hits: &mut Vec<String>,
) -> Result<()> {
    let Some(res_obj) = page_dict.get(b"Resources") else {
        return Ok(());
    };
    let Ok(CosObj::Dict(res)) = pdf.deref(res_obj) else {
        return Ok(());
    };

    // Check fonts
    if let Some(fonts_obj) = res.get(b"Font")
        && let Ok(CosObj::Dict(fonts)) = pdf.deref(fonts_obj)
    {
        for (_, font_ref) in fonts.entries() {
            if let Ok(CosObj::Dict(font_dict)) = pdf.deref(font_ref) {
                check_font_embedded(pdf, &font_dict, unembedded_fonts);
            }
        }
    }

    // Check ExtGState transparency
    if let Some(gs_obj) = res.get(b"ExtGState")
        && let Ok(CosObj::Dict(gs_map)) = pdf.deref(gs_obj)
    {
        for (name, gs_ref) in gs_map.entries() {
            if let Ok(CosObj::Dict(gs)) = pdf.deref(gs_ref) {
                for key in [b"CA".as_slice(), b"ca".as_slice()] {
                    if let Some(v) = gs.get(key).and_then(cos_f64)
                        && v < 0.999
                    {
                        transparency_hits.push(format!(
                            "page {page_num} ExtGState /{} /{}={v:.3}",
                            String::from_utf8_lossy(name),
                            String::from_utf8_lossy(key)
                        ));
                    }
                }
                if let Some(CosObj::Name(bm)) = gs.get(b"BM")
                    && bm != b"Normal"
                {
                    transparency_hits.push(format!(
                        "page {page_num} ExtGState /{} /BM /{}",
                        String::from_utf8_lossy(name),
                        String::from_utf8_lossy(bm)
                    ));
                }
                if let Some(smask) = gs.get(b"SMask")
                    && !matches!(smask, CosObj::Name(n) if n == b"None")
                {
                    transparency_hits.push(format!(
                        "page {page_num} ExtGState /{} /SMask",
                        String::from_utf8_lossy(name)
                    ));
                }
            }
        }
    }

    // Check ColorSpace definitions
    if let Some(cs_obj) = res.get(b"ColorSpace")
        && let Ok(CosObj::Dict(cs_map)) = pdf.deref(cs_obj)
    {
        for (name, cs_ref) in cs_map.entries() {
            if let Ok(cs_val) = pdf.deref(cs_ref)
                && is_rgb_colorspace(pdf, &cs_val)
            {
                rgb_hits.push(format!(
                    "page {page_num} ColorSpace /{}",
                    String::from_utf8_lossy(name)
                ));
            }
        }
    }

    // Check XObjects (images and forms)
    if let Some(xobj) = res.get(b"XObject")
        && let Ok(CosObj::Dict(xmap)) = pdf.deref(xobj)
    {
        for (name, xref) in xmap.entries() {
            if let Ok(CosObj::Stream { dict, .. }) = pdf.deref(xref) {
                match dict.get(b"Subtype") {
                    Some(CosObj::Name(st)) if st == b"Image" => {
                        if let Some(smask) = dict.get(b"SMask")
                            && !matches!(smask, CosObj::Name(n) if n == b"None")
                        {
                            transparency_hits.push(format!(
                                "page {page_num} Image /{} has /SMask",
                                String::from_utf8_lossy(name)
                            ));
                        }
                        if let Some(cs) = dict.get(b"ColorSpace")
                            && let Ok(cs_val) = pdf.deref(cs)
                            && is_rgb_colorspace(pdf, &cs_val)
                        {
                            rgb_hits.push(format!(
                                "page {page_num} Image /{} uses RGB ColorSpace",
                                String::from_utf8_lossy(name)
                            ));
                        }
                    }
                    Some(CosObj::Name(st)) if st == b"Form" => {
                        if let Some(group) = dict.get(b"Group")
                            && let Ok(CosObj::Dict(gd)) = pdf.deref(group)
                            && matches!(gd.get(b"S"), Some(CosObj::Name(s)) if s == b"Transparency")
                        {
                            transparency_hits.push(format!(
                                "page {page_num} Form /{} has Transparency /Group",
                                String::from_utf8_lossy(name)
                            ));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

fn check_font_embedded(
    pdf: &mut PdfContainer,
    font_dict: &CosDict,
    unembedded_fonts: &mut Vec<String>,
) {
    if matches!(font_dict.get(b"Subtype"), Some(CosObj::Name(st)) if st == b"Type3") {
        return;
    }
    if let Some(descendants) = font_dict
        .get(b"DescendantFonts")
        .and_then(|o| pdf.deref(o).ok())
        .and_then(|o| match o {
            CosObj::Array(a) => Some(a),
            _ => None,
        })
    {
        for child in descendants {
            if let Ok(CosObj::Dict(cd)) = pdf.deref(&child) {
                check_font_embedded(pdf, &cd, unembedded_fonts);
            }
        }
        return;
    }
    let has_file = font_dict
        .get(b"FontDescriptor")
        .and_then(|o| pdf.deref(o).ok())
        .and_then(|o| match o {
            CosObj::Dict(d) => Some(d),
            _ => None,
        })
        .is_some_and(|fd| {
            fd.get(b"FontFile").is_some()
                || fd.get(b"FontFile2").is_some()
                || fd.get(b"FontFile3").is_some()
        });
    if !has_file {
        let name = font_dict
            .get(b"BaseFont")
            .and_then(|o| match o {
                CosObj::Name(n) => Some(String::from_utf8_lossy(n).into_owned()),
                _ => None,
            })
            .unwrap_or_else(|| "unknown".into());
        unembedded_fonts.push(name);
    }
}

fn is_rgb_colorspace(pdf: &mut PdfContainer, cs: &CosObj) -> bool {
    match cs {
        CosObj::Name(n) => n == b"DeviceRGB" || n == b"CalRGB",
        CosObj::Array(arr) => {
            let Some(CosObj::Name(kind)) = arr.first() else {
                return false;
            };
            if kind == b"DeviceRGB" || kind == b"CalRGB" {
                return true;
            }
            if kind == b"ICCBased"
                && let Some(stream_ref) = arr.get(1)
                && let Ok(CosObj::Stream { dict, .. }) = pdf.deref(stream_ref)
            {
                return dict.get_int(b"N") == Some(3);
            }
            false
        }
        _ => false,
    }
}

fn inspect_page_content_stream(
    pdf: &mut PdfContainer,
    page_dict: &CosDict,
    page_num: usize,
    rgb_hits: &mut Vec<String>,
) -> Result<()> {
    let Some(contents_obj) = page_dict.get(b"Contents").cloned() else {
        return Ok(());
    };
    let mut streams = Vec::new();
    match pdf.deref(&contents_obj)? {
        CosObj::Stream { dict, data } => streams.push((dict, data)),
        CosObj::Array(arr) => {
            for item in arr {
                if let Ok(CosObj::Stream { dict, data }) = pdf.deref(&item) {
                    streams.push((dict, data));
                }
            }
        }
        _ => {}
    }
    for (dict, data) in streams {
        let Ok(decoded) =
            decode_stream_bytes_with_limit(&dict, &data, pdf.raw_bytes(), CONTENT_STREAM_LIMIT)
        else {
            continue;
        };
        if stream_uses_device_rgb_ops(&decoded) {
            rgb_hits.push(format!("page {page_num} content stream uses rg/RG"));
            break;
        }
    }
    Ok(())
}

/// Detect `rg`, `RG`, or `/DeviceRGB` operators outside PDF string literals in a content stream.
fn stream_uses_device_rgb_ops(stream: &[u8]) -> bool {
    let mut i = 0;
    let mut paren_depth = 0usize;
    let mut in_hex = false;
    while i < stream.len() {
        let b = stream[i];
        if paren_depth > 0 {
            if b == b'\\' {
                i += 2;
                continue;
            } else if b == b'(' {
                paren_depth += 1;
            } else if b == b')' {
                paren_depth -= 1;
            }
            i += 1;
            continue;
        }
        if in_hex {
            if b == b'>' {
                in_hex = false;
            }
            i += 1;
            continue;
        }
        if b == b'(' {
            paren_depth = 1;
            i += 1;
            continue;
        }
        if b == b'<' && stream.get(i + 1) != Some(&b'<') {
            in_hex = true;
            i += 1;
            continue;
        }
        if b == b'%' {
            while i < stream.len() && stream[i] != b'\n' && stream[i] != b'\r' {
                i += 1;
            }
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'/' {
            let start = i;
            i += 1;
            while i < stream.len()
                && !stream[i].is_ascii_whitespace()
                && !matches!(stream[i], b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'/' | b'%')
            {
                i += 1;
            }
            let tok = &stream[start..i];
            if tok == b"rg" || tok == b"RG" || tok == b"/DeviceRGB" {
                return true;
            }
            continue;
        }
        i += 1;
    }
    false
}

fn cos_f64(obj: &CosObj) -> Option<f64> {
    match obj {
        CosObj::Int(i) => Some(*i as f64),
        CosObj::Real(f) => Some(*f),
        _ => None,
    }
}

pub(crate) fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_cmyk_pdf(with_rgb: bool, with_alpha: bool) -> Vec<u8> {
        let mut doc = krilla::Document::new();
        let mut page = doc.start_page_with(krilla::page::PageSettings::from_wh(200.0, 200.0).unwrap());
        let mut s = page.surface();
        let mut pb = krilla::geom::PathBuilder::new();
        pb.push_rect(krilla::geom::Rect::from_xywh(10.0, 10.0, 80.0, 80.0).unwrap());
        let path = pb.finish().unwrap();
        let paint: krilla::paint::Paint = if with_rgb {
            krilla::color::rgb::Color::new(200, 40, 30).into()
        } else {
            krilla::color::cmyk::Color::new(0, 200, 220, 0).into()
        };
        let opacity = if with_alpha {
            krilla::num::NormalizedF32::new(0.5).unwrap()
        } else {
            krilla::num::NormalizedF32::ONE
        };
        s.set_fill(Some(krilla::paint::Fill {
            paint,
            opacity,
            rule: krilla::paint::FillRule::NonZero,
        }));
        s.draw_path(&path);
        s.finish();
        page.finish();
        doc.finish().unwrap()
    }

    fn minimal_cmyk_icc_bytes() -> Vec<u8> {
        // Minimal 128-byte ICC header with 'CMYK' signature for container-level unit tests.
        let mut icc = vec![0u8; 132];
        icc[0..4].copy_from_slice(&(132u32).to_be_bytes());
        icc[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
        icc[12..16].copy_from_slice(b"prtr");
        icc[16..20].copy_from_slice(b"CMYK");
        icc[20..24].copy_from_slice(b"XYZ ");
        icc[36..40].copy_from_slice(b"acsp");
        icc
    }

    #[test]
    fn stamps_and_validates_pdfx4_and_pdfx4p() {
        let base = minimal_cmyk_pdf(true, true);
        let mut container = PdfContainer::from_bytes(base.clone()).unwrap();
        let mut opts = PdfXStampOptions::with_defaults(PdfXStandard::X4, "Press Brochure");
        opts.icc_profile = Some(minimal_cmyk_icc_bytes());
        opts.bleed_pt = 8.5;
        stamp_pdf_x(&mut container, &opts).unwrap();
        let stamped = container
            .save_full_rewrite_with_version(PdfXStandard::X4.pdf_version())
            .unwrap();
        let report = inspect_pdf_x(&stamped, Some(PdfXStandard::X4)).unwrap();
        assert!(report.passed, "PDF/X-4 checks failed: {:?}", report.checks);
        assert!(report.has_embedded_icc);
        assert_eq!(report.declared_version.as_deref(), Some("PDF/X-4"));

        // PDF/X-4p uses external ICC reference instead of embedding.
        let mut c4p = PdfContainer::from_bytes(base).unwrap();
        let mut opts4p = PdfXStampOptions::with_defaults(PdfXStandard::X4p, "Press Brochure");
        opts4p.icc_profile = Some(minimal_cmyk_icc_bytes());
        opts4p.external_icc_url = Some("https://www.color.org/registry/JapanColor2001Coated.icc".into());
        stamp_pdf_x(&mut c4p, &opts4p).unwrap();
        let stamped4p = c4p
            .save_full_rewrite_with_version(PdfXStandard::X4p.pdf_version())
            .unwrap();
        let rep4p = inspect_pdf_x(&stamped4p, Some(PdfXStandard::X4p)).unwrap();
        assert!(rep4p.passed, "PDF/X-4p checks failed: {:?}", rep4p.checks);
        assert!(!rep4p.has_embedded_icc);
        assert!(rep4p.has_external_icc_ref);
    }

    #[test]
    fn enforces_pdfx1a_and_pdfx3_color_and_transparency_rules() {
        // Pure CMYK opaque passes PDF/X-1a.
        let clean = minimal_cmyk_pdf(false, false);
        let mut c1 = PdfContainer::from_bytes(clean).unwrap();
        let opts1 = PdfXStampOptions::with_defaults(PdfXStandard::X1a2001, "Flyer");
        stamp_pdf_x(&mut c1, &opts1).unwrap();
        let bytes1 = c1
            .save_full_rewrite_with_version(PdfXStandard::X1a2001.pdf_version())
            .unwrap();
        let rep1 = inspect_pdf_x(&bytes1, Some(PdfXStandard::X1a2001)).unwrap();
        assert!(rep1.passed, "clean PDF/X-1a failed: {:?}", rep1.checks);

        // RGB opaque fails PDF/X-1a colorspace_rule, passes PDF/X-3.
        let rgb_opaque = minimal_cmyk_pdf(true, false);
        let mut c_rgb = PdfContainer::from_bytes(rgb_opaque.clone()).unwrap();
        stamp_pdf_x(&mut c_rgb, &opts1).unwrap();
        let bytes_rgb = c_rgb
            .save_full_rewrite_with_version(PdfXStandard::X1a2001.pdf_version())
            .unwrap();
        let rep_rgb = inspect_pdf_x(&bytes_rgb, Some(PdfXStandard::X1a2001)).unwrap();
        assert!(!rep_rgb.passed);
        assert!(!rep_rgb.checks.iter().find(|c| c.id == "colorspace_rule").unwrap().passed);

        let mut c3 = PdfContainer::from_bytes(rgb_opaque).unwrap();
        let opts3 = PdfXStampOptions::with_defaults(PdfXStandard::X32002, "Catalog");
        stamp_pdf_x(&mut c3, &opts3).unwrap();
        let bytes3 = c3
            .save_full_rewrite_with_version(PdfXStandard::X32002.pdf_version())
            .unwrap();
        let rep3 = inspect_pdf_x(&bytes3, Some(PdfXStandard::X32002)).unwrap();
        assert!(rep3.passed, "opaque RGB PDF/X-3 failed: {:?}", rep3.checks);

        // Transparent fails PDF/X-3 transparency_rule.
        let alpha_pdf = minimal_cmyk_pdf(false, true);
        let mut c3_bad = PdfContainer::from_bytes(alpha_pdf).unwrap();
        stamp_pdf_x(&mut c3_bad, &opts3).unwrap();
        let bytes3_bad = c3_bad
            .save_full_rewrite_with_version(PdfXStandard::X32002.pdf_version())
            .unwrap();
        let rep3_bad = inspect_pdf_x(&bytes3_bad, Some(PdfXStandard::X32002)).unwrap();
        assert!(!rep3_bad.passed);
        assert!(!rep3_bad.checks.iter().find(|c| c.id == "transparency_rule").unwrap().passed);
    }
}
