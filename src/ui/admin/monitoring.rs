mod chart;
mod diagnostics;
mod failures;
mod peers;

use super::{api, commit_api_error, ErrorNotice, Loading, Message};
use crate::models::monitoring::{
    ConsumerSnapshot, NatsConnection, QueueHistory, QueueSnapshot, QUEUE_SAMPLE_MINUTES,
};
use crate::ui::{
    shared::Disclosure,
    time::{use_display_timezone, DetailTime},
};
use chart::{Chart, Plot, Point};
use diagnostics::problem_label;
use dioxus::prelude::*;
use lucide_dioxus::RefreshCw;

const DELAY_SECONDS: i64 = 300;

#[component]
pub(super) fn Monitoring() -> Element {
    let mut show_peers = use_signal(|| false);
    let peers_selected = show_peers();
    rsx! {
        div { class: "monitoring",
            h2 { {Message::AdminMonitoring.text()} }
            div { class: "query-tabs monitoring-views", role: "group", aria_label: Message::MonitoringViews.text(),
                button { class: "query-tab", r#type: "button", aria_pressed: !peers_selected,
                    onclick: move |_| show_peers.set(false), {Message::MonitoringQueues.text()}
                }
                button { class: "query-tab", r#type: "button", aria_pressed: peers_selected,
                    onclick: move |_| show_peers.set(true), {Message::PeerTitle.text()}
                }
            }
            if peers_selected { peers::Peers {} } else { QueueMonitoring {} }
        }
    }
}

