// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Modal dialog for managing the local OpenPGP public key store directory
//! (GUI parity with `ibis-mcp` `--openpgp-key-store` and `app_*_openpgp_public_key` tools).

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use ibis_formats::detached_sig::OpenPgpPublicKeyInfo;

use super::chrome;
use super::editor::BaseEditor;
use super::i18n::text;

const MEMORY_KEY: &str = "openpgp-keys.dialog";
const STORE_DIR_KEY: &str = "openpgp-keys.store-dir";

#[derive(Clone)]
struct OpenPgpKeysDialogState {
    store_dir: Option<PathBuf>,
    keys: Vec<OpenPgpPublicKeyInfo>,
    message: Option<(bool, SharedString)>,
    sidebar: bool,
}

type Shared = Rc<RefCell<OpenPgpKeysDialogState>>;

impl BaseEditor {
    fn openpgp_keys_dialog_state(&self) -> Option<Shared> {
        self.document_memory
            .get::<Option<Shared>>(MEMORY_KEY)
            .flatten()
    }

    pub fn open_openpgp_keys_dialog(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.openpgp_keys_dialog_state().is_some() {
            return;
        }
        let store_dir = self
            .document_memory
            .get::<Option<PathBuf>>(STORE_DIR_KEY)
            .flatten();
        let (keys, message) = load_store_keys(store_dir.as_deref());
        let state = Rc::new(RefCell::new(OpenPgpKeysDialogState {
            store_dir,
            keys,
            message,
            sidebar: self.sidebar_open,
        }));
        self.document_memory.set(MEMORY_KEY, Some(state));
        self.sidebar_open = true;
        self.dialog = Default::default();
        cx.notify();
    }

    pub(crate) fn close_openpgp_keys_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.openpgp_keys_dialog_state() {
            self.sidebar_open = state.borrow().sidebar;
        }
        self.openpgp_keys_dialog_discard();
        self.dialog = Default::default();
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn openpgp_keys_dialog_discard(&mut self) {
        self.document_memory.set(MEMORY_KEY, None::<Shared>);
    }

