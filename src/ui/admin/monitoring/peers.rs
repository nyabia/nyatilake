use super::super::{commit_api_error, ErrorNotice, Loading, Message, QuerySearchForm};
use crate::api::monitoring;
use crate::models::federation_peers::{
    valid_prefix, Observation, Outcome, PeerStatus, MAX_AUTHORITY_BYTES,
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
    let mut page = use_resource(move || {
        let after = cursors.read().last().cloned();
        let query = query.read();
        let q = (!query.is_empty()).then(|| query.to_string());
        async move { monitoring::page(after, q).await }
    });
    let loading = matches!(page.state().cloned(), UseResourceState::Pending);
    let page_state = page;
    let response = page_state.read();
    let next_after = response
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .and_then(|page| page.next_after.as_deref())
        .map(str::to_owned);
    let has_previous = !cursors.read().is_empty();

    rsx! {
        section { class: "peer-status-view", aria_labelledby: "peer-status-heading",
            div { class: "peer-status-heading",
                h3 { id: "peer-status-heading", {Message::PeerTitle.text()} }
                button { class: "button", r#type: "button", disabled: loading,
                    onclick: move |_| page.restart(),
                    span { class: "peer-status-refresh-icon", aria_hidden: "true", RefreshCw {} }
                    {Message::QueueRefresh.text()}
                }
            }
            p { class: "section-description peer-status-hint", {Message::PeerHint.text()} }
            QuerySearchForm {
                id: "peer-status-search", label: Message::PeerSearch.text(), initial: String::new(),
                max_chars: MAX_AUTHORITY_BYTES, disabled: loading,
                on_submit: move |value: String| {
                    let valid = valid_prefix(&value);
                    invalid_query.set(!valid);
                    if valid {
                        if *query.peek() == value && cursors.peek().is_empty() {
                            page.restart();
                        } else {
                            query.set(value);
                            cursors.write().clear();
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
                        p { class: "section-description peer-status-empty", role: "status",
                            {if has_previous {
                                Message::PeerEmptyPage
                            } else if query.read().is_empty() {
                                Message::PeerEmpty
                            } else {
                                Message::PeerNoMatch
                            }.text()}
                        }
                    },
                    Some(Ok(list)) => rsx! {
                        ul { class: "peer-status-list", role: "list",
                            for peer in &list.items {
                                PeerRow { key: "{peer.authority}", peer: peer.clone() }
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
                        onclick: move |_| { cursors.write().pop(); }, {Message::AdminMembershipPrevious.text()}
                    }
                    button { class: "button", r#type: "button", disabled: loading || next_after.is_none(),
                        onclick: move |_| {
                            if let Some(after) = next_after.as_ref() {
                                cursors.write().push(after.clone());
                            }
                        }, {Message::AdminMembershipNext.text()}
                    }
                }
            }
        }
    }
}

#[component]
fn PeerRow(peer: PeerStatus) -> Element {
    let outbound = peer
        .outbound
        .as_ref()
        .map(|o| (o.last_result, o.last_attempt_at));
    let inbound = peer
        .inbound
        .as_ref()
        .map(|o| (o.last_result, o.last_attempt_at));
    rsx! {
        li {
            NativeDisclosure { class: "peer-status-row", trigger_class: "peer-status-summary",
                label: rsx! {
                    strong { class: "peer-status-authority", dir: "ltr", "{peer.authority}" }
                    DirectionSummary { label: Message::PeerOutbound, latest: outbound }
                    DirectionSummary { label: Message::PeerInbound, latest: inbound }
                },
                div { class: "peer-status-details",
                    DirectionDetails { label: Message::PeerOutbound, observation: peer.outbound }
                    DirectionDetails { label: Message::PeerInbound, observation: peer.inbound }
                    if let Some(retry_at) = peer.next_outbound_retry_at {
                        p { class: "peer-status-retry",
                            strong { {Message::PeerNextOutboundRetry.text()} }
                            DetailTime { value: retry_at.to_rfc3339() }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn DirectionSummary(label: Message, latest: Option<(Outcome, DateTime<Utc>)>) -> Element {
    let (status, style) = match latest.map(|(outcome, _)| outcome) {
        Some(Outcome::Success) => (Message::PeerSuccess, "peer-result-success"),
        Some(Outcome::Temporary) => (Message::PeerTemporary, "peer-result-temporary"),
        Some(Outcome::Rejected) => (Message::PeerRejected, "peer-result-rejected"),
        None => (Message::PeerUnobserved, "peer-result-unobserved"),
    };
    rsx! {
        span { class: "peer-direction-summary",
            span { class: "peer-direction-label", {label.text()} }
            span { class: "peer-result {style}", {status.text()} }
            if let Some((_, at)) = latest {
                DetailTime { value: at.to_rfc3339() }
            }
        }
    }
}

#[component]
fn DirectionDetails(label: Message, observation: Option<Observation>) -> Element {
    rsx! {
        div { class: "peer-direction-details",
            h4 { {label.text()} }
            if let Some(observation) = observation {
                dl { class: "peer-result-counts",
                    for (label, count) in [
                        (Message::PeerSuccess, observation.success_count),
                        (Message::PeerTemporary, observation.temporary_count),
                        (Message::PeerRejected, observation.rejected_count),
                    ] {
                        div {
                            dt { {label.text()} }
                            dd { "{count}" }
                        }
                    }
                }
                p { class: "peer-observation-meta",
                    span { {Message::PeerLastSuccess.text()} }
                    if let Some(at) = observation.last_success_at {
                        DetailTime { value: at.to_rfc3339() }
                    } else {
                        span { {Message::PeerNoSuccess.text()} }
                    }
                }
                if let Some(status) = observation.last_status {
                    p { class: "peer-observation-meta", {Message::PeerLastHttp.text()} " {status}" }
                }
            } else {
                p { class: "section-description", {Message::PeerUnobserved.text()} }
            }
        }
    }
}
