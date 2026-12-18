use super::{i18n::Message, AppState, Route};
use crate::{
    api,
    models::{
        account::{Account, AvatarSubject},
        emoji::EmojiOccurrence,
        note::{LinkCard, Note, NotePoll, PollChoice, RenotePreview, Visibility},
        note_html::HtmlBody,
        preferences::DisplayMode,
        site::SiteInfo,
    },
};
use dioxus::prelude::Link;
use dioxus::prelude::*;
use lucide_dioxus::*;

mod credentials;
pub(super) use credentials::{
    authenticator_code, form_value, AuthenticatorField, CurrentPasswordField,
};

#[cfg(all(feature = "web", target_arch = "wasm32"))]
const SIDEBAR_STORAGE_KEY: &str = "nyatilake:sidebar-expanded";

mod column_info;
pub(super) use column_info::{ColumnInfo, ColumnInfoKind};
mod avatar_decorations;
mod disclosure;
mod display_name;
mod emoji;
mod emoji_picker;
mod mobile_navigation;
pub(super) use mobile_navigation::{use_mobile_columns, LogoutButton, MobileColumn, MobileColumns};
mod image_viewer;
mod note_attachments;
mod note_fold;
mod note_heading;
mod reply_parent;
pub(super) use image_viewer::{focus_image_opener, ImageViewer};
pub(super) use reply_parent::ReplyParentContext;
mod concealed_attachment;
pub(super) use concealed_attachment::ConcealedAttachment;
pub(super) use note_attachments::{attachment_ratio, NoteAttachments};
mod query_search;
pub(super) use query_search::QuerySearchForm;
mod search_select;
pub(super) use search_select::SearchSelect;
mod settings_navigation;
pub(super) use settings_navigation::{SettingsNavigation, SettingsNavigationLink};
mod shortcut_guide;
pub use disclosure::{Disclosure, NativeDisclosure};
pub(super) use display_name::DisplayName;
pub(super) use emoji::{grouped_unicode, unicode_matches};
pub(super) use emoji::{unicode_catalog, UnicodeEmoji};
pub(crate) use emoji::{EmojiText, Twemoji};
pub(super) use emoji_picker::{
    mount_composer_popover, popover_open, ComposerEmojiPicker, EmojiCatalog, EmojiCatalogCache,
};
pub(super) use note_heading::{
    use_note_header_context, use_relative_time, NoteHeading, RenoteAttribution, UnavailableRenote,
    VisibilityIcon,
};
pub(super) use shortcut_guide::ShortcutGuide;

#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub(super) async fn fetch_media(url: &str) -> Option<web_sys::Response> {
    use web_sys::{
        js_sys::futures::JsFuture, wasm_bindgen::JsCast, RequestCache, RequestCredentials,
        RequestInit, RequestMode, Response,
    };

    let options = RequestInit::new();
    options.set_mode(RequestMode::Cors);
    options.set_credentials(RequestCredentials::Omit);
    options.set_cache(RequestCache::NoStore);
    let response = JsFuture::from(web_sys::window()?.fetch_with_str_and_init(url, &options))
        .await
        .ok()?
        .dyn_into::<Response>()
        .ok()?;
    (response.status() == 200).then_some(response)
}

fn hide_popover(id: &str) {
    let eval = document::eval(
        r#"const popup = document.getElementById(await dioxus.recv());
        if (popup?.matches(":popover-open")) popup.hidePopover();"#,
    );
    let _ = eval.send(id);
}

pub(super) const NOTIFICATION_UNREAD_DESCRIPTION: &str = "notification-unread-description";

#[component]
pub(super) fn NotificationUnreadDot() -> Element {
    rsx! { span { class: "notification-unread-dot", aria_hidden: "true" } }
}

#[component]
pub(super) fn NotificationNavIcon(unread: bool, children: Element) -> Element {
    rsx! {
        span { class: "notification-nav-icon", aria_hidden: "true",
            {children}
            if unread { NotificationUnreadDot {} }
        }
    }
}

