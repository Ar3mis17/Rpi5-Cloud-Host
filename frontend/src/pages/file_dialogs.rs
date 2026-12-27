//! What can be done with files and folders, apart from sharing them.

use leptos::{ev, prelude::*};
use shared::{
    validation::split_extension, CreateFolderRequest, FileEntry, FolderListing, UpdateFileRequest,
};

use super::dashboard::StorageChanges;
use crate::{
    api::Api,
    format,
    ui::{
        Await, CloseDialog, Confirm, Dialog, Form, FormError, Glyph, Icon, Loaded, Submit,
        TextField, Toasts,
    },
};

#[component]
pub fn NewFolderDialog(
    folder: Option<i64>,
    #[prop(into)] on_closed: Callback<()>,
) -> impl IntoView {
    view! {
        <Dialog title="New folder" on_closed>
            <NewFolderForm folder/>
        </Dialog>
    }
}

#[component]
fn NewFolderForm(folder: Option<i64>) -> impl IntoView {
    let api = expect_context::<Api>();
    let changes = expect_context::<StorageChanges>();
    let dialog = expect_context::<CloseDialog>();
    let form = Form::new();
    let name = RwSignal::new(String::new());
    let submit = move |event: ev::SubmitEvent| {
        event.prevent_default();
        let request = CreateFolderRequest {
            name: name.get_untracked().trim().to_string(),
            parent_id: folder,
        };
        form.submit(request, move |request| async move {
            api.create_folder(&request).await?;
            dialog.close();
            changes.notify();
            Ok(())
        });
    };
    view! {
        <form novalidate on:submit=submit>
            <FormError form/>
            <TextField form name="name" label="Name" value=name first=true/>
            <footer>
                <CancelButton/>
                <Submit form label="Create folder" busy_label="Creating…"/>
            </footer>
        </form>
    }
}

#[component]
pub fn CancelButton() -> impl IntoView {
    let dialog = expect_context::<CloseDialog>();
    view! {
        <button type="button" class="button" on:click=move |_| dialog.close()>
            "Cancel"
        </button>
    }
}

#[component]
pub fn RenameDialog(entry: FileEntry, #[prop(into)] on_closed: Callback<()>) -> impl IntoView {
    view! {
        <Dialog title=if entry.is_folder { "Rename folder" } else { "Rename file" } on_closed>
            <RenameForm entry/>
        </Dialog>
    }
}

#[component]
fn RenameForm(entry: FileEntry) -> impl IntoView {
    let api = expect_context::<Api>();
    let changes = expect_context::<StorageChanges>();
    let dialog = expect_context::<CloseDialog>();
    let form = Form::new();
    // Most people want to keep the ".pdf" at the end.
    let stem = if entry.is_folder {
        &entry.name
    } else {
        split_extension(&entry.name).0
    }
    .to_string();
    let name = RwSignal::new(entry.name);
    let submit = move |event: ev::SubmitEvent| {
        event.prevent_default();
        let request = UpdateFileRequest {
            name: Some(name.get_untracked().trim().to_string()),
            parent_id: None,
        };
        form.submit(request, move |request| async move {
            api.update_file(entry.id, &request).await?;
            dialog.close();
            changes.notify();
            Ok(())
        });
    };
    view! {
        <form novalidate on:submit=submit>
            <FormError form/>
            <TextField form name="name" label="New name" value=name first=true selected=stem/>
            <footer>
                <CancelButton/>
                <Submit form label="Rename" busy_label="Renaming…"/>
            </footer>
        </form>
    }
}

#[component]
pub fn MoveDialog(entry: FileEntry, #[prop(into)] on_closed: Callback<()>) -> impl IntoView {
    view! {
        <Dialog title=format!("Move \"{}\"", entry.name) on_closed>
            <MoveForm entry/>
        </Dialog>
    }
}

