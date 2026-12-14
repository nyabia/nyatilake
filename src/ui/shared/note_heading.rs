use super::{visibility_label, Avatar, DisplayName, Message};
use crate::ui::{local_domain, profile_link};
use crate::{
    models::{
        account::Account,
        note::{NoteSite, Visibility},
    },
    ui::i18n::note_age,
};
use chrono::Utc;
use dioxus::prelude::*;
use lucide_dioxus::{Globe, House, LockKeyhole, Mail, Repeat2};

#[derive(Clone)]
struct NoteHeaderContext {
    local_domain: String,
    now: Signal<i64>,
}

pub(in crate::ui) fn use_note_header_context() {
    let (domain, initial_now) = use_server_cached(|| (local_domain(), Utc::now().timestamp()));
    let now = use_signal(|| initial_now);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    use_future(move || async move {
        let mut now = now;
        loop {
            gloo_timers::future::TimeoutFuture::new(60_000).await;
            now.set(Utc::now().timestamp());
        }
    });
    use_context_provider(|| NoteHeaderContext {
        local_domain: domain,
        now,
    });
}

pub(super) fn use_local_note_domain() -> String {
    use_context::<NoteHeaderContext>().local_domain
}

#[component]
pub(in crate::ui) fn RenoteAttribution(actor: Account) -> Element {
    let handle = actor.handle();
    let title = format!("@{handle}");
    let profile = profile_link(handle);
    rsx! {
        div { class: "renote-attribution",
            span { aria_hidden: true, Repeat2 {} }
            span { class: "sr-only", {Message::NoteRenoted.text()} }
            Link { to: profile, title,
                Avatar { account: actor.clone() }
                span { class: "renote-actor-name", DisplayName { account: actor } }
            }
        }
    }
}

#[component]
pub(in crate::ui) fn UnavailableRenote(actor: Account) -> Element {
    rsx! {
        article { class: "note-card",
            RenoteAttribution { actor }
            p { class: "renote-unavailable", {Message::NoteRenoteUnavailable.text()} }
        }
    }
}

#[component]
pub(in crate::ui) fn NoteHeading(
    id: String,
    author: Account,
    public_id: String,
    created_at: String,
    edited: bool,
    visibility: Visibility,
    source_url: Option<String>,
    site: Option<NoteSite>,
    detailed: bool,
) -> Element {
    let local_domain = use_local_note_domain();
    let profile = profile_link(author.handle());
    let domain = author.host.as_deref().unwrap_or(&local_domain);
    let full_handle = if domain.is_empty() {
        format!("@{}", author.username)
    } else {
        format!("@{}@{domain}", author.username)
    };
    let remote = author.host.is_some();
    let site_name = site
        .as_ref()
        .map(|site| site.name.as_str())
        .unwrap_or(if remote { domain } else { "NyatiLake" });
    let site_label = rsx! {
        if !remote {
            crate::ui::site_icon::LocalSiteIcon { class: "note-site-icon" }
        } else {
            crate::ui::site_icon::SiteIconImage {
                class: "note-site-icon",
                src: site.as_ref().is_some_and(|site| site.has_icon).then(|| format!("/site-icons/{domain}")),
                fallback: rsx! { HostIcon { host: domain.to_string() } },
            }
        }
        span { class: "note-site-name", "{site_name}" }
    };
    let (time_label, full_time) = use_note_time(&created_at, detailed);
    let history_id = edited.then(|| public_id.clone());
    rsx! {
        div { class: "note-heading",
            Link { to: profile.clone(), class: "avatar-link", aria_label: "{author.display_name} 프로필",
                Avatar { account: author.clone() }
            }
            div { class: "note-author",
                Link { to: profile.clone(), title: full_handle.clone(),
                    strong { DisplayName { account: author.clone() } }
                }
            }
            div { class: "note-meta",
                div { class: "note-meta-line",
                    crate::ui::note_navigation::NoteLink { id, public_id, class: "note-time", permalink: true, title: full_time.clone(), aria_label: "{full_time}에 게시한 글 열기",
                        time { datetime: created_at, "{time_label}" }
                    }
                    if let Some(id) = history_id {
                        crate::ui::revisions::RevisionLink { key: "{id}", id }
                    }
                    span { class: "visibility-indicator", title: "공개 범위",
                        VisibilityIcon { value: visibility }
                        "{visibility_label(visibility)}"
                    }
                }
            }
            div { class: "note-attribution",
                Link { to: profile, class: "note-handle", title: full_handle,
                    "@{author.username}"
                    if !domain.is_empty() { span { class: "note-handle-host", "@{domain}" } }
                }
                if let (Some(url), Some(host)) = (source_url, author.host.as_deref()) {
                    a { class: "note-source", href: &url, title: "{site_name}에서 원문 열기", aria_label: "{site_name} ({host})에서 원문 열기",
                        rel: "external nofollow noopener noreferrer", {site_label}
                    }
                } else {
                    span { class: "note-source", title: "{site_name}", {site_label} }
                }
            }
        }
    }
}

pub(super) fn use_note_time(created_at: &str, detailed: bool) -> (String, String) {
    let Some((local, elapsed)) = use_local_note_time(created_at) else {
        return (created_at.to_owned(), created_at.to_owned());
    };
    let label = if detailed {
        let stamp = local.format("%Y-%m-%d %H:%M");
        note_age(elapsed).map_or_else(|| stamp.to_string(), |age| format!("{stamp} ({age})"))
    } else {
        (elapsed < 604800)
            .then(|| note_age(elapsed))
            .flatten()
            .unwrap_or_else(|| local.format("%Y.%m.%d").to_string())
    };
    (label, crate::ui::time::hover_time(&local))
}

pub(in crate::ui) fn use_relative_time(created_at: &str) -> (String, String) {
    let Some((local, elapsed)) = use_local_note_time(created_at) else {
        return (created_at.to_owned(), created_at.to_owned());
    };
    let label = note_age(elapsed).unwrap_or_else(|| local.format("%Y.%m.%d").to_string());
    (label, crate::ui::time::hover_time(&local))
}

fn use_local_note_time(created_at: &str) -> Option<(chrono::DateTime<chrono_tz::Tz>, i64)> {
    let timezone = crate::ui::time::use_display_timezone();
    let now = (use_context::<NoteHeaderContext>().now)();
    let local = crate::ui::time::local_instant(created_at, &timezone)?;
    let elapsed = now - local.timestamp();
    Some((local, elapsed))
}

#[component]
fn HostIcon(host: String) -> Element {
    let hash = host.bytes().fold(2166136261u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(16777619)
    });
    let mut shape = String::from("M2 2h1v1H2z");
    for y in 0..5 {
        for x in 0..5 {
            if hash & (1 << (y * 3 + x.min(4 - x))) != 0 {
                shape.push_str(&format!("M{x} {y}h1v1H{x}z"));
            }
        }
    }
    let hue = hash % 360;
    rsx! { svg { class: "note-site-icon", view_box:"0 0 5 5", "aria-hidden":"true", path { d: shape, fill:"hsl({hue} 48% 36%)" } } }
}

#[component]
pub(in crate::ui) fn VisibilityIcon(value: Visibility) -> Element {
    match value {
        Visibility::Public => rsx! { Globe {} },
        Visibility::Home => rsx! { House {} },
        Visibility::Followers => rsx! { LockKeyhole {} },
        Visibility::Specified => rsx! { Mail {} },
    }
}
