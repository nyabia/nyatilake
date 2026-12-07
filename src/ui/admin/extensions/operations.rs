use super::{ErrorNotice, Loading, Message};
use crate::{
    api::operations,
    contracts::operations::{Limits, Node},
    extensions::OperationsPoint,
    ui::shared::NativeDisclosure,
};
use dioxus::prelude::*;

fn explanation(reason: &str) -> Message {
    match reason {
        "manual" => Message::OpsManual,
        "metrics" => Message::OpsMetrics,
        "warming" => Message::OpsWarm,
        "no_web" => Message::OpsNoWeb,
        "no_worker" => Message::OpsNoWorker,
        "users" => Message::OpsUsersFull,
        "depth" => Message::OpsJobsFull,
        "age" => Message::OpsQueueOld,
        "hysteresis" => Message::OpsMargin,
        "open" => Message::OpsReady,
        "other" => Message::OpsOther,
        _ => Message::OpsStale,
    }
}

#[component]
pub(super) fn OperationsPanel(id: String, digest: String, point: OperationsPoint) -> Element {
    let mut data = use_server_future(use_reactive(
        (&id, &digest, &point),
        |(id, digest, point)| operations::status(id, digest, point),
    ))?;
    let Some(result) = data() else {
        return rsx! { Loading {} };
    };
    let s = match result {
        Ok(value) => value,
        Err(err) => return rsx! { ErrorNotice { message: err.to_string() } },
    };
    let load = point == OperationsPoint::NodeLoad;
    let sampled = s
        .sampled
        .map(|t| t.format("%F %T").to_string())
        .unwrap_or_else(|| "—".into());
    rsx! {
        section { class: "settings-card",
            h4 { {if load {Message::OpsLoad} else {Message::OpsPolicy}.text()} }
            dl { class: "storage-details",
                div { dt { {Message::OpsSample.text()} } dd { "{sampled}" if !s.current { " · " {Message::OpsStale.text()} } } }
                div { dt { {Message::OpsUsers.text()} } dd { "{s.active_users}" } }
                div { dt { {Message::OpsWeb.text()} } dd { "{s.web}" } }
                div { dt { {Message::OpsWorkers.text()} } dd { "{s.workers}" } }
                div { dt { {Message::OpsQueue.text()} } dd { "{s.queue_depth}" } }
                div { dt { {Message::OpsAge.text()} } dd { "{s.queue_age}" } }
            }
            button { class: "button", r#type: "button", onclick: move |_| data.restart(), {Message::OpsRefresh.text()} }
            if load {
                for node in s.nodes { NodeDetails { key: "{node.id}", node } }
            } else {
                p { strong { {if s.ordinary_open {Message::OpsOpen} else {Message::OpsClosed}.text()} } " · " {explanation(&s.reason).text()} }
                p { {Message::OpsHelp.text()} }
                LimitsEditor { id, digest, limits: s.limits, reload: move |_| data.restart() }
            }
        }
    }
}

#[component]
fn NodeDetails(node: Node) -> Element {
    let state = if !node.fresh {
        Message::OpsStale
    } else if node.responsive {
        Message::OpsHealthy
    } else {
        Message::OpsBusy
    };
    let seen = node.seen.format("%F %T").to_string();
    let memory = node
        .resident_kib
        .map(|v| v.to_string())
        .unwrap_or_else(|| "—".into());
    let cpu = node
        .cpu_percent
        .map(|v| format!("{v}%"))
        .unwrap_or_else(|| "—".into());
    let connections = node
        .stream_connections
        .map(|v| v.to_string())
        .unwrap_or_else(|| "—".into());
    let accounts = node
        .stream_accounts
        .map(|v| v.to_string())
        .unwrap_or_else(|| "—".into());
    let peak = node
        .stream_peak
        .map(|v| v.to_string())
        .unwrap_or_else(|| "—".into());
    rsx! {
        NativeDisclosure { class: "", label: rsx! { "{node.role} · " {state.text()} " · {node.id}" },
            dl { class: "storage-details",
                div { dt { {Message::OpsSample.text()} } dd { "{seen}" } }
                div { dt { {Message::OpsPool.text()} } dd { "{node.pool_used}/{node.pool_limit} · {node.pool_waiting}" } }
                div { dt { {Message::OpsRuntime.text()} } dd { "{node.scheduler_ms} · {node.parallelism}" } }
                div { dt { {Message::OpsCpu.text()} } dd { "{cpu}" } }
                div { dt { {Message::OpsRss.text()} } dd { "{memory}" } }
                div { dt { {Message::OpsStreams.text()} } dd { "{connections}" } }
                div { dt { {Message::OpsStreamAccounts.text()} } dd { "{accounts}" } }
                div { dt { {Message::OpsStreamPeak.text()} } dd { "{peak}" } }
            }
        }
    }
}

#[component]
fn LimitsEditor(
    id: String,
    digest: String,
    limits: Option<Limits>,
    reload: EventHandler<()>,
) -> Element {
    let mut users = use_signal(|| {
        limits
            .as_ref()
            .map_or(1000, |v| v.users_per_web)
            .to_string()
    });
    let mut jobs = use_signal(|| {
        limits
            .as_ref()
            .map_or(100, |v| v.jobs_per_worker)
            .to_string()
    });
    let mut age = use_signal(|| {
        limits
            .as_ref()
            .map_or(120, |v| v.max_age_seconds)
            .to_string()
    });
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let draft = Limits {
        users_per_web: users.read().parse().unwrap_or_default(),
        jobs_per_worker: jobs.read().parse().unwrap_or_default(),
        max_age_seconds: age.read().parse().unwrap_or_default(),
    };
    let save = use_callback(move |value| {
        if busy() {
            return;
        }
        busy.set(true);
        error.set(None);
        let (id, digest) = (id.clone(), digest.clone());
        spawn(async move {
            match operations::configure(id, digest, value).await {
                Ok(()) => reload.call(()),
                Err(err) => error.set(Some(err.to_string())),
            }
            busy.set(false);
        });
    });
    rsx! {
        label { {Message::OpsUsersLimit.text()} input { r#type: "number", min: "1", max: "1000000", value: "{users}", oninput: move |e| users.set(e.value()) } }
        label { {Message::OpsJobsLimit.text()} input { r#type: "number", min: "1", max: "1000000", value: "{jobs}", oninput: move |e| jobs.set(e.value()) } }
        label { {Message::OpsAgeLimit.text()} input { r#type: "number", min: "1", max: "86400", value: "{age}", oninput: move |e| age.set(e.value()) } }
        button { class: "button", r#type: "button", disabled: busy() || !draft.valid() || Some(&draft) == limits.as_ref(),
            onclick: move |_| save.call(Some(draft.clone())), {Message::OpsApply.text()} }
        if limits.is_some() {
            button { class: "button", r#type: "button", disabled: busy(), onclick: move |_| save.call(None), {Message::OpsRemove.text()} }
        }
        if let Some(message) = error() { ErrorNotice { message } }
    }
}
