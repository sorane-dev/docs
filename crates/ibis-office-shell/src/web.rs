// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! The browser's side of the editor (the web build): its platform, its file pickers and the kept CMYK profile. The
//! entry point (`run`, exported through wasm-bindgen) is the app's.

use wasm_bindgen::prelude::*;

pub(crate) mod math_font;

/// Whether the browser runs on a Mac (or an iPad, which reports itself as
/// one), where shortcuts use Command. Same test as gpui-pre-web's.
pub fn is_mac() -> bool {
    let navigator = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("navigator")).ok();
    let field = |name: &str| {
        navigator
            .as_ref()
            .and_then(|navigator| js_sys::Reflect::get(navigator, &JsValue::from_str(name)).ok())
            .and_then(|value| value.as_string())
            .unwrap_or_default()
    };
    field("platform").contains("Mac") || field("userAgent").contains("Mac")
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch, js_name = ibisOfficeDecodeHeic)]
    fn decode_heic_js(bytes: &[u8]) -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(catch, js_name = ibisOfficeCodecRun)]
    fn codec_run_js(op: &str, bytes: &[u8]) -> Result<js_sys::Promise, JsValue>;
}

pub(crate) async fn open_heic(bytes: &[u8]) -> Result<ibis_formats::Opened, String> {
    ibis_formats::production_image::validate_heic_still(bytes)?;
    let describe = |error: JsValue| {
        error.as_string().unwrap_or_else(|| "HEIC preview could not be decoded".into())
    };
    let png = wasm_bindgen_futures::JsFuture::from(decode_heic_js(bytes).map_err(describe)?)
        .await
        .map_err(describe)?;
    ibis_formats::production_image::open_browser_heic_preview(&js_sys::Uint8Array::new(&png).to_vec())
}

pub(crate) async fn codec_run(op: &str, bytes: &[u8]) -> Result<Vec<u8>, String> {
    let describe = |error: JsValue| {
        error
            .as_string()
            .or_else(|| {
                js_sys::Reflect::get(&error, &JsValue::from_str("message"))
                    .ok()
                    .and_then(|v| v.as_string())
            })
            .unwrap_or_else(|| format!("Codec worker ({op}) failed"))
    };
    let out = wasm_bindgen_futures::JsFuture::from(codec_run_js(op, bytes).map_err(describe)?)
        .await
        .map_err(describe)?;
    Ok(js_sys::Uint8Array::new(&out).to_vec())
}

pub(crate) async fn open_psd(bytes: &[u8]) -> Result<ibis_formats::Opened, String> {
    let png = codec_run("psd", bytes).await?;
    ibis_formats::production_image::open_browser_raster_preview(&png)
}

pub(crate) async fn open_exr(
    bytes: &[u8],
) -> Result<(ibis_formats::Opened, ibis_formats::production_image::ExrExposure), String> {
    let raw_rgba32f = codec_run("exr", bytes).await?;
    ibis_formats::production_image::open_browser_exr_preview(&raw_rgba32f)
}

pub(crate) async fn open_jxl(bytes: &[u8]) -> Result<ibis_formats::Opened, String> {
    let png = codec_run("jxl", bytes).await?;
    ibis_formats::production_image::open_browser_raster_preview(&png)
}

pub(crate) async fn open_7z(bytes: &[u8]) -> Result<ibis_formats::Opened, String> {
    let zip_bytes = codec_run("7z", bytes).await?;
    ibis_formats::archive::open_transcoded_7z_zip(&zip_bytes).map_err(|e| e.to_string())
}

pub(crate) async fn decode_dicom_external_frame(bytes: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let Some((kind, frame)) = ibis_formats::dicom::extract_external_codec_frame(bytes) else {
        return Ok(None);
    };
    let op = match kind {
        ibis_formats::dicom::ExternalCodecKind::JpegLs => "jpegls",
        ibis_formats::dicom::ExternalCodecKind::JpegXl => "dicom-jxl",
    };
    codec_run(op, &frame).await.map(Some)
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch, js_name = ibisOfficeSqliteCall)]
    fn sqlite_call_js(method: &str, bytes: &[u8], arg: &str) -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(catch, js_name = ibisOfficeC2paInspect)]
    fn c2pa_inspect_js(mime: &str, bytes: &[u8]) -> Result<js_sys::Promise, JsValue>;
}

pub(crate) async fn c2pa_inspect(mime: &str, bytes: &[u8]) -> Result<String, String> {
    let describe = |error: JsValue| {
        error
            .as_string()
            .or_else(|| {
                js_sys::Reflect::get(&error, &JsValue::from_str("message"))
                    .ok()
                    .and_then(|v| v.as_string())
            })
            .unwrap_or_else(|| "C2PA worker inspection failed".to_string())
    };
    let val =
        wasm_bindgen_futures::JsFuture::from(c2pa_inspect_js(mime, bytes).map_err(describe)?)
            .await
            .map_err(describe)?;
    val.as_string()
        .ok_or_else(|| "C2PA worker returned a non-string response".to_string())
}

async fn sqlite_call(method: &str, bytes: &[u8], arg: &str) -> Result<String, String> {
    let describe = |error: JsValue| {
        error
            .as_string()
            .or_else(|| {
                js_sys::Reflect::get(&error, &JsValue::from_str("message"))
                    .ok()
                    .and_then(|v| v.as_string())
            })
            .unwrap_or_else(|| format!("SQLite worker ({method}) failed"))
    };
    let val = wasm_bindgen_futures::JsFuture::from(sqlite_call_js(method, bytes, arg).map_err(describe)?)
        .await
        .map_err(describe)?;
    val.as_string()
        .ok_or_else(|| format!("SQLite worker ({method}) returned a non-string response"))
}

pub async fn sqlite_list_tables(bytes: &[u8]) -> Result<Vec<String>, String> {
    let json = sqlite_call("listTables", bytes, "").await?;
    serde_json::from_str::<Vec<String>>(&json).map_err(|e| format!("SQLite table list parse error: {e}"))
}

pub async fn sqlite_read_table(
    bytes: &[u8],
    table: &str,
) -> Result<ibis_doc_model::query::QTable, String> {
    use ibis_doc_model::CellValue;
    use ibis_doc_model::query::{QColumn, QTable, QType};

    #[derive(serde::Deserialize)]
    struct WireCol {
        name: String,
        ty: String,
    }
    #[derive(serde::Deserialize)]
    struct WireTable {
        columns: Vec<WireCol>,
        rows: Vec<Vec<serde_json::Value>>,
    }

    let json = sqlite_call("readTable", bytes, table).await?;
    let wire: WireTable =
        serde_json::from_str(&json).map_err(|e| format!("SQLite table parse error: {e}"))?;
    let columns = wire
        .columns
        .into_iter()
        .map(|c| QColumn {
            name: c.name,
            ty: match c.ty.as_str() {
                "whole" => QType::Whole,
                "decimal" => QType::Decimal,
                "text" => QType::Text,
                _ => QType::Any,
            },
        })
        .collect();
    let rows = wire
        .rows
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|v| match v {
                    serde_json::Value::Null => CellValue::Empty,
                    serde_json::Value::Number(n) => {
                        n.as_f64().map_or(CellValue::Empty, CellValue::Number)
                    }
                    serde_json::Value::String(s) => CellValue::Text(s),
                    serde_json::Value::Bool(b) => CellValue::Bool(b),
                    other => CellValue::Text(other.to_string()),
                })
                .collect()
        })
        .collect();
    Ok(QTable { columns, rows })
}

pub(crate) async fn open_geopackage_wasm(bytes: &[u8]) -> Result<ibis_formats::Opened, String> {
    let json = sqlite_call("inspectGeoPackage", bytes, "").await?;
    ibis_formats::geopackage::open_wasm_snapshot(&json)
}

pub(crate) async fn open_sqlite_workbook_wasm(
    bytes: &[u8],
    is_mdbx: bool,
) -> Result<ibis_formats::Opened, String> {
    let json = sqlite_call("exportWorkbook", bytes, if is_mdbx { "mdbx" } else { "" }).await?;
    ibis_formats::open_sqlite_workbook_json(&json)
}

