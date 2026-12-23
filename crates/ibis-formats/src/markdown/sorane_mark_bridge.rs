// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Integration bridge between `soraneDocs` and crates.io `sorane-mark` 0.10.3 + `sorane-gov-xml` 0.5.0.
//!
//! Keeps OOXML roundtrip paths isolated while sharing:
//! 1. Direct Markdown -> standalone HTML5 rendering (`render_markdown_to_html` via `Renderer::render_with_extensions` + `GovXmlFenceRenderer` + `standalone_html_from_document`).
//! 2. Unified publication edition selection (`select_publication_markdown_with_options`, `preprocess_publication_edition`
//!    using `EditionContainerMode::PreserveAuthoring` and `ResolveOptions::expand_front_matter_vars`).
//! 3. Host-agnostic asset resolution (`resolve_document_assets` with native `FsAssetResolver` / wasm `MemoryAssetResolver`).
//! 4. Unified declarative fence routing (`fence_routing`) & structured block IR (`render_fence_blocks` + `GovDocument`).
//! 5. Browser HTML / plain mockup PNG delegation (`render_browser_fence`) with `annotate=true` spec pins.
//! 6. CriticMarkup extraction, Typst / WebPub manifest export, Japanese typesetting profiles, source map, spec graph/diff, and project config discovery.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::OnceLock;

use base64::Engine as _;
use sorane_gov_xml::{FormatRegistry as GovXmlRegistry, GovDocument, GovXmlFenceRenderer};
#[cfg(not(target_family = "wasm"))]
use sorane_mark::{FsAssetResolver, ThemeTokenSource, discover_project_config};
use sorane_mark::{
    AssetResolver, ChunkOptions, CriticMarkup, Diagnostic, Heading, HeadingIds, LintOptions,
    Metadata, RenderExtensions, RenderOptions, Renderer, ResolveOptions, StandaloneOptions, Theme,
    build_spec_graph, chunk, diff_specs, export_ai_markdown, export_typst, extract_critic_markup,
    fence_capabilities, fix_lint, generate_llms_full_txt_from_exported, generate_llms_txt,
    generate_webpub_manifest, lint, llms_entry_from_source, lookup_fence_spec, render_fence,
    render_fence_blocks, render_fence_blocks_with_theme, render_fence_svg,
    render_fence_svg_with_theme, render_fence_with_theme, resolve_document_assets,
    resolve_markdown, sarif_log, source_map, standalone_html_from_document,
};
pub use sorane_mark::typesetting::{
    Font as TypesettingFont, Grid as TypesettingGrid, Profile as TypesettingProfile,
    Settings as TypesettingSettings,
};
pub use sorane_mark::{
    AiMarkdownDocument, AiMarkdownOptions, AppliedFix, Audience, CriticChange, CriticChangeKind,
    DocumentSourceMap, EditionContainerMode, FenceBlock, FenceBlockDocument, FenceCapabilities,
    FenceInline, FenceOutputKind, FenceTableCell, FixReport, LintIssue, LintProfile, LintReport,
    LintSeverity, LintSummary, LlmsEntry, LlmsOptions, ManualProfile, PublicationConfig,
    PublicationEntry, RuleLevel, SourceBlock, SourceBlockKind, SpecDiffReport, SpecGraph,
    TypstExportOptions, WritingMode, estimate_tokens,
};

pub(super) const MARKER: &str = "__sorane_mark__";
pub(super) const LEGACY_BROWSER_MARKER: &str = "__browser_html__";

/// Metadata for an extension-provided Markdown fence (such as `sorane-gov-xml`) shared with
/// editor LSP completion and hover tooling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionFenceSpec {
    pub language: &'static str,
    pub provider: &'static str,
    pub summary: &'static str,
    pub attributes: &'static [(&'static str, &'static str)],
}

const GOV_XML_FENCE_ATTRS: &[(&str, &str)] = &[
    ("layout=table", "Render structured metadata and record tables (default)"),
    ("layout=svg", "Render a summary SVG card"),
    ("layout=markdown", "Render extracted Markdown summary"),
    ("layout=source", "Show original XML source only"),
    ("source=full", "Include collapsible original XML source"),
];

/// Return metadata specifications for all host-registered extension fences (currently
/// `sorane-gov-xml` official Japanese XML formats).
pub fn extension_fence_specs() -> &'static [ExtensionFenceSpec] {
    static SPECS: OnceLock<Vec<ExtensionFenceSpec>> = OnceLock::new();
    SPECS.get_or_init(|| {
        sorane_gov_xml::SUPPORTED_FENCE_LANGUAGES
            .iter()
            .map(|&language| ExtensionFenceSpec {
                language,
                provider: "sorane-gov-xml",
                summary: gov_xml_fence_summary(language),
                attributes: GOV_XML_FENCE_ATTRS,
            })
            .collect()
    })
}

/// Look up an extension fence specification by language identifier (case-insensitive).
pub fn lookup_extension_fence_spec(lang: &str) -> Option<&'static ExtensionFenceSpec> {
    extension_fence_specs()
        .iter()
        .find(|spec| spec.language.eq_ignore_ascii_case(lang))
}

fn gov_xml_fence_summary(lang: &str) -> &'static str {
    match lang {
        "gov-xml" => "Japanese official XML auto-detected preview (e-Gov, e-Tax, MOJ, MynaPortal, FHIR, ISO 20022, etc.).",
        "egov-xml" | "egov-notice" => "e-Gov / Japan Pension Service official notice or application XML preview.",
        "etax" => "NTA e-Tax national tax filing XML preview.",
        "eltax" => "eLTAX local tax filing XML preview.",
        "tax-deduction" | "kojo-xml" => "NTA electronic tax deduction certificate & payment report XML (TEG/HSZ) preview.",
        "moj-touki" | "touki-xml" => "MOJ online registration & deposit (登記・供託) XML preview.",
        "moj-map" | "chizu-xml" => "MOJ cadastral map XML (登記所備付地図) with North-up SVG parcel boundary preview.",
        "edinet-xbrl" | "xbrl-xml" => "EDINET / FSA XBRL financial disclosure XML preview.",
        "myna-xml" => "MynaPortal HL7 CDA health checkup / medical expense / e-prescription XML preview.",
        "fhir-xml" | "jp-fhir" => "HL7 FHIR R4 / JP Core clinical XML document preview.",
        "jp-pint" => "JP PINT / UBL 2.1 Invoice & CreditNote XML preview.",
        "jma-xml" => "Japan Meteorological Agency (JMA) disaster prevention XML preview.",
        "l-alert" => "L-Alert / Public Information Commons EDXL XML preview.",
        "egov-law-xml" | "law-xml" => "e-Gov standard Japanese law XML (<Law> / <LawFullText>) preview.",
        "jpo-xml" => "Japan Patent Office (JPO) / WIPO ST.96 & ST.36 patent XML preview.",
        "iso20022" | "zengin-xml" => "ISO 20022 / Zengin EDI (ZEDI) financial XML preview.",
        "cals-xml" => "MLIT/MAFF/municipal CALS/EC electronic delivery XML preview.",
        _ => "Official XML document preview via sorane-gov-xml.",
    }
}

/// In-memory [`AssetResolver`] for Wasm/virtual callers without filesystem access.
#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub struct MemoryAssetResolver {
    pub files: BTreeMap<String, String>,
}

impl AssetResolver for MemoryAssetResolver {
    fn read_utf8(&self, rel_path: &str) -> Result<Option<String>, String> {
        Ok(self.files.get(rel_path).cloned())
    }
}

/// Options for rendering a Markdown manuscript directly to standalone HTML via `sorane-mark`.
#[derive(Clone, Debug)]
pub struct MarkdownHtmlOptions<'a> {
    pub title: Option<&'a str>,
    pub base_dir: Option<&'a Path>,
    pub system_design_systems_dir: Option<&'a Path>,
    pub audience: Option<Audience>,
    pub manual_profile: Option<ManualProfile>,
    pub critic_markup: CriticMarkup,
    pub highlight_code: bool,
    pub targets: &'a [&'a str],
    pub preserve_speaker_notes: bool,
    pub dual_theme: bool,
}

impl Default for MarkdownHtmlOptions<'_> {
    fn default() -> Self {
        Self {
            title: None,
            base_dir: None,
            system_design_systems_dir: None,
            audience: None,
            manual_profile: None,
            critic_markup: CriticMarkup::Accept,
            highlight_code: false,
            targets: &[],
            preserve_speaker_notes: false,
            dual_theme: false,
        }
    }
}

/// Output of direct Markdown -> HTML rendering via `sorane-mark`.
#[derive(Clone, Debug)]
pub struct MarkdownHtmlOutput {
    pub html: String,
    pub fragment: String,
    pub headings: Vec<Heading>,
    pub diagnostics: Vec<Diagnostic>,
}

/// Render Markdown directly to a standalone HTML5 page using `sorane-mark` (`HeadingIds::Docs`).
///
/// Resolves `design_system` front matter (`tokens.yaml`) and local `vars_file` / `::: include`
/// assets via `resolve_document_assets`, attaches extension fence renderers (`GovXmlFenceRenderer`)
/// through `RenderExtensions`, maps front matter page/typography/typesetting setup onto
/// [`StandaloneOptions::from_metadata`], and wraps the rendered document using
/// `sorane_mark::standalone_html_from_document`.
pub fn render_markdown_to_html(
    source: &str,
    opts: &MarkdownHtmlOptions<'_>,
) -> Result<MarkdownHtmlOutput, crate::Error> {
    let (vars, includes) = load_local_assets(source, opts.base_dir);
    let render_opts = RenderOptions {
        heading_ids: HeadingIds::Docs,
        audience: opts.audience,
        manual_profile: opts.manual_profile,
        critic_markup: opts.critic_markup,
        highlight_code: opts.highlight_code,
        targets: opts.targets.iter().map(|s| (*s).to_owned()).collect(),
        preserve_speaker_notes: opts.preserve_speaker_notes,
        vars,
        includes,
        ..RenderOptions::default()
    };

    let theme = load_theme_for_source(source, opts.base_dir, opts.system_design_systems_dir);
    let light = Theme::light();
    let dark = Theme::dark();
    let renderer = match theme.as_ref() {
        Some(t) => Renderer::with_options(&render_opts).theme(t),
        None if opts.dual_theme => Renderer::with_options(&render_opts).theme_pair(&light, &dark),
        None => Renderer::with_options(&render_opts),
    };
    let mut extensions = RenderExtensions::new().after_builtin(GovXmlFenceRenderer::new());
    let rendered = renderer
        .render_with_extensions(source, &mut extensions)
        .map_err(|e| crate::Error::new(e.to_string()))?;
    let doc = rendered.document;
    let stylesheet = rendered.stylesheet;

    let mut standalone = doc
        .metadata
        .as_ref()
        .map(StandaloneOptions::from_metadata)
        .unwrap_or_default();
    if standalone.lang.is_none() {
        standalone.lang = Some(infer_html_lang(source, doc.metadata.as_ref()));
    }
    if standalone.title.is_none() && doc.headings.is_empty() {
        standalone.title = opts.title.map(str::to_owned);
    }

    let html = standalone_html_from_document(&doc, stylesheet.as_ref(), &standalone);

    Ok(MarkdownHtmlOutput {
        html,
        fragment: doc.html,
        headings: doc.headings,
        diagnostics: doc.diagnostics,
    })
}

/// Convenience helper for CLI / file HTML export of plain Markdown manuscripts.
pub fn export_markdown_to_html(
    source: &str,
    base_dir: Option<&Path>,
    fallback_title: Option<&str>,
) -> Result<String, crate::Error> {
    let out = render_markdown_to_html(
        source,
        &MarkdownHtmlOptions {
            title: fallback_title,
            base_dir,
            ..MarkdownHtmlOptions::default()
        },
    )?;
    Ok(out.html)
}

/// Export a Markdown document to pure-Rust Typst (`.typ`) source via `sorane-mark`.
pub fn export_markdown_typst(
    source: &str,
    base_dir: Option<&Path>,
    typst_options: &TypstExportOptions,
) -> Result<String, crate::Error> {
    let (vars, includes) = load_local_assets(source, base_dir);
    let render_opts = RenderOptions {
        heading_ids: HeadingIds::Docs,
        vars,
        includes,
        ..RenderOptions::default()
    };
    export_typst(source, &render_opts, typst_options).map_err(|e| crate::Error::new(e.to_string()))
}

/// Build a W3C / Vivliostyle Web Publication Manifest (`publication.json`) populated from
/// front matter metadata (`PublicationConfig::apply_metadata`).
pub fn export_markdown_webpub_manifest(
    source: &str,
    entries: &[PublicationEntry],
    resources: &[String],
) -> Result<serde_json::Value, crate::Error> {
    let mut cfg = PublicationConfig::default();
    let trimmed = source.strip_prefix('\u{feff}').unwrap_or(source);
    let trimmed = trimmed.trim_start_matches(['\n', '\r']);
    if let Some(frame) = super::roundtrip::document_frontmatter(trimmed).filter(|f| !f.damaged) {
        let format = if trimmed.starts_with("+++") {
            sorane_mark::MetadataFormat::Toml
        } else {
            sorane_mark::MetadataFormat::Yaml
        };
        if let Ok(meta) = sorane_mark::parse_metadata(frame.metadata, format) {
            cfg.apply_metadata(&meta);
        }
    }
    Ok(generate_webpub_manifest(&cfg, entries, resources))
}

/// Compute block-level source map spans via `sorane_mark::source_map`.
pub fn build_markdown_source_map(
    source: &str,
    base_dir: Option<&Path>,
) -> Result<DocumentSourceMap, crate::Error> {
    let (vars, includes) = load_local_assets(source, base_dir);
    let render_opts = RenderOptions {
        heading_ids: HeadingIds::Docs,
        vars,
        includes,
        ..RenderOptions::default()
    };
    source_map(source, &render_opts).map_err(|e| crate::Error::new(e.to_string()))
}

/// Build a unified specification dependency graph across `(path, source)` files via `sorane-mark`.
pub fn build_markdown_spec_graph(
    files: &[(&str, &str)],
    base_dir: Option<&Path>,
) -> Result<SpecGraph, crate::Error> {
    let render_opts = if let Some((_, first_source)) = files.first() {
        let (vars, includes) = load_local_assets(first_source, base_dir);
        RenderOptions {
            heading_ids: HeadingIds::Docs,
            vars,
            includes,
            ..RenderOptions::default()
        }
    } else {
        RenderOptions {
            heading_ids: HeadingIds::Docs,
            ..RenderOptions::default()
        }
    };
    build_spec_graph(files, &render_opts).map_err(|e| crate::Error::new(e.to_string()))
}

/// Semantically diff two Markdown specification documents via `sorane_mark::diff_specs`.
pub fn diff_markdown_specs(
    before_source: &str,
    after_source: &str,
    base_dir: Option<&Path>,
) -> Result<SpecDiffReport, crate::Error> {
    let (vars, includes) = load_local_assets(after_source, base_dir);
    let render_opts = RenderOptions {
        heading_ids: HeadingIds::Docs,
        vars,
        includes,
        ..RenderOptions::default()
    };
    diff_specs(before_source, after_source, &render_opts)
        .map_err(|e| crate::Error::new(e.to_string()))
}

/// Query `sorane_mark::fence_capabilities` for a fence info string.
pub fn fence_capabilities_info(info: &str) -> Option<FenceCapabilities> {
    fence_capabilities(info)
}

/// Render a recognized `sorane-mark` fence into structured [`FenceBlockDocument`] JSON.
pub fn render_fence_blocks_json(source: &str, info: &str) -> Result<Option<String>, crate::Error> {
    let Some(res) = render_fence_blocks(source, info) else {
        return Ok(None);
    };
    let doc = res.map_err(|e| crate::Error::new(e.to_string()))?;
    serde_json::to_string(&doc)
        .map(Some)
        .map_err(|e| crate::Error::new(e.to_string()))
}

/// Return the Draft 2020-12 JSON Schema for `config`, `options`, or `lint`.
pub fn json_schema_json(target: &str) -> Result<String, crate::Error> {
    let schema_target = sorane_mark::SchemaTarget::from_name(target)
        .ok_or_else(|| crate::Error::new(format!("unknown schema target {target}")))?;
    let schema = sorane_mark::json_schema(schema_target);
    serde_json::to_string(&schema).map_err(|e| crate::Error::new(e.to_string()))
}

