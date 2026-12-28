//! Building blocks that all pages use.

use std::{collections::BTreeMap, future::Future, time::Duration};

use leptos::{
    ev, html,
    prelude::*,
    task::{spawn_local, spawn_local_scoped_with_cancellation, tick},
};
use leptos_router::components::A;
use shared::Validate;

use crate::{
    api::{ApiError, ApiResult},
    device, format,
};

// Icons ----------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
pub enum Glyph {
    Alert,
    Check,
    Close,
    Cloud,
    Copy,
    Download,
    File,
    Folder,
    Link,
    Move,
    NewFolder,
    Pause,
    People,
    Rename,
    Restore,
    Resume,
    Settings,
    SignOut,
    Trash,
    Upload,
}

/// Only decoration. Whatever it stands for has to be there as text as well.
#[component]
pub fn Icon(glyph: Glyph) -> impl IntoView {
    let path = match glyph {
        Glyph::Alert => "M12 3a9 9 0 1 1 0 18a9 9 0 0 1 0-18zM12 7.5v5.5M12 16.4v.1",
        Glyph::Check => "M5 13l4 4L19 7",
        Glyph::Close => "M6 6l12 12M18 6L6 18",
        Glyph::Cloud => "M7.2 18.5a4.7 4.7 0 0 1-.6-9.37A6.2 6.2 0 0 1 18.3 10.1a4.25 4.25 0 0 1-.4 8.4z",
        Glyph::Copy => "M9 9h10v11H9zM5 15V4h10",
        Glyph::Download => "M12 4v11M7 11l5 5l5-5M5 20h14",
        Glyph::File => "M6 3h8l5 5v13H6zM14 3v5h5",
        Glyph::Folder => "M3 5.5h6l2 3h10v11H3z",
        Glyph::Link => "M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1",
        Glyph::Move => "M3 5.5h6l2 3h10v11H3zM8 14h7M12.5 11.5L15 14l-2.5 2.5",
        Glyph::NewFolder => "M3 5.5h6l2 3h10v11H3zM12 11.5v5M9.5 14h5",
        Glyph::Pause => "M9 6v12M15 6v12",
        Glyph::People => "M9 11a3.5 3.5 0 1 0 0-7a3.5 3.5 0 0 0 0 7zM3 20a6 6 0 0 1 12 0M16 4.3a3.5 3.5 0 0 1 0 6.4M18 14.5a6 6 0 0 1 3 5.5",
        Glyph::Rename => "M4 20h4L19 9l-4-4L4 16zM12.5 7.5l4 4",
        Glyph::Restore => "M4 9h10a5 5 0 0 1 0 10H9M8 5L4 9l4 4",
        Glyph::Resume => "M8 5l11 7l-11 7z",
        Glyph::Settings => "M4 7h9M17 7h3M4 17h3M11 17h9M15 5v4M9 15v4",
        Glyph::SignOut => "M10 4H5v16h5M14 8l4 4l-4 4M18 12H9",
        Glyph::Trash => "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5",
        Glyph::Upload => "M12 16V5M7 10l5-5l5 5M5 20h14",
    };
    view! {
        <svg class="icon" viewBox="0 0 24 24" aria-hidden="true">
            <path d=path></path>
        </svg>
    }
}

/// A button that only shows an icon. `label` says what it does and to what.
#[component]
pub fn IconButton(
    glyph: Glyph,
    #[prop(into)] label: Signal<String>,
    #[prop(into)] on_press: Callback<()>,
    #[prop(optional, into)] disabled: Signal<bool>,
) -> impl IntoView {
    view! {
        <button
            type="button"
            class="icon-button"
            aria-label=move || label.get()
            title=move || label.get()
            disabled=move || disabled.get()
            on:click=move |_| on_press.run(())
        >
            <Icon glyph/>
        </button>
    }
}

// Loading data ---------------------------------------------------------------------------

/// What a page shows from the server.
pub struct Loaded<T: Send + Sync + 'static> {
    value: RwSignal<Option<T>>,
    error: RwSignal<Option<ApiError>>,
    busy: RwSignal<bool>,
    again: Trigger,
}

impl<T: Send + Sync + 'static> Clone for Loaded<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: Send + Sync + 'static> Copy for Loaded<T> {}

