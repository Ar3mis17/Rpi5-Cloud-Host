use leptos::prelude::*;
use leptos_router::components::A;

use super::PublicPage;

#[component]
pub fn NotFound() -> impl IntoView {
    view! {
        <PublicPage title="Page not found">
            <p>"There is nothing at this address."</p>
            <p class="links">
                <A href="/dashboard">"Go to your files"</A>
            </p>
        </PublicPage>
    }
}