#[cfg(not(target_family = "wasm"))]
fn read_bounded_token_file(path: &Path) -> Option<String> {
    const MAX_TOKEN_FILE_BYTES: u64 = 2 * 1024 * 1024;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_TOKEN_FILE_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

#[cfg(not(target_family = "wasm"))]
fn parse_theme_in_dir(raw: &str, dir: Option<&Path>) -> Option<Theme> {
    if let Ok(theme) = Theme::from_yaml(raw) {
        return Some(theme);
    }
    let folder = dir?;
    let css_path = folder.join("tokens.css");
    if let Some(css) = read_bounded_token_file(&css_path)
        && let Ok(theme) = Theme::from_yaml_with_tokens(raw, Some(ThemeTokenSource::Css(&css)))
    {
        return Some(theme);
    }
    let dtcg_path = folder.join("tokens.json");
    if let Some(json) = read_bounded_token_file(&dtcg_path)
        && let Ok(theme) = Theme::from_yaml_with_tokens(raw, Some(ThemeTokenSource::Dtcg(&json)))
    {
        return Some(theme);
    }
    None
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn load_theme_for_source(
    source: &str,
    base_dir: Option<&Path>,
    system_design_systems_dir: Option<&Path>,
) -> Option<Theme> {
    let trimmed = source.strip_prefix('\u{feff}').unwrap_or(source);
    let trimmed = trimmed.trim_start_matches(['\n', '\r']);
    let fm = super::roundtrip::document_frontmatter(trimmed)
        .filter(|frame| !frame.damaged)
        .map(|frame| frame.metadata)?;
    let ds_name = super::extract_design_system_name(fm)?;
    let trimmed_name = ds_name.trim();
    if trimmed_name.ends_with(".yaml") || trimmed_name.ends_with(".yml") {
        let rel = trimmed_name.trim_start_matches("./");
        let rel_path = Path::new(rel);
        if !rel_path.is_absolute()
            && !rel_path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
            && let Some(base) = base_dir
        {
            let full = base.join(rel_path);
            if let Ok(raw) = std::fs::read_to_string(&full)
                && let Some(theme) = parse_theme_in_dir(&raw, full.parent())
            {
                return Some(theme);
            }
        }
    }
    let (dir, _) =
        crate::design_system::resolve_dir(trimmed_name, base_dir, system_design_systems_dir)
            .ok()?;
    let tokens_path = dir.join(crate::design_system::TOKENS_FILE_NAME);
    let raw = std::fs::read_to_string(&tokens_path).ok()?;
    parse_theme_in_dir(&raw, Some(dir.as_path()))
}

#[cfg(target_family = "wasm")]
pub(super) fn load_theme_for_source(
    _source: &str,
    _base_dir: Option<&Path>,
    _system_design_systems_dir: Option<&Path>,
) -> Option<Theme> {
    None
}

fn infer_html_lang(source: &str, metadata: Option<&Metadata>) -> String {
    if let Some(lang) = metadata
        .and_then(|m| m.values.get("lang"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return lang.to_owned();
    }
    if source.chars().any(is_japanese_char) {
        "ja".to_owned()
    } else {
        "en".to_owned()
    }
}

fn is_japanese_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{3040}'..='\u{309F}'
            | '\u{30A0}'..='\u{30FF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{3400}'..='\u{4DBF}'
    )
}

// ============================================================================
// Step 2: Publication edition preprocessing (`resolve_markdown` + `PreserveAuthoring`)
// ============================================================================

/// Options for selecting a single-source Markdown edition via `sorane-mark`.
#[derive(Clone, Debug, Default)]
pub struct PublicationSelectionOptions<'a> {
    pub targets: &'a [&'a str],
    pub audience: Option<Audience>,
    pub manual_profile: Option<ManualProfile>,
    pub critic_markup: CriticMarkup,
    pub edition_containers: EditionContainerMode,
    pub preserve_speaker_notes: bool,
    pub base_dir: Option<&'a Path>,
}

/// Select a publication edition (`targets`, `audience`, `manual_profile`, `critic_markup`,
/// `edition_containers`, `vars_file:` + `vars:` expansion, and `::: include` resolution)
/// via `sorane_mark::resolve_markdown` while preserving and expanding front matter variables.
pub fn select_publication_markdown_with_options(
    source: &str,
    opts: &PublicationSelectionOptions<'_>,
) -> Result<String, crate::Error> {
    let render_opts = build_render_options(source, opts);
    let resolve_opts = ResolveOptions {
        include_front_matter: true,
        expand_front_matter_vars: true,
        normalize_blank_lines: true,
    };
    resolve_markdown(source, &render_opts, &resolve_opts)
        .map_err(|e| crate::Error::new(e.to_string()))
}

/// Select a publication edition (`audience`, `manual_profile`, `critic_markup`, `vars:` expansion)
/// via `sorane_mark::resolve_markdown` while preserving the original front matter block.
pub fn select_publication_markdown(
    source: &str,
    audience: Option<Audience>,
    manual_profile: Option<ManualProfile>,
    critic_markup: CriticMarkup,
) -> Result<String, crate::Error> {
    select_publication_markdown_with_options(
        source,
        &PublicationSelectionOptions {
            audience,
            manual_profile,
            critic_markup,
            ..PublicationSelectionOptions::default()
        },
    )
}

/// Extract structured CriticMarkup changes filtered by edition options via `sorane_mark::extract_critic_markup`.
pub fn extract_markdown_critic_markup(
    source: &str,
    opts: &PublicationSelectionOptions<'_>,
) -> Result<Vec<CriticChange>, crate::Error> {
    let render_opts = build_render_options(source, opts);
    extract_critic_markup(source, &render_opts).map_err(|e| crate::Error::new(e.to_string()))
}

fn build_render_options(source: &str, opts: &PublicationSelectionOptions<'_>) -> RenderOptions {
    let (vars, includes) = load_local_assets(source, opts.base_dir);
    RenderOptions {
        heading_ids: HeadingIds::Docs,
        audience: opts.audience,
        manual_profile: opts.manual_profile,
        critic_markup: opts.critic_markup,
        edition_containers: opts.edition_containers,
        targets: opts.targets.iter().map(|s| (*s).to_owned()).collect(),
        preserve_speaker_notes: opts.preserve_speaker_notes,
        vars,
        includes,
        ..RenderOptions::default()
    }
}

/// Load `vars_file`/`vars_files` and recursive `:::include`/`{{include:...}}` using a custom [`AssetResolver`].
#[allow(dead_code)]
pub(super) fn load_assets_with_resolver(
    source: &str,
    resolver: &dyn AssetResolver,
) -> (
    BTreeMap<String, serde_json::Value>,
    BTreeMap<String, String>,
) {
    match resolve_document_assets(source, resolver) {
        Ok(loaded) => (loaded.vars, loaded.includes),
        Err(_) => (BTreeMap::new(), BTreeMap::new()),
    }
}

#[cfg(not(target_family = "wasm"))]
fn load_local_assets(
    source: &str,
    base_dir: Option<&Path>,
) -> (
    BTreeMap<String, serde_json::Value>,
    BTreeMap<String, String>,
) {
    let Some(base_dir) = base_dir else {
        return (BTreeMap::new(), BTreeMap::new());
    };
    let resolver = FsAssetResolver::new(base_dir);
    load_assets_with_resolver(source, &resolver)
}

#[cfg(target_family = "wasm")]
fn load_local_assets(
    _source: &str,
    _base_dir: Option<&Path>,
) -> (
    BTreeMap<String, serde_json::Value>,
    BTreeMap<String, String>,
) {
    (BTreeMap::new(), BTreeMap::new())
}

fn docs_edition_from_frontmatter(raw_text: &str) -> (Audience, ManualProfile) {
    let audience = match super::extract_simple_frontmatter_str(raw_text, "audience")
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("external" | "public" | "client" | "customer" | "社外" | "公開") => Audience::External,
        _ => Audience::Internal,
    };
    let manual_profile = match super::extract_simple_frontmatter_str(raw_text, "manual_profile")
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("student" | "learner") => ManualProfile::Student,
        _ => ManualProfile::Instructor,
    };
    (audience, manual_profile)
}

fn explicit_audience_from_frontmatter(raw_text: &str) -> Option<Audience> {
    match super::extract_simple_frontmatter_str(raw_text, "audience")
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("external" | "public" | "client" | "customer" | "社外" | "公開") => {
            Some(Audience::External)
        }
        Some("internal" | "private" | "社内") => Some(Audience::Internal),
        _ => None,
    }
}

fn explicit_manual_profile_from_frontmatter(raw_text: &str) -> Option<ManualProfile> {
    match super::extract_simple_frontmatter_str(raw_text, "manual_profile")
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("student" | "learner") => Some(ManualProfile::Student),
        Some("instructor" | "teacher") => Some(ManualProfile::Instructor),
        _ => None,
    }
}

fn has_target_or_include_markers(raw_text: &str) -> bool {
    raw_text.contains(":::only")
        || raw_text.contains("::: only")
        || raw_text.contains(":::exclude")
        || raw_text.contains("::: exclude")
        || raw_text.contains(":::target")
        || raw_text.contains("::: target")
        || raw_text.contains(":::slide-only")
        || raw_text.contains(":::slides-only")
        || raw_text.contains(":::summary-only")
        || raw_text.contains(":::rag-only")
        || raw_text.contains("::: include")
        || raw_text.contains(":::include")
        || raw_text.contains("{{include:")
        || raw_text.contains("{{ include:")
        || raw_text.contains("vars_file:")
        || raw_text.contains("vars_files:")
}

/// Preprocess publication controls (`:::handout`, `:::doc-only`, `:::only[...]`, `:::exclude[...]`,
/// `:::notes`, `:::speaker-notes`, `:::internal-only`, `:::redacted`, `[redacted: ...]`,
/// `:::instructor-only`, `:::answer`, `::: include`, and `vars_file:` / `vars:` substitution) for
/// DOCX ingestion via `sorane_mark::resolve_markdown` with `CriticMarkup::Preserve` and
/// `EditionContainerMode::PreserveAuthoring`.
///
/// Under `Internal` / `Instructor` authoring modes, `:::include`, `vars:`, and `:::only[...]`
/// still resolve cleanly while visible `:::internal-only`, `:::answer`, and `:::instructor-only`
/// containers remain intact for `security_blocks.rs` and `oss_manual.rs` to turn into callouts.
/// Under `External` / `Student` modes, hidden containers are redacted/omitted by `sorane-mark`.
pub(super) fn preprocess_publication_edition(
    raw_text: &str,
    base_dir: Option<&Path>,
) -> Option<String> {
    let has_publication = raw_text.contains(":::handout")
        || raw_text.contains("::: handout")
        || raw_text.contains(":::doc-only")
        || raw_text.contains(":::notes")
        || raw_text.contains("::: notes")
        || raw_text.contains(":::speaker-notes")
        || raw_text.contains(":::internal-only")
        || raw_text.contains(":::redacted")
        || raw_text.contains("[redacted:")
        || raw_text.contains(":::instructor-only")
        || raw_text.contains(":::answer")
        || raw_text.contains("vars:")
        || has_target_or_include_markers(raw_text);
    if !has_publication {
        return None;
    }

    let (audience, manual_profile) = docs_edition_from_frontmatter(raw_text);
    let selected = select_publication_markdown_with_options(
        raw_text,
        &PublicationSelectionOptions {
            targets: &["doc", "full"],
            audience: Some(audience),
            manual_profile: Some(manual_profile),
            critic_markup: CriticMarkup::Preserve,
            edition_containers: EditionContainerMode::PreserveAuthoring,
            preserve_speaker_notes: false,
            base_dir,
        },
    )
    .ok()?;
    (selected != raw_text).then_some(selected)
}

/// Preprocess single-source presentation decks (`:::only[...]`, `:::exclude[...]`, `:::slide-only`,
/// `:::handout`, `::: include`, `vars_file:` / `vars:`) for PPTX ingestion while preserving
/// `:::notes` / `:::speaker-notes` for `Slide.notes`.
pub(super) fn preprocess_presentation_edition(
    raw_text: &str,
    base_dir: Option<&Path>,
) -> Option<String> {
    let has_markers = has_target_or_include_markers(raw_text)
        || raw_text.contains(":::handout")
        || raw_text.contains("::: handout")
        || raw_text.contains(":::doc-only")
        || raw_text.contains(":::internal-only")
        || raw_text.contains(":::redacted")
        || raw_text.contains("[redacted:")
        || raw_text.contains(":::instructor-only")
        || raw_text.contains(":::answer");
    if !has_markers {
        return None;
    }
    let (audience, manual_profile) = docs_edition_from_frontmatter(raw_text);
    let selected = select_publication_markdown_with_options(
        raw_text,
        &PublicationSelectionOptions {
            targets: &["slides", "summary"],
            audience: Some(audience),
            manual_profile: Some(manual_profile),
            critic_markup: CriticMarkup::Accept,
            edition_containers: EditionContainerMode::Unwrap,
            preserve_speaker_notes: true,
            base_dir,
        },
    )
    .ok()?;
    (selected != raw_text).then_some(selected)
}

/// Export edition-filtered, footnote-attached, fence-expanded RAG chunks as JSON.
pub fn export_markdown_chunks_json(
    source: &str,
    base_dir: Option<&Path>,
    targets: &[String],
    max_chars: Option<usize>,
) -> Result<String, crate::Error> {
    let chunks = build_markdown_chunks(source, base_dir, targets, max_chars, None)?;
    serde_json::to_string(&chunks).map_err(|e| crate::Error::new(e.to_string()))
}

/// Export edition-filtered, footnote-attached, fence-expanded RAG chunks as JSONL (one chunk per line).
pub fn export_markdown_chunks_jsonl(
    source: &str,
    base_dir: Option<&Path>,
    targets: &[String],
    max_chars: Option<usize>,
    doc_id: Option<&str>,
) -> Result<String, crate::Error> {
    let chunks = build_markdown_chunks(source, base_dir, targets, max_chars, doc_id)?;
    let mut out = String::new();
    for ch in &chunks.chunks {
        let line = serde_json::to_string(ch).map_err(|e| crate::Error::new(e.to_string()))?;
        out.push_str(&line);
        out.push('\n');
    }
    Ok(out)
}

fn build_markdown_chunks(
    source: &str,
    base_dir: Option<&Path>,
    targets: &[String],
    max_chars: Option<usize>,
    doc_id: Option<&str>,
) -> Result<sorane_mark::DocumentChunks, crate::Error> {
    let default_targets = ["rag", "doc", "list", "summary"];
    let target_refs: Vec<&str> = if targets.is_empty() {
        default_targets.to_vec()
    } else {
        targets.iter().map(String::as_str).collect()
    };
    let (audience, manual_profile) = docs_edition_from_frontmatter(source);
    let render_opts = build_render_options(
        source,
        &PublicationSelectionOptions {
            targets: &target_refs,
            audience: Some(audience),
            manual_profile: Some(manual_profile),
            critic_markup: CriticMarkup::Accept,
            edition_containers: EditionContainerMode::Unwrap,
            preserve_speaker_notes: false,
            base_dir,
        },
    );
    let chunk_opts = ChunkOptions {
        max_chars,
        max_heading_level: 6,
        include_code_in_text: true,
        overlap_chars: 120,
        attach_referenced_footnotes: true,
        repeat_table_headers: true,
        expand_structured_fences: true,
        doc_id: doc_id.map(str::to_owned),
    };
    chunk(source, &render_opts, &chunk_opts).map_err(|e| crate::Error::new(e.to_string()))
}

// ============================================================================
// Step 2b: AI-Ready Markdown, `llms.txt` / `llms-full.txt`, Lint Profiles & Fix
// ============================================================================

/// Options for exporting an AI-Ready Markdown document via `sorane-mark`.
#[derive(Clone, Debug)]
pub struct AiMarkdownExportOptions<'a> {
    pub base_dir: Option<&'a Path>,
    pub targets: &'a [&'a str],
    pub audience: Option<Audience>,
    pub manual_profile: Option<ManualProfile>,
    pub critic_markup: CriticMarkup,
    pub preserve_speaker_notes: bool,
    pub ai: AiMarkdownOptions,
}

impl Default for AiMarkdownExportOptions<'_> {
    fn default() -> Self {
        Self {
            base_dir: None,
            targets: &[],
            audience: None,
            manual_profile: None,
            critic_markup: CriticMarkup::Accept,
            preserve_speaker_notes: false,
            ai: AiMarkdownOptions::default(),
        }
    }
}

/// Estimate LLM token count for UTF-8 text using `sorane-mark`'s CJK-aware heuristic.
pub fn estimate_markdown_tokens(text: &str) -> usize {
    sorane_mark::estimate_tokens(text)
}

/// Export edition-selected, fence-expanded, layout-normalized AI-Ready Markdown.
pub fn export_ai_markdown_document(
    source: &str,
    opts: &AiMarkdownExportOptions<'_>,
) -> Result<AiMarkdownDocument, crate::Error> {
    let default_targets = ["rag", "doc", "list", "summary"];
    let targets = if opts.targets.is_empty() {
        &default_targets[..]
    } else {
        opts.targets
    };
    let audience = opts
        .audience
        .or_else(|| explicit_audience_from_frontmatter(source));
    let manual_profile = opts
        .manual_profile
        .or_else(|| explicit_manual_profile_from_frontmatter(source));
    let render_opts = build_render_options(
        source,
        &PublicationSelectionOptions {
            targets,
            audience,
            manual_profile,
            critic_markup: opts.critic_markup,
            edition_containers: EditionContainerMode::Unwrap,
            preserve_speaker_notes: opts.preserve_speaker_notes,
            base_dir: opts.base_dir,
        },
    );
    export_ai_markdown(source, &render_opts, &opts.ai)
        .map_err(|e| crate::Error::new(e.to_string()))
}

