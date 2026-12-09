// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Browser `fetch()` HTTP and streaming SSE transport for the AI Assistant on WASM.
//!
//! Uses `js_sys` + `wasm_bindgen` + `wasm_bindgen_futures` directly against the standard
//! `fetch`, `AbortController`, `ReadableStreamDefaultReader`, and `setTimeout` Web APIs
//! without dynamic JavaScript evaluation or extra crate dependencies.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;

use super::client::{Answer, Request, TestError, busy_wait};

fn describe_js(err: JsValue) -> String {
    if let Some(s) = err.as_string() {
        return s;
    }
    if let Ok(msg) = js_sys::Reflect::get(&err, &JsValue::from_str("message"))
        && let Some(s) = msg.as_string()
    {
        if let Ok(name) = js_sys::Reflect::get(&err, &JsValue::from_str("name"))
            && let Some(n) = name.as_string()
            && !n.is_empty()
        {
            return format!("{n}: {s}");
        }
        return s;
    }
    format!("{err:?}")
}

fn classify_fetch_error(err: JsValue, timed_out: bool) -> TestError {
    if timed_out {
        return TestError {
            models: Vec::new(),
            summary: "shell.ai.error.timeout",
            detail: "fetch timed out".to_string(),
        };
    }
    let detail = describe_js(err);
    let lower = detail.to_ascii_lowercase();
    let summary = if lower.contains("abort") || lower.contains("timeout") {
        "shell.ai.error.timeout"
    } else if lower.contains("failed to fetch")
        || lower.contains("networkerror")
        || lower.contains("load failed")
    {
        "shell.ai.error.unreachable"
    } else {
        "shell.ai.error.network"
    };
    TestError {
        models: Vec::new(),
        summary,
        detail,
    }
}

pub(crate) fn new_abort_controller() -> Option<JsValue> {
    let global = js_sys::global();
    let ctor = js_sys::Reflect::get(&global, &JsValue::from_str("AbortController"))
        .ok()?
        .dyn_into::<js_sys::Function>()
        .ok()?;
    js_sys::Reflect::construct(&ctor, &js_sys::Array::new()).ok()
}

pub(crate) fn abort_controller(controller: &JsValue) {
    if let Ok(abort_fn) = js_sys::Reflect::get(controller, &JsValue::from_str("abort"))
        && let Ok(func) = abort_fn.dyn_into::<js_sys::Function>()
    {
        let _ = func.call0(controller);
    }
}

struct TimeoutGuard {
    timer_id: Option<JsValue>,
    _closure: Option<Closure<dyn FnMut()>>,
}

impl TimeoutGuard {
    fn start(controller: Option<&JsValue>, max_seconds: u32, timed_out: Rc<Cell<bool>>) -> Self {
        let Some(ctrl) = controller else {
            return Self {
                timer_id: None,
                _closure: None,
            };
        };
        if max_seconds == 0 {
            return Self {
                timer_id: None,
                _closure: None,
            };
        }
        let global = js_sys::global();
        let Ok(set_timeout) = js_sys::Reflect::get(&global, &JsValue::from_str("setTimeout"))
            .and_then(|v| v.dyn_into::<js_sys::Function>())
        else {
            return Self {
                timer_id: None,
                _closure: None,
            };
        };
        let ctrl_clone = ctrl.clone();
        let closure = Closure::once(move || {
            timed_out.set(true);
            abort_controller(&ctrl_clone);
        });
        let ms = (max_seconds as f64) * 1000.0;
        let timer_id = set_timeout
            .call2(&global, closure.as_ref().unchecked_ref(), &JsValue::from_f64(ms))
            .ok();
        Self {
            timer_id,
            _closure: Some(closure),
        }
    }
}

impl Drop for TimeoutGuard {
    fn drop(&mut self) {
        if let Some(id) = self.timer_id.take() {
            let global = js_sys::global();
            if let Ok(clear_fn) =
                js_sys::Reflect::get(&global, &JsValue::from_str("clearTimeout"))
                    .and_then(|v| v.dyn_into::<js_sys::Function>())
            {
                let _ = clear_fn.call1(&global, &id);
            }
        }
    }
}

/// Async delay backed by `setTimeout`.
pub(crate) async fn sleep_ms(ms: u32) {
    let promise = js_sys::Promise::new(&mut |resolve, _reject| {
        let global = js_sys::global();
        if let Ok(set_timeout) = js_sys::Reflect::get(&global, &JsValue::from_str("setTimeout"))
            .and_then(|v| v.dyn_into::<js_sys::Function>())
        {
            let _ = set_timeout.call2(&global, &resolve, &JsValue::from_f64(ms as f64));
        } else {
            let _ = resolve.call0(&JsValue::UNDEFINED);
        }
    });
    let _ = JsFuture::from(promise).await;
}

