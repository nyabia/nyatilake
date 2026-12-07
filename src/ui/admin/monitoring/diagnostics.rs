use super::super::Message;
use crate::models::monitoring::{QueueFailure, QueueFailurePage, QueueSnapshot};
use crate::ui::i18n::{queue_failure_label, queue_trend_value};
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
        "stream_unavailable" => Message::QueueProblemStream,
        "consumer_unavailable" => Message::QueueProblemConsumer,
        "timeout" => Message::QueueProblemTimeout,
        _ => Message::QueueProblemUnknown,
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
        &failure.reason,
        &failed_at,
    )
}

/// Stable, bounded text an operator can paste into a report: counts, state
/// tokens and diagnostic codes only — never payloads, URIs or tokens.
pub(super) fn diagnostics_text(
    snapshot: &QueueSnapshot,
    failures: Option<&QueueFailurePage>,
    current: Option<&QueueFailure>,
    timezone: &str,
) -> String {
    let mut lines = vec![format!(
        "{}: {}",
        Message::QueueDiagnosticsObserved.text(),
        timestamp(&snapshot.observed_at.to_rfc3339(), timezone)
    )];
    for (label, count) in metric_labels().into_iter().zip(metric_counts(snapshot)) {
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

pub(super) fn metric_counts(snapshot: &QueueSnapshot) -> [i64; super::METRICS] {
    [
        snapshot.pending,
        snapshot.retrying,
        snapshot.leased,
        snapshot.failed_last_hour,
        snapshot.cancelled_last_hour,
        snapshot.outbox,
    ]
}

pub(super) fn metric_labels() -> [Message; super::METRICS] {
    [
        Message::QueuePending,
        Message::QueueRetrying,
        Message::QueueLeased,
        Message::QueueFailed,
        Message::QueueCancelled,
        Message::QueueOutbox,
    ]
}

pub(super) fn bar_percent(value: i64, max: i64) -> u32 {
    if max <= 0 || value <= 0 {
        return 0;
    }
    value.saturating_mul(100).div_euclid(max).clamp(0, 100) as u32
}

pub(super) fn trend_summary(label: &str, first: i64, last: i64) -> String {
    queue_trend_value(label, first, last)
}

pub(super) async fn copy_text(text: String) -> bool {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    if let Some(window) = web_sys::window().filter(|window| window.is_secure_context()) {
        let clipboard = window.navigator().clipboard();
        return !clipboard.is_undefined()
            && web_sys::js_sys::futures::JsFuture::from(clipboard.write_text(&text))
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
