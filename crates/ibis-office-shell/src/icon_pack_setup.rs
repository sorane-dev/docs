// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! CSP & Digital Agency (DADS) SVG icon pack installer (modeled after `font_setup.rs`).
//!
//! * **Catalog**: `docs/icon-pack-list.txt` (JSON Lines, overridable via `IBIS_ICON_PACK_LIST_URL`)
//!   merged with [`builtin_packs`].
//! * **Install location**: `ibis_office_base::app_data::icons_dir()` (`DesignSystems/icons/<provider>/<service>.svg`),
//!   which is automatically resolved by both Markdown ```` ```arch ```` (`CspIconRef`) and the GUI stencil palette.
//! * **Safety**: Only HTTPS (or loopback in tests) URLs are fetched, optional SHA-256 is verified,
//!   and only `.svg` files (<= 512 KiB containing `<svg`) and `LICENSE*` / `NOTICE*` files with safe
//!   single-segment names are extracted from ZIP archives.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// Default public catalog URL (JSON Lines).
pub const LIST_URL: &str =
    "https://raw.githubusercontent.com/sorane-dev/docs/sorane/docs/icon-pack-list.txt";

const MAX_SVG_BYTES: usize = 512 * 1024;
const MAX_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;
const MAX_ICONS_PER_PACK: usize = 400;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconPackEntry {
    pub id: String,
    pub provider: String,
    pub name_en: String,
    pub name_ja: String,
    pub license: String,
    pub license_url: String,
    /// Optional direct HTTPS `.zip` archive URL for one-click download.
    pub download_url: Option<String>,
    /// Official vendor / repository page for packs that require manual download.
    pub homepage_url: String,
    /// Optional path prefix filter inside the ZIP archive (e.g. `icons/` or `public/`).
    pub zip_prefix: Option<String>,
    pub sha256: Option<String>,
}

impl IconPackEntry {
    pub fn display_name(&self) -> &str {
        if crate::i18n::language() == ibis_office_base::i18n::Language::Japanese {
            &self.name_ja
        } else {
            &self.name_en
        }
    }
}