/// Result of generating `llms.txt` and `llms-full.txt` across one or more Markdown documents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LlmsExportOutput {
    pub llms_txt: String,
    pub llms_full_txt: String,
    pub entries: Vec<LlmsEntry>,
    pub total_estimated_tokens: usize,
}

/// Generate `llms.txt` and `llms-full.txt` from in-memory `(rel_path, source)` pairs (WASM-safe).
pub fn export_entries_llms_txt(
    docs: &[(&str, &str)],
    llms_options: &LlmsOptions,
    targets: &[&str],
    audience: Option<Audience>,
) -> Result<LlmsExportOutput, crate::Error> {
    let default_targets = ["rag", "doc", "list", "summary"];
    let target_refs = if targets.is_empty() {
        &default_targets[..]
    } else {
        targets
    };
    let mut items = Vec::with_capacity(docs.len());
    let mut entries = Vec::with_capacity(docs.len());
    let mut total_estimated_tokens = 0usize;
    for &(rel_path, source) in docs {
        let render_opts = RenderOptions {
            heading_ids: HeadingIds::Docs,
            audience: audience.or_else(|| explicit_audience_from_frontmatter(source)),
            manual_profile: explicit_manual_profile_from_frontmatter(source),
            critic_markup: CriticMarkup::Accept,
            targets: target_refs.iter().map(|s| (*s).to_owned()).collect(),
            ..RenderOptions::default()
        };
        let (entry, exported) = llms_entry_from_source(rel_path, source, &render_opts, llms_options)
            .map_err(|e| crate::Error::new(e.to_string()))?;
        total_estimated_tokens += exported.estimated_tokens;
        entries.push(entry.clone());
        items.push((entry, exported.markdown));
    }
    let llms_txt = generate_llms_txt(&entries, llms_options);
    let llms_full_txt = generate_llms_full_txt_from_exported(&items, llms_options);
    Ok(LlmsExportOutput {
        llms_txt,
        llms_full_txt,
        entries,
        total_estimated_tokens,
    })
}

fn collect_markdown_files_for_llms(
    root: &Path,
    cur: &Path,
    out: &mut Vec<(String, std::path::PathBuf)>,
) -> Result<(), crate::Error> {
    let rd = std::fs::read_dir(cur)
        .map_err(|e| crate::Error::new(format!("{}: {e}", cur.display())))?;
    for entry in rd {
        let entry = entry.map_err(|e| crate::Error::new(e.to_string()))?;
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if path.is_dir() {
            if name_str.starts_with('.') || matches!(name_str.as_ref(), "target" | "node_modules") {
                continue;
            }
            collect_markdown_files_for_llms(root, &path, out)?;
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
        {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            let rel_norm = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            out.push((rel_norm, path));
        }
    }
    Ok(())
}

/// Recursively scan `root` for `.md` / `.markdown` files and build `llms.txt` + `llms-full.txt`.
pub fn export_directory_llms_txt(
    root: &Path,
    llms_options: &LlmsOptions,
    targets: &[&str],
    audience: Option<Audience>,
) -> Result<LlmsExportOutput, crate::Error> {
    let default_targets = ["rag", "doc", "list", "summary"];
    let target_refs = if targets.is_empty() {
        &default_targets[..]
    } else {
        targets
    };
    let mut files = Vec::new();
    collect_markdown_files_for_llms(root, root, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut items = Vec::with_capacity(files.len());
    let mut entries = Vec::with_capacity(files.len());
    let mut total_estimated_tokens = 0usize;
    for (rel_path, full_path) in files {
        let source = std::fs::read_to_string(&full_path)
            .map_err(|e| crate::Error::new(format!("{}: {e}", full_path.display())))?;
        let render_opts = build_render_options(
            &source,
            &PublicationSelectionOptions {
                targets: target_refs,
                audience: audience.or_else(|| explicit_audience_from_frontmatter(&source)),
                manual_profile: explicit_manual_profile_from_frontmatter(&source),
                critic_markup: CriticMarkup::Accept,
                edition_containers: EditionContainerMode::Unwrap,
                preserve_speaker_notes: false,
                base_dir: full_path.parent(),
            },
        );
        let (entry, exported) =
            llms_entry_from_source(&rel_path, &source, &render_opts, llms_options)
                .map_err(|e| crate::Error::new(e.to_string()))?;
        total_estimated_tokens += exported.estimated_tokens;
        entries.push(entry.clone());
        items.push((entry, exported.markdown));
    }
    let llms_txt = generate_llms_txt(&entries, llms_options);
    let llms_full_txt = generate_llms_full_txt_from_exported(&items, llms_options);
    Ok(LlmsExportOutput {
        llms_txt,
        llms_full_txt,
        entries,
        total_estimated_tokens,
    })
}

/// Detect domain lint profile using `sorane_mark::LintProfile::detect`.
pub fn detect_lint_profile(source: &str, file_name: Option<&str>) -> Option<LintProfile> {
    LintProfile::detect(source, file_name)
}

/// Build [`RenderOptions`] and [`LintOptions`] by discovering `sorane-mark.toml` (native only),
/// resolving local assets via `FsAssetResolver`, detecting the domain lint profile, and enabling
/// opt-in `unresolved-variable` / `unresolved-clause-ref` rules when relevant markers appear.
pub fn discover_lint_options(
    source: &str,
    base_dir: Option<&Path>,
    file_name: Option<&str>,
    profile_override: Option<LintProfile>,
    check_fences: bool,
) -> (RenderOptions, LintOptions) {
    let mut render_opts = RenderOptions {
        heading_ids: HeadingIds::Docs,
        ..RenderOptions::default()
    };
    let mut lint_opts = LintOptions {
        check_fences,
        ..LintOptions::default()
    };

    #[cfg(not(target_family = "wasm"))]
    if let Some(dir) = base_dir
        && let Ok(Some((_cfg_path, cfg))) = discover_project_config(dir)
    {
        if let Some(opts) = cfg.options {
            render_opts = opts;
        }
        if let Some(l) = cfg.lint {
            lint_opts = l;
            lint_opts.check_fences = check_fences;
        }
    }

    let (vars, includes) = load_local_assets(source, base_dir);
    for (k, v) in vars {
        render_opts.vars.entry(k).or_insert(v);
    }
    for (k, v) in includes {
        render_opts.includes.entry(k).or_insert(v);
    }

    if let Some(profile) = profile_override {
        lint_opts.profile = Some(profile);
    } else if lint_opts.profile.is_none() {
        lint_opts.profile = LintProfile::detect(source, file_name);
    }

    if (source.contains("{{vars.") || source.contains("vars:") || source.contains("vars_file"))
        && !lint_opts.rules.contains_key("unresolved-variable")
    {
        lint_opts
            .rules
            .insert("unresolved-variable".to_owned(), RuleLevel::Warning);
    }
    if (source.contains('条') || source.contains("Article "))
        && !lint_opts.rules.contains_key("unresolved-clause-ref")
    {
        lint_opts
            .rules
            .insert("unresolved-clause-ref".to_owned(), RuleLevel::Warning);
    }

    (render_opts, lint_opts)
}

/// Run `sorane-mark` linting with project config discovery, asset resolution, and optional preset domain profile.
pub fn lint_markdown_with_profile(
    source: &str,
    base_dir: Option<&Path>,
    profile: Option<LintProfile>,
    check_fences: bool,
) -> Result<LintReport, crate::Error> {
    let (render_opts, lint_opts) =
        discover_lint_options(source, base_dir, None, profile, check_fences);
    lint(source, &render_opts, &lint_opts).map_err(|e| crate::Error::new(e.to_string()))
}

/// Convert a [`LintReport`] to a SARIF 2.1.0 JSON object.
pub fn lint_markdown_sarif(uri: &str, report: &LintReport) -> serde_json::Value {
    sarif_log(&[(uri, report)])
}

/// Apply safe, non-destructive `sorane-mark` lint auto-fixes.
pub fn fix_markdown_lint(
    source: &str,
    base_dir: Option<&Path>,
    profile: Option<LintProfile>,
) -> Result<FixReport, crate::Error> {
    let (render_opts, lint_opts) = discover_lint_options(source, base_dir, None, profile, false);
    fix_lint(source, &render_opts, &lint_opts).map_err(|e| crate::Error::new(e.to_string()))
}

// ============================================================================
// Step 3: Capability-driven blacklist routing & structured FenceBlock IR
// ============================================================================

pub(super) fn source_parts(alt: &ibis_doc_model::AltText) -> Option<(&str, &str)> {
    let (info, source) = alt.description.split_once('\n')?;
    (alt.title == MARKER && !info.trim().is_empty()).then_some((info, source))
}

/// Legacy reader for older `.docx`/`.pptx` files written with `__browser_html__`.
pub(super) fn legacy_browser_html_source_parts(
    alt: &ibis_doc_model::AltText,
) -> Option<(&str, &str)> {
    let (info, source) = alt.description.split_once('\n')?;
    (alt.title == LEGACY_BROWSER_MARKER && !info.contains('\r') && is_browser_html_info(info))
        .then_some((info, source))
}

/// Returns `true` when `info` names a `browser html` or `window html` fence.
pub(crate) fn is_browser_html_info(info: &str) -> bool {
    let mut words = info.split_ascii_whitespace();
    let Some(fence) = words.next() else {
        return false;
    };
    let Some(mode) = words.next() else {
        return false;
    };
    (fence.eq_ignore_ascii_case("browser") || fence.eq_ignore_ascii_case("window"))
        && mode.eq_ignore_ascii_case("html")
}

/// Extracts all `data-spec-id="..."` values in document order from a `browser html` block
/// so `spec_diagnose` can cross-check visual UI elements against `ui-spec` item tables.
pub(crate) fn extract_browser_spec_ids(source: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut rest = source;
    while let Some(pos) = rest.find("data-spec-id=") {
        let after = &rest[pos + "data-spec-id=".len()..];
        let (val, next_rest) = if let Some(quoted) = after.strip_prefix('"') {
            if let Some(end) = quoted.find('"') {
                (&quoted[..end], &quoted[end + 1..])
            } else {
                break;
            }
        } else if let Some(quoted) = after.strip_prefix('\'') {
            if let Some(end) = quoted.find('\'') {
                (&quoted[..end], &quoted[end + 1..])
            } else {
                break;
            }
        } else {
            let end = after
                .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
                .unwrap_or(after.len());
            (&after[..end], &after[end..])
        };
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            ids.push(trimmed.to_owned());
        }
        rest = next_rest;
    }
    ids
}

fn annotate_spec_ids(source: &str) -> String {
    let mut out = String::with_capacity(source.len() + 256);
    let mut rest = source;
    while let Some(pos) = rest.find("data-spec-id=") {
        let after = &rest[pos + "data-spec-id=".len()..];
        let (val, val_end_in_rest) = if let Some(quoted) = after.strip_prefix('"') {
            if let Some(end) = quoted.find('"') {
                (&quoted[..end], pos + "data-spec-id=".len() + 1 + end + 1)
            } else {
                break;
            }
        } else if let Some(quoted) = after.strip_prefix('\'') {
            if let Some(end) = quoted.find('\'') {
                (&quoted[..end], pos + "data-spec-id=".len() + 1 + end + 1)
            } else {
                break;
            }
        } else {
            let end = after
                .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
                .unwrap_or(after.len());
            (&after[..end], pos + "data-spec-id=".len() + end)
        };
        let Some(tag_close_rel) = rest[val_end_in_rest..].find('>') else {
            break;
        };
        let insert_at = val_end_in_rest + tag_close_rel + 1;
        out.push_str(&rest[..insert_at]);
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            let escaped = trimmed
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            out.push_str(&format!(
                "<span style=\"display:inline-block;margin-left:4px;padding:1px 6px;border-radius:999px;background:#DC2626;color:#FFFFFF;font:700 11px/1.3 sans-serif;vertical-align:top;\">{escaped}</span>"
            ));
        }
        rest = &rest[insert_at..];
    }
    out.push_str(rest);
    out
}

fn strip_annotate_flag(info: &str) -> (String, bool) {
    let mut annotate = false;
    let mut kept = Vec::new();
    for tok in info.split_whitespace() {
        if tok.eq_ignore_ascii_case("annotate") {
            annotate = true;
            continue;
        }
        if let Some((k, v)) = tok.split_once('=')
            && k.eq_ignore_ascii_case("annotate")
        {
            annotate = matches!(
                v.to_ascii_lowercase().as_str(),
                "true" | "1" | "yes"
            );
            continue;
        }
        kept.push(tok);
    }
    (kept.join(" "), annotate)
}

fn png_dimensions_from_ihdr(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIG: &[u8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[..8] != SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    (w > 0 && h > 0).then_some((w, h))
}

fn extract_embedded_png(html: &str) -> Option<Vec<u8>> {
    let needle = "data:image/png;base64,";
    let start = html.find(needle)? + needle.len();
    let end = html[start..].find(['"', '\'', ')', ' ', '\n', '\r'])?;
    let b64 = &html[start..start + end];
    base64::engine::general_purpose::STANDARD.decode(b64).ok()
}

/// Render a `browser` / `window` (including `browser html ... annotate=true`) fence via
/// `sorane-mark`'s `browser-mockups` engine, returning raw PNG bytes and pixel dimensions.
pub(super) fn render_browser_fence(
    info: &str,
    content: &str,
    theme: Option<&Theme>,
) -> Result<(Vec<u8>, u32, u32), String> {
    let (cleaned_info, annotate) = strip_annotate_flag(info);
    let body = if annotate && is_browser_html_info(&cleaned_info) {
        std::borrow::Cow::Owned(annotate_spec_ids(content))
    } else {
        std::borrow::Cow::Borrowed(content)
    };
    let rendered = match theme {
        Some(t) => render_fence_with_theme(&body, &cleaned_info, t),
        None => render_fence(&body, &cleaned_info),
    }
    .ok_or_else(|| "Browser HTML preview unavailable.".to_owned())?
    .map_err(|e| e.message)?;
    let png = extract_embedded_png(&rendered)
        .ok_or_else(|| "Browser mockup did not produce a PNG image.".to_owned())?;
    let (w, h) = png_dimensions_from_ihdr(&png).unwrap_or_else(|| {
        let width = super::fence_routing::fence_attr_value(&cleaned_info, "width")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(720);
        let height = super::fence_routing::fence_attr_value(&cleaned_info, "height")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(480);
        (width, height)
    });
    Ok((png, w, h))
}

#[cfg(test)]
pub(super) fn is_delegated_svg_fence(info: &str, is_document: bool) -> bool {
    super::fence_routing::is_delegated_svg_fence(info, is_document)
}

#[cfg(test)]
pub(super) fn is_delegated_docx_spec_fence(info: &str) -> bool {
    super::fence_routing::is_delegated_docx_spec_fence(info)
}

#[cfg(test)]
pub(super) fn is_dialect_fence(info: &str) -> bool {
    super::fence_routing::is_dialect_fence(info)
}

fn supports_table_layout(lang: &str) -> bool {
    lookup_fence_spec(lang).is_some_and(|spec| {
        spec.attributes
            .iter()
            .any(|&(attr, _)| attr == "layout=table")
    })
}

fn replace_layout_attr_with_table(info: &str) -> String {
    let mut tokens = Vec::new();
    let mut replaced = false;
    for (idx, tok) in info.split_whitespace().enumerate() {
        if idx > 0
            && let Some((k, _)) = tok.split_once('=')
            && k.eq_ignore_ascii_case("layout")
        {
            if !replaced {
                tokens.push("layout=table");
                replaced = true;
            }
            continue;
        }
        tokens.push(tok);
    }
    if !replaced {
        tokens.push("layout=table");
    }
    tokens.join(" ")
}

/// Render a recognized specification/compliance/legal/diff/terminal fence via
/// `sorane_mark::render_fence_blocks` into structured [`FenceBlockDocument`] IR without HTML scraping.
///
/// Automatically selects `layout=table` for DOCX when the author omitted `layout=` and
/// `sorane_mark::lookup_fence_spec` advertises `layout=table` support.
pub(super) fn render_fence_blocks_for_docx(
    info: &str,
    content: &str,
    theme: Option<&Theme>,
) -> Option<FenceBlockDocument> {
    let lang = super::fence_routing::fence_language(info);
    if lang.is_empty() {
        return None;
    }
    let force_table = super::fence_routing::fence_attr_value(info, "layout").is_none()
        && supports_table_layout(lang);

    let effective_info: std::borrow::Cow<'_, str> = if force_table {
        std::borrow::Cow::Owned(format!("{} layout=table", info.trim()))
    } else {
        std::borrow::Cow::Borrowed(info)
    };

    let result = match theme {
        Some(t) => render_fence_blocks_with_theme(content, &effective_info, t),
        None => render_fence_blocks(content, &effective_info),
    }?;
    let doc = result.ok()?;
    (!doc.blocks.is_empty()).then_some(doc)
}