#[wasm_bindgen]
extern "C" {
    /// Defined by `www/main.ts`: shows the browser's file picker (`accept` and `filtersJson` from the single extension list, K0189 D3-A) and
    /// resolves to `{ name, bytes }`, or to `null` when cancelled.
    #[wasm_bindgen(catch, js_name = ibisOfficePickFile)]
    fn pick_file_js(accept: &str, filters_json: &str) -> Result<js_sys::Promise, JsValue>;
    /// Defined by `www/main.ts`: fetches a same-origin document URL and
    /// resolves to `{ name, bytes }`.
    #[wasm_bindgen(catch, js_name = ibisOfficeFetchUrl)]
    fn fetch_url_js(url: &str) -> Result<js_sys::Promise, JsValue>;
    /// Defined by `www/main.ts`: triggers a host-provided Web start-view action
    /// (such as opening the GitHub login / repository picker modal).
    #[wasm_bindgen(catch, js_name = ibisOfficeStartAction)]
    fn start_action_js(action: &str) -> Result<(), JsValue>;
    /// Defined by `www/main.ts`: notifies GitHub Vault integration that a repo file was opened.
    #[wasm_bindgen(catch, js_name = ibisOfficeNotifyGitHubFile)]
    fn notify_github_file_js(path: &str, name: &str) -> Result<(), JsValue>;
}

pub fn trigger_start_action(action: &str) {
    let _ = start_action_js(action);
}

pub fn notify_github_file_opened(path: &str, name: &str) {
    let _ = notify_github_file_js(path, name);
}

pub fn silent_vault_save(name: &str, bytes: &[u8]) {
    use wasm_bindgen::JsCast as _;
    let Ok(fun) = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("soraneSilentVaultSave")) else {
        return;
    };
    if let Ok(fun) = fun.dyn_into::<js_sys::Function>() {
        let arr = js_sys::Uint8Array::from(bytes);
        let _ = fun.call2(&JsValue::NULL, &JsValue::from_str(name), &arr.into());
    }
}

pub fn persist_web_vault_file(rel_path: &str, bytes: &[u8]) {
    use wasm_bindgen::JsCast as _;
    if let Ok(fun) =
        js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("soranePersistWebVaultFile"))
        && let Ok(fun) = fun.dyn_into::<js_sys::Function>()
    {
        let arr = js_sys::Uint8Array::from(bytes);
        let _ = fun.call2(&JsValue::NULL, &JsValue::from_str(rel_path), &arr.into());
        return;
    }
    silent_vault_save(rel_path, bytes);
}

pub fn delete_web_vault_file(rel_path: &str) {
    use wasm_bindgen::JsCast as _;
    if let Ok(fun) =
        js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("soraneDeleteWebVaultFile"))
        && let Ok(fun) = fun.dyn_into::<js_sys::Function>()
    {
        let _ = fun.call1(&JsValue::NULL, &JsValue::from_str(rel_path));
    }
}

pub fn local_storage_get(key: &str) -> Option<String> {
    let storage = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("localStorage")).ok()?;
    if storage.is_null() || storage.is_undefined() {
        return None;
    }
    let get_item = js_sys::Reflect::get(&storage, &JsValue::from_str("getItem"))
        .ok()?
        .dyn_into::<js_sys::Function>()
        .ok()?;
    let val = get_item.call1(&storage, &JsValue::from_str(key)).ok()?;
    val.as_string()
}

pub fn local_storage_try_set(key: &str, value: &str) -> Result<(), String> {
    let storage = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("localStorage"))
        .map_err(describe)?;
    if storage.is_null() || storage.is_undefined() {
        return Err("localStorage is unavailable".into());
    }
    let set_item = js_sys::Reflect::get(&storage, &JsValue::from_str("setItem"))
        .map_err(describe)?
        .dyn_into::<js_sys::Function>()
        .map_err(|_| "localStorage.setItem is not a function".to_string())?;
    set_item
        .call2(&storage, &JsValue::from_str(key), &JsValue::from_str(value))
        .map_err(describe)?;
    Ok(())
}

pub fn local_storage_set(key: &str, value: &str) {
    let _ = local_storage_try_set(key, value);
}

pub fn local_storage_remove(key: &str) {
    let Ok(storage) = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("localStorage")) else {
        return;
    };
    if storage.is_null() || storage.is_undefined() {
        return;
    }
    if let Ok(fn_val) = js_sys::Reflect::get(&storage, &JsValue::from_str("removeItem"))
        && let Ok(remove_item) = fn_val.dyn_into::<js_sys::Function>()
    {
        let _ = remove_item.call1(&storage, &JsValue::from_str(key));
    }
}

#[wasm_bindgen]
extern "C" {
    /// Defined by `www/main.ts`: the file picker for several files (`accept` is the list of extensions); an array of `{ name, bytes }`, empty when cancelled.
    #[wasm_bindgen(catch, js_name = ibisOfficePickFiles)]
    fn pick_files_js(accept: &str) -> Result<js_sys::Promise, JsValue>;
}

#[wasm_bindgen]
extern "C" {
    /// Defined by `www/main.ts`: the file picker for an ICC profile (`.icc`, `.icm`); `{ name, bytes }` or `null`.
    #[wasm_bindgen(catch, js_name = ibisOfficePickIcc)]
    fn pick_icc_js() -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(catch, js_name = ibisOfficePickDesignTokens)]
    fn pick_design_tokens_js(max_bytes: u32) -> Result<js_sys::Promise, JsValue>;
    /// Defined by `www/main.ts`: keeps the CMYK profile the user chose in the browser's IndexedDB (a setting).
    #[wasm_bindgen(js_name = ibisOfficeIccSave)]
    fn icc_save_js(name: &str, bytes: &[u8]);
    /// Defined by `www/main.ts`: forgets the kept profile.
    #[wasm_bindgen(js_name = ibisOfficeIccForget)]
    fn icc_forget_js();
    /// Defined by `www/main.ts`: resolves to the kept profile `{ name, bytes }`, or `null`.
    #[wasm_bindgen(catch, js_name = ibisOfficeIccLoad)]
    fn icc_load_js() -> Result<js_sys::Promise, JsValue>;
}

pub type PickedLocalFile = (String, Vec<u8>, JsValue);

async fn named_bytes(promise: Result<js_sys::Promise, JsValue>) -> Result<Option<(String, Vec<u8>)>, String> {
    Ok(named_file(promise).await?.map(|(name, bytes, _)| (name, bytes)))
}

async fn named_file(promise: Result<js_sys::Promise, JsValue>) -> Result<Option<PickedLocalFile>, String> {
    let describe = |err: JsValue| err.as_string().unwrap_or_else(|| format!("{err:?}"));
    let value = wasm_bindgen_futures::JsFuture::from(promise.map_err(describe)?).await.map_err(describe)?;
    if value.is_null() || value.is_undefined() {
        return Ok(None);
    }
    let field = |name: &str| js_sys::Reflect::get(&value, &JsValue::from_str(name)).map_err(describe);
    let name = field("name")?.as_string().unwrap_or_default();
    let bytes = js_sys::Uint8Array::new(&field("bytes")?).to_vec();
    Ok(Some((name, bytes, field("handle")?)))
}

/// Let the user choose an ICC profile file; its name and contents, or `None` if cancelled.
pub(crate) async fn pick_icc_file() -> Result<Option<(String, Vec<u8>)>, String> {
    named_bytes(pick_icc_js()).await
}

pub(crate) async fn pick_design_tokens(max_bytes: u32) -> Result<Option<(String, Vec<u8>)>, String> {
    named_bytes(pick_design_tokens_js(max_bytes)).await
}

/// Keep the CMYK profile `bytes` (a file called `name`) in the browser's IndexedDB.
pub(crate) fn icc_save(name: &str, bytes: &[u8]) {
    icc_save_js(name, bytes);
}

/// Forget the kept CMYK profile.
pub(crate) fn icc_forget() {
    icc_forget_js();
}

/// The kept CMYK profile (name and contents), if there is one.
pub(crate) async fn icc_load() -> Result<Option<(String, Vec<u8>)>, String> {
    named_bytes(icc_load_js()).await
}

/// Let the user choose several files at once (those with an extension of `accept`, such as `.csv,.tsv`); their names and contents, none if cancelled.
pub async fn pick_files(accept: &str) -> Result<Vec<(String, Vec<u8>)>, String> {
    let describe = |err: JsValue| err.as_string().unwrap_or_else(|| format!("{err:?}"));
    let promise = pick_files_js(accept).map_err(describe)?;
    let value = wasm_bindgen_futures::JsFuture::from(promise).await.map_err(describe)?;
    let list = js_sys::Array::from(&value);
    let mut files = Vec::new();
    for item in list.iter() {
        let field = |name: &str| js_sys::Reflect::get(&item, &JsValue::from_str(name)).map_err(describe);
        let name = field("name")?.as_string().unwrap_or_default();
        let bytes = js_sys::Uint8Array::new(&field("bytes")?).to_vec();
        files.push((name, bytes));
    }
    Ok(files)
}

