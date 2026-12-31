//! What the app asks of the browser besides showing a page.

use std::cell::RefCell;

use js_sys::{Array, Function, Promise, Reflect, Uint8Array};
use leptos::prelude::{
    document, on_cleanup, request_animation_frame, window, window_event_listener_untyped,
};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    Blob, BroadcastChannel, File, FocusOptions, HtmlAnchorElement, HtmlElement, MessageChannel,
    MessageEvent, ServiceWorkerContainer,
};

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

thread_local! {
    /// Gets the focus back when the browser shows the page the next time, see [`keep_focus`].
    static MOVED: RefCell<Option<HtmlElement>> = const { RefCell::new(None) };
}

/// Whether the user is somewhere particular, for example in an input field.
pub fn has_focus() -> bool {
    focused().is_some()
}

/// The element with the focus, also while it does not have it because it is being moved.
fn focused() -> Option<HtmlElement> {
    active_element().or_else(|| {
        MOVED
            .with_borrow(Option::clone)
            .filter(|element| element.is_connected())
    })
}

fn active_element() -> Option<HtmlElement> {
    document()
        .active_element()
        .filter(|element| element.tag_name() != "BODY")
        .and_then(|element| element.dyn_into().ok())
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
    MOVED.set(focused());
    change();
    // Leptos updates the page after this function, and before the browser shows it. On a busy
    // computer there may be more changes before that, and the user may have gone on to something
    // else. So this is about whatever had the focus last, and the first call does it for all.
    request_animation_frame(|| {
        let moved = MOVED.take().filter(|element| element.is_connected());
        if let (Some(element), None) = (moved, active_element()) {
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

/// Calls `react` whenever the user returns to the page from another window, tab or app.
pub fn on_return(react: impl Fn() + 'static) {
    let listener = window_event_listener_untyped("visibilitychange", move |_| {
        if !document().hidden() {
            react();
        }
    });
    on_cleanup(move || listener.remove());
}

/// Whether the page has the protection of HTTPS. Browsers only install apps that do.
pub fn is_secure() -> bool {
    window().is_secure_context()
}

/// Whether this is the window of the installed app, and not a tab of a browser.
pub fn is_installed() -> bool {
    window()
        .match_media("(display-mode: standalone)")
        .ok()
        .flatten()
        .is_some_and(|query| query.matches())
}

/// Where boot.js leaves the offer of the browser to install the app.
const INSTALL_OFFER: &str = "installOffer";

pub fn can_install() -> bool {
    Reflect::get(&window(), &INSTALL_OFFER.into()).is_ok_and(|offer| !offer.is_undefined())
}

/// Has the browser ask the user whether to install the app. An offer can only be used once.
pub fn install() {
    let window = window();
    let ask = Reflect::get(&window, &INSTALL_OFFER.into()).and_then(|offer| {
        Reflect::set(&window, &INSTALL_OFFER.into(), &JsValue::UNDEFINED)?;
        Reflect::get(&offer, &"prompt".into())?
            .dyn_into::<Function>()?
            .call0(&offer)
    });
    if let Err(error) = ask {
        leptos::logging::warn!("The app could not be installed: {error:?}");
    }
}

/// What sw.js adds to the address when it opens the app because files were shared with it.
const WITH_FILES: &str = "?incoming=files";

/// Whether sw.js has opened this page because files were shared with the app. The address does
/// not say so any more after this, so that reloading the page does not ask for them again.
pub fn is_opened_with_files() -> bool {
    let window = window();
    let location = window.location();
    if location.search().as_deref() != Ok(WITH_FILES) {
        return false;
    }
    if let (Ok(history), Ok(path)) = (window.history(), location.pathname()) {
        let _ = history.replace_state_with_url(&JsValue::NULL, "", Some(&path));
    }
    true
}

/// Asks sw.js for the files that were shared with the app. There are none if it is not running,
/// has waited for too long or could not read all of them.
pub async fn shared_files() -> Vec<File> {
    let ask = || {
        let workers = Reflect::get(&window().navigator(), &"serviceWorker".into()).ok()?;
        let workers: ServiceWorkerContainer = workers.dyn_into().ok()?;
        let worker = workers.controller()?;
        let channel = MessageChannel::new().ok()?;
        let answer = Promise::new(&mut |resolve, _| {
            channel.port1().set_onmessage(Some(&resolve));
        });
        worker
            .post_message_with_transferable(&"incoming-files".into(), &Array::of1(&channel.port2()))
            .ok()?;
        Some(answer)
    };
    let Some(answer) = ask() else {
        return Vec::new();
    };
    let Ok(answer) = JsFuture::from(answer).await else {
        return Vec::new();
    };
    let files = answer.unchecked_into::<MessageEvent>().data();
    let files: Result<_, _> = Array::from(&files).iter().map(JsCast::dyn_into).collect();
    files.unwrap_or_default()
}
