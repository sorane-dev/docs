// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Docs desktop updater (currently disabled until release keys and
//! platform signing are provisioned). Signed metadata and the downloaded
//! artifact are verified before the inherited replacement logic is entered.
//! See docs/sorane-desktop-updates.md for activation gates and limitations.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::Duration;

use gpui_kit::{App, AsyncApp, ClipboardItem, PromptButton, PromptLevel};
use ibis_office_updater::log::Log;
use ibis_office_updater::{paths, version};

use crate::{i18n, settings};

/// This build's version (version.txt's line for this platform at build time).
const CURRENT: &str = env!("IBIS_VERSION");
// A release key must be reviewed and embedded before update UI is enabled.
// Never accept a trust key from the network, environment, or manifest.
const TRUSTED_UPDATE_KEY_HEX: &str = "";
const MANIFEST_URL: &str = "https://github.com/masanork/ibis-office/releases/latest/download/sorane-update.json";
const RELEASES_URL: &str = "https://github.com/masanork/ibis-office/releases";
/// Attempts at one version after which no more offers are made.
const MAX_ATTEMPTS: u32 = 2;
/// The Docs Apple developer team, configured before activation.
#[cfg(target_os = "macos")]
const TEAM_ID: &str = ""; // Set to the Docs Apple Developer team before enabling updates.

const CHECK_KEY: &str = "app.check-updates";
const ATTEMPT_KEY: &str = "app.update-attempt";

/// The start-up alert of a version this copy cannot update to by itself was shown in this process.
static MANUAL_ALERTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Why this copy cannot update itself, which says what the alert tells the user to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManualKind {
    /// macOS runs the app from App Translocation: move it to Applications and open it again.
    Translocated,
    /// A Flatpak: the bundle of the new version is installed again with `flatpak install`.
    Flatpak,
    /// A build from the source (run out of `target/`, or a Linux binary that is not an AppImage): update the source and build again.
    Source,
    /// The application folder cannot be written to (permission denied): ask an administrator (K0292).
    NotWritable,
    /// Any other: the updates failed twice, or another error occurred. Download and install it again.
    Other,
}

/// Whether this process runs in a Flatpak (`/.flatpak-info`, or FLATPAK_ID). `IBIS_FLATPAK` = `1` / `0` overrides it (the tests).
fn is_flatpak() -> bool {
    match env("IBIS_FLATPAK").as_deref() {
        Some("1") => true,
        Some(_) => false,
        None => Path::new("/.flatpak-info").exists() || env("FLATPAK_ID").is_some(),
    }
}

/// The bundle's name as scripts/bundle-flatpak.sh writes it (`ibisOffice-<version>-Linux-<arch>.flatpak`; arch x86_64 or aarch64).
fn flatpak_file(version: &str) -> String {
    format!("ibisOffice-{version}-Linux-{}.flatpak", std::env::consts::ARCH)
}

/// The command that installs the new Flatpak bundle (the user downloads the file first).
fn flatpak_command(version: &str) -> String {
    format!("flatpak install --user --bundle {}", flatpak_file(version))
}

/// Whether the start-up check's `found` asks for the alert now (once per process): Some(the kind of the wording).
fn startup_alert(found: &Found) -> Option<ManualKind> {
    match found {
        Found::Manual { kind, .. } if !MANUAL_ALERTED.swap(true, std::sync::atomic::Ordering::SeqCst) => Some(*kind),
        _ => None,
    }
}

/// Whether to look for updates at startup (settings; on unless turned off).
pub(crate) fn check_enabled() -> bool {
    settings::get(CHECK_KEY).as_deref() != Some("0")
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn log_for(version: &str) -> Option<Log> {
    Some(Log::new(paths::log_file()?, version))
}

ibis_tls::thread_local! {
    /// The last thing 更新のログを表示 said instead of showing the log (for the tests).
    static LOG_NOTICE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// What 更新のログを表示 last said instead of showing the log (the tests').
pub fn log_notice_for_test() -> Option<String> {
    LOG_NOTICE.with(|n| n.borrow().clone())
}

/// ヘルプ > 更新のログを表示: show `updater.log` in a document window (K0125). Not the folder: a copy of its text, read only, with no file (`BaseEditor::update_log`), so that
/// nothing written there can overwrite the log and the update process can go on appending to it, truncating it and removing it. Pressed again, the window that has it reads the log
/// again and comes to the front. No log yet (or an empty one), or one that cannot be read: it says so and opens nothing, makes no folder and no file.
pub fn reveal_log(cx: &mut App) {
    LOG_NOTICE.with(|n| *n.borrow_mut() = None);
    let notice = |cx: &mut App, text: String| {
        LOG_NOTICE.with(|n| *n.borrow_mut() = Some(text.clone()));
        cx.spawn(async move |cx: &mut AsyncApp| {
            prompt(cx, PromptLevel::Info, i18n::text("help.update-log").to_string(), text, vec![PromptButton::ok("OK")]).await;
        })
        .detach();
    };
    let Some(path) = paths::log_file() else {
        notice(cx, i18n::text("fix.update.log-none").to_string());
        return;
    };
    match std::fs::metadata(&path) {
        Ok(meta) if meta.is_file() && meta.len() > 0 => {}
        Ok(meta) if meta.is_file() => return notice(cx, i18n::text("fix.update.log-none").to_string()),
        Ok(_) => return notice(cx, i18n::format("fix.update.log-unreadable", &[("reason", &"not a file")])),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return notice(cx, i18n::text("fix.update.log-none").to_string()),
        Err(e) => return notice(cx, i18n::format("fix.update.log-unreadable", &[("reason", &e.to_string())])),
    }
    // A log that cannot be opened for reading is told before a window is made for it.
    if let Err(e) = std::fs::File::open(&path) {
        return notice(cx, i18n::format("fix.update.log-unreadable", &[("reason", &e.to_string())]));
    }
    // The window that shows it already: read again, in front.
    for window in cx.windows() {
        let Some(root) = window.downcast::<gpui_kit::component::Root>() else { continue };
        let editor = root.update(cx, |root, _, _| root.view().clone().downcast::<crate::editor::BaseEditor>().ok()).ok().flatten();
        if let Some(editor) = editor
            && editor.read(cx).update_log
        {
            let again = path.clone();
            window
                .update(cx, |_, window, cx| {
                    window.activate_window();
                    editor.update(cx, |e, cx| e.open_path(again, None, window, cx))
                })
                .ok();
            return;
        }
    }
    crate::app::open_path_in_app(path, cx);
}

// ---- Start-up ----------------------------------------------------------

/// What the background check found.
#[derive(Clone, Debug)]
enum Found {
    /// This copy is the latest.
    Nothing,
    /// The check could not be made (no network, no version.txt line, the download failed) or this copy is a build that does
    /// not update itself and says nothing (never: a build from the source and a Flatpak are `Manual`). Silent at start-up; the user's own check says so.
    Failed,
    /// The zip of `version` is downloaded.
    Ready { version: String, zip: PathBuf, artifact: Option<ibis_office_updater::signed_manifest::Artifact> },
    /// A newer version exists, but this copy requires manual installation.
    Manual { version: String, kind: ManualKind },
}

struct FlightSlot {
    result: Mutex<Option<Found>>,
    ready: Condvar,
}

/// Coalesces overlapping update checks in this process so `background_check`, `check_now` and rapid repeat calls share
/// one network check / download instead of racing on the same update folder (#433).
struct SingleFlight {
    active: Mutex<Option<Arc<FlightSlot>>>,
}

impl SingleFlight {
    const fn new() -> Self {
        Self { active: Mutex::new(None) }
    }

    fn run(&self, work: impl FnOnce() -> Found) -> Found {
        enum Role {
            Leader(Arc<FlightSlot>),
            Follower(Arc<FlightSlot>),
        }
        let role = {
            let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(slot) = active.as_ref() {
                Role::Follower(Arc::clone(slot))
            } else {
                let slot = Arc::new(FlightSlot { result: Mutex::new(None), ready: Condvar::new() });
                *active = Some(Arc::clone(&slot));
                Role::Leader(slot)
            }
        };
        match role {
            Role::Follower(slot) => {
                let mut res = slot.result.lock().unwrap_or_else(|e| e.into_inner());
                while res.is_none() {
                    res = slot.ready.wait(res).unwrap_or_else(|e| e.into_inner());
                }
                res.clone().unwrap_or(Found::Failed)
            }
            Role::Leader(slot) => {
                // Drop guard clears the active slot and wakes followers even if `work` panics.
                struct Finish<'a> {
                    flight: &'a SingleFlight,
                    slot: Arc<FlightSlot>,
                    result: Option<Found>,
                }
                impl Drop for Finish<'_> {
                    fn drop(&mut self) {
                        let outcome = self.result.take().unwrap_or(Found::Failed);
                        {
                            let mut res = self.slot.result.lock().unwrap_or_else(|e| e.into_inner());
                            *res = Some(outcome);
                        }
                        {
                            let mut active = self.flight.active.lock().unwrap_or_else(|e| e.into_inner());
                            if active.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &self.slot)) {
                                *active = None;
                            }
                        }
                        self.slot.ready.notify_all();
                    }
                }
                let mut finish = Finish { flight: self, slot, result: None };
                let found = work();
                finish.result = Some(found.clone());
                found
            }
        }
    }
}

