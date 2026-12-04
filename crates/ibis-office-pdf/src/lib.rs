// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/235)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! GPUI PDF viewer state and rendering bridge over [`ibis_pdf`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use gpui_kit::{App, Bounds, Pixels, Point, RenderImage, TextSystem, Window, px, size};
use ibis_ofd::OfdContainer;
use ibis_xps::XpsContainer;
use ibis_pdf::interpret::{FontResolver, interpret_page_scene_with_font_resolver};
use ibis_pdf::scene::{PageInfo, PageScene, collect_pages};
use ibis_pdf::signature::{DssSummary, SignatureRecord, TimestampEvidence, inspect_signature_evidence};
use ibis_pdf::{PdfContainer, Result};

pub mod editor;
mod font_resolver;
pub mod render;
pub mod markdown;
pub mod docx;
mod docx_tags;
pub mod text;
#[cfg(feature = "ocr")]
pub mod ocr;
pub use editor::PdfDocument;
/// How a page's text is laid out by the Markdown and text exports (`--text-layout`).
pub use ibis_pdf::text_layout::TextLayout;

enum ViewerSource {
    Empty,
    Pdf(Arc<Mutex<PdfContainer>>),
    Ofd(Arc<OfdContainer>),
    Xps(Arc<XpsContainer>),
    Xdw(Arc<ibis_xdw::XdwContainer>),
    Vsdx(Arc<ibis_vsdx::VsdxContainer>),
}

/// A character of the document: the page and its place in the page's text (the order the text is in the file).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub page: usize,
    pub index: usize,
}

/// The text picked with the pointer: from where the press was to where the pointer is (either may come first).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Pos,
    pub focus: Pos,
}

impl Selection {
    pub fn ordered(self) -> (Pos, Pos) {
        (self.anchor.min(self.focus), self.anchor.max(self.focus))
    }
}

/// A place the search found: the page and the characters `[start, end)` of its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FindMatch {
    pub page: usize,
    pub start: usize,
    pub end: usize,
}

/// Viewer state for an open PDF or OFD document (lazy page scene & GPU image cache).
pub struct PdfViewerState {
    source: ViewerSource,
    pub pages: Vec<PageInfo>,
    pub signatures: Vec<SignatureRecord>,
    dss: DssSummary,
    ofd_signature_status: Option<String>,
    scene_cache: HashMap<usize, Arc<PageScene>>,
    image_cache: HashMap<(usize, usize), Option<Arc<RenderImage>>>,
    pub zoom: f32,
    pub current_page: usize,
    /// The text picked, if any (it is looked at and copied; the file is not changed).
    pub selection: Option<Selection>,
    /// The places the last search found, and the one shown.
    pub find_matches: Vec<FindMatch>,
    pub find_current: Option<usize>,
    /// The text the places were looked for by.
    pub find_query: String,
    /// Whether some page has text (a picked, copied, searched document): found by reading the pages once, and remembered (`has_text`).
    text_found: Option<bool>,
    /// System font resolver backed by GPUI's [`TextSystem`] for non-embedded PDF fonts.
    font_resolver: Option<FontResolver>,
    /// `ibis_office_render::shape_view::fonts_generation()` at the time `scene_cache` was populated.
    fonts_generation: u64,
}

fn timestamp_line(timestamp: &TimestampEvidence) -> String {
    use ibis_office_shell::i18n::{format, text};
    use ibis_pdf::signature::TimestampStatus;
    let key = match timestamp.status {
        TimestampStatus::Matches => "shell.signature.pdf.timestamp-match",
        TimestampStatus::ImprintMismatch => "shell.signature.pdf.timestamp-imprint",
        TimestampStatus::SignatureMismatch => "shell.signature.pdf.timestamp-signature",
        TimestampStatus::InvalidSigner => "shell.signature.pdf.timestamp-signer",
        TimestampStatus::Malformed => "shell.signature.pdf.timestamp-malformed",
        TimestampStatus::Unsupported => "shell.signature.pdf.timestamp-unsupported",
        TimestampStatus::Future => "shell.signature.pdf.timestamp-future",
    };
    let result = text(key);
    match &timestamp.generation_time {
        Some(time) => format("shell.signature.pdf.timestamp-time", &[("time", time), ("result", &result)]),
        None => format("shell.signature.pdf.timestamp", &[("result", &result)]),
    }
}

