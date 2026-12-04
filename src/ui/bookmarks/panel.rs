use super::{AppState, ErrorNotice, Loading, Message};
use crate::{api::bookmark_folders, models::{BookmarkEdit, Note}};
use dioxus::prelude::*;
use dioxus_primitives::dialog::{DialogContent, DialogDescription, DialogRoot, DialogTitle};

#[component]
pub(super) fn FolderDialog(owner: String, note: Option<Note>) -> Element {
    let mut state = use_context::<AppState>();
    let mut name = use_signal(String::new);
    let mut confirm = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let id = note.as_ref().map(|n| n.id.clone());
    let load_owner = owner.clone();
    let load_note = id.clone();
    let mut folders = use_resource(move || {
        let _ = (state.bookmark_revision)();
        bookmark_folders::folders(load_owner.clone(), load_note.clone())
    });
    let run = use_callback(move |edit: BookmarkEdit| {
        if *busy.peek() { return; }
        let created = matches!(edit, BookmarkEdit::Create { .. });
        let saved = matches!(edit, BookmarkEdit::Membership { included: true, .. } | BookmarkEdit::Create { note_id: Some(_), .. });
        let saved_note = saved.then(|| note.clone()).flatten();
        let owner = owner.clone();
        let viewer = *state.viewer_revision.peek();
        busy.set(true);
        error.set(None);
        spawn(async move {
            let result = bookmark_folders::change(owner, edit).await;
            if viewer != *state.viewer_revision.peek() { return; }
            match result {
                Ok(_) => {
                    if let Some(note) = saved_note {
                        state.set_bookmarked(note, true);
                    } else { state.bookmark_revision += 1; }
                    if created { name.set(String::new()); }
                    confirm.set(None);
                }
                Err(err) => error.set(Some(err.to_string())),
            }
            busy.set(false);
        });
    });
    let on_note = id.is_some();
    let create_note = id.clone();
    rsx! {
        DialogRoot { open: true, class: "composer-dialog-backdrop", on_open_change: move |open: bool| {
            if !open && !busy() { state.bookmark_actions.panel.set(None); }
        },
            DialogContent { class: "bookmark-folder-dialog",
                DialogTitle { {Message::BookmarkFolders.text()} }
                DialogDescription { {if on_note { Message::BookmarkPickHint } else { Message::BookmarkManageHint }.text()} }
                match folders.read().as_ref() {
                    Some(Ok(items)) => rsx! {
                        if items.is_empty() { p { {Message::BookmarkNoFolders.text()} } }
                        for folder in items {
                            div { class: "bookmark-folder-row", key: "{folder.id}",
                                if let Some(note_id) = id.clone() {
                                    label { input { r#type: "checkbox", checked: folder.contains_note, disabled: busy(),
                                        onclick: {
                                            let folder_id = folder.id.clone();
                                            let included = !folder.contains_note;
                                            move |event: MouseEvent| {
                                                event.prevent_default();
                                                run.call(BookmarkEdit::Membership { folder_id: folder_id.clone(), note_id: note_id.clone(), included });
                                            }
                                        }
                                    } "{folder.name}" }
                                } else { span { "{folder.name}" } }
                                if confirm.read().as_deref() != Some(folder.id.as_str()) {
                                    button { class: "text-button danger", disabled: busy(), onclick: {
                                        let uid = folder.id.clone(); move |_| confirm.set(Some(uid.clone()))
                                    }, {Message::BookmarkDeleteFolder.text()} }
                                } else {
                                    small { {Message::BookmarkKeepNotes.text()} }
                                    button { class: "button", disabled: busy(), onclick: {
                                        let uid = folder.id.clone(); move |_| run.call(BookmarkEdit::Delete { folder_id: uid.clone() })
                                    }, {Message::BookmarkConfirmDelete.text()} }
                                    button { class: "text-button", disabled: busy(), onclick: move |_| confirm.set(None), {Message::BookmarkCancel.text()} }
                                }
                            }
                        }
                    },
                    Some(Err(err)) => rsx! {
                        ErrorNotice { message: err.to_string() }
                        button { class: "button", onclick: move |_| folders.restart(), {Message::BookmarksRetry.text()} }
                    },
                    None => rsx! { Loading {} },
                }
                form { class: "bookmark-folder-create", onsubmit: move |event| {
                    event.prevent_default();
                    run.call(BookmarkEdit::Create { name: name(), note_id: create_note.clone() });
                },
                    label { {Message::BookmarkNewName.text()}
                        input { required: true, maxlength: "96", disabled: busy(), value: "{name}", oninput: move |event| name.set(event.value()) }
                    }
                    button { class: "button", r#type: "submit", disabled: busy() || name.read().trim().is_empty(),
                        {if on_note { Message::BookmarkCreateAndSave } else { Message::BookmarkCreateFolder }.text()}
                    }
                }
                if let Some(message) = error() { ErrorNotice { message } }
                button { class: "button", r#type: "button", disabled: busy(), onclick: move |_| state.bookmark_actions.panel.set(None), {Message::BookmarkClose.text()} }
            }
        }
    }
}