#[component]
fn SidebarMore(
    #[props(default)] notifications_active: bool,
    #[props(default)] close_drawer: Option<EventHandler<()>>,
) -> Element {
    let (menu, trigger, guide_return) = if close_drawer.is_some() {
        (
            "drawer-more-menu",
            "drawer-more-trigger",
            mobile_navigation::TRIGGER_ID,
        )
    } else {
        (
            "sidebar-more-menu",
            "sidebar-more-trigger",
            "sidebar-more-trigger",
        )
    };
    let leave = move |_| {
        hide_popover(menu);
        if let Some(close) = close_drawer {
            close.call(());
        }
    };
    let label = Message::NavigationMore.text();

    rsx! {
        button { id: trigger, class: if notifications_active { "nav-item active" } else { "nav-item" },
            r#type: "button", aria_label: &label, title: &label, aria_controls: menu,
            "popovertarget": menu, "data-shortcut-guide-return": "",
            Ellipsis {} span { "{label}" }
        }
        div { id: menu, class: "sidebar-menu", popover: "auto", role: "group", aria_label: label,
            mobile_navigation::AdminLink { on_navigate: leave }
            shortcut_guide::ShortcutGuideButton { return_to: guide_return, before_open: close_drawer }
            if close_drawer.is_some() {
                mobile_navigation::NotificationsLink { active: notifications_active, on_navigate: leave }
            }
        }
    }
}

#[component]
fn SidebarAccount(
    account: Account,
    #[props(default)] close_drawer: Option<EventHandler<()>>,
) -> Element {
    let (menu, trigger) = if close_drawer.is_some() {
        ("drawer-account-menu", "drawer-account-trigger")
    } else {
        ("sidebar-account-menu", "sidebar-account-trigger")
    };
    let label = Message::NavigationAccount.text();
    let opener_label = format!("{label} · @{}", account.username);
    let profile = Route::AppProfile {
        username: account.username.clone(),
    };
    let identity = rsx! {
        span { class: "account-label", strong { "{account.display_name}" } small { "@{account.username}" } }
    };

    rsx! {
        button { id: trigger, class: "account-switch", r#type: "button",
            aria_label: opener_label, title: &label, aria_controls: menu, "popovertarget": menu,
            Avatar { account }
            {identity}
        }
        div { id: menu, class: "sidebar-menu sidebar-account-menu", popover: "auto", role: "group", aria_label: label,
            LogoutButton { navigation: true, confirm: true }
            Link { to: profile, class: "nav-item", active_class: "active",
                onclick: move |_| {
                    hide_popover(menu);
                    if let Some(close) = close_drawer { close.call(()); }
                }, UserRound {} span { "내 프로필" } }
        }
    }
}

