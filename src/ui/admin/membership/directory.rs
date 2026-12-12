use super::{
    admin_member_joined, commit_api_error, ErrorNotice, Loading, MembershipPages, Message, Route,
};
use crate::{
    api::membership,
    models::membership::{
        AdminMember, MemberAction, MemberDetail, MemberFilter, MEMBER_SEARCH_LIMIT,
    },
    ui::{
        admin::{member_route, AdminSection},
        shared::QuerySearchForm,
    },
};
use dioxus::prelude::*;

const FILTERS: [(Option<MemberFilter>, Message); 4] = [
    (None, Message::AdminAll),
    (Some(MemberFilter::Suspended), Message::AdminMemberSuspended),
    (Some(MemberFilter::Admins), Message::AdminMemberAdmin),
    (Some(MemberFilter::Bots), Message::AdminMemberBot),
];

#[component]
pub(in crate::ui::admin) fn Members() -> Element {
    let mut term = use_signal(String::new);
    let mut filter = use_signal(|| None::<MemberFilter>);
    let mut cursors = use_signal(Vec::<String>::new);
    if let Route::Admin { query } = use_route::<Route>() {
        if !query.member.is_empty() {
            return rsx! { Management { key: "{query.member}", id: query.member } };
        }
    }
    rsx! {
        h2 { {Message::AdminMembers.text()} }
        div { class: "settings-card membership-card",
            QuerySearchForm { id: "member-search", label: Message::MemberSearch.text(),
                initial: term(), max_chars: MEMBER_SEARCH_LIMIT, on_submit: move |value| {
                    cursors.write().clear();
                    term.set(value);
                }
            }
            div { class: "admin-filter-row",
                for (choice, label) in FILTERS {
                    button { r#type: "button", class: "button button-small", aria_pressed: filter() == choice,
                        onclick: move |_| { cursors.write().clear(); filter.set(choice); }, {label.text()} }
                }
            }
            Directory { term, filter, cursors }
        }
    }
}

#[component]
fn Directory(
    term: Signal<String>,
    filter: Signal<Option<MemberFilter>>,
    cursors: Signal<Vec<String>>,
) -> Element {
    let mut page = use_resource(move || {
        let after = cursors.read().last().cloned();
        let q = term();
        membership::admin_members(after, (!q.is_empty()).then_some(q), filter())
    });
    let response = page.read();
    match response.as_ref() {
        _ if page.pending() => rsx! { Loading {} },
        Some(Ok(page)) => rsx! {
            if page.members.is_empty() {
                p { class: "section-description", {Message::AdminMembersEmpty.text()} }
            } else {
                ul { class: "membership-list",
                    for member in &page.members {
                        li { key: "{member.id}",
                            MemberSummary { account: member.clone() }
                            Link { class: "button button-small", to: member_route(&member.id), {Message::MemberManage.text()} }
                        }
                    }
                }
            }
            MembershipPages { cursors, next_cursor: page.next_cursor.clone() }
        },
        Some(Err(error)) => {
            commit_api_error(error);
            rsx! {
                ErrorNotice { message: error.to_string() }
                button { class: "button button-small", onclick: move |_| page.restart(), {Message::AdminMembershipRetry.text()} }
                MembershipPages { cursors, next_cursor: None }
            }
        }
        None => rsx! { Loading {} },
    }
}

#[component]
fn MemberSummary(account: AdminMember) -> Element {
    rsx! {
        div { class: "admin-member-summary",
            div { class: "membership-entry",
                strong { "{account.display_name}" } span { class: "section-description", "@{account.username}" }
                if account.is_admin { span { class: "admin-badge", {Message::AdminMemberAdmin.text()} } }
                if account.is_bot { span { class: "admin-badge", {Message::AdminMemberBot.text()} } }
                if account.is_suspended {
                    span { class: "admin-badge is-danger", {Message::AdminMemberSuspended.text()} }
                } else {
                    span { class: "admin-badge is-active", {Message::MemberActive.text()} }
                }
            }
            span { class: "section-description", {admin_member_joined(account.created_at.format("%Y-%m-%d").to_string())} }
        }
    }
}

