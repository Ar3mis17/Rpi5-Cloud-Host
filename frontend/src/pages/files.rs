use leptos::{ev, prelude::*};
use leptos_meta::Title;
use leptos_router::{components::A, hooks::use_params_map};
use shared::{Breadcrumb, FileEntry, FolderListing};

use super::{
    current_page,
    dashboard::StorageChanges,
    file_dialogs::{DeleteDialog, MoveDialog, NewFolderDialog, RenameDialog},
    folder_path,
    share_dialog::ShareDialog,
    upload_list::{list_files, FileButton},
    GoTo,
};
use crate::{
    api::Api,
    format,
    ui::{Await, Empty, Glyph, Icon, IconButton, Loaded, Pager, Time, Toasts},
    uploads::Uploads,
};

const PAGE_SIZE: i64 = 50;

/// What the user is about to do with an item.
#[derive(Clone, PartialEq)]
enum Action {
    CreateFolder,
    Rename(FileEntry),
    Move(FileEntry),
    Share(FileEntry),
    Delete(FileEntry),
}

/// What is not in any folder. This is a page of its own because the router lets a page see
/// the ID in the next address for a moment, before that opens another page.
#[component]
pub fn TopLevel() -> impl IntoView {
    view! { <Folder folder=None/> }
}

/// The content of the folder whose ID is in the address.
#[component]
pub fn OpenedFolder() -> impl IntoView {
    let params = use_params_map();
    let folder = Memo::new(move |_| {
        params
            .with(|params| params.get("id"))
            .and_then(|id| id.parse::<i64>().ok())
    });
    view! {
        <Show
            when=move || folder.with(Option::is_some)
            fallback=|| {
                view! {
                    <Title text="My files"/>
                    <h1 tabindex="-1">"My files"</h1>
                    <p>"There is no such folder. " <A href="/dashboard">"Show all files"</A></p>
                }
            }
        >
            <Folder folder/>
        </Show>
    }
}

#[component]
fn Folder(#[prop(into)] folder: Signal<Option<i64>>) -> impl IntoView {
    let api = expect_context::<Api>();
    let changes = expect_context::<StorageChanges>();
    let uploads = expect_context::<Uploads>();
    let toasts = expect_context::<Toasts>();
    let page = current_page();
    let action = RwSignal::new(None::<Action>);

    let listing = Loaded::new(move || {
        changes.track();
        api.list_files(folder.get(), page.get(), PAGE_SIZE)
    });
    // While another folder is loading, the old one is still shown but not for use.
    let is_current = move || {
        let folder = folder.get();
        listing.with(|listing| {
            listing.is_none_or(|listing| listing.breadcrumbs.last().map(|crumb| crumb.id) == folder)
        })
    };
    let breadcrumbs = Memo::new(move |_| {
        listing
            .with(|listing| listing.map(|l| l.breadcrumbs.clone()))
            .unwrap_or_default()
    });
    let title = move || {
        if listing.error().is_some() && folder.with(Option::is_some) {
            return "Folder".to_string();
        }
        breadcrumbs.with(|crumbs| {
            crumbs
                .last()
                .map_or("My files".to_string(), |crumb| crumb.name.clone())
        })
    };

    let add = move |files| uploads.add(files, folder.get_untracked());
    let is_dragging = RwSignal::new(false);
    let drop_files = move |event: ev::DragEvent| {
        event.prevent_default();
        is_dragging.set(false);
        let Some(data) = event.data_transfer() else {
            return;
        };
        let items = data.items();
        let has_folder = (0..items.length())
            .filter_map(|index| items.get(index)?.webkit_get_as_entry().ok().flatten())
            .any(|entry| entry.is_directory());
        if has_folder {
            toasts.error("Folders cannot be uploaded as a whole. Create the folder here and add the files to it.");
        } else if let Some(files) = data.files() {
            add(list_files(files));
        }
    };

    view! {
        <Title text=title/>
        <section
            class="folder"
            class:dragging=move || is_dragging.get()
            aria-busy=move || listing.is_busy().to_string()
            on:dragover=move |event| {
                event.prevent_default();
                is_dragging.set(true);
            }
            on:dragleave=move |_| is_dragging.set(false)
            on:drop=drop_files
        >
            <Breadcrumbs folder breadcrumbs/>
            <div class="heading">
                <h1 tabindex="-1">{title}</h1>
                <Show when=move || listing.error().is_none()>
                    <div class="controls">
                        <button type="button" class="button" on:click=move |_| action.set(Some(Action::CreateFolder))>
                            <Icon glyph=Glyph::NewFolder/>
                            "New folder"
                        </button>
                        <FileButton label="Upload files" multiple=true primary=true on_chosen=add/>
                    </div>
                </Show>
            </div>
            <div class:outdated=move || !is_current()>
                <Await data=listing let:listing>
                    <Listing listing action/>
                </Await>
            </div>
        </section>
        {move || {
            let on_closed = move || action.set(None);
            action
                .get()
                .map(|action| match action {
                    Action::CreateFolder => view! { <NewFolderDialog folder=folder.get_untracked() on_closed/> }.into_any(),
                    Action::Rename(entry) => view! { <RenameDialog entry on_closed/> }.into_any(),
                    Action::Move(entry) => view! { <MoveDialog entry on_closed/> }.into_any(),
                    Action::Share(entry) => view! { <ShareDialog entry on_closed/> }.into_any(),
                    Action::Delete(entry) => view! { <DeleteDialog entry on_closed/> }.into_any(),
                })
        }}
    }
}

