mod retirement;

use super::super::{commit_api_error, ErrorNotice, Loading, Message, QuerySearchForm};
use super::chart::{Chart, Plot, Point};
use crate::api::monitoring;
use crate::models::federation_peers::{
    valid_prefix, Observation, Outcome, PeerHistory, PeerStatus, MAX_AUTHORITY_BYTES,
};
use crate::ui::{shared::NativeDisclosure, time::DetailTime};
use chrono::{DateTime, Utc};
use dioxus::prelude::*;
use lucide_dioxus::RefreshCw;

#[component]
pub(super) fn Peers() -> Element {
    let mut query = use_signal(String::new);
    let mut cursors = use_signal(Vec::<String>::new);
    let mut invalid_query = use_signal(|| false);
    let mut filter = use_signal(|| "all".to_owned());
    let mut sort = use_signal(|| "problems".to_owned());
    let mut expanded_chart = use_signal(|| None::<String>);
    let retirement_target = use_signal(|| None::<String>);

    let mut fleet = use_resource(|| monitoring::peer_history(None));
    let mut page = use_resource(move || {
        let after = cursors.read().last().cloned();
        let q = query();
        let filter = filter();
        let sort = sort();
        let query = (!q.is_empty()).then_some(q);
        async move { monitoring::page(after, query, Some(filter), Some(sort)).await }
    });
    let loading = page.pending();
    let response = page.read();
    let next_after = response
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .and_then(|page| page.next_after.clone());
    let has_previous = !cursors.read().is_empty();

    rsx! {
        section { class: "monitor-section",
            header { class: "monitor-header",
                h3 { {Message::PeerTitle.text()} }
                button { class: "button", r#type: "button", disabled: loading || fleet.pending(),
                    onclick: move |_| { page.restart(); fleet.restart(); },
                    span { aria_hidden: "true", RefreshCw {} }
                    {Message::QueueRefresh.text()}
                }
            }
            p { class: "monitor-muted", {Message::PeerHint.text()} }
            a { href: "#monitor-fleet", {Message::PeerFleetHistory.text()} }
            retirement::PeerRetirementLookup { target: retirement_target, on_change: move |_| page.restart() }
            div { class: "monitor-peer-controls",
                QuerySearchForm {
                    id: "peer-status-search", label: Message::PeerSearch.text(), initial: String::new(),
                    max_chars: MAX_AUTHORITY_BYTES, disabled: loading,
                    on_submit: move |value: String| {
                        let value = value.trim();
                        let valid = valid_prefix(value);
                        invalid_query.set(!valid);
                        if valid {
                            if query.peek().as_str() == value && cursors.peek().is_empty() {
                                page.restart();
                            } else {
                                query.set(value.to_owned());
                                cursors.write().clear();
                                expanded_chart.set(None);
                            }
                        }
                    }
                }
                div { class: "monitor-peer-selects",
                    label { {Message::PeerFilter.text()}
                        select { value: filter(), disabled: loading,
                            onchange: move |event| {
                                filter.set(event.value());
                                cursors.write().clear();
                                expanded_chart.set(None);
                            },
                            option { value: "all", {Message::PeerFilterAll.text()} }
                            option { value: "closed", {Message::PeerRetirementStopped.text()} }
                            option { value: "problems", {Message::PeerFilterProblems.text()} }
                            option { value: "successful", {Message::PeerFilterSuccessful.text()} }
                            option { value: "unobserved", {Message::PeerUnobserved.text()} }
                        }
                    }
                    label { {Message::PeerSort.text()}
                        select { value: sort(), disabled: loading,
                            onchange: move |event| {
                                sort.set(event.value());
                                cursors.write().clear();
                                expanded_chart.set(None);
                            },
                            option { value: "problems", {Message::PeerSortProblems.text()} }
                            option { value: "recent", {Message::PeerSortRecent.text()} }
                            option { value: "address", {Message::PeerSortAddress.text()} }
                        }
                    }
                }
            }
            if invalid_query() {
                ErrorNotice { message: Message::PeerInvalidSearch.text() }
            }
            if loading {
                Loading { label: Message::PeerLoading.text() }
            } else {
                match response.as_ref() {
                    Some(Ok(list)) if list.items.is_empty() => rsx! {
                        p { class: "monitor-empty", role: "status",
                            {if has_previous { Message::PeerEmptyPage }
                            else if query.read().is_empty() && filter.peek().as_str() == "all" { Message::PeerEmpty }
                            else { Message::PeerNoMatch }.text()}
                        }
                    },
                    Some(Ok(list)) => rsx! {
                        ul { class: "monitor-peers", role: "list",
                            for peer in &list.items {
                                PeerRow { key: "{peer.authority}", peer: peer.clone(), expanded_chart, retirement_target }
                            }
                        }
                    },
                    Some(Err(error)) => {
                        commit_api_error(error);
                        rsx! { ErrorNotice { message: Message::PeerLoadError.text() } }
                    }
                    None => rsx! { Loading { label: Message::PeerLoading.text() } },
                }
            }
            if has_previous || next_after.is_some() {
                nav { class: "queue-pages", aria_label: Message::PeerPages.text(),
                    button { class: "button", r#type: "button", disabled: loading || !has_previous,
                        onclick: move |_| { cursors.write().pop(); expanded_chart.set(None); }, {Message::AdminMembershipPrevious.text()}
                    }
                    button { class: "button", r#type: "button", disabled: loading || next_after.is_none(),
                        onclick: move |_| {
                            if let Some(after) = next_after.as_ref() {
                                cursors.write().push(after.clone());
                                expanded_chart.set(None);
                            }
                        }, {Message::AdminMembershipNext.text()}
                    }
                }
            }
        }
        section { class: "monitor-section", id: "monitor-fleet",
            h3 { {Message::PeerFleetHistory.text()} }
            p { class: "monitor-muted", {Message::PeerFleetHint.text()} }
            match fleet.read().as_ref() {
                Some(Ok(history)) => traffic_chart(history),
                Some(Err(error)) => {
                    commit_api_error(error);
                    rsx! { ErrorNotice { message: Message::MonitoringHistoryError.text() } }
                }
                None => rsx! { Loading {} },
            }
        }
    }
}