/// Let the user choose a file; its name and contents, or `None` if cancelled.
pub async fn pick_file() -> Result<Option<(String, Vec<u8>)>, String> {
    let accept = ibis_formats::document_types::web_accept();
    let filters_json = crate::open_filters::web_open_filters_json();
    named_bytes(pick_file_js(&accept, &filters_json)).await
}

pub async fn pick_local_file() -> Result<Option<PickedLocalFile>, String> {
    let accept = ibis_formats::document_types::web_accept();
    let filters_json = crate::open_filters::web_open_filters_json();
    named_file(pick_file_js(&accept, &filters_json)).await
}

/// Fetch a same-origin file URL via the page host; returns its name and bytes.
pub async fn fetch_url(url: &str) -> Result<(String, Vec<u8>), String> {
    named_bytes(fetch_url_js(url))
        .await?
        .ok_or_else(|| "Empty response".to_string())
}

// ---- The downloadable fonts (セットアップ; shell/font_setup.rs) ------------------------------------------------------------

#[wasm_bindgen]
extern "C" {
    /// Defined by `www/main.ts`: the text at `url` (`fetch`), or a rejection with the reason.
    #[wasm_bindgen(catch, js_name = ibisOfficeFontFetchText)]
    fn font_fetch_text_js(url: &str) -> Result<js_sys::Promise, JsValue>;
    /// Defined by `www/main.ts`: the fonts kept in IndexedDB, as an array of `{ file, size }`.
    #[wasm_bindgen(catch, js_name = ibisOfficeFontsInstalled)]
    fn fonts_installed_js() -> Result<js_sys::Promise, JsValue>;
    /// Defined by `www/main.ts`: every key kept in the `ibisoffice-fonts` IndexedDB store (read-only, #257).
    #[wasm_bindgen(catch, js_name = ibisOfficeIdbKeys)]
    fn idb_keys_js() -> Result<js_sys::Promise, JsValue>;
    /// Defined by `www/main.ts`: downloads `url` and keeps it in IndexedDB in 1 MiB chunks under the font file's name; resolves to the size.
    #[wasm_bindgen(catch, js_name = ibisOfficeFontDownload)]
    fn font_download_js(file: &str, url: &str, size: f64) -> Result<js_sys::Promise, JsValue>;
    /// Defined by `www/main.ts`: keeps user-uploaded font `bytes` in IndexedDB in 1 MiB chunks under `file`; resolves to the size.
    #[wasm_bindgen(catch, js_name = ibisOfficeFontStoreBytes)]
    fn font_store_bytes_js(file: &str, bytes: &[u8]) -> Result<js_sys::Promise, JsValue>;
    /// Defined by `www/main.ts`: every font kept, put back together; an array of `Uint8Array`.
    #[wasm_bindgen(catch, js_name = ibisOfficeFontsLoad)]
    fn fonts_load_js() -> Result<js_sys::Promise, JsValue>;
    /// Defined by `www/main.ts`: the fonts the page's manifest has blocks of (a JSON text; empty when there are none or the host turned font downloads off).
    #[wasm_bindgen(js_name = ibisOfficeSubsetsInfo)]
    fn subsets_info_js() -> String;
    /// Defined by `www/main.ts`: the bytes of one block of a font (`Uint8Array`), checked and kept in IndexedDB by the page.
    #[wasm_bindgen(catch, js_name = ibisOfficeSubsetFetch)]
    fn subset_fetch_js(font_id: &str, key: &str) -> Result<js_sys::Promise, JsValue>;
    /// Defined by `www/main.ts`: the one font kept in IndexedDB under `file` (`Uint8Array`), or `null`.
    #[wasm_bindgen(catch, js_name = ibisOfficeFontLoadOne)]
    fn font_load_one_js(file: &str) -> Result<js_sys::Promise, JsValue>;
}

#[wasm_bindgen]
extern "C" {
    /// Defined by `www/main.ts`: the browser saves the bytes as a file (a Blob behind a temporary link).
    #[wasm_bindgen(js_name = ibisOfficeSaveFile)]
    fn save_file_js(name: &str, mime: &str, bytes: &[u8]);
    /// Defined by `www/main.ts`: overwrites the File System Access handle, or
    /// shows 名前を付けて保存, or falls back to a download. Resolves to the
    /// saved name, or `null` when cancelled.
    #[wasm_bindgen(catch, js_name = ibisOfficeSaveLocal)]
    fn save_local_js(name: &str, mime: &str, bytes: &[u8], save_as: bool, original: &JsValue, destination: &js_sys::Object) -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(catch, js_name = ibisOfficeSaveTrackedCsv)]
    fn save_tracked_csv_js(handle: &JsValue, original: &[u8], bytes: &[u8]) -> Result<js_sys::Promise, JsValue>;
}

/// The browser saves `bytes` as the file `name` of type `mime` (the browser version's way to export, as the desktop's save dialog).
pub fn download_bytes(name: &str, mime: &str, bytes: &[u8]) {
    save_file_js(name, mime, bytes);
}

/// MIME type of a local save (`application/octet-stream` when unknown).
pub fn mime_for_file_name(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "docx" | "docm" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "dotx" | "dotm" => "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
        "doc" | "dot" => "application/msword",
        "xlsx" | "xlsm" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "xltx" | "xltm" => "application/vnd.openxmlformats-officedocument.spreadsheetml.template",
        "xls" => "application/vnd.ms-excel",
        "csv" => "text/csv",
        "tsv" | "tab" => "text/tab-separated-values",
        "pptx" | "pptm" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "ppsx" | "ppsm" => "application/vnd.openxmlformats-officedocument.presentationml.slideshow",
        "potx" | "potm" => "application/vnd.openxmlformats-officedocument.presentationml.template",
        "thmx" => "application/vnd.ms-officetheme",
        "md" | "markdown" => "text/markdown",
        "lawtext" | "txt" => "text/plain; charset=utf-8",
        "xml" | "mspdi" => "application/xml; charset=utf-8",
        "xbrl" => "application/xbrl+xml",
        "vsdx" => "application/vnd.ms-visio.drawing.main+xml",
        "pdf" => "application/pdf",
        "ods" | "ots" => "application/vnd.oasis.opendocument.spreadsheet",
        "odp" | "otp" => "application/vnd.oasis.opendocument.presentation",
        "epub" => "application/epub+zip",
        "json" => "application/json",
        "zip" => "application/zip",
        "png" => "image/png",
        "gif" => "image/gif",
        _ => "application/octet-stream",
    }
}

/// Save the open document in the browser (in place when a file handle is kept).
/// `None` means the user cancelled the picker.
pub async fn save_local(name: &str, mime: &str, bytes: &[u8], save_as: bool, original: &JsValue) -> Result<Option<(String, JsValue)>, String> {
    let destination = js_sys::Object::new();
    let value = wasm_bindgen_futures::JsFuture::from(save_local_js(name, mime, bytes, save_as, original, &destination).map_err(describe)?).await.map_err(describe)?;
    if value.is_null() || value.is_undefined() {
        return Ok(None);
    }
    let handle = js_sys::Reflect::get(&destination, &JsValue::from_str("handle")).map_err(describe)?;
    Ok(Some((value.as_string().unwrap_or_else(|| name.to_string()), handle)))
}

pub async fn save_tracked_csv(handle: &JsValue, original: &[u8], bytes: &[u8]) -> Result<(), String> {
    let saved = wasm_bindgen_futures::JsFuture::from(save_tracked_csv_js(handle, original, bytes).map_err(describe)?)
        .await.map_err(describe)?;
    if saved.as_bool() == Some(true) { Ok(()) } else {
        Err(crate::i18n::text("file.csv-error.external-change").to_string())
    }
}

/// Current local `(year, month 1..=12, day 1..=31, hour 0..=23, minute 0..=59)` in the browser.
pub fn local_timestamp_ymd_hm() -> (i32, u32, u32, u32, u32) {
    let d = js_sys::Date::new_0();
    (
        d.get_full_year() as i32,
        d.get_month() + 1,
        d.get_date(),
        d.get_hours(),
        d.get_minutes(),
    )
}

fn describe(err: JsValue) -> String {
    err.as_string().or_else(|| js_sys::Reflect::get(&err, &JsValue::from_str("message")).ok().and_then(|m| m.as_string())).unwrap_or_else(|| format!("{err:?}"))
}