impl<T: Clone + Send + Sync + 'static> Loaded<T> {
    /// Loads right away, whenever a signal changes that `fetch` reads, and on
    /// [`Self::reload`]. What is there stays visible until the new data has arrived.
    pub fn new<Fut>(fetch: impl Fn() -> Fut + 'static) -> Self
    where
        Fut: Future<Output = ApiResult<T>> + 'static,
    {
        let this = Self {
            value: RwSignal::new(None),
            error: RwSignal::new(None),
            busy: RwSignal::new(true),
            again: Trigger::new(),
        };
        Effect::new(move |_| {
            this.again.track();
            let request = fetch();
            this.busy.set(true);
            // Belongs to this run of the effect, so a newer request replaces this one.
            spawn_local_scoped_with_cancellation(async move {
                let result = request.await;
                this.busy.set(false);
                match result {
                    Ok(value) => {
                        this.error.set(None);
                        device::keep_focus(|| this.value.set(Some(value)));
                    }
                    Err(error) => {
                        this.value.set(None);
                        this.error.set(Some(error));
                    }
                }
            });
        });
        this
    }

    pub fn get(self) -> Option<T> {
        self.value.get()
    }

    pub fn with<R>(self, read: impl FnOnce(Option<&T>) -> R) -> R {
        self.value.with(|value| read(value.as_ref()))
    }

    pub fn error(self) -> Option<ApiError> {
        self.error.get()
    }

    pub fn is_busy(self) -> bool {
        self.busy.get()
    }

    pub fn reload(self) {
        self.again.notify();
    }
}

/// Shows loaded data, or that it is on its way, or why it is not there.
///
/// `children` runs once and gets a signal. What it puts on the page stays there when the data
/// is loaded again, and with it the focus. Lists in it need `For`: Leptos updates others by
/// position, so the button that deletes one file could turn into the one for another file.
#[component]
pub fn Await<T, F, V>(data: Loaded<T>, children: F) -> impl IntoView
where
    T: Clone + PartialEq + Send + Sync + 'static,
    F: Fn(Memo<T>) -> V + Send + Sync + 'static,
    V: IntoView + 'static,
{
    let is_there = Memo::new(move |_| data.with(|value| value.is_some()));
    move || match (is_there.get(), untrack(|| data.get())) {
        (true, Some(first)) => {
            // Keeps the last value for the moment between losing it and removing the children.
            let latest = Memo::new(move |last: Option<&T>| {
                data.get()
                    .or_else(|| last.cloned())
                    .unwrap_or_else(|| first.clone())
            });
            children(latest).into_any()
        }
        _ => match data.error() {
            Some(error) => view! { <Problem error on_retry=move || data.reload()/> }.into_any(),
            None => view! { <Loading/> }.into_any(),
        },
    }
}

/// Appears only when loading takes a moment, see the stylesheet.
#[component]
pub fn Loading() -> impl IntoView {
    view! {
        <p class="loading" role="status">
            "Loading…"
        </p>
    }
}

#[component]
pub fn Problem(
    error: ApiError,
    #[prop(optional, into)] on_retry: Option<Callback<()>>,
) -> impl IntoView {
    view! {
        <div class="problem" role="alert">
            <Icon glyph=Glyph::Alert/>
            <p>{error.message}</p>
            {on_retry
                .map(|on_retry| {
                    view! {
                        <button type="button" class="button" on:click=move |_| on_retry.run(())>
                            "Try again"
                        </button>
                    }
                })}
        </div>
    }
}

#[component]
pub fn Empty(glyph: Glyph, title: &'static str, #[prop(into)] text: String) -> impl IntoView {
    view! {
        <div class="empty">
            <Icon glyph/>
            <h2>{title}</h2>
            <p>{text}</p>
        </div>
    }
}

/// Links to the other pages of a long list. `path` gets `?page=N` appended.
#[component]
pub fn Pager(
    #[prop(into)] path: String,
    page: i64,
    total_pages: i64,
    #[prop(into)] summary: String,
) -> impl IntoView {
    let link = move |target: i64, label: &'static str| {
        let href = format!("{path}?page={target}");
        if (1..=total_pages).contains(&target) {
            view! { <A href=href>{label}</A> }.into_any()
        } else {
            view! { <span class="muted">{label}</span> }.into_any()
        }
    };
    view! {
        <nav class="pager" aria-label="Pages">
            {(total_pages > 1).then(|| link(page - 1, "Previous"))}
            <span role="status">
                {if total_pages > 1 { format!("Page {page} of {total_pages} · {summary}") } else { summary }}
            </span>
            {(total_pages > 1).then(|| link(page + 1, "Next"))}
        </nav>
    }
}