#[component]
pub(super) fn ColumnTitle(
    label: String,
    #[props(default)] notifications: bool,
    children: Element,
) -> Element {
    let state = use_context::<AppState>();
    let unread = notifications && (state.unread_notifications)();
    let action = super::i18n::column_top_label(&label);
    let scope = dioxus::core::current_scope_id().0;
    rsx! {
        h2 {
            button { id: "column-title-{scope}", r#type: "button", class: "column-title-button",
                aria_label: "{action}", title: "{action}",
                aria_describedby: unread.then_some(NOTIFICATION_UNREAD_DESCRIPTION),
                onclick: move |_| {
                    let eval = document::eval(r#"
                        const button = document.getElementById('column-title-' + await dioxus.recv());
                        const card = button?.closest('.deck-cell, .deck-fallback, .feed-column');
                        if (!card) return;
                        const panel = [...card.querySelectorAll('.feed-scroll')].find(el => el.getClientRects().length);
                        (panel ?? card.querySelector('.deck-cell-body'))?.scrollTo({top: 0, behavior: 'instant'});
                    "#);
                    let _ = eval.send(scope);
                },
                if notifications { NotificationNavIcon { unread, {children} } } else { {children} }
                span { "{label}" }
            }
        }
    }
}

#[component]
pub fn ContentWarning(title: String, mut revealed: Signal<bool>) -> Element {
    rsx! {
        button {
            class: "content-warning",
            r#type: "button",
            aria_expanded: revealed(),
            onclick: move |_| revealed.toggle(),
            span { class: "content-warning-title",
                if title.trim().is_empty() { "내용 경고" } else { "{title}" }
            }
            span { class: "content-warning-action",
                if revealed() { "내용 접기" ChevronUp {} }
                else { "내용 보기" ChevronDown {} }
            }
        }
    }
}

#[component]
pub fn NoteBody(
    note_id: String,
    remote: bool,
    text: String,
    #[props(default)] is_mfm: bool,
    #[props(default)] body_emojis: Vec<String>,
    #[props(default)] html_emojis: Vec<EmojiOccurrence>,
    /// Compact preview inside an existing note link: no links, inspectors or source-link extraction.
    #[props(default)]
    preview: bool,
    #[props(default)] html: Option<HtmlBody>,
    #[props(default)] embeds: bool,
    #[props(default)] link_card: Option<LinkCard>,
    #[props(default)] fold_tall: bool,
    /// Author host for mention resolution in MFM bodies of remote notes.
    #[props(default)]
    author_host: Option<String>,
    #[props(default)] mfm_mention_urls: std::collections::BTreeMap<String, String>,
    #[props(default)] mention_media: crate::models::mentions::MentionMedia,
    #[props(default)] extension_properties: std::collections::BTreeMap<String, serde_json::Value>,
) -> Element {
    let (mut text, mut html, mut html_emojis) = (text, html, html_emojis);
    // One parse feeds both the rendering and the link destinations below.
    let parse_mfm = is_mfm && html.is_none();
    let parsed = use_memo(use_reactive(
        &(text.clone(), parse_mfm),
        |(text, mfm): (String, bool)| mfm.then(|| nyatilake_mfm::parse(&text)),
    ));
    let mut document = parsed.read().clone();
    let source_link = if !preview && html.is_none() && !is_mfm {
        text.rsplit_once("\n\n")
            .filter(|(_, url)| nyatilake_mfm::is_safe_url(url))
            .map(|(plain, url)| (plain.len(), url.to_owned()))
    } else {
        None
    };
    if let Some((len, _)) = &source_link {
        text.truncate(*len);
    }
    let replacements =
        super::cat_display::use_text(&note_id, remote, &extension_properties, || {
            let mut fragments = Vec::new();
            super::cat_display::rewrite(
                &mut text,
                &mut html,
                &mut document,
                &mut html_emojis,
                |fragment| {
                    fragments.push(fragment.to_owned());
                    None
                },
            );
            fragments
        });
    if let Some(replacements) = replacements {
        let mut replacements = replacements.into_iter();
        super::cat_display::rewrite(
            &mut text,
            &mut html,
            &mut document,
            &mut html_emojis,
            |_| replacements.next(),
        );
    }
    let urls = if embeds && !preview {
        match (&html, is_mfm) {
            (Some(body), _) => body.link_urls(),
            (None, true) => parsed
                .read()
                .as_ref()
                .map(crate::mfm_view::document_links)
                .unwrap_or_default(),
            (None, false) => Vec::new(),
        }
    } else {
        Vec::new()
    };
    let plain = html.is_none() && !is_mfm;
    let remote_emoji_note_id = remote.then_some(note_id);
    let content = match (html, is_mfm) {
        (Some(body), _) => rsx! {
            crate::mfm_view::HtmlBodyView { body, remote_emoji_note_id, mention_media, author_host, inspect_emojis: !preview, preview }
        },
        (None, true) => rsx! {
            crate::mfm_view::MfmParsed {
                document: document.unwrap_or_default(), body_emojis, remote_emoji_note_id,
                author_host, mfm_mention_urls, mention_media, inspect_emojis: !preview, preview,
            }
        },
        (None, false) => rsx! {
            crate::mfm_view::ExcerptWithEmojis { text, emojis: html_emojis, remote_emoji_note_id, author_host, inspect_emojis: !preview }
            if let Some((_, link)) = source_link {
                "\n\n" a { href: &link, rel: "nofollow noopener noreferrer", "{link}" }
            }
        },
    };
    let body = rsx! { div {
        class: "note-body", style: plain.then_some("white-space: pre-wrap"), {content}
    } };
    let embeds = rsx! {
        if let Some(card) = link_card.filter(|_| !preview) {
            a { class: "note-link-card", href: &card.url, target: "_blank", rel: "nofollow noopener noreferrer",
                if let Some(image) = card.thumbnail {
                    img { class: "note-link-card-thumb", src: image, alt: "", width: "56", height: "56", loading: "lazy" }
                } else {
                    span { class: "note-link-card-thumb", aria_hidden: "true", ExternalLink { size: 18 } }
                }
                span { class: "note-link-card-copy",
                    strong { "{card.title}" }
                    if !card.description.is_empty() { span { "{card.description}" } }
                    if card.title == card.host {
                        small { title: &card.url, "{card.url}" }
                    } else {
                        small { "{card.host}" }
                    }
                }
            }
        }
        if !urls.is_empty() {
            super::youtube::YoutubeEmbeds { urls }
        }
    };
    if fold_tall {
        rsx! { note_fold::FoldedNoteBody { body, embeds } }
    } else {
        rsx! { {body} {embeds} }
    }
}

pub fn use_visible_note(mut state: AppState, note_id: String) {
    let mounted = note_id.clone();
    let dropped = note_id;
    use_effect(move || {
        *state
            .visible_notes
            .write()
            .entry(mounted.clone())
            .or_default() += 1;
    });
    use_drop(move || {
        let mut visible = state.visible_notes.write();
        if let Some(count) = visible.get_mut(&dropped) {
            *count -= 1;
            if *count == 0 {
                visible.remove(&dropped);
            }
        }
    });
}

/// Keep a deletion marker while this component can still display the snapshot.
/// This is independent of which note bodies subscribe to live refetches.
pub(super) fn use_note_snapshots<const N: usize>(ids: [Option<&str>; N]) {
    use std::{cell::RefCell, rc::Rc};

    if !cfg!(all(feature = "web", target_arch = "wasm32")) {
        return;
    }
    let state = try_use_context::<AppState>();
    let mounted = use_hook(|| Rc::new(RefCell::new([const { None::<String> }; N])));
    let on_drop = mounted.clone();
    use_drop(move || {
        if let Some(state) = state {
            for id in on_drop.borrow().iter().flatten() {
                state.unpin_note_snapshot(id);
            }
        }
    });
    if let Some(state) = state {
        let mut mounted = mounted.borrow_mut();
        // Add before removing, so moving an ID between slots never unpins it.
        for (previous, id) in mounted.iter().zip(ids) {
            if let Some(id) = id.filter(|id| previous.as_deref() != Some(*id)) {
                state.pin_note_snapshot(id);
            }
        }
        for (previous, id) in mounted.iter_mut().zip(ids) {
            if previous.as_deref() != id {
                if let Some(previous) = previous.take() {
                    state.unpin_note_snapshot(&previous);
                }
                *previous = id.map(str::to_owned);
            }
        }
    }
}

pub(super) fn available_renote_target(note: &Note, state: AppState) -> Option<&Note> {
    note.renote_target
        .as_deref()
        .filter(|original| !state.deleted_notes.read().contains(&original.id))
}

#[component]
pub fn NotePollView(note_id: String, poll: NotePoll, remote: bool) -> Element {
    let state = use_context::<AppState>();
    let mut show_results = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);

    let poll = state
        .changed_notes
        .read()
        .get(&note_id)
        .and_then(|n| n.poll.clone())
        .unwrap_or(poll);
    let signed_in = (state.account)().is_some();

    let vote = use_callback(move |i: i32| {
        if busy() {
            return;
        }
        busy.set(true);
        error.set(None);
        let id = note_id.clone();

        spawn(async move {
            match api::notes::vote_poll(id, i).await {
                Ok(note) => state.note_changed(note),
                Err(e) => error.set(Some(format!("투표하지 못했습니다. {e}"))),
            }
            busy.set(false);
        });
    });

    let has_voted = poll.choices.iter().any(|choice| choice.mine);
    let can_vote = signed_in
        && !poll.closed
        && (poll.multiple || !has_voted)
        && poll.choices.iter().any(|choice| !choice.mine);

    let choosing = can_vote && (poll.totals_hidden || !show_results());
    let votes: i64 = poll
        .choices
        .iter()
        .map(|choice| i64::from(choice.votes))
        .sum();
    rsx! {
        section { class: "note-poll", aria_label: "투표",
            div { class: "poll-meta",
                span { class: "poll-choice-line",
                    span {
                        strong { "투표" }
                        if poll.multiple { " · 복수 선택" }
                    }
                    if !poll.totals_hidden {
                        span { class: "poll-result-total", role: "status", "총 {votes}표" }
                    }
                }
                span { class: "poll-status",
                    if let Some(end) = &poll.expires_at {
                        if poll.closed { "마감 " } else { "마감 예정 " }
                        super::time::DetailTime { value: end.clone() }
                    } else if poll.closed { "마감" } else { "마감 없음" }
                }
            }
            if choosing {
                div { class: "poll-choices", role: "group", aria_label: "투표 선택지", aria_busy: busy(),
                    for (i, choice) in poll.choices.iter().enumerate() {
                        button { key: "{i}", r#type: "button", class: "button button-secondary poll-choice",
                            disabled: busy() || choice.mine, onclick: move |_| vote.call(i as i32),
                            span { "{choice.text}" }
                            if choice.mine { PollMine {} }
                        }
                    }
                }
            }
            if poll.totals_hidden {
                if !can_vote {
                    ul { class: "poll-results", role: "list", aria_label: "투표 선택지",
                        for (i, choice) in poll.choices.iter().enumerate() {
                            li { class: "poll-choice-line", key: "{i}",
                                span { "{choice.text}" }
                                if choice.mine { PollMine {} }
                            }
                        }
                    }
                }
                p { class: "poll-status", "원격 서버가 아직 집계를 공개하지 않았습니다." }
            } else if !choosing {
                {poll_results(&poll.choices, votes)}
            }
            if can_vote && !poll.totals_hidden {
                button { class: "text-button poll-mode-toggle", r#type: "button", disabled: busy(),
                    onclick: move |_| show_results.toggle(),
                    if choosing { {super::i18n::Message::PollResults.text()} }
                    else { {super::i18n::Message::PollBackToVote.text()} }
                }
            }
            if remote && !poll.closed && has_voted {
                p { class: "poll-status", "집계는 원격 서버가 결과를 보내면 갱신됩니다." }
            }
            if let Some(message) = error() { ErrorNotice { message } }
        }
    }
}