pub fn safe_slug(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub fn safe_url(url: &str) -> bool {
    url.starts_with("https://")
        || url.starts_with("http://127.0.0.1")
        || url.starts_with("http://localhost")
}

/// Built-in catalog of Digital Agency (DADS), CNCF/Kubernetes, and 5-CSP official icon packs.
pub fn builtin_packs() -> Vec<IconPackEntry> {
    vec![
        IconPackEntry {
            id: "dads-html-assets".into(),
            provider: "dads".into(),
            name_en: "Digital Agency Design System (HTML/SVG Assets)".into(),
            name_ja: "デジタル庁デザインシステム（HTML/SVG アセット）".into(),
            license: "MIT / Digital Agency Icon Terms".into(),
            license_url: "https://github.com/digital-go-jp/design-system-example-components-html/blob/main/LICENSE".into(),
            download_url: Some("https://github.com/digital-go-jp/design-system-example-components-html/archive/refs/heads/main.zip".into()),
            homepage_url: "https://github.com/digital-go-jp/design-system-example-components-html".into(),
            zip_prefix: None,
            sha256: None,
        },
        IconPackEntry {
            id: "uswds-icons".into(),
            provider: "uswds".into(),
            name_en: "U.S. Web Design System (USWDS Icons)".into(),
            name_ja: "米国政府 USWDS アイコン (CC0 1.0)".into(),
            license: "CC0-1.0 (Public Domain)".into(),
            license_url: "https://github.com/uswds/uswds/blob/develop/LICENSE.md".into(),
            download_url: Some("https://github.com/uswds/uswds/archive/refs/heads/develop.zip".into()),
            homepage_url: "https://github.com/uswds/uswds".into(),
            zip_prefix: Some("usa-icons/".into()),
            sha256: None,
        },
        IconPackEntry {
            id: "govuk-frontend".into(),
            provider: "govuk".into(),
            name_en: "GOV.UK Frontend Assets (UK GDS)".into(),
            name_ja: "英国政府 GDS GOV.UK アセット (MIT / OGL)".into(),
            license: "MIT / OGL v3.0".into(),
            license_url: "https://github.com/alphagov/govuk-frontend/blob/main/LICENSE.txt".into(),
            download_url: None,
            homepage_url: "https://github.com/alphagov/govuk-frontend".into(),
            zip_prefix: None,
            sha256: None,
        },
        IconPackEntry {
            id: "bootstrap-icons".into(),
            provider: "bi".into(),
            name_en: "Bootstrap Icons (UI & System SVGs)".into(),
            name_ja: "Bootstrap Icons（UI・システム汎用 SVG / MIT）".into(),
            license: "MIT".into(),
            license_url: "https://github.com/twbs/icons/blob/main/LICENSE".into(),
            download_url: Some("https://github.com/twbs/icons/archive/refs/heads/main.zip".into()),
            homepage_url: "https://github.com/twbs/icons".into(),
            zip_prefix: Some("icons/".into()),
            sha256: None,
        },
        IconPackEntry {
            id: "lucide-icons".into(),
            provider: "lucide".into(),
            name_en: "Lucide Icons (Developer & Infra SVGs)".into(),
            name_ja: "Lucide Icons（開発・インフラ SVG / ISC）".into(),
            license: "ISC".into(),
            license_url: "https://github.com/lucide-icons/lucide/blob/main/LICENSE".into(),
            download_url: Some("https://github.com/lucide-icons/lucide/archive/refs/heads/main.zip".into()),
            homepage_url: "https://github.com/lucide-icons/lucide".into(),
            zip_prefix: Some("icons/".into()),
            sha256: None,
        },
        IconPackEntry {
            id: "simple-icons".into(),
            provider: "si".into(),
            name_en: "Simple Icons (3,400+ Tech & OSS Logos)".into(),
            name_ja: "Simple Icons（OSS・クラウド・SaaS ロゴ / CC0）".into(),
            license: "CC0-1.0 (Brand Guidelines Apply)".into(),
            license_url: "https://github.com/simple-icons/simple-icons/blob/develop/LICENSE.md".into(),
            download_url: Some("https://github.com/simple-icons/simple-icons/archive/refs/heads/develop.zip".into()),
            homepage_url: "https://github.com/simple-icons/simple-icons".into(),
            zip_prefix: Some("icons/".into()),
            sha256: None,
        },
        IconPackEntry {
            id: "cncf-k8s-icons".into(),
            provider: "k8s".into(),
            name_en: "CNCF / Kubernetes Icons".into(),
            name_ja: "CNCF / Kubernetes 公式アイコン".into(),
            license: "Apache-2.0 / CC-BY-4.0".into(),
            license_url: "https://github.com/cncf/artwork/blob/main/LICENSE".into(),
            download_url: None,
            homepage_url: "https://github.com/cncf/artwork".into(),
            zip_prefix: None,
            sha256: None,
        },
        IconPackEntry {
            id: "aws-arch-icons".into(),
            provider: "aws".into(),
            name_en: "AWS Architecture Icons".into(),
            name_ja: "AWS Architecture Icons（公式パック）".into(),
            license: "AWS Trademark Guidelines".into(),
            license_url: "https://aws.amazon.com/architecture/icons/".into(),
            download_url: None,
            homepage_url: "https://aws.amazon.com/architecture/icons/".into(),
            zip_prefix: None,
            sha256: None,
        },
        IconPackEntry {
            id: "azure-arch-icons".into(),
            provider: "azure".into(),
            name_en: "Microsoft Azure Architecture Icons".into(),
            name_ja: "Azure Architecture Icons（公式パック）".into(),
            license: "Microsoft Terms".into(),
            license_url: "https://learn.microsoft.com/azure/architecture/icons/".into(),
            download_url: None,
            homepage_url: "https://learn.microsoft.com/azure/architecture/icons/".into(),
            zip_prefix: None,
            sha256: None,
        },
        IconPackEntry {
            id: "gcp-arch-icons".into(),
            provider: "gcp".into(),
            name_en: "Google Cloud Architecture Icons".into(),
            name_ja: "Google Cloud 公式アイコン".into(),
            license: "Google Brand Terms".into(),
            license_url: "https://cloud.google.com/icons".into(),
            download_url: None,
            homepage_url: "https://cloud.google.com/icons".into(),
            zip_prefix: None,
            sha256: None,
        },
        IconPackEntry {
            id: "oci-arch-icons".into(),
            provider: "oci".into(),
            name_en: "Oracle Cloud Infrastructure (OCI) Icons".into(),
            name_ja: "OCI Architecture Icons（公式パック）".into(),
            license: "Oracle Graphics Terms".into(),
            license_url: "https://docs.oracle.com/iaas/Content/General/Reference/graphicsforarchitecture.htm".into(),
            download_url: None,
            homepage_url: "https://docs.oracle.com/iaas/Content/General/Reference/graphicsforarchitecture.htm".into(),
            zip_prefix: None,
            sha256: None,
        },
        IconPackEntry {
            id: "sakura-cloud-icons".into(),
            provider: "sakura".into(),
            name_en: "Sakura Internet Cloud Icons".into(),
            name_ja: "さくらインターネット 公式アイコン素材".into(),
            license: "Sakura Internet Terms".into(),
            license_url: "https://cloud.sakura.ad.jp/".into(),
            download_url: None,
            homepage_url: "https://cloud.sakura.ad.jp/".into(),
            zip_prefix: None,
            sha256: None,
        },
    ]
}

pub fn list_url() -> String {
    std::env::var("IBIS_ICON_PACK_LIST_URL")
        .ok()
        .filter(|s| safe_url(s))
        .unwrap_or_else(|| LIST_URL.to_owned())
}

/// Parses a JSON-Lines icon pack catalog (`docs/icon-pack-list.txt`).
pub fn parse_list(text: &str) -> Vec<IconPackEntry> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let Some(id) = v.get("id").and_then(|x| x.as_str()).map(str::trim) else {
            continue;
        };
        let Some(provider) = v.get("provider").and_then(|x| x.as_str()).map(str::trim) else {
            continue;
        };
        let Some(name_en) = v.get("name_en").and_then(|x| x.as_str()).map(str::trim) else {
            continue;
        };
        if !safe_slug(id) || !safe_slug(provider) || name_en.is_empty() {
            continue;
        }
        let download_url = v
            .get("download_url")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|u| safe_url(u))
            .map(str::to_owned);
        let homepage_url = v
            .get("homepage_url")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|u| safe_url(u))
            .unwrap_or("https://docs.sorane.dev")
            .to_owned();
        let license_url = v
            .get("license_url")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|u| safe_url(u))
            .unwrap_or(&homepage_url)
            .to_owned();
        let sha256 = v
            .get("sha256")
            .and_then(|x| x.as_str())
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));
        out.push(IconPackEntry {
            id: id.to_owned(),
            provider: provider.to_ascii_lowercase(),
            name_en: name_en.to_owned(),
            name_ja: v
                .get("name_ja")
                .and_then(|x| x.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(name_en)
                .to_owned(),
            license: v
                .get("license")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim()
                .to_owned(),
            license_url,
            download_url,
            homepage_url,
            zip_prefix: v
                .get("zip_prefix")
                .and_then(|x| x.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            sha256,
        });
    }
    out
}

