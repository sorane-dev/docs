// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Thin facade delegating the Whisper-tiny setup modal dialog to [`super::model_setup_dialog`].

use gpui_kit::*;

use super::chrome;
use super::editor::BaseEditor;
use super::model_setup_dialog::SetupTarget;

impl BaseEditor {
    pub(crate) fn asr_setup_is_open(&self) -> bool {
        self.model_setup_is_open(SetupTarget::Asr)
    }

    /// Help > 音声認識モデルのセットアップ
    pub fn open_asr_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_model_setup(SetupTarget::Asr, window, cx);
    }

    pub(crate) fn asr_setup_discard(&mut self) {
        self.model_setup_discard(SetupTarget::Asr);
    }

    pub(crate) fn asr_setup_dialog(&self, cx: &mut Context<Self>) -> Option<chrome::SidebarPanel> {
        self.model_setup_dialog(SetupTarget::Asr, cx)
    }
}
