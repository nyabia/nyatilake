use super::{ActionPopover, NoteAction, Route};
use crate::ui::{i18n::Message, note_navigation::use_note_link};
use crate::models::Note;
use dioxus::core::current_scope_id;
use dioxus::prelude::*;
use lucide_dioxus::{EllipsisVertical, PencilLine};

#[derive(Clone, PartialEq)]
enum CopyFeedback {
    Idle,
    Copied,
    Select(String),
}

#[component]
pub(in crate::ui) fn NoteMenu(
    note_id: String,
    public_id: String,
    source_url: Option<String>,
    interactive: bool,
    on_delete: Option<EventHandler<()>>,
    /// The note itself when it can be redrafted (the viewer's own local,
    /// non-pure-renote note). Opening the composer must not delete it.
    on_redraft: Option<EventHandler<Note>>,
    redraft_note: Option<Note>,
) -> Element {
    let id = format!("note-more-{}", current_scope_id().0);
    let path = Route::NotePage {
        id: public_id.clone(),
    }
    .to_string();
    let (_, open) = use_note_link(note_id, public_id.clone());
    let mut feedback = use_signal(|| CopyFeedback::Idle);
    let copy = move |_| {
        let path = path.clone();
        let source = source_url.clone();
        spawn(async move {
            feedback.set(match copy_address(source, path).await {
                Ok(()) => CopyFeedback::Copied,
                Err(url) => CopyFeedback::Select(url),
            });
        });
    };
    rsx! {
        NoteAction {
            class_name: "note-action note-more-trigger", label: Message::NoteActionMore.text(),
            popup: id.clone(), disabled: !interactive, onclick: move |_| feedback.set(CopyFeedback::Idle), EllipsisVertical {}
        }
        ActionPopover { id: id.clone(), label: Message::NoteActionMore.text(),
            button { r#type: "button", class: "action-popover-option", autofocus: true, onclick: copy,
                {Message::NoteActionCopy.text()}
            }
            match feedback() {
                CopyFeedback::Idle => rsx! {},
                CopyFeedback::Copied => rsx! { small { class: "copy-feedback", role: "status", {Message::NoteActionCopied.text()} } },
                CopyFeedback::Select(address) => rsx! {
                    label { class: "copy-feedback", {Message::NoteActionSelect.text()}
                        input { readonly: true, value: address, onmounted: move |_event| {
                            #[cfg(all(feature = "web", target_arch = "wasm32"))]
                            {
                                use dioxus::web::WebEventExt;
                                use web_sys::wasm_bindgen::JsCast;
                                if let Some(field) = _event.data().try_as_web_event().and_then(|e| e.dyn_into::<web_sys::HtmlInputElement>().ok()) {
                                    let _ = field.focus();
                                    field.select();
                                    if field.owner_document()
                                        .and_then(|document| document.dyn_into::<web_sys::HtmlDocument>().ok())
                                        .is_some_and(|document| document.exec_command("copy").unwrap_or(false)) {
                                        feedback.set(CopyFeedback::Copied);
                                    }
                                }
                            }
                        } }
                    }
                },
            }
            button { r#type: "button", class: "action-popover-option", "popovertarget": &id, "popovertargetaction": "hide",
                onclick: open, {Message::NoteActionThread.text()}
            }
            if let (Some(on_redraft), Some(note)) = (on_redraft, redraft_note) {
                button { r#type: "button", class: "action-popover-option", "data-action": "redraft",
                    "popovertarget": &id, "popovertargetaction": "hide",
                    onclick: move |_| on_redraft.call(note.clone()),
                    PencilLine {} {Message::NoteActionRedraft.text()}
                }
            }
            Link { class: "action-popover-option", to: Route::RevisionPage { id: public_id },
                {if on_delete.is_some() { Message::NoteEditHistory } else { Message::NoteRevisions }.text()}
            }
            if let Some(on_delete) = on_delete {
                button { r#type: "button", class: "action-popover-option danger", "popovertarget": &id, "popovertargetaction": "hide",
                    onclick: move |_| on_delete.call(()), {Message::NoteActionRemove.text()}
                }
            }
        }
    }
}

async fn copy_address(source: Option<String>, path: String) -> Result<(), String> {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    if let Some(window) = web_sys::window() {
        let address = source
            .or_else(|| window.location().origin().ok().map(|origin| origin + &path))
            .unwrap_or(path);
        if window.is_secure_context() {
            let clipboard = window.navigator().clipboard();
            if !clipboard.is_undefined()
                && web_sys::js_sys::futures::JsFuture::from(clipboard.write_text(&address))
                    .await
                    .is_ok()
            {
                return Ok(());
            }
        }
        return Err(address);
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    let _ = source;
    Err(path)
}
