// SPDX-License-Identifier: AGPL-3.0-only

#![cfg(all(target_os = "macos", feature = "export"))]

use gpui_kit::{AppContext as _, TestAppContext, WindowOptions, component::Root};
use ibis_office_shell::window_editors::WorkspaceEditorHost as _;
use sorane_workspace::SoraneWorkspace;

#[gpui_kit::test]
fn pki_preview_opens_in_the_workspace_during_a_file_backed_editor_update(cx: &mut TestAppContext) {
    ibis_office_app::register_hooks();
    cx.update(|app| {
        gpui_kit::init(app);
        sorane_workspace::install(app);
        let window = app
            .open_window(WindowOptions::default(), |window, app| {
                let workspace = app.new(|cx| {
                    SoraneWorkspace::new(
                        Box::new(|editor, _, _| {
                            editor.set_file_path(Some("source.pptx".into()));
                            editor.has_document = true;
                        }),
                        window,
                        cx,
                    )
                });
                app.new(|cx| Root::new(workspace, window, cx))
            })
            .unwrap();
        let workspace = window
            .update(app, |root, _, _| {
                root.view().clone().downcast::<SoraneWorkspace>().unwrap()
            })
            .unwrap();
        let source = workspace.read(app).active_editor(app).unwrap();
        let inspection = ibis_formats::pki::Inspection {
            byte_size: 0,
            file_offsets: false,
            warnings: Vec::new(),
            objects: Vec::new(),
        };

        source.update(app, |_, cx| {
            ibis_office_shell::structured_preview::show_pki(&inspection, "PKI preview".into(), cx)
                .unwrap();
        });

        // Check after the deferred tab budget runs, then close the test window
        // before the headless platform draws the document UI.
        app.defer(move |app| {
            assert_eq!(app.windows().len(), 1);
            let workspace = workspace.read(app);
            assert!(workspace.all_editors(app).contains(&source));
            let preview = workspace.active_editor(app).unwrap();
            assert_ne!(source, preview);
            let preview = preview.read(app);
            assert_eq!(preview.file_name.as_deref(), Some("PKI preview"));
            assert!(preview.is_read_only());
            window
                .update(app, |_, window, _| window.remove_window())
                .unwrap();
        });
    });
}