static CHECK_FLIGHT: SingleFlight = SingleFlight::new();

ibis_tls::thread_local! {
    /// The newer version the start-up check found (kept for the About window's 「新しいバージョンがあります。」 button, which asks
    /// the question again whatever was answered, or the setting 起動時に更新を確かめる says, at start-up).
    static AVAILABLE: std::cell::RefCell<Option<Found>> = const { std::cell::RefCell::new(None) };
    /// For the tests: the versions the question was asked about again.
    /// A check of the user's own is running (a second click while it runs does nothing).
    static CHECKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// For the tests: how many times the user's own check was asked for.
    #[cfg(any(test, feature = "scenarios"))]
    static CHECKED_NOW: std::cell::RefCell<u32> = const { std::cell::RefCell::new(0) };
    #[cfg(any(test, feature = "scenarios"))]
    static ALERTS: std::cell::RefCell<Vec<ManualKind>> = const { std::cell::RefCell::new(Vec::new()) };
    #[cfg(any(test, feature = "scenarios"))]
    static ASKED_AGAIN: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The newer version the start-up check found, if it did.
pub fn available_version() -> Option<String> {
    AVAILABLE.with(|a| match a.borrow().as_ref() {
        Some(Found::Ready { version, .. } | Found::Manual { version, .. }) => Some(version.clone()),
        _ => None,
    })
}

/// For the tests (no network): what the start-up check would have found.
#[cfg(any(test, feature = "scenarios"))]
pub fn set_available_for_test(version: Option<&str>) {
    AVAILABLE.with(|a| *a.borrow_mut() = version.map(|v| Found::Ready { version: v.to_string(), zip: PathBuf::new(), artifact: None }));
}

/// For the tests (no network): the start-up check found a version this copy cannot update to by itself.
#[cfg(any(test, feature = "scenarios"))]
pub fn set_manual_for_test(version: &str, kind: ManualKind) {
    AVAILABLE.with(|a| *a.borrow_mut() = Some(Found::Manual { version: version.to_string(), kind }));
}

/// For the tests: the start-up check's result is `found` (Manual: `Some(translocated)`); the alert is shown as at start-up
/// (once in a process). `reset` forgets the alerts of before (a new process).
#[cfg(any(test, feature = "scenarios"))]
pub fn startup_manual_for_test(kind: ManualKind, reset: bool) {
    if reset {
        MANUAL_ALERTED.store(false, std::sync::atomic::Ordering::SeqCst);
    }
    let found = Found::Manual { version: "99.0.0".into(), kind };
    if let Some(kind) = startup_alert(&found) {
        ALERTS.with(|a| a.borrow_mut().push(kind));
    }
}

/// For the tests: the alerts shown (by the kind of their wording), oldest first.
#[cfg(any(test, feature = "scenarios"))]
pub fn alerts_for_test() -> Vec<ManualKind> {
    ALERTS.with(|a| a.borrow().clone())
}

/// For the tests: how many updates were counted as attempts at `version` (a copy that cannot update itself counts none).
#[cfg(any(test, feature = "scenarios"))]
pub fn attempts_for_test(version: &str) -> u32 {
    attempts(version)
}

/// For the tests: the unusable-copy result of the check for `latest` (as `check` makes it).
#[cfg(any(test, feature = "scenarios"))]
pub fn unusable_copy_for_test(latest: &str, reason: &str) -> bool {
    matches!(unusable_copy(latest, reason), Found::Manual { .. })
}

/// For the tests: the kind of alert `unusable_copy` gives for `reason`.
#[cfg(any(test, feature = "scenarios"))]
pub fn unusable_kind_for_test(latest: &str, reason: &str) -> Option<ManualKind> {
    match unusable_copy(latest, reason) {
        Found::Manual { kind, .. } => Some(kind),
        _ => None,
    }
}

/// For the tests: the words of the alert of `kind` for `version` (title, detail), and the command the Flatpak alert copies.
#[cfg(any(test, feature = "scenarios"))]
pub fn alert_words_for_test(kind: ManualKind, version: &str) -> (String, String, Option<String>) {
    let (title, detail, _) = alert_words(kind, version);
    (title, detail, (kind == ManualKind::Flatpak).then(|| flatpak_command(version)))
}

/// For the tests: `flatpak` instead of the real detection.
#[cfg(any(test, feature = "scenarios"))]
pub fn is_flatpak_for_test() -> bool {
    is_flatpak()
}

/// For the tests: how many times 更新を確認 was used.
#[cfg(any(test, feature = "scenarios"))]
pub fn checked_now_for_test() -> u32 {
    CHECKED_NOW.with(|c| *c.borrow())
}

/// For the tests: the versions the question was asked about again, oldest first.
#[cfg(any(test, feature = "scenarios"))]
pub fn asked_again_for_test() -> Vec<String> {
    ASKED_AGAIN.with(|a| a.borrow().clone())
}

/// Ask the question the start-up check asked (「新しいバージョンが見つかりました。更新しますか？」) again. A click asks
/// whatever was answered before and whatever the setting says: an update that was refused is still there.
pub(crate) fn offer_again(cx: &mut App) {
    let _ = &cx;
    let Some(found) = AVAILABLE.with(|a| a.borrow().clone()) else { return };
    #[cfg(any(test, feature = "scenarios"))]
    {
        match &found {
            Found::Ready { version, .. } => ASKED_AGAIN.with(|a| a.borrow_mut().push(version.clone())),
            // The click always gets the alert (the once-per-process limit is the start-up's).
            Found::Manual { kind, .. } => ALERTS.with(|a| a.borrow_mut().push(*kind)),
            Found::Nothing | Found::Failed => {}
        }
        return;
    }
    #[allow(unreachable_code)]
    cx.spawn(async move |cx: &mut AsyncApp| match found {
        Found::Ready { version, zip, artifact } => offer(cx, version, zip, artifact, true).await,
        Found::Manual { version, kind } => show_failed(cx, kind, &version).await,
        Found::Nothing | Found::Failed => {}
    })
    .detach();
}

/// ヘルプ > 更新を確認 / the start page's 更新を確認: the user's own check, whatever the setting 起動時に更新を確かめる says
/// and whether the start-up question was refused. A newer version asks the update question; none says so (「最新です」);
/// a check that could not be made says so too. Never on iOS and Android (`check_inner`). Not in the browser (no updater there; the caller does not show it).
pub fn check_now(cx: &mut App) {
    #[cfg(any(test, feature = "scenarios"))]
    {
        let _ = &cx;
        CHECKED_NOW.with(|c| *c.borrow_mut() += 1);
        return;
    }
    #[allow(unreachable_code)]
    {
        if CHECKING.with(|c| c.replace(true)) {
            return;
        }
        // Advance the UI check epoch so any in-flight `background_check` knows the user's check took ownership of the prompt.
        CHECK_EPOCH.with(|e| e.set(e.get().wrapping_add(1)));
        cx.spawn(async move |cx: &mut AsyncApp| {
            // A version the start-up check found and downloaded is asked about at once.
            let known = AVAILABLE.with(|a| a.borrow().clone());
            let found = match known {
                Some(found @ (Found::Ready { .. } | Found::Manual { .. })) => found,
                _ => {
                    let found = cx.background_executor().spawn(async { check() }).await;
                    LAST_BACKGROUND.with(|l| l.set(Some(crate::clock::unix_millis())));
                    found
                }
            };
            if matches!(found, Found::Ready { .. } | Found::Manual { .. }) {
                AVAILABLE.with(|a| *a.borrow_mut() = Some(found.clone()));
                cx.update(|cx| cx.refresh_windows());
            }
            match found {
        Found::Ready { version, zip, artifact } => offer(cx, version, zip, artifact, true).await,
        Found::Manual { version, kind } => show_failed(cx, kind, &version).await,
                Found::Nothing => {
                    let detail = i18n::format("fix.update.latest.detail", &[("current", &CURRENT)]);
                    prompt(cx, PromptLevel::Info, i18n::text("fix.update.latest").to_string(), detail, vec![PromptButton::ok("OK")]).await;
                }
                Found::Failed => {
                    let log = paths::log_file().map(|p| p.display().to_string()).unwrap_or_default();
                    let detail = format!("{}\n\n{}", i18n::text("fix.update.check-failed.detail"), i18n::format("fix.update.log-path", &[("log", &log)]));
                    prompt(cx, PromptLevel::Warning, i18n::text("fix.update.check-failed").to_string(), detail, vec![PromptButton::ok("OK")]).await;
                }
            }
            CHECKING.with(|c| c.set(false));
        })
        .detach();
    }
}

/// Called once the first window is open: look for an update without delaying anything. The check is made whatever the setting
/// 起動時に更新を確かめる says (the start window's 「ibisOffice を更新する」 button needs it); the setting only decides whether
/// the question 「更新しますか？」 is asked by itself.
pub fn start(cx: &mut App) {
    background_check(cx, check_enabled(), Duration::from_secs(3));
}

/// Minutes during which a check that was made is not made again.
const RECHECK_MILLIS: u64 = 30 * 60 * 1000;

ibis_tls::thread_local! {
    /// A background check is running.
    static BACKGROUND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// When the last background check was started (`clock::unix_millis`).
    static LAST_BACKGROUND: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    /// Incremented whenever `check_now` takes over, so an overlapping `background_check` does not show a duplicate prompt.
    static CHECK_EPOCH: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn background_check(cx: &mut App, ask: bool, delay: Duration) {
    // No network in the tests.
    #[cfg(any(test, feature = "scenarios"))]
    {
        let _ = (&cx, ask, delay);
        return;
    }
    #[allow(unreachable_code)]
    {
        let now = crate::clock::unix_millis();
        // A newer version is already known; or a check (background or user-initiated) was made lately or is running.
        if available_version().is_some() || BACKGROUND.with(|b| b.get()) || CHECKING.with(|c| c.get()) {
            return;
        }
        if LAST_BACKGROUND.with(|l| l.get()).is_some_and(|last| now.saturating_sub(last) < RECHECK_MILLIS) {
            return;
        }
        let epoch = CHECK_EPOCH.with(|e| e.get());
        BACKGROUND.with(|b| b.set(true));
        LAST_BACKGROUND.with(|l| l.set(Some(now)));
        cx.spawn(async move |cx: &mut AsyncApp| {
            if !delay.is_zero() {
                // Not while the app is starting.
                cx.background_executor().timer(delay).await;
                if available_version().is_some() || CHECKING.with(|c| c.get()) || CHECK_EPOCH.with(|e| e.get()) != epoch {
                    BACKGROUND.with(|b| b.set(false));
                    return;
                }
            }
            let found = cx.background_executor().spawn(async { check() }).await;
            BACKGROUND.with(|b| b.set(false));
            if matches!(found, Found::Ready { .. } | Found::Manual { .. }) {
                AVAILABLE.with(|a| *a.borrow_mut() = Some(found.clone()));
                // The start window shows its button.
                cx.update(|cx| cx.refresh_windows());
            }
            // If `check_now` joined this same flight, it owns presenting the single prompt to the user.
            if !ask || CHECKING.with(|c| c.get()) || CHECK_EPOCH.with(|e| e.get()) != epoch {
                return;
            }
            match found {
                Found::Nothing | Found::Failed => {}
                found @ Found::Manual { .. } => {
                    // At every start, once in the process: the alert has the download button, so an update that cannot be made
                    // by the app is still reached.
                    if let Some(kind) = startup_alert(&found) {
                        if let Found::Manual { version, .. } = &found {
                            show_failed(cx, kind, version).await;
                        }
                    }
                }
                Found::Ready { version, zip, artifact } => offer(cx, version, zip, artifact, false).await,
            }
        })
        .detach();
    }
}

fn signed_artifact_target(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("macos", "aarch64") => Some("macos-arm64"),
        ("macos", "x86_64") => Some("macos-x64"),
        ("windows", "x86_64") => Some("windows-x64"),
        ("linux", "x86_64") => Some("linux-x64-appimage"),
        ("linux", "aarch64") => Some("linux-arm64-appimage"),
        _ => None,
    }
}

/// The steps up to the downloaded zip (run off the main thread), coalesced across overlapping callers in this process.
fn check() -> Found {
    run_check_with(|| installed_copy().map(|_| ()))
}

fn run_check_with(install_ok: impl FnOnce() -> Result<(), String>) -> Found {
    CHECK_FLIGHT.run(|| check_inner(install_ok))
}

fn check_inner(install_ok: impl FnOnce() -> Result<(), String>) -> Found {
    // iOS and Android: the store updates the app, so nothing is read from the network, whoever asks (every check comes through here).
    // The same on a system version.txt has no line for.
    if crate::mobile_os::is_mobile_os() || version::PLATFORM.is_empty() {
        return Found::Nothing;
    }
    cleanup_old_files();
    clear_attempts_if_updated();

    let Some(key) = decode_hex::<32>(TRUSTED_UPDATE_KEY_HEX) else { return check_failed("invalid trusted update key") };
    let manifest_text = match fetch_bounded(MANIFEST_URL, 64 * 1024) { Ok(v) => v, Err(err) => return check_failed(&err) };
    let sig_text = match fetch_bounded(&format!("{MANIFEST_URL}.sig"), 256) { Ok(v) => v, Err(err) => return check_failed(&err) };
    let Some(sig) = decode_hex::<64>(sig_text.trim()) else { return check_failed("invalid update manifest signature") };
    let now = match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) { Ok(v) => v.as_secs(), Err(err) => return check_failed(&err.to_string()) };
    let Some(target) = signed_artifact_target(std::env::consts::OS, std::env::consts::ARCH) else {
        return check_failed("unsupported update target");
    };
    let manifest = match ibis_office_updater::update_transport::select_update(manifest_text.as_bytes(), &sig, &key, now, target, CURRENT) {
        Ok(Some(v)) => v, Ok(None) => return Found::Nothing, Err(err) => return check_failed(&err.to_string()),
    };
    let Some(artifact) = manifest.artifact(target) else { return check_failed("missing target artifact in update manifest") };
    let latest = manifest.version.clone();
    let Some(log) = log_for(&latest) else { return Found::Failed };
    log.ok("check", &format!("a newer version: {latest} (current {CURRENT})"));

    #[cfg(target_os = "macos")]
    if TEAM_ID.is_empty() {
        log.info("check", "Apple signing team is not configured: offering manual download");
        return Found::Manual { version: latest, kind: ManualKind::Other };
    }
    if attempts(&latest) >= MAX_ATTEMPTS {
        log.info("check", &format!("{MAX_ATTEMPTS} attempts at {latest} did not end in it running: no more offers"));
        return Found::Manual { version: latest, kind: ManualKind::Other };
    }
    if let Err(reason) = install_ok() {
        log.fail("check", &format!("this copy cannot update itself: {reason}"));
        return unusable_copy(&latest, &reason);
    }

    match download_signed(&log, &latest, artifact) {
        Ok(zip) => Found::Ready { version: latest, zip, artifact: Some(artifact.clone()) },
        Err(err) => {
            log.fail("download", &err);
            Found::Failed
        }
    }
}