/// The text at `url`.
pub(crate) async fn font_fetch_text(url: &str) -> Result<String, String> {
    let value = wasm_bindgen_futures::JsFuture::from(font_fetch_text_js(url).map_err(describe)?).await.map_err(describe)?;
    value.as_string().ok_or_else(|| "no text".to_string())
}

/// The file names of the fonts kept in IndexedDB.
pub(crate) async fn fonts_installed() -> Result<Vec<String>, String> {
    let value = wasm_bindgen_futures::JsFuture::from(fonts_installed_js().map_err(describe)?).await.map_err(describe)?;
    let list = js_sys::Array::from(&value);
    Ok(list.iter().filter_map(|item| js_sys::Reflect::get(&item, &JsValue::from_str("file")).ok()?.as_string()).collect())
}

/// Public wrapper returning the file names of all fonts persisted in IndexedDB.
pub async fn fonts_installed_files() -> Vec<String> {
    fonts_installed().await.unwrap_or_default()
}

/// Public wrapper loading a single persisted font file by name from IndexedDB.
pub async fn load_font_file(file: &str) -> Option<Vec<u8>> {
    font_load_one(file).await
}

/// Download the font file at `url` into IndexedDB (in chunks), under `file`; `size` (0 when unknown) is checked.
pub(crate) async fn font_download(file: &str, url: &str, size: u64) -> Result<(), String> {
    wasm_bindgen_futures::JsFuture::from(font_download_js(file, url, size as f64).map_err(describe)?).await.map_err(describe)?;
    Ok(())
}

/// Store user-uploaded font `bytes` into IndexedDB (in chunks) under `file`.
pub(crate) async fn font_store_bytes(file: &str, bytes: &[u8]) -> Result<(), String> {
    wasm_bindgen_futures::JsFuture::from(font_store_bytes_js(file, bytes).map_err(describe)?).await.map_err(describe)?;
    Ok(())
}

/// Download the licence and notice files of `entry` into IndexedDB under `resource/license/<kind>/<id>/<name>` (#257 R16).
pub(crate) async fn download_entry_licenses(entry: &crate::font_setup::FontEntry) -> Result<(), String> {
    let kind = match entry.kind {
        crate::font_setup::EntryKind::Font => "font",
        crate::font_setup::EntryKind::Dictionary => "dictionary",
    };
    let mut beside: Vec<(String, String)> = Vec::new();
    if !entry.license_url.is_empty() {
        beside.push((entry.license_url.clone(), entry.license_file()));
    }
    beside.extend(entry.more_files());
    for (url, name) in beside {
        let key = format!("resource/license/{kind}/{}/{name}", entry.id);
        font_download(&key, &url, 0).await?;
    }
    Ok(())
}

/// Read downloaded fonts and dictionaries and their licence files from IndexedDB (read-only, no network, #257 R16).
pub(crate) async fn downloaded_item_licenses() -> Vec<crate::about::DownloadedLicenseItem> {
    let Ok(promise) = idb_keys_js() else { return Vec::new() };
    let Ok(value) = wasm_bindgen_futures::JsFuture::from(promise).await else { return Vec::new() };
    let keys: Vec<String> = js_sys::Array::from(&value).iter().filter_map(|v| v.as_string()).collect();

    let mut font_map: std::collections::BTreeMap<String, Vec<crate::about::LicenseFile>> = std::collections::BTreeMap::new();
    let mut dict_map: std::collections::BTreeMap<String, Vec<crate::about::LicenseFile>> = std::collections::BTreeMap::new();
    let mut raw_fonts: Vec<String> = Vec::new();
    let mut has_dict_payload = false;

    for key in &keys {
        if let Some(rest) = key.strip_prefix("resource/license/font/") {
            if let Some((id, file)) = rest.split_once('/')
                && !id.is_empty()
                && !file.is_empty()
            {
                font_map.entry(id.to_string()).or_default().push(crate::about::LicenseFile { name: file.to_string(), idb_key: key.clone() });
            }
        } else if let Some(rest) = key.strip_prefix("resource/license/dictionary/") {
            if let Some((id, file)) = rest.split_once('/')
                && !id.is_empty()
                && !file.is_empty()
            {
                dict_map.entry(id.to_string()).or_default().push(crate::about::LicenseFile { name: file.to_string(), idb_key: key.clone() });
            }
        } else if key == &format!("resource/dictionary/{}", ibis_office_base::app_data::VARIANT_DICTIONARY_FILE) {
            has_dict_payload = true;
        } else if !key.starts_with("resource/") {
            raw_fonts.push(key.clone());
        }
    }

    // Any font file already in IndexedDB without a stored `resource/license/font/...` entry still appears by name (R9).
    if font_map.is_empty() {
        for file in &raw_fonts {
            let id = file.rsplit_once('.').map_or(file.as_str(), |(stem, _)| stem).to_string();
            font_map.entry(id).or_default();
        }
    }
    if has_dict_payload && dict_map.is_empty() {
        dict_map.insert("variant-dictionary".to_string(), Vec::new());
    }

    let mut items = Vec::new();
    if !raw_fonts.is_empty() {
        for (id, mut files) in font_map {
            files.sort_by(|a, b| a.name.cmp(&b.name));
            items.push(crate::about::DownloadedLicenseItem { id, files });
        }
    }
    if has_dict_payload {
        for (id, mut files) in dict_map {
            files.sort_by(|a, b| a.name.cmp(&b.name));
            items.push(crate::about::DownloadedLicenseItem { id, files });
        }
    }
    items
}
/// The fonts kept in IndexedDB with their sizes, the small ones first (an error is none).
async fn fonts_installed_by_size() -> Vec<String> {
    let Ok(promise) = fonts_installed_js() else { return Vec::new() };
    let Ok(value) = wasm_bindgen_futures::JsFuture::from(promise).await else { return Vec::new() };
    let mut list: Vec<(String, f64)> = js_sys::Array::from(&value)
        .iter()
        .filter_map(|item| {
            let file = js_sys::Reflect::get(&item, &JsValue::from_str("file")).ok()?.as_string()?;
            let size = js_sys::Reflect::get(&item, &JsValue::from_str("size")).ok().and_then(|s| s.as_f64()).unwrap_or(0.0);
            Some((file, size))
        })
        .collect();
    list.sort_by(|a, b| a.1.total_cmp(&b.1));
    list.into_iter().map(|(file, _)| file).collect()
}

/// GitHub issue #157: the fonts downloaded with セットアップ are read from IndexedDB in the background, one at a time, the small ones first
/// (IPAmj Mincho alone is 46 MB: nothing waits for it, the screen and the document are drawn at once with the viewer's own fonts), and each is
/// given to the text system as soon as it is read (`add_fonts_now`, as セットアップ does for a font just installed); the windows draw again once no other came for 100 ms (`fonts_late`), and
/// a document laid out before is laid out again (the layout caches follow `fonts_generation`). Nothing is read where IndexedDB is not usable
/// (the fonts are then none, as before).
pub fn load_downloaded_fonts_in_background(cx: &mut gpui_kit::App) {
    let arrivals = crate::fonts_late::Arrivals::default();
    cx.spawn(async move |cx: &mut gpui_kit::AsyncApp| {
        for file in fonts_installed_by_size().await {
            let Some(bytes) = font_load_one(&file).await else { continue };
            let _ = ibis_formats::register_pdf_banner_font(file.clone(), bytes.clone(), 0);
            cx.update(|cx| {
                crate::fonts_late::fonts_arrived(cx, &arrivals, vec![bytes]);
            });
        }
    })
    .detach();
}

/// GitHub issue #257: the full edition of the variant dictionary that セットアップ kept in IndexedDB (`resource/dictionary/variant-clusters.zst`) answers `IBIS.FIELDMATCH`
/// from now on; read after the first drawing. Nothing changes when there is none or it is not one (the bundled basic edition answers).
pub fn load_downloaded_dictionary(cx: &mut gpui_kit::App) {
    cx.spawn(async move |_cx: &mut gpui_kit::AsyncApp| {
        let key = format!("resource/dictionary/{}", ibis_office_base::app_data::VARIANT_DICTIONARY_FILE);
        if let Some(bytes) = font_load_one(&key).await
            && ibis_doc_model::variant_clusters::install(&bytes).is_none()
        {
            log::warn!("the variant dictionary kept in the browser could not be read: the bundled basic edition is used");
        }
    })
    .detach();
}

