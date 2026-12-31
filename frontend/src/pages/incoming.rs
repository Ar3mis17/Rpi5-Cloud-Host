//! Files that the user has shared with the installed app from another one, for example photos.
//!
//! They wait on the page until the user has opened the right folder and agreed. That is not only
//! about the folder: any website can send files to the address that receives them, see sw.js.

use leptos::prelude::*;
use send_wrapper::SendWrapper;
use web_sys::File;

use crate::{
    device, format,
    ui::{Loading, Toasts},
    uploads::Uploads,
};

/// More names would only be a wall of text.
const NAMES_SHOWN: usize = 3;

#[derive(Clone)]
enum State {
    Nothing,
    /// The browser is still reading them, which takes a moment for long videos.
    Arriving,
    Waiting(SendWrapper<Vec<File>>),
}

#[derive(Clone, Copy)]
pub struct IncomingFiles(RwSignal<State>);

impl IncomingFiles {
    pub fn new() -> Self {
        Self(RwSignal::new(State::Nothing))
    }

    /// Takes over the files that the app was opened with.
    pub async fn load(self, toasts: Toasts) {
        self.0.set(State::Arriving);
        let files = device::shared_files().await;
        // The user may have signed out in the meantime.
        if !self
            .0
            .with_untracked(|state| matches!(state, State::Arriving))
        {
            return;
        }
        if files.is_empty() {
            self.clear();
            toasts.error("The shared files did not arrive. Please share them again.");
        } else {
            self.0.set(State::Waiting(SendWrapper::new(files)));
        }
    }

    /// Whoever signs in next must not see them.
    pub fn clear(self) {
        self.0.set(State::Nothing);
    }
}

/// Asks what to do with the files, if there are any.
#[component]
pub fn Incoming(
    /// The folder that is open.
    folder: Signal<Option<i64>>,
    #[prop(into)] folder_name: Signal<String>,
) -> impl IntoView {
    let IncomingFiles(state) = expect_context::<IncomingFiles>();
    let uploads = expect_context::<Uploads>();
    let finish = move || {
        state.set(State::Nothing);
        // The button that had the focus is gone.
        device::focus("h1");
    };
    move || match state.get() {
        State::Nothing => ().into_any(),
        State::Arriving => view! { <Loading/> }.into_any(),
        State::Waiting(files) => {
            let title = format!(
                "{} to upload",
                format::count(files.len() as i64, "file", "files")
            );
            let description = describe(&files);
            let upload = move |_| {
                uploads.add(files.to_vec(), folder.get_untracked());
                finish();
            };
            view! {
                <section class="card" aria-labelledby="incoming-title">
                    <h2 id="incoming-title">{title}</h2>
                    <p class="name">{description}</p>
                    <p class="muted">"To put them somewhere else, open that folder first."</p>
                    <footer>
                        <button type="button" class="button" on:click=move |_| finish()>
                            "Discard"
                        </button>
                        <button type="button" class="button primary" on:click=upload>
                            {move || format!("Upload to {}", folder_name.get())}
                        </button>
                    </footer>
                </section>
            }
            .into_any()
        }
    }
}

fn describe(files: &[File]) -> String {
    let names: Vec<_> = files.iter().take(NAMES_SHOWN).map(File::name).collect();
    let more = match files.len() - names.len() {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    let bytes = files.iter().map(|file| file.size() as i64).sum();
    // The number and the unit stay together at the end of a line.
    let size = format::size(bytes).replace(' ', "\u{a0}");
    format!("{}{more} · {size}", names.join(", "))
}