/// The check ended with no answer: the reason goes to the log (#501), under the version that runs (the new one is not known).
fn check_failed(reason: &str) -> Found {
    if let Some(log) = log_for(CURRENT) {
        log.fail("check", reason);
    }
    Found::Failed
}

/// The result when this copy cannot update itself (`reason` of `installed_copy`). Not an attempt (`count_attempt` is for updates
/// that were started and failed): at every start the alert with the download button is shown, once per process.
fn unusable_copy(latest: &str, reason: &str) -> Found {
    let kind = if reason.contains("App Translocation") {
        ManualKind::Translocated
    } else if reason.starts_with("a Flatpak") {
        ManualKind::Flatpak
    } else if reason.starts_with("a build run") {
        ManualKind::Source
    } else if reason.contains(" is not writable") {
        ManualKind::NotWritable
    } else {
        ManualKind::Other
    };
    Found::Manual { version: latest.to_string(), kind }
}

/// Folders of finished or older updates left in the update folder (an updater on Windows cannot remove the folder it runs from).
fn cleanup_old_files() {
    let Some(root) = paths::update_root() else { return };
    let Ok(entries) = std::fs::read_dir(&root) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if version::valid(&name) && !version::is_newer(&name, CURRENT) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

// ---- Attempts ----------------------------------------------------------

/// How many times an update to `version` was started.
fn attempts(version: &str) -> u32 {
    let stored = settings::get(ATTEMPT_KEY).unwrap_or_default();
    match stored.split_once(':') {
        Some((v, n)) if v == version => n.parse().unwrap_or(0),
        _ => 0,
    }
}

fn count_attempt(version: &str) {
    settings::set(ATTEMPT_KEY, &format!("{version}:{}", attempts(version) + 1));
}

/// Running the version an attempt was for (or a newer one): that attempt worked.
fn clear_attempts_if_updated() {
    let stored = settings::get(ATTEMPT_KEY).unwrap_or_default();
    if let Some((v, _)) = stored.split_once(':')
        && !version::is_newer(v, CURRENT)
    {
        settings::set(ATTEMPT_KEY, "");
    }
}

// ---- Where this copy is installed --------------------------------------

/// How many files the install folder holds that no version of ibisOffice distributed (the user's own). Windows only: the folder is the
/// user's too there; the macOS .app and the Linux AppImage are one unit with nothing of the user's in them.
fn user_files_in_install_folder() -> Option<usize> {
    if !cfg!(windows) {
        return None;
    }
    let dir = installed_copy().ok()?;
    Some(ibis_office_updater::swap::user_files(&dir, &ibis_office_updater::swap::parse_list(ibis_office_updater::swap::DISTRIBUTED)).len())
}

/// The old version an update moved aside (`<installed>.update-backup`) is removed at the first start of a new version (called by the
/// startup migration, once per upgrade). The updater removes it itself once the new version runs, but it cannot while the old
/// `ibisOffice.exe` still runs (Windows: "os error 5", about 100 MB left); the new version's first start is when it is safe. Failures
/// are only logged: the next update replaces the leftover anyway.
pub(crate) fn remove_leftover_backup() {
    let Ok(dir) = installed_copy() else { return };
    std::thread::spawn(move || {
        let backup = ibis_office_updater::swap::backup_of(&dir);
        if !backup.exists() {
            return;
        }
        #[cfg(target_os = "macos")]
        let result = ibis_office_updater::swap::cleanup(&dir);
        #[cfg(not(target_os = "macos"))]
        let result = if backup.is_dir() { ibis_office_updater::swap::cleanup_files(&dir) } else { std::fs::remove_file(&backup).map_err(|e| e.to_string()) };
        if let Some(log) = log_for(env!("IBIS_VERSION")) {
            match result {
                Ok(()) => log.ok("leftover-backup", &format!("removed {} at the first start of the new version", backup.display())),
                Err(e) => log.fail("leftover-backup", &format!("could not remove {}: {e} (the next update replaces it)", backup.display())),
            }
        }
    });
}

/// The installed copy to replace: the `.app` (macOS), the folder of `ibisOffice.exe` (Windows) or the AppImage (Linux), or why it cannot be.
fn installed_copy() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let exe = crate::plain_path::canonical(&exe).unwrap_or(exe);
    let text = exe.to_string_lossy().replace('\\', "/");
    // A Flatpak is updated by installing the new bundle again (the sandbox's folders are not the app's to replace).
    if is_flatpak() {
        return Err("a Flatpak (it is updated by installing the new bundle: flatpak install --user --bundle)".into());
    }
    if text.contains("/target/release/") || text.contains("/target/debug/") || text.contains("/target/dist/") {
        return Err("a build run from the source tree".into());
    }
    #[cfg(target_os = "macos")]
    let app = {
        if text.contains("/AppTranslocation/") {
            return Err("running from macOS's App Translocation (move ibisOffice.app to Applications and open it from there)".into());
        }
        // Contents/MacOS/ibisOffice -> the .app.
        let app = exe.parent().and_then(Path::parent).and_then(Path::parent).map(Path::to_path_buf);
        match app {
            Some(app) if app.extension().is_some_and(|e| e == "app") => app,
            _ => return Err(format!("{} is not inside an .app", exe.display())),
        }
    };
    // The AppImage its runtime started this copy from.
    #[cfg(target_os = "linux")]
    let app = match env("APPIMAGE") {
        Some(appimage) => PathBuf::from(appimage),
        None => return Err("a build run without its AppImage (APPIMAGE is not set)".into()),
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let app = exe.parent().map(Path::to_path_buf).ok_or("no folder")?;
    let parent = app.parent().ok_or("no parent folder")?;
    probe_writable(parent, &app)?;
    Ok(app)
}

/// Whether the update can do what it needs to do. Windows (`swap::install_files`): a backup *folder* `<app>.update-backup` is made beside the
/// app folder (so `parent` must allow making a folder, not a file: a standard user can make a folder in `C:\` but not a file, #268) and the
/// files inside the app folder are replaced (so `app` must allow writing a file). macOS and Linux: a copy is made beside the app, so a file
/// is written in `parent`.
#[cfg(windows)]
fn probe_writable(parent: &Path, app: &Path) -> Result<(), String> {
    let dir = parent.join(format!(".ibis-update-probe-{}", std::process::id()));
    match std::fs::create_dir(&dir) {
        Ok(()) => {
            let _ = std::fs::remove_dir(&dir);
        }
        Err(err) => return Err(format!("{} is not writable (a folder cannot be made in it): {err}", parent.display())),
    }
    let file = app.join(format!(".ibis-update-probe-{}", std::process::id()));
    match std::fs::write(&file, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&file);
            Ok(())
        }
        Err(err) => Err(format!("{} is not writable: {err}", app.display())),
    }
}

