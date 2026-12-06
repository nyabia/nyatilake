mod diagnostics;
mod failures;
mod peers;

use super::{api, commit_api_error, ErrorNotice, Loading, Message};
use crate::models::monitoring::{ConsumerSnapshot, QueueSnapshot};
use crate::ui::time::use_display_timezone;
use diagnostics::{
    bar_percent, metric_counts, metric_labels, problem_label, timestamp, trend_summary,
};
use dioxus::prelude::*;
use lucide_dioxus::{RefreshCw, TriangleAlert};

const METRICS: usize = 6;
const TREND_SAMPLES: usize = 12;

#[derive(Clone, Debug, PartialEq)]
struct Sample {
    observed_at: String,
    counts: [i64; METRICS],
}

impl Sample {
    fn from_snapshot(snapshot: &QueueSnapshot) -> Self {
        Self {
            observed_at: snapshot.observed_at.to_rfc3339(),
            counts: metric_counts(snapshot),
        }
    }
}

#[component]
pub(super) fn Monitoring() -> Element {
    let mut show_peers = use_signal(|| false);
    let peers_selected = show_peers();
    rsx! {
        h2 { {Message::AdminMonitoring.text()} }
        div { class: "query-tabs monitoring-views", role: "group", aria_label: Message::MonitoringViews.text(),
            button { class: "query-tab", r#type: "button", aria_pressed: !peers_selected,
                onclick: move |_| show_peers.set(false), {Message::MonitoringQueues.text()}
            }
            button { class: "query-tab", r#type: "button", aria_pressed: peers_selected,
                onclick: move |_| show_peers.set(true), {Message::PeerTitle.text()}
            }
        }
        div { hidden: peers_selected, QueueMonitoring {} }
        if peers_selected {
            peers::Peers {}
        }
    }
}

#[component]
fn QueueMonitoring() -> Element {
    let mut snapshot = use_server_future(api::monitoring::queue_snapshot)?;
    let mut samples = use_signal(Vec::<Sample>::new);
    let timezone = use_display_timezone();

    use_effect(move || {
        // Bind the resource value first: a `let Some(Ok(x)) = snapshot().as_ref()`
        // borrows a temporary that dies before the rest of the effect.
        let value = snapshot();
        let Some(Ok(current)) = value.as_ref() else {
            return;
        };
        let sample = Sample::from_snapshot(current);
        let mut history = samples.write();
        if history
            .last()
            .is_some_and(|last| last.observed_at == sample.observed_at)
        {
            return;
        }
        history.push(sample);
        let excess = history.len().saturating_sub(TREND_SAMPLES);
        history.drain(..excess);
    });

    let history = samples();

    rsx! {
        div { class: "queue-toolbar",
            button { class: "button", r#type: "button", onclick: move |_| snapshot.restart(),
                RefreshCw {} {Message::QueueRefresh.text()}
            }
        }
        match snapshot() {
            None => rsx! { Loading {} },
            Some(Err(error)) => {
                commit_api_error(&error);
                rsx! {
                    ErrorNotice { message: error.to_string() }
                    button { class: "button button-small", r#type: "button", onclick: move |_| snapshot.restart(),
                        {Message::QueueRefresh.text()}
                    }
                }
            }
            Some(Ok(q)) => {
                let counts = metric_counts(&q);
                let max = counts.into_iter().max().unwrap_or_default();
                let observed_at = q.observed_at.to_rfc3339();
                let observed_label = timestamp(&observed_at, &timezone);
                let rows = metric_labels()
                    .into_iter()
                    .zip(counts)
                    .map(|(label, count)| (label.text(), count))
                    .collect::<Vec<_>>();
                rsx! {
                    p { class: "section-description",
                        time { datetime: "{observed_at}", "{observed_label}" }
                    }
                    h3 { {Message::QueueCompareTitle.text()} }
                    CountBars { rows, max }
                    p { class: "section-description", {Message::QueueCompareHint.text()} }
                    if history.len() >= 2 {
                        h3 { {Message::QueueTrendTitle.text()} }
                        QueueTrend { history: history.clone() }
                    }
                    Stream {
                        name: "NYATILAKE_JOBS / effects",
                        value: q.effects.clone(),
                        problem: q.effects_problem.clone(),
                        on_refresh: move |_| snapshot.restart(),
                    }
                    Stream {
                        name: "NYATILAKE_FEDERATION / deliveries",
                        value: q.deliveries.clone(),
                        problem: q.deliveries_problem.clone(),
                        on_refresh: move |_| snapshot.restart(),
                    }
                    p { {Message::QueueRecovery.text()} }
                    failures::QueueFailures {
                        snapshot: q,
                        diagnostics_timezone: timezone.clone(),
                        on_refresh: move |_| snapshot.restart(),
                    }
                }
            }
        }
    }
}

