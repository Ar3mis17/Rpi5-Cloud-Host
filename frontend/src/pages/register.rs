use leptos::{ev, prelude::*};
use leptos_router::{components::A, hooks::use_location};
use shared::RegisterRequest;

use super::{PublicPage, SignedOutOnly};
use crate::{
    api::Api,
    ui::{Form, FormError, Submit, TextField},
};

#[component]
pub fn Register() -> impl IntoView {
    let api = expect_context::<Api>();
    let hash = use_location().hash;
    view! {
        <PublicPage title="Create an account">
            <SignedOutOnly>
                {move || match api.session.features() {
                    Some(features) if !features.registration_enabled => {
                        view! {
                            <p>"Registration is closed on this server. Ask its owner to create an account for you."</p>
                        }
                            .into_any()
                    }
                    _ => view! { <RegisterForm/> }.into_any(),
                }}
            </SignedOutOnly>
            <p class="links">
                <A href=move || format!("/login{}", hash.get())>"Sign in with an existing account"</A>
            </p>
        </PublicPage>
    }
}

#[component]
fn RegisterForm() -> impl IntoView {
    let api = expect_context::<Api>();
    let form = Form::new();
    let username = RwSignal::new(String::new());
    let email = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());

    let submit = move |event: ev::SubmitEvent| {
        event.prevent_default();
        let request = RegisterRequest {
            username: username.get_untracked(),
            email: email.get_untracked(),
            password: password.get_untracked(),
        };
        form.submit(request, move |request| async move {
            api.register(&request).await
        });
    };

    view! {
        <form novalidate on:submit=submit>
            <FormError form/>
            <TextField
                form
                name="username"
                label="Username"
                autocomplete="nickname"
                hint="People you share files with see this name."
                value=username
                first=true
            />
            <TextField
                form
                name="email"
                label="Email"
                kind="email"
                autocomplete="username"
                hint="You sign in with this address."
                value=email
            />
            <TextField
                form
                name="password"
                label="Password"
                kind="password"
                autocomplete="new-password"
                hint="At least 12 characters. A few random words work well."
                value=password
            />
            <Submit form label="Create account" busy_label="Creating account…"/>
        </form>
    }
}
