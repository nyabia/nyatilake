use crate::{
    contracts::operations::FleetSnapshot,
    ui::{i18n::Message, time::DetailTime, AppState},
};
use dioxus::prelude::*;

#[component]
pub(super) fn ServerStatus(digest: String) -> Element {
    let state = use_context::<AppState>();
    if !state
        .account
        .read()
        .as_ref()
        .is_some_and(|account| account.is_admin)
    {
        return rsx! {};
    }
    rsx! { StatusPoll { digest } }
}

#[component]
fn StatusPoll(digest: String) -> Element {
    let reading = use_signal(|| None::<Result<Option<FleetSnapshot>, ServerFnError>>);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        let (_, retry_catalog) = super::use_widget_catalog();
        use_future(move || {
            let digest = digest.clone();
            let mut reading = reading;
            async move {
                loop {
                    let result = crate::api::extensions::server_status(digest.clone()).await;
                    let role_lost = match &result {
                        Err(ServerFnError::ServerError {
                            code: 401 | 403, ..
                        }) => true,
                        Err(ServerFnError::Request(error)) => {
                            matches!(error.status_code(), Some(401 | 403))
                        }
                        _ => false,
                    };
                    reading.set(Some(result));
                    if role_lost {
                        retry_catalog.call(());
                        break;
                    }
                    gloo_timers::future::TimeoutFuture::new(15_000).await;
                }
            }
        });
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    let _ = digest;

    rsx! {
        section { class: "deck-server-status",
            h3 { {Message::DeckServerStatus.text()} }
            match reading.read().as_ref() {
                Some(Ok(Some(snapshot))) => rsx! { Metrics { snapshot: *snapshot } },
                Some(Ok(None)) => status_note(Message::OpsStale),
                Some(Err(_)) => status_note(Message::DeckServerStatusUnavailable),
                None => status_note(Message::DeckServerStatusLoading),
            }
        }
    }
}

fn status_note(message: Message) -> Element {
    rsx! { p { class: "deck-widget-secondary", role: "status", {message.text()} } }
}

#[component]
fn Metrics(snapshot: FleetSnapshot) -> Element {
    let metrics = [
        (Message::DeckServerStatusWeb, snapshot.web),
        (Message::DeckServerStatusWorkers, snapshot.workers),
        (Message::DeckServerStatusUsers, snapshot.active_users),
        (Message::OpsQueue, snapshot.queue_depth),
    ];
    rsx! {
        dl {
            for (label, value) in metrics {
                div { dt { {label.text()} } dd { "{value}" } }
            }
            if snapshot.queue_depth > 0 {
                div { dt { {Message::OpsAge.text()} } dd { "{snapshot.queue_age}" } }
            }
        }
        p { class: "deck-widget-secondary deck-server-status-observed",
            {Message::DeckServerStatusObserved.text()} " · "
            DetailTime { value: snapshot.sampled_at.to_rfc3339() }
        }
    }
}
