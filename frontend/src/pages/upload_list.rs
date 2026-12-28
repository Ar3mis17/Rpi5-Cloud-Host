use leptos::{html, prelude::*};
use web_sys::File;

use crate::{
    format,
    ui::{Glyph, Icon, IconButton, Meter},
    uploads::{Phase, Upload, Uploads},
};

/// All uploads with their progress. Nothing is shown if there are none.
#[component]
pub fn UploadList() -> impl IntoView {
    let uploads = expect_context::<Uploads>();
    let stored = move || {
        uploads
            .list()
            .iter()
            .filter(|upload| upload.phase.get() == Phase::Stored)
            .count()
    };
    let summary = move || {
        let total = uploads.list().len();
        match stored() {
            stored if stored == total => {
                format!(
                    "{} stored on the server",
                    format::count(total as i64, "file", "files")
                )
            }
            stored => format!(
                "{stored} of {} stored on the server",
                format::count(total as i64, "file", "files")
            ),
        }
    };
    view! {
        <Show when=move || !uploads.is_empty()>
            <section class="card uploads" aria-labelledby="uploads-title">
                <header>
                    <h2 id="uploads-title">"Uploads"</h2>
                    <p role="status">{summary}</p>
                    <Show when=move || { stored() > 0 }>
                        <button type="button" class="button" on:click=move |_| uploads.clear_stored()>
                            "Clear finished"
                        </button>
                    </Show>
                </header>
                <ul>
                    <For each=move || uploads.list() key=|upload| upload.key let:upload>
                        <UploadRow upload/>
                    </For>
                </ul>
            </section>
        </Show>
    }
}

#[component]
fn UploadRow(upload: Upload) -> impl IntoView {
    let uploads = expect_context::<Uploads>();
    let Upload {
        name,
        size,
        phase,
        received,
        ..
    } = upload.clone();
    let explanation = {
        let (phase, received) = (phase.clone(), received.clone());
        move || {
            let progress = format!("{} of {}", format::size(received.get()), format::size(size));
            match phase.get() {
                Phase::Waiting => "Waiting for its turn".to_string(),
                Phase::Sending => progress,
                Phase::Reconnecting => format!("{progress} · Connection lost, trying again…"),
                Phase::Comparing => "Comparing the file with what the server has…".into(),
                Phase::Finishing => "Storing the file…".into(),
                Phase::Paused => format!("{progress} · Paused"),
                Phase::NeedsFile => format!("{progress} · Choose the file again to continue"),
                Phase::NameTaken => "There already is an item with this name in the folder.".into(),
                Phase::FolderGone => "The folder it was meant for has been deleted.".into(),
                Phase::Failed(problem) => problem,
                Phase::Stored => format!("{} · Stored", format::size(size)),
            }
        }
    };
    let has_problem = {
        let phase = phase.clone();
        move || {
            matches!(
                phase.get(),
                Phase::NameTaken | Phase::FolderGone | Phase::Failed(_)
            )
        }
    };
    let upload = StoredValue::new(upload);
    let act = move |action: fn(Uploads, &Upload)| {
        move || upload.with_value(|upload| action(uploads, upload))
    };
    let label = {
        let name = name.clone();
        move |action: &str| format!("{action} {name}")
    };
    let controls = move || {
        let cancel = view! {
            <IconButton glyph=Glyph::Close label=label("Cancel the upload of") on_press=act(Uploads::cancel)/>
        };
        match phase.get() {
            Phase::Waiting | Phase::Sending | Phase::Reconnecting | Phase::Comparing => view! {
                <IconButton glyph=Glyph::Pause label=label("Pause the upload of") on_press=act(Uploads::pause)/>
                {cancel}
            }
            .into_any(),
            Phase::Paused => view! {
                <IconButton glyph=Glyph::Resume label=label("Resume the upload of") on_press=act(Uploads::resume)/>
                {cancel}
            }
            .into_any(),
            Phase::Failed(_) => view! {
                <button type="button" class="button" on:click=move |_| act(Uploads::resume)()>
                    "Try again"
                </button>
                {cancel}
            }
            .into_any(),
            Phase::NameTaken => view! {
                <button type="button" class="button" on:click=move |_| act(Uploads::keep_both)()>
                    "Keep both"
                </button>
                {cancel}
            }
            .into_any(),
            Phase::FolderGone => view! {
                <button type="button" class="button" on:click=move |_| act(Uploads::save_at_top_level)()>
                    "Save to My files"
                </button>
                {cancel}
            }
            .into_any(),
            Phase::NeedsFile => {
                let chosen = move |files: Vec<File>| {
                    if let Some(file) = files.into_iter().next() {
                        upload.with_value(|upload| uploads.continue_with(upload, file));
                    }
                };
                view! {
                    <FileButton label="Choose file" multiple=false on_chosen=chosen/>
                    {cancel}
                }
                .into_any()
            }
            Phase::Finishing => ().into_any(),
            Phase::Stored => view! { <Icon glyph=Glyph::Check/> }.into_any(),
        }
    };
    view! {
        <li class="upload">
            <div class="description">
                <p class="name">{name.clone()}</p>
                <Meter label=format!("Upload of {name}") value=Signal::derive(move || received.get()) max=size/>
                <p class="muted" class:problem-text=has_problem>
                    {explanation}
                </p>
            </div>
            <div class="controls">{controls}</div>
        </li>
    }
}

/// A button that lets the user choose files.
#[component]
pub fn FileButton(
    label: &'static str,
    multiple: bool,
    #[prop(optional)] primary: bool,
    on_chosen: impl Fn(Vec<File>) + 'static,
) -> impl IntoView {
    let input = NodeRef::<html::Input>::new();
    let changed = move |_| {
        let Some(input) = input.get_untracked() else {
            return;
        };
        let files = input.files().map(list_files).unwrap_or_default();
        // Otherwise choosing the same file again would not be noticed.
        input.set_value("");
        if !files.is_empty() {
            on_chosen(files);
        }
    };
    let open = move |_| {
        if let Some(input) = input.get_untracked() {
            input.click();
        }
    };
    view! {
        <button type="button" class="button" class:primary=primary on:click=open>
            <Icon glyph=Glyph::Upload/>
            {label}
        </button>
        <input node_ref=input type="file" hidden multiple=multiple aria-label=label on:change=changed/>
    }
}

pub fn list_files(list: web_sys::FileList) -> Vec<File> {
    (0..list.length())
        .filter_map(|index| list.get(index))
        .collect()
}
