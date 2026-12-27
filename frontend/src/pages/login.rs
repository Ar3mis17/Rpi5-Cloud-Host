use leptos::{ev, prelude::*};
use leptos_router::{components::A, hooks::use_location};
use shared::LoginRequest;

use super::{PublicPage, SignedOutOnly};
use crate::{
    api::Api,
    ui::{Form, FormError, Submit, TextField},
};

#[component]
pub fn Login() -> impl IntoView {
    view! {
        <PublicPage title="Sign in">
            <SignedOutOnly>
                <LoginForm/>
            </SignedOutOnly>
        </PublicPage>
    }
}

#[component]
fn LoginForm() -> impl IntoView {
    let api = expect_context::<Api>();
    let form = Form::new();
    let email = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let remember_me = RwSignal::new(false);

    let submit = move |event: ev::SubmitEvent| {
        event.prevent_default();
        let request = LoginRequest {
            email: email.get_untracked(),
            password: password.get_untracked(),
            remember_me: remember_me.get_untracked(),
        };
        form.submit(
            request,
            move |request| async move { api.login(&request).await },
        );
    };
    // Keeps the page to return to when changing over to one of the other forms.
    let hash = use_location().hash;
    let with_return = move |path: &'static str| move || format!("{path}{}", hash.get());
    let features = move || api.session.features();

    view! {
        <form novalidate on:submit=submit>
            {move || api.session.notice().map(|notice| view! { <p class="notice" role="status">{notice}</p> })}
            <FormError form/>
            <TextField form name="email" label="Email" kind="email" autocomplete="username" value=email first=true/>
            <TextField form name="password" label="Password" kind="password" autocomplete="current-password" value=password/>
            <label class="check">
                <input type="checkbox" name="remember_me" bind:checked=remember_me/>
                "Keep me signed in"
            </label>
            <Submit form label="Sign in" busy_label="Signing in…"/>
        </form>
        <p class="links">
            {move || {
                features()
                    .is_some_and(|features| features.registration_enabled)
                    .then(|| view! { <A href=with_return("/register")>"Create an account"</A> })
            }}
            <A href=with_return("/forgot-password")>"Forgot your password?"</A>
        </p>
    }
}