#[cfg(not(windows))]
fn probe_writable(parent: &Path, _app: &Path) -> Result<(), String> {
    let probe = parent.join(format!(".ibis-update-probe-{}", std::process::id()));
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            Ok(())
        }
        Err(err) => Err(format!("{} is not writable: {err}", parent.display())),
    }
}

// ---- Downloading -------------------------------------------------------

fn command(program: &str) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

/// Run a command, with its output as the error when it fails.
#[cfg(not(target_os = "linux"))]
fn run(command: &mut Command) -> Result<String, String> {
    let out = command.output().map_err(|e| format!("{:?}: {e}", command.get_program()))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        return Ok(stdout);
    }
    Err(format!("{:?} {}: {} {}", command.get_program(), out.status, stdout.trim(), String::from_utf8_lossy(&out.stderr).trim()))
}

fn decode_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 || !text.is_ascii() { return None; }
    let mut out = [0u8; N];
    for (i, b) in out.iter_mut().enumerate() { *b = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?; }
    Some(out)
}

fn fetch_bounded(url: &str, limit: u64) -> Result<String, String> {
    let mut bytes = Vec::new();
    ibis_office_updater::update_transport::fetch_to(url, limit, 20, &mut bytes)?;
    String::from_utf8(bytes).map_err(|_| "metadata is not UTF-8".into())
}