// Forms ----------------------------------------------------------------------------------

/// State of a form: whether it is being sent, and what is wrong with it.
#[derive(Clone, Copy)]
pub struct Form {
    pub busy: RwSignal<bool>,
    error: RwSignal<Option<String>>,
    fields: RwSignal<BTreeMap<String, String>>,
    /// Fields that can show a problem themselves.
    known: StoredValue<Vec<&'static str>>,
}

impl Form {
    pub fn new() -> Self {
        Self {
            busy: RwSignal::new(false),
            error: RwSignal::new(None),
            fields: RwSignal::new(BTreeMap::new()),
            known: StoredValue::new(Vec::new()),
        }
    }

    /// Checks a request with the rules that the server applies as well, and sends it.
    pub fn submit<R, Fut>(self, request: R, send: impl FnOnce(R) -> Fut + 'static)
    where
        R: Validate + 'static,
        Fut: Future<Output = ApiResult> + 'static,
    {
        if self.busy.get_untracked() {
            return;
        }
        self.error.set(None);
        self.fields.set(BTreeMap::new());
        if let Err(errors) = request.validate() {
            self.fail(errors.into());
            return;
        }
        self.busy.set(true);
        // Continues if the form is closed meanwhile. The server is probably doing it anyway.
        spawn_local(async move {
            let result = send(request).await;
            // If this leads to another page, that comes first, and the form is gone. Leptos would
            // otherwise update it once more after its signals are gone, and crash.
            tick().await;
            self.busy.set(false);
            if let Err(error) = result {
                self.fail(error);
            }
        });
    }

    /// Shows an error next to the fields it is about, or above the form.
    pub fn fail(self, error: ApiError) {
        // The form may have been closed.
        let Some(known) = self.known.try_get_value() else {
            return;
        };
        if error.fields.is_empty()
            || error
                .fields
                .keys()
                .any(|field| !known.contains(&field.as_str()))
        {
            self.error.set(Some(error.message));
        }
        self.fields.set(error.fields);
        // Once the page shows it, continue where something has to be corrected.
        set_timeout(|| device::focus("[aria-invalid=true]"), Duration::ZERO);
    }
}

#[component]
pub fn FormError(form: Form) -> impl IntoView {
    // The element is always there, because screen readers only announce changes inside.
    view! {
        <div role="alert">
            {move || {
                form.error
                    .get()
                    .map(|message| {
                        view! {
                            <p class="notice error">
                                <Icon glyph=Glyph::Alert/>
                                {message}
                            </p>
                        }
                    })
            }}
        </div>
    }
}

/// A labelled input field that shows what is wrong with it.
#[component]
pub fn TextField(
    form: Form,
    /// Unique on the page, and usually what the server calls this field in its answers.
    name: &'static str,
    label: &'static str,
    value: RwSignal<String>,
    #[prop(default = "text")] kind: &'static str,
    #[prop(default = "off")] autocomplete: &'static str,
    #[prop(optional)] hint: &'static str,
    /// Puts the cursor here when the form appears.
    #[prop(optional)]
    first: bool,
    /// Together with `first`: how much of the value is selected, if not all of it.
    #[prop(optional, into)]
    selected: Option<String>,
    /// The name used by the server, if another form on the page has a field called that.
    #[prop(optional)]
    reported_as: Option<&'static str>,
) -> impl IntoView {
    let reported_as = reported_as.unwrap_or(name);
    form.known.update_value(|known| known.push(reported_as));
    let input = NodeRef::<html::Input>::new();
    if first {
        Effect::new(move |_| {
            let Some(input) = input.get() else { return };
            let end = selected
                .as_ref()
                .map(|text| text.encode_utf16().count() as u32);
            // In a dialog this has to wait until the dialog is open.
            request_animation_frame(move || {
                // Whoever is faster has already begun to type somewhere.
                let is_typing = document()
                    .active_element()
                    .is_some_and(|element| element.tag_name() == "INPUT");
                if is_typing {
                    return;
                }
                let _ = input.focus();
                match end {
                    Some(end) => drop(input.set_selection_range(0, end)),
                    None => input.select(),
                }
            });
        });
    }
    let revealed = RwSignal::new(false);
    let is_password = kind == "password";
    let problem = Memo::new(move |_| form.fields.with(|fields| fields.get(reported_as).cloned()));
    let hint_id = format!("{name}-hint");
    let problem_id = format!("{name}-problem");
    let described_by = {
        let (hint_id, problem_id) = (hint_id.clone(), problem_id.clone());
        move || match problem.with(Option::is_some) {
            true => Some(problem_id.clone()),
            false => (!hint.is_empty()).then(|| hint_id.clone()),
        }
    };
    view! {
        <div class="field">
            <label for=name>{label}</label>
            <div class="input">
                <input
                    id=name
                    name=name
                    node_ref=input
                    type=move || if is_password && revealed.get() { "text" } else { kind }
                    autocomplete=autocomplete
                    autocapitalize="none"
                    spellcheck="false"
                    aria-invalid=move || problem.with(Option::is_some).then_some("true")
                    aria-describedby=described_by
                    bind:value=value
                />
                {is_password
                    .then(|| {
                        view! {
                            <button
                                type="button"
                                class="reveal"
                                aria-pressed=move || revealed.get().to_string()
                                aria-label=format!("Show {}", label.to_lowercase())
                                on:click=move |_| revealed.update(|revealed| *revealed = !*revealed)
                            >
                                {move || if revealed.get() { "Hide" } else { "Show" }}
                            </button>
                        }
                    })}
            </div>
            {move || match problem.get() {
                Some(problem) => {
                    view! {
                        <p class="field-problem" id=problem_id.clone()>
                            {problem}
                        </p>
                    }
                        .into_any()
                }
                None if !hint.is_empty() => {
                    view! {
                        <p class="hint" id=hint_id.clone()>
                            {hint}
                        </p>
                    }
                        .into_any()
                }
                None => ().into_any(),
            }}
        </div>
    }
}

/// The button that sends a form. It cannot be pressed twice.
#[component]
pub fn Submit(form: Form, label: &'static str, busy_label: &'static str) -> impl IntoView {
    view! {
        <button type="submit" class="button primary" aria-disabled=move || form.busy.get().to_string()>
            {move || if form.busy.get() { busy_label } else { label }}
        </button>
    }
}

// Dialogs --------------------------------------------------------------------------------

/// Closes the dialog that a component is shown in.
#[derive(Clone, Copy)]
pub struct CloseDialog {
    node: NodeRef<html::Dialog>,
    on_closed: Callback<()>,
}

impl CloseDialog {
    /// Closing it, instead of just removing it, returns the focus to where it was before.
    pub fn close(self) {
        if let Some(dialog) = self.node.try_get_untracked().flatten() {
            dialog.close();
            self.on_closed.run(());
        }
    }
}

/// A modal dialog. The browser keeps the focus inside and closes it with Escape.
#[component]
pub fn Dialog(
    #[prop(into)] title: String,
    /// Has to remove the dialog.
    #[prop(into)]
    on_closed: Callback<()>,
    children: Children,
) -> impl IntoView {
    let node = NodeRef::<html::Dialog>::new();
    let handle = CloseDialog { node, on_closed };
    provide_context(handle);
    Effect::new(move |_| {
        if let Some(dialog) = node.get() {
            // Fails if it is not on the page yet, which happens while the page is built.
            request_animation_frame(move || {
                let _ = dialog.show_modal();
            });
        }
    });
    // When somebody presses Escape. The event that follows once the browser has closed the
    // dialog comes too late: by then, the next one may already be open.
    let cancel = move |event: ev::Event| {
        event.prevent_default();
        handle.close();
    };
    view! {
        <dialog node_ref=node aria-labelledby="dialog-title" on:cancel=cancel>
            <header>
                <h2 id="dialog-title">{title}</h2>
                <IconButton glyph=Glyph::Close label="Close" on_press=move || handle.close()/>
            </header>
            {children()}
        </dialog>
    }
}

/// Asks before something that cannot simply be undone.
#[component]
pub fn Confirm<Fut>(
    #[prop(into)] title: String,
    #[prop(into)] text: String,
    label: &'static str,
    #[prop(into)] on_closed: Callback<()>,
    /// What to do. The dialog stays open and shows the problem if it fails.
    action: impl Fn() -> Fut + Copy + Send + Sync + 'static,
) -> impl IntoView
where
    Fut: Future<Output = ApiResult> + 'static,
{
    view! {
        <Dialog title on_closed>
            <ConfirmForm text label action/>
        </Dialog>
    }
}

#[component]
fn ConfirmForm<Fut>(
    text: String,
    label: &'static str,
    action: impl Fn() -> Fut + Copy + Send + Sync + 'static,
) -> impl IntoView
where
    Fut: Future<Output = ApiResult> + 'static,
{
    let dialog = expect_context::<CloseDialog>();
    let form = Form::new();
    let submit = move |event: ev::SubmitEvent| {
        event.prevent_default();
        form.submit(NothingToCheck, move |_| async move {
            action().await?;
            dialog.close();
            Ok(())
        });
    };
    view! {
        <form novalidate on:submit=submit>
            <FormError form/>
            <p>{text}</p>
            <footer>
                <button type="button" class="button" on:click=move |_| dialog.close()>
                    "Cancel"
                </button>
                <button type="submit" class="button danger" aria-disabled=move || form.busy.get().to_string()>
                    {label}
                </button>
            </footer>
        </form>
    }
}

/// For requests without input.
pub struct NothingToCheck;

impl Validate for NothingToCheck {
    fn validate(&self) -> Result<(), shared::ValidationErrors> {
        Ok(())
    }
}

// Messages -------------------------------------------------------------------------------

#[derive(Clone, PartialEq)]
struct Toast {
    key: u32,
    is_error: bool,
    text: String,
}

/// Short messages at the edge of the page, for results that have no place of their own.
#[derive(Clone, Copy)]
pub struct Toasts {
    list: RwSignal<Vec<Toast>>,
    next_key: StoredValue<u32>,
}

impl Toasts {
    pub fn new() -> Self {
        Self {
            list: RwSignal::new(Vec::new()),
            next_key: StoredValue::new(0),
        }
    }