/// Render the companion table blocks for a dual-mode SVG+table fence (such as
/// `incident format=events layout=diagram table=true`) by switching `layout=` to `layout=table`.
pub(super) fn render_fence_table_companion_for_docx(
    info: &str,
    content: &str,
    theme: Option<&Theme>,
) -> Option<FenceBlockDocument> {
    let table_info = replace_layout_attr_with_table(info);
    let result = match theme {
        Some(t) => render_fence_blocks_with_theme(content, &table_info, t),
        None => render_fence_blocks(content, &table_info),
    }?;
    let doc = result.ok()?;
    (!doc.blocks.is_empty()).then_some(doc)
}

pub(super) fn render_svg_fence(
    info: &str,
    content: &str,
    theme: Option<&Theme>,
) -> Option<(Vec<u8>, u32, u32)> {
    let result = match theme {
        Some(t) => render_fence_svg_with_theme(content, info, t),
        None => render_fence_svg(content, info),
    }?;
    let fence_svg = result.ok()?;
    let svg_tag = fence_svg
        .svg
        .find("<svg")
        .map_or(fence_svg.svg.as_str(), |idx| &fence_svg.svg[idx..]);
    let (w, h) = super::parse_svg_dimensions(svg_tag);
    Some((fence_svg.svg.into_bytes(), w, h))
}

fn plain_fence_cell(text: impl Into<String>, is_header: bool) -> FenceTableCell {
    let text = text.into();
    let inlines = if text.is_empty() {
        Vec::new()
    } else {
        vec![FenceInline::Text { text: text.clone() }]
    };
    FenceTableCell {
        inlines,
        text,
        colspan: 1,
        rowspan: 1,
        is_header,
    }
}

fn gov_document_to_fence_blocks(
    lang: &str,
    doc: &GovDocument,
    raw_xml: &[u8],
) -> FenceBlockDocument {
    let mut blocks = Vec::new();
    let kind_label = doc.kind.label();
    let heading = if doc.title.trim().is_empty() {
        kind_label.to_owned()
    } else if doc.title == kind_label {
        doc.title.clone()
    } else {
        format!("{} — {}", doc.title, kind_label)
    };
    blocks.push(FenceBlock::Heading {
        level: 3,
        text: heading,
    });

    if !doc.metadata.is_empty() {
        let headers = vec![
            plain_fence_cell("項目", true),
            plain_fence_cell("値", true),
        ];
        let rows = doc
            .metadata
            .iter()
            .map(|kv| {
                vec![
                    plain_fence_cell(&kv.label, false),
                    plain_fence_cell(&kv.value, false),
                ]
            })
            .collect();
        blocks.push(FenceBlock::Table {
            caption: None,
            headers,
            rows,
        });
    }

    if let Some(svg) = doc.preview_svg.as_deref()
        && !svg.trim().is_empty()
    {
        blocks.push(FenceBlock::Svg {
            svg: svg.to_owned(),
            width: None,
            height: None,
            alt: (!doc.title.trim().is_empty()).then(|| doc.title.clone()),
            caption: None,
        });
    }

    for section in &doc.sections {
        if section.headers.is_empty() && section.rows.is_empty() {
            continue;
        }
        let headers = section
            .headers
            .iter()
            .map(|h| plain_fence_cell(h, true))
            .collect();
        let rows = section
            .rows
            .iter()
            .map(|row| row.iter().map(|c| plain_fence_cell(c, false)).collect())
            .collect();
        blocks.push(FenceBlock::Table {
            caption: (!section.title.trim().is_empty()).then(|| section.title.clone()),
            headers,
            rows,
        });
    }

    if !doc.fields.is_empty() {
        let headers = vec![
            plain_fence_cell("項目パス", true),
            plain_fence_cell("値", true),
        ];
        let rows = doc
            .fields
            .iter()
            .take(200)
            .map(|f| {
                vec![
                    plain_fence_cell(&f.path, false),
                    plain_fence_cell(&f.value, false),
                ]
            })
            .collect();
        blocks.push(FenceBlock::Table {
            caption: Some("XML 項目".to_owned()),
            headers,
            rows,
        });
    }

    if !doc.signatures.is_empty() {
        let verified = crate::xml_signature::verify_official_document_signatures(
            raw_xml,
            &crate::xml_signature::OfflineTrustPolicy::default(),
            1,
        )
        .ok();
        let verified_sigs = match verified.as_ref() {
            Some(crate::xml_signature::OfficialSignatureReport::StandaloneXml { signatures }) => {
                signatures.as_slice()
            }
            _ => &[],
        };
        let items = doc
            .signatures
            .iter()
            .enumerate()
            .map(|(idx, sig)| {
                let mut parts = Vec::new();
                if let Some(cert) = sig.x509_cert.as_ref() {
                    if let Some(cn) = cert.subject_cn.as_deref() {
                        parts.push(cn.to_owned());
                    }
                    if let Some(ca) = cert.authority_hint.as_deref() {
                        parts.push(format!("({ca})"));
                    }
                } else if let Some(subj) = sig.x509_subject_name.as_deref() {
                    parts.push(subj.to_owned());
                }
                if let Some(ts) = sig.xades_signing_time.as_deref() {
                    parts.push(format!("署名時刻: {ts}"));
                }
                if let Some(v) = verified_sigs.get(idx) {
                    let status = if v.integrity_matches() {
                        "署名整合性: 一致"
                    } else if matches!(
                        v.signature_value,
                        sorane_gov_xml::signature::SignatureCheck::Mismatch
                    ) {
                        "署名整合性: 不一致"
                    } else {
                        "署名整合性: 要確認"
                    };
                    parts.push(status.to_owned());
                    if !v.timestamps.is_empty() {
                        parts.push(format!("RFC 3161 タイムスタンプ: {} 件", v.timestamps.len()));
                    }
                }
                if parts.is_empty() {
                    parts.push("XMLDSig 署名要素あり".to_owned());
                }
                vec![FenceInline::Text {
                    text: parts.join(" / "),
                }]
            })
            .collect();
        blocks.push(FenceBlock::Callout {
            kind: "note".to_owned(),
            title: Some(format!("電子署名・タイムスタンプ ({} 件)", doc.signatures.len())),
            blocks: vec![FenceBlock::List {
                ordered: false,
                items,
            }],
        });
    }

    FenceBlockDocument {
        canonical: lang.to_ascii_lowercase(),
        output_kind: FenceOutputKind::StructuredBlocks,
        blocks,
    }
}

/// Inspect a `sorane-gov-xml` fenced block into structured [`FenceBlockDocument`] IR for DOCX.
pub(super) fn render_gov_xml_fence_blocks_for_docx(
    info: &str,
    content: &str,
) -> Option<FenceBlockDocument> {
    let lang = super::fence_routing::fence_language(info).to_ascii_lowercase();
    let doc = GovXmlRegistry::default_builtin()
        .inspect_for_fence(&lang, content.as_bytes())
        .ok()?;
    let fence_doc = gov_document_to_fence_blocks(&lang, &doc, content.as_bytes());
    (!fence_doc.blocks.is_empty()).then_some(fence_doc)
}

