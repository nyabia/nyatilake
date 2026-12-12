use crate::{api, models::reports::MAX_REPORT_REASON_CHARS, ui::i18n::Message};
use dioxus::prelude::*;

#[component]
pub(crate) fn ReportForm(target_account_id: Option<String>, note_id: Option<String>) -> Element {
    let mut reason = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut result = use_signal(|| None::<Result<(), String>>);
    rsx! {
        div { class: "report-form",
            if matches!(result(), Some(Ok(()))) {
                p { role: "status", {Message::ReportSent.text()} }
            } else {
                label { {Message::ReportReason.text()}
                    textarea { required: true, maxlength: "{MAX_REPORT_REASON_CHARS}", value: "{reason}", disabled: busy(),
                        oninput: move |event| reason.set(event.value()), placeholder: Message::ReportReasonPlaceholder.text() }
                }
                p { class: "section-description", {Message::ReportPrivacy.text()} }
                if let Some(Err(message)) = result() { p { role: "alert", "{message}" } }
                button { class: "button", r#type: "button", disabled: busy() || reason().trim().is_empty(), onclick: move |_| {
                    if busy() { return; }
                    let target = target_account_id.clone();
                    let note = note_id.clone();
                    let text = reason();
                    busy.set(true);
                    result.set(None);
                    spawn(async move {
                        result.set(Some(api::reports::submit_report(target, note, text).await.map_err(|error| error.to_string())));
                        busy.set(false);
                    });
                }, if busy() { {Message::ReportSending.text()} } else { {Message::ReportSend.text()} } }
            }
        }
    }
}
