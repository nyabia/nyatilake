use super::{
    feed::NoteCard,
    profile_header::{ProfileHeader, ProfileLookupError},
    profile_pins::PinnedNotes,
    shared::{EmptyState, ErrorNotice, Loading},
    AppState,
};
use crate::{api, models::feed::FeedPage};
use dioxus::prelude::*;
use lucide_dioxus::ArrowDown;

#[component]
pub(super) fn AppProfile(username: String) -> Element {
    rsx! {
        section { class: "public-content detail-page profile-page",
            AppProfileDetail { key: "{username}", username }
        }
    }
}

#[component]
fn AppProfileDetail(username: String) -> Element {
    let state = use_context::<AppState>();
    let version = use_memo(move || {
        (state.revision)()
            .wrapping_add((state.incoming)())
            .wrapping_add((state.follow_requests_incoming)())
            .wrapping_add((state.profile_pins_revision)())
    });
    let fetch_username = username.clone();
    let mut resource = use_resource(move || {
        let version = version();
        let username = fetch_username.clone();
        async move { (version, api::profile::profile(username, None).await) }
    });
    let Some((verified, profile)) = resource() else {
        return rsx! { Loading {} };
    };
    let profile = match profile {
        Ok(profile) => profile,
        Err(_) if verified != version() => return rsx! { Loading {} },
        Err(err) => {
            return rsx! {
                ProfileLookupError { username, error: err, on_resolved: move |_| resource.restart() }
            };
        }
    };
    let checking_access = verified != version();
    let blocked = profile.relationship.as_ref().is_some_and(|rel| rel.blocked);
    rsx! {
        ProfileHeader {
            user: profile.user,
            bio_html: profile.bio_html,
            relationship: profile.relationship,
            mention_media: profile.mention_media,
            profile_fields: profile.profile_fields,
            stats: if checking_access { None } else { profile.stats },
        }
        if checking_access {
            Loading {}
        } else if blocked {
            h2 { class: "detail-section-heading", "작성한 글" }
            EmptyState { title: "차단한 계정이에요", description: "이 계정의 글은 숨겨집니다." }
        } else {
            PinnedNotes { notes: profile.pinned_notes }
            h2 { class: "detail-section-heading", "작성한 글" }
            {rsx! { AppProfileNotes { key: "{verified}", username, initial: profile.notes } }}
        }
    }
}

#[component]
fn AppProfileNotes(username: String, initial: FeedPage) -> Element {
    let mut page = use_signal(|| initial);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let visible = page();
    rsx! {
        div { class: "public-notes",
            if visible.items.is_empty() { p { class: "thread-empty", "표시할 글이 없어요." } }
            for note in visible.items { NoteCard { key: "{note.id}", note } }
            if let Some(message) = error() { ErrorNotice { message } }
            if let Some(cursor) = visible.next_cursor {
                button { class: "load-more", disabled: busy(), onclick: move |_| {
                    if busy() { return; }
                    let username = username.clone();
                    let cursor = cursor.clone();
                    busy.set(true);
                    error.set(None);
                    spawn(async move {
                        match api::profile::profile(username, Some(cursor)).await {
                            Ok(profile) => page.set(profile.notes),
                            Err(err) => error.set(Some(err.to_string())),
                        }
                        busy.set(false);
                    });
                }, if busy() { "불러오는 중" } else { "이전 글" } ArrowDown {} }
            }
        }
    }
}