/// One labelled bar per count. Each row carries its number once, visibly and
/// as the row's accessible label; the bar itself is decorative.
#[component]
fn CountBars(rows: Vec<(String, i64)>, max: i64) -> Element {
    rsx! {
        div { class: "queue-compare",
            for (label, count) in rows {
                div { key: "{label}", class: "queue-compare-row", role: "group", aria_label: "{label}: {count}",
                    span { class: "queue-compare-label", "{label}" }
                    span { class: "queue-compare-track", aria_hidden: "true",
                        span { class: "queue-compare-bar", style: "inline-size: {bar_percent(count, max)}%" }
                    }
                    span { class: "queue-compare-value", aria_hidden: "true", "{count}" }
                }
            }
        }
    }
}

#[component]
fn QueueTrend(history: Vec<Sample>) -> Element {
    rsx! {
        div { class: "queue-trend",
            for (index, label) in metric_labels().into_iter().enumerate() {
                {
                    let values: Vec<i64> = history.iter().map(|sample| sample.counts[index]).collect();
                    let peak = values.iter().copied().max().unwrap_or_default();
                    let first = values.first().copied().unwrap_or_default();
                    let last = values.last().copied().unwrap_or_default();
                    let summary = trend_summary(&label.text(), first, last);
                    rsx! {
                        div { class: "queue-trend-row", role: "group", aria_label: "{summary}",
                            span { class: "queue-trend-label", {label.text()} }
                            span { class: "queue-trend-bars", aria_hidden: "true",
                                for value in values.iter() {
                                    span { class: "queue-trend-bar", style: "block-size: {bar_percent(*value, peak)}%" }
                                }
                            }
                            span { class: "queue-trend-value", aria_hidden: "true", "{first} → {last}" }
                        }
                    }
                }
            }
        }
        p { class: "section-description", {Message::QueueTrendHint.text()} }
    }
}

#[component]
fn Stream(
    name: &'static str,
    value: Option<ConsumerSnapshot>,
    problem: Option<String>,
    on_refresh: EventHandler<()>,
) -> Element {
    rsx! {
        h3 { "{name}" }
        match value {
            Some(c) => {
                let rows = [
                    (Message::QueueRetained, c.messages as i64),
                    (Message::QueueUndelivered, c.pending as i64),
                    (Message::QueueUnconfirmed, c.awaiting_ack as i64),
                    (Message::QueueRedelivered, c.redelivered as i64),
                    (Message::QueueWaiting, c.waiting as i64),
                ]
                .into_iter()
                .map(|(label, count)| (label.text(), count))
                .collect::<Vec<_>>();
                let max = rows.iter().map(|(_, count)| *count).max().unwrap_or_default();
                rsx! { CountBars { rows, max } }
            }
            None => rsx! {
                div { class: "queue-problem", role: "status",
                    TriangleAlert {}
                    div {
                        p { {Message::QueueUnavailable.text()} }
                        if let Some(code) = problem.as_deref() {
                            p { class: "section-description", {problem_label(code).text()} }
                        }
                    }
                    button { class: "button button-small", r#type: "button", onclick: move |_| on_refresh.call(()),
                        {Message::QueueRecheck.text()}
                    }
                }
            },
        }
    }
}
