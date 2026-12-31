use std::time::Duration;

use gloo_timers::future::sleep;
use leptos::{
    prelude::*,
    task::{spawn_local, spawn_local_scoped_with_cancellation},
};
use leptos_router::{
    components::{Outlet, A},
    hooks::use_location,
};
use shared::StorageQuota;

use super::{incoming::IncomingFiles, login_link, upload_list::UploadList, GoTo};
use crate::{
    api::Api,
    device, format,
    session::SessionState,
    ui::{Glyph, Icon, IconButton, Loaded, Loading, Meter, Problem, Toasts},
    uploads::Uploads,
};

/// Changes whenever something in the user's storage does. Whatever shows files or usage
/// tracks it to load again.
#[derive(Clone, Copy)]
pub struct StorageChanges(Trigger);

impl StorageChanges {
    pub fn track(self) {
        self.0.track();
    }

    pub fn notify(self) {
        self.0.notify();
    }
}

/// Frame of the pages that need a signed-in user. Nothing in it exists before the server
/// has confirmed who that is, and all of it is gone when the session ends.
#[component]
pub fn Dashboard() -> impl IntoView {
    #[derive(Clone, PartialEq)]
    enum Access {
        Loading,
        Unknown(crate::api::ApiError),
        Refused,
        Granted(i64),
    }
    let api = expect_context::<Api>();
    let toasts = expect_context::<Toasts>();
    // This has to be here and not in `Frame`: for the router, the pages inside are children
    // of this component and see only its context.
    let changes = StorageChanges(Trigger::new());
    provide_context(changes);
    provide_context(Uploads::new(
        api,
        toasts,
        Callback::new(move |()| changes.notify()),
    ));

    // Only changes when the pages have to be rebuilt, and not with the name of the user.
    let access = Memo::new(move |_| match api.session.state() {
        SessionState::Loading => Access::Loading,
        SessionState::Unknown(error) => Access::Unknown(error),
        SessionState::SignedOut => Access::Refused,
        SessionState::SignedIn(user) => Access::Granted(user.id),
    });
    let location = use_location();
    let login = move || {
        // The next one to sign in may be somebody else, who starts at their own files.
        if api.session.has_left() {
            return "/login".to_string();
        }
        let path = location.pathname.get_untracked();
        match location.search.get_untracked() {
            search if search.is_empty() => login_link(&path),
            search => login_link(&format!("{path}?{}", search.trim_start_matches('?'))),
        }
    };
    move || match access.get() {
        Access::Loading => view! { <Loading/> }.into_any(),
        Access::Unknown(error) => {
            let retry = move || spawn_local(api.load_session());
            view! {
                <main>
                    <Problem error on_retry=retry/>
                </main>
            }
            .into_any()
        }
        Access::Refused => view! { <GoTo path=login()/> }.into_any(),
        Access::Granted(_) => view! { <Frame/> }.into_any(),
    }
}

#[component]
fn Frame() -> impl IntoView {
    let api = expect_context::<Api>();
    let toasts = expect_context::<Toasts>();
    let changes = expect_context::<StorageChanges>();
    spawn_local_scoped_with_cancellation(expect_context::<Uploads>().load_unfinished());
    let incoming = expect_context::<IncomingFiles>();
    on_cleanup(move || incoming.clear());
    // An installed app stays open for days and has no button to load it again.
    device::on_return(move || spawn_local(look_for_changes(api, changes)));

    let quota = Loaded::new(move || {
        changes.track();
        api.quota()
    });
    let username = move || api.session.user().map(|user| user.username);

    view! {
        <header class="top">
            <A href="/dashboard" attr:class="brand">
                <Icon glyph=Glyph::Cloud/>
                "Ar3mis Cloud"
            </A>
            <p class="user">{username}</p>
            <IconButton glyph=Glyph::SignOut label="Sign out" on_press=move || toasts.watch(api.logout())/>
        </header>
        <div class="columns">
            <div class="side">
                <nav aria-label="Main">
                    <FilesLink/>
                    <A href="/dashboard/shared">
                        <Icon glyph=Glyph::People/>
                        "Shared"
                    </A>
                    <A href="/dashboard/trash">
                        <Icon glyph=Glyph::Trash/>
                        "Trash"
                    </A>
                    <A href="/dashboard/settings">
                        <Icon glyph=Glyph::Settings/>
                        "Settings"
                    </A>
                </nav>
                {move || quota.get().map(|quota| view! { <Usage quota/> })}
            </div>
            <main>
                <UploadList/>
                <Outlet/>
            </main>
        </div>
    }
}

/// The user may have changed something on another device.
async fn look_for_changes(api: Api, changes: StorageChanges) {
    // A phone that has just been switched on needs a moment to connect. Until then, what is on
    // the page is better than an error.
    for seconds in [0, 2, 5] {
        sleep(Duration::from_secs(seconds)).await;
        if !api.session.is_signed_in_now() {
            return;
        }
        if api.quota().await.is_ok() {
            return changes.notify();
        }
    }
}

/// Current for the top level and all folders, which `A` cannot express.
#[component]
fn FilesLink() -> impl IntoView {
    let path = use_location().pathname;
    let is_current =
        move || path.with(|path| path == "/dashboard" || path.starts_with("/dashboard/folder/"));
    view! {
        <a href="/dashboard" aria-current=move || is_current().then_some("page")>
            <Icon glyph=Glyph::Folder/>
            "My files"
        </a>
    }
}

#[component]
fn Usage(quota: StorageQuota) -> impl IntoView {
    let used = format!(
        "{} of {} used",
        format::size(quota.used_bytes),
        format::size(quota.quota_bytes)
    );
    view! {
        <div class="usage">
            <Meter label="Storage used" value=quota.used_bytes max=quota.quota_bytes/>
            <p>{used}</p>
            {(quota.trashed_bytes > 0)
                .then(|| view! { <p class="muted">{format::size(quota.trashed_bytes)} " of it in the trash"</p> })}
            {(quota.reserved_bytes > 0)
                .then(|| {
                    view! { <p class="muted">{format::size(quota.reserved_bytes)} " reserved for unfinished uploads"</p> }
                })}
        </div>
    }
}
