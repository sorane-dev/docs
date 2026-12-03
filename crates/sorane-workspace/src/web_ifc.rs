// SPDX-License-Identifier: AGPL-3.0-only

use gpui_kit::{AnyElement, Bounds, IntoElement, Pixels, Styled, canvas};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch, js_name = soraneOpenIfcTab)]
    fn open(name: &str, data: &[u8]) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch, js_name = soranePlaceIfcTab)]
    fn place(tab: &JsValue, x: f32, y: f32, w: f32, h: f32) -> Result<(), JsValue>;
    #[wasm_bindgen(catch, js_name = soraneHideIfcTab)]
    fn hide(tab: &JsValue) -> Result<(), JsValue>;
    #[wasm_bindgen(catch, js_name = soraneCloseIfcTab)]
    fn close(tab: &JsValue) -> Result<(), JsValue>;
}

pub(crate) struct IfcTab(JsValue);

impl IfcTab {
    pub(crate) fn for_file(name: &str, bytes: &[u8]) -> Option<Self> {
        if !ibis_formats::ifc::is_ifc(bytes) {
            return None;
        }
        open(name, bytes)
            .ok()
            .filter(|handle| !handle.is_null())
            .map(Self)
    }

    pub(crate) fn hide(&self) {
        let _ = hide(&self.0);
    }

    pub(crate) fn viewport(&self) -> AnyElement {
        let tab = self.0.clone();
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                let viewport = window.viewport_size();
                let width = f32::from(viewport.width);
                let height = f32::from(viewport.height);
                if width <= 0.0 || height <= 0.0 {
                    let _ = hide(&tab);
                    return;
                }
                // Map from the GPUI layout to the browser canvas's CSS pixels.
                let _ = place(
                    &tab,
                    f32::from(bounds.origin.x) / width,
                    f32::from(bounds.origin.y) / height,
                    f32::from(bounds.size.width) / width,
                    f32::from(bounds.size.height) / height,
                );
            },
        )
        .size_full()
        .into_any_element()
    }
}

impl Drop for IfcTab {
    fn drop(&mut self) {
        let _ = close(&self.0);
    }
}
