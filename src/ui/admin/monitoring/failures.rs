use super::super::{api, commit_api_error, ErrorNotice, Loading, Message};
use super::diagnostics::{
    copy_text, diagnostics_text, failure_label, failure_reason, select_text, state_label,
    timestamp, FALLBACK_ID,
};
use crate::models::monitoring::{QueueFailure, QueueFailurePage, QueueSnapshot};
use crate::ui::shared::Disclosure;
use dioxus::prelude::*;
use lucide_dioxus::{ClipboardCopy, RefreshCw};

#[component]
pub(super) fn QueueFailures(
    snapshot: Option<QueueSnapshot>,
    diagnostics_timezone: String,
    on_refresh: EventHandler<()>,
) -> Element {
    let mut cursors = use_signal(Vec::<i64>::new);
    let mut page = use_resource(move || {
        let before = cursors.read().last().copied();
        async move { api::monitoring::queue_failures(before).await }
    });
    let mut selected = use_signal(|| None::<i64>);
    let mut detail = use_resource(move || async move {
        match selected() {
            Some(sequence) => Some(api::monitoring::queue_failure(sequence).await),
            None => None,
        }
    });
    let mut confirming = use_signal(|| None::<i64>);
    let mut retry_message = use_signal(|| None::<String>);
    let busy = use_signal(|| false);
    let mut copied = use_signal(|| false);
    let mut copy_fallback = use_signal(|| None::<String>);
    let loading = page.pending() || busy();
    let copy_snapshot = snapshot.clone();
    let copy_timezone = diagnostics_timezone.clone();

    let select = use_callback(move |sequence: i64| {
        let expand = *selected.peek() != Some(sequence);
        selected.set(expand.then_some(sequence));
        confirming.set(None);
        retry_message.set(None);
        copied.set(false);
        copy_fallback.set(None);
    });

    rsx! {
        section { class: "monitor-section", id: "monitor-delivery-failures",
        h3 { {Message::QueueFailuresTitle.text()} }
        div { class: "queue-toolbar",
            button { class: "button button-small", r#type: "button", disabled: loading,
                onclick: move |_| {
                    page.restart();
                    detail.restart();
                    on_refresh.call(());
                },
                RefreshCw {} {Message::QueueFailuresRefresh.text()}
            }
            button { class: "button button-small", r#type: "button", onclick: move |_| {
                let page_value = page();
                let detail_value = detail();
                let text = diagnostics_text(
                    copy_snapshot.as_ref(),
                    page_value.as_ref().and_then(|result| result.as_ref().ok()),
                    detail_value
                        .as_ref()
                        .and_then(|option| option.as_ref())
                        .and_then(|result| result.as_ref().ok())
                        .filter(|failure| Some(failure.sequence) == *selected.peek()),
                    &copy_timezone,
                );
                copied.set(false);
                copy_fallback.set(None);
                spawn(async move {
                    if copy_text(&text).await {
                        copied.set(true);
                    } else {
                        copy_fallback.set(Some(text));
                    }
                });
            },
                ClipboardCopy {} {Message::QueueDiagnosticsCopy.text()}
            }
        }
        if copied() {
            span { class: "queue-copy-status", role: "status", {Message::QueueDiagnosticsCopied.text()} }
        }
        if let Some(text) = copy_fallback() {
            label { class: "queue-copy-fallback", {Message::QueueDiagnosticsSelect.text()}
                textarea { id: "{FALLBACK_ID}", readonly: true, value: "{text}", rows: "8",
                    onmounted: move |_| select_text(FALLBACK_ID)
                }
            }
        }
        if let Some(message) = retry_message() {
            p { class: "section-description", role: "status", "{message}" }
        }
        match page() {
            None => rsx! { Loading {} },
            Some(Err(error)) => {
                commit_api_error(&error);
                rsx! {
                    ErrorNotice { message: error.to_string() }
                    button { class: "button button-small", r#type: "button", onclick: move |_| page.restart(),
                        {Message::QueueFailuresRefresh.text()}
                    }
                }
            }
            Some(Ok(list)) => {
                let next_before = list.next_before;
                rsx! {
                    if list.items.is_empty() {
                        p { class: "section-description", {Message::QueueFailuresEmpty.text()} }
                    } else {
                        ul { class: "queue-failure-list",
                            for failure in list.items {
                                {
                                    let sequence = failure.sequence;
                                    let label = failure_label(&failure, &diagnostics_timezone);
                                    let state = failure.state.clone();
                                    let attempts = format!("{} {}", Message::QueueFailureAttempts.text(), failure.attempts);
                                    let peer = failure.peer_host.clone().unwrap_or_else(|| "—".into());
                                    rsx! {
                                        li { key: "{sequence}",
                                            button { class: "queue-failure-entry", r#type: "button",
                                                aria_current: (selected() == Some(sequence)).then_some("true"),
                                                aria_expanded: selected() == Some(sequence),
                                                aria_label: "{label}",
                                                disabled: loading,
                                                onclick: move |_| select.call(sequence),
                                                span { class: "queue-failure-main",
                                                    strong { "{failure.activity_kind}" }
                                                    span { "@{peer}" }
                                                }
                                                span { class: "queue-failure-meta",
                                                    span { class: "queue-state queue-state-{state}", {state_label(&state).text()} }
                                                    span { "{attempts}" }
                                                    span { {failure_reason(&failure.reason)} }
                                                }
                                            }
                                            if selected() == Some(sequence) {
                                                QueueFailureDetail {
                                                    sequence,
                                                    detail,
                                                    confirming,
                                                    retry_message,
                                                    busy,
                                                    loading,
                                                    page,
                                                    snapshot: snapshot.clone(),
                                                    timezone: diagnostics_timezone.clone(),
                                                    on_refresh,
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        nav { class: "queue-pages", aria_label: "{Message::QueueFailuresTitle.text()}",
                            button { class: "button button-small", r#type: "button",
                                disabled: loading || cursors.read().is_empty(),
                                onclick: move |_| { cursors.write().pop(); selected.set(None); },
                                {Message::AdminMembershipPrevious.text()}
                            }
                            button { class: "button button-small", r#type: "button",
                                disabled: loading || next_before.is_none(),
                                onclick: move |_| {
                                    if let Some(cursor) = next_before {
                                        cursors.write().push(cursor);
                                        selected.set(None);
                                    }
                                }, {Message::AdminMembershipNext.text()}
                            }
                        }
                    }
                }
            }
        }
        }
    }
}

#[component]
fn QueueFailureDetail(
    sequence: i64,
    mut detail: Resource<Option<Result<QueueFailure, ServerFnError>>>,
    mut confirming: Signal<Option<i64>>,
    mut retry_message: Signal<Option<String>>,
    mut busy: Signal<bool>,
    loading: bool,
    mut page: Resource<Result<QueueFailurePage, ServerFnError>>,
    snapshot: Option<QueueSnapshot>,
    timezone: String,
    on_refresh: EventHandler<()>,
) -> Element {
    rsx! {
        section { class: "settings-card queue-detail", aria_label: "{Message::QueueFailureDetail.text()}",
            h4 { {Message::QueueFailureDetail.text()} }
            match detail() {
                _ if detail.pending() => rsx! { Loading {} },
                None => rsx! { Loading {} },
                Some(None) => rsx! {},
                Some(Some(Err(error))) => {
                    commit_api_error(&error);
                    rsx! {
                        ErrorNotice { message: error.to_string() }
                        button { class: "button button-small", r#type: "button", onclick: move |_| detail.restart(),
                            {Message::QueueFailuresRefresh.text()}
                        }
                    }
                }
                Some(Some(Ok(failure))) if failure.sequence != sequence => rsx! { Loading {} },
                Some(Some(Ok(failure))) => {
                    let state = failure.state.clone();
                    let peer = failure.peer_host.clone().unwrap_or_else(|| "—".into());
                    let retryable = failure.can_retry;
                    let generation = failure.generation;
                    let failed_at = failure.failed_at.map(|at| at.to_rfc3339());
                    let next_attempt_at = failure.next_attempt_at.map(|at| at.to_rfc3339());
                    let text = diagnostics_text(snapshot.as_ref(), None, Some(&failure), &timezone);
                    rsx! {
                        dl { class: "queue-counts",
                            div { dt { {Message::QueueFailureSequence.text()} } dd { "#{failure.sequence}" } }
                            div { dt { {Message::QueueFailureKind.text()} } dd { "{failure.activity_kind}" } }
                            div { dt { {Message::QueueFailurePeer.text()} } dd { "{peer}" } }
                            div { dt { {Message::QueueFailureState.text()} } dd {
                                span { class: "queue-state queue-state-{state}", {state_label(&state).text()} }
                            } }
                            div { dt { {Message::QueueFailureAttempts.text()} } dd { "{failure.attempts}" } }
                            div { dt { {Message::QueueFailureReason.text()} } dd { {failure_reason(&failure.reason)} } }
                            div { dt { {Message::QueueFailureFailedAt.text()} } dd {
                                if let Some(value) = failed_at.as_deref() {
                                    time { datetime: "{value}", {timestamp(value, &timezone)} }
                                } else {
                                    "—"
                                }
                            } }
                            div { dt { {Message::QueueFailureNextAttempt.text()} } dd {
                                if let Some(value) = next_attempt_at.as_deref() {
                                    time { datetime: "{value}", {timestamp(value, &timezone)} }
                                } else {
                                    "—"
                                }
                            } }
                        }
                        if retryable {
                            if confirming() == Some(sequence) {
                                div { class: "queue-retry-confirm",
                                    p { {Message::QueueRetryConfirm.text()} }
                                    button { class: "button button-small button-primary", r#type: "button", disabled: busy() || loading,
                                        onclick: move |_| {
                                            if busy() { return; }
                                            busy.set(true);
                                            retry_message.set(None);
                                            spawn(async move {
                                                match api::monitoring::retry_delivery(sequence, generation).await {
                                                    Ok(()) => {
                                                        detail.restart();
                                                        page.restart();
                                                        on_refresh.call(());
                                                        retry_message.set(Some(Message::QueueRetryScheduled.text()));
                                                    }
                                                    Err(err) => {
                                                        commit_api_error(&err);
                                                        detail.restart();
                                                        page.restart();
                                                        retry_message.set(Some(format!("{} {err}", Message::QueueRetryFailed.text())));
                                                    }
                                                }
                                                if let Ok(mut confirming) = confirming.try_write() { *confirming = None; }
                                                if let Ok(mut busy) = busy.try_write() { *busy = false; }
                                            });
                                        }, {Message::QueueRetryConfirmAction.text()}
                                    }
                                    button { class: "button button-small", r#type: "button", disabled: busy(),
                                        onclick: move |_| { confirming.set(None); retry_message.set(None); },
                                        {Message::QueueRetryCancel.text()}
                                    }
                                }
                            } else {
                                button { class: "button button-small", r#type: "button", disabled: loading,
                                    onclick: move |_| { confirming.set(Some(sequence)); retry_message.set(None); },
                                    {Message::QueueRetry.text()}
                                }
                            }
                        } else {
                            p { class: "section-description", {Message::QueueRetryUnavailable.text()} }
                        }
                        Disclosure { class: "monitor-failure-diagnostics", label: Message::QueueDetailDiagnostics.text(),
                            label { class: "queue-copy-fallback", {Message::QueueDetailDiagnostics.text()}
                                textarea { readonly: true, value: "{text}", rows: "6" }
                            }
                        }
                    }
                }
            }
        }
    }
}
