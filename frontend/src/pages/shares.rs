use leptos::prelude::*;
use leptos_meta::Title;
use shared::{ReceivedShareResponse, ShareResponse};

use super::{dashboard::StorageChanges, share_dialog::ShareItem};
use crate::{
    api::Api,
    format,
    ui::{Await, Empty, Glyph, Icon, IconButton, Loaded, Time, Toasts},
};

/// Everything the user shares with others, and what others share with the user.
#[component]
pub fn Shares() -> impl IntoView {
    let api = expect_context::<Api>();
    let changes = expect_context::<StorageChanges>();
    let own = Loaded::new(move || {
        changes.track();
        api.shares(None)
    });
    let received = Loaded::new(move || {
        changes.track();
        api.received_shares()
    });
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
fn Received(shares: Memo<Vec<ReceivedShareResponse>>) -> impl IntoView {
    view! {
        <Show
            when=move || !shares.with(Vec::is_empty)
            fallback=|| {
                view! {
                    <Empty glyph=Glyph::People title="Nothing yet" text="Files that others share with you appear here."/>
                }
            }
        >
            <ul class="card">
                <For each=move || shares.get() key=ReceivedShareResponse::clone let:share>
                    <ReceivedItem share/>
                </For>
            </ul>
        </Show>
    }
}

#[component]
fn ReceivedItem(share: ReceivedShareResponse) -> impl IntoView {
    let api = expect_context::<Api>();
    let toasts = expect_context::<Toasts>();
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
}

#[component]
fn Own(shares: Memo<Vec<ShareResponse>>, on_revoked: Callback<()>) -> impl IntoView {
    view! {
        <Show
            when=move || !shares.with(Vec::is_empty)
            fallback=|| {
                view! {
                    <Empty glyph=Glyph::Link title="Nothing yet" text="Use the link button next to a file to share it."/>
                }
            }
        >
            <ul class="card">
                <For each=move || shares.get() key=ShareResponse::clone let:share>
                    <li>
                        <p class="name">{share.file_name.clone()}</p>
                        <ShareItem share on_revoked/>
                    </li>
                </For>
            </ul>
        </Show>
    }
}
