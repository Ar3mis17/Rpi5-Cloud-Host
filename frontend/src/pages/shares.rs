use leptos::prelude::*;
use leptos_meta::Title;
use shared::{ReceivedShareResponse, ShareResponse};

use super::share_dialog::ShareItem;
use crate::{
    api::Api,
    format,
    ui::{Await, Empty, Glyph, Icon, IconButton, Loaded, Time, Toasts},
};

/// Everything the user shares with others, and what others share with the user.
#[component]
pub fn Shares() -> impl IntoView {
    let api = expect_context::<Api>();
    let own = Loaded::new(move || api.shares(None));
    let received = Loaded::new(move || api.received_shares());
    view! {
        <Title text="Shared"/>
        <h1 tabindex="-1">"Shared"</h1>
        <section aria-labelledby="received-title">
            <h2 id="received-title">"Shared with you"</h2>
            <Await data=received let:shares>
                <Received shares/>
            </Await>
        </section>
        <section aria-labelledby="own-title">
            <h2 id="own-title">"Shared by you"</h2>
            <Await data=own let:shares>
                <Own shares on_revoked=Callback::new(move |()| own.reload())/>
            </Await>
        </section>
    }
}

#[component]
fn Received(shares: Vec<ReceivedShareResponse>) -> impl IntoView {
    let api = expect_context::<Api>();
    let toasts = expect_context::<Toasts>();
    if shares.is_empty() {
        return view! {
            <Empty glyph=Glyph::People title="Nothing yet" text="Files that others share with you appear here."/>
        }
        .into_any();
    }
    let items = shares
        .into_iter()
        .map(|share| {
            let label = format!("Download {}", share.file_name);
            let token = StoredValue::new(share.share_token);
            let download =
                move || toasts.watch(async move { api.download_share(&token.get_value()).await });
            view! {
                <li class="received">
                    <Icon glyph=Glyph::File/>
                    <div class="description">
                        <p class="name">{share.file_name}</p>
                        <p class="muted">
                            {format::size(share.size_bytes)} " · from " {share.owner_username}
                            {share.expires_at.map(|at| view! { " · until " <Time at/> })}
                        </p>
                    </div>
                    <IconButton glyph=Glyph::Download label on_press=download/>
                </li>
            }
        })
        .collect_view();
    view! { <ul class="card">{items}</ul> }.into_any()
}

#[component]
fn Own(shares: Vec<ShareResponse>, on_revoked: Callback<()>) -> impl IntoView {
    if shares.is_empty() {
        return view! {
            <Empty glyph=Glyph::Link title="Nothing yet" text="Use the link button next to a file to share it."/>
        }
        .into_any();
    }
    let items = shares
        .into_iter()
        .map(|share| {
            view! {
                <li>
                    <p class="name">{share.file_name.clone()}</p>
                    <ShareItem share on_revoked/>
                </li>
            }
        })
        .collect_view();
    view! { <ul class="card">{items}</ul> }.into_any()
}