#[component]
fn PeerRow(
    peer: PeerStatus,
    mut expanded_chart: Signal<Option<String>>,
    mut retirement_target: Signal<Option<String>>,
) -> Element {
    let outbound = peer
        .outbound
        .as_ref()
        .map(|o| (o.last_result, o.last_attempt_at));
    let inbound = peer
        .inbound
        .as_ref()
        .map(|o| (o.last_result, o.last_attempt_at));
    let show_history = expanded_chart.read().as_deref() == Some(peer.authority.as_str());
    let authority = peer.authority.clone();
    let retirement_authority = peer.authority.clone();
    rsx! {
        li {
            NativeDisclosure { class: "monitor-card monitor-peer", trigger_class: "monitor-peer-summary",
                label: rsx! {
                    span { class: "monitor-authority",
                        strong { dir: "ltr", "{peer.authority}" }
                        if peer.closed {
                            span { class: "monitor-badge monitor-badge-problem", {Message::PeerRetirementStopped.text()} }
                        }
                    }
                    DirectionSummary { label: Message::PeerOutbound, arrow: "↗", latest: outbound }
                    DirectionSummary { label: Message::PeerInbound, arrow: "↙", latest: inbound }
                },
                div { class: "monitor-peer-details",
                    p { class: "monitor-muted", {Message::PeerTotalsHint.text()} }
                    div { class: "monitor-grid",
                        DirectionDetails { label: Message::PeerOutbound, observation: peer.outbound }
                        DirectionDetails { label: Message::PeerInbound, observation: peer.inbound }
                    }
                    if let Some(retry_at) = peer.next_outbound_retry_at {
                        p { class: "monitor-peer-retry",
                            strong { {Message::PeerNextOutboundRetry.text()} }
                            DetailTime { value: retry_at.to_rfc3339() }
                        }
                    }
                    a { href: "#peer-retirement", class: "button button-small",
                        onclick: move |_| retirement_target.set(Some(retirement_authority.clone())),
                        {Message::PeerRetirementOpen.text()}
                    }
                    button { class: "button button-small", r#type: "button", aria_expanded: show_history,
                        onclick: move |_| expanded_chart.set((!show_history).then(|| authority.clone())),
                        {if show_history { Message::PeerCloseHistory } else { Message::PeerOpenHistory }.text()}
                    }
                    if show_history {
                        PeerChart { key: "{peer.authority}", authority: peer.authority.clone() }
                    }
                }
            }
        }
    }
}

