use crate::{
    api,
    models::{note_id::note_path_id, reports::ReportAccount},
    ui::{
        i18n::Message,
        shared::{ErrorNotice, Loading},
        Route,
    },
};
use chrono::{DateTime, Utc};
use dioxus::prelude::*;

#[component]
pub(super) fn Reports() -> Element {
    let mut status = use_signal(|| "open".to_owned());
    let mut cursors = use_signal(Vec::<i64>::new);
    let mut selected = use_signal(|| None::<i64>);
    let mut page = use_resource(move || {
        let filter = status();
        let before = cursors.read().last().copied();
        async move { api::reports::list_reports(filter, before).await }
    });
    rsx! {
        div { class: "settings-card reports-admin",
            h2 { {Message::AdminReports.text()} }
            label { {Message::ReportStatus.text()}
                select { value: "{status}", onchange: move |event| { status.set(event.value()); cursors.set(Vec::new()); selected.set(None); },
                    option { value: "open", {Message::ReportOpen.text()} }
                    option { value: "resolved", {Message::ReportResolved.text()} }
                    option { value: "dismissed", {Message::ReportDismissed.text()} }
                    option { value: "all", {Message::ReportAll.text()} }
                }
            }
            match page() {
                None => rsx! { Loading {} },
                Some(Err(error)) => rsx! { ErrorNotice { message: error.to_string() } button { class: "button", onclick: move |_| page.restart(), {Message::ReportRetry.text()} } },
                Some(Ok(data)) => rsx! {
                    if data.items.is_empty() { p { {Message::ReportEmpty.text()} } }
                    ul { class: "report-list",
                        for item in data.items {
                            li { key: "{item.id}",
                                button { class: "button", onclick: move |_| selected.set(Some(item.id)), "#{item.id}" }
                                div { class: "report-list-summary",
                                    strong { {account_label(item.target.as_ref())} }
                                    span { {short_time(item.created_at)} " · " {status_label(&item.status)} }
                                    span { {reason_excerpt(&item.reason)} }
                                }
                            }
                        }
                    }
                    div { class: "report-pages",
                        if !cursors.read().is_empty() { button { class: "button", onclick: move |_| { cursors.write().pop(); selected.set(None); }, {Message::ReportPrevious.text()} } }
                        if let Some(next) = data.next_cursor { button { class: "button", onclick: move |_| { cursors.write().push(next); selected.set(None); }, {Message::ReportNext.text()} } }
                    }
                },
            }
            if let Some(id) = selected() {
                ReportDetails { key: "{id}", id, on_change: move |_| page.restart() }
            }
        }
    }
}

fn status_label(status: &str) -> String {
    match status {
        "open" => Message::ReportOpen,
        "resolved" => Message::ReportResolved,
        "dismissed" => Message::ReportDismissed,
        _ => Message::ReportUnknown,
    }
    .text()
}

fn account_label(account: Option<&ReportAccount>) -> String {
    account
        .map(|account| format!("@{}", account.handle()))
        .unwrap_or_else(|| Message::ReportAccountMissing.text())
}

fn short_time(time: DateTime<Utc>) -> String {
    time.format("%Y-%m-%d %H:%M UTC").to_string()
}

fn reason_excerpt(reason: &str) -> String {
    const LIMIT: usize = 90;
    let mut chars = reason.chars();
    let mut excerpt: String = chars.by_ref().take(LIMIT).collect();
    if chars.next().is_some() {
        excerpt.push('…');
    }
    excerpt
}

#[cfg(test)]
#[test]
fn report_excerpt_limits_unicode_characters_without_cutting_them() {
    assert_eq!(reason_excerpt(&"가".repeat(90)), "가".repeat(90));
    assert_eq!(
        reason_excerpt(&"가".repeat(91)),
        format!("{}…", "가".repeat(90))
    );
}

#[component]
fn AccountLink(account: Option<ReportAccount>) -> Element {
    match account {
        Some(account) => {
            let handle = account.handle();
            rsx! { Link { to: Route::AppProfile { username: handle.clone() }, "@{handle}" } }
        }
        None => rsx! { {Message::ReportAccountMissing.text()} },
    }
}

#[component]
fn ReportDetails(id: i64, on_change: EventHandler<()>) -> Element {
    let mut detail = use_resource(move || async move { api::reports::report_detail(id).await });
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut act = move |status: &'static str| {
        if busy() {
            return;
        }
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api::reports::handle_report(id, status.to_owned()).await {
                Ok(()) => {
                    detail.restart();
                    on_change.call(());
                }
                Err(err) => error.set(Some(err.to_string())),
            }
            busy.set(false);
        });
    };
    rsx! {
        section { class: "report-detail", aria_label: Message::ReportDetail.text(),
            match detail() {
                None => rsx! { Loading {} },
                Some(Err(err)) => rsx! { ErrorNotice { message: err.to_string() } },
                Some(Ok(data)) => rsx! {
                    h3 { "#{data.report.id}" }
                    dl {
                        dt { {Message::ReportStatus.text()} } dd { {status_label(&data.report.status)} }
                        dt { {Message::ReportReporter.text()} } dd { AccountLink { account: data.report.reporter.clone() } }
                        dt { {Message::ReportTarget.text()} } dd { AccountLink { account: data.report.target.clone() } }
                        dt { {Message::ReportReason.text()} } dd { class: "report-reason", "{data.report.reason}" }
                    }
                    if let Some(account) = data.report.target.as_ref().filter(|account| account.host.is_none()) {
                        Link { to: super::member_route(&account.id), {Message::ReportManageAccount.text()} }
                    }
                    if let Some(note_id) = data.report.note_id {
                        if data.readable_note {
                            p { Link { to: Route::AppNote { id: note_path_id(&note_id) }, {Message::ReportViewNote.text()} } }
                        } else { p { {Message::ReportNoteUnavailable.text()} } }
                    }
                    if data.report.status == "open" {
                        div { class: "report-actions",
                            button { class: "button", disabled: busy(), onclick: move |_| act("resolved"), {Message::ReportResolved.text()} }
                            button { class: "button", disabled: busy(), onclick: move |_| act("dismissed"), {Message::ReportDismissed.text()} }
                        }
                        p { class: "section-description", {Message::ReportNoSanction.text()} }
                    }
                    if let Some(message) = error() { ErrorNotice { message } }
                    if !data.actions.is_empty() {
                        h4 { {Message::ReportHistory.text()} }
                        ul { for action in data.actions { li { {short_time(action.created_at)} " · {action.actor_id} · " {status_label(&action.action)} } } }
                    }
                },
            }
        }
    }
}
