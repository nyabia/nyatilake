use super::Route;
use crate::ui::{i18n::Message, note_navigation::use_note_link, AppState};
use crate::{api, models::{Note, Visibility}};
use dioxus::core::current_scope_id;
use dioxus::prelude::*;
use lucide_dioxus::{Copy, EllipsisVertical, ExternalLink, MessageCircle, Pencil, PencilLine, Pin, Trash, Users};
use std::rc::Rc;

#[derive(Clone, PartialEq)]
enum CopyFeedback {
    Idle,
    Copied,
    Select(String),
}

enum OwnedAction {
    Edit,
    Redraft,
    Pin(bool),
}

#[component]
pub(in crate::ui) fn NoteMenu(
    note_id: String,
    public_id: String,
    source_url: Option<String>,
    remote_author: bool,
    interactive: bool,
    reaction_people: Option<String>,
    on_delete: Option<EventHandler<()>>,
    /// The viewer's own local, non-pure-renote note.
    owned_note: Option<Note>,
) -> Element {
    let state = use_context::<AppState>();
    let mut trigger = use_signal(|| None::<Rc<MountedData>>);
    let id = format!("note-more-{}", current_scope_id().0);
    let path = Route::NotePage {
        id: public_id.clone(),
    }
    .to_string();
    let (_, open) = use_note_link(note_id, public_id);
    let can_revise = owned_note.is_some();
    let pin_state = owned_note.as_ref()
        .filter(|note| matches!(note.visibility, Visibility::Public | Visibility::Home))
        .map(|note| note.profile_pinned);
    let mut pin_busy = use_signal(|| false);
    let mut pin_error = use_signal(|| None::<String>);
    let owner_action = use_callback(move |action| {
        let Some(note) = &owned_note else { return; };
        match action {
            OwnedAction::Edit => state.open_edit(
                note.id.clone(), note.public_id.clone(), Some(note.attachments.clone()), trigger.peek().clone(),
            ),
            OwnedAction::Redraft => state.open_redraft(note.clone(), trigger.peek().clone()),
            OwnedAction::Pin(pinned) if !pin_busy() => {
                pin_busy.set(true);
                pin_error.set(None);
                let note = note.clone();
                let mut state = state;
                spawn(async move {
                    match api::set_profile_pin(note.id.clone(), pinned).await {
                        Ok(pinned) => {
                            let mut note = state.changed_notes.peek().get(&note.id).cloned().unwrap_or(note);
                            note.profile_pinned = pinned;
                            state.note_changed(note);
                            state.profile_pins_revision += 1;
                        }
                        Err(error) => pin_error.set(Some(error.to_string())),
                    }
                    pin_busy.set(false);
                });
            }
            OwnedAction::Pin(_) => {}
        }
    });

    let mut feedback = use_signal(|| CopyFeedback::Idle);
    let origin_url = source_url.clone().or_else(|| (!remote_author).then(|| path.clone()));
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
        button { class: "note-action note-more-trigger", r#type: "button", aria_label: Message::NoteActionMore.text(),
            "popovertarget": &id, disabled: !interactive, onmounted: move |event: MountedEvent| trigger.set(Some(event.data())),
            onclick: move |_| { feedback.set(CopyFeedback::Idle); pin_error.set(None); }, EllipsisVertical {}
        }
        div { class: "note-action-popover note-more-popover", id: &id, "popover": "auto",
            role: "group", aria_label: Message::NoteActionMore.text(),
            button { r#type: "button", class: "action-popover-option", autofocus: true, onclick: copy,
                Copy {} span { {Message::NoteActionCopy.text()} }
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
                onclick: open, MessageCircle {} span { {Message::NoteActionThread.text()} }
            }
            if let Some(url) = origin_url {
                a { class: "action-popover-option", href: url, target: "_blank", rel: "external nofollow noopener noreferrer",
                    ExternalLink {} span { {Message::NoteActionOrigin.text()} }
                }
            } else {
                button { r#type: "button", class: "action-popover-option", disabled: true, title: Message::NoteOriginMissing.text(),
                    ExternalLink {} span { {Message::NoteActionOrigin.text()} }
                }
            }
            if let Some(popup) = reaction_people {
                button { r#type: "button", class: "action-popover-option",
                    "data-reaction-popup": &popup, "popovertarget": &popup, aria_controls: &popup, aria_haspopup: "dialog",
                    Users {} span { {Message::ReactionPeople.text()} }
                }
            }
            if can_revise {
                button { r#type: "button", class: "action-popover-option", "data-action": "edit", aria_haspopup: "dialog",
                    "popovertarget": &id, "popovertargetaction": "hide",
                    onclick: move |_| owner_action.call(OwnedAction::Edit),
                    Pencil {} span { {Message::NoteActionEdit.text()} }
                }
                button { r#type: "button", class: "action-popover-option", "data-action": "redraft",
                    "popovertarget": &id, "popovertargetaction": "hide",
                    onclick: move |_| owner_action.call(OwnedAction::Redraft),
                    PencilLine {} span { {Message::NoteActionRedraft.text()} }
                }
            }
            if let Some(pinned) = pin_state {
                button { r#type: "button", class: "action-popover-option", disabled: pin_busy(),
                    onclick: move |_| owner_action.call(OwnedAction::Pin(!pinned)),
                    Pin {} span { {if pinned { Message::NoteActionUnpin.text() } else { Message::NoteActionPin.text() }} }
                }
            }
            if let Some(message) = pin_error() {
                small { class: "copy-feedback", role: "alert", "{message}" }
            }
            if let Some(on_delete) = on_delete {
                button { r#type: "button", class: "action-popover-option danger", "popovertarget": &id, "popovertargetaction": "hide",
                    onclick: move |_| on_delete.call(()), Trash {} span { {Message::NoteActionRemove.text()} }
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