/// The font files kept in IndexedDB, all at once (an error is no fonts).
pub async fn load_downloaded_fonts() -> Vec<Vec<u8>> {
    let Ok(promise) = fonts_load_js() else { return Vec::new() };
    let Ok(value) = wasm_bindgen_futures::JsFuture::from(promise).await else { return Vec::new() };
    js_sys::Array::from(&value).iter().map(|item| js_sys::Uint8Array::new(&item).to_vec()).collect()
}

/// The fonts the page has blocks of (empty: none).
fn subsets_info() -> Vec<crate::render::subset_fonts::SubsetFont> {
    use crate::render::subset_fonts::{SubsetBlock, SubsetFont};
    let text = subsets_info_js();
    if text.is_empty() {
        return Vec::new();
    }
    let Ok(root) = js_sys::JSON::parse(&text) else { return Vec::new() };
    let get = |value: &JsValue, key: &str| js_sys::Reflect::get(value, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED);
    js_sys::Array::from(&get(&root, "fonts"))
        .iter()
        .map(|font| SubsetFont {
            id: get(&font, "id").as_string().unwrap_or_default(),
            typefaces: js_sys::Array::from(&get(&font, "typeface")).iter().filter_map(|t| t.as_string()).collect(),
            blocks: js_sys::Array::from(&get(&font, "blocks"))
                .iter()
                .map(|block| SubsetBlock {
                    key: get(&block, "key").as_string().unwrap_or_default(),
                    family: get(&block, "family").as_string().unwrap_or_default(),
                    ranges: js_sys::Array::from(&get(&block, "ranges")).iter().map(|r| (get(&r, "0").as_f64().unwrap_or(0.0) as u32, get(&r, "1").as_f64().unwrap_or(0.0) as u32)).collect(),
                    boot: get(&block, "boot").as_bool().unwrap_or(false),
                })
                .collect(),
        })
        .collect()
}

/// One block's bytes (the page checks and keeps it).
async fn subset_fetch(font_id: &str, key: &str) -> Result<Vec<u8>, String> {
    let value = wasm_bindgen_futures::JsFuture::from(subset_fetch_js(font_id, key).map_err(describe)?).await.map_err(describe)?;
    Ok(js_sys::Uint8Array::new(&value).to_vec())
}

/// The blocks of the fonts a document names (`typefaces`: what its `used_fonts` lists) that have a character of its text (`text`) and were not taken yet are taken now
/// (`subset_fonts::blocks_needed`); a screen that cannot give its text (`None`) takes all the blocks of such a font. The text that is typed or pasted later is followed by the editor (`follow_subset_chunks`).
pub fn request_subset_blocks_for(typefaces: Vec<String>, text: Option<String>, cx: &mut gpui_kit::App) {
    let fonts = crate::render::subset_fonts::fonts();
    let mut requests: Vec<(String, Vec<String>)> = Vec::new();
    for typeface in typefaces {
        let Some(id) = crate::render::subset_fonts::font_for_typeface(&typeface) else { continue };
        if requests.iter().any(|(f, _)| *f == id) {
            continue;
        }
        if let Some(font) = fonts.iter().find(|f| f.id == id) {
            let keys = match &text {
                Some(text) => crate::render::subset_fonts::blocks_needed(&id, text),
                None => font.blocks.iter().map(|b| b.key.clone()).collect(),
            };
            requests.push((id, keys));
        }
    }
    if !requests.is_empty() {
        load_subset_blocks(cx, requests, false);
    }
}

/// Requests subset font blocks needed for text embedded inside SVG pictures (such as Mermaid diagrams).
pub fn request_subset_blocks_for_svg(presentation: &ibis_doc_model::Presentation, cx: &mut gpui_kit::App) {
    let mut svg_text = String::new();
    for media in &presentation.media {
        if media.format == ibis_doc_model::MediaFormat::Svg {
            ibis_formats::mermaid::append_svg_text(&media.data, &mut svg_text);
        }
    }
    if svg_text.trim().is_empty() {
        return;
    }
    let Some(font_id) = crate::render::subset_fonts::svg_font_id() else {
        return;
    };
    let keys = crate::render::subset_fonts::blocks_needed(&font_id, &svg_text);
    if !keys.is_empty() {
        load_subset_blocks(cx, vec![(font_id, keys)], false);
    }
}

/// GitHub issue #157, stage 2: the page's blocks of fonts are taken (the base block of each font at the start; then, for the typefaces `typefaces` a document names, the
/// blocks that have the characters of its text: `texts` are the texts). Each block is given to the text system as it comes (`fonts_late::fonts_arrived`) and put in the
/// chain of its font (`subset_fonts::mark_loaded`); the windows draw again once. A block that cannot be had is left (its characters are drawn with the viewer's fonts).
pub fn load_subset_blocks(cx: &mut gpui_kit::App, requests: Vec<(String, Vec<String>)>, boot: bool) {
    let arrivals = crate::fonts_late::Arrivals::default();
    let mut wanted: Vec<(String, String)> = Vec::new();
    if boot {
        // The fonts are known at once (a document opened right after asks for the blocks of what it names), the blocks come behind.
        let fonts = subsets_info();
        if fonts.is_empty() {
            return;
        }
        crate::render::subset_fonts::set_fonts(fonts.clone());
        for font in &fonts {
            wanted.extend(font.blocks.iter().filter(|b| b.boot).map(|b| (font.id.clone(), b.key.clone())));
        }
    }
    cx.spawn(async move |cx: &mut gpui_kit::AsyncApp| {
        for (font_id, keys) in requests {
            wanted.extend(keys.into_iter().map(|k| (font_id.clone(), k)));
        }
        for (font_id, key) in wanted {
            if crate::render::subset_fonts::is_loaded(&font_id, &key) {
                continue;
            }
            let Ok(bytes) = subset_fetch(&font_id, &key).await else {
                crate::render::subset_fonts::mark_failed(&font_id, &key);
                continue;
            };
            cx.update(|cx| {
                // In the chain before the windows draw: the blocks of a font are marked as they are added.
                if crate::fonts_late::fonts_arrived(cx, &arrivals, vec![bytes]) {
                    crate::render::subset_fonts::mark_loaded(&font_id, &key);
                }
            });
        }
    })
    .detach();
}

/// The font kept in IndexedDB under `file`.
pub(crate) async fn font_load_one(file: &str) -> Option<Vec<u8>> {
    let value = wasm_bindgen_futures::JsFuture::from(font_load_one_js(file).ok()?).await.ok()?;
    if value.is_null() || value.is_undefined() {
        return None;
    }
    Some(js_sys::Uint8Array::new(&value).to_vec())
}

/// Whether on-demand font downloads are enabled by the host options (`features.fontDownload`, K0155).
pub fn pdf_font_download_enabled() -> bool {
    crate::host::options().font_download
}

/// Obtain a specific font (`id`, `file`) from `font-list.txt` for Web PDF export (`K0155`):
/// returns the cached IndexedDB copy if already kept, else downloads it when `features.fontDownload`
/// is enabled (making zero network requests when `fontDownload` is off).
pub async fn pdf_font_by_id(id: &'static str, file: &'static str) -> Option<(&'static str, Vec<u8>)> {
    let bytes = crate::font_setup::obtain_font(
        id,
        file,
        |file| async move { font_load_one(&file).await },
        || async {
            if !crate::host::options().font_download {
                return Err("font downloads are off".to_string());
            }
            font_fetch_text(&crate::font_setup::list_url()).await
        },
        |entry| async move {
            if !crate::host::options().font_download {
                return Err("font downloads are off".to_string());
            }
            font_download(&entry.file, &entry.url, entry.size).await?;
            download_entry_licenses(&entry).await
        },
    )
    .await?;
    Some((id, bytes))
}

/// The font file of BIZ UDGothic or BIZ UDMincho (by `families`, see `font_setup::pdf_fallback_for`) for the PDF's characters the
/// viewer's PC has no font for, with the font's id: the copy セットアップ (or an earlier PDF) kept in IndexedDB, else downloaded now
/// from the font list and kept (a host that switched `features.fontDownload` off has no download). `None` when it cannot be had.
pub async fn pdf_fallback_font(families: &[String]) -> Option<(&'static str, Vec<u8>)> {
    let (id, file) = crate::font_setup::pdf_fallback_for(families);
    pdf_font_by_id(id, file).await
}

/// Opens this page in a new browser tab with `query` (`""` or `"?new=docx"`): the Web version has one editor in a page, so what the desktop
/// opens in another window (ファイル > 新規作成 of an open document, the logo) is another tab. Called inside the click that asks for it, so
/// the browser does not take it for a pop-up.
pub fn open_in_new_tab(query: &str) {
    open_in_new_tab_js(query);
}

