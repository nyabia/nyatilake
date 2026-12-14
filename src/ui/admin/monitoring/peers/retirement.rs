use super::super::super::{commit_api_error, ErrorNotice, Loading, Message};
use crate::api::monitoring;
use crate::models::federation_peers::{PeerAction, PeerRetirement, MAX_AUTHORITY_BYTES};
use dioxus::prelude::*;

enum Request {
    Lookup,
    PreparePurge,
    Manage(PeerAction),
}

#[component]
pub(super) fn PeerRetirementLookup(
    mut target: Signal<Option<String>>,
    on_change: EventHandler<()>,
) -> Element {
    let mut input = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut result = use_signal(|| None::<Result<PeerRetirement, String>>);
    let mut armed = use_signal(|| false);
    let mut confirmation = use_signal(String::new);
    let mut done = use_signal(|| false);

    let request = use_callback(move |(authority, request): (String, Request)| {
        if *busy.peek() || authority.trim().is_empty() {
            return;
        }
        busy.set(true);
        input.set(authority.clone());
        result.set(None);
        armed.set(false);
        confirmation.set(String::new());
        done.set(false);

        spawn(async move {
            let preparing = matches!(request, Request::PreparePurge);
            let managing = matches!(request, Request::Manage(_));
            let response = match request {
                Request::Manage(action) => monitoring::manage_peer(authority, action).await,
                Request::Lookup | Request::PreparePurge => {
                    monitoring::peer_retirement(authority).await
                }
            };
            match response {
                Ok(state) => {
                    input.set(state.authority.clone());
                    armed.set(preparing && state.closed);
                    result.set(Some(Ok(state)));
                    if managing {
                        done.set(true);
                        on_change.call(());
                    }
                }
                Err(err) => {
                    commit_api_error(&err);
                    result.set(Some(Err(err.to_string())));
                }
            }
            busy.set(false);
        });
    });
    use_effect(move || {
        if !busy() {
            if let Some(authority) = target() {
                target.set(None);
                request.call((authority, Request::Lookup));
            }
        }
    });

    rsx! {
        section { class: "monitor-card monitor-retirement", id: "peer-retirement",
            h4 { {Message::PeerRetirementTitle.text()} }
            p { class: "monitor-muted", {Message::PeerRetirementHint.text()} }
            form { onsubmit: move |event| {
                    event.prevent_default();
                    request.call((input(), Request::Lookup));
                },
                label { r#for: "peer-retirement-authority", {Message::PeerRetirementAuthority.text()}
                    input { id: "peer-retirement-authority", dir: "ltr", maxlength: MAX_AUTHORITY_BYTES,
                        required: true, disabled: busy(), value: "{input}",
                        oninput: move |event| {
                            input.set(event.value());
                            result.set(None);
                            done.set(false);
                        }
                    }
                }
                button { class: "button", r#type: "submit", disabled: busy(), {Message::PeerRetirementLookup.text()} }
            }
            div { class: "monitor-retirement-panel", aria_live: "polite",
                if busy() { Loading {} }
                if done() { p { role: "status", {Message::PeerRetirementDone.text()} } }
                if let Some(Err(message)) = result() {
                    ErrorNotice { message }
                    p { class: "monitor-muted", {Message::PeerRetirementError.text()} }
                }
                if let Some(Ok(state)) = result() {
                    p {
                        strong { dir: "ltr", "{state.authority}" } " · "
                        {if state.closed { Message::PeerRetirementStopped } else { Message::PeerRetirementActive }.text()}
                    }
                    dl { class: "monitor-metrics",
                        div { dt { {Message::PeerRetirementAccounts.text()} } dd { "{state.counts.accounts}" } }
                        div { dt { {Message::PeerRetirementNotes.text()} } dd { "{state.counts.notes}" } }
                        div { dt { {Message::PeerRetirementMedia.text()} } dd { "{state.counts.media}" } }
                        div { dt { {Message::PeerRetirementFollows.text()} } dd { "{state.counts.follows}" } }
                        div { dt { {Message::PeerRetirementPending.text()} } dd { "{state.counts.pending}" } }
                    }
                    div { class: "monitor-retirement-actions",
                        button { class: "button", r#type: "button",
                            onclick: move |_| {
                                let action = if state.closed { PeerAction::Resume } else { PeerAction::Stop };
                                request.call((input(), Request::Manage(action)));
                            },
                            {if state.closed { Message::PeerRetirementResume } else { Message::PeerRetirementStop }.text()}
                        }
                        if state.closed && !armed() {
                            button { class: "button", r#type: "button",
                                onclick: move |_| request.call((input(), Request::PreparePurge)),
                                {Message::PeerRetirementPrepare.text()}
                            }
                        }
                    }
                    if state.closed && armed() {
                        p { class: "monitor-retirement-warning", {Message::PeerRetirementWarning.text()} }
                        label { r#for: "peer-retirement-confirm", {Message::PeerRetirementConfirm.text()}
                            input { id: "peer-retirement-confirm", dir: "ltr", maxlength: MAX_AUTHORITY_BYTES,
                                autocomplete: "off", value: "{confirmation}", oninput: move |event| confirmation.set(event.value()) }
                        }
                        button { id: "peer-retirement-purge", class: "button", r#type: "button",
                            disabled: confirmation() != state.authority,
                            onclick: move |_| {
                                let action = PeerAction::Purge { confirmation: confirmation(), expected: state.counts };
                                request.call((state.authority.clone(), Request::Manage(action)));
                            },
                            {Message::PeerRetirementPurge.text()}
                        }
                    }
                }
            }
        }
    }
}