impl PdfViewerState {
    /// Empty viewer state used as a non-panicking placeholder while loading.
    pub fn empty() -> Self {
        Self {
            source: ViewerSource::Empty,
            pages: Vec::new(),
            signatures: Vec::new(),
            dss: DssSummary::default(),
            ofd_signature_status: None,
            scene_cache: HashMap::new(),
            image_cache: HashMap::new(),
            zoom: 1.0,
            current_page: 0,
            selection: None,
            find_matches: Vec::new(),
            find_current: None,
            find_query: String::new(),
            text_found: None,
            font_resolver: None,
            fonts_generation: ibis_office_render::shape_view::fonts_generation(),
        }
    }

    /// Attach a GPUI [`TextSystem`] so non-embedded PDF fonts can resolve system/installed fallback fonts.
    pub fn set_text_system(&mut self, text_system: Arc<TextSystem>) {
        self.font_resolver = Some(font_resolver::build_font_resolver(text_system));
        self.fonts_generation = ibis_office_render::shape_view::fonts_generation();
        self.scene_cache.clear();
        self.image_cache.clear();
    }

    /// Open a PDF or OFD container, resolving page metadata and signature counts
    /// without eagerly interpreting page content streams.
    pub fn open(bytes: impl Into<Arc<[u8]>>) -> Result<Self> {
        let raw: Arc<[u8]> = bytes.into();
        if ibis_xdw::is_xdw(&raw) {
            let xdw = ibis_xdw::XdwContainer::from_bytes(raw.clone())?;
            return Ok(Self {
                pages: xdw.page_infos(),
                source: ViewerSource::Xdw(Arc::new(xdw)),
                ..Self::empty()
            });
        }
        if ibis_ofd::is_ofd(&raw) {
            let ofd = OfdContainer::from_bytes(raw).map_err(|e| ibis_pdf::Error::new(e.to_string()))?;
            let pages = ofd.page_infos();
            let ofd_signature_status = ofd.signature_summary().map(|(n, outcome)| signature_text(n, Some(outcome)));
            return Ok(Self {
                source: ViewerSource::Ofd(Arc::new(ofd)),
                pages,
                ofd_signature_status,
                ..Self::empty()
            });
        }
        if ibis_xps::is_xps(&raw) {
            let xps = XpsContainer::from_bytes(raw).map_err(|e| ibis_pdf::Error::new(e.to_string()))?;
            let pages = xps.page_infos();
            let sigs = xps.signature_count();
            let ofd_signature_status = (sigs > 0).then(|| signature_text(sigs, None));
            return Ok(Self {
                source: ViewerSource::Xps(Arc::new(xps)),
                pages,
                ofd_signature_status,
                ..Self::empty()
            });
        }
        if ibis_vsdx::is_vsdx(&raw) {
            let visio = ibis_vsdx::VsdxContainer::from_bytes(raw)?;
            return Ok(Self {
                pages: visio.page_infos(),
                source: ViewerSource::Vsdx(Arc::new(visio)),
                ..Self::empty()
            });
        }
        let mut container = PdfContainer::from_bytes(raw)?;
        let pages = collect_pages(&mut container)?;
        let inspection = inspect_signature_evidence(&mut container, &[], None)?;
        Ok(Self {
            source: ViewerSource::Pdf(Arc::new(Mutex::new(container))),
            pages,
            signatures: inspection.signatures,
            dss: inspection.dss,
            ..Self::empty()
        })
    }

    pub fn is_xdw(&self) -> bool {
        matches!(self.source, ViewerSource::Xdw(_))
    }