/// The kind `?new=<ext>` of this page's address names (`docx`, `xlsx`, `pptx`, `vsdx`), if it has one: the kind whose [`new_query`] it is. Not
/// `Kind::from_extension`, which opens a `.vsdx` file as `Pdf` (#292 F16-30: 新規作成 > 図面 opened a blank PDF named Document1.pdf).
pub fn new_kind_of_address() -> Option<ibis_formats::Kind> {
    use ibis_formats::Kind;
    let ext = new_kind_of_address_js()?;
    [Kind::Document, Kind::Workbook, Kind::Presentation, Kind::Pdf, Kind::Diagram].into_iter().find(|&kind| new_query(kind).strip_prefix("?new=") == Some(ext.as_str()))
}

#[wasm_bindgen(module = "/js/web_scripts.js")]
extern "C" {
    #[wasm_bindgen(js_name = openInNewTab)]
    fn open_in_new_tab_js(query: &str);
    #[wasm_bindgen(js_name = newKindOfAddress)]
    fn new_kind_of_address_js() -> Option<String>;
    #[wasm_bindgen(js_name = initialOpenFailed)]
    pub(crate) fn initial_open_failed(name: &str, error: &str);
    #[wasm_bindgen(js_name = copyText)]
    fn copy_text_js(text: &str) -> js_sys::Promise;
}

/// Copies `text` to the clipboard; `false` when the browser refused (the caller tells the user: an unhandled rejection would only reach the console).
pub(crate) fn copy_text(text: &str) -> impl std::future::Future<Output = bool> + use<> {
    // Start the clipboard write while the browser is still handling the click.
    let write = wasm_bindgen_futures::JsFuture::from(copy_text_js(text));
    async move { write.await.ok().and_then(|value| value.as_bool()).unwrap_or(false) }
}

/// The `?new=` query of a new tab for `kind`.
pub fn new_query(kind: ibis_formats::Kind) -> &'static str {
    match kind {
        ibis_formats::Kind::Presentation => "?new=pptx",
        ibis_formats::Kind::Workbook => "?new=xlsx",
        ibis_formats::Kind::Document => "?new=docx",
        ibis_formats::Kind::Pdf => "?new=pdf",
        ibis_formats::Kind::Diagram => "?new=vsdx",
    }
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch, js_name = ibisOfficeDownloadHtml)]
    pub fn download_html(name: &str, bytes: Vec<u8>) -> Result<(), JsValue>;
    /// Defined by `www/main.ts`: a blank tab opened at a print click (`null` when the browser refused).
    #[wasm_bindgen(js_name = ibisOfficeBlankTab)]
    fn blank_tab_js() -> JsValue;
    /// Defined by `www/main.ts`: the print's PDF in the tab (or a new one when it is `null`); no bytes closes the tab.
    #[wasm_bindgen(js_name = ibisOfficeShowPdf)]
    fn show_pdf_js(tab: &JsValue, bytes: &[u8]);
}

/// A blank tab for a print's PDF, to be opened while the click still counts (the PDF takes seconds to make, and a tab opened then
/// would be stopped by the popup blocker). Kept by the caller and given to `show_pdf_in_tab`.
pub struct PrintTab(JsValue);

pub fn open_print_tab() -> PrintTab {
    PrintTab(blank_tab_js())
}

/// The print's PDF in the tab opened at the click (a new tab when the browser refused it).
pub fn show_pdf_in_tab(tab: PrintTab, bytes: &[u8]) {
    show_pdf_js(&tab.0, bytes);
}

/// Close a print tab left over (the PDF could not be made).
pub fn close_print_tab(tab: PrintTab) {
    show_pdf_js(&tab.0, &[]);
}

#[wasm_bindgen]
extern "C" {
    /// Defined by `www/main.ts`: asks the browser for the fonts of the viewer's PC (Chrome's `queryLocalFonts`), at a click.
    #[wasm_bindgen(js_name = ibisOfficeLocalFontsStart)]
    fn local_fonts_start_js();
    /// Defined by `www/main.ts`: `{ bytes, postscriptName }` of the PC's face of the family nearest the weight and style, or `null`.
    #[wasm_bindgen(catch, js_name = ibisOfficeLocalFontFace)]
    fn local_font_face_js(family: &str, weight: f64, italic: bool) -> Result<js_sys::Promise, JsValue>;
}

/// Ask for the fonts of the viewer's PC now, while the click that wants a PDF still counts for the permission prompt.
pub fn local_fonts_start() {
    local_fonts_start_js();
}

/// The font file of the viewer's PC for `family` (nearest `weight` and `italic`) and the face's PostScript name, or `None` (no such font,
/// the permission refused, a browser without the API).
pub async fn local_font_face(family: &str, weight: f32, italic: bool) -> Option<(Vec<u8>, String)> {
    let promise = local_font_face_js(family, weight as f64, italic).ok()?;
    let value = wasm_bindgen_futures::JsFuture::from(promise).await.ok()?;
    if value.is_null() || value.is_undefined() {
        return None;
    }
    let bytes = js_sys::Uint8Array::new(&js_sys::Reflect::get(&value, &JsValue::from_str("bytes")).ok()?).to_vec();
    let name = js_sys::Reflect::get(&value, &JsValue::from_str("postscriptName")).ok()?.as_string().unwrap_or_default();
    Some((bytes, name))
}

/// The transition sound `id` (`resource-list.txt`, kind `transition-sound`) for the browser, which carries none: the copy kept in IndexedDB (under `resource/transition-sound/<file>`
/// beside the fonts, the same chunks), else downloaded now from the list and kept; handed to `ibis_formats::transition_sounds::provide`. `true` when it is there.
pub async fn fetch_transition_sound(id: &str) -> bool {
    if ibis_formats::transition_sounds::ogg(id).is_some() {
        return true;
    }
    let list_url = crate::resource_list::list_url();
    let Ok(text) = font_fetch_text(&list_url).await else { return false };
    let Some(entry) = crate::resource_list::parse_list_at(&text, Some(&list_url)).into_iter().find(|e| e.kind == "transition-sound" && e.id == id) else { return false };
    let key = format!("resource/transition-sound/{}", entry.file);
    let bytes = match font_load_one(&key).await {
        Some(bytes) => bytes,
        None => {
            if font_download(&key, &entry.url, entry.size).await.is_err() {
                return false;
            }
            let Some(bytes) = font_load_one(&key).await else { return false };
            bytes
        }
    };
    ibis_formats::transition_sounds::provide(id, bytes);
    true
}

/// Ensure a CJK-capable vector font is registered for WASM PDF classification banners and FOI reason labels.
/// Checks already-registered fonts first, then local PC fonts (`queryLocalFonts` if granted), and finally
/// the downloadable CJK fallback font (`BIZUDGothic-Regular.ttf`).
pub async fn ensure_pdf_banner_cjk_font() {
    if ibis_formats::has_cjk_pdf_banner_font() {
        return;
    }
    const LOCAL_CJK_CANDIDATES: &[&str] = &[
        "BIZ UDPGothic",
        "Hiragino Sans",
        "Hiragino Kaku Gothic ProN",
        "Yu Gothic",
        "Meiryo",
        "Noto Sans CJK JP",
        "Noto Sans JP",
    ];
    for family in LOCAL_CJK_CANDIDATES {
        if let Some((bytes, ps_name)) = local_font_face(family, 400.0, false).await {
            let label = if ps_name.is_empty() { *family } else { ps_name.as_str() };
            for idx in 0..4 {
                if ibis_formats::register_pdf_banner_font(label, bytes.clone(), idx)
                    && ibis_formats::has_cjk_pdf_banner_font()
                {
                    return;
                }
            }
        }
    }
    if let Some((id, bytes)) = pdf_fallback_font(&[]).await {
        let _ = ibis_formats::register_pdf_banner_font(id, bytes, 0);
    }
}

// ---- Standalone browser AutoRecover IndexedDB bridge (`www/autorecover.ts`) -----------------------------------------------

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch, js_name = ibisOfficeAutoRecoverPut)]
    fn autorecover_put_js(name: &str, bytes: &[u8], modified_ms: f64) -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(catch, js_name = ibisOfficeAutoRecoverList)]
    fn autorecover_list_js() -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(catch, js_name = ibisOfficeAutoRecoverGet)]
    fn autorecover_get_js(name: &str) -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(catch, js_name = ibisOfficeAutoRecoverDelete)]
    fn autorecover_delete_js(name: &str) -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(catch, js_name = ibisOfficeAutoRecoverRename)]
    fn autorecover_rename_js(old_name: &str, new_name: &str, modified_ms: f64) -> Result<js_sys::Promise, JsValue>;
}

