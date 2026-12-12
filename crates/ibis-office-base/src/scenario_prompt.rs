// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) sorane-dev
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Scenario path-prompt interception so `HeadlessAppContext` scenarios can answer
//! `cx.prompt_for_paths` dialogs without requiring `TestPlatform` on `HeadlessAppContext`.

use std::path::PathBuf;

use futures::channel::oneshot;
use gpui_kit::{App, PathPromptOptions, Result};

#[cfg(feature = "scenarios")]
mod inner {
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::Mutex;

    use futures::channel::oneshot;
    use gpui_kit::{PathPromptOptions, Result};

    type PendingPrompt = (
        PathPromptOptions,
        oneshot::Sender<Result<Option<Vec<PathBuf>>>>,
    );

    static PENDING: Mutex<VecDeque<PendingPrompt>> = Mutex::new(VecDeque::new());

    pub(super) fn push(options: PathPromptOptions) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        let (tx, rx) = oneshot::channel();
        PENDING.lock().unwrap().push_back((options, tx));
        rx
    }

    pub fn answer(
        select_paths: impl FnOnce(&PathPromptOptions) -> Option<Vec<PathBuf>>,
    ) {
        let (options, tx) = PENDING
            .lock()
            .unwrap()
            .pop_front()
            .expect("no pending scenario path prompt");
        let _ = tx.send(Ok(select_paths(&options)));
    }

    pub fn clear() {
        PENDING.lock().unwrap().clear();
    }
}

#[cfg(feature = "scenarios")]
pub use inner::{answer, clear};

#[inline]
pub fn prompt_for_paths(
    cx: &App,
    options: PathPromptOptions,
) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
    #[cfg(feature = "scenarios")]
    {
        let _ = cx;
        inner::push(options)
    }
    #[cfg(not(feature = "scenarios"))]
    {
        cx.prompt_for_paths(options)
    }
}