#[cfg(not(target_family = "wasm"))]
pub fn provider_dir(provider: &str) -> Option<PathBuf> {
    if !safe_slug(provider) {
        return None;
    }
    Some(ibis_office_base::app_data::icons_dir()?.join(provider))
}

#[cfg(not(target_family = "wasm"))]
pub fn is_installed(provider: &str) -> bool {
    let Some(dir) = provider_dir(provider) else {
        return false;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|e| {
        e.path()
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
    })
}

fn sanitize_svg_slug(raw_name: &str) -> Option<String> {
    let stem = raw_name.strip_suffix(".svg").or_else(|| raw_name.strip_suffix(".SVG"))?;
    let mut slug = String::with_capacity(stem.len().min(64));
    for b in stem.bytes() {
        let ch = b as char;
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            slug.push(ch.to_ascii_lowercase());
        } else if ch == ' ' || ch == '.' {
            slug.push('-');
        }
        if slug.len() >= 64 {
            break;
        }
    }
    let slug = slug.trim_matches('-').to_owned();
    if safe_slug(&slug) { Some(slug) } else { None }
}

/// Installs `.svg` icons and `LICENSE*`/`NOTICE*` files from a ZIP archive into `target_dir`.
/// Returns the number of SVG icons installed.
pub fn install_icon_pack_zip_bytes(
    target_dir: &Path,
    zip_bytes: &[u8],
    zip_prefix: Option<&str>,
    expected_sha256: Option<&str>,
) -> Result<usize, String> {
    if zip_bytes.len() > MAX_ARCHIVE_BYTES {
        return Err("Icon pack archive exceeds 64 MiB limit".into());
    }
    if let Some(expected) = expected_sha256 {
        let actual = format!("{:x}", Sha256::digest(zip_bytes));
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(format!("SHA-256 mismatch: expected {expected}, got {actual}"));
        }
    }

    let archive = ibis_formats::zip::Archive::new(zip_bytes)
        .map_err(|_| "Invalid ZIP archive for icon pack".to_string())?;
    std::fs::create_dir_all(target_dir)
        .map_err(|e| format!("Failed to create icon directory: {e}"))?;

    let mut installed = 0usize;
    let mut seen_slugs = BTreeSet::new();
    let names = archive.names();

    for entry_name in names {
        if entry_name.ends_with('/') {
            continue;
        }
        if let Some(prefix) = zip_prefix
            && !entry_name.contains(prefix)
        {
            continue;
        }
        let file_name = entry_name.rsplit('/').next().unwrap_or(&entry_name);
        let lower = file_name.to_ascii_lowercase();

        if lower.starts_with("license") || lower.starts_with("notice") {
            if let Ok(Some(bytes)) = archive.read_bounded(&entry_name, MAX_SVG_BYTES) {
                let safe_doc = if lower.contains("notice") {
                    "NOTICE.txt"
                } else {
                    "LICENSE.txt"
                };
                let _ = std::fs::write(target_dir.join(safe_doc), bytes);
            }
            continue;
        }

        if !lower.ends_with(".svg") || installed >= MAX_ICONS_PER_PACK {
            continue;
        }
        let Some(slug) = sanitize_svg_slug(file_name) else {
            continue;
        };
        if !seen_slugs.insert(slug.clone()) {
            continue;
        }
        let Ok(Some(svg_bytes)) = archive.read_bounded(&entry_name, MAX_SVG_BYTES) else {
            continue;
        };
        if !svg_bytes.windows(4).any(|w| w.eq_ignore_ascii_case(b"<svg")) {
            continue;
        }
        std::fs::write(target_dir.join(format!("{slug}.svg")), svg_bytes)
            .map_err(|e| format!("Failed to write {slug}.svg: {e}"))?;
        installed += 1;
    }

    if installed == 0 {
        return Err("No valid SVG icons found in archive".into());
    }
    Ok(installed)
}