fn start_fetch(request: &Request, controller: Option<&JsValue>) -> Result<js_sys::Promise, TestError> {
    let global = js_sys::global();
    let fetch_fn = js_sys::Reflect::get(&global, &JsValue::from_str("fetch"))
        .map_err(|e| classify_fetch_error(e, false))?
        .dyn_into::<js_sys::Function>()
        .map_err(|_| TestError {
            models: Vec::new(),
            summary: "shell.ai.error.network",
            detail: "global fetch() is unavailable".to_string(),
        })?;

    let init = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&init, &JsValue::from_str("method"), &JsValue::from_str(request.method));
    // Never follow redirects automatically so API keys are never forwarded to another host.
    let _ = js_sys::Reflect::set(&init, &JsValue::from_str("redirect"), &JsValue::from_str("manual"));
    let _ = js_sys::Reflect::set(&init, &JsValue::from_str("mode"), &JsValue::from_str("cors"));
    let _ = js_sys::Reflect::set(&init, &JsValue::from_str("credentials"), &JsValue::from_str("omit"));

    let headers = js_sys::Object::new();
    for (name, value) in &request.headers {
        let _ = js_sys::Reflect::set(&headers, &JsValue::from_str(name), &JsValue::from_str(value));
    }
    let _ = js_sys::Reflect::set(&init, &JsValue::from_str("headers"), &headers);

    if let Some(body) = &request.body {
        let _ = js_sys::Reflect::set(&init, &JsValue::from_str("body"), &JsValue::from_str(body));
    }
    if let Some(ctrl) = controller
        && let Ok(signal) = js_sys::Reflect::get(ctrl, &JsValue::from_str("signal"))
        && !signal.is_undefined()
        && !signal.is_null()
    {
        let _ = js_sys::Reflect::set(&init, &JsValue::from_str("signal"), &signal);
    }

    let promise_val = fetch_fn
        .call2(&global, &JsValue::from_str(&request.url), &init)
        .map_err(|e| classify_fetch_error(e, false))?;
    promise_val.dyn_into::<js_sys::Promise>().map_err(|_| TestError {
        models: Vec::new(),
        summary: "shell.ai.error.network",
        detail: "fetch() did not return a Promise".to_string(),
    })
}

fn response_status(response: &JsValue) -> u32 {
    if let Ok(rtype) = js_sys::Reflect::get(response, &JsValue::from_str("type"))
        && rtype.as_string().as_deref() == Some("opaqueredirect")
    {
        return 302;
    }
    js_sys::Reflect::get(response, &JsValue::from_str("status"))
        .ok()
        .and_then(|v| v.as_f64())
        .map(|s| s as u32)
        .unwrap_or(0)
}

async fn read_response_text(response: &JsValue, timed_out: &Rc<Cell<bool>>) -> Result<String, TestError> {
    let text_fn = js_sys::Reflect::get(response, &JsValue::from_str("text"))
        .map_err(|e| classify_fetch_error(e, timed_out.get()))?
        .dyn_into::<js_sys::Function>()
        .map_err(|_| TestError {
            models: Vec::new(),
            summary: "shell.ai.error.network",
            detail: "response.text() is unavailable".to_string(),
        })?;
    let promise = text_fn
        .call0(response)
        .map_err(|e| classify_fetch_error(e, timed_out.get()))?
        .dyn_into::<js_sys::Promise>()
        .map_err(|_| TestError {
            models: Vec::new(),
            summary: "shell.ai.error.network",
            detail: "response.text() did not return a Promise".to_string(),
        })?;
    let val = JsFuture::from(promise)
        .await
        .map_err(|e| classify_fetch_error(e, timed_out.get()))?;
    Ok(val.as_string().unwrap_or_default())
}

/// Execute a non-streaming HTTP request via browser `fetch()`.
pub(crate) async fn fetch_text(request: &Request) -> Result<Answer, TestError> {
    let controller = new_abort_controller();
    let timed_out = Rc::new(Cell::new(false));
    let _guard = TimeoutGuard::start(controller.as_ref(), request.max_seconds, timed_out.clone());
    let promise = start_fetch(request, controller.as_ref())?;
    let response = JsFuture::from(promise)
        .await
        .map_err(|e| classify_fetch_error(e, timed_out.get()))?;
    let status = response_status(&response);
    if status == 302 {
        return Ok(Answer {
            status,
            body: String::new(),
        });
    }
    let body = read_response_text(&response, &timed_out).await?;
    Ok(Answer { status, body })
}