/// Render a `sorane-gov-xml` fenced block (`layout=svg`) into an embedded SVG summary card.
pub(super) fn render_gov_xml_svg_fence(info: &str, content: &str) -> Option<(Vec<u8>, u32, u32)> {
    let lang = super::fence_routing::fence_language(info).to_ascii_lowercase();
    let doc = GovXmlRegistry::default_builtin()
        .inspect_for_fence(&lang, content.as_bytes())
        .ok()?;
    let svg = doc.to_summary_svg();
    let svg_tag = svg.find("<svg").map_or(svg.as_str(), |idx| &svg[idx..]);
    let (w, h) = super::parse_svg_dimensions(svg_tag);
    Some((svg.into_bytes(), w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_export_supports_docs_heading_ids_mathml_ruby_tables_and_theme() {
        let dir = tempfile::tempdir().unwrap();
        let theme_dir = dir.path().join("DesignSystems").join("guide");
        std::fs::create_dir_all(&theme_dir).unwrap();
        std::fs::write(
            theme_dir.join("tokens.yaml"),
            "colors:\n  primary: '#0017C1'\n  link: '#0052CC'\n  chart: ['#0017C1', '#059669']\n",
        )
        .unwrap();

        let md = "\
---
title: 案内マニュアル
lang: ja
design_system: guide
---

# 手続

## 手続

{申請|しんせい}と [25]{.tcy} と 《《傍点》》。

式 $E = mc^2$。

| 項目 | 値 |
| --- | --- |
| A <!-- colspan:2 --> | |

```json preview
{\"ok\": true}
```
";
        let out = render_markdown_to_html(
            md,
            &MarkdownHtmlOptions {
                base_dir: Some(dir.path()),
                ..MarkdownHtmlOptions::default()
            },
        )
        .unwrap();
        assert!(out.html.contains("<!DOCTYPE html>"));
        assert!(out.html.contains("<html lang=\"ja\">"));
        assert!(out.html.contains("<title>案内マニュアル</title>"));
        assert!(out.html.contains("<ruby>申請<rt>しんせい</rt></ruby>"));
        assert!(out.html.contains("sorane-tcy"));
        assert!(out.html.contains("sorane-emphasis"));
        assert!(out.html.contains("<math"));
        assert!(out.html.contains("colspan=\"2\""));
        assert!(out.html.contains("#0017c1"));
        assert_eq!(out.headings[0].id, "手続");
        assert_eq!(out.headings[1].id, "手続-1");
    }

    #[test]
    fn html_export_supports_legacy_word_bibliography() {
        let md = "\
```word-bibliography
<b:Sources xmlns:b=\"http://schemas.openxmlformats.org/officeDocument/2006/bibliography\">
  <b:Source>
    <b:Tag>Tanaka_2025</b:Tag>
    <b:SourceType>Book</b:SourceType>
    <b:Author><b:Author><b:NameList><b:Person><b:Last>田中</b:Last></b:Person></b:NameList></b:Author></b:Author>
    <b:Title>研究の方法</b:Title>
    <b:Year>2025</b:Year>
  </b:Source>
</b:Sources>
```

本文 {{cite:Tanaka_2025:1041#12–15}}。

::: bibliography 1041
";
        let html = export_markdown_to_html(md, None, Some("Bib")).unwrap();
        assert!(html.contains("田中"));
        assert!(html.contains("研究の方法"));
    }

    #[test]
    fn select_publication_markdown_redacts_expands_vars_and_preserves_critic_and_frontmatter() {
        let md = "\
---
title: 配布資料
paper: A4
audience: external
manual_profile: student
vars:
  version: \"2.4\"
  secret: INTERNAL_CODE
---

版数: {{vars.version}}

```md
[redacted: literal inside code fence]
```

Host: [redacted: 10.20.30.40]

{++追記++} {--旧文--} {>>著者: メモ<<}

:::internal-only
秘密 {{vars.secret}}
:::

:::answer
模範解答
:::

:::instructor-only
講師限定
:::
";
        let selected = select_publication_markdown(
            md,
            Some(Audience::External),
            Some(ManualProfile::Student),
            CriticMarkup::Preserve,
        )
        .unwrap();
        let body_after_fm = selected.split_once("\n---\n").map_or(selected.as_str(), |(_, b)| b);
        assert!(selected.contains("paper: A4"));
        assert!(body_after_fm.contains("版数: 2.4"));
        assert!(body_after_fm.contains("[redacted: literal inside code fence]"));
        assert!(!body_after_fm.contains("10.20.30.40"));
        assert!(!body_after_fm.contains("INTERNAL_CODE"));
        assert!(!body_after_fm.contains("模範解答"));
        assert!(!body_after_fm.contains("講師限定"));
        assert!(body_after_fm.contains(r"\[REDACTED\]"));
        assert!(body_after_fm.contains(r"\[ 解答欄 \]"));
        assert!(body_after_fm.contains("{++追記++}"));
        assert!(body_after_fm.contains("{--旧文--}"));
        assert!(body_after_fm.contains("{>>著者: メモ<<}"));

        // Open as DOCX and verify CriticMarkup becomes native OOXML tracked changes/comments while
        // `[REDACTED]` and `[ 解答欄 ]` unescape cleanly.
        let opened = super::super::open_markdown(md.as_bytes().to_vec()).unwrap();
        let flow = opened.presentation.flow.as_deref().unwrap();
        assert!(!flow.comments.is_empty(), "expected Word comment preserved");
        let text: String = ibis_doc_model::flow_command::all_paragraphs(flow)
            .into_iter()
            .map(|p| p.text())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("版数: 2.4"), "{text}");
        assert!(text.contains("[REDACTED]"), "{text}");
        assert!(text.contains("[ 解答欄 ]"), "{text}");
        assert!(!text.contains("10.20.30.40"), "{text}");
        assert!(!text.contains("INTERNAL_CODE"), "{text}");
        assert!(!text.contains("模範解答"), "{text}");
        assert!(!text.contains("講師限定"), "{text}");
    }

    #[test]
    fn delegated_svg_fences_and_upgraded_renderers_roundtrip_losslessly_through_docx() {
        let large_qr = "https://docs.sorane.dev/".to_owned() + &"a".repeat(320);
        let md = format!(
            "\
# Diagrams

```packet
bits: 16
fields:
  - {{ name: Type, bits: 4 }}
  - {{ name: Len, bits: 12 }}
```

```bitfield bits=8
0-3: EN
4-7: MODE
```

```geojson
{{\"type\":\"Feature\",\"geometry\":{{\"type\":\"Point\",\"coordinates\":[139.7,35.6]}},\"properties\":{{\"name\":\"Tokyo\"}}}}
```

```jsoncanvas
{{\"nodes\":[{{\"id\":\"n1\",\"type\":\"text\",\"text\":\"Canvas Node\",\"x\":0,\"y\":0,\"width\":120,\"height\":60}}],\"edges\":[]}}
```

```otel-trace preview
spans:
  - {{ id: s1, service: edge, name: handle, start_ms: 0, duration_ms: 15, status: ok }}
```

```abnf preview
rule = \"ok\" / \"err\"
```

```svgbob
+---+   +---+
| A |-->| B |
+---+   +---+
```

```dot
digraph G {{ A -> B; }}
```

```d2
x -> y: link
```

```qr ec=H size=220
https://docs.sorane.dev
```

```qr
{large_qr}
```
"
        );
        let opened = super::super::open_markdown(md.as_bytes().to_vec()).unwrap();
        let svg_count = opened
            .presentation
            .media
            .iter()
            .filter(|m| matches!(m.format, ibis_doc_model::MediaFormat::Svg))
            .count();
        assert_eq!(svg_count, 11, "expected 11 SVG diagrams embedded");

        let docx = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .unwrap();
        let exported = super::super::export_docx_to_markdown(&docx).unwrap();
        for expected in [
            "```packet",
            "```bitfield bits=8",
            "```geojson",
            "```jsoncanvas",
            "```otel-trace preview",
            "```abnf preview",
            "```svgbob",
            "```dot",
            "```d2",
            "```qr ec=H size=220",
            &large_qr,
        ] {
            assert!(
                exported.contains(expected),
                "missing `{expected}` in exported markdown:\n{exported}"
            );
        }
    }

    #[test]
    fn ooxml_native_extensions_remain_intact_alongside_sorane_mark() {
        let md = "\
---
title: OOXML 拡張回帰テスト
---

# 見出し {#sec_main}

インライン数式 $ \\alpha + \\beta $ と {++追記++}。

{{seq:equation}} {#eq_one}

参照 ({{ref:eq_one}}) と引用 {{cite:Tanaka_2025:1041}}。

```word-bibliography
<b:Sources xmlns:b=\"http://schemas.openxmlformats.org/officeDocument/2006/bibliography\">
  <b:Source>
    <b:Tag>Tanaka_2025</b:Tag>
    <b:SourceType>Book</b:SourceType>
    <b:Author><b:Author><b:NameList><b:Person><b:Last>田中</b:Last></b:Person></b:NameList></b:Author></b:Author>
    <b:Title>回帰検証</b:Title>
    <b:Year>2025</b:Year>
  </b:Source>
</b:Sources>
```

::: bibliography 1041

| A <!-- colspan:2 --> | |
| --- | --- |
| L | R |

```chart
type: bar
categories: [Q1, Q2]
series:
  - Sales: [10, 20]
```

```raci
roles: [Dev, Lead]
tasks:
  - name: Review
    assignments: { Dev: R, Lead: A }
```

```browser html annotate=true
<button data-spec-id=\"btn-submit\">Submit</button>
```
";
        let opened = super::super::open_markdown(md.as_bytes().to_vec()).unwrap();
        let flow = opened.presentation.flow.as_deref().unwrap();
        let has_math = ibis_doc_model::flow_command::all_paragraphs(flow)
            .into_iter()
            .flat_map(|p| &p.runs)
            .any(|r| matches!(r.kind, ibis_doc_model::FlowRunKind::Math { .. }));
        assert!(has_math, "expected native OMML math run");
        let has_chart = ibis_doc_model::flow_command::all_paragraphs(flow)
            .into_iter()
            .flat_map(|p| &p.runs)
            .any(|r| {
                matches!(
                    &r.kind,
                    ibis_doc_model::FlowRunKind::Shape(shape)
                        if matches!(shape.kind, ibis_doc_model::ShapeKind::Chart(_))
                )
            });
        assert!(has_chart, "expected native OOXML chart run");
        assert!(
            flow.body
                .iter()
                .filter(|b| matches!(b, ibis_doc_model::Block::Table(_)))
                .count()
                >= 2,
            "expected merged table and native raci table"
        );
        let docx = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .unwrap();
        let exported = super::super::export_docx_to_markdown(&docx).unwrap();
        assert!(exported.contains("{{seq:equation}}"), "{exported}");
        assert!(exported.contains("{{ref:eq_one}}"), "{exported}");
        assert!(exported.contains("{{cite:Tanaka_2025:1041}}"), "{exported}");
        assert!(exported.contains("::: bibliography"), "{exported}");
        assert!(exported.contains("colspan:2"), "{exported}");
        assert!(exported.contains("```chart"), "{exported}");
        assert!(exported.contains("```browser html annotate=true"), "{exported}");
    }

    #[test]
    fn html_export_resolves_companion_css_and_dtcg_theme_tokens() {
        let dir = tempfile::tempdir().unwrap();

        let css_dir = dir.path().join("DesignSystems").join("cssbrand");
        std::fs::create_dir_all(&css_dir).unwrap();
        std::fs::write(
            css_dir.join("tokens.yaml"),
            "colors:\n  primary: 'var(--brand-primary)'\n",
        )
        .unwrap();
        std::fs::write(
            css_dir.join("tokens.css"),
            ":root { --brand-primary: #123456; }\n",
        )
        .unwrap();

        let css_md = "---\ntitle: CSS Theme\ndesign_system: cssbrand\n---\n\n# Heading\n";
        let css_out = render_markdown_to_html(
            css_md,
            &MarkdownHtmlOptions {
                base_dir: Some(dir.path()),
                ..MarkdownHtmlOptions::default()
            },
        )
        .unwrap();
        assert!(
            css_out.html.to_ascii_lowercase().contains("#123456"),
            "expected resolved CSS token in HTML:\n{}",
            css_out.html
        );

        let dtcg_dir = dir.path().join("DesignSystems").join("dtcgbrand");
        std::fs::create_dir_all(&dtcg_dir).unwrap();
        std::fs::write(
            dtcg_dir.join("tokens.yaml"),
            "colors:\n  primary: '{color.primary}'\n",
        )
        .unwrap();
        std::fs::write(
            dtcg_dir.join("tokens.json"),
            r##"{"color":{"primary":{"$type":"color","$value":"#654321"}}}"##,
        )
        .unwrap();

        let dtcg_md = "---\ntitle: DTCG Theme\ndesign_system: dtcgbrand\n---\n\n# Heading\n";
        let dtcg_out = render_markdown_to_html(
            dtcg_md,
            &MarkdownHtmlOptions {
                base_dir: Some(dir.path()),
                ..MarkdownHtmlOptions::default()
            },
        )
        .unwrap();
        assert!(
            dtcg_out.html.to_ascii_lowercase().contains("#654321"),
            "expected resolved DTCG token in HTML:\n{}",
            dtcg_out.html
        );
    }

    #[test]
    fn gpx_preview_svg_fence_roundtrips_through_docx() {
        let gpx = r#"<gpx version="1.1"><trk><name>Route</name><trkseg><trkpt lat="35.6" lon="139.7"><ele>40</ele></trkpt><trkpt lat="35.7" lon="139.8"><ele>60</ele></trkpt></trkseg></trk></gpx>"#;
        let md = format!("# GPX\n\n```gpx preview\n{gpx}\n```\n\n```gpx preview view=profile\n{gpx}\n```\n");
        let opened = super::super::open_markdown(md.as_bytes().to_vec()).unwrap();
        let svg_count = opened
            .presentation
            .media
            .iter()
            .filter(|m| matches!(m.format, ibis_doc_model::MediaFormat::Svg))
            .count();
        assert_eq!(svg_count, 2, "expected 2 GPX SVG previews embedded");

        let docx = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .unwrap();
        let exported = super::super::export_docx_to_markdown(&docx).unwrap();
        assert!(exported.contains("```gpx preview\n"), "{exported}");
        assert!(exported.contains("```gpx preview view=profile\n"), "{exported}");
    }

    #[test]
    fn themed_svg_fence_uses_design_system_theme_in_docx() {
        let dir = tempfile::tempdir().unwrap();
        let theme_dir = dir.path().join("DesignSystems").join("brand");
        std::fs::create_dir_all(&theme_dir).unwrap();
        std::fs::write(
            theme_dir.join("tokens.yaml"),
            "colors:\n  primary: '#123456'\n",
        )
        .unwrap();

        let md = "\
---
title: Themed Diagram
design_system: brand
---

# Packet

```packet
bits: 16
fields:
  - { name: Type, bits: 4 }
  - { name: Len, bits: 12 }
```
";
        let opened = super::super::open_markdown_with_design_system_dirs(
            md.as_bytes().to_vec(),
            Some(dir.path()),
            None,
        )
        .unwrap();
        let svg = opened
            .presentation
            .media
            .iter()
            .find(|m| matches!(m.format, ibis_doc_model::MediaFormat::Svg))
            .and_then(|m| std::str::from_utf8(&m.data).ok())
            .expect("expected SVG packet diagram");
        assert!(
            svg.to_ascii_lowercase().contains("#123456"),
            "expected design system primary color `#123456` in packet SVG:\n{svg}"
        );
    }

    #[test]
    fn html_export_supports_ansi_terminal_preview() {
        let md = "```ansi preview\n\x1b[32mOK\x1b[0m build passed\n```\n";
        let out = render_markdown_to_html(md, &MarkdownHtmlOptions::default()).unwrap();
        assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
        assert!(out.html.contains("OK"), "{}", out.html);
        assert!(out.html.contains("build passed"), "{}", out.html);
    }

    #[test]
    fn single_source_policy_renders_docx_pptx_and_rag_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let chapters = dir.path().join("chapters");
        std::fs::create_dir_all(&chapters).unwrap();
        std::fs::write(
            dir.path().join("facts.yaml"),
            "portal_users: \"8,500万人\"\n",
        )
        .unwrap();
        std::fs::write(
            chapters.join("intro.md"),
            concat!(
                "---\n",
                "title: 共通章\n",
                "---\n\n",
                "# 第1 重点施策\n\n",
                "マイナポータル利用登録数は{{vars.portal_users}}であり、強靭なAX[^ax]を進める。\n\n",
                ":::only[doc]\n",
                "本編専用の詳細記述。\n\n",
                "```policy-refs\n",
                "- 1-27\n",
                "```\n",
                ":::\n\n",
                ":::only[slides]\n",
                "- 概要紙用の要約ポイント（{{vars.portal_users}}）\n",
                ":::\n\n",
                ":::notes\n",
                "発表者メモ: 最新の登録数を口頭補足。\n",
                ":::\n",
            ),
        )
        .unwrap();

        let main_md = concat!(
            "---\n",
            "marp: true\n",
            "title: 令和8年重点計画PoC\n",
            "vars_file: ./facts.yaml\n",
            "---\n\n",
            "::: include chapters/intro.md\n\n",
            ":::only[doc]\n",
            "```policy-list\n",
            "- id: 1-27\n",
            "  title: マイナンバーカードと在留カードとの一体化\n",
            "  overview:\n",
            "    - \"{強靭|きょうじん}な本人確認基盤を整備する。\"\n",
            "  goals:\n",
            "    - 令和8年度中に運用を開始する。\n",
            "  lead_ministry: デジタル庁\n",
            "  related_ministries: [法務省, 出入国在留管理庁]\n",
            "- id: 1-31\n",
            "  title: Visit Japan Web の安定運用\n",
            "  overview: 入国手続のオンライン化を維持する。\n",
            "  lead_ministry: デジタル庁\n",
            "  related_ministries: —\n",
            "```\n",
            ":::\n\n",
            "[^ax]: AIを前提として業務を見直すこと。\n",
        );

        // 1. DOCX path: includes doc, excludes slides/notes, renders 2-col bordered FlowTable + policy-refs
        let opened_docx =
            super::super::open_markdown_with_base_dir(main_md.as_bytes().to_vec(), Some(dir.path()))
                .unwrap();
        let flow = opened_docx.presentation.flow.as_deref().unwrap();
        assert!(!flow.footnotes.is_empty(), "expected native DOCX footnote");
        let policy_tables: Vec<_> = flow
            .body
            .iter()
            .filter_map(|b| match b {
                ibis_doc_model::Block::Table(t) => Some(t),
                _ => None,
            })
            .collect();
        assert_eq!(policy_tables.len(), 1, "expected policy-list table");
        assert_eq!(policy_tables[0].columns.len(), 2);
        assert!(policy_tables[0].rows[0].cant_split);

        let all_text: String = ibis_doc_model::flow_command::all_paragraphs(flow)
            .into_iter()
            .map(|p| p.text())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(all_text.contains("8,500万人"), "{all_text}");
        assert!(all_text.contains("本編専用の詳細記述"), "{all_text}");
        assert!(all_text.contains("【施策例】"), "{all_text}");
        assert!(
            all_text.contains("1-27\u{3000}マイナンバーカードと在留カードとの一体化"),
            "{all_text}"
        );
        assert!(all_text.contains("【取組概要】"), "{all_text}");
        assert!(all_text.contains("【主担当府省庁】"), "{all_text}");
        assert!(!all_text.contains("概要紙用の要約ポイント"), "{all_text}");
        assert!(!all_text.contains("発表者メモ"), "{all_text}");

        let has_ruby = ibis_doc_model::flow_command::all_paragraphs(flow)
            .into_iter()
            .flat_map(|p| &p.runs)
            .any(|r| matches!(r.kind, ibis_doc_model::FlowRunKind::Ruby { .. }));
        assert!(has_ruby, "expected native ruby inside policy card");

        let docx_bytes = opened_docx
            .source
            .save(&opened_docx.presentation, crate::SaveOptions::default())
            .unwrap();
        assert!(docx_bytes.starts_with(b"PK"));

        // 2. PPTX path: includes slides, excludes doc, keeps :::notes in Slide.notes
        let opened_pptx = super::super::open_markdown_presentation_with_base_dir(
            main_md.as_bytes().to_vec(),
            Some(dir.path()),
        )
        .unwrap();
        assert!(!opened_pptx.presentation.slides.is_empty());
        let slide0 = &opened_pptx.presentation.slides[0];
        assert!(slide0.notes.contains("発表者メモ"), "notes={:?}", slide0.notes);
        let slide_text: String = slide0
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .map(|b| b.text())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(slide_text.contains("概要紙用の要約ポイント（8,500万人）"), "{slide_text}");
        assert!(!slide_text.contains("本編専用の詳細記述"), "{slide_text}");
        let pptx_bytes = opened_pptx
            .source
            .save(&opened_pptx.presentation, crate::SaveOptions::default())
            .unwrap();
        assert!(pptx_bytes.starts_with(b"PK"));

        // 3. RAG chunks JSON & JSONL path: footnote attached + policy expanded + metadata populated
        let chunks_json =
            export_markdown_chunks_json(main_md, Some(dir.path()), &[], Some(400)).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&chunks_json).unwrap();
        let chunks = parsed["chunks"].as_array().unwrap();
        assert!(!chunks.is_empty());
        let combined_text: String = chunks
            .iter()
            .filter_map(|c| c["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n---\n");
        assert!(combined_text.contains("AIを前提として業務を見直すこと"), "{combined_text}");
        assert!(combined_text.contains("施策 1-27: マイナンバーカードと在留カードとの一体化"), "{combined_text}");
        assert!(
            chunks
                .iter()
                .any(|c| c["metadata"]["lead_ministries"] == serde_json::json!(["デジタル庁"])),
            "{chunks:#?}"
        );

        let jsonl = export_markdown_chunks_jsonl(
            main_md,
            Some(dir.path()),
            &[],
            Some(400),
            Some("poc.md"),
        )
        .unwrap();
        let first_line: serde_json::Value =
            serde_json::from_str(jsonl.lines().next().unwrap()).unwrap();
        assert_eq!(first_line["doc_id"], "poc.md");
    }

    #[test]
    fn phase2_gov_cabinet_sections_toc_columns_and_table_directives_work() {
        let md = r#"---
title: デジタル社会の実現に向けた重点計画
subtitle: 令和8年7月
date: 令和8年7月21日 閣議決定
author: デジタル庁
style_set: gov-cabinet
cover: true
---

::: toc depth=4

# 第１ 重点計画の位置づけ

本文段落の１字下げを確認する。既に全角空白から始まる段落ではないため字下げされる。

○ ぶら下げインデント対象の丸印項目。複数行に折り返された際も２行目以降が１字分下がって整列することを確認する。

① 丸数字の項目が適切にぶら下げインデントされる。

（１） 括弧数字の項目が適切にぶら下げインデントされる。

ア カタカナ項目が適切にぶら下げインデントされる。

## １．重点戦略の概要

### （１）行政分野の取組

#### ① マイナンバーカード利活用[^fn1]

::: columns 2 widths=40,60
**左原則**: 利用者中心のサービス設計

- 原則１
|||
**右詳細**: 官民連携で推進する。

1. 具体的取組A
:::

<!-- table: cant-split borderless widths=30,70 -->
| 原則 | 内容 |
|---|---|
| 原則１ | 国民本位のデジタル改革 |

::: section break=next-page orientation=portrait columns=1 page_number=1

# 第２ 重点政策一覧

2段組セクションでもTOCやレイアウトが破綻しない[^fn2]。

::: section break=end orientation=landscape columns=2 column_gap=8mm footer="{page}"

[^fn1]: 脚注テキストも小フォント明朝・ぶら下げインデントで組版される。
[^fn2]: 2つ目の脚注テキスト。
"#;

        let opened = super::super::open_markdown(md.as_bytes().to_vec()).unwrap();
        let flow = opened.presentation.flow.as_deref().expect("expected FlowDocument");

        // 1. cover & footer & gov-cabinet profile
        assert!(flow.title_page, "expected title_page=true when cover=true");
        assert!(!flow.footer.is_empty(), "expected default centered footer");
        assert_eq!(flow.styles.defaults_run.east_asian_font.as_deref(), Some("BIZ UDMincho"));
        assert_eq!(flow.styles.defaults_run.size, Some(1050));
        let h1_id = flow.styles.paragraph_style_named("heading 1").unwrap();
        let h1_style = &flow.styles.styles[h1_id];
        assert_eq!(h1_style.run.east_asian_font.as_deref(), Some("BIZ UDGothic"));
        assert_eq!(h1_style.run.bold, Some(true));
        let fn_id = flow.styles.paragraph_style_named("footnote text").unwrap();
        assert_eq!(flow.styles.styles[fn_id].run.size, Some(850));
        assert!(flow.styles.styles[fn_id].para.first_line.unwrap_or(0) < 0);

        // Cover page + page break + TOC + body
        let body_texts: Vec<String> = flow
            .body
            .iter()
            .filter_map(|b| match b {
                ibis_doc_model::Block::Paragraph(p) => Some(p.text()),
                _ => None,
            })
            .collect();
        assert!(
            body_texts.iter().any(|t| t == "デジタル社会の実現に向けた重点計画"),
            "{body_texts:?}"
        );
        assert!(body_texts.iter().any(|t| t == "令和8年7月21日 閣議決定"), "{body_texts:?}");

        // 2. TOC depth=4 includes H1..H4 entries with Tab + PageRef
        let toc_paras: Vec<&ibis_doc_model::FlowParagraph> = flow
            .body
            .iter()
            .filter_map(|b| match b {
                ibis_doc_model::Block::Paragraph(p) => Some(p),
                _ => None,
            })
            .skip_while(|p| !p.field_start.as_deref().is_some_and(|s| s.starts_with("TOC")))
            .take_while(|p| !p.field_end || p.field_start.as_deref().is_some_and(|s| s.starts_with("TOC")))
            .collect();
        assert!(
            toc_paras.len() >= 4,
            "expected H1..H4 in TOC (got {} entries)",
            toc_paras.len()
        );
        let toc_joined: String = toc_paras.iter().map(|p| p.text()).collect::<Vec<_>>().join("\n");
        assert!(toc_joined.contains("マイナンバーカード利活用"), "{toc_joined}");
        assert!(
            toc_paras[0]
                .runs
                .iter()
                .any(|r| matches!(r.kind, ibis_doc_model::FlowRunKind::PageRef { .. })),
            "expected PageRef in TOC entry"
        );
        assert!(
            toc_paras[0]
                .direct
                .tabs
                .iter()
                .any(|t| t.stop.as_ref().is_some_and(|s| s.align == ibis_doc_model::TabAlign::Right)),
            "expected right-aligned tab stop on TOC entry"
        );

        // 3. Japanese 1字下げ & ぶら下げインデント
        let mut checked_body_indent = false;
        let mut checked_circle = false;
        let mut checked_circled_num = false;
        let mut checked_paren_num = false;
        let mut checked_katakana = false;
        for b in &flow.body {
            if let ibis_doc_model::Block::Paragraph(p) = b {
                let t = p.text();
                if t.starts_with("本文段落の１字下げ") {
                    assert!(p.direct.first_line.unwrap_or(0) > 0, "expected 1-em indent: {:?}", p.direct);
                    checked_body_indent = true;
                } else if t.starts_with('○') {
                    assert!(p.direct.left.unwrap_or(0) > 0 && p.direct.first_line.unwrap_or(0) < 0);
                    checked_circle = true;
                } else if t.starts_with("① 丸数字") {
                    assert!(p.direct.left.unwrap_or(0) > 0 && p.direct.first_line.unwrap_or(0) < 0);
                    checked_circled_num = true;
                } else if t.starts_with("（１） 括弧数字") {
                    assert!(p.direct.left.unwrap_or(0) > 0 && p.direct.first_line.unwrap_or(0) < 0);
                    checked_paren_num = true;
                } else if t.starts_with("ア ") {
                    assert!(p.direct.left.unwrap_or(0) > 0 && p.direct.first_line.unwrap_or(0) < 0);
                    checked_katakana = true;
                }
            }
        }
        assert!(
            checked_body_indent && checked_circle && checked_circled_num && checked_paren_num && checked_katakana,
            "missing indent checks: body={checked_body_indent}, circle={checked_circle}, circled={checked_circled_num}, paren={checked_paren_num}, kana={checked_katakana}"
        );

        // 4. ::: columns 2 + <!-- table: cant-split borderless widths=30,70 -->
        let tables: Vec<&ibis_doc_model::FlowTable> = flow
            .body
            .iter()
            .filter_map(|b| match b {
                ibis_doc_model::Block::Table(t) => Some(t),
                _ => None,
            })
            .collect();
        assert_eq!(tables.len(), 2, "expected columns table + directive pipe table");
        for tbl in &tables {
            assert_eq!(tbl.columns.len(), 2);
            assert!(tbl.columns[1] > tbl.columns[0], "expected ~40/60 or 30/70 column split: {:?}", tbl.columns);
            assert!(tbl.rows.iter().all(|r| r.cant_split));
            assert!(tbl.borders.iter().all(|b| matches!(b, Some(None))));
        }

        // 5. Final section (break=end orientation=landscape columns=2)
        assert!(flow.page.size.width > flow.page.size.height, "expected landscape page");
        assert_eq!(flow.page.columns.count, 2);

        // 6. Save & reopen .docx roundtrip
        let docx_bytes = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .unwrap();
        assert!(docx_bytes.starts_with(b"PK"));
        let reopened = crate::read(&docx_bytes).unwrap();
        assert!(reopened.flow.is_some());
    }

    #[test]
    fn phase2_two_column_toc_computes_single_column_tab_width() {
        let md = r#"---
size: a4
orientation: landscape
columns: 2
margins: 20mm
---

::: toc depth=2

# 第一章

## 第一節

::: section break=end orientation=landscape columns=2 column_gap=10mm
"#;
        let opened = super::super::open_markdown(md.as_bytes().to_vec()).unwrap();
        let flow = opened.presentation.flow.as_deref().expect("expected FlowDocument");
        let toc_entry = flow
            .body
            .iter()
            .filter_map(|b| match b {
                ibis_doc_model::Block::Paragraph(p) => Some(p),
                _ => None,
            })
            .find(|p| p.field_start.as_deref().is_some_and(|s| s.starts_with("TOC")))
            .expect("expected TOC entry");
        let tab_pos = toc_entry
            .direct
            .tabs
            .iter()
            .find_map(|t| t.stop.as_ref().map(|s| s.position))
            .expect("expected right tab stop");
        let full_usable = flow.page.size.width - flow.page.left - flow.page.right;
        assert!(
            tab_pos < full_usable / 2,
            "expected 2-column TOC tab width ({tab_pos}) < half usable width ({full_usable})"
        );
    }

    #[test]
    fn phase3_a4_landscape_sheet_roadmap_arch_and_ruby_pptx() {
        let md = r#"---
marp: true
size: A4-landscape
density: sheet
paginate: true
---

# 重点計画の概要（全体像）

{強靭|きょうじん}なデジタル基盤と{利便|りべん}性の向上。

```sheet
legend_frame: 令和8年 重点計画 全体像
banner:
  text: 国民本位のデジタル社会の実現
  sub: AIを前提とした業務改革（AI-Ready）
  color: navy
sidebar:
  title: 共通基盤
  badge: 基盤
  color: teal
  items:
    - ガバメントクラウド
    - ベース・レジストリ
rows:
  - height_ratio: 1.0
    arrow_between: true
    cols:
      - title: 国民向けサービス
        badge: Pillar 1
        color: blue
        items:
          - マイナンバーカード搭載
      - title: 重点分野マトリクス
        kind: matrix
        color: green
        panels:
          - title: 医療
            items:
              - 電子カルテ共有
          - title: 防災
            items:
              - 避難行動支援
          - title: 交通
            items:
              - 自動運転移動サービス
          - title: 教育
            items:
              - 校務DX推進
      - kind: callout-cloud
        title: 目指す姿
        color: purple
        items:
          - 誰一人取り残されない
notes:
  - "※ 令和8年度末を目標に各府省庁が順次展開。"
```

---

# 重点政策の工程表

```roadmap
title: 地方システム標準化・マイナ移行スケジュール
periods: [2025, 2026, 2027, 2028]
releases:
  - period: 2
    label: R8閣議決定
    color: red
dependencies:
  - from_lane: 1
    from_period: 2
    to_lane: 2
    to_period: 3
lanes:
  - label: 自治体標準化
    color: blue
    items:
      - label: 基準適合移行
        start: 1
        span: 2
        row: 1
        style: chevron
      - label: 特定移行フォロー
        start: 3
        span: 2
        row: 2
        style: chevron
  - label: マイナンバー利活用
    color: teal
    items:
      - label: 在留カード一体化
        start: 2
        span: 2
        milestone: true
        style: chevron
```

---

# 官民連携データ連携アーキテクチャ

```arch
title: 行政・民間データ連携基盤
direction: LR
zones:
  - label: 国民・民間
    nodes:
      - id: user
        label: 国民・利用者
        icon: gov:citizen
      - id: cloud_note
        label: 申請手続ゼロ
        shape: cloud
        icon: gov:mynumber
  - label: 政府共通基盤
    nodes:
      - id: da
        label: デジタル庁連携基盤
        icon: gov:agency
edges:
  - from: user
    to: da
    label: TLS 1.3
    style: dashed
    color: red
notes:
  - "※ ガバメントクラウド上の共通API経由で連携。"
```
"#;
        let opened = super::super::open_markdown_presentation(md.as_bytes().to_vec()).unwrap();
        assert_eq!(opened.presentation.slide_size.width, 10_692_000);
        assert_eq!(opened.presentation.slide_size.height, 7_560_000);
        assert_eq!(opened.presentation.slides.len(), 3);

        // Slide 1: ruby superscript annotation + nested overview sheet shapes + legend frame + note
        let slide0_text: String = opened.presentation.slides[0]
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .map(|b| b.text())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(slide0_text.contains("令和8年 重点計画 全体像"), "{slide0_text}");
        assert!(slide0_text.contains("国民本位のデジタル社会の実現"), "{slide0_text}");
        assert!(slide0_text.contains("ガバメントクラウド"), "{slide0_text}");
        assert!(slide0_text.contains("電子カルテ共有"), "{slide0_text}");
        assert!(slide0_text.contains("令和8年度末を目標"), "{slide0_text}");
        let has_raised_ruby = opened.presentation.slides[0]
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .flat_map(|b| &b.paragraphs)
            .flat_map(|p| &p.runs)
            .any(|r| r.text == "(きょうじん)" && r.style.baseline > 0);
        assert!(has_raised_ruby, "expected superscript ruby annotation in PPTX");

        // Slide 2 & 3: enhanced roadmap + arch
        let slide1_text: String = opened.presentation.slides[1]
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .map(|b| b.text())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(slide1_text.contains("★ R8閣議決定"), "{slide1_text}");
        assert!(slide1_text.contains("特定移行フォロー"), "{slide1_text}");

        let slide2_text: String = opened.presentation.slides[2]
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .map(|b| b.text())
            .collect::<Vec<_>>()
            .join("\n");
        let has_gov_agency_icon = slide2_text.contains("[庁]")
            || opened.presentation.slides[2].shapes.iter().any(|sh| {
                matches!(
                    &sh.kind,
                    ibis_doc_model::ShapeKind::Picture(p) if p.alt_text.title == "gov:agency"
                )
            });
        assert!(has_gov_agency_icon, "expected gov:agency SVG icon or [庁] badge: {slide2_text}");
        assert!(slide2_text.contains("ガバメントクラウド上の共通API経由"), "{slide2_text}");

        // Custom arbitrary WxH preset (`960pt x 680.4pt`)
        let custom_md = "---\nsize: 960pt x 680.4pt\n---\n\n# カスタムA4横\n";
        let custom_pres = super::super::open_markdown_presentation(custom_md.as_bytes().to_vec()).unwrap();
        assert_eq!(custom_pres.presentation.slide_size.width, 12_192_000);
        assert_eq!(custom_pres.presentation.slide_size.height, 8_641_080);

        let pptx_bytes = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .unwrap();
        assert!(pptx_bytes.starts_with(b"PK"));
        let reopened = crate::read(&pptx_bytes).unwrap();
        assert_eq!(reopened.slides.len(), 3);
    }

    #[test]
    fn phase3_priority_policy_program_four_deliverables_e2e() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("chapters")).unwrap();

        std::fs::write(
            dir.path().join("facts.yaml"),
            concat!(
                "cabinet_date: \"令和8年7月21日 閣議決定\"\n",
                "myportal_users: \"8,500万人\"\n",
                "cloud_deadline: \"令和8年度末\"\n",
            ),
        )
        .unwrap();

        std::fs::write(
            dir.path().join("chapters/ch01.md"),
            concat!(
                ":::only[doc,full,rag]\n",
                "# 第１ デジタル社会の実現に向けた基本的な考え方\n\n",
                "国民本位のAIを前提とした業務改革[^ai]を推進し、マイナポータル利用登録者{{vars.myportal_users}}の基盤を活かす。\n\n",
                "○ 行政手続のオンライン完結を原則とする。\n\n",
                "```policy-refs\n",
                "- id: \"1-27\"\n",
                "- id: \"2-1\"\n",
                "```\n",
                ":::\n\n",
                ":::only[slides,summary]\n",
                "# 令和8年 重点計画の全体像（{{vars.cabinet_date}}）\n\n",
                "```sheet\n",
                "legend_frame: 第１章 全体戦略\n",
                "banner:\n",
                "  text: AI-Readyな行政基盤と{{vars.myportal_users}}規模の国民接点\n",
                "  color: navy\n",
                "cols:\n",
                "  - title: マイナ・在留カード一体化\n",
                "    badge: \"1-27\"\n",
                "    items:\n",
                "      - オンライン完結手続の維持\n",
                "  - title: 自治体システム標準化\n",
                "    badge: \"2-1\"\n",
                "    items:\n",
                "      - \"目標: {{vars.cloud_deadline}}\"\n",
                "```\n",
                ":::\n\n",
                ":::notes\n",
                "閣議決定日 {{vars.cabinet_date}} に基づく概要説明用スクリプト。\n",
                ":::\n",
            ),
        )
        .unwrap();

        std::fs::write(
            dir.path().join("chapters/policies.md"),
            concat!(
                ":::only[doc,full,rag]\n",
                "::: section break=next-page orientation=landscape columns=1 page_number=1\n\n",
                "# 第２ 重点政策一覧\n\n",
                "```policy-list\n",
                "- id: \"1-27\"\n",
                "  title: \"マイナンバーカードと在留カードとの一体化\"\n",
                "  pillar: 行政DX\n",
                "  overview:\n",
                "    - \"{強靭|きょうじん}な在留管理基盤とオンライン手続を実現（{{vars.myportal_users}}基盤連携）。\"\n",
                "  goals:\n",
                "    - \"{{vars.cloud_deadline}}までに機能提供。\"\n",
                "  lead_ministry: デジタル庁\n",
                "  related_ministries: [法務省]\n",
                "  deadline: \"{{vars.cloud_deadline}}\"\n",
                "- id: \"2-1\"\n",
                "  title: \"地方公共団体情報システムの統一・標準化\"\n",
                "  pillar: 自治体DX\n",
                "  overview:\n",
                "    - \"ガバメントクラウド移行と特定移行フォローを実施。\"\n",
                "  goals:\n",
                "    - \"{{vars.cloud_deadline}}目標の達成。\"\n",
                "  lead_ministry: デジタル庁\n",
                "  related_ministries: [総務省]\n",
                "  deadline: \"{{vars.cloud_deadline}}\"\n",
                "```\n",
                ":::\n",
            ),
        )
        .unwrap();

        let main_md = concat!(
            "---\n",
            "title: デジタル社会の実現に向けた重点計画\n",
            "date: \"{{vars.cabinet_date}}\"\n",
            "author: デジタル庁\n",
            "style_set: gov-cabinet\n",
            "cover: true\n",
            "marp: true\n",
            "size: A4-landscape\n",
            "density: sheet\n",
            "vars_file: facts.yaml\n",
            "---\n\n",
            "::: toc depth=2\n\n",
            "::: include chapters/ch01.md\n\n",
            "::: include chapters/policies.md\n\n",
            "::: section break=end orientation=landscape\n\n",
            "[^ai]: 業務プロセスそのものをAI活用前提で見直す考え方（AI-Ready）。\n",
        );

        // Deliverable 1 & 2: 本編 + 重点政策一覧 DOCX (contains both portrait body & landscape policy-list section)
        let opened_docx = super::super::open_markdown_with_base_dir(
            main_md.as_bytes().to_vec(),
            Some(dir.path()),
        )
        .unwrap();
        let flow = opened_docx.presentation.flow.as_deref().unwrap();
        assert!(flow.title_page, "expected cover page");
        assert!(!flow.footnotes.is_empty(), "expected footnote");
        assert!(flow.page.size.width > flow.page.size.height, "expected landscape ending section");
        let policy_tables: Vec<_> = flow
            .body
            .iter()
            .filter_map(|b| match b {
                ibis_doc_model::Block::Table(t) => Some(t),
                _ => None,
            })
            .collect();
        assert_eq!(policy_tables.len(), 1, "expected policy-list table");
        assert_eq!(policy_tables[0].columns.len(), 2);
        assert_eq!(policy_tables[0].rows.len(), 1, "expected 1 side-by-side row of 2 policy cards");
        assert_eq!(policy_tables[0].rows[0].cells.len(), 2);
        assert!(policy_tables[0].rows.iter().all(|r| r.cant_split));
        let docx_text: String = ibis_doc_model::flow_command::all_paragraphs(flow)
            .into_iter()
            .map(|p| p.text())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(docx_text.contains("8,500万人"), "{docx_text}");
        assert!(docx_text.contains("1-27\u{3000}マイナンバーカードと在留カードとの一体化"), "{docx_text}");
        assert!(!docx_text.contains("概要説明用スクリプト"), "{docx_text}");
        let docx_bytes = opened_docx
            .source
            .save(&opened_docx.presentation, crate::SaveOptions::default())
            .unwrap();
        assert!(docx_bytes.starts_with(b"PK"));

        // Deliverable 3: 概要紙 A4-landscape PPTX
        let opened_pptx = super::super::open_markdown_presentation_with_base_dir(
            main_md.as_bytes().to_vec(),
            Some(dir.path()),
        )
        .unwrap();
        assert_eq!(opened_pptx.presentation.slide_size.width, 10_692_000);
        assert_eq!(opened_pptx.presentation.slide_size.height, 7_560_000);
        assert_eq!(opened_pptx.presentation.slides.len(), 1);
        let slide0 = &opened_pptx.presentation.slides[0];
        assert!(slide0.notes.contains("令和8年7月21日 閣議決定"), "notes={:?}", slide0.notes);
        let slide0_text: String = slide0
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .map(|b| b.text())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(slide0_text.contains("8,500万人規模の国民接点"), "{slide0_text}");
        assert!(slide0_text.contains("令和8年度末"), "{slide0_text}");
        let pptx_bytes = opened_pptx
            .source
            .save(&opened_pptx.presentation, crate::SaveOptions::default())
            .unwrap();
        assert!(pptx_bytes.starts_with(b"PK"));

        // Deliverable 4: RAG JSONL Corpus + simulated retrieval query (policy 1-27 + footnote + shared facts)
        let jsonl = export_markdown_chunks_jsonl(
            main_md,
            Some(dir.path()),
            &[],
            Some(500),
            Some("priority-policy-r8.md"),
        )
        .unwrap();
        let records: Vec<serde_json::Value> = jsonl
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert!(!records.is_empty());

        let policy_hits: Vec<&serde_json::Value> = records
            .iter()
            .filter(|rec| {
                rec["metadata"]["policy_ids"]
                    .as_array()
                    .is_some_and(|ids| ids.iter().any(|v| v == "1-27"))
                    && rec["text"]
                        .as_str()
                        .is_some_and(|t| t.contains("在留カード") && t.contains("8,500万人"))
            })
            .collect();
        assert_eq!(policy_hits.len(), 1, "expected unique hybrid RAG hit for 1-27: {records:#?}");
        assert_eq!(policy_hits[0]["metadata"]["lead_ministries"], serde_json::json!(["デジタル庁"]));
        assert_eq!(policy_hits[0]["metadata"]["deadlines"], serde_json::json!(["令和8年度末"]));

        assert!(
            records.iter().any(|rec| rec["text"].as_str().is_some_and(|t| t.contains("[概要シート]"))),
            "expected expanded overview sheet chunk in RAG JSONL: {records:#?}"
        );

        let fn_hit = records
            .iter()
            .find(|rec| {
                rec["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("8,500万人") && t.contains("AI-Ready"))
            })
            .expect("expected body chunk with attached AI-Ready footnote");
        assert_eq!(fn_hit["doc_id"], "priority-policy-r8.md");
    }

    #[test]
    fn inline_frontmatter_vars_expand_in_frontmatter_and_roundtrip_idempotently() {
        let md = concat!(
            "---\n",
            "marp: true\n",
            "title: Showcase\n",
            "vars:\n",
            "  quarter: \"FY2026 Q2\"\n",
            "  portal: \"https://docs.sorane.dev\"\n",
            "footer: \"{{vars.quarter}} Engineering Vault — {{vars.portal}}\"\n",
            "---\n\n",
            "# {{vars.quarter}} Heading\n\n",
            ":::notes\n",
            "Speaker note only.\n",
            ":::\n\n",
            ":::handout\n",
            "Handout for {{vars.quarter}}.\n",
            ":::\n",
        );

        let selected = select_publication_markdown(
            md,
            Some(Audience::Internal),
            Some(ManualProfile::Instructor),
            CriticMarkup::Preserve,
        )
        .unwrap();
        assert!(
            selected.contains("footer: \"FY2026 Q2 Engineering Vault — https://docs.sorane.dev\""),
            "expected inline vars to expand inside frontmatter: {selected}"
        );

        // Pass 1: MD -> DOCX -> MD
        let opened0 = super::super::open_markdown_with_base_dir(md.as_bytes().to_vec(), None).unwrap();
        let docx1 = opened0
            .source
            .save(&opened0.presentation, crate::SaveOptions::default())
            .unwrap();
        let open1 = crate::open(docx1).unwrap();
        let md1 = super::super::export_presentation_to_markdown(&open1.presentation).unwrap();

        // Pass 2: MD1 -> DOCX -> MD2
        let opened1 = super::super::open_markdown_with_base_dir(md1.as_bytes().to_vec(), None).unwrap();
        let docx2 = opened1
            .source
            .save(&opened1.presentation, crate::SaveOptions::default())
            .unwrap();
        let open2 = crate::open(docx2).unwrap();
        let md2 = super::super::export_presentation_to_markdown(&open2.presentation).unwrap();

        assert_eq!(
            super::super::normalised_gfm_html(&md1),
            super::super::normalised_gfm_html(&md2),
            "DOCX round-trip must be idempotent when frontmatter references inline vars\nmd1:\n{md1}\nmd2:\n{md2}"
        );
    }

    #[test]
    fn v05_showcase_sample_renders_docx_html_ai_markdown_chunks_and_passes_gov_lint() {
        let sample_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../www/samples/soranemark-v05-showcase.md");
        let md = std::fs::read_to_string(&sample_path).unwrap();

        assert_eq!(
            super::detect_lint_profile(&md, Some("soranemark-v05-showcase.md")),
            Some(sorane_mark::LintProfile::GovAccessible)
        );
        let lint_report = super::lint_markdown_with_profile(
            &md,
            sample_path.parent(),
            Some(sorane_mark::LintProfile::GovAccessible),
            true,
        )
        .unwrap();
        assert_eq!(
            lint_report.summary.errors, 0,
            "unexpected gov-accessible errors: {:#?}",
            lint_report.issues
        );
        assert_eq!(
            lint_report.summary.warnings, 0,
            "unexpected gov-accessible warnings: {:#?}",
            lint_report.issues
        );

        let opened = super::super::open_markdown_with_base_dir(
            md.as_bytes().to_vec(),
            sample_path.parent(),
        )
        .unwrap();
        let flow = opened.presentation.flow.as_deref().unwrap();
        let table_count = flow
            .body
            .iter()
            .filter(|b| matches!(b, ibis_doc_model::Block::Table(_)))
            .count();
        assert!(
            table_count >= 12,
            "expected >= 12 native DOCX tables from 0.5.0 showcase specs, got {table_count}"
        );
        let pic_count = ibis_doc_model::flow_command::all_paragraphs(flow)
            .into_iter()
            .flat_map(|p| &p.runs)
            .filter(|r| matches!(r.kind, ibis_doc_model::FlowRunKind::Picture { .. }))
            .count();
        assert!(
            pic_count >= 2,
            "expected >= 2 embedded diagram images (arazzo + regex), got {pic_count}"
        );
        let docx_bytes = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .unwrap();
        assert!(docx_bytes.starts_with(b"PK"));

        let html_out = super::render_markdown_to_html(
            &md,
            &super::MarkdownHtmlOptions {
                base_dir: sample_path.parent(),
                highlight_code: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(html_out.html.contains("<table"));
        assert!(
            html_out.html.contains("<svg") || html_out.html.contains("data:image/svg+xml"),
            "expected SVG diagrams in HTML export"
        );

        let ai_doc = super::export_ai_markdown_document(
            &md,
            &super::AiMarkdownExportOptions {
                base_dir: sample_path.parent(),
                audience: Some(sorane_mark::Audience::External),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            !ai_doc.markdown.contains("内部運用メモ"),
            ":::internal-only must be stripped in External AI markdown: {}",
            ai_doc.markdown
        );
        assert!(
            !ai_doc.markdown.contains("承認担当者名"),
            "[redacted: ...] content must be masked: {}",
            ai_doc.markdown
        );
        assert!(
            ai_doc.markdown.contains("[REDACTED]"),
            "expected [REDACTED] placeholder in External AI markdown"
        );
        assert!(ai_doc.estimated_tokens > 0);

        let chunks_jsonl = super::export_markdown_chunks_jsonl(
            &md,
            sample_path.parent(),
            &[],
            Some(800),
            Some("soranemark-v05-showcase.md"),
        )
        .unwrap();
        assert!(!chunks_jsonl.trim().is_empty());
        for line in chunks_jsonl.lines() {
            let parsed: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_eq!(parsed["doc_id"], "soranemark-v05-showcase.md");
        }
    }

    #[test]
    fn llms_txt_and_llms_full_txt_directory_export_works() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("overview.md"),
            "---\ntitle: Overview Guide\nllms_summary: Primary onboarding guide\n---\n\n# Overview Guide\n\nCore platform architecture details.\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("appendix.md"),
            "---\ntitle: Appendix\nllms_summary: Supplemental notes\nllms_optional: true\n---\n\n# Appendix\n\nExtended reference tables.\n",
        )
        .unwrap();

        let out = super::export_directory_llms_txt(
            dir.path(),
            &sorane_mark::LlmsOptions::default(),
            &[],
            None,
        )
        .unwrap();
        assert!(out.llms_txt.contains("overview.md"), "{}", out.llms_txt);
        assert!(out.llms_txt.contains("appendix.md"), "{}", out.llms_txt);
        assert!(out.llms_txt.contains("## Optional"), "{}", out.llms_txt);
        assert!(
            out.llms_full_txt.contains("Core platform architecture details."),
            "{}",
            out.llms_full_txt
        );
        assert!(
            out.llms_full_txt.contains("Extended reference tables."),
            "{}",
            out.llms_full_txt
        );
    }

    #[test]
    fn lint_profiles_sarif_and_auto_fix_work() {
        let gov_bad = "---\nlang: en\n---\n\n# Title\n\n### Skipped\n\n![](pic.png)\n";
        let gov_report = super::lint_markdown_with_profile(
            gov_bad,
            None,
            Some(sorane_mark::LintProfile::GovAccessible),
            false,
        )
        .unwrap();
        assert!(
            gov_report.issues.iter().any(|i| i.rule == "missing-image-alt"),
            "{:?}",
            gov_report.issues
        );
        assert!(
            gov_report.issues.iter().any(|i| i.rule == "heading-level-skip"),
            "{:?}",
            gov_report.issues
        );

        let sarif = super::lint_markdown_sarif("spec.md", &gov_report);
        assert_eq!(sarif["version"], "2.1.0");
        assert!(
            !sarif["runs"][0]["results"].as_array().unwrap().is_empty(),
            "{sarif:#?}"
        );

        assert_eq!(
            super::detect_lint_profile("Body only", Some("SKILL.md")),
            Some(sorane_mark::LintProfile::AgentSkill)
        );
        let skill_report = super::lint_markdown_with_profile(
            "Body only",
            None,
            Some(sorane_mark::LintProfile::AgentSkill),
            false,
        )
        .unwrap();
        assert!(
            skill_report
                .issues
                .iter()
                .any(|i| i.rule == "skill-missing-front-matter"),
            "{:?}",
            skill_report.issues
        );

        assert_eq!(
            super::detect_lint_profile("Body only", Some("adr/0001-choice.md")),
            Some(sorane_mark::LintProfile::Madr)
        );
        let madr_report = super::lint_markdown_with_profile(
            "Body only",
            None,
            Some(sorane_mark::LintProfile::Madr),
            false,
        )
        .unwrap();
        assert!(
            madr_report
                .issues
                .iter()
                .any(|i| i.rule == "madr-missing-h1"),
            "{:?}",
            madr_report.issues
        );

        let fixed = super::fix_markdown_lint(
            gov_bad,
            None,
            Some(sorane_mark::LintProfile::GovAccessible),
        )
        .unwrap();
        assert!(!fixed.applied.is_empty(), "{fixed:?}");
        assert!(fixed.source.contains("## Skipped"), "{}", fixed.source);
        assert!(fixed.source.contains("![Image](pic.png)"), "{}", fixed.source);
    }

    #[test]
    fn arazzo_diagram_and_regex_preview_roundtrip_losslessly_through_docx() {
        let md = concat!(
            "# Diagram Roundtrip\n\n",
            "```arazzo preview layout=diagram alt=\"Order flow diagram\"\n",
            "arazzo: \"1.0.1\"\n",
            "info:\n",
            "  title: Order Flow\n",
            "  version: \"1.0.0\"\n",
            "sourceDescriptions:\n",
            "  - name: api\n",
            "    type: openapi\n",
            "    url: https://api.example.org/openapi.yaml\n",
            "workflows:\n",
            "  - workflowId: submitOrder\n",
            "    steps:\n",
            "      - stepId: postOrder\n",
            "        operationId: $sourceDescriptions.api.createOrder\n",
            "        successCriteria:\n",
            "          - condition: $statusCode == 201\n",
            "```\n\n",
            "```regex preview alt=\"Year-month regex\"\n",
            "/^(?P<year>\\d{4})-(?P<month>0[1-9]|1[0-2])$/\n",
            "```\n",
        );

        let opened = super::super::open_markdown_with_base_dir(md.as_bytes().to_vec(), None).unwrap();
        let flow = opened.presentation.flow.as_deref().unwrap();
        let pics = ibis_doc_model::flow_command::all_paragraphs(flow)
            .into_iter()
            .flat_map(|p| &p.runs)
            .filter(|r| matches!(r.kind, ibis_doc_model::FlowRunKind::Picture { .. }))
            .count();
        assert_eq!(pics, 2, "expected 2 SVG diagrams embedded in DOCX");

        let docx_bytes = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .unwrap();
        let reopened = crate::open(docx_bytes).unwrap();
        let roundtripped =
            super::super::export_presentation_to_markdown(&reopened.presentation).unwrap();
        assert!(
            roundtripped.contains("```arazzo preview"),
            "missing arazzo fence on roundtrip:\n{roundtripped}"
        );
        assert!(
            roundtripped.contains("submitOrder"),
            "missing arazzo body on roundtrip:\n{roundtripped}"
        );
        assert!(
            roundtripped.contains("```regex preview"),
            "missing regex fence on roundtrip:\n{roundtripped}"
        );
        assert!(
            roundtripped.contains("(?P<year>"),
            "missing regex body on roundtrip:\n{roundtripped}"
        );
    }

    #[test]
    fn qr_transparent_attribute_delegates_to_sorane_mark() {
        let md = "# QR Sample\n\n```qr transparent=light\nhttps://docs.sorane.dev\n```\n";
        let opened = super::super::open_markdown_with_base_dir(md.as_bytes().to_vec(), None).unwrap();
        let flow = opened.presentation.flow.as_deref().unwrap();
        let has_picture = ibis_doc_model::flow_command::all_paragraphs(flow)
            .into_iter()
            .flat_map(|p| &p.runs)
            .any(|r| matches!(r.kind, ibis_doc_model::FlowRunKind::Picture { .. }));
        assert!(has_picture, "expected delegated transparent QR image in DOCX");
        let docx_bytes = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .unwrap();
        assert!(docx_bytes.starts_with(b"PK"));
    }

    #[test]
    fn sorane_mark_0_7_deep_integration_suite() {
        // 1. Blacklist routing & PPTX packet/bitfield non-regression
        assert!(super::is_delegated_svg_fence("packet", true));
        assert!(!super::is_delegated_svg_fence("packet", false));
        assert!(super::is_delegated_svg_fence("bitfield bits=8", true));
        assert!(!super::is_delegated_svg_fence("bitfield bits=8", false));
        assert!(!super::is_delegated_svg_fence("mermaid", true));
        assert!(!super::is_delegated_svg_fence("chart", true));
        assert!(!super::is_delegated_svg_fence("browser html", true));
        // Plain JSON/YAML without `preview` must NOT be treated as dialect fences in guard.rs
        assert!(!super::is_dialect_fence("json"));
        assert!(!super::is_dialect_fence("yaml"));
        assert!(super::is_dialect_fence("json preview"));
        assert!(super::is_dialect_fence("oscal preview"));
        assert!(super::is_dialect_fence("rust") == false);

        // 2. Authoring mode (`EditionContainerMode::PreserveAuthoring`) resolves includes + vars
        //    while preserving `:::internal-only` for security_blocks.rs callout styling!
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("common.md"), "Included line for {{vars.env}}.\n").unwrap();
        let authoring_md = "\
---
title: \"{{vars.env}} Manual\"
audience: internal
manual_profile: instructor
vars:
  env: Staging
---

:::include common.md

:::only[doc]
Doc-only body.
:::

:::only[slides]
Slides-only body.
:::

:::internal-only
Internal note kept as callout.
:::

:::answer
Model answer kept for instructor.
:::
";
        let preprocessed =
            super::preprocess_publication_edition(authoring_md, Some(dir.path())).unwrap();
        assert!(preprocessed.contains("Included line for Staging."), "{preprocessed}");
        assert!(preprocessed.contains("Doc-only body."), "{preprocessed}");
        assert!(!preprocessed.contains("Slides-only body."), "{preprocessed}");
        assert!(preprocessed.contains(":::internal-only"), "{preprocessed}");
        assert!(preprocessed.contains(":::answer"), "{preprocessed}");
        assert!(preprocessed.contains("title: \"Staging Manual\""), "{preprocessed}");

        // 3. Structured FenceBlock IR & new 0.8.0 enabled features (calendars/rdf/references)
        assert!(super::is_delegated_docx_spec_fence("icalendar preview"));
        assert!(super::is_delegated_docx_spec_fence("turtle preview"));
        assert!(super::is_delegated_docx_spec_fence("bibtex preview"));
        let ical = "BEGIN:VCALENDAR\nVERSION:2.0\nPRODID:-//Sorane//Docs//EN\nBEGIN:VEVENT\nUID:rel-1\nSUMMARY:Release\nDTSTART:20261220T090000Z\nDTEND:20261220T100000Z\nEND:VEVENT\nEND:VCALENDAR\n";
        let ical_blocks = super::render_fence_blocks_for_docx(
            "icalendar preview from=2026-12-01 to=2026-12-31",
            ical,
            None,
        )
        .expect("icalendar preview blocks");
        assert!(!ical_blocks.blocks.is_empty());
        let rdf_blocks = super::render_fence_blocks_for_docx(
            "turtle preview",
            "@prefix ex: <https://example.org/> .\nex:doc ex:title \"Sorane\" .\n",
            None,
        )
        .expect("turtle preview blocks");
        assert!(!rdf_blocks.blocks.is_empty());
        let bib_blocks = super::render_fence_blocks_for_docx(
            "bibtex preview",
            "@book{knuth1984, author={Donald Knuth}, title={The TeXbook}, year={1984}}\n",
            None,
        )
        .expect("bibtex preview blocks");
        assert!(!bib_blocks.blocks.is_empty());

        // 4. CriticMarkup extraction + highlight nested DOCX round-trip
        let critic_md = "# Review\n\n{++Alice: added++} {~~Bob: old~>new~~} {==focus {++nested++}==}\n";
        let changes = super::extract_markdown_critic_markup(
            critic_md,
            &super::PublicationSelectionOptions::default(),
        )
        .unwrap();
        assert_eq!(changes.len(), 3, "{changes:?}");
        assert_eq!(changes[0].kind, super::CriticChangeKind::Insertion);
        assert_eq!(changes[0].author.as_deref(), Some("Alice"));
        assert_eq!(changes[1].kind, super::CriticChangeKind::Substitution);
        assert_eq!(changes[2].kind, super::CriticChangeKind::Highlight);
        let opened = super::super::open_markdown(critic_md.as_bytes().to_vec()).unwrap();
        let flow = opened.presentation.flow.as_deref().unwrap();
        let has_hl = ibis_doc_model::flow_command::all_paragraphs(flow)
            .into_iter()
            .flat_map(|p| &p.runs)
            .any(|r| r.format.highlight.is_some());
        assert!(has_hl, "expected CriticMarkup highlight run in DOCX");

        // 5. Standalone HTML page setup, Typst export, WebPub manifest, source map, spec graph/diff
        let pub_md = "\
---
title: Annual Report
author: Digital Agency
lang: ja
paper: JIS-B5
orientation: landscape
writing_mode: tategaki
---

# 第1章 概要

:::pagebreak

本文段落。
";
        let html = super::render_markdown_to_html(pub_md, &super::MarkdownHtmlOptions::default()).unwrap();
        assert!(html.html.contains("JIS-B5 landscape"), "{}", html.html);
        assert!(html.html.contains("sorane-vertical"), "{}", html.html);
        let opened_pub = super::super::open_markdown(pub_md.as_bytes().to_vec()).unwrap();
        assert_eq!(
            opened_pub.presentation.flow.as_deref().unwrap().page.direction,
            ibis_doc_model::CellDirection::TbRl
        );

        let typst = super::export_markdown_typst(pub_md, None, &super::TypstExportOptions::default()).unwrap();
        assert!(typst.contains("Annual Report") || typst.contains("第1章"), "{typst}");

        let manifest = super::export_markdown_webpub_manifest(
            pub_md,
            &[super::PublicationEntry {
                url: "index.html".into(),
                title: "Annual Report".into(),
                rel: None,
            }],
            &[],
        )
        .unwrap();
        assert_eq!(manifest["name"], "Annual Report");
        assert_eq!(manifest["author"], "Digital Agency");
        assert_eq!(manifest["inLanguage"], "ja");
        assert_eq!(manifest["readingProgression"], "rtl");

        let sm = super::build_markdown_source_map(pub_md, None).unwrap();
        assert!(sm.blocks.iter().any(|b| b.kind == super::SourceBlockKind::PageBreak));

        let spec_v1 = ":::requirement{id=REQ-1}\nInitial requirement\n:::\n";
        let spec_v2 = ":::requirement{id=REQ-1}\nUpdated requirement\n:::\n\n:::requirement{id=REQ-2}\nAdded\n:::\n";
        let graph = super::build_markdown_spec_graph(&[("spec.md", spec_v2)], None).unwrap();
        assert!(!graph.nodes.is_empty());
        let diff = super::diff_markdown_specs(spec_v1, spec_v2, None).unwrap();
        assert!(!diff.entity_changes.is_empty());

        // 6. Project config discovery (`sorane-mark.toml`) + opt-in lint rules
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join("sorane-mark.toml"), "[lint]\n[lint.rules]\n").unwrap();
        let lint_md = "---\nvars:\n  ok: Ready\n---\n\n# 規約\n\n## 第1条（目的）\n\n{{vars.missing}} 第99条\n";
        let report = super::lint_markdown_with_profile(lint_md, Some(dir.path()), None, false).unwrap();
        assert!(report.issues.iter().any(|i| i.rule == "unresolved-variable"), "{:?}", report.issues);
        assert!(report.issues.iter().any(|i| i.rule == "unresolved-clause-ref"), "{:?}", report.issues);

        // 7. JSON Schema helper
        let schema_str = super::json_schema_json("config").unwrap();
        assert!(schema_str.contains("https://json-schema.org/draft/2020-12/schema"));
    }

    #[test]
    fn sorane_mark_0_10_1_and_gov_xml_fence_integration_suite() {
        // 1. STIX 2.1 preview in HTML export and native DOCX tables
        let stix_md = r#"# Threat Intel

```stix preview
{
  "type": "bundle",
  "id": "bundle--11111111-1111-4111-8111-111111111111",
  "objects": [
    {
      "type": "indicator",
      "spec_version": "2.1",
      "id": "indicator--22222222-2222-4222-8222-222222222222",
      "created": "2026-12-20T00:00:00Z",
      "modified": "2026-12-20T00:00:00Z",
      "name": "Suspicious Beacon",
      "pattern": "[ipv4-addr:value = '198.51.100.42']",
      "pattern_type": "stix",
      "valid_from": "2026-12-20T00:00:00Z"
    }
  ]
}
```
"#;
        let stix_html =
            render_markdown_to_html(stix_md, &MarkdownHtmlOptions::default()).unwrap();
        assert!(stix_html.diagnostics.is_empty(), "{:?}", stix_html.diagnostics);
        assert!(stix_html.html.contains("Suspicious Beacon"), "{}", stix_html.html);

        let stix_docx = super::super::open_markdown(stix_md.as_bytes().to_vec()).unwrap();
        let stix_flow = stix_docx.presentation.flow.as_deref().unwrap();
        assert!(
            stix_flow
                .body
                .iter()
                .any(|b| matches!(b, ibis_doc_model::Block::Table(_))),
            "expected native DOCX table for stix preview"
        );
        let stix_text: String = ibis_doc_model::flow_command::all_paragraphs(stix_flow)
            .into_iter()
            .map(|p| p.text())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(stix_text.contains("Suspicious Beacon"), "{stix_text}");

        // 2. Incident event timeline (SVG + companion table) coexisting with legacy incident card
        let incident_md = r#"# Incident Analysis

```incident format=events layout=diagram table=true lang=ja
title: API 障害タイムライン
events:
  - id: E1
    time: "2026-12-21T09:00:00Z"
    system: Edge
    phase: Detection
    summary: 5xx 急増を検知
  - id: E2
    time: "2026-12-21T09:15:00Z"
    system: API
    phase: Mitigation
    summary: 切り戻しを実施
```

```incident
id: INC-101
title: Cache Saturation
severity: SEV-2
```
"#;
        let inc_html =
            render_markdown_to_html(incident_md, &MarkdownHtmlOptions::default()).unwrap();
        assert!(inc_html.html.contains("5xx 急増を検知"), "{}", inc_html.html);
        assert!(
            inc_html.html.contains("data:image/svg+xml;base64,") || inc_html.html.contains("<svg"),
            "expected timeline SVG in HTML:\n{}",
            inc_html.html
        );

        let inc_docx = super::super::open_markdown(incident_md.as_bytes().to_vec()).unwrap();
        let inc_flow = inc_docx.presentation.flow.as_deref().unwrap();
        let svg_count = inc_docx
            .presentation
            .media
            .iter()
            .filter(|m| matches!(m.format, ibis_doc_model::MediaFormat::Svg))
            .count();
        assert_eq!(svg_count, 1, "expected 1 SVG diagram from incident layout=diagram");
        let table_count = inc_flow
            .body
            .iter()
            .filter(|b| matches!(b, ibis_doc_model::Block::Table(_)))
            .count();
        assert!(
            table_count >= 2,
            "expected companion event table + legacy incident card table, got {table_count}"
        );
        let inc_text: String = ibis_doc_model::flow_command::all_paragraphs(inc_flow)
            .into_iter()
            .map(|p| p.text())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(inc_text.contains("5xx 急増を検知"), "{inc_text}");
        assert!(inc_text.contains("INC-101"), "{inc_text}");

        // 3. sorane-gov-xml 0.3.0 fences in HTML export (RenderExtensions) and DOCX (table + SVG roundtrip)
        let gov_xml_md = r#"---
title: 公文書 XML プレビュー
typesetting:
  profile: jp-government
---

# 申告書

```etax
<?xml version="1.0" encoding="UTF-8"?>
<DATA xmlns="http://xml.e-tax.nta.go.jp/XSD/shotoku">
  <IT><ZEIMUSHO>麹町税務署</ZEIMUSHO></IT>
</DATA>
```

```gov-xml layout=svg
<?xml version="1.0" encoding="UTF-8"?>
<DATA xmlns="http://xml.e-tax.nta.go.jp/XSD/shotoku">
  <IT><ZEIMUSHO>品川税務署</ZEIMUSHO></IT>
</DATA>
```
"#;
        let gov_html =
            render_markdown_to_html(gov_xml_md, &MarkdownHtmlOptions::default()).unwrap();
        assert!(gov_html.diagnostics.is_empty(), "{:?}", gov_html.diagnostics);
        assert!(gov_html.html.contains("麹町税務署"), "{}", gov_html.html);
        assert!(
            gov_html.html.contains("sorane.typesetting")
                && gov_html.html.contains("jp-government"),
            "expected typesetting profile metadata in HTML:\n{}",
            gov_html.html
        );

        let gov_docx = super::super::open_markdown(gov_xml_md.as_bytes().to_vec()).unwrap();
        let gov_flow = gov_docx.presentation.flow.as_deref().unwrap();
        assert!(
            gov_flow
                .body
                .iter()
                .any(|b| matches!(b, ibis_doc_model::Block::Table(_))),
            "expected native DOCX table for etax fence"
        );
        let gov_svg_count = gov_docx
            .presentation
            .media
            .iter()
            .filter(|m| matches!(m.format, ibis_doc_model::MediaFormat::Svg))
            .count();
        assert_eq!(gov_svg_count, 1, "expected 1 summary SVG for gov-xml layout=svg");
        let gov_text: String = ibis_doc_model::flow_command::all_paragraphs(gov_flow)
            .into_iter()
            .map(|p| p.text())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(gov_text.contains("麹町税務署"), "{gov_text}");

        // Lossless round-trip of the SVG gov-xml fence through DOCX
        let saved = gov_docx
            .source
            .save(&gov_docx.presentation, crate::SaveOptions::default())
            .unwrap();
        let exported = super::super::export_docx_to_markdown(&saved).unwrap();
        assert!(exported.contains("```gov-xml layout=svg"), "{exported}");
        assert!(exported.contains("品川税務署"), "{exported}");

        // 4. sorane-gov-xml 0.4.0: moj-map (North-up SVG parcel preview + table) & edinet-xbrl
        for lang in ["moj-map", "chizu-xml", "edinet-xbrl", "xbrl-xml"] {
            assert!(
                lookup_extension_fence_spec(lang).is_some(),
                "expected extension_fence_specs() to auto-discover {lang}"
            );
        }

        let v04_md = r#"# 地図と有報

```moj-map
<?xml version="1.0" encoding="UTF-8"?>
<地図 xmlns="http://www.moj.go.jp/MINJI/tizu/v1">
  <地図名>千代田区霞が関一丁目</地図名>
  <市区町村コード>13101</市区町村コード>
  <市区町村名>千代田区</市区町村名>
  <座標系>公共座標9系</座標系>
  <縮尺分母>500</縮尺分母>
  <空間属性>
    <GM_Point id="P1"><GM_Point.position><DirectPosition><X>100.0</X><Y>200.0</Y></DirectPosition></GM_Point.position></GM_Point>
    <GM_Point id="P2"><GM_Point.position><DirectPosition><X>100.0</X><Y>220.0</Y></DirectPosition></GM_Point.position></GM_Point>
    <GM_Point id="P3"><GM_Point.position><DirectPosition><X>110.0</X><Y>220.0</Y></DirectPosition></GM_Point.position></GM_Point>
    <GM_Point id="P4"><GM_Point.position><DirectPosition><X>110.0</X><Y>200.0</Y></DirectPosition></GM_Point.position></GM_Point>
    <GM_Curve id="C1"><GM_Curve.segment><GM_LineStringSegment><GM_LineStringSegment.controlPoint><GM_PointArray.column><GM_Position.indirect><GM_PointRef idref="P1"/></GM_Position.indirect></GM_PointArray.column><GM_PointArray.column><GM_Position.indirect><GM_PointRef idref="P2"/></GM_Position.indirect></GM_PointArray.column><GM_PointArray.column><GM_Position.indirect><GM_PointRef idref="P3"/></GM_Position.indirect></GM_PointArray.column><GM_PointArray.column><GM_Position.indirect><GM_PointRef idref="P4"/></GM_Position.indirect></GM_PointArray.column><GM_PointArray.column><GM_Position.indirect><GM_PointRef idref="P1"/></GM_Position.indirect></GM_PointArray.column></GM_LineStringSegment.controlPoint></GM_LineStringSegment></GM_Curve.segment></GM_Curve>
    <GM_Surface id="S1"><GM_Surface.patch><GM_Polygon><GM_Polygon.boundary><GM_SurfaceBoundary><GM_SurfaceBoundary.exterior><GM_Ring><GM_CompositeCurve.generator idref="C1"/></GM_Ring></GM_SurfaceBoundary.exterior></GM_SurfaceBoundary></GM_Polygon.boundary></GM_Polygon></GM_Surface.patch></GM_Surface>
  </空間属性>
  <主題属性>
    <筆 id="H1"><大字名>霞が関</大字名><丁目名>一丁目</丁目名><地番>1-1</地番><形状 idref="S1"/></筆>
  </主題属性>
</地図>
```

```edinet-xbrl
<?xml version="1.0" encoding="UTF-8"?>
<xbrli:xbrl
  xmlns:xbrli="http://www.xbrl.org/2003/instance"
  xmlns:iso4217="http://www.xbrl.org/2003/iso4217"
  xmlns:jpdei_cor="http://disclosure.edinet-fsa.go.jp/taxonomy/jpdei/2023-11-01/jpdei_cor"
  xmlns:jppfs_cor="http://disclosure.edinet-fsa.go.jp/taxonomy/jppfs/2023-11-01/jppfs_cor">
  <xbrli:context id="CurrentYearDuration">
    <xbrli:entity><xbrli:identifier scheme="http://disclosure.edinet-fsa.go.jp">E99999-000</xbrli:identifier></xbrli:entity>
    <xbrli:period><xbrli:startDate>2025-04-01</xbrli:startDate><xbrli:endDate>2026-03-31</xbrli:endDate></xbrli:period>
  </xbrli:context>
  <xbrli:unit id="JPY"><xbrli:measure>iso4217:JPY</xbrli:measure></xbrli:unit>
  <jpdei_cor:DocumentTypeDEI contextRef="CurrentYearDuration">有価証券報告書</jpdei_cor:DocumentTypeDEI>
  <jpdei_cor:FilerNameInJapaneseDEI contextRef="CurrentYearDuration">株式会社そらねホールディングス</jpdei_cor:FilerNameInJapaneseDEI>
  <jppfs_cor:NetSales contextRef="CurrentYearDuration" unitRef="JPY">1250000000</jppfs_cor:NetSales>
</xbrli:xbrl>
```
"#;
        let v04_html =
            render_markdown_to_html(v04_md, &MarkdownHtmlOptions::default()).unwrap();
        assert!(v04_html.diagnostics.is_empty(), "{:?}", v04_html.diagnostics);
        assert!(
            v04_html.html.contains("sorane-gov-preview-svg")
                && v04_html.html.contains("<polygon "),
            "expected MOJ cadastral map SVG preview in HTML:\n{}",
            v04_html.html
        );
        assert!(
            v04_html.html.contains("株式会社そらねホールディングス"),
            "expected EDINET XBRL filer in HTML:\n{}",
            v04_html.html
        );

        let v04_docx = super::super::open_markdown(v04_md.as_bytes().to_vec()).unwrap();
        let v04_flow = v04_docx.presentation.flow.as_deref().unwrap();
        let v04_svg_count = v04_docx
            .presentation
            .media
            .iter()
            .filter(|m| matches!(m.format, ibis_doc_model::MediaFormat::Svg))
            .count();
        assert_eq!(
            v04_svg_count, 1,
            "expected MOJ cadastral map preview_svg embedded in DOCX"
        );
        let v04_text: String = ibis_doc_model::flow_command::all_paragraphs(v04_flow)
            .into_iter()
            .map(|p| p.text())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(v04_text.contains("千代田区霞が関一丁目"), "{v04_text}");
        assert!(v04_text.contains("200.00"), "{v04_text}");
        assert!(
            v04_text.contains("株式会社そらねホールディングス"),
            "{v04_text}"
        );
    }
}
