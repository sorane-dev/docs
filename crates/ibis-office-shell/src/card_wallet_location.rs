// SPDX-License-Identifier: AGPL-3.0-only

use std::ffi::{CStr, CString, OsStr, c_char, c_void};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use futures::channel::oneshot;

const WALLET_FOLDER_KEY: &str = "card-evidence.wallet-folder";

pub(crate) fn configured_folder() -> Option<PathBuf> {
    crate::settings::get(WALLET_FOLDER_KEY)
        .and_then(|value| serde_json::from_str::<PathBuf>(&value).ok())
        .filter(|path| path.is_absolute())
}

pub(crate) fn set_folder(folder: &Path) -> Result<(), String> {
    let value = serde_json::to_string(folder)
        .map_err(|_| crate::i18n::text("card-scan.wallet-folder-encoding").to_string())?;
    crate::settings::set(WALLET_FOLDER_KEY, &value);
    Ok(())
}

pub(crate) fn reset_folder() {
    crate::settings::remove(WALLET_FOLDER_KEY);
}

pub(crate) struct SelectedFolder {
    path: PathBuf,
    grant: Option<std::ptr::NonNull<c_void>>,
}

impl SelectedFolder {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for SelectedFolder {
    fn drop(&mut self) {
        // The picker returned an owned NSURL. Release its sandbox access and ownership together.
        if let Some(grant) = self.grant {
            unsafe { docs_card_release_folder(grant.as_ptr()) };
        }
    }
}

type Selection = Result<Option<SelectedFolder>, String>;
type SelectionSender = oneshot::Sender<Selection>;

unsafe extern "C" {
    fn docs_card_choose_folder(
        initial: *const c_char,
        prompt: *const c_char,
        context: *mut c_void,
        complete: unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_void, *const c_char),
    );
    fn docs_card_release_folder(grant: *mut c_void);
}

unsafe extern "C" fn completed(
    context: *mut c_void,
    path: *const c_char,
    grant: *mut c_void,
    error: *const c_char,
) {
    let sender = unsafe { Box::from_raw(context.cast::<SelectionSender>()) };
    let result = if !error.is_null() {
        Err(unsafe { CStr::from_ptr(error) }
            .to_string_lossy()
            .into_owned())
    } else if let Some(grant) = std::ptr::NonNull::new(grant) {
        let bytes = unsafe { CStr::from_ptr(path) }.to_bytes();
        Ok(Some(SelectedFolder {
            path: PathBuf::from(OsStr::from_bytes(bytes)),
            grant: Some(grant),
        }))
    } else {
        Ok(None)
    };
    let _ = sender.send(result);
}

/// The selected folder carries a fresh grant from the native picker. The
/// remembered path only sets its starting location.
pub(crate) fn pick_folder(initial: Option<&Path>, label: &str) -> oneshot::Receiver<Selection> {
    let (sender, receiver) = oneshot::channel();
    #[cfg(feature = "scenarios")]
    if let Some(folder) = crate::scenario::native_card_evidence::take_wallet_folder() {
        let _ = sender.send(Ok(folder.map(|path| SelectedFolder { path, grant: None })));
        return receiver;
    }
    let initial = initial.and_then(|path| CString::new(path.as_os_str().as_bytes()).ok());
    let Ok(label) = CString::new(label) else {
        let _ = sender.send(Err("Invalid folder picker label".into()));
        return receiver;
    };
    unsafe {
        docs_card_choose_folder(
            initial
                .as_ref()
                .map_or(std::ptr::null(), |path| path.as_ptr()),
            label.as_ptr(),
            Box::into_raw(Box::new(sender)).cast(),
            completed,
        );
    }
    receiver
}