fn download_signed(log: &Log, version: &str, artifact: &ibis_office_updater::signed_manifest::Artifact) -> Result<PathBuf, String> {
    let dir = paths::update_dir(version).ok_or("no folder for update")?;
    let url = format!("{RELEASES_URL}/download/sorane-v{version}/{}", artifact.filename);
    let file = ibis_office_updater::update_transport::download_verified(&url, artifact, &dir)?;
    log.ok("verify", "signed size and SHA-256 match");
    Ok(file)
}

pub(crate) fn sha256_of(file: &Path) -> Result<String, String> {
    use sha2::{Digest as _, Sha256};
    use std::fmt::Write as _;
    use std::io::Read as _;

    let mut f = std::fs::File::open(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("{}: {e}", file.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}




/// The error stream of a command (codesign writes its report there), whether or not it succeeds.
#[cfg(target_os = "macos")]
fn run_stderr(command: &mut Command) -> String {
    command.output().map(|o| String::from_utf8_lossy(&o.stderr).into_owned()).unwrap_or_default()
}

/// Unpacked and checked: the new copy and the updater inside it.
struct Unpacked {
    /// The new `.app` (macOS), folder (Windows) or AppImage (Linux).
    new: PathBuf,
    /// Empty on Linux, where the helper comes from the currently running AppImage.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    updater: PathBuf,
}

/// Check the AppImage downloaded (run off the main thread): an ELF program
/// with AppImage's mark, nothing to unpack.
#[cfg(target_os = "linux")]
fn unpack(log: &Log, _version: &str, appimage: &Path) -> Result<Unpacked, String> {
    use std::io::Read as _;
    log.start("verify-app", &appimage.display().to_string());
    let mut head = [0u8; 11];
    std::fs::File::open(appimage).and_then(|mut f| f.read_exact(&mut head)).map_err(|e| format!("{}: {e}", appimage.display()))?;
    if head[..4] != *b"\x7fELF" || head[8..11] != *b"AI\x02" {
        return Err(format!("{} is not an AppImage", appimage.display()));
    }
    log.ok("verify-app", "an AppImage");
    Ok(Unpacked { new: appimage.to_path_buf(), updater: PathBuf::new() })
}

/// Unpack `zip` and check what is in it (run off the main thread).
#[cfg(not(target_os = "linux"))]
fn unpack(log: &Log, version: &str, zip: &Path) -> Result<Unpacked, String> {
    let dir = zip.parent().ok_or("no folder")?.join("unpacked");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    log.start("unpack", &zip.display().to_string());
    #[cfg(target_os = "macos")]
    run(command("ditto").args(["-x", "-k"]).arg(zip).arg(&dir))?;
    #[cfg(not(target_os = "macos"))]
    run(command("tar").arg("-xf").arg(zip).arg("-C").arg(&dir))?;
    log.ok("unpack", &dir.display().to_string());

    #[cfg(target_os = "macos")]
    {
        let app = std::fs::read_dir(&dir)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "app"))
            .ok_or("the zip has no .app")?;
        log.start("verify-app", &app.display().to_string());
        let plist = app.join("Contents/Info.plist");
        let found = run(command("/usr/libexec/PlistBuddy").args(["-c", "Print :CFBundleShortVersionString"]).arg(&plist))?;
        if found.trim() != version {
            return Err(format!("the new app is version {}, not {version}", found.trim()));
        }
        if TEAM_ID.is_empty() { return Err("Docs signing team is not configured".into()); }
        run(command("codesign").args(["--verify", "--deep", "--strict"]).arg(&app)).map_err(|e| format!("codesign --verify: {e}"))?;
        let info = run_stderr(command("codesign").args(["-dv", "--verbose=2"]).arg(&app));
        if !info.contains(&format!("TeamIdentifier={TEAM_ID}")) { return Err("unexpected signing team".into()); }
        run(command("spctl").args(["-a", "-t", "exec"]).arg(&app)).map_err(|e| format!("spctl: {e}"))?;
        let updater = app.join("Contents/MacOS/ibisOfficeUpdater");
        if !updater.is_file() {
            return Err("the new app has no ibisOfficeUpdater".into());
        }
        log.ok("verify-app", &format!("version {version}"));
        Ok(Unpacked { new: app, updater })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = version;
        // The zip holds one folder, ibisOffice\ (ibisOffice.exe, ibisOfficeUpdater.exe, Resources\).
        let folder = std::fs::read_dir(&dir).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).find(|p| p.join("ibisOffice.exe").is_file()).ok_or("the zip has no folder with ibisOffice.exe")?;
        let updater = folder.join("ibisOfficeUpdater.exe");
        if !updater.is_file() {
            return Err("the new folder has no ibisOfficeUpdater.exe".into());
        }
        log.ok("verify-app", &folder.display().to_string());
        Ok(Unpacked { new: folder, updater })
    }
}

