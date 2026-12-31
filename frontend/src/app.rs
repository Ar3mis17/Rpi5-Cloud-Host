//! The frame around all pages: shared state and routes.

use leptos::{prelude::*, task::spawn_local};
use leptos_meta::{provide_meta_context, Title};
use leptos_router::{
    components::{ParentRoute, Route, Router, Routes},
    hooks::use_location,
    path,
};

use crate::{
    api::Api,
    device,
    pages::{
        dashboard::Dashboard,
        files::{OpenedFolder, TopLevel},
        forgot_password::ForgotPassword,
        incoming::IncomingFiles,
        login::Login,
        not_found::NotFound,
        open_share::OpenShare,
        register::Register,
        reset_password::ResetPassword,
        settings::Settings,
        shares::Shares,
        trash::TrashPage,
        GoTo,
    },
    ui::{ToastList, Toasts},
};

#[component]
pub fn App() -> impl IntoView {
    provide_meta_context();
    let api = Api::new();
    provide_context(api);
    let toasts = Toasts::new();
    provide_context(toasts);

    // Asked for before anybody is signed in, because sw.js does not keep them for long.
    let incoming = IncomingFiles::new();
    provide_context(incoming);
    if device::is_opened_with_files() {
        spawn_local(incoming.load(toasts));
    }

    spawn_local(api.load_session());
    // Signing in or out in one tab applies to all of them, since they share the cookies.
    device::on_session_change(move || spawn_local(api.load_session()));

    view! {
        // The empty text counts until a page has a title of its own. Without it nothing is shown.
        <Title
            text=""
            formatter=|page: String| match page.as_str() {
                "" => "Ar3mis Cloud".to_string(),
                page => format!("{page} · Ar3mis Cloud"),
            }
        />
        <Router>
            <KeepFocus/>
            <Routes fallback=NotFound>
                <Route path=path!("/") view=|| view! { <GoTo path="/dashboard"/> }/>
                <Route path=path!("/login") view=Login/>
                <Route path=path!("/register") view=Register/>
                <Route path=path!("/forgot-password") view=ForgotPassword/>
                <Route path=path!("/reset-password") view=ResetPassword/>
                <Route path=path!("/share") view=OpenShare/>
                <ParentRoute path=path!("/dashboard") view=Dashboard>
                    <Route path=path!("") view=TopLevel/>
                    <Route path=path!("folder/:id") view=OpenedFolder/>
                    <Route path=path!("shared") view=Shares/>
                    <Route path=path!("trash") view=TrashPage/>
                    <Route path=path!("settings") view=Settings/>
                </ParentRoute>
            </Routes>
        </Router>
        <ToastList/>
    }
}

/// Opening another page removes the link that was used from the page and the focus with
/// it. Keyboard and screen reader users then continue at the heading of the new page.
#[component]
fn KeepFocus() -> impl IntoView {
    let path = use_location().pathname;
    Effect::new(move |previous: Option<String>| {
        let path = path.get();
        if previous.is_some_and(|previous| previous != path) {
            set_timeout(
                || {
                    if !device::has_focus() {
                        device::focus("h1");
                    }
                },
                std::time::Duration::from_millis(100),
            );
        }
        path
    });
}