    pub fn is_vsdx(&self) -> bool {
        matches!(self.source, ViewerSource::Vsdx(_))
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// Whether any page has a character that can be picked: the pages are read in order until one is found, and the answer is remembered (a
    /// scanned document of images has none: its Select all and Find stay grey).
    /// On mobile, avoid synchronously interpreting every page during UI menu/bar builds; check cached pages and page 0 only.
    pub fn has_text(&mut self) -> bool {
        if let Some(found) = self.text_found {
            return found;
        }
        if self.scene_cache.values().any(|s| !s.text_index.chars.is_empty()) {
            self.text_found = Some(true);
            return true;
        }
        let limit = if cfg!(any(target_os = "android", target_os = "ios")) {
            self.pages.len().min(1)
        } else {
            self.pages.len()
        };
        let found = (0..limit).any(|page| !self.text_index(page).text_index.chars.is_empty());
        self.text_found = Some(found);
        found
    }

    /// Signature evidence for the PDF, OFD, or XPS viewer.
    pub fn signature_report_text(&self) -> Option<String> {
        use ibis_office_shell::i18n::{format, text};
        let mut lines: Vec<String> = Vec::new();
        match &self.source {
            ViewerSource::Pdf(_) if !self.signatures.is_empty() => {
                for (i, record) in self.signatures.iter().enumerate() {
                    let result = match &record.status {
                        ibis_pdf::signature::ByteRangeStatus::CoversWholeFile => text("shell.signature.result.pdf-whole").to_string(),
                        ibis_pdf::signature::ByteRangeStatus::CoversRevisionWithSubsequentUpdates { revision, changed_objects } => {
                            format("shell.signature.result.pdf-later", &[("revision", revision), ("count", &changed_objects.len())])
                        }
                        ibis_pdf::signature::ByteRangeStatus::InvalidOrUnaligned => text("shell.signature.result.pdf-invalid").to_string(),
                    };
                    lines.push(format("shell.signature.report.head", &[("n", &(i + 1)), ("part", &record.field_name), ("result", &result)]));
                    if let Some(name) = &record.signer_name {
                        lines.push(format("shell.signature.report.pdf-signer", &[("name", name)]));
                    }
                    if let Some(reason) = &record.reason {
                        lines.push(format("shell.signature.report.pdf-reason", &[("reason", reason)]));
                    }
                    if let Some(filter) = &record.sub_filter {
                        let name = match filter {
                            ibis_pdf::signature::SubFilter::AdbePkcs7Detached => "adbe.pkcs7.detached".to_string(),
                            ibis_pdf::signature::SubFilter::AdbePkcs7Sha1 => "adbe.pkcs7.sha1".to_string(),
                            ibis_pdf::signature::SubFilter::EtsiCadesDetached => "ETSI.CAdES.detached".to_string(),
                            ibis_pdf::signature::SubFilter::EtsiRfc3161 => "ETSI.RFC3161".to_string(),
                            ibis_pdf::signature::SubFilter::Other(other) => other.clone(),
                        };
                        lines.push(format("shell.signature.report.pdf-format", &[("name", &name)]));
                    }
                    use ibis_pdf::signature::{CmsInspection, CmsSignerStatus};
                    if let Some(timestamp) = &record.document_timestamp {
                        lines.push(timestamp_line(timestamp));
                    }
                    let cms_result = match &record.cms {
                        CmsInspection::Unsupported if record.document_timestamp.is_some() => None,
                        CmsInspection::Unsupported => Some("shell.signature.pdf.cms.unsupported"),
                        CmsInspection::InvalidByteRange => Some("shell.signature.pdf.cms.range"),
                        CmsInspection::Malformed => Some("shell.signature.pdf.cms.malformed"),
                        CmsInspection::Signers(signers) => {
                            for (index, signer) in signers.iter().enumerate() {
                                let key = match signer.status {
                                    CmsSignerStatus::MatchesEmbeddedKey => "shell.signature.pdf.cms.match",
                                    CmsSignerStatus::ContentDigestMismatch => "shell.signature.pdf.cms.digest-mismatch",
                                    CmsSignerStatus::SignatureMismatch => "shell.signature.pdf.cms.signature-mismatch",
                                    CmsSignerStatus::MissingOrAmbiguousCertificate => "shell.signature.pdf.cms.certificate",
                                    CmsSignerStatus::Unsupported => "shell.signature.pdf.cms.unsupported",
                                    CmsSignerStatus::Malformed => "shell.signature.pdf.cms.malformed",
                                };
                                lines.push(format("shell.signature.pdf.cms.signer", &[
                                    ("n", &(index + 1)),
                                    ("signature", &signer.signature_name.map_or(signer.signature_oid.as_str(), |name| name)),
                                    ("digest", &signer.digest_name.map_or(signer.digest_oid.as_str(), |name| name)), ("result", &text(key)),
                                ]));
                                if let Some(timestamp) = &signer.timestamp {
                                    lines.push(timestamp_line(timestamp));
                                }
                            }
                            None
                        }
                    };
                    if let Some(key) = cms_result {
                        lines.push(format("shell.signature.pdf.cms.summary", &[("result", &text(key))]));
                    }
                }
                if self.dss.present {
                    lines.push(format("shell.signature.pdf.dss", &[
                        ("certificates", &self.dss.certificates),
                        ("crls", &self.dss.crls),
                        ("ocsp", &self.dss.ocsp_responses),
                    ]));
                    if self.dss.unreadable {
                        lines.push(text("shell.signature.pdf.dss-unreadable").to_string());
                    }
                }
                lines.push(String::new());
                lines.push(text("shell.signature.report.pdf-notice").to_string());
            }
            ViewerSource::Ofd(ofd) if !ofd.signature_verifications().is_empty() => {
                use ibis_ofd::OfdSignatureCryptoResult as Crypto;
                for (i, v) in ofd.signature_verifications().iter().enumerate() {
                    let result = if !v.all_references_ok() || v.crypto == Crypto::Invalid {
                        text("shell.signature.result.mismatch")
                    } else if v.crypto == Crypto::Valid {
                        text("shell.signature.result.consistent")
                    } else {
                        text("shell.signature.result.uninspectable")
                    };
                    lines.push(format("shell.signature.report.head", &[("n", &(i + 1)), ("part", &v.id), ("result", &result)]));
                    if let Some(signer) = &v.subject_cn {
                        lines.push(format("shell.signature.report.signer", &[("name", signer)]));
                    }
                    let value = match &v.crypto {
                        Crypto::Valid => text("shell.signature.check.match").to_string(),
                        Crypto::Invalid => text("shell.signature.check.mismatch").to_string(),
                        Crypto::NoPublicKey => format("shell.signature.check.uninspectable", &[("reason", &text("shell.signature.reason.no-key"))]),
                        Crypto::Malformed(_) => format("shell.signature.check.uninspectable", &[("reason", &text("shell.signature.reason.bad-key"))]),
                        Crypto::Unsupported(what) => format("shell.signature.check.unsupported", &[("what", what)]),
                    };
                    lines.push(format("shell.signature.report.value", &[("state", &value)]));
                    lines.push(format("shell.signature.report.digests", &[("matched", &v.references_ok), ("total", &v.references_total)]));
                    lines.push(format("shell.signature.report.ofd-algorithms", &[("sig", &v.sig_algorithm), ("check", &v.check_algorithm)]));
                }
                lines.push(String::new());
                lines.push(text("shell.signature.report.notice").to_string());
            }
            ViewerSource::Xps(xps) if xps.signature_count() > 0 => {
                lines.push(format("shell.signature.report.xps-count", &[("count", &xps.signature_count())]));
                lines.push(String::new());
                lines.push(text("shell.signature.report.notice").to_string());
            }
            _ => return None,
        }
        Some(lines.join("\n"))
    }

    pub(crate) fn has_pdf_signature_artifacts(&self) -> bool {
        matches!(self.source, ViewerSource::Pdf(_)) && !self.signatures.is_empty()
    }

    pub(crate) fn inspect_signature_artifacts(&self) -> ibis_formats::pki::Inspection {
        use ibis_formats::pki::{Artifact, inspect_artifacts};

        let signatures = self.signatures.iter().take(8).filter(|signature| {
            !signature.cms_bytes.is_empty() && signature.cms_bytes.len() <= 1024 * 1024
        }).map(|signature| Artifact {
            source: format!("PDF /Contents · {}", signature.field_name),
            name: "signature.cms",
            bytes: signature.cms_bytes.clone(),
            zero_padded: true,
        });
        let mut incomplete = self.signatures.len() > 8
            || self.signatures.iter().take(8).any(|signature| signature.cms_bytes.len() > 1024 * 1024);
        let mut evidence = Vec::new();
        if let ViewerSource::Pdf(pdf) = &self.source
            && let Ok(mut pdf) = pdf.lock()
        {
            let dss = ibis_pdf::signature_artifacts::read_dss_documents(&mut pdf);
            let attachments = ibis_pdf::signature_artifacts::read_trust_list_attachments(&mut pdf);
            incomplete |= dss.incomplete || attachments.incomplete;
            let attachments = attachments.documents.into_iter().filter(|document| {
                ibis_formats::pki::looks_like_trust_list(&document.bytes)
            });
            evidence.extend(dss.documents.into_iter().chain(attachments).map(|document| Artifact {
                source: document.source,
                name: match document.extension {
                    "cer" => "dss.cer",
                    "crl" => "dss.crl",
                    "xml" => "trust-list.xml",
                    _ => "dss.ors",
                },
                bytes: document.bytes,
                zero_padded: false,
            }));
        }
        let mut report = inspect_artifacts(signatures.chain(evidence));
        if incomplete {
            report.warnings.push(ibis_office_shell::i18n::text("structured-preview.pki-artifacts-incomplete").to_string());
        }
        report
    }

    pub fn signature_status_text(&self) -> Option<String> {
        if let Some(status) = &self.ofd_signature_status {
            return Some(status.clone());
        }
        if self.signatures.is_empty() {
            None
        } else {
            Some(signature_text(self.signatures.len(), None))
        }
    }

    /// Lazily interpret and cache `page_index`.
    pub fn page_scene(&mut self, page_index: usize) -> Result<Arc<PageScene>> {
        if let Some(scene) = self.scene_cache.get(&page_index) {
            return Ok(scene.clone());
        }
        let scene = match &self.source {
            ViewerSource::Empty => return Err(ibis_pdf::Error::new("empty pdf viewer")),
            ViewerSource::Pdf(container) => {
                #[cfg(target_os = "android")]
                {
                    let container = Arc::clone(container);
                    let font_resolver = self.font_resolver.clone();
                    let scene = std::thread::Builder::new()
                        .name("pdf-interpret".into())
                        .stack_size(8 * 1024 * 1024)
                        .spawn(move || {
                            let mut guard = container.lock().expect("pdf container lock poisoned");
                            interpret_page_scene_with_font_resolver(
                                &mut guard,
                                page_index,
                                font_resolver.as_ref(),
                            )
                        })
                        .map_err(|e| ibis_pdf::Error::new(format!("failed to spawn pdf worker: {e}")))?
                        .join()
                        .map_err(|_| ibis_pdf::Error::new("pdf page interpretation panicked"))??;
                    Arc::new(scene)
                }
                #[cfg(not(target_os = "android"))]
                {
                    let mut guard = container.lock().expect("pdf container lock poisoned");
                    Arc::new(interpret_page_scene_with_font_resolver(
                        &mut guard,
                        page_index,
                        self.font_resolver.as_ref(),
                    )?)
                }
            }
            ViewerSource::Ofd(ofd) => Arc::new(
                ofd.interpret_page_scene(page_index)
                    .map_err(|e| ibis_pdf::Error::new(e.to_string()))?,
            ),
            ViewerSource::Vsdx(visio) => {
                self.scene_or_error(visio.interpret_page_scene(page_index), page_index, "vsdx.page-error")?
            }
            ViewerSource::Xdw(xdw) => {
                self.scene_or_error(xdw.interpret_page_scene(page_index), page_index, "xdw.page-error")?
            }
            ViewerSource::Xps(xps) => Arc::new(
                xps.interpret_page_scene(page_index)
                    .map_err(|e| ibis_pdf::Error::new(e.to_string()))?,
            ),
        };
        if !scene.text_index.chars.is_empty() {
            self.text_found = Some(true);
        }
        let max_cached = if self.is_xdw() || self.is_vsdx() || cfg!(any(target_os = "android", target_os = "ios", target_family = "wasm")) {
            4
        } else {
            8
        };
        if self.scene_cache.len() >= max_cached {
            // Bound retained page scenes and decoded images in long documents,
            // evicting pages farthest from `page_index` so visible pages stay cached.
            let keep = max_cached.saturating_sub(1);
            let mut pages: Vec<usize> = self.scene_cache.keys().copied().collect();
            pages.sort_by_key(|&p| p.abs_diff(page_index));
            for evicted in pages.into_iter().skip(keep) {
                self.scene_cache.remove(&evicted);
                self.image_cache.retain(|&(p, _), _| p != evicted);
            }
        }
        self.scene_cache.insert(page_index, scene.clone());
        Ok(scene)
    }

    /// Run NDLOCR-Lite on `page_index` when it has no extractable text (or `force` is `true`)
    /// and update the cached [`PageScene`] text index so selection, search, and copy work.
    #[cfg(feature = "ocr")]
    pub fn apply_ocr_to_page(
        &mut self,
        page_index: usize,
        engine: &mut ibis_ocr::engine::NdlOcrEngine,
        force: bool,
    ) -> Result<bool> {
        let scene = self.page_scene(page_index)?;
        if !force && !scene.text_index.chars.is_empty() {
            return Ok(false);
        }
        let text_index = crate::ocr::ocr_page_scene(engine, &scene, force)
            .map_err(|e| ibis_pdf::Error::new(e.to_string()))?;
        if text_index.chars.is_empty() {
            return Ok(false);
        }
        let mut updated = (*scene).clone();
        updated.text_index = text_index;
        self.scene_cache.insert(page_index, Arc::new(updated));
        self.text_found = Some(true);
        Ok(true)
    }

    fn scene_or_error(
        &self,
        scene: Result<PageScene>,
        page_index: usize,
        error_key: &str,
    ) -> Result<Arc<PageScene>> {
        let error = match scene {
            Ok(scene) => return Ok(Arc::new(scene)),
            Err(error) => error,
        };
        let Some(info) = self.pages.get(page_index).cloned() else {
            return Err(error);
        };
        let title = ibis_office_shell::i18n::text(error_key).to_string();
        let display_list = [(title, 40.0), (error.to_string(), 60.0)]
            .into_iter()
            .map(|(text, y)| ibis_pdf::DisplayCmd::DrawGlyphRun {
                text,
                origin: (24.0, y),
                font_size: 12.0,
                rgba: [80, 80, 80, 255],
            })
            .collect();
        Ok(Arc::new(PageScene { info, display_list, text_index: Default::default() }))
    }

    /// The page's text with the place of each character (empty when a page cannot be read).
    fn text_index(&mut self, page: usize) -> Arc<PageScene> {
        self.page_scene(page).unwrap_or_else(|_| {
            let info = self.pages.get(page).cloned().expect("a page of the document");
            Arc::new(PageScene { info, display_list: Vec::new(), text_index: Default::default() })
        })
    }

    /// The character at the point of a page (in page points), the nearest when none is under it.
    pub fn hit(&mut self, page: usize, x: f32, y: f32) -> Option<Pos> {
        if page >= self.pages.len() {
            return None;
        }
        let scene = self.text_index(page);
        scene.text_index.hit(x, y).map(|index| Pos { page, index })
    }

    /// The characters of the selection on `page`: the first and the last (both picked).
    pub fn selected_range(&mut self, page: usize) -> Option<(usize, usize)> {
        let (a, b) = self.selection?.ordered();
        if page < a.page || page > b.page {
            return None;
        }
        let len = self.text_index(page).text_index.chars.len();
        if len == 0 {
            return None;
        }
        let first = if page == a.page { a.index } else { 0 };
        let last = if page == b.page { b.index } else { len - 1 };
        Some((first.min(len - 1), last.min(len - 1)))
    }

    /// The text of the selection, a line break between lines and a blank line between pages.
    pub fn selected_text(&mut self) -> String {
        let Some(sel) = self.selection else { return String::new() };
        let (a, b) = sel.ordered();
        let mut parts = Vec::new();
        for page in a.page..=b.page.min(self.pages.len().saturating_sub(1)) {
            if let Some((first, last)) = self.selected_range(page) {
                parts.push(self.text_index(page).text_index.text_between(first, last));
            }
        }
        parts.join("\n\n")
    }

    /// Everything on the pages is picked.
    pub fn select_all(&mut self) {
        let (mut first, mut last) = (None, None);
        for page in 0..self.pages.len() {
            let n = self.text_index(page).text_index.chars.len();
            if n > 0 {
                first.get_or_insert(Pos { page, index: 0 });
                last = Some(Pos { page, index: n - 1 });
            }
        }
        self.selection = first.zip(last).map(|(anchor, focus)| Selection { anchor, focus });
    }

    /// Look for `query` on every page (without regard to case): the places are kept in the order of the pages. No place is the current one.
    pub fn run_find(&mut self, query: &str) {
        self.find_matches.clear();
        self.find_current = None;
        if query.is_empty() {
            return;
        }
        let vsdx = self.is_vsdx();
        for page in 0..self.pages.len() {
            let scene = self.text_index(page);
            let text = &scene.text_index;
            let found = if vsdx {
                text.find_with_continuation(query, false, |i| {
                    let previous = text.chars[i - 1].stream_op_index;
                    let current = text.chars[i].stream_op_index;
                    previous == current
                        || (previous + 1 == current
                            && matches!(
                                scene.display_list.get(current),
                                Some(ibis_pdf::DisplayCmd::DrawStyledGlyphRun {
                                    continues_text: true,
                                    ..
                                })
                            ))
                })
            } else {
                text.find(query, false)
            };
            self.find_matches.extend(found.into_iter().map(|(start, end)| FindMatch { page, start, end }));
        }
    }

    /// The next (or the previous) place the search found, round the end; the index of it.
    pub fn step_find(&mut self, forward: bool) -> Option<usize> {
        let n = self.find_matches.len();
        if n == 0 {
            return None;
        }
        let next = match (self.find_current, forward) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        };
        self.find_current = Some(next);
        Some(next)
    }

