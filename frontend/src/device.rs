//! What the app asks of the browser besides showing a page.

use js_sys::{Reflect, Uint8Array};
use leptos::prelude::{document, request_animation_frame, window};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{Blob, BroadcastChannel, FocusOptions, HtmlAnchorElement, HtmlElement};

pub fn remove_boot_message() {
    if let Some(element) = document().get_element_by_id("boot") {
        element.remove();
    }
}

pub fn show_crash_message() {
    if let Some(element) = document().get_element_by_id("crash") {
        let _ = element.remove_attribute("hidden");
    }
}

pub fn reload() {
    let _ = window().location().reload();
}

/// The address of a page of this app, for links that are used elsewhere.
pub fn address_of(path: &str) -> String {
    format!("{}{path}", window().location().origin().unwrap_or_default())
}

/// Whether the user is somewhere particular, for example in an input field.
pub fn has_focus() -> bool {
    document()
        .active_element()
        .is_some_and(|element| element.tag_name() != "BODY")
}

pub fn focus(selector: &str) {
    let element = document().query_selector(selector).ok().flatten();
    if let Some(element) = element.and_then(|element| element.dyn_into::<HtmlElement>().ok()) {
        let _ = element.focus();
    }
}

/// Runs something that changes the page. An element loses the focus if it is only moved, for
/// example because its list has got longer, and has it again afterwards.
pub fn keep_focus(change: impl FnOnce()) {
    let focused = document()
        .active_element()
        .and_then(|element| element.dyn_into::<HtmlElement>().ok());
    change();
    // Leptos updates the page after this function, and before the browser shows it.
    request_animation_frame(move || {
        if let Some(element) = focused.filter(|element| element.is_connected() && !has_focus()) {
            let options = FocusOptions::new();
            options.set_prevent_scroll(true);
            let _ = element.focus_with_options(&options);
        }
    });
}

/// Has the browser save what the server answers under this address. The server marks its
/// answer as an attachment, so the app stays open.
pub fn download(url: &str) {
    let Ok(anchor) = document().create_element("a") else {
        return;
    };
    let anchor: HtmlAnchorElement = anchor.unchecked_into();
    anchor.set_href(url);
    anchor.set_download("");
    anchor.click();
}

/// Not every page is allowed to do this. Browsers refuse it without HTTPS.
pub async fn copy_to_clipboard(text: &str) -> bool {
    let navigator = window().navigator();
    match Reflect::get(&navigator, &JsValue::from_str("clipboard")) {
        Ok(clipboard) if !clipboard.is_undefined() => {
            JsFuture::from(navigator.clipboard().write_text(text))
                .await
                .is_ok()
        }
        _ => false,
    }
}

/// SHA-256 as lowercase hex. `None` if the browser cannot do that, which is the case
/// without HTTPS, or if the content cannot be read.
pub async fn sha256(content: &Blob) -> Option<String> {
    let crypto = Reflect::get(&window(), &JsValue::from_str("crypto")).ok()?;
    if Reflect::get(&crypto, &JsValue::from_str("subtle"))
        .ok()?
        .is_undefined()
    {
        return None;
    }
    let bytes = JsFuture::from(content.array_buffer()).await.ok()?;
    let subtle = window().crypto().ok()?.subtle();
    let digest = subtle
        .digest_with_str_and_buffer_source("SHA-256", bytes.unchecked_ref())
        .ok()?;
    let digest = Uint8Array::new(&JsFuture::from(digest).await.ok()?).to_vec();
    Some(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Whether the browser still has access to a chosen file. It loses it when the file is
/// changed, moved or deleted.
pub async fn is_readable(content: &Blob) -> bool {
    match content.slice_with_f64_and_f64(0.0, 1.0) {
        Ok(start) => JsFuture::from(start.array_buffer()).await.is_ok(),
        Err(_) => false,
    }
}

thread_local! {
    /// Leads to all other tabs of this browser in which the app is open.
    static OTHER_TABS: Option<BroadcastChannel> =
        BroadcastChannel::new("ar3mis.session-changed").ok();
}

/// Tells the other tabs that somebody signed in or out, but not who.
pub fn announce_session_change() {
    OTHER_TABS.with(|tabs| {
        if let Some(tabs) = tabs {
            let _ = tabs.post_message(&JsValue::NULL);
        }
    });
}

/// Runs something whenever another tab has announced a change, as long as this page is open.
pub fn on_session_change(react: impl Fn() + 'static) {
    OTHER_TABS.with(|tabs| {
        if let Some(tabs) = tabs {
            let react = Closure::<dyn Fn()>::new(react).into_js_value();
            tabs.set_onmessage(Some(react.unchecked_ref()));
        }
    });
}
