use leptos::{ev, prelude::*};
use leptos_meta::Title;
use shared::{ChangePasswordRequest, SessionResponse, UpdateProfileRequest};

use crate::{
    api::Api,
    device,
    ui::{Await, Form, FormError, Loaded, Submit, TextField, Time, Toasts},
};

#[component]
pub fn Settings() -> impl IntoView {
    view! {
        <Title text="Settings"/>
        <h1 tabindex="-1">"Settings"</h1>
        <ProfileForm/>
        <PasswordForm/>
        <Sessions/>
        <Show when=device::is_secure>
            <Install/>
        </Show>
    }
}

#[component]
fn ProfileForm() -> impl IntoView {
    let api = expect_context::<Api>();
    let toasts = expect_context::<Toasts>();
    let form = Form::new();
    let user = untrack(|| api.session.user());
    let username = RwSignal::new(
        user.as_ref()
            .map(|user| user.username.clone())
            .unwrap_or_default(),
    );
    let email = RwSignal::new(user.map(|user| user.email).unwrap_or_default());
    let password = RwSignal::new(String::new());
    let email_is_changed = Memo::new(move |_| {
        let current = api.session.user().map(|user| user.email);
        email
            .with(|email| current.is_none_or(|current| !current.eq_ignore_ascii_case(email.trim())))
    });

    let submit = move |event: ev::SubmitEvent| {
        event.prevent_default();
        let request = UpdateProfileRequest {
            username: Some(username.get_untracked()),
            email: Some(email.get_untracked()),
            current_password: email_is_changed
                .get_untracked()
                .then(|| password.get_untracked()),
        };
        form.submit(request, move |request| async move {
            api.update_profile(&request).await?;
            password.set(String::new());
            toasts.info("Your account has been updated.");
            Ok(())
        });
    };
    view! {
        <section class="card" aria-labelledby="profile-title">
            <h2 id="profile-title">"Account"</h2>
            <form novalidate on:submit=submit>
                <FormError form/>
                <TextField form name="username" label="Username" autocomplete="nickname" value=username/>
                <TextField form name="email" label="Email" kind="email" autocomplete="username" value=email/>
                <Show when=move || email_is_changed.get()>
                    <TextField
                        form
                        name="current_password"
                        label="Password"
                        kind="password"
                        autocomplete="current-password"
                        hint="Needed to change the address you sign in with."
                        value=password
                    />
                </Show>
                <footer>
                    <Submit form label="Save" busy_label="Saving…"/>
                </footer>
            </form>
        </section>
    }
}

#[component]
fn PasswordForm() -> impl IntoView {
    let api = expect_context::<Api>();
    let toasts = expect_context::<Toasts>();
    let form = Form::new();
    let current = RwSignal::new(String::new());
    let new = RwSignal::new(String::new());
    let submit = move |event: ev::SubmitEvent| {
        event.prevent_default();
        let request = ChangePasswordRequest {
            current_password: current.get_untracked(),
            new_password: new.get_untracked(),
        };
        form.submit(request, move |request| async move {
            api.change_password(&request).await?;
            current.set(String::new());
            new.set(String::new());
            toasts.info("Your password has been changed. All other devices are signed out.");
            Ok(())
        });
    };
    view! {
        <section class="card" aria-labelledby="password-title">
            <h2 id="password-title">"Password"</h2>
            <form novalidate on:submit=submit>
                <FormError form/>
                <TextField
                    form
                    name="old_password"
                    reported_as="current_password"
                    label="Current password"
                    kind="password"
                    autocomplete="current-password"
                    value=current
                />
                <TextField
                    form
                    name="new_password"
                    label="New password"
                    kind="password"
                    autocomplete="new-password"
                    hint="At least 12 characters. Other devices have to sign in again."
                    value=new
                />
                <footer>
                    <Submit form label="Change password" busy_label="Changing password…"/>
                </footer>
            </form>
        </section>
    }
}

/// Where the user is signed in, and a way to end that from here.
#[component]
fn Sessions() -> impl IntoView {
    let api = expect_context::<Api>();
    let toasts = expect_context::<Toasts>();
    let sessions = Loaded::new(move || api.sessions());
    let has_others =
        move || sessions.with(|sessions| sessions.is_some_and(|sessions| sessions.len() > 1));
    let end_others = move |_| {
        toasts.watch(async move {
            api.revoke_other_sessions().await?;
            toasts.info("All other devices are signed out.");
            sessions.reload();
            Ok(())
        });
    };
    let end = Callback::new(move |id: i64| {
        toasts.watch(async move {
            api.revoke_session(id).await?;
            toasts.info("The device is signed out.");
            sessions.reload();
            Ok(())
        });
    });
    view! {
        <section class="card" aria-labelledby="sessions-title">
            <h2 id="sessions-title">"Where you are signed in"</h2>
            <Await data=sessions let:sessions>
                <ul>
                    <For each=move || sessions.get() key=SessionResponse::clone let:session>
                        <SessionItem session end/>
                    </For>
                </ul>
            </Await>
            <Show when=has_others>
                <footer>
                    <button type="button" class="button danger" on:click=end_others>
                        "Sign out all other devices"
                    </button>
                </footer>
            </Show>
        </section>
    }
}

#[component]
fn SessionItem(session: SessionResponse, end: Callback<i64>) -> impl IntoView {
    let device = session
        .device_name
        .unwrap_or_else(|| "Unknown device".into());
    let label = format!("Sign out {device}");
    view! {
        <li class="session">
            <div class="description">
                <p class="name">
                    {device} {session.is_current.then(|| view! { <span class="badge">"This device"</span> })}
                </p>
                <p class="muted">
                    {session.ip_address.map(|address| format!("{address} · "))} "last active " <Time at=session.last_used_at/>
                </p>
            </div>
            {(!session.is_current)
                .then(|| {
                    view! {
                        <button type="button" class="button" aria-label=label on:click=move |_| end.run(session.id)>
                            "Sign out"
                        </button>
                    }
                })}
        </li>
    }
}

/// Not every browser can install the app, and only some let a page ask for it.
#[component]
fn Install() -> impl IntoView {
    let is_installed = RwSignal::new(device::is_installed());
    let can_install = RwSignal::new(device::can_install());
    let done = window_event_listener_untyped("appinstalled", move |_| is_installed.set(true));
    // The offer may also come later. boot.js hears about it first and keeps it.
    let offer =
        window_event_listener_untyped("beforeinstallprompt", move |_| can_install.set(true));
    on_cleanup(move || {
        done.remove();
        offer.remove();
    });
    let install = move |_| {
        can_install.set(false);
        device::install();
    };
    let action = move || {
        if is_installed.get() {
            view! { <p>"The app is installed on this device."</p> }.into_any()
        } else if can_install.get() {
            view! {
                <footer>
                    <button type="button" class="button primary" on:click=install>
                        "Install"
                    </button>
                </footer>
            }
            .into_any()
        } else {
            view! {
                <p class="muted">
                    "Open the menu of your browser and choose \"Install\" or \"Add to Home screen\". If there is no such entry, try Chrome or Edge. On an iPhone or iPad, open this page in Safari, tap Share and choose \"Add to Home Screen\"."
                </p>
            }
            .into_any()
        }
    };
    view! {
        <section class="card" aria-labelledby="install-title">
            <h2 id="install-title">"App for this device"</h2>
            <p>
                "Installed as an app, your cloud has its own icon and window. On Android, it is also in the Share menu of other apps, so that you can send photos and files here."
            </p>
            {action}
        </section>
    }
}
