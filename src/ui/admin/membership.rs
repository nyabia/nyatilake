use super::{commit_api_error, ErrorNotice, Loading, Message, Route};
use crate::ui::i18n::{admin_invitation_label, admin_invitation_uses, admin_member_joined};
use crate::{api, models::membership::CreatedSignupInvitation};
use dioxus::prelude::*;

#[component]
fn MembershipPages(
    mut cursors: Signal<Vec<String>>,
    next_cursor: Option<String>,
    #[props(default)] disabled: bool,
) -> Element {
    rsx! {
        if !cursors.read().is_empty() || next_cursor.is_some() {
            nav { class: "membership-pages", aria_label: Message::AdminMembershipPageNavigation.text(),
                button { class: "button button-small", r#type: "button",
                    disabled: disabled || cursors.read().is_empty(),
                    onclick: move |_| { cursors.write().pop(); }, {Message::AdminMembershipPrevious.text()}
                }
                button { class: "button button-small", r#type: "button",
                    disabled: disabled || next_cursor.is_none(),
                    onclick: move |_| {
                        if let Some(cursor) = next_cursor.as_ref() {
                            cursors.write().push(cursor.clone());
                        }
                    }, {Message::AdminMembershipNext.text()}
                }
            }
        }
    }
}

#[component]
pub(super) fn Members() -> Element {
    let cursors = use_signal(Vec::<String>::new);
    let mut page = use_resource(move || {
        let after = cursors.read().last().cloned();
        async move { api::membership::admin_members(after).await }
    });
    let loading = page.pending();
    rsx! {
        div { class: "settings-card membership-card",
            h2 { {Message::AdminMembers.text()} }
            match page() {
                Some(Ok(page)) => rsx! {
                    if page.members.is_empty() {
                        p { class: "section-description", {Message::AdminMembersEmpty.text()} }
                    } else {
                        ul { class: "membership-list",
                            for member in page.members {
                                li { key: "{member.username}",
                                    div { class: "membership-entry",
                                        Link { to: Route::ProfilePage { username: member.username.clone() },
                                            strong { "{member.display_name}" } " @{member.username}"
                                        }
                                        span { class: "section-description", {admin_member_joined(member.created_at.format("%Y-%m-%d").to_string())} }
                                    }
                                    div { class: "membership-entry",
                                        if member.is_admin { span { {Message::AdminMemberAdmin.text()} } }
                                        if member.is_bot { span { {Message::AdminMemberBot.text()} } }
                                        if member.is_suspended { span { {Message::AdminMemberSuspended.text()} } }
                                    }
                                }
                            }
                        }
                    }
                    MembershipPages { cursors, next_cursor: page.next_cursor, disabled: loading }
                },
                Some(Err(error)) => {
                    commit_api_error(&error);
                    rsx! {
                        ErrorNotice { message: error.to_string() }
                        button { class: "button button-small", onclick: move |_| page.restart(), {Message::AdminMembershipRetry.text()} }
                        MembershipPages { cursors, next_cursor: None, disabled: loading }
                    }
                },
                None => rsx! { Loading {} },
            }
        }
    }
}

