use super::super::Message;
use crate::models::monitoring::{QueueFailure, QueueFailurePage, QueueSnapshot};
use crate::ui::i18n::queue_failure_label;
#[cfg(all(feature = "web", target_arch = "wasm32"))]
use dioxus::prelude::*;

pub(super) const FALLBACK_ID: &str = "queue-diagnostics-fallback";

pub(super) fn timestamp(value: &str, timezone: &str) -> String {
    crate::ui::time::format_note_time(value, timezone)
}

pub(super) fn state_label(state: &str) -> Message {
    match state {
        "delivered" => Message::QueueStateDelivered,
        "cancelled" => Message::QueueStateCancelled,
        "retrying" => Message::QueueStateRetrying,
        "leased" => Message::QueueStateLeased,
        "queued" => Message::QueueStateQueued,
        _ => Message::QueueStateFailed,
    }
}

pub(super) fn problem_label(code: &str) -> Message {
    match code {
        "runtime_unavailable" => Message::QueueProblemRuntime,
        "connection_unavailable" => Message::MonitoringCheckConnection,
        "stream_unavailable" => Message::QueueProblemStream,
        "consumer_unavailable" => Message::QueueProblemConsumer,
        "timeout" => Message::QueueProblemTimeout,
        _ => Message::QueueProblemUnknown,
    }
}

pub(super) fn failure_reason(code: &str) -> String {
    match code {
        "delivery unavailable" => Message::QueueReasonUnavailable.text(),
        "recipient no longer permitted" => Message::QueueReasonRecipient.text(),
        "delivery error" => Message::QueueReasonOther.text(),
        _ => code.to_owned(),
    }
}

pub(super) fn failure_label(failure: &QueueFailure, timezone: &str) -> String {
    let failed_at = failure
        .failed_at
        .map(|at| timestamp(&at.to_rfc3339(), timezone))
        .unwrap_or_default();
    queue_failure_label(
        &failure.activity_kind,
        failure.peer_host.as_deref().unwrap_or("—"),
        &state_label(&failure.state).text(),
        &failure_reason(&failure.reason),
        &failed_at,
    )
}

/// Stable, bounded text an operator can paste into a report: counts, state
/// tokens and diagnostic codes only — never payloads, URIs or tokens.
pub(super) fn diagnostics_text(
    snapshot: Option<&QueueSnapshot>,
    failures: Option<&QueueFailurePage>,
    current: Option<&QueueFailure>,
    timezone: &str,
) -> String {
    let mut lines = Vec::new();
    if let Some(snapshot) = snapshot {
        lines.push(format!(
            "{}: {}",
            Message::QueueDiagnosticsObserved.text(),
            timestamp(&snapshot.observed_at.to_rfc3339(), timezone)
        ));
        for (label, count) in [
            (Message::QueuePending, snapshot.pending),
            (Message::QueueRetrying, snapshot.retrying),
            (Message::QueueLeased, snapshot.leased),
            (Message::QueueFailed, snapshot.failed_last_hour),
            (Message::QueueCancelled, snapshot.cancelled_last_hour),
            (Message::QueueOutbox, snapshot.outbox),
        ] {
            lines.push(format!("{}: {count}", label.text()));
        }
        for (name, problem) in [
            ("effects", snapshot.effects_problem.as_deref()),
            ("deliveries", snapshot.deliveries_problem.as_deref()),
        ] {
            if let Some(code) = problem {
                lines.push(format!(
                    "{name}: {} ({code})",
                    Message::QueueProblemTitle.text()
                ));
            }
        }
    } else {
        lines.push(Message::MonitoringQueueUnavailable.text());
    }
    if let Some(page) = failures {
        lines.push(format!(
            "{}: {}",
            Message::QueueFailuresTitle.text(),
            page.items.len()
        ));
    }
    if let Some(failure) = current {
        lines.push(format!(
            "{}: #{} {} @{} {} ({}) {} {}",
            Message::QueueFailureDetail.text(),
            failure.sequence,
            failure.activity_kind,
            failure.peer_host.as_deref().unwrap_or("—"),
            state_label(&failure.state).text(),
            failure.reason,
            failure.attempts,
            failure
                .failed_at
                .map(|at| timestamp(&at.to_rfc3339(), timezone))
                .unwrap_or_default(),
        ));
    }
    lines.join("\n")
}

pub(super) async fn copy_text(text: &str) -> bool {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    if let Some(window) = web_sys::window().filter(|window| window.is_secure_context()) {
        let clipboard = window.navigator().clipboard();
        return !clipboard.is_undefined()
            && web_sys::js_sys::futures::JsFuture::from(clipboard.write_text(text))
                .await
                .is_ok();
    }
    let _ = text;
    false
}

pub(super) fn select_text(id: &str) {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        let eval = document::eval(
            r#"const element = document.getElementById(await dioxus.recv());
            if (element instanceof HTMLTextAreaElement) { element.focus(); element.select(); }"#,
        );
        let _ = eval.send(id.to_owned());
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    let _ = id;
}
