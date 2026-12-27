use leptos::prelude::*;
use leptos_meta::Title;
use shared::{PaginatedResponse, TrashEntry};

use super::{current_page, dashboard::StorageChanges, GoTo};
use crate::{
    api::Api,
    format,
    ui::{Await, Confirm, Empty, Glyph, Icon, IconButton, Loaded, Pager, Time, Toasts},
};

const PAGE_SIZE: i64 = 50;

#[derive(Clone, PartialEq)]
enum Action {
    /// ID and name.
    Delete(i64, String),
    Empty,
}

#[component]
pub fn TrashPage() -> impl IntoView {
    let api = expect_context::<Api>();
    let changes = expect_context::<StorageChanges>();
    let page = current_page();
    let action = RwSignal::new(None::<Action>);
    let trash = Loaded::new(move || {
        changes.track();
        api.trash(page.get(), PAGE_SIZE)
    });
    let explanation = move || match api
        .session
        .features()
        .and_then(|features| features.trash_retention_days)
    {
        Some(days) => format!(
            "Deleted items are kept for {} and count towards your storage until they are removed.",
            format::count(days, "day", "days")
        ),
        None => "Deleted items count towards your storage until you remove them.".to_string(),
    };
    let is_empty = move || trash.with(|trash| trash.is_none_or(|trash| trash.total == 0));
    view! {
        <Title text="Trash"/>
        <div class="heading">
            <h1 tabindex="-1">"Trash"</h1>
            <Show when=move || !is_empty()>
                <button type="button" class="button danger" on:click=move |_| action.set(Some(Action::Empty))>
                    <Icon glyph=Glyph::Trash/>
                    "Empty trash"
                </button>
            </Show>
        </div>
        <p class="muted">{explanation}</p>
        <Await data=trash let:trash>
            <TrashList trash action/>
        </Await>
        {move || {
            let on_closed = move || action.set(None);
            action
                .get()
                .map(|action| match action {
                    Action::Delete(id, name) => {
                        view! {
                            <Confirm
                                title=format!("Delete \"{name}\" for good?")
                                text="This cannot be undone. If it is a folder, everything inside it is deleted as well."
                                label="Delete for good"
                                on_closed
                                action=move || async move {
                                    api.delete_permanently(id).await?;
                                    changes.notify();
                                    Ok(())
                                }
                            />
                        }
                            .into_any()
                    }
                    Action::Empty => {
                        view! {
                            <Confirm
                                title="Empty the trash?"
                                text="Everything in the trash is deleted for good. This cannot be undone."
                                label="Empty trash"
                                on_closed
                                action=move || async move {
                                    api.empty_trash().await?;
                                    changes.notify();
                                    Ok(())
                                }
                            />
                        }
                            .into_any()
                    }
                })
        }}
    }
}

#[component]
fn TrashList(
    trash: PaginatedResponse<TrashEntry>,
    action: RwSignal<Option<Action>>,
) -> impl IntoView {
    if trash.items.is_empty() {
        if trash.page > 1 {
            return view! { <GoTo path=format!("/dashboard/trash?page={}", trash.total_pages.max(1))/> }.into_any();
        }
        return view! { <Empty glyph=Glyph::Trash title="The trash is empty" text="Deleted files and folders appear here."/> }
            .into_any();
    }
    view! {
        <ul class="card">
            {trash.items.into_iter().map(|item| view! { <TrashItem item action/> }).collect_view()}
        </ul>
        <Pager
            path="/dashboard/trash"
            page=trash.page
            total_pages=trash.total_pages
            summary=format::count(trash.total, "item", "items")
        />
    }
    .into_any()
}

#[component]
fn TrashItem(item: TrashEntry, action: RwSignal<Option<Action>>) -> impl IntoView {
    let api = expect_context::<Api>();
    let changes = expect_context::<StorageChanges>();
    let toasts = expect_context::<Toasts>();
    let TrashEntry {
        entry,
        deleted_at,
        purge_at,
        total_size_bytes,
        contained_items,
    } = item;
    let (id, name) = (entry.id, entry.name.clone());
    let restore = move || {
        toasts.watch(async move {
            let restored = api.restore_file(id).await?;
            toasts.info(match restored.parent_id {
                Some(_) => format!("Restored \"{}\" to its folder.", restored.name),
                None => format!("Restored \"{}\" to My files.", restored.name),
            });
            changes.notify();
            Ok(())
        });
    };
    let delete = {
        let name = name.clone();
        move || action.set(Some(Action::Delete(id, name.clone())))
    };
    view! {
        <li class="trashed">
            <Icon glyph=if entry.is_folder { Glyph::Folder } else { Glyph::File }/>
            <div class="description">
                <p class="name">{entry.name}</p>
                <p class="muted">
                    {entry
                        .is_folder
                        .then(|| format!("Folder with {} · ", format::count(contained_items, "item", "items")))}
                    {format::size(total_size_bytes)} " · deleted " <Time at=deleted_at/>
                    {purge_at.map(|at| format!(" · removed on {}", format::date(at)))}
                </p>
            </div>
            <div class="controls">
                <IconButton glyph=Glyph::Restore label=format!("Restore {name}") on_press=restore/>
                <IconButton glyph=Glyph::Trash label=format!("Delete {name} for good") on_press=delete/>
            </div>
        </li>
    }
}
