use super::{
    i18n::Message,
    shared::{focus_image_opener, Avatar, DisplayName, ErrorNotice, ImageViewer},
    AppState, Route,
};
use crate::{
    api,
    mfm_view::{HtmlBodyView, Mfm},
    models::{
        account::{Account, ProfileStats},
        profile_fields::ProfileField,
        relationships::Relationship,
    },
};
use dioxus::prelude::*;
use lucide_dioxus::{MessageCircle, WavesHorizontal};

pub(crate) fn profile_error_message(error: &ServerFnError) -> String {
    super::shared::request_error_message(error, Message::ProfileLoadFailed)
}

#[component]
pub(super) fn ProfileLookupError(
    username: String,
    error: ServerFnError,
    on_resolved: EventHandler<()>,
) -> Element {
    let state = use_context::<AppState>();
    let route = use_route::<Route>();
    let nav = navigator();
    let mut busy = use_signal(|| false);
    let mut failure = use_signal(|| None::<String>);
    let may_resolve = matches!(&error, ServerFnError::ServerError { code: 404, .. })
        && (state.account)().is_some()
        && username
            .trim_start_matches('@')
            .split_once('@')
            .is_some_and(|(_, host)| !host.eq_ignore_ascii_case(&super::local_domain()));

    rsx! {
        if may_resolve {
            p { class: "profile-lookup-hint", "이 서버에서 프로필을 찾지 못했어요." }
            button { class: "button", disabled: busy() || !(state.interactive)(), onclick: move |_| {
                if busy() { return; }
                busy.set(true);
                failure.set(None);
                let username = username.clone();
                let route = route.clone();
                spawn(async move {
                    let result = api::profile::open_mentioned_profile(username).await;
                    busy.set(false);
                    match result {
                        Ok(username) => {
                            let target = match route {
                                Route::AppProfile { .. } => Route::AppProfile { username },
                                _ => Route::ProfilePage { username },
                            };
                            if route == target { on_resolved.call(()); }
                            else { nav.replace(target); }
                        }
                        Err(error) => failure.set(Some(profile_error_message(&error))),
                    }
                });
            }, "다른 서버에서 프로필 찾기" }
            if let Some(message) = failure() { ErrorNotice { message } }
        }
        else {
            ErrorNotice { message: profile_error_message(&error) }
        }
    }
}

#[component]
pub(super) fn ProfileHeader(
    user: Account,
    bio_html: Option<crate::models::note_html::HtmlBody>,
    relationship: Option<Relationship>,
    #[props(default)] mention_media: crate::models::mentions::MentionMedia,
    profile_fields: Vec<ProfileField>,
    stats: Option<ProfileStats>,
    #[props(default)] on_change: EventHandler<()>,
) -> Element {
    let state = use_context::<AppState>();
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut confirming_block = use_signal(|| false);
    let unavailable = !(state.interactive)() || busy() || stats.is_none();
    let mut failed_banner = use_signal(|| None::<String>);
    let id = user.id.clone();
    let change = use_callback(move |(blocked, muted): (Option<bool>, Option<bool>)| {
        let id = id.clone();
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api::relationships::set_relationship(id, blocked, muted).await {
                Ok(_) => {
                    confirming_block.set(false);
                    state.refresh();
                    on_change.call(());
                }
                Err(err) => error.set(Some(err.to_string())),
            }
            busy.set(false);
        });
    });
    let account = user;
    rsx! {
        section { class: "profile-card",
            div { class: "profile-cover",
                if let Some(src) = account.banner_url.as_ref().filter(|url| Some(url.as_str()) != failed_banner.read().as_deref()).cloned() {
                    img { class: "profile-banner-image", src: "{src}", alt: "", referrerpolicy: "no-referrer",
                        onerror: move |_| failed_banner.set(Some(src.clone()))
                    }
                } else { WavesHorizontal {} }
            }
            div { class: "profile-details",
                div { class: "profile-top",
                    ProfileAvatar { key: "{account.id}:{account.avatar_url:?}", account: account.clone() }
                }
                h1 { DisplayName { account: account.clone() } } p { class: "profile-username", "@{account.handle()}" }
                if !account.bio.is_empty() {
                    div { class: "profile-bio",
                        if account.host.is_none() {
                            Mfm { text: account.bio, mention_media }
                        } else if let Some(body) = bio_html {
                            HtmlBodyView { body }
                        } else {
                            "{account.bio}"
                        }
                    }
                }
                if !profile_fields.is_empty() {
                    ProfileFields { fields: profile_fields, local: account.host.is_none() }
                }
                if let Some(welcome) = account.extension_properties.get(crate::models::account::FOLLOW_WELCOME).and_then(crate::models::account::follow_welcome) {
                    div { class: "follow-welcome profile-welcome",
                        h2 { class: "follow-welcome-title",
                            span { aria_hidden: true, MessageCircle {} }
                            {Message::FollowWelcomeTitle.text()}
                        }
                        p { class: "follow-welcome-text", dir: "auto", "{welcome}" }
                    }
                }
                if let Some(me) = (state.account)() {
                    if me.id == account.id { Link { to: Route::Settings { section: super::SettingsSection::Profile }, class: "button profile-edit", "프로필 수정" } }
                    else if let Some(rel) = relationship {
                        div { class: "profile-actions",
                            if !rel.blocked && !rel.blocked_by {
                                button { class: if rel.following || rel.follow_pending { "button" } else { "button button-primary" }, disabled: unavailable, onclick: {
                                    let id = account.id.clone();
                                    move |_| {
                                        let id = id.clone(); busy.set(true); error.set(None);
                                        spawn(async move {
                                            match api::relationships::set_follow(id, !rel.following && !rel.follow_pending).await {
                                                Ok(_) => { state.refresh(); on_change.call(()); }
                                                Err(err) => error.set(Some(err.to_string())),
                                            }
                                            busy.set(false);
                                        });
                                    }
                                }, if rel.following { "팔로우 해제" } else if rel.follow_pending { "신청 취소" } else if rel.target_locked { "팔로우 신청" } else { "팔로우" } }
                            }
                            button { class: "button", disabled: unavailable, aria_pressed: rel.muted,
                                onclick: move |_| change.call((None, Some(!rel.muted))), if rel.muted { "뮤트 해제" } else { "뮤트" } }
                            if rel.blocked {
                                button { class: "button", disabled: unavailable, aria_pressed: true,
                                    onclick: move |_| change.call((Some(false), None)), "차단 해제" }
                            } else {
                                button { class: "button", disabled: unavailable, aria_expanded: confirming_block(),
                                    onclick: move |_| confirming_block.toggle(), "차단" }
                            }
                            ProfileMore { key: "{account.id}", account_id: account.id.clone() }
                        }
                        if confirming_block() && !rel.blocked {
                            div { class: "inline-confirm profile-block-confirm", role: "group", aria_label: "차단 확인",
                                span { "차단하면 서로의 글이 숨겨지고 팔로우 관계와 신청이 사라져요." }
                                button { class: "button", disabled: unavailable, onclick: move |_| confirming_block.set(false), "취소" }
                                button { class: "button danger", disabled: unavailable, onclick: move |_| change.call((Some(true), None)), "차단하기" }
                            }
                        } else if rel.muted && !rel.blocked {
                            p { class: "profile-relationship-status", role: "status", "뮤트 중이에요. 타임라인과 검색에서 이 계정의 글을 숨겨요." }
                        }
                    }
                }
                if let Some(message) = error() { ErrorNotice { message } }
                if let Some(stats) = stats {
                    ProfileStatsStrip { stats, remote: account.host.is_some() }
                }
            }
        }
    }
}

