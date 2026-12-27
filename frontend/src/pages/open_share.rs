use leptos::prelude::*;
use leptos_router::{components::A, hooks::use_location};
use shared::{error_code, ShareAccess, SharedFileResponse};

use super::{login_link, PublicPage};
use crate::{
    api::{Api, ApiError},
    format,
    session::SessionState,
    ui::{Glyph, Icon, Loaded, Loading, Problem, Time, Toasts},
};

/// What people see who open a share link. The secret part of the link is in the fragment,
/// so only the API ever receives it.
#[component]
pub fn OpenShare() -> impl IntoView {
    let hash = use_location().hash;
    let token = Memo::new(move |_| hash.get().trim_start_matches('#').to_string());
    view! {
        <PublicPage title="Shared file">
            {move || match token.get() {
                token if token.is_empty() => {
                    view! { <p>"This link is incomplete. Copy the whole link and open it again."</p> }.into_any()
                }
                token => view! { <SharedFile token/> }.into_any(),
            }}
        </PublicPage>
    }
}

#[component]
fn SharedFile(token: String) -> impl IntoView {
    let api = expect_context::<Api>();
    let token = StoredValue::new(token);
    // Whether somebody is signed in decides about what is shown.
    let session_is_known = Memo::new(move |_| api.session.state() != SessionState::Loading);
    let user_id = Memo::new(move |_| api.session.user().map(|user| user.id));
    let file = Loaded::new(move || {
        user_id.track();
        let wait = !session_is_known.get();
        let token = token.get_value();
        async move {
            if wait {
                std::future::pending::<()>().await;
            }
            api.open_share(&token).await
        }
    });
    move || match (file.get(), file.error()) {
        (Some(file), _) => view! { <FileDetails file token/> }.into_any(),
        (None, Some(error)) => {
            view! { <Refused error token on_retry=move || file.reload()/> }.into_any()
        }
        (None, None) => view! { <Loading/> }.into_any(),
    }
}

#[component]
fn FileDetails(file: SharedFileResponse, token: StoredValue<String>) -> impl IntoView {
    let api = expect_context::<Api>();
    let toasts = expect_context::<Toasts>();
    let download =
        move |_| toasts.watch(async move { api.download_share(&token.get_value()).await });
    view! {
        <div class="shared-file">
            <Icon glyph=Glyph::File/>
            <p class="name">{file.file_name}</p>
            <p>
                {format::size(file.size_bytes)} " · shared by " {file.owner_username}
                {match file.access {
                    ShareAccess::Recipient => " with you",
                    ShareAccess::Public => "",
                }}
            </p>
            {file.expires_at.map(|at| view! { <p class="muted">"Available until " <Time at/></p> })}
            <button type="button" class="button primary" on:click=download>
                <Icon glyph=Glyph::Download/>
                "Download"
            </button>
            {file
                .checksum
                .map(|checksum| {
                    view! {
                        <details>
                            <summary>"Check the download"</summary>
                            <p>"The SHA-256 checksum of the file is:"</p>
                            <pre>{checksum}</pre>
                        </details>
                    }
                })}
        </div>
    }
}

#[component]
fn Refused(
    error: ApiError,
    token: StoredValue<String>,
    #[prop(into)] on_retry: Callback<()>,
) -> impl IntoView {
    let api = expect_context::<Api>();
    let toasts = expect_context::<Toasts>();
    let sign_in = move || login_link(&format!("/share#{}", token.get_value()));
    match error.code.as_str() {
        error_code::SHARE_LOGIN_REQUIRED => view! {
            <p>{error.message}</p>
            <A href=sign_in attr:class="button primary">
                "Sign in"
            </A>
        }
        .into_any(),
        error_code::SHARE_WRONG_RECIPIENT => {
            let user = api
                .session
                .user()
                .map(|user| user.email)
                .unwrap_or_default();
            view! {
                <p>{error.message}</p>
                <p class="muted">"You are signed in as " {user} "."</p>
                <button type="button" class="button" on:click=move |_| toasts.watch(api.logout())>
                    "Sign out"
                </button>
            }
            .into_any()
        }
        error_code::SHARE_NOT_FOUND | error_code::SHARE_EXPIRED => {
            view! { <p>{error.message} " Ask the person who sent it to you for a new one."</p> }
                .into_any()
        }
        _ => view! { <Problem error on_retry/> }.into_any(),
    }
}