pub async fn autorecover_put(name: &str, bytes: &[u8], modified_ms: u64) -> Result<(), String> {
    let promise = autorecover_put_js(name, bytes, modified_ms as f64).map_err(describe)?;
    wasm_bindgen_futures::JsFuture::from(promise).await.map_err(describe)?;
    Ok(())
}

pub async fn autorecover_list() -> Vec<(String, u64, u64)> {
    let Ok(promise) = autorecover_list_js() else { return Vec::new() };
    let Ok(value) = wasm_bindgen_futures::JsFuture::from(promise).await else { return Vec::new() };
    js_sys::Array::from(&value)
        .iter()
        .filter_map(|item| {
            let name = js_sys::Reflect::get(&item, &JsValue::from_str("name")).ok()?.as_string()?;
            let modified_ms = js_sys::Reflect::get(&item, &JsValue::from_str("modifiedMs"))
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0)
                .max(0.0) as u64;
            let size_bytes = js_sys::Reflect::get(&item, &JsValue::from_str("sizeBytes"))
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0)
                .max(0.0) as u64;
            Some((name, modified_ms, size_bytes))
        })
        .collect()
}

pub async fn autorecover_get(name: &str) -> Result<Option<Vec<u8>>, String> {
    let promise = autorecover_get_js(name).map_err(describe)?;
    let value = wasm_bindgen_futures::JsFuture::from(promise).await.map_err(describe)?;
    if value.is_null() || value.is_undefined() {
        return Ok(None);
    }
    Ok(Some(js_sys::Uint8Array::new(&value).to_vec()))
}

pub fn autorecover_delete(name: &str) {
    if let Ok(promise) = autorecover_delete_js(name) {
        wasm_bindgen_futures::spawn_local(async move {
            let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
        });
    }
}

pub fn autorecover_rename(old_name: &str, new_name: &str, modified_ms: u64) {
    if let Ok(promise) = autorecover_rename_js(old_name, new_name, modified_ms as f64) {
        wasm_bindgen_futures::spawn_local(async move {
            let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
        });
    }
}

thread_local! {
    static LAST_WEB_A11Y_HASH: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Forward active canvas accessibility metadata and live announcement to `www/sorane-a11y-dom.ts`
/// (`globalThis.__soraneA11yUpdate`), skipping duplicate frames by snapshot content hash.
pub fn sync_web_a11y_snapshot(snapshot: &crate::a11y_canvas::WorkspaceA11ySnapshot) {
    let hash = crate::a11y_canvas::snapshot_hash(snapshot);
    let unchanged = LAST_WEB_A11Y_HASH.with(|last| {
        if last.get() == hash && hash != 0 {
            true
        } else {
            last.set(hash);
            false
        }
    });
    if unchanged {
        return;
    }
    let Ok(payload) = serde_json::to_string(snapshot) else {
        return;
    };
    let Ok(func_val) =
        js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("__soraneA11yUpdate"))
    else {
        return;
    };
    if let Some(func) = func_val.dyn_ref::<js_sys::Function>() {
        let _ = func.call1(&js_sys::global(), &JsValue::from_str(&payload));
    }
}

// ---- NDLOCR-Lite v2 IndexedDB Model Store & Web Worker bridges (`www/model-store.ts`, `www/ocr-worker.ts`) -----------------

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch, js_name = ibisOfficeOcrModelsInstalled)]
    fn ocr_models_installed_js() -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(catch, js_name = ibisOfficeOcrCheckQuota)]
    fn ocr_check_quota_js(required_bytes: f64) -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(catch, js_name = ibisOfficeOcrModelDownload)]
    fn ocr_model_download_js(
        file: &str,
        expected_sha256: &str,
        approx_size: f64,
    ) -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(js_name = ibisOfficeOcrDownloadProgress)]
    fn ocr_download_progress_js() -> f64;
    #[wasm_bindgen(js_name = ibisOfficeOcrDownloadCancel)]
    fn ocr_download_cancel_js();
    #[wasm_bindgen(catch, js_name = ibisOfficeOcrModelImport)]
    fn ocr_model_import_js(raw_name: &str, bytes: &[u8]) -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(catch, js_name = ibisOfficeOcrModelsRemove)]
    fn ocr_models_remove_js() -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(catch, js_name = ibisOfficeOcrRecognizeRgba)]
    fn ocr_recognize_rgba_js(width: u32, height: u32, rgba: &[u8]) -> Result<js_sys::Promise, JsValue>;
}

async fn js_models_installed(call: fn() -> Result<js_sys::Promise, JsValue>) -> Vec<String> {
    let Ok(promise) = call() else {
        return Vec::new();
    };
    let Ok(value) = wasm_bindgen_futures::JsFuture::from(promise).await else {
        return Vec::new();
    };
    js_sys::Array::from(&value)
        .iter()
        .filter_map(|item| item.as_string())
        .collect()
}

async fn js_check_quota(
    call: impl FnOnce() -> Result<js_sys::Promise, JsValue>,
) -> Result<(), String> {
    let promise = call().map_err(describe)?;
    wasm_bindgen_futures::JsFuture::from(promise)
        .await
        .map_err(describe)?;
    Ok(())
}

async fn js_model_download(
    call: impl FnOnce() -> Result<js_sys::Promise, JsValue>,
) -> Result<u64, String> {
    let promise = call().map_err(describe)?;
    let value = wasm_bindgen_futures::JsFuture::from(promise)
        .await
        .map_err(describe)?;
    Ok(value.as_f64().unwrap_or(0.0).max(0.0) as u64)
}

async fn js_model_import(
    call: impl FnOnce() -> Result<js_sys::Promise, JsValue>,
    invalid_msg: &str,
) -> Result<String, String> {
    let promise = call().map_err(describe)?;
    let value = wasm_bindgen_futures::JsFuture::from(promise)
        .await
        .map_err(describe)?;
    value
        .as_string()
        .ok_or_else(|| invalid_msg.to_string())
}

async fn js_models_remove(call: fn() -> Result<js_sys::Promise, JsValue>) -> Result<(), String> {
    let promise = call().map_err(describe)?;
    wasm_bindgen_futures::JsFuture::from(promise)
        .await
        .map_err(describe)?;
    Ok(())
}

pub async fn ocr_models_installed() -> Vec<String> {
    js_models_installed(ocr_models_installed_js).await
}

pub async fn ocr_check_quota(required_bytes: u64) -> Result<(), String> {
    js_check_quota(|| ocr_check_quota_js(required_bytes as f64)).await
}

pub async fn ocr_model_download(
    file: &str,
    expected_sha256: &str,
    approx_size: u64,
) -> Result<u64, String> {
    js_model_download(|| ocr_model_download_js(file, expected_sha256, approx_size as f64)).await
}

pub fn ocr_download_progress() -> u64 {
    ocr_download_progress_js().max(0.0) as u64
}

pub fn ocr_download_cancel() {
    ocr_download_cancel_js();
}

pub async fn ocr_model_import(raw_name: &str, bytes: &[u8]) -> Result<String, String> {
    js_model_import(
        || ocr_model_import_js(raw_name, bytes),
        "invalid imported OCR model filename",
    )
    .await
}

pub async fn ocr_models_remove() -> Result<(), String> {
    js_models_remove(ocr_models_remove_js).await
}

#[derive(serde::Deserialize)]
struct WebOcrLineDto {
    box_xyxy: [u32; 4],
    class_index: usize,
    confidence: f32,
    pred_char_count: f32,
    is_vertical: bool,
    text: String,
    order: usize,
}

#[derive(serde::Deserialize)]
struct WebOcrPageDto {
    width: u32,
    height: u32,
    lines: Vec<WebOcrLineDto>,
}

pub async fn ocr_recognize_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<ibis_ocr::OcrPage, String> {
    let promise = ocr_recognize_rgba_js(width, height, rgba).map_err(describe)?;
    let value = wasm_bindgen_futures::JsFuture::from(promise)
        .await
        .map_err(describe)?;
    let json = value
        .as_string()
        .ok_or_else(|| "OCR worker returned non-string response".to_string())?;
    let dto: WebOcrPageDto =
        serde_json::from_str(&json).map_err(|e| format!("invalid OCR worker JSON: {e}"))?;
    Ok(ibis_ocr::OcrPage {
        width: dto.width,
        height: dto.height,
        lines: dto
            .lines
            .into_iter()
            .map(|l| ibis_ocr::OcrLine {
                box_xyxy: l.box_xyxy,
                class_index: l.class_index,
                class_name: ibis_ocr::class_name_for_index(l.class_index),
                confidence: l.confidence,
                pred_char_count: l.pred_char_count,
                is_vertical: l.is_vertical,
                text: l.text,
                order: l.order,
            })
            .collect(),
    })
}

