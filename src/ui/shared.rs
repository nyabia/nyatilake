use super::{i18n::Message, AppState, Route};
use crate::{api, models::*};
use dioxus::prelude::Link;
use dioxus::prelude::*;
use lucide_dioxus::*;

const SIDEBAR_STORAGE_KEY: &str = "nyatilake:sidebar-expanded";

mod disclosure;
mod display_name;
mod emoji;
mod emoji_picker;
mod mobile_navigation;
pub(super) use mobile_navigation::{LogoutButton, MobileColumns};
mod note_heading;
pub use disclosure::Disclosure;
pub(super) use display_name::DisplayName;
pub(super) use emoji::{grouped_unicode, unicode_matches};
pub(crate) use emoji::{EmojiText, Twemoji};
pub(super) use emoji_picker::{
    mount_composer_popover, popover_open, ComposerEmojiPicker, EmojiCatalog, EmojiCatalogCache,
};
pub(super) use note_heading::{
    use_note_header_context, NoteHeading, RenoteAttribution, UnavailableRenote, VisibilityIcon,
};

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
    text: String,
    is_mfm: bool,
    body_emojis: Vec<String>,
    html_emojis: Vec<EmojiOccurrence>,
    remote_emoji_note_id: Option<String>,
    #[props(default)] html: Option<HtmlBody>,
    #[props(default)] embeds: bool,
    /// Author host for mention resolution in MFM bodies of remote notes.
    #[props(default)]
    author_host: Option<String>,
    #[props(default)] mfm_mention_urls: std::collections::BTreeMap<String, String>,
    #[props(default)] mention_icons: std::collections::BTreeMap<String, String>,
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
    let source_link = if html.is_none() && !is_mfm {
        text.rsplit_once("\n\n")
            .filter(|(_, url)| nyatilake_mfm::is_safe_url(url))
            .map(|(plain, url)| (plain.len(), url.to_owned()))
    } else {
        None
    };
    if let Some((len, _)) = &source_link {
        text.truncate(*len);
    }
    let replacements = super::cat_display::use_text(
        remote_emoji_note_id.as_deref(),
        &extension_properties,
        || {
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
        },
    );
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
    let urls = if embeds {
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
    let body = match (html, is_mfm) {
        (Some(body), _) => rsx! {
            div { class: "note-body",
                crate::mfm_view::HtmlBodyView { body, remote_emoji_note_id, mention_icons }
            }
        },
        (None, true) => {
            let document = document.unwrap_or_default();
            rsx! {
                div { class: "note-body",
                    crate::mfm_view::MfmParsed { document, body_emojis, remote_emoji_note_id, author_host, mfm_mention_urls, mention_icons }
                }
            }
        }
        (None, false) if source_link.is_some() => {
            let (_, link) = source_link.expect("checked source link");
            rsx! { div { class: "note-body", style: "white-space: pre-wrap",
                crate::mfm_view::ExcerptWithEmojis { text, emojis: html_emojis, remote_emoji_note_id }
                "\n\n" a { href: link.clone(), rel: "nofollow noopener noreferrer", "{link}" }
            } }
        }
        (None, false) => rsx! { div { class: "note-body", style: "white-space: pre-wrap",
            crate::mfm_view::ExcerptWithEmojis { text, emojis: html_emojis, remote_emoji_note_id }
        } },
    };
    rsx! {
        {body}
        if embeds && !urls.is_empty() {
            super::youtube::YoutubeEmbeds { urls }
        }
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

pub(super) fn available_renote_target(note: &Note, state: AppState) -> Option<&Note> {
    note.renote_target
        .as_deref()
        .filter(|original| !state.deleted_notes.read().contains(&original.id))
}

#[component]
pub fn NotePollView(note_id: String, poll: NotePoll, remote: bool) -> Element {
    let state = use_context::<AppState>();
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
            match api::vote_poll(id, i).await {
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

    let votes: i64 = poll
        .choices
        .iter()
        .map(|choice| i64::from(choice.votes))
        .sum();
    rsx! {
        section { class: "note-poll", aria_label: "투표",
            div { class: if can_vote { "poll-meta" } else { "poll-meta after-results" },
                span { class: "poll-choice-line",
                    span {
                        strong { "투표" }
                        if poll.multiple { " · 복수 선택" }
                    }
                    if !can_vote && !poll.totals_hidden {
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
            if can_vote {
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
            } else if can_vote {
                Disclosure { class: "poll-disclosure", label: "결과 보기 · {votes}표", expanded_label: "결과 접기 · {votes}표",
                    {poll_results(&poll.choices, votes)}
                }
            } else {
                {poll_results(&poll.choices, votes)}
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
    match preview.filter(|p| {
        !state
            .as_ref()
            .is_some_and(|app| app.deleted_notes.read().contains(&p.id))
    }) {
        Some(note) => rsx! {
            super::note_navigation::NoteLink { id: if note.id.is_empty() { note.public_id.clone() } else { note.id.clone() }, public_id: note.public_id, class: "shared-note",
                strong { "{note.author}" }
                if let Some(title) = &note.title { p { "{title}" } }
                if !note.excerpt.is_empty() {
                    p { crate::mfm_view::ExcerptWithEmojis { text: note.excerpt, emojis: note.excerpt_emojis,
                        remote_emoji_note_id: note.remote_emojis.then(|| note.id.clone()) } }
                }
                if note.poll { span { "투표 · " } }
                span { "원문 보기" }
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
        img { src: src.clone(), alt: "{emoji}", title: "{emoji}", class: "reaction-emoji", loading: "lazy",
            onerror: move |_| broken.set(Some(src.clone())) }
    }
}

#[component]
pub fn Brand(#[props(default)] name: String) -> Element {
    let label = if name.trim().is_empty() {
        "처음으로".to_string()
    } else {
        format!("{name} 처음으로")
    };
    rsx! {
        Link { to: Route::Landing {}, class: "brand", aria_label: label.clone(), title: label,
            span { class: "brand-mark", WavesHorizontal {} }
            if !name.trim().is_empty() { span { "{name}" } }
        }
    }
}

#[component]
pub fn Avatar(account: Account, #[props(default = false)] large: bool) -> Element {
    let initial = account
        .display_name
        .chars()
        .next()
        .or_else(|| account.username.chars().next())
        .unwrap_or('N');
    let tone = account
        .username
        .bytes()
        .fold(0_usize, |n, b| n + b as usize)
        % 5;
    // A remembered address rather than a flag: a failed load shows the
    // initial, and a replaced or refreshed URL is tried again.
    let mut broken = use_signal(|| None::<String>);
    let src = account.avatar_url.clone();
    let failed = src
        .as_deref()
        .is_some_and(|url| broken().as_deref() == Some(url));
    let ears = super::cat_display::use_ears(large, &account.extension_properties);
    rsx! {
        span { class: if large { "avatar avatar-large" } else { "avatar" }, "data-tone": "{tone}", "data-cat": ears.then_some("true"), aria_hidden: "true",
            if let Some(src) = src.filter(|_| !failed) {
                img { class: "profile-avatar-image", src: src.clone(), alt: "", loading: "lazy", referrerpolicy: "no-referrer",
                    onerror: move |_| broken.set(Some(src.clone())) }
            } else {
                "{initial}"
            }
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
    let mut state = use_context::<AppState>();
    let account = (state.account)();
    let current_route = use_route::<Route>();

    let own_profile = matches!((&current_route, account.as_ref()),
        (Route::AppProfile { username }, Some(account)) if username == &account.username);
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
            state.sidebar_expanded.set(Some(expanded));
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
        if let Some(store) = web_sys::window().and_then(|window| window.local_storage().ok().flatten()) {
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

    let mut more_open = use_signal(|| false);
    let mut more_button = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let current = use_signal(|| super::note_navigation::Column::Home);
    let requested = use_signal(|| None);
    use_context_provider(|| MobileColumns { current, requested });
    use_effect(use_reactive((&active,), move |_| more_open.set(false)));

    let mut dismiss_more = move || {
        more_open.set(false);
        if let Some(button) = more_button.peek().clone() {
            spawn(async move {
                let _ = button.set_focus(true).await;
            });
        }
    };

    let mut mode_busy = state.mode_saving;
    let mut mode_error = use_signal(|| None::<String>);
    let mut compose_button = use_signal(|| None::<std::rc::Rc<MountedData>>);

    let change_mode = use_callback(move |mode: DisplayMode| {
        if mode_busy() || (state.mode)() == mode {
            return;
        }
        let Some(account) = (state.account)() else {
            return;
        };

        let previous = (state.mode)();
        mode_busy.set(true);
        mode_error.set(None);
        state.mode.set(mode);

        dioxus::core::spawn_forever(async move {
            let result = api::update_display_settings(mode).await;
            mode_busy.set(false);

            if !state
                .account
                .peek()
                .as_ref()
                .is_some_and(|current| current.id == account.id)
            {
                return;
            }

            match result {
                Ok(mode) => state.mode.set(mode),
                Err(err) => {
                    state.mode.set(previous);
                    if let Ok(mut error) = mode_error.try_write() {
                        *error = Some(format!("화면 설정을 저장하지 못했어요. {err}"));
                    }
                }
            }
        });
    });
    rsx! {
        div { class: match expanded { Some(true) => "app-layout sidebar-expanded", Some(false) => "app-layout sidebar-collapsed", None => "app-layout" },
            onkeydown: move |event| {
                if more_open() && event.key() == Key::Escape {
                    event.prevent_default();
                    dismiss_more();
                }
            },
            header { class: "mobile-app-header", inert: (state.composer_open)().then_some(""),
                button { class: "icon-button mobile-menu-trigger", r#type: "button", aria_label: "메뉴", title: "메뉴",
                    aria_expanded: more_open(), aria_controls: "app-more",
                    onmounted: move |event| more_button.set(Some(event.data())),
                    onclick: move |_| more_open.toggle(), Menu {}
                }
                Brand {}
                if account.is_some() {
                    mobile_navigation::ColumnShortcuts {}
                }
            }
            aside { inert: (state.composer_open)().then_some(""), id: "app-sidebar", class: "sidebar", "data-more-open": more_open(),
                div { class: "sidebar-header",
                    Brand {}
                    button { class: "nav-item sidebar-toggle sidebar-toggle-expand", r#type: "button", aria_label: "사이드바 펼치기", title: "사이드바 펼치기", aria_expanded: false, aria_controls: "app-sidebar", onmounted: move |event| expand_button.set(Some(event.data())), onclick: move |_| toggle_sidebar(true), ChevronRight {} }
                    button { class: "nav-item sidebar-toggle sidebar-toggle-collapse", r#type: "button", aria_label: "사이드바 접기", title: "사이드바 접기", aria_expanded: true, aria_controls: "app-sidebar", onmounted: move |event| collapse_button.set(Some(event.data())), onclick: move |_| toggle_sidebar(false), ChevronLeft {} }
                }
                if more_open() {
                    div { class: "mobile-more-backdrop", aria_hidden: "true", onclick: move |_| dismiss_more() }
                }
                nav { class: "sidebar-nav", aria_label: "앱 메뉴",
                    if let Some(account) = account.as_ref() { mobile_navigation::AccountMenu { account: account.clone() } }
                    Link { to: Route::Timeline {}, aria_label: "타임라인", title: "타임라인", class: if active == "home" { "nav-item active" } else { "nav-item" }, aria_current: (active == "home").then_some("page"), onclick: move |_| more_open.set(false), House {} span { "타임라인" } }
                    if account.is_some() {
                        Link { to: Route::SearchPage {}, aria_label: "검색", title: "검색", class: if active == "search" { "nav-item desktop-nav active" } else { "nav-item desktop-nav" }, aria_current: (active == "search").then_some("page"), onclick: move |_| more_open.set(false), lucide_dioxus::Search {} span { "검색" } }
                        Link { to: Route::Notifications {}, aria_label: "알림", title: "알림", class: if active == "notifications" { "nav-item mobile-notifications active" } else { "nav-item mobile-notifications" }, aria_current: (active == "notifications").then_some("page"), onclick: move |_| more_open.set(false), Bell {} span { "알림" } }
                    }
                    if let Some(account) = account.as_ref() {
                        Link { to: Route::Bookmarks {}, aria_label: Message::Bookmarks.text(), title: Message::Bookmarks.text(), class: if active == "bookmarks" { "nav-item desktop-nav active" } else { "nav-item desktop-nav" }, aria_current: (active == "bookmarks").then_some("page"), onclick: move |_| more_open.set(false), Bookmark {} span { {Message::Bookmarks.text()} } }
                        Link { to: Route::AppProfile { username: account.username.clone() }, aria_label: "내 프로필", title: "내 프로필", class: if own_profile { "nav-item desktop-nav active" } else { "nav-item desktop-nav" }, aria_current: own_profile.then_some("page"), onclick: move |_| more_open.set(false), UserRound {} span { "내 프로필" } }
                    }
                    div { id: "app-more", class: "sidebar-secondary",
                        if account.is_some() {
                            if matches!(current_route, Route::AppNote { .. }) {
                                button { class: "nav-item mobile-secondary", r#type: "button", onclick: move |_| {
                                    more_open.set(false);
                                    let nav = navigator();
                                    if nav.can_go_back() { nav.go_back(); } else { nav.replace(Route::Timeline {}); }
                                }, ArrowLeft {} span { "뒤로" } }
                            }
                            Link { to: Route::SearchPage {}, aria_label: "검색", title: "검색", class: if active == "search" { "nav-item mobile-secondary active" } else { "nav-item mobile-secondary" }, aria_current: (active == "search").then_some("page"), onclick: move |_| more_open.set(false), lucide_dioxus::Search {} span { "검색" } }
                            Link { to: Route::Bookmarks {}, aria_label: Message::Bookmarks.text(), title: Message::Bookmarks.text(), class: if active == "bookmarks" { "nav-item mobile-secondary active" } else { "nav-item mobile-secondary" }, aria_current: (active == "bookmarks").then_some("page"), onclick: move |_| more_open.set(false), Bookmark {} span { {Message::Bookmarks.text()} } }
                            p { class: "connection-status", role: "status", title: "{state.live}",
                                span { class: if (state.live)() == "실시간 연결됨" { "status-dot connected" } else { "status-dot" } }
                                span { "{state.live}" }
                            }
                        }
                        if account.as_ref().is_some_and(|account| account.is_admin) {
                            Link { to: Route::Admin {}, aria_label: "서버 관리", title: "서버 관리", class: "nav-item", onclick: move |_| more_open.set(false), ShieldCheck {} span { "서버 관리" } }
                        }
                        Link { to: Route::Settings { section: super::SettingsSection::Profile }, aria_label: "설정", title: "설정", class: if active == "settings" { "nav-item active" } else { "nav-item" }, aria_current: (active == "settings").then_some("page"), onclick: move |_| more_open.set(false), Settings2 {} span { "설정" } }
                        div { class: "sidebar-bottom",
                            if account.is_some() {
                                div { class: "mode-switch sidebar-mode-switch", role: "group", aria_label: "화면 모드",
                                    button { class: if (state.mode)() == DisplayMode::Single { "selected" } else { "" }, title: "1칼럼", aria_label: "1칼럼 보기", aria_pressed: (state.mode)() == DisplayMode::Single, disabled: mode_busy(), onclick: move |_| change_mode.call(DisplayMode::Single), PanelTop {} span { "1칼럼" } }
                                    button { class: if (state.mode)() == DisplayMode::Deck { "selected" } else { "" }, title: "덱", aria_label: "덱 보기", aria_pressed: (state.mode)() == DisplayMode::Deck, disabled: mode_busy(), onclick: move |_| change_mode.call(DisplayMode::Deck), Columns3 {} span { "덱" } }
                                }
                            }
                            if let Some(account) = account.as_ref() {
                                Link { to: Route::Settings { section: super::SettingsSection::Profile }, class: "account-switch", aria_label: "{account.display_name} 계정 설정", title: "{account.display_name} 계정 설정",
                                    Avatar { account: account.clone() }
                                    span { class: "account-label", strong { "{account.display_name}" } small { "@{account.username}" } }
                                    ChevronRight {}
                                }
                            }
                        }
                    }
                    if account.is_some() {
                        button { class: "button button-primary compose-launch", title: "새 글 쓰기", aria_label: "새 글 쓰기", aria_haspopup: "dialog", r#type: "button",
                            disabled: !(state.interactive)(),
                            onmounted: move |event| compose_button.set(Some(event.data())),
                            onfocus: move |_| more_open.set(false),
                            onclick: move |_| { more_open.set(false); state.open_composer(None, compose_button.peek().clone()); },
                            PencilLine {} span { class: "desktop-compose-label", "새 글 쓰기" } span { class: "mobile-compose-label", "글쓰기" }
                        }
                    }
                }
            }
            main { class: if matches!(active.as_str(), "home" | "notifications") { "app-main timeline-main" } else { "app-main" }, aria_label: match active.as_str() { "settings" => "설정".to_owned(), "profile" => "프로필".to_owned(), "search" => "검색".to_owned(), "notifications" => "알림".to_owned(), "bookmarks" => Message::Bookmarks.text(), _ => "타임라인".to_owned() },
                onfocusin: move |_| more_open.set(false),
                if let Some(message) = mode_error() { ErrorNotice { message } }
                {children}
            }
        }
    }
}

#[component]
pub fn Loading(#[props(default = "불러오는 중".to_string())] label: String) -> Element {
    rsx! { div { class: "loading-state", role: "status", LoaderCircle { class: "loading-icon" } span { "{label}" } } }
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

#[component]
pub fn NoteAttachment(attachment: crate::models::Attachment) -> Element {
    let mut reveal = use_signal(|| false);
    let mut viewer_open = use_signal(|| false);
    let mut trigger = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let visible = !attachment.sensitive || reveal();
    // A remembered address rather than a flag: a failed thumbnail falls back to
    // an explicit "open image" action in the same button, and a re-served
    // rendition under a new URL is tried again. The viewer bytes are requested
    // only when the user clicks, never as an automatic thumbnail retry.
    let mut broken = use_signal(|| None::<String>);
    let preview = attachment.preview_url.as_deref().filter(|url| !url.is_empty() && *url != attachment.url);
    let source = preview.unwrap_or(&attachment.url).to_owned();
    let fallback = if preview.is_some() { "미리보기를 불러올 수 없어요 · 이미지 열기" } else { "이미지를 불러올 수 없어요 · 이미지 열기" };
    let mark_broken = {
        let source = source.clone();
        use_callback(move |()| broken.set(Some(source.clone())))
    };
    rsx! {
        div { class: "note-attachment",
            if attachment.sensitive {
                button { r#type:"button", class:"text-button", aria_expanded:reveal(), onclick:move |_| reveal.toggle(),
                    if reveal() { "민감한 첨부 숨기기" } else { "민감한 첨부 보기" }
                }
            }
            if visible {
                if attachment.unavailable || attachment.url.is_empty() {
                    span { if attachment.alt.is_empty() { "첨부를 볼 수 없습니다." } else { "{attachment.alt} · 첨부를 볼 수 없습니다." } }
                } else if attachment.mime_type.starts_with("image/") {
                    button { r#type:"button", class:"attachment-link", aria_label: if attachment.alt.is_empty() { "첨부 그림 크게 보기" } else { "첨부 그림 크게 보기 · {attachment.alt}" },
                        aria_haspopup: "dialog",
                        onmounted: move |event| trigger.set(Some(event.data())),
                        onclick: move |_| viewer_open.set(true),
                        if broken.read().as_deref() == Some(source.as_str()) {
                            span { class:"attachment-open-fallback", "{fallback}" }
                        } else {
                            img { src:"{source}", alt:"{attachment.alt}",
                                width:attachment.width, height:attachment.height, loading:"lazy", decoding:"async", referrerpolicy:"no-referrer",
                                onmounted: move |_event| {
                                    #[cfg(all(feature = "web", target_arch = "wasm32"))]
                                    {
                                        use web_sys::wasm_bindgen::JsCast;
                                        if _event.data().downcast::<web_sys::Element>()
                                            .and_then(|e| e.dyn_ref::<web_sys::HtmlImageElement>())
                                            .is_some_and(|img| img.complete() && img.natural_width() == 0) {
                                            mark_broken.call(());
                                        }
                                    }
                                },
                                onerror: move |_| mark_broken.call(())
                            }
                        }
                    }
                } else {
                    if attachment.mime_type.starts_with("video/") {
                        video { src:"{attachment.url}", controls:true, preload:"none", playsinline:true, aria_label:"첨부 동영상" }
                    } else if attachment.mime_type.starts_with("audio/") {
                        audio { src:"{attachment.url}", controls:true, preload:"none", aria_label:"첨부 오디오" }
                    }
                    a { href:"{attachment.url}", download:"", rel:"noopener noreferrer", class:"text-button", if attachment.alt.is_empty() { "첨부 다운로드" } else { "{attachment.alt} 다운로드" } }
                }
            }
            if viewer_open() && attachment.mime_type.starts_with("image/") && !attachment.unavailable {
                AttachmentViewer { attachment,
                    on_close: move |_| {
                        viewer_open.set(false);
                        if let Some(button) = trigger.peek().clone() {
                            spawn(async move {
                                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                                gloo_timers::future::TimeoutFuture::new(0).await;
                                let _ = button.set_focus(true).await;
                            });
                        }
                    }
                }
            }
        }
    }
}

/// Full-size attachment viewer. The timeline keeps showing the small preview;
/// this loads the viewer rendition only after the user opens it. A native
/// modal `<dialog>` puts it in the top layer, so it is not clipped by the
/// note's container query or the feed's overflow, and Escape closes it.
#[component]
fn AttachmentViewer(attachment: crate::models::Attachment, on_close: EventHandler<()>) -> Element {
    let title = if attachment.alt.is_empty() {
        "첨부 그림".to_string()
    } else {
        attachment.alt.clone()
    };
    let mut failed = use_signal(|| false);
    let id = format!("attachment-viewer-{}", attachment.id);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let mut native = use_signal(|| None::<web_sys::HtmlDialogElement>);
    let close = use_callback(move |()| {
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        if let Some(dialog) = native.peek().as_ref() {
            dialog.close();
        }
        on_close.call(());
    });
    rsx! {
        dialog { id: "{id}", class: "attachment-viewer-backdrop", aria_label: "{title}",
            // Open through the DOM element itself: no remote string is ever
            // formatted into JavaScript source.
            onmounted: move |event| {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                {
                    use web_sys::wasm_bindgen::JsCast;
                    if let Some(dialog) = event
                        .data()
                        .downcast::<web_sys::Element>()
                        .and_then(|element| element.dyn_ref::<web_sys::HtmlDialogElement>())
                    {
                        let _ = dialog.show_modal();
                        native.set(Some(dialog.clone()));
                    }
                }
                #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
                let _ = &event;
            },
            oncancel: move |event: Event<CancelData>| {
                event.prevent_default();
                close.call(());
            },
            onclick: move |_| close.call(()),
            div { class: "attachment-viewer",
                onclick: move |event| event.stop_propagation(),
                figure { class: "attachment-viewer-figure",
                    if failed() {
                        p { class: "attachment-viewer-caption", role: "status", "원본 그림을 불러오지 못했어요." }
                    } else {
                        img { class: "attachment-viewer-image", src: "{attachment.url}", alt: "{attachment.alt}", decoding: "async", referrerpolicy: "no-referrer",
                            onerror: move |_| failed.set(true)
                        }
                    }
                    if !attachment.alt.is_empty() { figcaption { class: "attachment-viewer-caption", "{attachment.alt}" } }
                }
                div { class: "attachment-viewer-actions",
                    a { class: "button", href: "{attachment.url}", target: "_blank", rel: "noopener noreferrer", "새 탭에서 열기" }
                    button { class: "button button-primary", r#type: "button", autofocus: true, onclick: move |_| close.call(()), X {} "닫기" }
                }
            }
        }
    }
}