#[component]
pub(super) fn Invitations() -> Element {
    let mut cursors = use_signal(Vec::<String>::new);
    let mut page = use_resource(move || {
        let before = cursors.read().last().cloned();
        async move { api::membership::admin_invitations(before).await }
    });
    let mut limit = use_signal(|| "1".to_owned());
    let mut busy = use_signal(|| false);
    let mut link = use_signal(|| None::<CreatedSignupInvitation>);
    let mut error = use_signal(|| None::<String>);
    let mut clipboard_result = use_signal(|| None::<bool>);
    let loading = page.pending();
    rsx! {
        form { class: "settings-card", onsubmit: move |event| {
            event.prevent_default();
            if busy() {
                return;
            }
            let Ok(max_uses) = limit().parse::<i32>() else {
                error.set(Some(Message::AdminInvitationInvalidLimit.text()));
                return;
            };
            busy.set(true);
            error.set(None);
            spawn(async move {
                match api::membership::create_signup_invitation(max_uses).await {
                    Ok(created) => {
                        link.set(Some(created));
                        clipboard_result.set(None);
                        if cursors.read().is_empty() {
                            page.restart();
                        } else {
                            cursors.write().clear();
                        }
                    }
                    Err(err) => error.set(Some(err.to_string())),
                }
                busy.set(false);
            });
        },
            h2 { {Message::AdminInvitations.text()} }
            p { class: "section-description", {Message::AdminInvitationHint.text()} }
            label { r#for: "invitation-max-uses", {Message::AdminInvitationLimit.text()} }
            input { id: "invitation-max-uses", r#type: "number", min: "1", max: "2147483647", step: "1",
                required: true, disabled: busy(), value: "{limit}", oninput: move |e| limit.set(e.value())
            }
            div { class: "settings-save",
                button { r#type: "submit", class: "button button-primary", disabled: busy(), {Message::AdminInvitationCreate.text()} }
            }
            if let Some(created) = link() {
                label { r#for: "created-invitation-url", {admin_invitation_label(&created.id, true)} }
                input { id: "created-invitation-url", readonly: true, value: "{created.url}" }
                p { class: "section-description", {Message::AdminInvitationCreatedHint.text()} }
                button { r#type: "button", class: "button button-small", onclick: move |_| {
                    let url = created.url.clone();
                    spawn(async move { clipboard_result.set(Some(copy_invitation(url).await)); });
                }, {Message::AdminInvitationCopy.text()} }
                if let Some(copied) = clipboard_result() {
                    span { role: "status", {if copied { Message::NoteActionCopied } else { Message::NoteActionSelect }.text()} }
                }
            }
            if let Some(message) = error() { ErrorNotice { message } }
        }
        div { class: "settings-card membership-card",
            h2 { {Message::AdminInvitationList.text()} }
            match page() {
                Some(Ok(list)) => rsx! {
                    if list.invitations.is_empty() {
                        p { class: "section-description", {Message::AdminInvitationListEmpty.text()} }
                    } else {
                        ul { class: "membership-list",
                            for invite in list.invitations {
                                li { key: "{invite.id}",
                                    div { class: "membership-entry",
                                        strong { {admin_invitation_label(&invite.id, false)} }
                                        span { class: "section-description", {format!("{} (UTC)", invite.created_at.format("%Y-%m-%d %H:%M"))} }
                                    }
                                    div { class: "membership-entry",
                                        span { {admin_invitation_uses(invite.used_count, invite.max_uses)} }
                                        if invite.revoked {
                                            span { {Message::AdminInvitationRevoked.text()} }
                                        } else if invite.used_count >= invite.max_uses {
                                            span { {Message::AdminInvitationExhausted.text()} }
                                        } else {
                                            button { r#type: "button", class: "button button-small",
                                                disabled: busy() || loading, onclick: move |_| {
                                                    if busy() { return; }
                                                    busy.set(true);
                                                    error.set(None);
                                                    let id = invite.id.clone();
                                                    spawn(async move {
                                                        match api::membership::revoke_signup_invitation(id).await {
                                                            Ok(()) => page.restart(),
                                                            Err(err) => error.set(Some(err.to_string())),
                                                        }
                                                        busy.set(false);
                                                    });
                                                }, {Message::AdminInvitationRevoke.text()}
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    MembershipPages { cursors, next_cursor: list.next_cursor, disabled: busy() || loading }
                },
                Some(Err(error)) => {
                    commit_api_error(&error);
                    rsx! {
                        ErrorNotice { message: error.to_string() }
                        button { class: "button button-small", onclick: move |_| page.restart(), {Message::AdminMembershipRetry.text()} }
                        MembershipPages { cursors, next_cursor: None, disabled: busy() || loading }
                    }
                },
                None => rsx! { Loading {} },
            }
        }
    }
}

async fn copy_invitation(url: String) -> bool {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    if let Some(window) = web_sys::window().filter(|window| window.is_secure_context()) {
        let clipboard = window.navigator().clipboard();
        return !clipboard.is_undefined()
            && web_sys::js_sys::futures::JsFuture::from(clipboard.write_text(&url))
                .await
                .is_ok();
    }
    let _ = url;
    false
}