#[component]
fn PollMine() -> Element {
    rsx! { span { class: "poll-mine", title: "내 선택", span { aria_hidden: "true", Check {} } "내 선택" } }
}

fn poll_results(choices: &[PollChoice], total: i64) -> Element {
    rsx! {
        ul { class: "poll-results", role: "list", aria_label: "투표 결과",
            for (i, choice) in choices.iter().enumerate() {
                {
                    let percent = 100.0 * f64::from(choice.votes) / total.max(1) as f64;
                    let label = match percent {
                        0.0 => "0%".into(),
                        p if p < 0.1 => "0.1% 미만".into(),
                        p if p > 99.9 && p < 100.0 => "99.9% 초과".into(),
                        p if p == p.round() => format!("{p:.0}%"),
                        p => format!("{p:.1}%"),
                    };
                    rsx! {
                        li { class: "poll-result", key: "{i}",
                            div { class: "poll-result-line",
                                span { class: "poll-choice-line",
                                    span { "{choice.text}" }
                                    if choice.mine { PollMine {} }
                                }
                                span { class: "poll-result-count", span { "{choice.votes}표 " } strong { "{label}" } }
                            }
                            div { class: "poll-result-track", aria_hidden: true,
                                span { class: "poll-result-fill", style: "inline-size: {percent}%" }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub fn SharedNote(preview: Option<RenotePreview>) -> Element {
    let state = try_use_context::<AppState>();
    use_note_snapshots([preview.as_ref().map(|note| note.id.as_str())]);
    match preview
        .filter(|p| {
            !state
                .as_ref()
                .is_some_and(|app| app.deleted_notes.read().contains(&p.id))
        })
        .map(|mut note| {
            if let Some(html) = &mut note.html {
                html.restore_quote_literals(&note.literal_leaves);
            }
            note
        }) {
        Some(note) => rsx! {
            div { class: "shared-note",
                div { class: "shared-note-author",
                    if let Some(subject) = note.author_avatar.clone() {
                        AvatarView { subject, size: AvatarSize::Compact }
                    }
                    strong {
                        display_name::DisplayNameText { name: note.author, name_emojis: note.author_name_emojis }
                    }
                }
                if let Some(title) = &note.title { p { "{title}" } }
                if note.warning_only {
                    p { class: "shared-note-plain", "{note.excerpt}" }
                } else if note.html.is_some() || !note.excerpt.is_empty() {
                    NoteBody {
                        preview: note.html.is_none(),
                        note_id: note.id.clone(), text: note.excerpt, html: note.html, html_emojis: note.excerpt_emojis,
                        mention_media: note.mention_media,
                        remote: note.author_avatar.as_ref().map_or(note.remote_emojis, |author| author.host.is_some()),
                        author_host: note.author_avatar.as_ref().and_then(|author| author.host.clone()),
                        extension_properties: note.author_avatar.as_ref().map(|author| author.extension_properties.clone()).unwrap_or_default(),
                    }
                }
                if note.has_nested_quote { p { class: "shared-note-nested", {Message::QuoteHasNested.text()} } }
                if note.poll { span { class: "shared-note-meta", "투표 · " } }
                super::note_navigation::NoteLink {
                    id: if note.id.is_empty() { note.public_id.clone() } else { note.id }, public_id: note.public_id,
                    class: "shared-note-original", {Message::QuoteOpenOriginal.text()}
                }
            }
        },
        None => rsx! { span { "원문을 볼 수 없습니다." } },
    }
}

#[component]
pub fn ReactionLabel(emoji: String, #[props(default)] icon_url: Option<String>) -> Element {
    let text = if nyatilake_mfm::is_display_emoji(&emoji) {
        rsx! { Twemoji { emoji: emoji.clone() } }
    } else {
        rsx! { span { class: "reaction-unicode-emoji", "{emoji}" } }
    };
    // A remembered address rather than a flag: a failed load falls back to
    // the token text, and a re-served icon under a new URL is tried again.
    let mut broken = use_signal(|| None::<String>);
    let Some(src) = icon_url else { return text };
    if broken().as_deref() == Some(src.as_str()) {
        return text;
    }
    rsx! {
        img { src: src.clone(), alt: "{emoji}", class: "reaction-emoji", loading: "lazy",
            onerror: move |_| broken.set(Some(src.clone())) }
    }
}

#[component]
pub fn Brand(
    #[props(default)] name: String,
    #[props(default)] on_navigate: Option<EventHandler<()>>,
) -> Element {
    let label = if name.trim().is_empty() {
        "앱 홈".to_string()
    } else {
        format!("{name} 앱 홈")
    };
    rsx! {
        Link { to: Route::Timeline {}, class: "brand", aria_label: label.clone(), title: label,
            onclick: move |_| { if let Some(on_navigate) = on_navigate { on_navigate.call(()); } },
            span { class: "brand-mark",
                super::site_icon::LocalSiteIcon { class: "brand-site-icon", fallback: rsx! { WavesHorizontal {} } }
            }
            if !name.trim().is_empty() { span { "{name}" } }
        }
    }
}

// The browser can finish loading an SSR image before hydration attaches onerror.
pub(crate) fn failed_image_src(_event: MountedEvent) -> Option<String> {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        use web_sys::wasm_bindgen::JsCast;
        let data = _event.data();
        let img = data
            .downcast::<web_sys::Element>()?
            .dyn_ref::<web_sys::HtmlImageElement>()?;
        if img.complete() && img.natural_width() == 0 {
            return img.get_attribute("src");
        }
    }
    None
}

#[component]
pub fn Avatar(account: Account, #[props(default)] large: bool) -> Element {
    let subject = AvatarSubject::new(
        &account.username,
        &account.display_name,
        account.avatar_url,
        account.host,
        account.extension_properties,
    );
    let size = if large {
        AvatarSize::Large
    } else {
        AvatarSize::Normal
    };
    rsx! { AvatarView { subject, size } }
}

#[component]
pub(super) fn SuggestionAvatar(subject: AvatarSubject) -> Element {
    rsx! { AvatarView { subject, size: AvatarSize::Normal } }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AvatarSize {
    Normal,
    Large,
    Compact,
}

#[component]
fn AvatarView(subject: AvatarSubject, size: AvatarSize) -> Element {
    let AvatarSubject {
        avatar_url,
        initial,
        tone,
        extension_properties,
        ..
    } = subject;
    let avatar_url = avatar_url
        .as_deref()
        .map(crate::models::account::avatar_preview_url);
    let class = match size {
        AvatarSize::Normal => "avatar",
        AvatarSize::Large => "avatar avatar-large",
        AvatarSize::Compact => "avatar avatar-compact",
    };
    // A remembered address rather than a flag: a failed load shows the
    // initial, and a replaced or refreshed URL is tried again.
    let mut broken = use_signal(|| None::<String>);
    let ears = super::cat_display::use_ears(&extension_properties);
    rsx! {
        span { class, "data-tone": "{tone}", "data-cat": ears.then_some("true"), aria_hidden: "true",
            span { class: "avatar-face",
                if let Some(src) = avatar_url.filter(|url| broken.read().as_deref() != Some(url.as_str())) {
                    img { class: "profile-avatar-image", src: src.clone(), alt: "", loading: "lazy", referrerpolicy: "no-referrer",
                        onmounted: move |event| {
                            if let Some(src) = failed_image_src(event) { broken.set(Some(src)); }
                        },
                        onerror: move |_| broken.set(Some(src.clone())) }
                } else {
                    "{initial}"
                }
            }
            avatar_decorations::AvatarDecoration { properties: extension_properties }
        }
    }
}

pub fn use_site_info() -> Signal<Option<Result<SiteInfo, ServerFnError>>> {
    use_context()
}

#[component]
pub fn PublicHeader(site: SiteInfo) -> Element {
    let state = use_context::<AppState>();
    let route = use_route::<Route>();
    rsx! {
        header { class: "public-header",
            Brand { name: if site.name.trim().is_empty() { "NyatiLake".to_owned() } else { site.name } }
            if !matches!(route, Route::Landing {}) {
                nav { aria_label: Message::PublicNavigation.text(),
                    if (state.account)().is_some() {
                        Link { to: Route::Timeline {}, class: "button button-primary button-small", {Message::OpenApp.text()} ArrowUpRight {} }
                    } else if !matches!(route, Route::Login {}) {
                        Link { to: Route::Login {}, class: "button button-primary button-small", {Message::Login.text()} ArrowRight {} }
                    } else {
                        Link { to: Route::Landing {}, class: "public-home-link", {Message::ServerHomeLink.text()} }
                    }
                }
            }
        }
    }
}

#[component]
pub fn PublicFooter(site: SiteInfo) -> Element {
    if !site.has_rules && !site.has_terms && !site.has_privacy {
        return rsx! {};
    }
    rsx! {
        footer { class: "public-footer",
            nav { aria_label: "서버 안내",
                if site.has_rules { Link { to: Route::Rules {}, "서버 규칙" } }
                if site.has_terms { Link { to: Route::Terms {}, "이용약관" } }
                if site.has_privacy { Link { to: Route::Privacy {}, "개인정보처리방침" } }
            }
        }
    }
}

#[component]
pub fn AppShell(#[props(default)] active: String, children: Element) -> Element {
    let state = use_context::<AppState>();
    let account = (state.account)();
    let site = use_site_info();
    let site = site.read();
    let short_name = site
        .as_ref()
        .and_then(|info| info.as_ref().ok())
        .map(|info| info.short_name.trim())
        .filter(|name| !name.is_empty())
        .unwrap_or("NyatiLake");
    let expanded = (state.sidebar_expanded)();
    let mut expand_button = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let mut collapse_button = use_signal(|| None::<std::rc::Rc<MountedData>>);

    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    use_effect(move || {
        // Only adopt a stored preference when nothing chose one yet, so a
        // later mount never overwrites the in-memory toggle.
        if state.sidebar_expanded.peek().is_some() {
            return;
        }
        let stored = web_sys::window()
            .and_then(|window| window.local_storage().ok().flatten())
            .and_then(|store| store.get_item(SIDEBAR_STORAGE_KEY).ok().flatten());
        if let Some(expanded) = stored.as_deref().and_then(|value| match value {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }) {
            let mut sidebar_expanded = state.sidebar_expanded;
            sidebar_expanded.set(Some(expanded));
        }
    });

    let toggle_sidebar = move |expanded| {
        let button = if expanded {
            collapse_button.peek().clone()
        } else {
            expand_button.peek().clone()
        };
        let mut sidebar_expanded = state.sidebar_expanded;
        sidebar_expanded.set(Some(expanded));
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        if let Some(store) =
            web_sys::window().and_then(|window| window.local_storage().ok().flatten())
        {
            let _ = store.set_item(SIDEBAR_STORAGE_KEY, if expanded { "true" } else { "false" });
        }
        if let Some(button) = button {
            spawn(async move {
                #[cfg(feature = "web")]
                gloo_timers::future::TimeoutFuture::new(0).await;
                let _ = button.set_focus(true).await;
            });
        }
    };

    let mut mode_error = use_signal(|| None::<String>);
    let change_mode = use_callback(move |mode: DisplayMode| {
        mode_error.set(None);
        state.save_display_mode(mode, move |result| {
            if let Err(err) = result {
                if let Ok(mut error) = mode_error.try_write() {
                    *error = Some(request_error_message(&err, Message::SettingsSaveFailed));
                }
            }
        });
    });

    let revision = (state.viewer_revision)();
    let viewer = account
        .as_ref()
        .map(|account| super::deck_order::Viewer::new(state, revision, &account.id));
    let route = use_route::<Route>();
    let desktop_visible = (state.mode)() == DisplayMode::Deck
        && matches!(route, Route::Timeline {} | Route::AppNote { .. });
    let shell = rsx! {
        div { class: match expanded { Some(true) => "app-layout sidebar-expanded", Some(false) => "app-layout sidebar-collapsed", None => "app-layout" },
            mobile_navigation::MobileNavigation { active: active.clone(), short_name: short_name.to_owned() }
            aside { inert: (state.composer_open)().then_some(""), id: "app-sidebar", class: "sidebar",
                div { class: "sidebar-header",
                    Brand { name: short_name.to_owned() }
                    button { class: "nav-item sidebar-toggle sidebar-toggle-expand", r#type: "button", aria_label: "사이드바 펼치기", title: "사이드바 펼치기", aria_expanded: false, aria_controls: "app-sidebar", onmounted: move |event| expand_button.set(Some(event.data())), onclick: move |_| toggle_sidebar(true), ChevronRight {} }
                    button { class: "nav-item sidebar-toggle sidebar-toggle-collapse", r#type: "button", aria_label: "사이드바 접기", title: "사이드바 접기", aria_expanded: true, aria_controls: "app-sidebar", onmounted: move |event| collapse_button.set(Some(event.data())), onclick: move |_| toggle_sidebar(false), ChevronLeft {} }
                }
                nav { class: "sidebar-nav", aria_label: "앱 메뉴",
                    mobile_navigation::TimelineLink { active: active == "home" }
                    if account.is_some() {
                        mobile_navigation::NotificationsLink { active: active == "notifications" }
                    }
                    mobile_navigation::SidebarLinks { active: active.clone() }
                    mobile_navigation::SettingsLink { active: active == "settings" }
                    if account.is_some() {
                        SidebarMore {}
                    }
                    div { class: "sidebar-bottom",
                        if let Some(account) = account {
                            mobile_navigation::ModeSwitch { change_mode }
                            hr { class: "sidebar-account-divider" }
                            mobile_navigation::ConnectionStatus {}
                            SidebarAccount { account }
                            mobile_navigation::ComposeLauncher {}
                        }
                    }
                }
            }
            main { class: if matches!(active.as_str(), "home" | "notifications" | "widgets") { "app-main timeline-main" } else { "app-main" }, aria_label: match active.as_str() { "settings" => "설정".to_owned(), "profile" => "프로필".to_owned(), "search" => "검색".to_owned(), "notifications" => "알림".to_owned(), "widgets" => Message::DeckWidget.text(), "bookmarks" => Message::Bookmarks.text(), _ => "타임라인".to_owned() },
                super::deck_widgets::WeatherBackdrop {}
                if let Some(message) = mode_error() { ErrorNotice { message } }
                {children}
            }
        }
    };
    let content = if let Some(viewer) = viewer {
        rsx! { super::deck_order::DeckScope { key: "{revision}", viewer, desktop_visible, {shell} } }
    } else {
        shell
    };
    rsx! { super::deck_widgets::WeatherScope { key: "{revision}", {content} } }
}

#[component]
pub fn Loading(#[props(default = "불러오는 중".to_string())] label: String) -> Element {
    rsx! { div { class: "loading-state", role: "status", LoaderCircle { class: "loading-icon" } span { "{label}" } } }
}

pub(super) fn request_error_message(error: &ServerFnError, fallback: Message) -> String {
    match error {
        ServerFnError::ServerError {
            code: 400..=499,
            message,
            ..
        } if !message.trim().is_empty() => message.clone(),
        _ => fallback.text(),
    }
}

#[component]
pub fn ErrorNotice(message: String) -> Element {
    rsx! { div { class: "error-notice", role: "alert", CircleAlert {} p { "{message}" } } }
}

#[component]
pub fn EmptyState(
    title: String,
    description: String,
    #[props(default = "feed".into())] kind: String,
) -> Element {
    rsx! {
        div { class: "empty-state",
            span { class: "empty-icon", if kind == "notifications" { Bell {} } else if kind == "bookmarks" { Bookmark {} } else { MessagesSquare {} } }
            h3 { "{title}" }
            p { "{description}" }
        }
    }
}

#[component]
pub fn SignInPrompt() -> Element {
    rsx! { div { class: "sign-in-prompt",
        LockKeyhole {}
        h2 { "로그인이 필요합니다" }
        Link { to: Route::Login {}, class: "button button-primary", {Message::Login.text()} ArrowRight {} }
    } }
}

pub fn readable_time(value: &str) -> String {
    // The API supplies an ISO timestamp. Keep the full value on the <time> element.
    let date: String = value.replace('T', " ").chars().take(16).collect();
    if value.ends_with('Z') || value.ends_with("+00:00") {
        format!("{date} UTC")
    } else {
        date
    }
}

pub fn visibility_label(value: Visibility) -> &'static str {
    match value {
        Visibility::Public => "공개",
        Visibility::Home => "홈",
        Visibility::Followers => "팔로워",
        Visibility::Specified => "다이렉트",
    }
}

pub fn bytes_label(bytes: i64) -> String {
    if bytes < 1_048_576 {
        format!("{:.0} KiB", bytes as f64 / 1024.0)
    } else if bytes < 1_073_741_824 {
        format!("{:.1} MiB", bytes as f64 / 1_048_576.0)
    } else {
        format!("{:.2} GiB", bytes as f64 / 1_073_741_824.0)
    }
}

#[cfg(all(test, feature = "server"))]
mod tests {
    use super::*;

    #[test]
    fn link_card_fallback_shows_the_url_without_loading_media_or_leaking_into_excerpts() {
        let destination = "https://example.org/no-metadata";
        let select = |css| scraper::Selector::parse(css).unwrap();
        for preview in [false, true] {
            let html = dioxus::ssr::render_element(rsx! {
                NoteBody {
                    note_id: "preview-fixture",
                    remote: false,
                    text: "Read this",
                    preview,
                    link_card: Some(LinkCard {
                        url: destination.into(),
                        host: "example.org".into(),
                        title: "example.org".into(),
                        description: String::new(),
                        thumbnail: None,
                    }),
                }
            });
            let fragment = scraper::Html::parse_fragment(&html);
            let card_selector = select(".note-link-card");
            let mut cards = fragment.select(&card_selector);
            if preview {
                assert!(cards.next().is_none());
                continue;
            }

            let card = cards.next().expect("a public fallback card");
            assert_eq!(card.attr("href"), Some(destination));
            assert_eq!(
                card.select(&select("small"))
                    .next()
                    .unwrap()
                    .text()
                    .collect::<String>(),
                destination
            );
            assert!(card.select(&select("img")).next().is_none());
            assert!(cards.next().is_none());
        }
    }
}
