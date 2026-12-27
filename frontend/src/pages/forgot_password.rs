use leptos::{ev, prelude::*};
use leptos_router::components::A;
use shared::ForgotPasswordRequest;

use super::PublicPage;
use crate::{
    api::Api,
    ui::{Form, FormError, Loading, Submit, TextField},
};

#[component]
pub fn ForgotPassword() -> impl IntoView {
    let api = expect_context::<Api>();
    view! {
        <PublicPage title="Reset your password">
            {move || match api.session.features() {
                Some(features) if features.password_reset_enabled => view! { <RequestForm/> }.into_any(),
                Some(_) => {
                    view! {
                        <p>
                            "This server cannot send email, so it cannot help you by itself. Ask its owner for a reset link. They create it on the server with this command:"
                        </p>
                        <pre>"ar3mis-cloud reset-link --email <your address>"</pre>
                    }
                        .into_any()
                }
                None => view! { <Loading/> }.into_any(),
            }}
            <p class="links">
                <A href="/login">"Back to sign in"</A>
            </p>
        </PublicPage>
    }
}

#[component]
fn RequestForm() -> impl IntoView {
    let api = expect_context::<Api>();
    let form = Form::new();
    let email = RwSignal::new(String::new());
    let answer = RwSignal::new(None::<String>);

    let submit = move |event: ev::SubmitEvent| {
        event.prevent_default();
        form.submit(
            ForgotPasswordRequest {
                email: email.get_untracked(),
            },
            move |request| async move {
                answer.set(Some(api.forgot_password(&request).await?.message));
                Ok(())
            },
        );
    };

    view! {
        <form novalidate on:submit=submit>
            <FormError form/>
            <div role="status">
                {move || answer.get().map(|answer| view! { <p class="notice success">{answer}</p> })}
            </div>
            <p>"Enter the address you sign in with. We send a link to it with which you can choose a new password."</p>
            <TextField form name="email" label="Email" kind="email" autocomplete="username" value=email first=true/>
            <Submit form label="Send reset link" busy_label="Sending…"/>
        </form>
    }
}