    /// The box of a character of a page, in page points.
    pub fn char_rect(&mut self, page: usize, index: usize) -> Option<ibis_pdf::PdfRect> {
        self.text_index(page).text_index.chars.get(index).map(|c| c.rect_pt)
    }

    /// Paint a single page at `origin` using `scale` (pixels per PDF point).
    pub fn paint_page(
        &mut self,
        page_index: usize,
        origin: Point<Pixels>,
        scale: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<()> {
        let current_gen = ibis_office_render::shape_view::fonts_generation();
        if self.font_resolver.is_none() {
            self.set_text_system(cx.text_system().clone());
        } else if self.fonts_generation != current_gen {
            self.fonts_generation = current_gen;
            self.scene_cache.clear();
            self.image_cache.clear();
        }
        let scene = self.page_scene(page_index)?;
        let bounds = Bounds::new(
            origin,
            size(
                px(scene.info.crop_box.width() * scale),
                px(scene.info.crop_box.height() * scale),
            ),
        );
        render::paint_page_scene(
            page_index,
            &scene,
            bounds,
            scale,
            &mut self.image_cache,
            window,
            cx,
        );
        Ok(())
    }
}

/// The status bar's words for `n` signatures (and for an OFD's, what they were found to be).
fn signature_text(n: usize, outcome: Option<ibis_ofd::SignatureOutcome>) -> String {
    use ibis_ofd::SignatureOutcome;
    use ibis_office_shell::i18n::format;
    let id = match outcome {
        None => "shell.pdf.signatures",
        Some(SignatureOutcome::Mismatch) => "shell.pdf.signatures-mismatch",
        Some(SignatureOutcome::Verified) => "shell.pdf.signatures-verified",
        Some(SignatureOutcome::DigestsMatch) => "shell.pdf.signatures-digests",
    };
    format(id, &[("count", &n)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_formats::ibis_ooxml::zip::{EntryMeta, Writer};

    /// The characters of a run of an XPS each have a box of their own along it (a drag picks the ones it passes).
    #[test]
    fn the_characters_of_an_xps_run_are_apart() {
        let mut w = Writer::new();
        let meta = EntryMeta::default();
        w.add("FixedDocSeq.fdseq", meta, br#"<?xml version="1.0" encoding="utf-8"?><FixedDocumentSequence xmlns="http://schemas.microsoft.com/xps/2005/06"><DocumentReference Source="Documents/1/FixedDoc.fdoc"/></FixedDocumentSequence>"#).unwrap();
        w.add("Documents/1/FixedDoc.fdoc", meta, br#"<?xml version="1.0" encoding="utf-8"?><FixedDocument xmlns="http://schemas.microsoft.com/xps/2005/06"><PageContent Source="Pages/1.fpage"/></FixedDocument>"#).unwrap();
        w.add("Documents/1/Pages/1.fpage", meta, r##"<?xml version="1.0" encoding="utf-8"?><FixedPage Width="793.7" Height="1122.5" xmlns="http://schemas.microsoft.com/xps/2005/06"><Glyphs OriginX="50" OriginY="80" FontRenderingEmSize="16" Fill="#FF112233" UnicodeString="XPSテスト"/></FixedPage>"##.as_bytes()).unwrap();
        let mut viewer = PdfViewerState::open(w.finish().unwrap()).unwrap();
        let xs: Vec<f32> = (0..6).filter_map(|i| viewer.char_rect(0, i)).map(|r| r.x0).collect();
        assert_eq!(xs.len(), 6);
        assert!(xs.windows(2).all(|p| p[1] > p[0]), "{xs:?}");
    }

    #[test]
    fn scene_cache_evicts_distant_pages() {
        let mut w = Writer::new();
        let meta = EntryMeta::default();
        w.add("FixedDocSeq.fdseq", meta, br#"<?xml version="1.0" encoding="utf-8"?><FixedDocumentSequence xmlns="http://schemas.microsoft.com/xps/2005/06"><DocumentReference Source="Documents/1/FixedDoc.fdoc"/></FixedDocumentSequence>"#).unwrap();
        let mut fdoc = String::from(r#"<?xml version="1.0" encoding="utf-8"?><FixedDocument xmlns="http://schemas.microsoft.com/xps/2005/06">"#);
        for i in 1..=10 {
            fdoc.push_str(&format!(r#"<PageContent Source="Pages/{i}.fpage"/>"#));
            w.add(
                &format!("Documents/1/Pages/{i}.fpage"),
                meta,
                format!(r##"<?xml version="1.0" encoding="utf-8"?><FixedPage Width="595" Height="842" xmlns="http://schemas.microsoft.com/xps/2005/06"><Glyphs OriginX="50" OriginY="80" FontRenderingEmSize="16" Fill="#FF112233" UnicodeString="Page {i}"/></FixedPage>"##).as_bytes(),
            ).unwrap();
        }
        fdoc.push_str("</FixedDocument>");
        w.add("Documents/1/FixedDoc.fdoc", meta, fdoc.as_bytes()).unwrap();
        let mut viewer = PdfViewerState::open(w.finish().unwrap()).unwrap();
        for p in 0..10 {
            viewer.image_cache.insert((p, 0), None);
            viewer.page_scene(p).unwrap();
        }
        assert!(viewer.scene_cache.len() <= 8);
        assert!(viewer.scene_cache.contains_key(&9));
        assert!(!viewer.image_cache.contains_key(&(0, 0)));
    }
}

#[cfg(test)]
mod vsdx_search_tests {
    use super::*;

    #[test]
    fn find_spans_wrapped_visio_text_but_does_not_join_separate_labels() {
        let bytes = include_bytes!("../../ibis-vsdx/tests/fixtures/07-zh-flowchart.vsdx");
        let mut viewer = PdfViewerState::open(bytes.as_slice()).unwrap();
        viewer.run_find("转正答辩通过？");
        let [found] = viewer.find_matches.as_slice() else {
            panic!("expected one result across the wrapped line");
        };
        let (page, start, end) = (found.page, found.start, found.end);
        assert_eq!(end - start, 7);
        let first = viewer.char_rect(page, start).unwrap();
        let last = viewer.char_rect(page, end - 1).unwrap();
        assert!(first.y1 < last.y0);
        assert!(viewer.page_scene(page).unwrap().text_index.plain_text().contains("？辅导"));
        viewer.run_find("？辅导");
        assert!(viewer.find_matches.is_empty());
    }
}