// ---- Whisper-tiny IndexedDB Model Store & Web Worker bridges (`www/model-store.ts`, `www/asr-worker.ts`) ----

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch, js_name = ibisOfficeAsrModelsInstalled)]
    fn asr_models_installed_js() -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(catch, js_name = ibisOfficeAsrCheckQuota)]
    fn asr_check_quota_js(required_bytes: f64) -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(catch, js_name = ibisOfficeAsrModelDownload)]
    fn asr_model_download_js(
        file: &str,
        expected_sha256: &str,
        approx_size: f64,
    ) -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(js_name = ibisOfficeAsrDownloadProgress)]
    fn asr_download_progress_js() -> f64;
    #[wasm_bindgen(js_name = ibisOfficeAsrDownloadCancel)]
    fn asr_download_cancel_js();
    #[wasm_bindgen(catch, js_name = ibisOfficeAsrModelImport)]
    fn asr_model_import_js(raw_name: &str, bytes: &[u8]) -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(catch, js_name = ibisOfficeAsrModelsRemove)]
    fn asr_models_remove_js() -> Result<js_sys::Promise, JsValue>;
    #[wasm_bindgen(catch, js_name = ibisOfficeAsrTranscribeAudio)]
    fn asr_transcribe_audio_js(
        bytes: &[u8],
        ext_hint: &str,
        language: &str,
    ) -> Result<js_sys::Promise, JsValue>;
}

pub async fn asr_models_installed() -> Vec<String> {
    js_models_installed(asr_models_installed_js).await
}

pub async fn asr_check_quota(required_bytes: u64) -> Result<(), String> {
    js_check_quota(|| asr_check_quota_js(required_bytes as f64)).await
}

pub async fn asr_model_download(
    file: &str,
    expected_sha256: &str,
    approx_size: u64,
) -> Result<u64, String> {
    js_model_download(|| asr_model_download_js(file, expected_sha256, approx_size as f64)).await
}

pub fn asr_download_progress() -> u64 {
    asr_download_progress_js().max(0.0) as u64
}

pub fn asr_download_cancel() {
    asr_download_cancel_js();
}

pub async fn asr_model_import(raw_name: &str, bytes: &[u8]) -> Result<String, String> {
    js_model_import(
        || asr_model_import_js(raw_name, bytes),
        "invalid imported ASR model filename",
    )
    .await
}

pub async fn asr_models_remove() -> Result<(), String> {
    js_models_remove(asr_models_remove_js).await
}

#[derive(serde::Deserialize)]
pub struct WebAsrTranscriptSegment {
    pub start_secs: f32,
    pub end_secs: f32,
    pub text: String,
}

#[derive(serde::Deserialize)]
pub struct WebAsrTranscript {
    pub language: Option<String>,
    pub text: String,
    pub markdown: String,
    pub segments: Vec<WebAsrTranscriptSegment>,
}

pub async fn asr_transcribe_audio(
    bytes: &[u8],
    ext_hint: Option<&str>,
    language: Option<&str>,
) -> Result<WebAsrTranscript, String> {
    let promise =
        asr_transcribe_audio_js(bytes, ext_hint.unwrap_or(""), language.unwrap_or(""))
            .map_err(describe)?;
    let value = wasm_bindgen_futures::JsFuture::from(promise)
        .await
        .map_err(describe)?;
    let json = value
        .as_string()
        .ok_or_else(|| "ASR worker returned non-string response".to_string())?;
    serde_json::from_str(&json).map_err(|e| format!("invalid ASR worker JSON: {e}"))
}

// ---- Harper English Spell Check Web Worker bridges (`www/spelling-worker.ts`) ----

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch, js_name = ibisOfficeSpellingCall)]
    fn spelling_call_js(method: &str, arg: &str) -> Result<js_sys::Promise, JsValue>;
}

async fn spelling_call(method: &str, arg: &str) -> Result<String, String> {
    let promise = spelling_call_js(method, arg).map_err(describe)?;
    let value = wasm_bindgen_futures::JsFuture::from(promise)
        .await
        .map_err(describe)?;
    value
        .as_string()
        .ok_or_else(|| format!("Spelling worker ({method}) returned non-string response"))
}

#[derive(serde::Deserialize)]
pub struct WebSpellingIssue {
    pub start: usize,
    pub end: usize,
    pub word: String,
    #[serde(default)]
    pub suggestions: Vec<String>,
}

pub async fn spelling_check_text(text: &str) -> Result<Vec<WebSpellingIssue>, String> {
    let json = spelling_call("checkText", text).await?;
    serde_json::from_str(&json).map_err(|e| format!("invalid spelling worker JSON: {e}"))
}

pub async fn spelling_check_batch(texts: &[String]) -> Result<Vec<Vec<WebSpellingIssue>>, String> {
    let payload = serde_json::to_string(texts).map_err(|e| e.to_string())?;
    let json = spelling_call("checkBatch", &payload).await?;
    serde_json::from_str(&json).map_err(|e| format!("invalid spelling batch JSON: {e}"))
}

pub async fn spelling_learn_word(word: &str) -> Result<(), String> {
    let _ = spelling_call("learn", word).await?;
    Ok(())
}

/// Fetch one external image in the browser on explicit user opt-in (K0260 R10/R13).
/// Uses `mode: "cors"`, `credentials: "omit"`, and `referrerPolicy: "no-referrer"`;
/// CORS errors or non-image responses fail cleanly without panicking.
pub(crate) async fn fetch_external_image(url: &str, max_bytes: usize) -> Result<ibis_formats::eml_fetch::FetchedImage, String> {
    ibis_formats::eml_fetch::validate_external_url(url)?;
    let global = js_sys::global();
    let fetch_val = js_sys::Reflect::get(&global, &JsValue::from_str("fetch")).map_err(describe)?;
    let fetch_fn: js_sys::Function = fetch_val.dyn_into().map_err(|_| "browser fetch API unavailable".to_string())?;
    let init = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&init, &JsValue::from_str("mode"), &JsValue::from_str("cors"));
    let _ = js_sys::Reflect::set(&init, &JsValue::from_str("credentials"), &JsValue::from_str("omit"));
    let _ = js_sys::Reflect::set(&init, &JsValue::from_str("referrerPolicy"), &JsValue::from_str("no-referrer"));
    let promise: js_sys::Promise = fetch_fn.call2(&global, &JsValue::from_str(url), &init).map_err(describe)?.dyn_into().map_err(|_| "fetch did not return a Promise".to_string())?;
    let response = wasm_bindgen_futures::JsFuture::from(promise).await.map_err(describe)?;
    let ok = js_sys::Reflect::get(&response, &JsValue::from_str("ok")).ok().and_then(|v| v.as_bool()).unwrap_or(false);
    if !ok {
        let status = js_sys::Reflect::get(&response, &JsValue::from_str("status")).ok().and_then(|v| v.as_f64()).unwrap_or(0.0) as u16;
        return Err(format!("HTTP {status}"));
    }
    let content_type = js_sys::Reflect::get(&response, &JsValue::from_str("headers"))
        .ok()
        .and_then(|headers| {
            let get_fn: js_sys::Function = js_sys::Reflect::get(&headers, &JsValue::from_str("get")).ok()?.dyn_into().ok()?;
            get_fn.call1(&headers, &JsValue::from_str("content-type")).ok()?.as_string()
        });
    let ab_fn: js_sys::Function = js_sys::Reflect::get(&response, &JsValue::from_str("arrayBuffer")).map_err(describe)?.dyn_into().map_err(|_| "Response.arrayBuffer unavailable".to_string())?;
    let ab_promise: js_sys::Promise = ab_fn.call0(&response).map_err(describe)?.dyn_into().map_err(|_| "arrayBuffer did not return a Promise".to_string())?;
    let buffer = wasm_bindgen_futures::JsFuture::from(ab_promise).await.map_err(describe)?;
    let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
    ibis_formats::eml_fetch::validate_fetched_image(content_type.as_deref(), &bytes, max_bytes)
}