#[component]
fn ProfileAvatar(account: Account) -> Element {
    let mut opened = use_signal(|| false);
    let mut opener = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let Some(url) = account.avatar_url.clone() else {
        return rsx! { Avatar { account, large: true } };
    };
    let preview_url = crate::models::account::avatar_preview_url(&url);
    rsx! {
        button { class: "profile-avatar-open", r#type: "button",
            aria_label: Message::ProfileAvatarOpen.text(), aria_haspopup: "dialog",
            onmounted: move |event| opener.set(Some(event.data())),
            onclick: move |_| opened.set(true),
            Avatar { account, large: true }
        }
        if opened() {
            ImageViewer { url, preview_url: Some(preview_url), alt: Message::ProfileAvatarOpen.text(),
                index: 0, total: 1,
                on_step: |_| {}, on_close: move |_| {
                    opened.set(false);
                    if let Some(button) = opener.peek().clone() { focus_image_opener(button); }
                }
            }
        }
    }
}

#[component]
fn ProfileMore(account_id: String) -> Element {
    let id = format!("profile-more-{}", dioxus::core::current_scope_id().0);
    let mut trigger = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let mut reporting = use_signal(|| false);
    let more = Message::NavigationMore.text();
    rsx! {
        button { class: "button profile-more-trigger", r#type: "button", aria_label: &more,
            title: &more, "popovertarget": &id, onmounted: move |event| trigger.set(Some(event.data())),
            lucide_dioxus::EllipsisVertical {}
        }
        div { class: "note-action-popover note-more-popover", id: &id, popover: "auto",
            button { class: "action-popover-option note-menu-item", r#type: "button",
                "data-action": "report", "popovertarget": &id, "popovertargetaction": "hide",
                aria_haspopup: "dialog", onclick: move |_| reporting.set(true),
                span { class: "note-menu-icon", aria_hidden: "true", lucide_dioxus::Flag {} }
                span { class: "note-menu-label", {Message::ReportAccount.text()} }
            }
        }
        if reporting() {
            crate::ui::reports::ReportDialog {
                target: crate::ui::reports::ReportTarget::Account(account_id),
                reporting, trigger,
            }
        }
    }
}

#[component]
fn ProfileStatsStrip(stats: ProfileStats, remote: bool) -> Element {
    rsx! {
        section { class: "profile-stats", aria_label: Message::ProfileStatsTitle.text(),
            dl {
                div {
                    dt { {Message::ProfileStatsPosts.text()} }
                    dd { "{stats.posts}" }
                }
                div {
                    dt { {Message::ProfileStatsFollowing.text()} }
                    dd { "{stats.following}" }
                }
                div {
                    dt { {Message::ProfileStatsFollowers.text()} }
                    dd {
                        if let Some(followers) = stats.followers {
                            "{followers}"
                        } else {
                            span { class: "profile-stats-private", {Message::ProfileStatsPrivate.text()} }
                        }
                    }
                }
            }
            if remote {
                p { class: "profile-stats-scope", {Message::ProfileStatsLocalScope.text()} }
            }
        }
    }
}

#[component]
fn ProfileFields(fields: Vec<ProfileField>, local: bool) -> Element {
    let rel = if local {
        "me nofollow noopener noreferrer"
    } else {
        "nofollow noopener noreferrer"
    };
    rsx! {
        dl { class: "profile-fields", aria_label: crate::ui::i18n::Message::ProfileFieldTitle.text(),
            for field in fields {
                div { class: "profile-field",
                    dt { dir: "auto", "{field.name}" }
                    dd { dir: "auto",
                        for part in field.value {
                            if let Some(href) = part.href {
                                a { href, rel, target: "_blank", "{part.text}" }
                            } else {
                                "{part.text}"
                            }
                        }
                    }
                }
            }
        }
    }
}
