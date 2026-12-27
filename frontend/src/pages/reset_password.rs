use leptos::{ev, prelude::*};
use leptos_router::{
    components::A,
    hooks::{use_location, use_navigate},
};
use shared::ResetPasswordRequest;

use super::PublicPage;
use crate::{
    api::Api,
    ui::{Form, FormError, Submit, TextField},
};

/// Opened from the link in the recovery email. The token is in the fragment, so it does
/// not end up in the logs of the server that delivers this page.
#[component]
pub fn ResetPassword() -> impl IntoView {
    let hash = use_location().hash;
    let token = move || {
        hash.get()
            .trim_start_matches('#')
            .strip_prefix("token=")
            .map(str::to_string)
    };
    view! {
        <PublicPage title="Choose a new password">
            {move || match token().filter(|token| !token.is_empty()) {
                Some(token) => view! { <NewPasswordForm token/> }.into_any(),
                None => {
                    view! { <p>"This link is incomplete. Open the link from the email again, or request a new one."</p> }
                        .into_any()
                }
            }}
            <p class="links">
                <A href="/forgot-password">"Request a new link"</A>
                <A href="/login">"Back to sign in"</A>
            </p>
        </PublicPage>
    }
}

#[component]
fn NewPasswordForm(token: String) -> impl IntoView {
    let api = expect_context::<Api>();
    let form = Form::new();
    let password = RwSignal::new(String::new());
    let navigate = StoredValue::new_local(use_navigate());

    let submit = move |event: ev::SubmitEvent| {
        event.prevent_default();
        let request = ResetPasswordRequest {
            token: token.clone(),
            new_password: password.get_untracked(),
        };
        form.submit(request, move |request| async move {
            api.reset_password(&request).await?;
            // It ended all sessions, including one in this browser.
            api.session.signed_out();
            api.session
                .set_notice("Your password has been changed. Sign in with the new one.");
            navigate.with_value(|navigate| navigate("/login", Default::default()));
            Ok(())
        });
    };

    view! {
        <form novalidate on:submit=submit>
            <FormError form/>
            <TextField
                form
                name="new_password"
                label="New password"
                kind="password"
                autocomplete="new-password"
                hint="At least 12 characters. You will be signed out everywhere."
                value=password
                first=true
            />
            <Submit form label="Change password" busy_label="Changing password…"/>
        </form>
    }
}