    pub fn info(self, text: impl Into<String>) {
        let key = self.add(false, text.into());
        set_timeout(move || self.remove(key), Duration::from_secs(6));
    }

    /// Stays until it is dismissed, so that it cannot be missed.
    pub fn error(self, text: impl Into<String>) {
        self.add(true, text.into());
    }

    fn add(self, is_error: bool, text: String) -> u32 {
        let key = self.next_key.get_value();
        self.next_key.set_value(key + 1);
        self.list.update(|list| {
            list.retain(|toast| toast.text != text);
            list.push(Toast {
                key,
                is_error,
                text,
            });
        });
        key
    }

    fn remove(self, key: u32) {
        self.list
            .update(|list| list.retain(|toast| toast.key != key));
    }

    /// Runs something in the background that only has to be mentioned if it fails.
    pub fn watch(self, action: impl Future<Output = ApiResult> + 'static) {
        spawn_local(async move {
            if let Err(error) = action.await {
                self.error(error.message);
            }
        });
    }
}

#[component]
pub fn ToastList() -> impl IntoView {
    let toasts = expect_context::<Toasts>();
    view! {
        <div class="toasts" role="log" aria-label="Messages">
            <For each=move || toasts.list.get() key=|toast| toast.key let:toast>
                <div class="toast" class:error=toast.is_error>
                    <Icon glyph=if toast.is_error { Glyph::Alert } else { Glyph::Check }/>
                    <p>{toast.text}</p>
                    <IconButton glyph=Glyph::Close label="Dismiss" on_press=move || toasts.remove(toast.key)/>
                </div>
            </For>
        </div>
    }
}

// Other ----------------------------------------------------------------------------------

/// How much of something is used or done.
#[component]
pub fn Meter(
    #[prop(into)] label: String,
    #[prop(into)] value: Signal<i64>,
    max: i64,
) -> impl IntoView {
    view! {
        <progress
            aria-label=label
            // An empty file is complete from the start.
            max=max.max(1).to_string()
            value=move || (if max == 0 { 1 } else { value.get().clamp(0, max) }).to_string()
        ></progress>
    }
}

#[component]
pub fn Time(#[prop(into)] at: chrono::DateTime<chrono::Utc>) -> impl IntoView {
    view! { <time datetime=at.to_rfc3339()>{format::moment(at)}</time> }
}
