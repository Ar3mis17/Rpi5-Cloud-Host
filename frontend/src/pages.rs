//! One module per page, plus the parts that only one of them uses.

pub mod dashboard;
pub mod file_dialogs;
pub mod files;
pub mod forgot_password;
pub mod incoming;
pub mod login;
pub mod not_found;
pub mod open_share;
pub mod register;
pub mod reset_password;
pub mod settings;
pub mod share_dialog;
pub mod shares;
pub mod trash;
pub mod upload_list;

use leptos::prelude::*;
use leptos_meta::Title;
use leptos_router::{
    components::Redirect,
    hooks::{use_location, use_query_map},
    NavigateOptions,
};
use shared::PaginatedResponse;

use crate::{
    api::Api,
    format,
    session::SessionState,
    ui::{Glyph, Icon, Loading, Pager, Problem},
};

/// Frame of the pages that can be used without being signed in.
#[component]
fn PublicPage(title: &'static str, children: Children) -> impl IntoView {
    view! {
        <Title text=title/>
        <main class="public">
            <p class="brand">
                <Icon glyph=Glyph::Cloud/>
                "Ar3mis Cloud"
            </p>
            <p class="tagline">"Self-hosted cloud storage"</p>
            <section class="card">
                <h1 tabindex="-1">{title}</h1>
                {children()}
            </section>
        </main>
    }
}

/// Shows a form only to people who are not signed in. Everyone else goes on to where they
/// wanted to go.
#[component]
fn SignedOutOnly<V>(children: TypedChildrenFn<V>) -> impl IntoView
where
    V: IntoView + 'static,
{
    let api = expect_context::<Api>();
    let hash = use_location().hash;
    let children = children.into_inner();
    move || match api.session.state() {
        SessionState::Loading => view! { <Loading/> }.into_any(),
        SessionState::Unknown(error) => {
            let retry = move || leptos::task::spawn_local(api.load_session());
            view! { <Problem error on_retry=retry/> }.into_any()
        }
        SessionState::SignedOut => children().into_any(),
        SessionState::SignedIn(_) => {
            view! { <GoTo path=destination(&hash.get_untracked())/> }.into_any()
        }
    }
}

/// Opens another page instead of this one, so that "back" does not lead here again.
#[component]
pub fn GoTo(#[prop(into)] path: String) -> impl IntoView {
    view! { <Redirect path options=NavigateOptions { replace: true, ..Default::default() }/> }
}

/// One page of a long list with links to the others, or `fallback` if there is nothing.
#[component]
fn PageOf<T>(
    page: Memo<PaginatedResponse<T>>,
    /// The address of the first page.
    #[prop(into)]
    path: Signal<String>,
    #[prop(into)] fallback: ViewFn,
    children: ChildrenFn,
) -> impl IntoView
where
    T: Clone + PartialEq + Send + Sync + 'static,
{
    #[derive(Clone, Copy, PartialEq)]
    enum Content {
        Items,
        Nothing,
        /// Everything on the last page was moved or deleted. This is the last one now.
        TooFar(i64),
    }
    let content = Memo::new(move |_| {
        page.with(|page| match page.items.is_empty() {
            false => Content::Items,
            true if page.page > 1 => Content::TooFar(page.total_pages.max(1)),
            true => Content::Nothing,
        })
    });
    let pager = move || {
        page.with(|page| {
            view! {
                <Pager
                    path=path.get()
                    page=page.page
                    total_pages=page.total_pages
                    summary=format::count(page.total, "item", "items")
                />
            }
        })
    };
    move || match content.get() {
        Content::Items => view! { {children()} {pager} }.into_any(),
        Content::Nothing => fallback.run().into_any(),
        Content::TooFar(last) => {
            view! { <GoTo path=format!("{}?page={last}", path.get_untracked())/> }.into_any()
        }
    }
}

/// The page of a long list that the address asks for.
fn current_page() -> Memo<i64> {
    let query = use_query_map();
    Memo::new(move |_| {
        query
            .with(|query| query.get("page"))
            .and_then(|page| page.parse().ok())
            .filter(|page| *page >= 1)
            .unwrap_or(1)
    })
}

/// The part of the address after the `#`, where links have their secret. The router changes
/// the address before it removes the old page, and what is there then belongs to the new one.
fn own_fragment() -> Memo<String> {
    let location = use_location();
    let path = location.pathname.get_untracked();
    Memo::new(move |last: Option<&String>| match last {
        Some(last) if location.pathname.with(|now| *now != path) => last.clone(),
        _ => location
            .hash
            .with(|hash| hash.trim_start_matches('#').to_string()),
    })
}

/// The address of a folder in this app.
fn folder_path(folder: Option<i64>) -> String {
    match folder {
        Some(id) => format!("/dashboard/folder/{id}"),
        None => "/dashboard".into(),
    }
}

/// Link to the sign-in page that leads back to where the user is now. The way back is in
/// the fragment, which browsers do not send to any server: it may contain the secret of a
/// share link.
fn login_link(back: &str) -> String {
    format!("/login#next={}", js_sys::encode_uri_component(back))
}

/// The page to open after signing in, taken from the fragment that [`login_link`] wrote.
fn destination(hash: &str) -> String {
    hash.trim_start_matches('#')
        .strip_prefix("next=")
        .and_then(|encoded| js_sys::decode_uri_component(encoded).ok())
        .map(String::from)
        .filter(|path| is_own_page(path))
        .unwrap_or_else(|| "/dashboard".into())
}

/// Only paths of this app. A link could otherwise use our sign-in page to lead people to
/// a different website.
fn is_own_page(path: &str) -> bool {
    path.starts_with('/') && !path.starts_with("//") && !path.contains(['\\', '\r', '\n', '\t'])
}

#[cfg(test)]
mod tests {
    use super::is_own_page;

    #[test]
    fn only_pages_of_this_app_are_opened_after_signing_in() {
        for ok in ["/dashboard", "/dashboard/folder/7?page=2", "/share#token"] {
            assert!(is_own_page(ok), "{ok}");
        }
        for bad in [
            "",
            "https://example.com",
            "//example.com",
            "/\\example.com",
            "/\t/example.com",
            "javascript:x",
        ] {
            assert!(!is_own_page(bad), "{bad}");
        }
    }
}