// ---- Asking, then handing over -----------------------------------------

/// Whether any window has edits not yet saved (the same sign the close confirmation uses).
fn any_unsaved(cx: &mut App) -> bool {
    let mut unsaved = false;
    for window in cx.windows() {
        if let Some(root) = window.downcast::<gpui_kit::component::Root>() {
            let _ = root.update(cx, |root, _, app| {
                for editor in crate::window_editors::all_in_root(root, app) {
                    let editor = editor.read(app);
                    unsaved |= editor.has_document && editor.document.can_undo();
                }
            });
        }
    }
    unsaved
}

/// Show a prompt over the active window; the index of the button chosen.
async fn prompt(cx: &mut AsyncApp, level: PromptLevel, message: String, detail: String, buttons: Vec<PromptButton>) -> Option<usize> {
    let receiver = cx.update(|cx| {
        let window = cx.active_window().or_else(|| cx.windows().first().copied())?;
        window.update(cx, |_, window, cx| window.prompt(level, &message, Some(&detail), &buttons, cx)).ok()
    })?;
    receiver.await.ok()
}

/// The title, the detail and the buttons' captions of the alert for a copy that cannot update itself.
fn alert_words(kind: ManualKind, version: &str) -> (String, String, Vec<String>) {
    let open = i18n::text("fix.update.open-site").to_string();
    match kind {
        ManualKind::Flatpak => (
            i18n::format("fix.update.manual", &[("version", &version)]),
            i18n::format("fix.update.flatpak.detail", &[("command", &flatpak_command(version)), ("url", &RELEASES_URL)]),
            vec![open, i18n::text("fix.update.copy-command").to_string(), "OK".to_string()],
        ),
        ManualKind::Source => (
            i18n::format("fix.update.manual", &[("version", &version)]),
            i18n::format("fix.update.source.detail", &[("url", &RELEASES_URL)]),
            vec![open, "OK".to_string()],
        ),
        ManualKind::Translocated | ManualKind::NotWritable | ManualKind::Other => {
            let log = paths::log_file().map(|p| p.display().to_string()).unwrap_or_default();
            let body = match kind {
                ManualKind::Translocated => i18n::format("fix.update.translocated.detail", &[("url", &RELEASES_URL)]),
                ManualKind::NotWritable => i18n::text("fix.update.not-writable.detail").to_string(),
                _ => i18n::format("fix.update.failed.detail", &[("url", &RELEASES_URL)]),
            };
            (
                i18n::text("fix.update.failed").to_string(),
                format!("{body}\n\n{}", i18n::format("fix.update.log-path", &[("log", &log)])),
                vec![open, "OK".to_string()],
            )
        }
    }
}

