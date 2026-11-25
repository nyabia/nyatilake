use super::{
    shared::{Avatar, DisplayName, ErrorNotice},
    AppState, Route,
};
use crate::{
    api,
    mfm_view::Mfm,
    models::{Account, Relationship},
};
use dioxus::prelude::*;
use lucide_dioxus::WavesHorizontal;

#[component]
pub(super) fn ProfileHeader(
    user: Account,
    relationship: Option<Relationship>,
    #[props(default)] on_change: EventHandler<()>,
) -> Element {
    let state = use_context::<AppState>();
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut confirming_block = use_signal(|| false);
    let unavailable = !(state.interactive)() || busy();
    let mut failed_banner = use_signal(|| None::<String>);
    let id = user.id.clone();
    let change = use_callback(move |(blocked, muted): (Option<bool>, Option<bool>)| {
        let id = id.clone();
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api::set_relationship(id, blocked, muted).await {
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
                div { class: "profile-top", Avatar { account: account.clone(), large: true } }
                h1 { DisplayName { account: account.clone() } } p { class: "profile-username", "@{account.handle()}" }
                if !account.bio.is_empty() { div { class: "profile-bio", if account.host.is_some() { "{account.bio}" } else { Mfm { text: account.bio } } } }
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
                                            match api::set_follow(id, !rel.following && !rel.follow_pending).await {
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
            }
        }
    }
}
