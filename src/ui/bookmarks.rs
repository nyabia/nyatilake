pub(super) mod actions;
mod panel;

use super::{
    feed::NoteCard,
    i18n::Message,
    note_navigation::{NotePlacement, Workspace},
    shared::{EmptyState, ErrorNotice, Loading},
    AppState, Route,
};
use crate::{api::bookmarks, models::bookmark_folders::BookmarkFolder};
use dioxus::prelude::*;
use lucide_dioxus::{FolderCog, FolderPlus};
use std::rc::Rc;

struct FolderSnapshot {
    revision: u64,
    result: Result<Vec<BookmarkFolder>, ServerFnError>,
}

impl FolderSnapshot {
    async fn load(revision: u64, owner: String, note_id: Option<String>) -> Self {
        Self {
            revision,
            result: bookmarks::folders(owner, note_id).await,
        }
    }

    fn current(&self, revision: u64) -> Option<&Result<Vec<BookmarkFolder>, ServerFnError>> {
        (self.revision == revision).then_some(&self.result)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum FolderSelection {
    All,
    Unconfirmed,
    Present,
    Missing,
}

impl FolderSelection {
    fn resolve(
        id: Option<&str>,
        current: Option<&Result<Vec<BookmarkFolder>, ServerFnError>>,
    ) -> Self {
        match (id, current) {
            (None, _) => Self::All,
            (Some(id), Some(Ok(items))) if items.iter().any(|item| item.id == id) => Self::Present,
            (Some(_), Some(Ok(_))) => Self::Missing,
            (Some(_), _) => Self::Unconfirmed,
        }
    }
}

#[component]
pub(super) fn SavedNotes(folder: Option<String>) -> Element {
    let state = use_context::<AppState>();
    let account = state.account.read();
    rsx! {
        for owner in account.iter().map(|account| &account.id) {
            SavedByOwner { key: "{owner}", owner: owner.clone(), folder: folder.clone() }
        }
    }
}

#[component]
fn SavedByOwner(owner: String, folder: Option<String>) -> Element {
    let state = use_context::<AppState>();
    let mut trigger = use_signal(|| None::<Rc<MountedData>>);
    let load_owner = owner.clone();
    let mut folders = use_resource(move || {
        let revision = (state.bookmark_revision)();
        FolderSnapshot::load(revision, load_owner.clone(), None)
    });
    let result = folders.read();
    let revision = (state.bookmark_revision)();
    let snapshot = result.as_ref();
    let items = snapshot.and_then(|snapshot| snapshot.result.as_ref().ok());
    let current = snapshot
        .and_then(|snapshot| snapshot.current(revision))
        .filter(|_| !folders.pending());
    let has_folders = items.is_some_and(|items| !items.is_empty());
    let selected = FolderSelection::resolve(folder.as_deref(), current);
    let route = use_route::<Route>();
    let router = router();
    let missing = match route {
        Route::BookmarkFolder { ref folder_id }
            if selected == FolderSelection::Missing && folder.as_ref() == Some(folder_id) =>
        {
            Some(route)
        }
        _ => None,
    };
    use_effect(use_reactive!(|missing| {
        // A hidden bookmark feed must not replace its open note.
        if missing
            .as_ref()
            .is_some_and(|route| *route == router.current::<Route>())
        {
            router.replace(Route::Bookmarks {});
        }
    }));

    rsx! {
        section { class: "settings-content search-content bookmarks-content",
            header { class: "bookmark-heading",
                h1 { {Message::Bookmarks.text()} }
                if items.is_some() {
                    div { class: "bookmark-folder-tools",
                        button { r#type: "button", class: "text-button bookmark-folder-launch",
                            aria_haspopup: "dialog", aria_disabled: current.is_none(),
                            onmounted: move |event| trigger.set(Some(event.data())),
                            onclick: move |_| {
                                if folders.pending() { return; }
                                let snapshot = folders.peek();
                                let revision = *state.bookmark_revision.peek();
                                if let Some(Ok(items)) = snapshot.as_ref().and_then(|snapshot| snapshot.current(revision)) {
                                    state.bookmark_actions.open_folders(!items.is_empty(), trigger.peek().clone());
                                }
                            },
                            span { aria_hidden: "true",
                                if has_folders { FolderCog {} } else { FolderPlus {} }
                            }
                            {if has_folders { Message::BookmarkFolders } else { Message::BookmarkCreateFolder }.text()}
                        }
                    }
                }
            }
            if has_folders || folder.is_some() {
                nav { class: "query-tabs bookmark-folder-filter", aria_label: Message::BookmarkView.text(),
                    Link { class: "query-tab", to: Route::Bookmarks {}, aria_current: folder.is_none().then_some("page"),
                        {Message::BookmarkAll.text()}
                    }
                    if let Some(items) = items {
                        for item in items {
                            Link { key: "{item.id}", class: "query-tab", to: Route::BookmarkFolder { folder_id: item.id.clone() },
                                aria_current: (folder.as_ref() == Some(&item.id)).then_some("page"), "{item.name}"
                            }
                        }
                    }
                }
            }
            if let Some(Err(err)) = current {
                ErrorNotice { message: err.to_string() }
                button { r#type: "button", class: "button button-small", onclick: move |_| folders.restart(), {Message::BookmarksRetry.text()} }
            }
            if matches!(selected, FolderSelection::All | FolderSelection::Present) {
                // A new folder or bookmark revision needs a fresh cursor stack and request.
                for folder in [&folder] {
                    SavedPage { key: "{folder:?}:{revision}", owner: owner.clone(), folder: folder.clone() }
                }
            } else if !current.is_some_and(Result::is_err) {
                Loading {}
            }
        }
    }
}

#[component]
fn SavedPage(owner: String, folder: Option<String>) -> Element {
    use_context_provider(|| NotePlacement {
        from: Workspace::Bookmarks(folder.clone()),
        ..Default::default()
    });
    let mut cursors = use_signal(Vec::<String>::new);
    let mut page = use_resource(move || {
        let before = cursors.read().last().cloned();
        let request = bookmarks::page(owner.clone(), folder.clone(), before.clone());
        async move { (before, request.await) }
    });
    let current = cursors.read();
    let depth = current.len();
    let loaded = page.read();
    let result = loaded
        .as_ref()
        .filter(|(before, _)| before.as_ref() == current.last() && !page.pending())
        .map(|(_, result)| result);
    rsx! {
            match result {
                Some(Ok(notes)) => rsx! {
                    if notes.items.is_empty() {
                        EmptyState { title: Message::BookmarksEmpty.text(), description: Message::BookmarksHint.text(), kind: "bookmarks" }
                    } else {
                        div { class: "search-results",
                            for note in notes.items.iter() {
                                NoteCard { key: "{note.id}", note: note.clone() }
                            }
                        }
                    }
                    if depth != 0 || notes.next_cursor.is_some() {
                        nav { class: "pager", aria_label: Message::Bookmarks.text(),
                            if depth != 0 {
                                button { r#type: "button", class: "button", onclick: move |_| {
                                    if cursors.peek().len() == depth { cursors.write().pop(); }
                                }, {Message::BookmarksPrevious.text()} }
                            }
                            if let Some(cursor) = notes.next_cursor.clone() {
                                button { r#type: "button", class: "button", onclick: move |_| {
                                    if cursors.peek().len() == depth { cursors.write().push(cursor.clone()); }
                                }, {Message::BookmarksNext.text()} }
                            }
                        }
                    }
                },
                Some(Err(err)) => rsx! {
                    ErrorNotice { message: err.to_string() }
                    button { r#type: "button", class: "button", onclick: move |_| page.restart(), {Message::BookmarksRetry.text()} }
                },
                None => rsx! { Loading {} },
            }
    }
}

#[cfg(test)]
mod tests {
    use super::{FolderSelection, FolderSnapshot, Route};

    #[test]
    fn only_a_current_successful_folder_list_can_prove_a_folder_missing() {
        let snapshot = FolderSnapshot {
            revision: 1,
            result: Ok(Vec::new()),
        };
        assert_eq!(
            FolderSelection::resolve(Some("folder"), snapshot.current(2)),
            FolderSelection::Unconfirmed,
        );
        assert_eq!(
            FolderSelection::resolve(Some("folder"), snapshot.current(1)),
            FolderSelection::Missing,
        );
    }

    #[test]
    fn bookmark_urls_distinguish_all_and_two_folders() {
        let all = "/bookmarks";
        assert_eq!(all.parse::<Route>().unwrap(), Route::Bookmarks {});
        assert_eq!(Route::Bookmarks {}.to_string(), all);

        for folder_id in [
            "0198d211-8137-7e30-8d7b-a74f68ed103a",
            "0198d211-8137-7e30-8d7b-a74f68ed103b",
        ] {
            let url = format!("{all}/{folder_id}");
            let route = Route::BookmarkFolder {
                folder_id: folder_id.to_owned(),
            };
            assert_eq!(url.parse::<Route>().unwrap(), route);
            assert_eq!(route.to_string(), url);
        }
    }
}