#[component]
fn DirectionSummary(
    label: Message,
    arrow: &'static str,
    latest: Option<(Outcome, DateTime<Utc>)>,
) -> Element {
    let (status, style) = match latest.map(|(outcome, _)| outcome) {
        Some(Outcome::Success) => (Message::PeerSuccess, "healthy"),
        Some(Outcome::Temporary) => (Message::PeerTemporary, "problem"),
        Some(Outcome::Rejected) => (Message::PeerRejected, "problem"),
        None => (Message::PeerUnobserved, "unknown"),
    };
    rsx! {
        span { class: "monitor-direction-summary",
            span { class: "monitor-muted", span { aria_hidden: "true", "{arrow} " } {label.text()} }
            span { class: "monitor-badge monitor-badge-{style}", {status.text()} }
            if let Some((_, at)) = latest { DetailTime { value: at.to_rfc3339() } }
        }
    }
}

#[component]
fn DirectionDetails(label: Message, observation: Option<Observation>) -> Element {
    rsx! {
        div { class: "monitor-direction-details",
            h4 { {label.text()} }
            if let Some(observation) = observation {
                dl { class: "monitor-metrics",
                    for (label, count) in [
                        (Message::PeerSuccess, observation.success_count),
                        (Message::PeerTemporary, observation.temporary_count),
                        (Message::PeerRejected, observation.rejected_count),
                    ] {
                        div { dt { {label.text()} } dd { "{count}" } }
                    }
                }
                p { class: "monitor-muted monitor-meta",
                    span { {Message::PeerLastSuccess.text()} }
                    if let Some(at) = observation.last_success_at {
                        DetailTime { value: at.to_rfc3339() }
                    } else {
                        span { {Message::PeerNoSuccess.text()} }
                    }
                }
                p { class: "monitor-muted monitor-meta", {Message::PeerLastHttp.text()}
                    if let Some(status) = observation.last_status { "{status}" }
                    else { {Message::PeerNoHttp.text()} }
                }
            } else {
                p { class: "monitor-muted", {Message::PeerUnobserved.text()} }
            }
        }
    }
}

#[component]
fn PeerChart(authority: String) -> Element {
    let mut response = use_resource(move || monitoring::peer_history(Some(authority.clone())));
    rsx! {
        div { class: "monitor-peer-chart",
        button { class: "button button-small", r#type: "button", disabled: response.pending(),
            onclick: move |_| response.restart(),
            {Message::PeerRefreshHistory.text()}
        }
        match response.read().as_ref() {
            Some(Ok(history)) => traffic_chart(history),
            Some(Err(error)) => {
                commit_api_error(error);
                rsx! {
                    ErrorNotice { message: Message::MonitoringHistoryError.text() }
                }
            }
            None => rsx! { Loading {} },
        }
        }
    }
}

fn traffic_chart(history: &PeerHistory) -> Element {
    let points = history
        .samples
        .iter()
        .map(|hour| Point {
            at: hour.bucket,
            values: [
                hour.outbound,
                hour.outbound_errors,
                hour.inbound,
                hour.inbound_errors,
            ],
        })
        .collect();
    rsx! {
        Chart { title: Message::PeerTrafficHistory, from: history.from, until: history.until,
            labels: &[Message::PeerOutbound, Message::PeerOutboundErrors, Message::PeerInbound, Message::PeerInboundErrors], points, plot: Plot::Hourly }
    }
}
