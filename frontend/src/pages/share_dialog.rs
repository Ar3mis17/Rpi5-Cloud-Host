use chrono::{DateTime, Duration, Utc};
use leptos::{ev, html, prelude::*};
use shared::{CreateShareRequest, FileEntry, ShareAccess, SharePermission, ShareResponse};

use super::dashboard::StorageChanges;
use crate::{
    api::Api,
    device,
    ui::{
        Await, Dialog, Form, FormError, Glyph, IconButton, Loaded, Submit, TextField, Time, Toasts,
    },
};

/// The link that people open to get to a shared file.
pub fn share_link(token: &str) -> String {
    device::address_of(&format!("/share#{token}"))
}

#[component]
pub fn ShareDialog(entry: FileEntry, #[prop(into)] on_closed: Callback<()>) -> impl IntoView {
    let api = expect_context::<Api>();
    let changes = expect_context::<StorageChanges>();
    let shares = Loaded::new(move || api.shares(Some(entry.id)));
    let changed = Callback::new(move |()| {
        shares.reload();
        changes.notify();
    });
    view! {
        <Dialog title=format!("Share \"{}\"", entry.name) on_closed>
            <ShareForm file_id=entry.id on_shared=changed/>
            <section class="existing-shares">
                <h3>"Who has access"</h3>
                <Await data=shares let:shares>
                    {if shares.is_empty() {
                        view! { <p class="muted">"Only you."</p> }.into_any()
                    } else {
                        view! {
                            <ul>
                                {shares
                                    .into_iter()
                                    .map(|share| view! { <li><ShareItem share on_revoked=changed/></li> })
                                    .collect_view()}
                            </ul>
                        }
                            .into_any()
                    }}
                </Await>
            </section>
        </Dialog>
    }
}

#[component]
fn ShareForm(file_id: i64, on_shared: Callback<()>) -> impl IntoView {
    let api = expect_context::<Api>();
    let form = Form::new();
    let is_public = RwSignal::new(false);
    let email = RwSignal::new(String::new());
    let period = RwSignal::new("7".to_string());
    let custom_end = RwSignal::new(String::new());
    let created = RwSignal::new(None::<ShareResponse>);

    let submit = move |event: ev::SubmitEvent| {
        event.prevent_default();
        created.set(None);
        let expires_at = match period.get_untracked().as_str() {
            "never" => None,
            "custom" => match local_time(&custom_end.get_untracked()) {
                Some(end) => Some(end),
                None => {
                    form.fail(field_error("expires_at", "Choose a date and time."));
                    return;
                }
            },
            days => Some(Utc::now() + Duration::days(days.parse().unwrap_or(7))),
        };
        let (access, recipient_email) = match is_public.get_untracked() {
            true => (ShareAccess::Public, None),
            false => (ShareAccess::Recipient, Some(email.get_untracked())),
        };
        let request = CreateShareRequest {
            file_id,
            access,
            recipient_email,
            permissions: SharePermission::Read,
            expires_at,
        };
        form.submit(request, move |request| async move {
            created.set(Some(api.create_share(&request).await?));
            email.set(String::new());
            on_shared.run(());
            Ok(())
        });
    };
    view! {
        <form novalidate on:submit=submit>
            <FormError form/>
            <fieldset>
                <legend>"Who can download this file?"</legend>
                <label class="check">
                    <input
                        type="radio"
                        name="access"
                        value="recipient"
                        checked=true
                        on:change=move |_| is_public.set(false)
                    />
                    <span>
                        "One person"
                        <span class="hint">"They have to sign in with their account on this server."</span>
                    </span>
                </label>
                <label class="check">
                    <input type="radio" name="access" value="public" on:change=move |_| is_public.set(true)/>
                    <span>
                        "Anyone with the link"
                        <span class="hint">"No account is needed. The link can be passed on."</span>
                    </span>
                </label>
            </fieldset>
            <Show when=move || !is_public.get()>
                <TextField form name="recipient_email" label="Their email address" kind="email" value=email/>
            </Show>
            <div class="field">
                <label for="period">"Access ends"</label>
                <select id="period" bind:value=period>
                    <option value="1">"after 1 day"</option>
                    <option value="7" selected>"after 7 days"</option>
                    <option value="30">"after 30 days"</option>
                    <option value="custom">"at a certain time"</option>
                    <option value="never">"when I end it"</option>
                </select>
            </div>
            <Show when=move || period.with(|period| period == "custom")>
                <TextField form name="expires_at" label="Date and time" kind="datetime-local" value=custom_end/>
            </Show>
            <footer>
                <Submit form label="Share" busy_label="Sharing…"/>
            </footer>
        </form>
        <div role="status">
            {move || {
                created
                    .get()
                    .map(|share| {
                        view! {
                            <p class="notice success">"Shared. Send this link:"</p>
                            <LinkField token=share.share_token/>
                        }
                    })
            }}
        </div>
    }
}