#[cfg(not(any(target_family = "wasm", target_os = "ios", target_os = "android")))]
pub fn download_and_install(entry: &IconPackEntry) -> Result<usize, String> {
    let url = entry
        .download_url
        .as_deref()
        .ok_or_else(|| "This pack requires manual download from its official homepage".to_string())?;
    if !safe_url(url) {
        return Err("Blocked non-HTTPS icon pack URL".into());
    }
    let dir = provider_dir(&entry.provider)
        .ok_or_else(|| "Unable to resolve application icon pack directory".to_string())?;

    use std::process::{Command, Stdio};
    let mut curl = Command::new("curl");
    curl.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        curl.creation_flags(0x0800_0000);
    }
    curl.args([
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "--connect-timeout",
        "10",
        "--max-time",
        "60",
    ]);
    if url.starts_with("https://") {
        curl.args(["--proto", "=https", "--proto-redir", "=https"]);
    } else {
        curl.args(["--proto", "=http,https", "--proto-redir", "=https"]);
    }
    curl.arg(url);

    let output = curl
        .output()
        .map_err(|e| format!("Failed to launch curl: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Download failed: {}", err.trim()));
    }
    install_icon_pack_zip_bytes(
        &dir,
        &output.stdout,
        entry.zip_prefix.as_deref(),
        entry.sha256.as_deref(),
    )
}