    #[cfg(not(target_family = "wasm"))]
    fn openpgp_keys_choose_store(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_ja = crate::i18n::language() == ibis_office_base::i18n::Language::Japanese;
        let prompt = if is_ja {
            "OpenPGP 公開鍵ストアのフォルダを選択"
        } else {
            "Select OpenPGP Public Key Store Folder"
        };
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            filters: Vec::new(),
            multiple: false,
            prompt: Some(SharedString::from(prompt)),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(dir) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |editor, cx| {
                editor.document_memory.set(STORE_DIR_KEY, Some(dir.clone()));
                if let Some(state) = editor.openpgp_keys_dialog_state() {
                    let (keys, message) = load_store_keys(Some(&dir));
                    let mut s = state.borrow_mut();
                    s.store_dir = Some(dir);
                    s.keys = keys;
                    s.message = message;
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(not(target_family = "wasm"))]
    fn openpgp_keys_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.openpgp_keys_dialog_state() else {
            return;
        };
        let dir = state.borrow().store_dir.clone();
        let (keys, message) = load_store_keys(dir.as_deref());
        {
            let mut s = state.borrow_mut();
            s.keys = keys;
            s.message = message;
        }
        cx.notify();
    }

    #[cfg(not(target_family = "wasm"))]
    fn openpgp_keys_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.openpgp_keys_dialog_state() else {
            return;
        };
        let Some(dir) = state.borrow().store_dir.clone() else {
            let is_ja = crate::i18n::language() == ibis_office_base::i18n::Language::Japanese;
            state.borrow_mut().message = Some((
                true,
                SharedString::from(if is_ja {
                    "先に鍵ストアのフォルダを選択してください。"
                } else {
                    "Select a key store folder first."
                }),
            ));
            cx.notify();
            return;
        };
        let is_ja = crate::i18n::language() == ibis_office_base::i18n::Language::Japanese;
        let prompt = if is_ja {
            "インポートする OpenPGP 公開鍵ファイル (.asc / .pgp / .gpg) を選択"
        } else {
            "Select OpenPGP Public Key File (.asc / .pgp / .gpg)"
        };
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            filters: vec![
                gpui_kit::PathFilter {
                    label: "OpenPGP Public Key".into(),
                    extensions: vec!["asc".into(), "pgp".into(), "gpg".into()],
                },
                crate::open_filters::all_files_filter(),
            ],
            multiple: false,
            prompt: Some(SharedString::from(prompt)),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let outcome = std::fs::read(&path)
                .map_err(|e| format!("failed to read {}: {e}", path.display()))
                .and_then(|bytes| ibis_doc_service::openpgp_keys::add_key_bytes_to_dir(&dir, &bytes, None));
            let _ = this.update(cx, |editor, cx| {
                if let Some(state) = editor.openpgp_keys_dialog_state() {
                    let mut s = state.borrow_mut();
                    match outcome {
                        Ok((added, info)) => {
                            let (keys, _) = load_store_keys(Some(&dir));
                            s.keys = keys;
                            s.message = Some((
                                false,
                                SharedString::from(if is_ja {
                                    if added {
                                        format!("公開鍵を追加しました: {}", info.primary.fingerprint)
                                    } else {
                                        format!("同一の公開鍵は登録済みです: {}", info.primary.fingerprint)
                                    }
                                } else if added {
                                    format!("Added public key: {}", info.primary.fingerprint)
                                } else {
                                    format!("Public key already registered: {}", info.primary.fingerprint)
                                }),
                            ));
                        }
                        Err(err) => {
                            s.message = Some((true, SharedString::from(err)));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(not(target_family = "wasm"))]
    fn openpgp_keys_update(
        &mut self,
        fingerprint: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.openpgp_keys_dialog_state() else {
            return;
        };
        let Some(dir) = state.borrow().store_dir.clone() else {
            return;
        };
        let is_ja = crate::i18n::language() == ibis_office_base::i18n::Language::Japanese;
        let prompt = if is_ja {
            "更新・マージする OpenPGP 公開鍵ファイルを選択"
        } else {
            "Select OpenPGP Public Key File to Merge/Update"
        };
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            filters: vec![
                gpui_kit::PathFilter {
                    label: "OpenPGP Public Key".into(),
                    extensions: vec!["asc".into(), "pgp".into(), "gpg".into()],
                },
                crate::open_filters::all_files_filter(),
            ],
            multiple: false,
            prompt: Some(SharedString::from(prompt)),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let outcome = std::fs::read(&path)
                .map_err(|e| format!("failed to read {}: {e}", path.display()))
                .and_then(|bytes| {
                    ibis_doc_service::openpgp_keys::update_key_bytes_in_dir(
                        &dir,
                        &bytes,
                        Some(&fingerprint),
                    )
                });
            let _ = this.update(cx, |editor, cx| {
                if let Some(state) = editor.openpgp_keys_dialog_state() {
                    let mut s = state.borrow_mut();
                    match outcome {
                        Ok((updated, info)) => {
                            let (keys, _) = load_store_keys(Some(&dir));
                            s.keys = keys;
                            s.message = Some((
                                false,
                                SharedString::from(if is_ja {
                                    if updated {
                                        format!("公開鍵を更新・マージしました: {}", info.primary.fingerprint)
                                    } else {
                                        format!("公開鍵に変更はありませんでした: {}", info.primary.fingerprint)
                                    }
                                } else if updated {
                                    format!("Updated/merged public key: {}", info.primary.fingerprint)
                                } else {
                                    format!("No new packets for public key: {}", info.primary.fingerprint)
                                }),
                            ));
                        }
                        Err(err) => {
                            s.message = Some((true, SharedString::from(err)));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(not(target_family = "wasm"))]
    fn openpgp_keys_export(
        &mut self,
        fingerprint: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.openpgp_keys_dialog_state() else {
            return;
        };
        let Some(dir) = state.borrow().store_dir.clone() else {
            return;
        };
        let (_, armored) =
            match ibis_doc_service::openpgp_keys::export_key_from_dir(&dir, &fingerprint) {
                Ok(s) => s,
                Err(err) => {
                    state.borrow_mut().message = Some((true, SharedString::from(err)));
                    cx.notify();
                    return;
                }
            };
        let suggested = format!("{fingerprint}.asc");
        let prompt = cx.prompt_for_new_path(&dir, Some(&suggested));
        let is_ja = crate::i18n::language() == ibis_office_base::i18n::Language::Japanese;
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(dest))) = prompt.await else {
                return;
            };
            let outcome = std::fs::write(&dest, armored.as_bytes())
                .map_err(|e| format!("failed to write {}: {e}", dest.display()));
            let _ = this.update(cx, |editor, cx| {
                if let Some(state) = editor.openpgp_keys_dialog_state() {
                    let mut s = state.borrow_mut();
                    match outcome {
                        Ok(()) => {
                            s.message = Some((
                                false,
                                SharedString::from(if is_ja {
                                    format!("公開鍵をエクスポートしました: {}", dest.display())
                                } else {
                                    format!("Exported public key: {}", dest.display())
                                }),
                            ));
                        }
                        Err(err) => {
                            s.message = Some((true, SharedString::from(err)));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(not(target_family = "wasm"))]
    fn openpgp_keys_remove(&mut self, fingerprint: String, cx: &mut Context<Self>) {
        let Some(state) = self.openpgp_keys_dialog_state() else {
            return;
        };
        let Some(dir) = state.borrow().store_dir.clone() else {
            return;
        };
        let is_ja = crate::i18n::language() == ibis_office_base::i18n::Language::Japanese;
        match ibis_doc_service::openpgp_keys::remove_key_from_dir(&dir, &fingerprint) {
            Ok(_fp) => {
                let (keys, _) = load_store_keys(Some(&dir));
                let mut s = state.borrow_mut();
                s.keys = keys;
                s.message = Some((
                    false,
                    SharedString::from(if is_ja {
                        format!("公開鍵を削除しました: {fingerprint}")
                    } else {
                        format!("Removed public key: {fingerprint}")
                    }),
                ));
            }
            Err(err) => {
                state.borrow_mut().message = Some((true, SharedString::from(err)));
            }
        }
        cx.notify();
    }

    pub(crate) fn openpgp_keys_dialog(&self, cx: &mut Context<Self>) -> Option<chrome::SidebarPanel> {
        let state = self.openpgp_keys_dialog_state()?;
        let (store_dir, keys, message) = {
            let s = state.borrow();
            (s.store_dir.clone(), s.keys.clone(), s.message.clone())
        };
        let is_ja = crate::i18n::language() == ibis_office_base::i18n::Language::Japanese;

        let title = if is_ja {
            "OpenPGP 公開鍵ストア管理"
        } else {
            "OpenPGP Public Key Store"
        };
        let intro = if is_ja {
            "署名検証・配布パッケージの参照先となる OpenPGP 公開鍵ストア（<fingerprint>.pgp）を追加・更新/マージ・エクスポート・削除できます。"
        } else {
            "Manage the OpenPGP public key store (<fingerprint>.pgp) used for signature verification and distribution: add, update/merge, export (.asc), or remove keys."
        };

        let mut body = v_flex()
            .gap_3()
            .w(px(540.))
            .child(
                div()
                    .text_xs()
                    .text_color(chrome::text_secondary())
                    .child(intro),
            );

        #[cfg(target_family = "wasm")]
        {
            body = body.child(
                div()
                    .p_2()
                    .rounded(px(4.))
                    .bg(rgb(0xf8f9fa))
                    .border_1()
                    .border_color(rgb(0xdadce0))
                    .text_xs()
                    .text_color(chrome::text_secondary())
                    .child(if is_ja {
                        "ローカルの OpenPGP 公開鍵ストア管理はデスクトップ版で利用できます。"
                    } else {
                        "Local OpenPGP public key store management is available in the desktop app."
                    }),
            );
        }

        #[cfg(not(target_family = "wasm"))]
        {
            let store_label = store_dir
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| {
                    if is_ja {
                        "（未選択）".to_string()
                    } else {
                        "(not selected)".to_string()
                    }
                });

            body = body.child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .rounded(px(4.))
                    .bg(rgb(0xf8f9fa))
                    .border_1()
                    .border_color(rgb(0xdadce0))
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(if is_ja {
                                        "鍵ストア フォルダ"
                                    } else {
                                        "Key Store Folder"
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(chrome::text_secondary())
                                    .child(store_label),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                div()
                                    .id("openpgp-keys-choose-store")
                                    .px_2()
                                    .py(px(3.))
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(rgb(0xdadce0))
                                    .bg(rgb(0xffffff))
                                    .text_xs()
                                    .cursor_pointer()
                                    .child(if is_ja { "選択…" } else { "Choose…" })
                                    .on_click(cx.listener(|e, _, w, cx| {
                                        e.openpgp_keys_choose_store(w, cx);
                                    })),
                            )
                            .children(store_dir.as_ref().map(|_| {
                                div()
                                    .id("openpgp-keys-refresh")
                                    .px_2()
                                    .py(px(3.))
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(rgb(0xdadce0))
                                    .bg(rgb(0xffffff))
                                    .text_xs()
                                    .cursor_pointer()
                                    .child(if is_ja { "再読込" } else { "Refresh" })
                                    .on_click(cx.listener(|e, _, _, cx| {
                                        e.openpgp_keys_refresh(cx);
                                    }))
                            })),
                    ),
            );

            let mut list = v_flex().gap_1().w_full();
            if store_dir.is_none() {
                list = list.child(
                    div()
                        .text_xs()
                        .text_color(chrome::text_secondary())
                        .child(if is_ja {
                            "鍵ストアのフォルダを選択すると、登録済みの公開鍵一覧が表示されます。"
                        } else {
                            "Choose a key store folder to view and manage registered public keys."
                        }),
                );
            } else if keys.is_empty() {
                list = list.child(
                    div()
                        .text_xs()
                        .text_color(chrome::text_secondary())
                        .child(if is_ja {
                            "登録されている OpenPGP 公開鍵はありません。「公開鍵を追加…」から .asc / .pgp をインポートできます。"
                        } else {
                            "No OpenPGP public keys registered yet. Use \"Add Key…\" to import a .asc / .pgp file."
                        }),
                );
            } else {
                for (idx, key) in keys.iter().enumerate() {
                    let fp = key.primary.fingerprint.clone();
                    let fp_update = fp.clone();
                    let fp_export = fp.clone();
                    let fp_remove = fp.clone();
                    let uid_text = if key.user_ids.is_empty() {
                        if is_ja {
                            "(User ID なし)".to_string()
                        } else {
                            "(no User ID)".to_string()
                        }
                    } else {
                        key.user_ids.join(", ")
                    };
                    let meta_text = format!(
                        "{} · {} subkey(s)",
                        key.primary.algorithm,
                        key.subkeys.len()
                    );
                    list = list.child(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(4.))
                            .bg(rgb(0xf8f9fa))
                            .border_1()
                            .border_color(rgb(0xdadce0))
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(uid_text),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(chrome::text_secondary())
                                            .child(meta_text),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(chrome::text_secondary())
                                    .child(fp),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .child(
                                        div()
                                            .id(("openpgp-key-update", idx))
                                            .px_2()
                                            .py(px(2.))
                                            .rounded(px(4.))
                                            .border_1()
                                            .border_color(rgb(0xdadce0))
                                            .bg(rgb(0xffffff))
                                            .text_xs()
                                            .cursor_pointer()
                                            .child(if is_ja { "更新/マージ…" } else { "Update/Merge…" })
                                            .on_click(cx.listener(move |e, _, w, cx| {
                                                e.openpgp_keys_update(fp_update.clone(), w, cx);
                                            })),
                                    )
                                    .child(
                                        div()
                                            .id(("openpgp-key-export", idx))
                                            .px_2()
                                            .py(px(2.))
                                            .rounded(px(4.))
                                            .border_1()
                                            .border_color(rgb(0xdadce0))
                                            .bg(rgb(0xffffff))
                                            .text_xs()
                                            .cursor_pointer()
                                            .child(if is_ja { "エクスポート (.asc)…" } else { "Export (.asc)…" })
                                            .on_click(cx.listener(move |e, _, w, cx| {
                                                e.openpgp_keys_export(fp_export.clone(), w, cx);
                                            })),
                                    )
                                    .child(
                                        div()
                                            .id(("openpgp-key-remove", idx))
                                            .px_2()
                                            .py(px(2.))
                                            .rounded(px(4.))
                                            .border_1()
                                            .border_color(rgb(0xf5c2c7))
                                            .bg(rgb(0xffffff))
                                            .text_xs()
                                            .text_color(rgb(0xb02a37))
                                            .cursor_pointer()
                                            .child(if is_ja { "削除" } else { "Remove" })
                                            .on_click(cx.listener(move |e, _, _, cx| {
                                                e.openpgp_keys_remove(fp_remove.clone(), cx);
                                            })),
                                    ),
                            ),
                    );
                }
            }
            body = body.child(list);
        }

        if let Some((is_err, msg)) = message {
            body = body.child(
                div()
                    .id("openpgp-keys-status")
                    .text_xs()
                    .text_color(if is_err {
                        rgb(0xb02a37).into()
                    } else {
                        chrome::text_secondary()
                    })
                    .child(msg),
            );
        }

        let mut actions = chrome::action_bar();
        #[cfg(not(target_family = "wasm"))]
        if store_dir.is_some() {
            actions = actions.action(
                chrome::ActionDefinition::new(
                    "openpgp-keys-add",
                    if is_ja {
                        "公開鍵を追加…"
                    } else {
                        "Add Key…"
                    },
                    chrome::ActionButtonKind::Primary,
                )
                .on_click(cx.listener(|e, _, w, cx| e.openpgp_keys_add(w, cx))),
            );
        }
        actions = actions.action(
            chrome::ActionDefinition::new(
                "openpgp-keys-close",
                text("_shell.close"),
                if store_dir.is_some() {
                    chrome::ActionButtonKind::Normal
                } else {
                    chrome::ActionButtonKind::Primary
                },
            )
            .on_click(cx.listener(|e, _, w, cx| e.close_openpgp_keys_dialog(w, cx))),
        );

        Some(chrome::SidebarPanel::with_footer(
            SharedString::from(title),
            body.into_any_element(),
            actions,
        ))
    }
}

#[cfg(not(target_family = "wasm"))]
fn load_store_keys(
    dir: Option<&std::path::Path>,
) -> (Vec<OpenPgpPublicKeyInfo>, Option<(bool, SharedString)>) {
    let Some(dir) = dir else {
        return (Vec::new(), None);
    };
    match ibis_doc_service::openpgp_keys::list_keys_in_dir(dir) {
        Ok(keys) => (keys, None),
        Err(err) => (Vec::new(), Some((true, SharedString::from(err)))),
    }
}

#[cfg(target_family = "wasm")]
fn load_store_keys(
    _dir: Option<&std::path::Path>,
) -> (Vec<OpenPgpPublicKeyInfo>, Option<(bool, SharedString)>) {
    (Vec::new(), None)
}