fn field_error(field: &str, message: &str) -> crate::api::ApiError {
    let mut errors = shared::ValidationErrors::new();
    errors.check(field, Err(message.into()));
    errors.into()
}

/// Reads the value of a date and time field, which is in the time zone of the browser.
fn local_time(text: &str) -> Option<DateTime<Utc>> {
    let milliseconds = js_sys::Date::new(&text.into()).get_time();
    if text.is_empty() || milliseconds.is_nan() {
        return None;
    }
    DateTime::from_timestamp_millis(milliseconds as i64)
}

/// A link that can be copied, by hand as well if the browser does not allow the button.
#[component]
fn LinkField(token: String) -> impl IntoView {
    let toasts = expect_context::<Toasts>();
    let link = share_link(&token);
    let input = NodeRef::<html::Input>::new();
    let copy = {
        let link = link.clone();
        move || {
            let link = link.clone();
            leptos::task::spawn_local(async move {
                if device::copy_to_clipboard(&link).await {
                    toasts.info("Link copied.");
                } else {
                    if let Some(input) = input.try_get_untracked().flatten() {
                        let _ = input.focus();
                        input.select();
                    }
                    toasts.error("Your browser does not allow this page to copy. The link is selected, copy it by hand.");
                }
            });
        }
    };
    view! {
        <div class="link-field">
            <input node_ref=input type="text" readonly value=link aria-label="Share link"/>
            <IconButton glyph=Glyph::Copy label="Copy link" on_press=copy/>
        </div>
    }
}

/// One share with its link and the button that ends it.
#[component]
pub fn ShareItem(share: ShareResponse, on_revoked: Callback<()>) -> impl IntoView {
    let api = expect_context::<Api>();
    let toasts = expect_context::<Toasts>();
    let form = Form::new();
    let who = match &share.recipient_email {
        Some(email) => email.clone(),
        None => "Anyone with the link".into(),
    };
    let label = format!("End access for {who}");
    let is_expired = share.is_expired;
    let revoke = move |_| {
        form.submit(crate::ui::NothingToCheck, move |_| async move {
            api.revoke_share(share.id).await?;
            toasts.info("The link no longer works.");
            on_revoked.run(());
            Ok(())
        });
    };
    view! {
        <div class="share">
            <p>
                <strong>{who}</strong>
                <span class="muted">
                    {match share.expires_at {
                        Some(at) if is_expired => view! { " · Expired on " <Time at/> }.into_any(),
                        Some(at) => view! { " · Until " <Time at/> }.into_any(),
                        None => " · Until you end it".into_any(),
                    }}
                </span>
            </p>
            {(!is_expired).then(|| view! { <LinkField token=share.share_token/> })}
            <FormError form/>
            <button type="button" class="button danger" aria-label=label on:click=revoke>
                {if is_expired { "Remove" } else { "End access" }}
            </button>
        </div>
    }
}