#[component]
fn Breadcrumbs(folder: Signal<Option<i64>>, breadcrumbs: Memo<Vec<Breadcrumb>>) -> impl IntoView {
    let parents = move || {
        let mut crumbs = breadcrumbs.get();
        // The last one is the folder itself, whose name is the heading of the page.
        crumbs.pop();
        crumbs
            .into_iter()
            .map(|crumb| {
                view! {
                    <li>
                        <A href=folder_path(Some(crumb.id))>{crumb.name}</A>
                    </li>
                }
            })
            .collect_view()
    };
    // Also there if the folder does not exist, as a way out.
    view! {
        <Show when=move || folder.with(Option::is_some)>
            <nav class="breadcrumbs" aria-label="Folders above this one">
                <ol>
                    <li>
                        // Not `A`: it would count as current in every folder.
                        <a href="/dashboard">"My files"</a>
                    </li>
                    {parents}
                </ol>
            </nav>
        </Show>
    }
}

#[component]
fn Listing(listing: FolderListing, action: RwSignal<Option<Action>>) -> impl IntoView {
    let FolderListing {
        breadcrumbs,
        page: listing,
    } = listing;
    let path = folder_path(breadcrumbs.last().map(|crumb| crumb.id));
    if listing.items.is_empty() {
        if listing.page > 1 {
            // Everything on the last page was moved or deleted.
            return view! { <GoTo path=format!("{path}?page={}", listing.total_pages.max(1))/> }
                .into_any();
        }
        return view! {
            <Empty glyph=Glyph::Folder title="Nothing here yet" text="Upload files with the button above or drop them here."/>
        }
        .into_any();
    }
    view! {
        <table class="items">
            <thead>
                <tr>
                    <th scope="col">"Name"</th>
                    <th scope="col">"Size"</th>
                    <th scope="col">"Changed"</th>
                    <th scope="col">
                        <span class="visually-hidden">"Actions"</span>
                    </th>
                </tr>
            </thead>
            <tbody>
                {listing.items.into_iter().map(|entry| view! { <Item entry action/> }).collect_view()}
            </tbody>
        </table>
        <Pager
            path
            page=listing.page
            total_pages=listing.total_pages
            summary=format::count(listing.total, "item", "items")
        />
    }
    .into_any()
}

#[component]
fn Item(entry: FileEntry, action: RwSignal<Option<Action>>) -> impl IntoView {
    let api = expect_context::<Api>();
    let toasts = expect_context::<Toasts>();
    let FileEntry {
        id,
        name,
        is_folder,
        size_bytes,
        updated_at,
        active_share_count,
        ..
    } = entry.clone();
    let entry = StoredValue::new(entry);
    let label = {
        let name = name.clone();
        move |action: &str| format!("{action} {name}")
    };
    let choose =
        move |next: fn(FileEntry) -> Action| move || action.set(Some(next(entry.get_value())));
    let download = move || toasts.watch(api.download_file(id));
    let title = name.clone();
    view! {
        <tr>
            <td class="name">
                <Icon glyph=if is_folder { Glyph::Folder } else { Glyph::File }/>
                {if is_folder {
                    view! { <A href=folder_path(Some(id))>{name}</A> }.into_any()
                } else {
                    view! {
                        <button type="button" class="link" title=title on:click=move |_| download()>
                            {name}
                        </button>
                    }
                        .into_any()
                }}
                {(active_share_count > 0).then(|| view! { <span class="badge">"Shared"</span> })}
            </td>
            <td class="size">{(!is_folder).then(|| format::size(size_bytes))}</td>
            <td class="changed">
                <Time at=updated_at/>
            </td>
            <td class="controls">
                {(!is_folder)
                    .then(|| {
                        view! {
                            <IconButton glyph=Glyph::Download label=label("Download") on_press=move || download()/>
                            <IconButton glyph=Glyph::Link label=label("Share") on_press=choose(Action::Share)/>
                        }
                    })}
                <IconButton glyph=Glyph::Rename label=label("Rename") on_press=choose(Action::Rename)/>
                <IconButton glyph=Glyph::Move label=label("Move") on_press=choose(Action::Move)/>
                <IconButton glyph=Glyph::Trash label=label("Delete") on_press=choose(Action::Delete)/>
            </td>
        </tr>
    }
}