/// In-memory SVG icon cache for Web (WASM) builds, hydrated from IndexedDB (`www/icon-pack-store.ts`).
#[cfg(target_family = "wasm")]
mod wasm_store {
    use std::collections::BTreeMap;
    use std::sync::{Mutex, OnceLock};

    static STORE: OnceLock<Mutex<BTreeMap<(String, String), Vec<u8>>>> = OnceLock::new();

    pub fn map() -> &'static Mutex<BTreeMap<(String, String), Vec<u8>>> {
        STORE.get_or_init(|| Mutex::new(BTreeMap::new()))
    }
}

#[cfg(target_family = "wasm")]
pub fn register_wasm_svg_icon(provider: &str, service: &str, svg_bytes: Vec<u8>) -> bool {
    if !safe_slug(provider) || !safe_slug(service) || svg_bytes.len() > MAX_SVG_BYTES {
        return false;
    }
    if !svg_bytes.windows(4).any(|w| w.eq_ignore_ascii_case(b"<svg")) {
        return false;
    }
    let mut guard = wasm_store::map().lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= 6_000 {
        return false;
    }
    guard.insert((provider.to_ascii_lowercase(), service.to_ascii_lowercase()), svg_bytes);
    true
}

#[cfg(target_family = "wasm")]
pub fn list_wasm_svg_icons() -> Vec<(String, String)> {
    let guard = wasm_store::map().lock().unwrap_or_else(|e| e.into_inner());
    guard.keys().cloned().collect()
}

#[cfg(target_family = "wasm")]
pub fn get_wasm_svg_icon(provider: &str, service: &str) -> Option<Vec<u8>> {
    let guard = wasm_store::map().lock().unwrap_or_else(|e| e.into_inner());
    guard
        .get(&(provider.to_ascii_lowercase(), service.to_ascii_lowercase()))
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_ooxml::zip::{EntryMeta, Writer};

    #[test]
    fn parses_list_and_extracts_safe_svgs_from_zip() {
        let list_txt = r#"
# comment
{"id":"dads-html-assets","provider":"dads","name_en":"DADS Assets","name_ja":"デジタル庁素材","license":"MIT","download_url":"https://example.com/dads.zip"}
{"id":"bad/../id","provider":"dads","name_en":"Bad","download_url":"https://example.com/bad.zip"}
"#;
        let parsed = parse_list(list_txt);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].provider, "dads");

        let mut zip = Writer::new();
        zip.add(
            "repo-main/assets/My Icon.svg",
            EntryMeta::new(),
            b"<svg xmlns='http://www.w3.org/2000/svg'><rect width='10' height='10'/></svg>",
        ).unwrap();
        zip.add("repo-main/LICENSE", EntryMeta::new(), b"MIT License").unwrap();
        zip.add("repo-main/invalid.svg", EntryMeta::new(), b"not an svg").unwrap();
        let bytes = zip.finish().unwrap();

        let tmp = tempfile::tempdir().unwrap();
        let count = install_icon_pack_zip_bytes(tmp.path(), &bytes, None, None).unwrap();
        assert_eq!(count, 1);
        assert!(tmp.path().join("my-icon.svg").is_file());
        assert!(tmp.path().join("LICENSE.txt").is_file());
        assert!(!tmp.path().join("invalid.svg").exists());
    }
}