#[component]
fn QueueMonitoring() -> Element {
    let mut snapshot = use_resource(api::monitoring::queue_snapshot);
    let mut history = use_resource(api::monitoring::queue_history);
    let timezone = use_display_timezone();
    let updating = snapshot.pending() || history.pending();

    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    use_future(move || async move {
        loop {
            gloo_timers::future::TimeoutFuture::new((QUEUE_SAMPLE_MINUTES * 60_000) as u32).await;
            if !snapshot.pending() {
                snapshot.restart();
            }
            if !history.pending() {
                history.restart();
            }
        }
    });

    rsx! {
        section { class: "monitor-section",
            header { class: "monitor-header",
                h3 { {Message::MonitoringQueueOverview.text()} }
                button { class: "button", r#type: "button", disabled: updating,
                    onclick: move |_| { snapshot.restart(); history.restart(); },
                    span { aria_hidden: "true", RefreshCw {} } {Message::QueueRefresh.text()}
                }
            }
            match snapshot.read().as_ref() {
                None => rsx! { Loading {} },
                Some(Err(error)) => {
                    commit_api_error(error);
                    rsx! { ErrorNotice { message: Message::MonitoringQueueUnavailable.text() } }
                }
                Some(Ok(q)) => rsx! {
                    p { class: "monitor-muted monitor-stamp",
                        {Message::QueueDiagnosticsObserved.text()} " · " DetailTime { value: q.observed_at.to_rfc3339() }
                    }
                    QueueOverview { snapshot: q.clone() }
                },
            }
        }
        section { class: "monitor-section",
            h3 { {Message::MonitoringQueueHistory.text()} }
            p { class: "monitor-muted", {Message::MonitoringQueueHistoryHint.text()} }
            match history.read().as_ref() {
                Some(Ok(history)) => queue_charts(history),
                Some(Err(error)) => {
                    commit_api_error(error);
                    rsx! { ErrorNotice { message: Message::MonitoringHistoryError.text() } }
                }
                None => rsx! { Loading {} },
            }
        }
        if let Some(Ok(q)) = snapshot.read().as_ref() {
            section { id: "monitor-connections", class: "monitor-section",
                h3 { {Message::MonitoringConnection.text()} }
                Disclosure { class: "monitor-card", label: Message::MonitoringConnectionDetails.text(),
                    div { class: "monitor-connection-body",
                        dl { class: "monitor-metrics", div {
                            dt { "NATS" }
                            dd { {nats_label(q.nats).text()} }
                        } }
                        div { class: "monitor-grid",
                            Stream { name: "NYATILAKE_FEDERATION / deliveries", value: q.deliveries.clone(), problem: q.deliveries_problem.clone() }
                            Stream { name: "NYATILAKE_JOBS / effects", value: q.effects.clone(), problem: q.effects_problem.clone() }
                        }
                        p { class: "monitor-muted", {Message::MonitoringWaitersHint.text()} }
                    }
                }
            }
        }
        failures::QueueFailures {
            snapshot: snapshot.read().as_ref().and_then(|result| result.as_ref().ok()).cloned(),
            diagnostics_timezone: timezone,
            on_refresh: move |_| { snapshot.restart(); history.restart(); },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SignalState {
    Problem,
    Healthy,
    Unknown,
}

fn queue_state(
    connection: NatsConnection,
    consumer: Option<&ConsumerSnapshot>,
    delayed_seconds: Option<i64>,
    known_errors: bool,
) -> (SignalState, Message) {
    if known_errors {
        (SignalState::Problem, Message::MonitoringCheckFailures)
    } else if delayed_seconds.is_some_and(|age| age >= DELAY_SECONDS) {
        (SignalState::Problem, Message::MonitoringCheckDelay)
    } else if connection != NatsConnection::Connected || consumer.is_none() {
        (SignalState::Unknown, Message::MonitoringCheckConnection)
    } else if consumer.is_some_and(|consumer| {
        consumer.pending > 0 && consumer.awaiting_ack == 0 && consumer.waiting == 0
    }) {
        (SignalState::Problem, Message::MonitoringCheckPull)
    } else {
        (SignalState::Healthy, Message::MonitoringNoAlert)
    }
}

#[component]
fn QueueOverview(snapshot: QueueSnapshot) -> Element {
    let (delivery, delivery_hint) = queue_state(
        snapshot.nats,
        snapshot.deliveries.as_ref(),
        snapshot.oldest_due_seconds,
        snapshot.retrying > 0 || snapshot.failed_last_hour > 0,
    );
    let (live, live_hint) = queue_state(
        snapshot.nats,
        snapshot.effects.as_ref(),
        snapshot.oldest_outbox_seconds,
        false,
    );
    rsx! {
        div { class: "monitor-grid",
            article { class: "monitor-card monitor-overview-card",
                header { class: "monitor-header",
                    h4 { {Message::MonitoringDeliveries.text()} }
                    Health { state: delivery }
                }
                dl { class: "monitor-metrics",
                    Metric { label: Message::QueuePending, value: snapshot.pending.to_string() }
                    Metric { label: Message::QueueRetrying, value: snapshot.retrying.to_string() }
                    Metric { label: Message::QueueLeased, value: snapshot.leased.to_string() }
                    Metric { label: Message::QueueFailed, value: snapshot.failed_last_hour.to_string() }
                    Metric { label: Message::QueueCancelled, value: snapshot.cancelled_last_hour.to_string() }
                    if let Some(age) = snapshot.oldest_due_seconds {
                        Metric { label: Message::MonitoringDueAge, value: age.max(0).to_string() }
                    }
                }
                p { class: "monitor-muted", {delivery_hint.text()} }
                if delivery_hint == Message::MonitoringCheckFailures {
                    a { href: "#monitor-delivery-failures", {Message::MonitoringFailuresAction.text()} }
                } else if delivery != SignalState::Healthy {
                    a { href: "#monitor-connections", {Message::MonitoringConnectionDetails.text()} }
                }
            }
            article { class: "monitor-card monitor-overview-card",
                header { class: "monitor-header",
                    h4 { {Message::MonitoringLive.text()} }
                    Health { state: live }
                }
                dl { class: "monitor-metrics",
                    Metric { label: Message::QueueOutbox, value: snapshot.outbox.to_string() }
                    if let Some(age) = snapshot.oldest_outbox_seconds {
                        Metric { label: Message::MonitoringOutboxAge, value: age.max(0).to_string() }
                    }
                    if let Some(consumer) = snapshot.effects {
                        Metric { label: Message::QueueUndelivered, value: consumer.pending.to_string() }
                        Metric { label: Message::QueueUnconfirmed, value: consumer.awaiting_ack.to_string() }
                    }
                }
                p { class: "monitor-muted", {live_hint.text()} }
                if live != SignalState::Healthy {
                    a { href: "#monitor-connections", {Message::MonitoringConnectionDetails.text()} }
                }
            }
        }
    }
}

#[component]
fn Health(state: SignalState) -> Element {
    let (label, style) = match state {
        SignalState::Problem => (Message::MonitoringCheck, "problem"),
        SignalState::Healthy => (Message::MonitoringHealthy, "healthy"),
        SignalState::Unknown => (Message::MonitoringUnknown, "unknown"),
    };
    rsx! { span { class: "monitor-badge monitor-badge-{style}", {label.text()} } }
}

#[component]
fn Metric(label: Message, value: String) -> Element {
    rsx! { div { dt { {label.text()} } dd { "{value}" } } }
}

fn queue_charts(history: &QueueHistory) -> Element {
    let pg = history
        .samples
        .iter()
        .map(|q| Point {
            at: q.observed_at,
            values: [
                Some(q.pending),
                Some(q.retrying),
                Some(q.leased),
                Some(q.failed_last_hour),
            ],
        })
        .collect();
    let broker = history
        .samples
        .iter()
        .map(|q| Point {
            at: q.observed_at,
            values: [q.deliveries_pending, q.deliveries_acks, None, None],
        })
        .collect();
    let outbox = history
        .samples
        .iter()
        .map(|q| Point {
            at: q.observed_at,
            values: [Some(q.outbox), q.effects_pending, q.effects_acks, None],
        })
        .collect();
    let plot = Plot::Lines {
        gap_minutes: QUEUE_SAMPLE_MINUTES + 1,
    };
    rsx! {
        div { class: "monitor-charts",
            Chart { title: Message::MonitoringDeliveryHistory, from: history.from, until: history.until,
                labels: &[Message::QueuePending, Message::QueueRetrying, Message::QueueLeased, Message::QueueFailed], points: pg, plot }
            Chart { title: Message::MonitoringBrokerHistory, from: history.from, until: history.until,
                labels: &[Message::QueueUndelivered, Message::QueueUnconfirmed], points: broker, plot }
            Chart { title: Message::MonitoringLive, from: history.from, until: history.until,
                labels: &[Message::QueueOutbox, Message::QueueUndelivered, Message::QueueUnconfirmed], points: outbox, plot }
        }
    }
}

#[component]
fn Stream(name: &'static str, value: Option<ConsumerSnapshot>, problem: Option<String>) -> Element {
    rsx! {
        div { class: "monitor-stream",
            h4 { "{name}" }
            if let Some(c) = value {
                dl { class: "monitor-metrics",
                    Metric { label: Message::QueueRetained, value: c.messages.to_string() }
                    Metric { label: Message::QueueUndelivered, value: c.pending.to_string() }
                    Metric { label: Message::QueueUnconfirmed, value: c.awaiting_ack.to_string() }
                    Metric { label: Message::QueueRedelivered, value: c.redelivered.to_string() }
                    Metric { label: Message::QueueWaiting, value: c.waiting.to_string() }
                }
            } else {
                p { class: "monitor-muted", {problem_label(problem.as_deref().unwrap_or_default()).text()} }
            }
        }
    }
}

fn nats_label(connection: NatsConnection) -> Message {
    match connection {
        NatsConnection::Connected => Message::MonitoringConnected,
        NatsConnection::Pending => Message::MonitoringConnecting,
        NatsConnection::Disconnected => Message::MonitoringDisconnected,
        NatsConnection::Unavailable => Message::QueueUnavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pulling_workers_are_not_jobs_and_missing_data_is_not_health() {
        let idle = ConsumerSnapshot {
            messages: 0,
            pending: 0,
            awaiting_ack: 0,
            redelivered: 0,
            waiting: 1,
        };
        assert_eq!(
            queue_state(NatsConnection::Connected, Some(&idle), None, false).0,
            SignalState::Healthy
        );
        assert_eq!(
            queue_state(NatsConnection::Connected, None, None, false).0,
            SignalState::Unknown
        );
        assert_eq!(
            queue_state(NatsConnection::Disconnected, None, None, true).0,
            SignalState::Problem
        );
    }
}
