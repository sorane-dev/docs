// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Shared modal dialog implementation for optional ML model downloads (NDLOCR-Lite and Whisper-tiny).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_family = "wasm"))]
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::time::Duration;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
#[cfg(target_family = "wasm")]
use ibis_ml_models::LicenseSpec;
use ibis_ml_models::{
    ASR_LICENSE_NAME, ASR_LICENSE_URL, ASR_MODELS, DINOV3_LICENSE_URL, ModelSpec, OCR_LICENSE_NAME,
    OCR_LICENSE_URL, OCR_MODELS,
};
#[cfg(target_family = "wasm")]
use ibis_ml_models::{ASR_LICENSES, OCR_LICENSES};

use super::asr_setup;
use super::chrome;
use super::editor::BaseEditor;
use super::font_setup::{self, DownloadError};
use super::i18n::text;
use super::ocr_setup;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SetupTarget {
    Ocr,
    Asr,
}

impl SetupTarget {
    const fn memory_key(self) -> &'static str {
        match self {
            Self::Ocr => "ocr-setup.dialog",
            Self::Asr => "asr-setup.dialog",
        }
    }

    const fn id_prefix(self) -> &'static str {
        match self {
            Self::Ocr => "ocr-setup",
            Self::Asr => "asr-setup",
        }
    }

    const fn i18n_prefix(self) -> &'static str {
        match self {
            Self::Ocr => "shell.ocr-setup",
            Self::Asr => "shell.asr-setup",
        }
    }

    fn key(self, suffix: &str) -> String {
        format!("{}.{suffix}", self.i18n_prefix())
    }

    fn id(self, suffix: &str) -> String {
        format!("{}-{suffix}", self.id_prefix())
    }

    const fn models(self) -> &'static [ModelSpec] {
        match self {
            Self::Ocr => &OCR_MODELS,
            Self::Asr => &ASR_MODELS,
        }
    }

    const fn license_name(self) -> &'static str {
        match self {
            Self::Ocr => OCR_LICENSE_NAME,
            Self::Asr => ASR_LICENSE_NAME,
        }
    }

    const fn license_links(self) -> &'static [(&'static str, &'static str, &'static str)] {
        match self {
            Self::Ocr => &[
                ("ocr-license-ndl", "NDLOCR-Lite (CC BY 4.0)", OCR_LICENSE_URL),
                ("ocr-license-dinov3", "DINOv3 License", DINOV3_LICENSE_URL),
            ],
            Self::Asr => &[("asr-license-whisper", "OpenAI Whisper (MIT)", ASR_LICENSE_URL)],
        }
    }

    #[cfg(target_family = "wasm")]
    const fn raw_licenses(self) -> &'static [LicenseSpec] {
        match self {
            Self::Ocr => &OCR_LICENSES,
            Self::Asr => &ASR_LICENSES,
        }
    }

    #[cfg(target_family = "wasm")]
    const fn upload_accept(self) -> &'static str {
        match self {
            Self::Ocr => ".onnx",
            Self::Asr => ".onnx,.json",
        }
    }

    #[cfg(target_family = "wasm")]
    const fn upload_label(self, is_ja: bool) -> &'static str {
        match (self, is_ja) {
            (Self::Ocr, true) => "ローカル ONNX を追加…",
            (Self::Ocr, false) => "Add Local ONNX…",
            (Self::Asr, true) => "ローカルモデルを追加…",
            (Self::Asr, false) => "Add Local Models…",
        }
    }

    fn missing_models(self) -> Vec<&'static ModelSpec> {
        match self {
            Self::Ocr => ocr_setup::missing_models(),
            Self::Asr => asr_setup::missing_models(),
        }
    }

    fn total_model_bytes(self) -> u64 {
        match self {
            Self::Ocr => ocr_setup::total_model_bytes(),
            Self::Asr => asr_setup::total_model_bytes(),
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn download_missing(
        self,
        current_index: &std::sync::atomic::AtomicUsize,
        progress_bytes: &std::sync::atomic::AtomicU64,
        cancel: &AtomicBool,
    ) -> Result<(), DownloadError> {
        match self {
            Self::Ocr => ocr_setup::download_missing(current_index, progress_bytes, cancel),
            Self::Asr => asr_setup::download_missing(current_index, progress_bytes, cancel),
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn remove_models(self) -> Result<(), String> {
        match self {
            Self::Ocr => ocr_setup::remove_models(),
            Self::Asr => asr_setup::remove_models(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Downloading {
        index: usize,
        count: usize,
        name: String,
        total: u64,
    },
    Done,
}

struct ModelSetupState {
    phase: Phase,
    message: Option<SharedString>,
    received: u64,
    sidebar: bool,
    cancel: Arc<AtomicBool>,
}

type Shared = Rc<RefCell<ModelSetupState>>;

impl BaseEditor {
    pub(crate) fn model_setup_is_open(&self, target: SetupTarget) -> bool {
        self.model_setup_state(target).is_some()
    }

    fn model_setup_state(&self, target: SetupTarget) -> Option<Shared> {
        self.document_memory
            .get::<Option<Shared>>(target.memory_key())
            .flatten()
    }

    pub(crate) fn open_model_setup(
        &mut self,
        target: SetupTarget,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.model_setup_state(target).is_some() {
            return;
        }
        let state = ModelSetupState {
            phase: Phase::Idle,
            message: None,
            received: 0,
            sidebar: self.sidebar_open,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        self.document_memory
            .set(target.memory_key(), Some(Rc::new(RefCell::new(state))));
        self.sidebar_open = true;
        self.dialog = Default::default();
        #[cfg(target_family = "wasm")]
        {
            cx.spawn(async move |this, cx| {
                match target {
                    SetupTarget::Ocr => {
                        let installed = crate::web::ocr_models_installed().await;
                        ocr_setup::set_web_installed_models(installed);
                    }
                    SetupTarget::Asr => {
                        let installed = crate::web::asr_models_installed().await;
                        asr_setup::set_web_installed_models(installed);
                    }
                }
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        cx.notify();
    }

    pub(crate) fn close_model_setup(
        &mut self,
        target: SetupTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.model_setup_state(target) {
            self.sidebar_open = state.borrow().sidebar;
        }
        self.model_setup_discard(target);
        self.dialog = Default::default();
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn model_setup_discard(&mut self, target: SetupTarget) {
        if let Some(state) = self.model_setup_state(target) {
            state.borrow().cancel.store(true, Ordering::SeqCst);
        }
        #[cfg(target_family = "wasm")]
        match target {
            SetupTarget::Ocr => crate::web::ocr_download_cancel(),
            SetupTarget::Asr => crate::web::asr_download_cancel(),
        }
        self.document_memory.set(target.memory_key(), None::<Shared>);
    }

    fn model_setup_cancel(&mut self, target: SetupTarget, cx: &mut Context<Self>) {
        if let Some(state) = self.model_setup_state(target) {
            state.borrow().cancel.store(true, Ordering::SeqCst);
        }
        #[cfg(target_family = "wasm")]
        match target {
            SetupTarget::Ocr => crate::web::ocr_download_cancel(),
            SetupTarget::Asr => crate::web::asr_download_cancel(),
        }
        cx.notify();
    }

    #[cfg(not(target_family = "wasm"))]
    fn model_setup_remove(&mut self, target: SetupTarget, cx: &mut Context<Self>) {
        let Some(state) = self.model_setup_state(target) else {
            return;
        };
        let mut s = state.borrow_mut();
        s.phase = Phase::Idle;
        match target.remove_models() {
            Ok(()) => {
                s.message = Some(text(&target.key("removed")));
            }
            Err(err) => {
                s.message = Some(SharedString::from(crate::i18n::format(
                    &target.key("failed"),
                    &[("error", &err)],
                )));
            }
        }
        cx.notify();
    }

    #[cfg(target_family = "wasm")]
    fn model_setup_remove(&mut self, target: SetupTarget, cx: &mut Context<Self>) {
        if self.model_setup_state(target).is_none() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let res = match target {
                SetupTarget::Ocr => {
                    let res = crate::web::ocr_models_remove().await;
                    if res.is_ok() {
                        ocr_setup::set_web_installed_models(std::iter::empty());
                    }
                    res
                }
                SetupTarget::Asr => {
                    let res = crate::web::asr_models_remove().await;
                    if res.is_ok() {
                        asr_setup::set_web_installed_models(std::iter::empty());
                    }
                    res
                }
            };
            let _ = this.update(cx, |editor, cx| {
                if let Some(state) = editor.model_setup_state(target) {
                    let mut s = state.borrow_mut();
                    s.phase = Phase::Idle;
                    match res {
                        Ok(()) => {
                            s.message = Some(text(&target.key("removed")));
                        }
                        Err(err) => {
                            s.message = Some(SharedString::from(crate::i18n::format(
                                &target.key("failed"),
                                &[("error", &err)],
                            )));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(target_family = "wasm")]
    fn model_setup_upload_local(
        &mut self,
        target: SetupTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pick = crate::web::pick_files(target.upload_accept());
        cx.spawn_in(window, async move |this, cx| {
            let Ok(picked) = pick.await else { return };
            if picked.is_empty() {
                return;
            }
            let mut imported_count = 0usize;
            let mut last_err: Option<String> = None;
            for (raw_name, bytes) in picked {
                let res = match target {
                    SetupTarget::Ocr => crate::web::ocr_model_import(&raw_name, &bytes).await,
                    SetupTarget::Asr => crate::web::asr_model_import(&raw_name, &bytes).await,
                };
                match res {
                    Ok(canonical) => {
                        match target {
                            SetupTarget::Ocr => ocr_setup::add_web_installed_model(canonical),
                            SetupTarget::Asr => asr_setup::add_web_installed_model(canonical),
                        }
                        imported_count += 1;
                    }
                    Err(err) => {
                        last_err = Some(err);
                    }
                }
            }
            let _ = this.update_in(cx, |editor, _, cx| {
                if let Some(state) = editor.model_setup_state(target) {
                    let mut s = state.borrow_mut();
                    if let Some(err) = last_err {
                        s.message = Some(SharedString::from(crate::i18n::format(
                            &target.key("failed"),
                            &[("error", &err)],
                        )));
                    } else if imported_count > 0 {
                        if target.missing_models().is_empty() {
                            s.phase = Phase::Done;
                        }
                        s.message = Some(text(&target.key("done")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(not(target_family = "wasm"))]
    fn model_setup_install(&mut self, target: SetupTarget, cx: &mut Context<Self>) {
        let Some(state) = self.model_setup_state(target) else {
            return;
        };
        let missing = target.missing_models();
        if missing.is_empty() {
            state.borrow_mut().phase = Phase::Done;
            state.borrow_mut().message = Some(text(&target.key("done")));
            cx.notify();
            return;
        }

        let cancel = {
            let mut s = state.borrow_mut();
            s.cancel.store(false, Ordering::SeqCst);
            s.message = None;
            s.received = 0;
            s.phase = Phase::Downloading {
                index: 1,
                count: missing.len(),
                name: missing[0].filename.to_string(),
                total: missing[0].approx_size_bytes,
            };
            s.cancel.clone()
        };
        cx.notify();

        let total_count = missing.len();
        let names: Vec<(&'static str, u64)> =
            missing.iter().map(|m| (m.filename, m.approx_size_bytes)).collect();

        cx.spawn(async move |this, cx| {
            let current_index = Arc::new(AtomicUsize::new(1));
            let progress_bytes = Arc::new(AtomicU64::new(0));
            let (sender, receiver) = std::sync::mpsc::channel();
            {
                let (idx, prog, cancel) =
                    (current_index.clone(), progress_bytes.clone(), cancel.clone());
                std::thread::spawn(move || {
                    sender
                        .send(target.download_missing(&idx, &prog, &cancel))
                        .ok();
                });
            }

            let result = loop {
                cx.background_executor().timer(Duration::from_millis(120)).await;
                let idx = current_index.load(Ordering::SeqCst).clamp(1, total_count);
                let received = progress_bytes.load(Ordering::SeqCst);
                let (name, total) = names[idx - 1];
                let alive = this.update(cx, |this, cx| {
                    if let Some(state) = this.model_setup_state(target) {
                        let mut s = state.borrow_mut();
                        s.received = received;
                        s.phase = Phase::Downloading {
                            index: idx,
                            count: total_count,
                            name: name.to_string(),
                            total,
                        };
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    cancel.store(true, Ordering::SeqCst);
                }
                match receiver.try_recv() {
                    Ok(res) => break res,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        break Err(DownloadError::Failed("the download thread ended".into()));
                    }
                }
            };

            this.update(cx, |this, cx| {
                if let Some(state) = this.model_setup_state(target) {
                    let mut s = state.borrow_mut();
                    match result {
                        Ok(()) => {
                            s.phase = Phase::Done;
                            s.message = Some(text(&target.key("done")));
                        }
                        Err(DownloadError::Cancelled) => {
                            s.phase = Phase::Idle;
                            s.message = Some(text(&target.key("cancelled")));
                        }
                        Err(DownloadError::Failed(err)) => {
                            s.phase = Phase::Idle;
                            s.message = Some(SharedString::from(crate::i18n::format(
                                &target.key("failed"),
                                &[("error", &err)],
                            )));
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    #[cfg(target_family = "wasm")]
    fn model_setup_install(&mut self, target: SetupTarget, cx: &mut Context<Self>) {
        let Some(state) = self.model_setup_state(target) else {
            return;
        };
        let missing = target.missing_models();
        if missing.is_empty() {
            state.borrow_mut().phase = Phase::Done;
            state.borrow_mut().message = Some(text(&target.key("done")));
            cx.notify();
            return;
        }

        let cancel = {
            let mut s = state.borrow_mut();
            s.cancel.store(false, Ordering::SeqCst);
            s.message = None;
            s.received = 0;
            s.phase = Phase::Downloading {
                index: 1,
                count: missing.len(),
                name: missing[0].filename.to_string(),
                total: missing[0].approx_size_bytes,
            };
            s.cancel.clone()
        };
        cx.notify();

        let required_bytes: u64 = missing.iter().map(|m| m.approx_size_bytes).sum();
        let specs: Vec<&'static ModelSpec> = missing;
        let total_count = specs.len();

        let cancel_for_poll = cancel.clone();
        let active_flag = Arc::new(AtomicBool::new(true));
        let active_for_poll = active_flag.clone();
        cx.spawn(async move |this, cx| {
            while active_for_poll.load(Ordering::SeqCst) && !cancel_for_poll.load(Ordering::SeqCst) {
                cx.background_executor().timer(Duration::from_millis(120)).await;
                if !active_for_poll.load(Ordering::SeqCst) {
                    break;
                }
                let received = match target {
                    SetupTarget::Ocr => crate::web::ocr_download_progress(),
                    SetupTarget::Asr => crate::web::asr_download_progress(),
                };
                if this
                    .update(cx, |editor, cx| {
                        if let Some(state) = editor.model_setup_state(target) {
                            state.borrow_mut().received = received;
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    cancel_for_poll.store(true, Ordering::SeqCst);
                    match target {
                        SetupTarget::Ocr => crate::web::ocr_download_cancel(),
                        SetupTarget::Asr => crate::web::asr_download_cancel(),
                    }
                    break;
                }
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            let outcome: Result<(), DownloadError> = async {
                match target {
                    SetupTarget::Ocr => crate::web::ocr_check_quota(required_bytes).await,
                    SetupTarget::Asr => crate::web::asr_check_quota(required_bytes).await,
                }
                .map_err(DownloadError::Failed)?;

                // Cache upstream license notices alongside weights (best-effort, abort on cancel).
                for lic in target.raw_licenses() {
                    if cancel.load(Ordering::SeqCst) {
                        return Err(DownloadError::Cancelled);
                    }
                    let _ = match target {
                        SetupTarget::Ocr => crate::web::ocr_model_download(lic.filename, "", 16_384).await,
                        SetupTarget::Asr => crate::web::asr_model_download(lic.filename, "", 16_384).await,
                    };
                }

                for (i, spec) in specs.iter().enumerate() {
                    if cancel.load(Ordering::SeqCst) {
                        return Err(DownloadError::Cancelled);
                    }
                    let _ = this.update(cx, |editor, cx| {
                        if let Some(state) = editor.model_setup_state(target) {
                            let mut s = state.borrow_mut();
                            s.received = 0;
                            s.phase = Phase::Downloading {
                                index: i + 1,
                                count: total_count,
                                name: spec.filename.to_string(),
                                total: spec.approx_size_bytes,
                            };
                        }
                        cx.notify();
                    });

                    let dl = match target {
                        SetupTarget::Ocr => {
                            crate::web::ocr_model_download(
                                spec.filename,
                                spec.sha256,
                                spec.approx_size_bytes,
                            )
                            .await
                        }
                        SetupTarget::Asr => {
                            crate::web::asr_model_download(
                                spec.filename,
                                spec.sha256,
                                spec.approx_size_bytes,
                            )
                            .await
                        }
                    };
                    match dl {
                        Ok(_) => match target {
                            SetupTarget::Ocr => {
                                ocr_setup::add_web_installed_model(spec.filename.to_string())
                            }
                            SetupTarget::Asr => {
                                asr_setup::add_web_installed_model(spec.filename.to_string())
                            }
                        },
                        Err(err) => {
                            if cancel.load(Ordering::SeqCst)
                                || err.to_ascii_lowercase().contains("cancel")
                                || err.to_ascii_lowercase().contains("abort")
                            {
                                return Err(DownloadError::Cancelled);
                            }
                            return Err(DownloadError::Failed(err));
                        }
                    }
                }
                Ok(())
            }
            .await;

            active_flag.store(false, Ordering::SeqCst);
            let _ = this.update(cx, |editor, cx| {
                if let Some(state) = editor.model_setup_state(target) {
                    let mut s = state.borrow_mut();
                    match outcome {
                        Ok(()) => {
                            s.phase = Phase::Done;
                            s.message = Some(text(&target.key("done")));
                        }
                        Err(DownloadError::Cancelled) => {
                            s.phase = Phase::Idle;
                            s.message = Some(text(&target.key("cancelled")));
                        }
                        Err(DownloadError::Failed(err)) => {
                            s.phase = Phase::Idle;
                            s.message = Some(SharedString::from(crate::i18n::format(
                                &target.key("failed"),
                                &[("error", &err)],
                            )));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn model_setup_dialog(
        &self,
        target: SetupTarget,
        cx: &mut Context<Self>,
    ) -> Option<chrome::SidebarPanel> {
        let state = self.model_setup_state(target)?;
        let (phase, message, received) = {
            let s = state.borrow();
            (s.phase.clone(), s.message.clone(), s.received)
        };

        let is_ja = crate::i18n::language() == ibis_office_base::i18n::Language::Japanese;
        let missing = target.missing_models();
        let all_installed = missing.is_empty();
        let missing_names: std::collections::HashSet<&'static str> =
            missing.iter().map(|m| m.filename).collect();

        let total_size = font_setup::size_text(target.total_model_bytes());
        let heading = SharedString::from(crate::i18n::format(
            &target.key("heading"),
            &[("size", &total_size)],
        ));
        let license_note = SharedString::from(crate::i18n::format(
            &target.key("license"),
            &[("license", &target.license_name())],
        ));

        let mut model_rows = v_flex().gap_1().w_full();
        for spec in target.models() {
            let installed = !missing_names.contains(spec.filename);
            let desc = if is_ja {
                spec.description_ja
            } else {
                spec.description_en
            };
            let size = font_setup::size_text(spec.approx_size_bytes);
            let status_label = if installed {
                text(&target.key("installed"))
            } else {
                text(&target.key("not-installed"))
            };
            model_rows = model_rows.child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .px_2()
                    .py_1()
                    .rounded(px(4.))
                    .bg(rgb(0xf1f3f4))
                    .child(
                        v_flex()
                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(desc))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(chrome::text_secondary())
                                    .child(format!("{} ({size})", spec.filename)),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(if installed {
                                rgb(0x1a73e8).into()
                            } else {
                                chrome::text_secondary()
                            })
                            .child(status_label),
                    ),
            );
        }

        let mut license_links = h_flex().gap_3();
        for &(id, label, url) in target.license_links() {
            license_links = license_links.child(
                div()
                    .id(id)
                    .text_xs()
                    .text_color(rgb(0x1a73e8))
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(move |_, _, _, cx| crate::external::open_url(url, cx))),
            );
        }

        let status = match &phase {
            Phase::Downloading {
                index,
                count,
                name,
                total,
            } => {
                let received = font_setup::size_text(received.max(1));
                let total = font_setup::size_text(*total);
                Some(SharedString::from(crate::i18n::format(
                    &target.key("progress"),
                    &[
                        ("name", name),
                        ("index", index),
                        ("count", count),
                        ("received", &received),
                        ("total", &total),
                    ],
                )))
            }
            _ => message,
        };

        let body = v_flex()
            .gap_2()
            .w_full()
            .child(
                div()
                    .id(SharedString::from(target.id("heading")))
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(heading),
            )
            .child(model_rows)
            .child(div().text_xs().text_color(chrome::text_secondary()).child(license_note))
            .child(license_links)
            .children(status.map(|m| {
                div()
                    .id(SharedString::from(target.id("status")))
                    .text_sm()
                    .child(m)
            }));

        let any_installed = missing.len() < target.models().len();
        let mut actions = chrome::action_bar();
        #[cfg(target_family = "wasm")]
        if matches!(phase, Phase::Idle | Phase::Done) {
            let upload_label = target.upload_label(is_ja);
            actions = actions.action(
                chrome::ActionDefinition::new(
                    SharedString::from(target.id("upload")),
                    upload_label,
                    chrome::ActionButtonKind::Normal,
                )
                .on_click(cx.listener(move |e, _, w, cx| e.model_setup_upload_local(target, w, cx))),
            );
        }
        match phase {
            Phase::Downloading { .. } => {
                actions = actions.action(
                    chrome::ActionDefinition::new(
                        SharedString::from(target.id("cancel")),
                        text(&target.key("cancel")),
                        chrome::ActionButtonKind::Normal,
                    )
                    .on_click(cx.listener(move |e, _, _, cx| e.model_setup_cancel(target, cx))),
                );
            }
            Phase::Idle if !all_installed => {
                if any_installed {
                    actions = actions.action(
                        chrome::ActionDefinition::new(
                            SharedString::from(target.id("remove")),
                            text(&target.key("remove")),
                            chrome::ActionButtonKind::Normal,
                        )
                        .on_click(cx.listener(move |e, _, _, cx| e.model_setup_remove(target, cx))),
                    );
                }
                actions = actions
                    .action(
                        chrome::ActionDefinition::new(
                            SharedString::from(target.id("install")),
                            text(&target.key("install")),
                            chrome::ActionButtonKind::Primary,
                        )
                        .on_click(cx.listener(move |e, _, _, cx| e.model_setup_install(target, cx))),
                    )
                    .action(
                        chrome::ActionDefinition::new(
                            SharedString::from(target.id("close")),
                            text("_shell.close"),
                            chrome::ActionButtonKind::Normal,
                        )
                        .on_click(cx.listener(move |e, _, w, cx| e.close_model_setup(target, w, cx))),
                    );
            }
            Phase::Idle | Phase::Done if any_installed => {
                actions = actions
                    .action(
                        chrome::ActionDefinition::new(
                            SharedString::from(target.id("remove")),
                            text(&target.key("remove")),
                            chrome::ActionButtonKind::Normal,
                        )
                        .on_click(cx.listener(move |e, _, _, cx| e.model_setup_remove(target, cx))),
                    )
                    .action(
                        chrome::ActionDefinition::new(
                            SharedString::from(target.id("close")),
                            text("_shell.close"),
                            chrome::ActionButtonKind::Primary,
                        )
                        .on_click(cx.listener(move |e, _, w, cx| e.close_model_setup(target, w, cx))),
                    );
            }
            _ => {
                actions = actions.action(
                    chrome::ActionDefinition::new(
                        SharedString::from(target.id("close")),
                        text("_shell.close"),
                        chrome::ActionButtonKind::Primary,
                    )
                    .on_click(cx.listener(move |e, _, w, cx| e.close_model_setup(target, w, cx))),
                );
            }
        }

        Some(chrome::SidebarPanel::with_footer(
            text(&target.key("title")),
            body.into_any_element(),
            actions,
        ))
    }
}