/// Lets the user walk through the folders to the one where the item should go.
#[component]
fn MoveForm(entry: FileEntry) -> impl IntoView {
    const PAGE_SIZE: i64 = 200;
    let api = expect_context::<Api>();
    let changes = expect_context::<StorageChanges>();
    let toasts = expect_context::<Toasts>();
    let dialog = expect_context::<CloseDialog>();
    let form = Form::new();
    let FileEntry {
        id,
        parent_id,
        name,
        ..
    } = entry;
    let name = StoredValue::new(name);
    let destination = RwSignal::new(parent_id);
    let page = RwSignal::new(1);
    let folders = Loaded::new(move || api.list_folders(destination.get(), page.get(), PAGE_SIZE));
    let open = move |folder: Option<i64>| {
        page.set(1);
        destination.set(folder);
    };
    let is_here = move || destination.get() == parent_id;

    let submit = move |event: ev::SubmitEvent| {
        event.prevent_default();
        if destination.get_untracked() == parent_id {
            return;
        }
        let request = UpdateFileRequest {
            name: None,
            parent_id: Some(destination.get_untracked()),
        };
        form.submit(request, move |request| async move {
            api.update_file(id, &request).await?;
            dialog.close();
            toasts.info(format!("Moved \"{}\".", name.get_value()));
            changes.notify();
            Ok(())
        });
    };
    view! {
        <form novalidate on:submit=submit>
            <FormError form/>
            <Await data=folders let:listing>
                <FolderChoices listing moved=id open=Callback::new(open) page/>
            </Await>
            <footer>
                <CancelButton/>
                <button
                    type="submit"
                    class="button primary"
                    aria-disabled=move || (form.busy.get() || is_here()).to_string()
                >
                    {move || if is_here() { "It is already here" } else { "Move here" }}
                </button>
            </footer>
        </form>
    }
}

#[component]
fn FolderChoices(
    listing: FolderListing,
    /// Cannot be moved into itself.
    moved: i64,
    open: Callback<Option<i64>>,
    page: RwSignal<i64>,
) -> impl IntoView {
    let FolderListing {
        breadcrumbs,
        page: listing,
    } = listing;
    let is_top_level = breadcrumbs.is_empty();
    let here = breadcrumbs
        .last()
        .map_or("My files".to_string(), |crumb| crumb.name.clone());
    let above = match breadcrumbs.len() {
        0 => None,
        1 => Some((None, "My files".to_string())),
        count => breadcrumbs
            .get(count - 2)
            .map(|crumb| (Some(crumb.id), crumb.name.clone())),
    };
    let choices = listing
        .items
        .into_iter()
        .filter(|folder| folder.id != moved)
        .map(|folder| {
            view! {
                <li>
                    <button type="button" class="choice" on:click=move |_| open.run(Some(folder.id))>
                        <Icon glyph=Glyph::Folder/>
                        {folder.name}
                    </button>
                </li>
            }
        })
        .collect_view();
    let turn = move |label: &'static str, target: i64| {
        (1..=listing.total_pages).contains(&target).then(|| {
            view! {
                <button type="button" class="button" on:click=move |_| page.set(target)>
                    {label}
                </button>
            }
        })
    };
    view! {
        <p role="status">"Move to " <strong>{here}</strong></p>
        <ul class="choices">
            {above
                .map(|(id, name)| {
                    view! {
                        <li>
                            <button type="button" class="choice" on:click=move |_| open.run(id)>
                                <Icon glyph=Glyph::Restore/>
                                "Back to "
                                {name}
                            </button>
                        </li>
                    }
                })}
            {choices}
        </ul>
        {(listing.total == 0 || (is_top_level && listing.total == 1))
            .then(|| view! { <p class="muted">"There may be no other folders in here."</p> })}
        <p class="controls">
            {turn("Previous folders", listing.page - 1)} {turn("More folders", listing.page + 1)}
        </p>
    }
}

#[component]
pub fn DeleteDialog(entry: FileEntry, #[prop(into)] on_closed: Callback<()>) -> impl IntoView {
    let api = expect_context::<Api>();
    let changes = expect_context::<StorageChanges>();
    let toasts = expect_context::<Toasts>();
    let retention = api
        .session
        .features()
        .and_then(|features| features.trash_retention_days);
    let mut text = String::from(if entry.is_folder {
        "The folder and everything inside it go to the trash. "
    } else {
        "The file goes to the trash. "
    });
    match retention {
        Some(days) => {
            let days = format::count(days, "day", "days");
            text.push_str(&format!("You can restore it for {days}. Until then it still counts towards your storage. "));
        }
        None => text.push_str("You can restore it until you empty the trash. Until then it still counts towards your storage. "),
    }
    text.push_str("Share links stop working at once and are not restored.");

    let id = entry.id;
    let name = StoredValue::new(entry.name.clone());
    view! {
        <Confirm
            title=format!("Delete \"{}\"?", entry.name)
            text
            label="Move to trash"
            on_closed
            action=move || async move {
                api.delete_file(id).await?;
                toasts.info(format!("Moved \"{}\" to the trash.", name.get_value()));
                changes.notify();
                Ok(())
            }
        />
    }
}