/// `fetch_text`, retrying on HTTP 503 with short async backoff.
pub(crate) async fn fetch_retrying(request: &Request) -> Result<Answer, TestError> {
    let mut attempt = 0usize;
    loop {
        let answer = fetch_text(request).await?;
        match busy_wait(answer.status, attempt) {
            Some(wait) => {
                sleep_ms(wait.as_millis() as u32).await;
                attempt += 1;
            }
            None => return Ok(answer),
        }
    }
}

/// Outcome of a streaming HTTP request.
pub(crate) enum StreamHttp {
    /// HTTP 2xx completed (all response chunks were already passed to `on_chunk`).
    Ok,
    /// Non-2xx HTTP status and body text.
    Status { status: u32, body: String },
    /// Cancelled by the caller.
    Cancelled,
}

/// Execute a streaming HTTP request via browser `fetch()`, invoking `on_chunk` as bytes arrive.
pub(crate) async fn fetch_stream(
    request: &Request,
    active_ctrl: &Rc<RefCell<Option<JsValue>>>,
    cancel: &Arc<AtomicBool>,
    on_chunk: &mut dyn FnMut(&[u8]),
) -> Result<StreamHttp, TestError> {
    if cancel.load(Ordering::SeqCst) {
        return Ok(StreamHttp::Cancelled);
    }
    let controller = new_abort_controller();
    *active_ctrl.borrow_mut() = controller.clone();
    let timed_out = Rc::new(Cell::new(false));
    let _guard = TimeoutGuard::start(controller.as_ref(), request.max_seconds, timed_out.clone());

    let promise = start_fetch(request, controller.as_ref())?;
    let response = match JsFuture::from(promise).await {
        Ok(res) => res,
        Err(err) => {
            *active_ctrl.borrow_mut() = None;
            if cancel.load(Ordering::SeqCst) {
                return Ok(StreamHttp::Cancelled);
            }
            return Err(classify_fetch_error(err, timed_out.get()));
        }
    };

    let status = response_status(&response);
    if status == 302 {
        *active_ctrl.borrow_mut() = None;
        return Ok(StreamHttp::Status {
            status,
            body: String::new(),
        });
    }
    if !(200..300).contains(&status) {
        let body = read_response_text(&response, &timed_out).await.unwrap_or_default();
        *active_ctrl.borrow_mut() = None;
        return Ok(StreamHttp::Status { status, body });
    }

    let body_val = js_sys::Reflect::get(&response, &JsValue::from_str("body")).ok();
    let reader = body_val.and_then(|body| {
        if body.is_null() || body.is_undefined() {
            return None;
        }
        let get_reader = js_sys::Reflect::get(&body, &JsValue::from_str("getReader"))
            .ok()?
            .dyn_into::<js_sys::Function>()
            .ok()?;
        get_reader.call0(&body).ok()
    });

    if let Some(reader) = reader {
        let read_fn = js_sys::Reflect::get(&reader, &JsValue::from_str("read"))
            .ok()
            .and_then(|v| v.dyn_into::<js_sys::Function>().ok());
        if let Some(read_fn) = read_fn {
            loop {
                if cancel.load(Ordering::SeqCst) {
                    *active_ctrl.borrow_mut() = None;
                    return Ok(StreamHttp::Cancelled);
                }
                let read_promise = match read_fn
                    .call0(&reader)
                    .and_then(|v| v.dyn_into::<js_sys::Promise>())
                {
                    Ok(p) => p,
                    Err(err) => {
                        *active_ctrl.borrow_mut() = None;
                        if cancel.load(Ordering::SeqCst) {
                            return Ok(StreamHttp::Cancelled);
                        }
                        return Err(classify_fetch_error(err, timed_out.get()));
                    }
                };
                let step = match JsFuture::from(read_promise).await {
                    Ok(v) => v,
                    Err(err) => {
                        *active_ctrl.borrow_mut() = None;
                        if cancel.load(Ordering::SeqCst) {
                            return Ok(StreamHttp::Cancelled);
                        }
                        return Err(classify_fetch_error(err, timed_out.get()));
                    }
                };
                let done = js_sys::Reflect::get(&step, &JsValue::from_str("done"))
                    .ok()
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                if done {
                    break;
                }
                if let Ok(value) = js_sys::Reflect::get(&step, &JsValue::from_str("value"))
                    && !value.is_null()
                    && !value.is_undefined()
                {
                    let array = js_sys::Uint8Array::new(&value);
                    let mut buf = vec![0u8; array.length() as usize];
                    array.copy_to(&mut buf);
                    on_chunk(&buf);
                }
            }
            *active_ctrl.borrow_mut() = None;
            return Ok(StreamHttp::Ok);
        }
    }

    // Fallback when ReadableStream is unavailable.
    let text = read_response_text(&response, &timed_out).await?;
    on_chunk(text.as_bytes());
    *active_ctrl.borrow_mut() = None;
    Ok(StreamHttp::Ok)
}
