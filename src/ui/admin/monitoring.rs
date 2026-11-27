use super::{api, commit_api_error, ErrorNotice, Loading, Message};
use crate::models::ConsumerSnapshot;
use dioxus::prelude::*;

#[component]
pub(super) fn Monitoring() -> Element {
    let mut snapshot = use_server_future(api::queue_snapshot)?;
    rsx! {
        h2 { {Message::AdminMonitoring.text()} }
        button { class: "button", r#type: "button", onclick: move |_| snapshot.restart(), {Message::QueueRefresh.text()} }
        match snapshot() {
            None => rsx! { Loading {} },
            Some(Err(error)) => { commit_api_error(&error); rsx! { ErrorNotice { message: error.to_string() } } },
            Some(Ok(q)) => rsx! {
                p { time { datetime: q.observed_at.to_rfc3339(), "{q.observed_at}" } }
                h3 { "PostgreSQL" }
                dl { class: "queue-counts",
                    for (label, count) in [(Message::QueuePending, q.pending), (Message::QueueRetrying, q.retrying), (Message::QueueLeased, q.leased), (Message::QueueFailed, q.failed_last_hour), (Message::QueueCancelled, q.cancelled_last_hour), (Message::QueueOutbox, q.outbox)] {
                        dt { {label.text()} } dd { "{count}" }
                    }
                }
                Stream { name: "NYATILAKE_JOBS / effects", value: q.effects }
                Stream { name: "NYATILAKE_FEDERATION / deliveries", value: q.deliveries }
                p { {Message::QueueRecovery.text()} }
            },
        }
    }
}

#[component]
fn Stream(name: &'static str, value: Option<ConsumerSnapshot>) -> Element {
    rsx! {
        h3 { "{name}" }
        if let Some(c) = value {
            dl { class: "queue-counts",
                dt { {Message::QueueRetained.text()} } dd { "{c.messages}" }
                dt { {Message::QueueUndelivered.text()} } dd { "{c.pending}" }
                dt { {Message::QueueUnconfirmed.text()} } dd { "{c.awaiting_ack}" }
                dt { {Message::QueueRedelivered.text()} } dd { "{c.redelivered}" }
                dt { {Message::QueueWaiting.text()} } dd { "{c.waiting}" }
            }
        } else { p { role: "status", {Message::QueueUnavailable.text()} } }
    }
}
