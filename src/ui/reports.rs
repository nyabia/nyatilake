use crate::{api, models::reports::MAX_REPORT_REASON_CHARS, ui::i18n::Message};
use dioxus::core::current_scope_id;
use dioxus::prelude::*;
use lucide_dioxus::X;
use std::rc::Rc;

#[derive(Clone, PartialEq)]
pub(super) enum ReportTarget {
    Account(String),
    Note(String),
}

#[component]
pub(super) fn ReportDialog(
    target: ReportTarget,
    mut reporting: Signal<bool>,
    trigger: Signal<Option<Rc<MountedData>>>,
) -> Element {
    let mut reason = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut result = use_signal(|| None::<Result<(), String>>);
    let title_id = format!("report-dialog-title-{}", current_scope_id().0);
    let textarea_id = format!("report-reason-{}", current_scope_id().0);
    let title = match &target {
        ReportTarget::Note(_) => Message::ReportNote,
        ReportTarget::Account(_) => Message::ReportAccount,
    };
    let close = use_callback(move |()| {
        reporting.set(false);
        if let Some(opener) = trigger.peek().clone() {
            spawn(async move {
                let _ = opener.set_focus(true).await;
            });
        }
    });

    rsx! {
        dialog {
            class: "report-dialog",
            "closedby": "any",
            aria_labelledby: &title_id,
            onmounted: move |_event| {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                {
                    use web_sys::wasm_bindgen::JsCast;
                    if let Some(dialog) = _event.data().downcast::<web_sys::Element>()
                        .and_then(|el| el.dyn_ref::<web_sys::HtmlDialogElement>()) {
                        let _ = dialog.show_modal();
                    }
                }
            },
            onclick: move |event| event.stop_propagation(),
            oncancel: move |event: Event<CancelData>| {
                event.prevent_default();
                event.stop_propagation();
                close.call(());
            },
            header { class: "report-dialog-heading",
                h2 { id: &title_id, {title.text()} }
                button {
                    class: "icon-button report-dialog-close", r#type: "button",
                    aria_label: Message::ReportClose.text(), title: Message::ReportClose.text(),
                    onclick: move |_| close.call(()),
                    span { aria_hidden: "true", X {} }
                }
            }
            div { class: "report-form",
                if matches!(&target, ReportTarget::Note(_)) {
                    p { class: "report-target", {Message::ReportNoteTarget.text()} }
                }
                if matches!(&*result.read(), Some(Ok(()))) {
                    p { role: "status", {Message::ReportSent.text()} }
                    button { class: "button", r#type: "button", onclick: move |_| close.call(()), {Message::ReportClose.text()} }
                } else {
                    label { r#for: &textarea_id, {Message::ReportReason.text()}
                        textarea {
                            id: &textarea_id, required: true, autofocus: true,
                            maxlength: "{MAX_REPORT_REASON_CHARS}", value: "{reason}", disabled: busy(),
                            aria_invalid: result.read().as_ref().is_some_and(Result::is_err),
                            oninput: move |event| reason.set(event.value()),
                            placeholder: Message::ReportReasonPlaceholder.text()
                        }
                    }
                    p { class: "section-description", {Message::ReportPrivacy.text()} }
                    if let Some(Err(message)) = result() { p { role: "alert", "{message}" } }
                    button {
                        class: "button", r#type: "button", disabled: busy() || reason.read().trim().is_empty(),
                        onclick: move |_| {
                            if busy() || reason.peek().trim().is_empty() { return; }
                            let (account, note) = match &target {
                                ReportTarget::Note(id) => (None, Some(id.clone())),
                                ReportTarget::Account(id) => (Some(id.clone()), None),
                            };
                            let text = reason.peek().trim().to_owned();
                            busy.set(true);
                            result.set(None);
                            spawn(async move {
                                let response = api::reports::submit_report(account, note, text).await;
                                result.set(Some(response.map_err(|error| error.to_string())));
                                busy.set(false);
                            });
                        },
                        if busy() { {Message::ReportSending.text()} } else { {Message::ReportSend.text()} }
                    }
                }
            }
        }
    }
}
