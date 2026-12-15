use super::{
    actions::{FolderMode, FolderPanel},
    AppState, ErrorNotice, FolderSnapshot, Loading, Message,
};
use crate::{
    api::bookmarks,
    models::bookmark_folders::{BookmarkEdit, BookmarkFolder},
};
use crate::{models::preferences::Notice, ui::notices::AccountNotice};
use dioxus::prelude::*;
use lucide_dioxus::{Folder, X};
use std::rc::Rc;

const FOLDER_NAME_MAX_UTF16_UNITS: i64 = 96;

#[component]
pub(super) fn FolderDialog(owner: String, panel: FolderPanel) -> Element {
    let mut state = use_context::<AppState>();
    let mut name = use_signal(String::new);
    let mut confirm = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut node = use_signal(|| None::<Rc<MountedData>>);
    let first = matches!(panel.mode, FolderMode::Create);
    let (title, note) = match panel.mode {
        FolderMode::Create => (Message::BookmarkCreateFolder, None),
        FolderMode::Manage => (Message::BookmarkFolders, None),
        FolderMode::File(note) => (Message::BookmarkFileNote, Some(note)),
    };
    let id = note.as_ref().map(|note| note.id.clone());
    let filing = id.is_some();
    let create_note = id.clone();

    let load_owner = owner.clone();
    let load_note = id.clone();
    let mut folders = use_resource(move || {
        let revision = (!first).then(|| (state.bookmark_revision)());
        let owner = load_owner.clone();
        let note = load_note.clone();
        async move {
            match revision {
                Some(revision) => Some(FolderSnapshot::load(revision, owner, note).await),
                None => None,
            }
        }
    });
    let close = use_callback(move |()| {
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        if let Some(dialog) = node.peek().as_deref().and_then(native_dialog) {
            dialog.close();
        }
        state.bookmark_actions.close_folder_panel();
    });
    let run = use_callback(move |edit: BookmarkEdit| {
        if *busy.peek() {
            return;
        }
        let created = matches!(edit, BookmarkEdit::Create { .. });
        if !created
            && !folders
                .peek()
                .as_ref()
                .and_then(Option::as_ref)
                .and_then(|snapshot| snapshot.current(*state.bookmark_revision.peek()))
                .is_some_and(Result::is_ok)
        {
            return;
        }
        let deleted = matches!(edit, BookmarkEdit::Delete { .. });
        let saves_note = matches!(
            edit,
            BookmarkEdit::Membership { included: true, .. }
                | BookmarkEdit::Create {
                    note_id: Some(_),
                    ..
                }
        );
        let saved_note = note.as_ref().filter(|_| saves_note).cloned();
        let owner = owner.clone();
        let viewer = *state.viewer_revision.peek();
        busy.set(true);
        error.set(None);
        spawn(async move {
            let result = bookmarks::change(owner, edit).await;
            if viewer != *state.viewer_revision.peek() {
                return;
            }
            match result {
                Ok(_) => {
                    if let Some(note) = saved_note {
                        state.set_bookmarked((*note).clone(), true);
                    } else {
                        state.bookmark_revision += 1;
                    }
                    if deleted {
                        #[cfg(all(feature = "web", target_arch = "wasm32"))]
                        if let Some(dialog) = node.peek().as_deref().and_then(native_dialog) {
                            if dialog
                                .query_selector(".bookmark-folder-confirm-action:focus")
                                .ok()
                                .flatten()
                                .is_some()
                            {
                                focus_control(
                                    dialog
                                        .query_selector(".bookmark-folder-close")
                                        .ok()
                                        .flatten()
                                        .as_ref(),
                                );
                            }
                        }
                        confirm.set(None);
                    }
                    if created {
                        name.set(String::new());
                        if first {
                            close.call(());
                        }
                    }
                }
                Err(err) => error.set(Some(err.to_string())),
            }
            busy.set(false);
        });
    });

    let result = folders.read();
    let current = result.as_ref().and_then(Option::as_ref);
    let stale =
        !first && current.is_none_or(|snapshot| snapshot.revision != (state.bookmark_revision)());
    let result = current.map(|snapshot| &snapshot.result);
    let locked = busy() || stale;
    let show_pick_hint = filing
        && matches!(result, Some(Ok(items)) if !items.is_empty())
        && state.shows_notice(Notice::BookmarkFolders);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let opener = panel.trigger;
    rsx! {
        dialog { class: "bookmark-folder-dialog", role: "dialog", "closedby": "any",
            aria_labelledby: "bookmark-folder-title",
            aria_describedby: show_pick_hint.then_some("bookmark-folder-hint"),
            onmounted: move |event| {
                let data = event.data();
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                if let Some(dialog) = native_dialog(&data) {
                    focus_control(opener.as_deref().and_then(|data| data.downcast::<web_sys::Element>()));
                    let _ = dialog.show_modal();
                }
                node.set(Some(data));
            },
            oncancel: move |event: Event<CancelData>| {
                event.prevent_default();
                if !*busy.peek() { close.call(()); }
            },
            header { class: "bookmark-folder-dialog-heading",
                h2 { id: "bookmark-folder-title", {title.text()} }
                button { class: "icon-button bookmark-folder-close", r#type: "button", autofocus: !first,
                    aria_label: Message::BookmarkClose.text(), title: Message::BookmarkClose.text(), aria_disabled: busy(),
                    onclick: move |_| if !*busy.peek() { close.call(()); },
                    span { aria_hidden: "true", X {} }
                }
            }
            div { class: "bookmark-folder-body",
                if show_pick_hint {
                    AccountNotice { notice: Notice::BookmarkFolders, id: "bookmark-folder-hint", class: "bookmark-folder-hint",
                        {Message::BookmarkPickHint.text()}
                    }
                }
                if !first {
                    match result {
                        Some(Ok(items)) => rsx! {
                            if !items.is_empty() {
                                ul { class: "bookmark-folder-list", aria_busy: locked,
                                    for folder in items {
                                        li { key: "{folder.id}", class: "bookmark-folder-row",
                                            if let Some(note_id) = &id {
                                                label { class: "bookmark-folder-membership",
                                                    input { r#type: "checkbox", checked: folder.contains_note, aria_disabled: locked,
                                                        onclick: {
                                                            let folder_id = folder.id.clone();
                                                            let note_id = note_id.clone();
                                                            let included = !folder.contains_note;
                                                            move |event: MouseEvent| {
                                                                event.prevent_default();
                                                                run.call(BookmarkEdit::Membership { folder_id: folder_id.clone(), note_id: note_id.clone(), included });
                                                            }
                                                        }
                                                    }
                                                    span { "{folder.name}" }
                                                }
                                            } else {
                                                {managed_folder(folder, confirm, locked, run)}
                                            }
                                        }
                                    }
                                }
                            }
                        },
                        Some(Err(err)) => rsx! {
                            ErrorNotice { message: err.to_string() }
                            button { r#type: "button", class: "text-button", onclick: move |_| folders.restart(), {Message::BookmarksRetry.text()} }
                        },
                        None => rsx! { Loading {} },
                    }
                }
                form { class: "bookmark-folder-create", onsubmit: move |event| {
                    event.prevent_default();
                    if !*busy.peek() {
                        run.call(BookmarkEdit::Create { name: name(), note_id: create_note.clone() });
                    }
                },
                    label { class: "bookmark-folder-field",
                        span { {Message::BookmarkNewName.text()} }
                        input { r#type: "text", autofocus: first, required: true, maxlength: FOLDER_NAME_MAX_UTF16_UNITS, pattern: ".*\\S.*",
                            readonly: busy(), value: "{name}", oninput: move |event| name.set(event.value())
                        }
                    }
                    button { class: "button button-primary", r#type: "submit", aria_disabled: busy(),
                        {if filing { Message::BookmarkCreateAndSave } else { Message::BookmarkCreateFolder }.text()}
                    }
                }
                if let Some(message) = error() { ErrorNotice { message } }
            }
        }
    }
}

fn managed_folder(
    folder: &BookmarkFolder,
    mut confirm: Signal<Option<String>>,
    locked: bool,
    run: Callback<BookmarkEdit>,
) -> Element {
    let expanded = confirm.read().as_deref() == Some(folder.id.as_str());
    rsx! {
        div { class: "bookmark-folder-row-summary",
            span { class: "bookmark-folder-name", id: "bookmark-folder-name-{folder.id}",
                span { aria_hidden: "true", Folder {} }
                span { "{folder.name}" }
            }
            button { class: if expanded { "text-button" } else { "text-button danger" },
                r#type: "button", aria_disabled: locked, aria_expanded: expanded,
                aria_labelledby: "bookmark-folder-delete-{folder.id} bookmark-folder-name-{folder.id}",
                onclick: {
                    let folder_id = folder.id.clone();
                    move |_| {
                        if !locked { confirm.set((!expanded).then(|| folder_id.clone())); }
                    }
                },
                span { id: "bookmark-folder-delete-{folder.id}",
                    {if expanded { Message::BookmarkCancel } else { Message::BookmarkDeleteFolder }.text()}
                }
            }
        }
        if expanded {
            div { class: "bookmark-folder-confirm",
                p { id: "bookmark-folder-delete-hint", {Message::BookmarkKeepNotes.text()} }
                button { class: "text-button danger bookmark-folder-confirm-action",
                    r#type: "button", aria_disabled: locked, aria_describedby: "bookmark-folder-delete-hint",
                    onclick: {
                        let folder_id = folder.id.clone();
                        move |_| run.call(BookmarkEdit::Delete { folder_id: folder_id.clone() })
                    },
                    {Message::BookmarkConfirmDelete.text()}
                }
            }
        }
    }
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn native_dialog(data: &MountedData) -> Option<&web_sys::HtmlDialogElement> {
    use web_sys::wasm_bindgen::JsCast;
    data.downcast::<web_sys::Element>()?.dyn_ref()
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn focus_control(element: Option<&web_sys::Element>) {
    use web_sys::wasm_bindgen::JsCast;
    if let Some(control) = element.and_then(|element| element.dyn_ref::<web_sys::HtmlElement>()) {
        let _ = control.focus();
    }
}
