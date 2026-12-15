use super::Route;
use crate::ui::{
    composer::publishing::use_publication_origin, i18n::Message, note_navigation::use_note_link,
    AppState,
};
use crate::{
    api,
    models::note::{Note, Visibility},
};
use dioxus::core::current_scope_id;
use dioxus::prelude::*;
use lucide_dioxus::{
    Copy, EllipsisVertical, ExternalLink, MessageCircle, Pencil, PencilLine, Pin, Trash, Users,
};
use std::rc::Rc;

#[derive(Clone, PartialEq, Props)]
pub(super) struct NoteMenuItemProps {
    #[props(into)]
    label: String,
    href: Option<String>,
    action: Option<&'static str>,
    popup: Option<String>,
    popup_action: Option<&'static str>,
    reaction_popup: Option<String>,
    #[props(default)]
    danger: bool,
    #[props(default)]
    disabled: bool,
    onclick: Option<EventHandler<MouseEvent>>,
    #[props(extends = GlobalAttributes)]
    attributes: Vec<Attribute>,
    children: Element,
}

#[component]
pub(super) fn NoteMenuItem(props: NoteMenuItemProps) -> Element {
    let class = if props.danger {
        "action-popover-option note-menu-item danger"
    } else {
        "action-popover-option note-menu-item"
    };
    let content = rsx! {
        span { class: "note-menu-icon", aria_hidden: true, {props.children} }
        span { class: "note-menu-label", "{props.label}" }
    };
    if let Some(url) = props.href {
        return rsx! {
            a { class, href: url, target: "_blank", rel: "external nofollow noopener noreferrer", {content} }
        };
    }
    rsx! {
        button { class, r#type: "button", disabled: props.disabled, "data-action": props.action,
            "popovertarget": props.popup, "popovertargetaction": props.popup_action,
            "data-reaction-popup": props.reaction_popup,
            onclick: move |event| { if let Some(handler) = props.onclick { handler.call(event); } },
            ..props.attributes, {content}
        }
    }
}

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
    visibility: Visibility,
    interactive: bool,
    reaction_people: Option<String>,
    on_folders: Option<EventHandler<Option<Rc<MountedData>>>>,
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
    let mut reporting = use_signal(|| false);
    let report_note_id = note_id.clone();
    let (_, open) = use_note_link(note_id, public_id);
    let origin = use_publication_origin();
    let can_revise = owned_note.is_some();
    let pin_state = owned_note
        .as_ref()
        .filter(|note| matches!(note.visibility, Visibility::Public | Visibility::Home))
        .map(|note| note.profile_pinned);
    let mut pin_busy = use_signal(|| false);
    let mut pin_error = use_signal(|| None::<String>);
    let owner_action = use_callback(move |action| {
        let Some(note) = &owned_note else {
            return;
        };
        match action {
            OwnedAction::Edit => state.open_edit(
                note.id.clone(),
                note.public_id.clone(),
                Some(note.attachments.clone()),
                trigger.peek().clone(),
            ),
            OwnedAction::Redraft => {
                state.open_redraft(note.clone(), trigger.peek().clone(), origin.clone())
            }
            OwnedAction::Pin(pinned) if !pin_busy() => {
                pin_busy.set(true);
                pin_error.set(None);
                let note = note.clone();
                let mut state = state;
                spawn(async move {
                    match api::profile::set_profile_pin(note.id.clone(), pinned).await {
                        Ok(pinned) => {
                            let mut note = state
                                .changed_notes
                                .peek()
                                .get(&note.id)
                                .cloned()
                                .unwrap_or(note);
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

    let mut populated = use_signal(|| false);
    let mut feedback = use_signal(|| CopyFeedback::Idle);
    let (origin_label, origin_url) = if remote_author {
        (Message::NoteActionViewRemote, source_url.clone())
    } else {
        let available = matches!(visibility, Visibility::Public | Visibility::Home);
        (
            Message::NoteActionViewPublic,
            available.then(|| path.clone()),
        )
    };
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
            "data-note-shortcut": "more",
            "popovertarget": &id, disabled: !interactive, onmounted: move |event: MountedEvent| trigger.set(Some(event.data())),
            onclick: move |_| { feedback.set(CopyFeedback::Idle); pin_error.set(None); }, EllipsisVertical {}
        }
        div { class: "note-action-popover note-more-popover", id: &id, "popover": "auto",
            role: "group", aria_label: Message::NoteActionMore.text(),
            ontoggle: move |event| {
                if !*populated.peek() && super::popover_open(event) {
                    populated.set(true);
                }
            },
            NoteMenuItem { label: Message::NoteActionCopy.text(), autofocus: true, onclick: copy, Copy {} }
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
            if populated() {
                if let Some(file) = on_folders {
                    NoteMenuItem { label: Message::BookmarkFileNote.text(), action: "bookmark-folders",
                        popup: id.clone(), popup_action: "hide", aria_haspopup: "dialog",
                        onclick: move |_| file.call(trigger.peek().clone()), lucide_dioxus::FolderInput {} }
                }
                NoteMenuItem { label: Message::NoteActionThread.text(), popup: id.clone(), popup_action: "hide", onclick: open, MessageCircle {} }
                if let Some(url) = origin_url {
                    NoteMenuItem { label: origin_label.text(), href: url, ExternalLink {} }
                } else if remote_author {
                    NoteMenuItem { label: origin_label.text(), disabled: true, title: Message::NoteOriginMissing.text(), ExternalLink {} }
                }
                if let Some(popup) = reaction_people {
                    NoteMenuItem { label: Message::ReactionPeople.text(), reaction_popup: popup.clone(),
                        popup: popup.clone(), aria_controls: &popup, aria_haspopup: "dialog", Users {} }
                }
                if can_revise {
                    NoteMenuItem { label: Message::NoteActionEdit.text(), action: "edit", aria_haspopup: "dialog",
                        popup: id.clone(), popup_action: "hide", onclick: move |_| owner_action.call(OwnedAction::Edit), Pencil {} }
                    NoteMenuItem { label: Message::NoteActionRedraft.text(), action: "redraft", aria_haspopup: "dialog",
                        popup: id.clone(), popup_action: "hide", onclick: move |_| owner_action.call(OwnedAction::Redraft), PencilLine {} }
                }
                if (state.account)().is_some() && !can_revise {
                    NoteMenuItem { label: Message::ReportNote.text(), action: "report", aria_haspopup: "dialog",
                        popup: id.clone(), popup_action: "hide", onclick: move |_| reporting.set(true), lucide_dioxus::Flag {} }
                }
                if let Some(pinned) = pin_state {
                    NoteMenuItem { label: if pinned { Message::NoteActionUnpin.text() } else { Message::NoteActionPin.text() },
                        disabled: pin_busy(), onclick: move |_| owner_action.call(OwnedAction::Pin(!pinned)), Pin {} }
                }
                if let Some(message) = pin_error() {
                    small { class: "copy-feedback", role: "alert", "{message}" }
                }
                if let Some(on_delete) = on_delete {
                    NoteMenuItem { label: Message::NoteActionRemove.text(), danger: true, popup: id.clone(), popup_action: "hide",
                        onclick: move |_| on_delete.call(()), Trash {} }
                }
            }
        }
        if reporting() {
            crate::ui::reports::ReportDialog {
                target: crate::ui::reports::ReportTarget::Note(report_note_id),
                reporting, trigger,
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
