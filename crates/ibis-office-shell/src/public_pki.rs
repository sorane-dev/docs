// SPDX-License-Identifier: AGPL-3.0-only
//! Open published PKI material on demand.

use gpui_kit::*;
use ibis_formats::pki::{self, Inspection, PublicSource};

use crate::editor::SlideEditor;
use crate::i18n::text;

pub(crate) const COMMAND: &str = "file.open-public-pki";

pub(crate) fn entries() -> Vec<crate::chrome::MenuEntry> {
    pki::public_sources()
        .iter()
        .map(|source| {
            crate::chrome::MenuItem::new(source.id.as_str(), source.label.clone())
                .icon("download")
                .on(move |editor, _, cx| editor.open_public_pki(&source.id, cx))
                .into()
        })
        .collect()
}

impl SlideEditor {
    pub(crate) fn open_public_pki(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(source) = pki::public_sources().iter().find(|source| source.id == id) else {
            return;
        };
        if crate::host::is_connected() {
            crate::external::open_url(&source.url, cx);
            return;
        }
        #[cfg(target_family = "wasm")]
        if !source.web {
            crate::external::open_url(&source.url, cx);
            return;
        }
        #[cfg(not(any(
            target_os = "macos",
            target_os = "windows",
            target_os = "linux",
            target_family = "wasm"
        )))]
        {
            crate::external::open_url(&source.url, cx);
            return;
        }

        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            target_os = "linux",
            target_family = "wasm"
        ))]
        {
            self.set_status(
                crate::i18n::format("file.opening", &[("name", &source.label)]),
                cx,
            );
            cx.spawn(async move |this, cx| {
                #[cfg(not(target_family = "wasm"))]
                let result = cx
                    .background_executor()
                    .spawn(async move { desktop::retrieve(source) })
                    .await;
                #[cfg(target_family = "wasm")]
                let result = retrieve_web(source).await;
                this.update(cx, |this, cx| {
                    let result = result.and_then(|report| {
                        crate::structured_preview::show_pki(
                            &report,
                            source.label.clone().into(),
                            cx,
                        )
                    });
                    match result {
                        Ok(()) => {
                            this.set_status(text("structured-preview.read-only").to_string(), cx)
                        }
                        Err(error) => {
                            this.show_alert(text("shell.open-failed.title"), error.into(), cx)
                        }
                    }
                })
                .ok();
            })
            .detach();
        }
    }
}

#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    target_os = "linux",
    target_family = "wasm"
))]
fn now_seconds() -> i64 {
    (crate::clock::unix_millis() / 1000) as i64
}

#[cfg(target_family = "wasm")]
async fn retrieve_web(source: &PublicSource) -> Result<Inspection, String> {
    let endpoint = format!("/api/public-pki/{}/{}", source.id, source.name);
    let (_, bytes) = crate::web::fetch_url(&endpoint).await?;
    pki::inspect_public_source(source, &bytes, now_seconds())
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod desktop {
    use super::*;
    use std::io::{Read, Write};
    use std::path::Path;

    pub(super) fn retrieve(source: &PublicSource) -> Result<Inspection, String> {
        let directory =
            crate::app_data::base().map(|path| path.join("ibisOffice").join("public-pki"));
        let path = directory
            .as_ref()
            .map(|directory| directory.join(&source.name));
        let mut bytes = Vec::new();
        let fresh = ibis_office_updater::update_transport::fetch_direct(
            &source.url,
            source.limit as u64,
            20,
            &mut bytes,
        )
        .and_then(|()| {
            let now = now_seconds();
            let report = pki::inspect_public_source(source, &bytes, now)?;
            Ok(report)
        });

        match fresh {
            Ok(mut report) => {
                if let Some(path) = path
                    && let Err(error) = store(&path, &bytes)
                {
                    report
                        .warnings
                        .push(format!("Could not save the local copy: {error}"));
                }
                Ok(report)
            }
            Err(error) => {
                let Some(path) = path else { return Err(error) };
                let mut cached = load(&path, source).map_err(|_| error.clone())?;
                cached.warnings.push(format!(
                    "Showing the last local copy. Refresh failed: {error}"
                ));
                Ok(cached)
            }
        }
    }

    fn store(path: &Path, bytes: &[u8]) -> Result<(), String> {
        let directory = path.parent().ok_or("Missing cache directory")?;
        std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
        let mut file =
            tempfile::NamedTempFile::new_in(directory).map_err(|error| error.to_string())?;
        file.write_all(bytes)
            .and_then(|()| file.as_file().sync_all())
            .map_err(|error| error.to_string())?;
        file.persist(path).map_err(|error| error.to_string())?;
        Ok(())
    }

    fn load(path: &Path, source: &PublicSource) -> Result<Inspection, String> {
        let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
        let modified = file
            .metadata()
            .and_then(|meta| meta.modified())
            .map_err(|error| error.to_string())?;
        let timestamp = modified
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| error.to_string())?
            .as_secs() as i64;
        let mut bytes = Vec::new();
        file.take(source.limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        pki::inspect_public_source(source, &bytes, timestamp)
    }
}