#[component]
fn Management(id: String) -> Element {
    let mut detail = use_resource(move || membership::member_detail(id.clone()));
    let mut changed = use_signal(|| false);
    rsx! {
        h2 { Link { class: "back-link", to: AdminSection::Members.route(), lucide_dioxus::ArrowLeft {} {Message::AdminMembers.text()} } }
        if changed() { p { role: "status", {Message::MemberUpdated.text()} } }
        match detail() {
            Some(Ok(member)) => rsx! {
                ManagementPanel { member, disabled: detail.pending(),
                    on_result: move |success| { changed.set(success); detail.restart(); } }
            },
            Some(Err(error)) => {
                commit_api_error(&error);
                rsx! {
                    ErrorNotice { message: error.to_string() }
                    button { class: "button button-small", onclick: move |_| detail.restart(), {Message::AdminMembershipRetry.text()} }
                }
            },
            None => rsx! { Loading {} },
        }
    }
}

struct ActionLabels {
    title: Message,
    confirmation: Message,
    history: Message,
}

fn action_labels(action: MemberAction) -> ActionLabels {
    match action {
        MemberAction::Suspend => ActionLabels {
            title: Message::MemberSuspend,
            confirmation: Message::MemberSuspendHint,
            history: Message::MemberSuspended,
        },
        MemberAction::Restore => ActionLabels {
            title: Message::MemberRestore,
            confirmation: Message::MemberRestoreHint,
            history: Message::MemberRestored,
        },
        MemberAction::SignOut => ActionLabels {
            title: Message::MemberSignOut,
            confirmation: Message::MemberSignOutHint,
            history: Message::MemberSignedOut,
        },
    }
}

#[component]
fn ManagementPanel(member: MemberDetail, disabled: bool, on_result: EventHandler<bool>) -> Element {
    let mut pending = use_signal(|| None::<MemberAction>);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let account = member.account;
    let id = account.id.clone();
    let toggle = if account.is_suspended {
        MemberAction::Restore
    } else {
        MemberAction::Suspend
    };
    rsx! {
        section { class: "settings-card admin-member-detail",
            MemberSummary { account: account.clone() }
            div { class: "membership-entry",
                Link { class: "button button-small", to: Route::AppProfile { username: account.username.clone() }, {Message::MemberProfile.text()} }
                span { class: "section-description", {Message::MemberSessions.text()} " · {member.sessions}" }
            }
            if account.is_admin {
                p { class: "section-description", {Message::MemberProtected.text()} }
            } else if let Some(action) = pending() {
                div { class: "member-confirm",
                    h3 { "@{account.username} · " {action_labels(action).title.text()} }
                    p { {action_labels(action).confirmation.text()} }
                    div { class: "membership-entry",
                        button { class: "button", r#type: "button", disabled: busy(), onclick: move |_| pending.set(None), {Message::MemberCancel.text()} }
                        button { class: "button button-primary", r#type: "button", disabled: busy() || disabled, onclick: move |_| {
                            if busy() || disabled { return; }
                            busy.set(true);
                            error.set(None);
                            let id = id.clone();
                            spawn(async move {
                                let result = membership::manage_member(id, action).await;
                                if let Err(err) = &result {
                                    commit_api_error(err);
                                    error.set(Some(err.to_string()));
                                }
                                busy.set(false);
                                pending.set(None);
                                on_result.call(result.is_ok());
                            });
                        }, {Message::MemberConfirm.text()} }
                    }
                }
            } else {
                div { class: "membership-entry",
                    if !account.is_suspended {
                        button { class: "button", disabled: disabled || member.sessions == 0, onclick: move |_| pending.set(Some(MemberAction::SignOut)), {Message::MemberSignOut.text()} }
                    }
                    button { class: "button member-toggle", disabled, onclick: move |_| pending.set(Some(toggle)), {action_labels(toggle).title.text()} }
                }
            }
            if let Some(message) = error() { ErrorNotice { message } }
        }
        section { class: "settings-card",
            h3 { {Message::MemberHistory.text()} }
            if member.history.is_empty() { p { class: "section-description", {Message::MemberHistoryEmpty.text()} } }
            ul { class: "membership-list",
                for event in member.history {
                    li {
                        strong { {action_labels(event.action).history.text()} }
                        span { "@{event.actor}" }
                        time { class: "section-description", datetime: event.created_at.to_rfc3339(), {event.created_at.format("%Y-%m-%d %H:%M UTC").to_string()} }
                    }
                }
            }
        }
    }
}