async fn show_failed(cx: &mut AsyncApp, kind: ManualKind, version: &str) {
    let (title, detail, captions) = alert_words(kind, version);
    let mut captions = captions.into_iter();
    let mut buttons = vec![PromptButton::ok(captions.next().unwrap_or_default())];
    let copy = kind == ManualKind::Flatpak;
    if copy {
        buttons.push(PromptButton::ok(captions.next().unwrap_or_default()));
    }
    buttons.push(PromptButton::cancel(captions.next().unwrap_or_default()));
    match prompt(cx, PromptLevel::Warning, title, detail, buttons).await {
        Some(0) => cx.update(|cx| crate::external::open_url(RELEASES_URL, cx)),
        Some(1) if copy => cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(flatpak_command(version)))),
        _ => {}
    }
}

async fn offer(cx: &mut AsyncApp, version: String, zip: PathBuf, artifact: Option<ibis_office_updater::signed_manifest::Artifact>, asked_by_user: bool) {
    // Not while there is work not saved: the app quits when the update starts. (Not at the user's own click: the question is
    // shown at once, and saying はい with work unsaved is turned away below.)
    while !asked_by_user && cx.update(|cx| any_unsaved(cx)) {
        cx.background_executor().timer(Duration::from_secs(30)).await;
    }
    let answer = if env("IBIS_UPDATE_AUTO_YES").as_deref() == Some("1") {
        Some(0)
    } else {
        let buttons = vec![PromptButton::ok(i18n::text("fix.update.yes")), PromptButton::cancel(i18n::text("fix.update.no"))];
        let mut detail = i18n::format("fix.update.found.detail", &[("version", &version), ("current", &CURRENT)]).to_string();
        // Windows: files of the user's in the install folder stay, but they are better elsewhere (GitHub issue #136).
        if let Some(count) = user_files_in_install_folder().filter(|n| *n > 0) {
            detail = format!("{detail}\n\n{}", i18n::plural("fix.update.user-files", Some(count as u64), &[("count", &count.to_string())]));
        }
        prompt(cx, PromptLevel::Info, i18n::text("fix.update.found").to_string(), detail, buttons).await
    };
    if answer != Some(0) {
        if let Some(log) = log_for(&version) {
            log.info("offer", "the user chose not to update now");
        }
        return;
    }
    if cx.update(|cx| any_unsaved(cx)) {
        // Edited while the question was open: ask again next time.
        if let Some(log) = log_for(&version) {
            log.info("offer", "there is unsaved work: not updating now");
        }
        return;
    }
    let zip_for_task = zip.clone();
    let version_for_task = version.clone();
    let unpacked = cx
        .background_executor()
        .spawn(async move {
            let log = log_for(&version_for_task).ok_or("no log")?;
            unpack(&log, &version_for_task, &zip_for_task).inspect_err(|err| log.fail("unpack", err))
        })
        .await;
    let Ok(unpacked) = unpacked else {
        // Counts as an attempt: a release that cannot be unpacked or checked must not be offered at every start.
        count_attempt(&version);
        show_failed(cx, ManualKind::Other, &version).await;
        return;
    };
    let version_for_start = version.clone();
    let started = cx.update(|cx| {
        let log = log_for(&version_for_start)?;
        match start_updater(&log, &version_for_start, &unpacked, artifact.as_ref()) {
            Ok(()) => {
                // The updater waits for this process to end.
                cx.quit();
                Some(())
            }
            Err(err) => {
                log.fail("start-updater", &err);
                None
            }
        }
    });
    if started.is_none() {
        show_failed(cx, ManualKind::Other, &version).await;
    }
}

/// Start the helper from the current AppImage, never from the candidate.
#[cfg(target_os = "linux")]
fn start_updater(log: &Log, version: &str, unpacked: &Unpacked, artifact: Option<&ibis_office_updater::signed_manifest::Artifact>) -> Result<(), String> {
    let artifact = artifact.ok_or("missing verified artifact metadata")?;
    let old = installed_copy()?;
    let workdir = paths::update_dir(version).ok_or("no update folder")?;
    let appdir = std::env::var_os("APPDIR").ok_or("APPDIR is not set")?;
    let helper = PathBuf::from(appdir).join("usr/bin/ibisOfficeUpdater");
    if !std::fs::symlink_metadata(&helper).map_err(|e| format!("{}: {e}", helper.display()))?.file_type().is_file() { return Err("updater is not a regular file".into()); }
    count_attempt(version);
    log.start("start-updater", &format!("{} for {} -> {}", helper.display(), unpacked.new.display(), old.display()));
    let mut updater = command(&helper.to_string_lossy());
    updater.args(["--pid", &std::process::id().to_string(), "--version", version, "--old"])
        .arg(&old).arg("--new").arg(&unpacked.new).arg("--log").arg(log.path())
        .arg("--workdir").arg(workdir).args(["--size", &artifact.size.to_string(), "--sha256", &artifact.sha256])
        .current_dir(std::env::temp_dir()).stdout(Stdio::null()).stderr(Stdio::null());
    updater.spawn().map_err(|e| format!("{}: {e}", helper.display()))?;
    log.ok("start-updater", "started; ibisOffice quits now");
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn start_updater(log: &Log, version: &str, unpacked: &Unpacked, _artifact: Option<&ibis_office_updater::signed_manifest::Artifact>) -> Result<(), String> {
    let old = installed_copy()?;
    let workdir = paths::update_dir(version).ok_or("no update folder")?;
    count_attempt(version);
    log.start("start-updater", &format!("{} for {} -> {}", unpacked.updater.display(), unpacked.new.display(), old.display()));
    let mut updater = command(&unpacked.updater.to_string_lossy());
    updater
        .args(["--pid", &std::process::id().to_string(), "--version", version, "--old"])
        .arg(&old)
        .arg("--new")
        .arg(&unpacked.new)
        .arg("--log")
        .arg(log.path())
        .arg("--workdir")
        .arg(&workdir)
        // Not inside the folder being replaced (Windows cannot rename a folder a process is in) or the one being removed.
        .current_dir(std::env::temp_dir()) // temp-ok: only the folder the child starts in, nothing is made there
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if !crate::external::may_launch(|| format!("the updater {}", unpacked.updater.display())) {
        return Ok(());
    }
    updater.spawn().map_err(|e| format!("{}: {e}", unpacked.updater.display()))?;
    log.ok("start-updater", "started; ibisOffice quits now");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn hex_requires_exact_length_and_valid_digits() {
        assert_eq!(decode_hex::<2>("00ff"), Some([0, 255]));
        assert!(decode_hex::<2>("0f").is_none());
        assert!(decode_hex::<2>("xxff").is_none());
        assert!(decode_hex::<2>("éff").is_none());
    }

    #[test]
    fn updates_require_a_supported_artifact_target() {
        assert_eq!(signed_artifact_target("windows", "x86_64"), Some("windows-x64"));
        assert_eq!(signed_artifact_target("windows", "aarch64"), None);
        assert_eq!(signed_artifact_target("macos", "aarch64"), Some("macos-arm64"));
        assert_eq!(signed_artifact_target("macos", "x86_64"), Some("macos-x64"));
        assert_eq!(signed_artifact_target("linux", "x86_64"), Some("linux-x64-appimage"));
        assert_eq!(signed_artifact_target("linux", "aarch64"), Some("linux-arm64-appimage"));
    }

    #[test]
    fn unusable_copy_classification_and_settings_toggle() {
        let _env_lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev_check = settings::get(CHECK_KEY);
        let prev_attempt = settings::get(ATTEMPT_KEY);

        settings::set(CHECK_KEY, "0");
        assert!(!check_enabled());
        settings::set(CHECK_KEY, "1");
        assert!(check_enabled());

        settings::set(ATTEMPT_KEY, "");
        assert_eq!(attempts("99.0.10"), 0);
        count_attempt("99.0.10");
        assert_eq!(attempts("99.0.10"), 1);
        count_attempt("99.0.10");
        assert_eq!(attempts("99.0.10"), MAX_ATTEMPTS);

        assert!(matches!(unusable_copy("99.0.10", "running from macOS's App Translocation"), Found::Manual { kind: ManualKind::Translocated, .. }));
        assert!(matches!(unusable_copy("99.0.10", "a Flatpak (it is updated ...)"), Found::Manual { kind: ManualKind::Flatpak, .. }));
        assert!(matches!(unusable_copy("99.0.10", "a build run from the source tree"), Found::Manual { kind: ManualKind::Source, .. }));
        assert!(matches!(unusable_copy("99.0.10", "C:\\Program Files\\ibisOffice is not writable"), Found::Manual { kind: ManualKind::NotWritable, .. }));

        settings::set(CHECK_KEY, prev_check.as_deref().unwrap_or("1"));
        settings::set(ATTEMPT_KEY, prev_attempt.as_deref().unwrap_or(""));
    }

    // ---- K0292: dedicated wording when install folder is not writable ---

    struct LangGuard(i18n::Language);
    impl Drop for LangGuard {
        fn drop(&mut self) {
            i18n::show(self.0);
        }
    }

    #[test]
    fn k0292_t01_unwritable_reasons_classify_as_not_writable() {
        for reason in [
            "C:\\Program Files is not writable (a folder cannot be made in it): Access is denied.",
            "C:\\Program Files\\ibisOffice is not writable: Access is denied.",
            "/Applications is not writable: Permission denied (os error 13)",
        ] {
            let found = unusable_copy("99.0.0", reason);
            assert!(
                matches!(found, Found::Manual { ref version, kind: ManualKind::NotWritable } if version == "99.0.0"),
                "{reason}: expected NotWritable, got {found:?}"
            );
        }
    }

    #[test]
    fn k0292_t03_ja_alert_uses_dedicated_not_writable_wording() {
        let _env_lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _lang = LangGuard(i18n::language());
        i18n::show(i18n::Language::Japanese);

        let (title, detail, command) = alert_words_for_test(ManualKind::NotWritable, "9.9.9");
        assert!(command.is_none());
        assert_eq!(title, i18n::text("fix.update.failed").as_ref());
        assert!(detail.contains("書き込み権限がありません。管理者に依頼してください。"), "detail: {detail}"); // i18n-ok: K0292 Japanese requirement check
        assert!(!detail.contains("ダウンロードのページから入れ直してください"), "must not use generic failed wording: {detail}"); // i18n-ok: K0292 negative check
        let log_prefix = i18n::format("fix.update.log-path", &[("log", &"")]);
        assert!(detail.contains(log_prefix.trim()), "log path line missing: {detail}");
    }

    #[test]
    fn k0292_t04_all_20_languages_have_not_writable_text() {
        let _env_lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _lang = LangGuard(i18n::language());

        i18n::show(i18n::Language::English);
        let en_text = i18n::text("fix.update.not-writable.detail").to_string();
        assert!(!en_text.trim().is_empty());

        assert_eq!(i18n::Language::ALL.len(), 20, "expected 20 languages");
        for lang in i18n::Language::ALL {
            i18n::show(lang);
            let dedicated = i18n::text("fix.update.not-writable.detail").to_string();
            let generic = i18n::format("fix.update.failed.detail", &[("url", &RELEASES_URL)]);
            assert!(!dedicated.trim().is_empty(), "{}: empty", lang.code());
            assert_ne!(dedicated, generic, "{}: must differ from generic detail", lang.code());
            if lang != i18n::Language::Japanese {
                assert!(
                    !dedicated.chars().any(|c| ('\u{3040}'..='\u{30FF}').contains(&c)),
                    "{}: unexpected Japanese kana in {dedicated:?}",
                    lang.code()
                );
            }
            if lang != i18n::Language::English {
                assert_ne!(dedicated, en_text, "{}: untranslated English fallback", lang.code());
            }
        }
    }

    #[test]
    fn k0292_t09_not_writable_detail_has_no_github_url() {
        let _env_lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _lang = LangGuard(i18n::language());
        for lang in i18n::Language::ALL {
            i18n::show(lang);
            let (_, detail, _) = alert_words_for_test(ManualKind::NotWritable, "9.9.9");
            assert!(!detail.to_ascii_lowercase().contains("github"), "{}: unexpected github reference in {detail:?}", lang.code());
        }
    }

    #[test]
    fn k0292_t10_edge_reason_strings() {
        for other_reason in [
            "",
            "unknown error",
            "C:\\writable\\app failed to start",
        ] {
            assert!(
                matches!(unusable_copy("99.0.0", other_reason), Found::Manual { kind: ManualKind::Other, .. }),
                "{other_reason:?} must remain Other"
            );
        }
        assert!(
            matches!(
                unusable_copy("99.0.0", "C:\\Program Files (x86)\\アプリ テスト is not writable: Access is denied"), // i18n-ok: test path
                Found::Manual { kind: ManualKind::NotWritable, .. }
            ),
            "non-ASCII + spaces path must classify as NotWritable"
        );
    }
}
