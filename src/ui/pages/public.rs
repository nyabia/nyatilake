use super::*;

#[component]
fn ShareHead(data: ShareMetadata) -> Element {
    rsx! {
        document::Meta { name: "description", content: data.description.clone() }
        document::Meta { property: "og:title", content: data.title }
        document::Meta { property: "og:description", content: data.description }
        document::Meta { property: "og:image", content: data.image }
    }
}

#[component]
pub fn Landing() -> Element {
    let state = use_context::<AppState>();
    let signed_in = (state.account)().is_some();
    let site_result = use_site_info()();
    let site_failed = matches!(site_result, Some(Err(_)));
    let site = site_result.and_then(Result::ok).unwrap_or_default();
    let title = if site.name.trim().is_empty() {
        "NyatiLake".to_string()
    } else {
        site.name.clone()
    };
    rsx! {
        if !site.description.trim().is_empty() { document::Meta { name: "description", content: site.description.clone() } }
        main { class: "landing-main",
            section { class: "landing-hero", aria_labelledby: "landing-title",
                div { class: "landing-hero-copy",
                    h1 { id: "landing-title", "{title}" }
                    if !site.description.trim().is_empty() {
                        p { class: "server-intro", "{site.description}" }
                    }
                    if site_failed {
                        p { class: "landing-info-error", role: "status", {Message::LandingSiteError.text()} }
                    }
                    div { class: "landing-actions",
                        if signed_in {
                            Link { to: Route::Timeline {}, class: "button button-primary landing-action", {Message::OpenApp.text()} ArrowUpRight {} }
                        } else if site.initial_setup || site.registration_open {
                            Link { to: Route::Signup {}, class: "button button-primary landing-action",
                                {if site.initial_setup { Message::InitialSetup } else { Message::Signup }.text()} ArrowRight {}
                            }
                            Link { to: Route::Login {}, class: "button landing-action", {Message::Login.text()} }
                        } else {
                            Link { to: Route::Login {}, class: "button button-primary landing-action", {Message::Login.text()} ArrowRight {} }
                        }
                    }
                    div { class: "landing-product",
                        p { class: "landing-attribution",
                            a { href: site.software_url.clone(), {Message::LandingAttribution.text()} }
                        }
                        p { {Message::LandingProductIntro.text()} }
                    }
                }
                img { class: "landing-landscape", src: asset!("/assets/lake-shore.webp"), alt: "" }
            }
            section { class: "public-preview", aria_labelledby: "landing-preview-title",
                header { class: "preview-heading",
                    h2 { id: "landing-preview-title", {Message::PublicPreviewTitle.text()} }
                }
                SuspenseBoundary { fallback: |_| rsx! { Loading { label: Message::PublicPreviewLoading.text() } }, PublicPreview {} }
            }
        }
    }
}

#[component]
fn PublicPreview() -> Element {
    let mut content = use_server_future(api::timeline::public_preview)?;
    let Some(preview) = content() else {
        return rsx! { Loading { label: Message::PublicPreviewLoading.text() } };
    };
    rsx! {
        match preview {
            Ok(page) => rsx! {
                if page.items.is_empty() {
                    div { class: "preview-empty", p { {Message::PublicPreviewEmpty.text()} } }
                } else {
                    div { class: "preview-notes",
                        for note in page.items.into_iter().take(2) { PublicNoteCard { key: "{note.id}", note } }
                    }
                }
            },
            Err(_) => rsx! {
                div { class: "preview-error", role: "alert",
                    p { {Message::PublicPreviewError.text()} }
                    button { class: "button button-small", onclick: move |_| content.restart(), RefreshCw {} {Message::PublicPreviewRetry.text()} }
                }
            },
        }
    }
}

#[component]
pub fn NotePage(id: String) -> Element {
    let viewer = (use_context::<AppState>().viewer_revision)();
    rsx! {
        main { class: "public-content detail-page",
            for id in [id] {
                SuspenseBoundary { key: "{viewer}-{id}", fallback: |_| rsx! { Loading {} },
                    NoteDetail { id }
                }
            }
        }
    }
}

#[component]
pub(super) fn NoteDetail(id: String) -> Element {
    let state = use_context::<AppState>();
    let initial_revision = use_hook(|| (*state.incoming.peek(), *state.revision.peek()));
    let fetch_id = id.clone();
    let initial = use_server_future(move || api::notes::note_thread(fetch_id.clone(), Some(true)))?;

    let refreshed = use_resource(move || {
        let revision = ((state.incoming)(), (state.revision)());
        let id = id.clone();
        async move {
            if revision == initial_revision {
                None
            } else {
                Some((revision, api::notes::note_thread(id, Some(true)).await))
            }
        }
    });

    let projection = refreshed()
        .flatten()
        .or_else(|| initial().map(|value| (initial_revision, value)));
    let note = projection
        .as_ref()
        .and_then(|(_, result)| result.as_ref().ok())
        .map(|thread| &thread.note);
    use_note_snapshots([
        note.map(|note| note.id.as_str()),
        note.and_then(|note| note.renote_target.as_deref())
            .map(|original| original.id.as_str()),
    ]);
    let Some((verified_revision, result)) = projection else {
        return rsx! { Loading {} };
    };
    let standalone = try_use_context::<NotePlacement>().is_none();
    let jump = super::super::note_navigation::notification_jump();
    let interacted = try_use_context::<super::super::note_navigation::NoteScrollInteracted>()
        .map(|state| state.0);

    match result {
        Err(error) => {
            commit_api_error(&error);
            if matches!(error, ServerFnError::ServerError { code: 404, .. }) {
                rsx! { NoteUnavailable {} }
            } else {
                let title = Message::NoteDetailLoadError.text();
                rsx! {
                    document::Meta { name: "robots", content: "noindex" }
                    ErrorNotice { message: title }
                }
            }
        }
        Ok(thread) if state.deleted_notes.read().contains(&thread.note.id) => {
            rsx! { NoteUnavailable {} }
        }
        Ok(thread) => {
            let displayed = if thread.note.pure_renote {
                available_renote_target(&thread.note, state)
            } else {
                Some(&thread.note)
            };
            let indexed = thread.share.is_some() && displayed.is_some();
            let conversation = displayed.map(|note| {
                (
                    note.id.clone(),
                    note.reply_count,
                    note.author.host.is_some(),
                )
            });
            rsx! {
                if standalone && indexed {
                    if let Some(data) = thread.share { ShareHead { data } }
                }
                if !indexed { document::Meta { name: "robots", content: "noindex" } }
                if standalone {
                    PublicBackLink {}
                }
                div { class: "thread-content",
                    if thread.earlier_context_unavailable {
                        p { class: "search-empty", {Message::NoteDetailEarlierContextUnavailable.text()} }
                    }
                    for note in thread.ancestors {
                        PublicNoteCard { key: "{note.id}", note, thread_card: true }
                    }
                    div { class: "thread-note", aria_current: "location",
                        onmounted: move |event: MountedEvent| {
                            #[cfg(all(feature = "web", target_arch = "wasm32"))]
                            if let Some(target) = event.data().downcast::<web_sys::Element>() {
                                if let Ok(Some(container)) = target.closest(".app-note-scroll") {
                                    if target.get_bounding_client_rect().width() > 0.0
                                        && jump()
                                        && interacted.is_none_or(|state| !*state.peek())
                                        && container.scroll_top() == 0
                                    {
                                        let top = target.get_bounding_client_rect().top()
                                            - container.get_bounding_client_rect().top();
                                        container.set_scroll_top(container.scroll_top() + top as i32);
                                    }
                                }
                            }
                            #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
                            let _ = (&event, &jump, &interacted);
                        },
                        PublicNoteCard { note: thread.note, expanded: true, thread_card: true }
                    }
                    if let Some((note_id, reply_count, remote)) = conversation {
                        section { class: "thread-replies", aria_labelledby: "replies-heading",
                            h2 { id: "replies-heading", class: "replies-heading detail-section-heading", "답글" }
                            ThreadReplies { key: "{note_id}-{verified_revision:?}", note_id, reply_count, remote, initial: thread.replies }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn NoteUnavailable() -> Element {
    let signed_in = (use_context::<AppState>().account)().is_some();
    let title = Message::NoteDetailUnavailable.text();
    rsx! {
        document::Meta { name: "robots", content: "noindex" }
        section { aria_label: title.clone(),
            h2 { "{title}" }
            p { {Message::NoteDetailUnavailableHint.text()} }
            if signed_in {
                Link { to: Route::SearchPage { query: crate::ui::search::SearchQuery::notes() }, class: "back-link", {Message::NoteDetailSearch.text()} }
                Link { to: Route::Timeline {}, class: "back-link", ArrowLeft {} {Message::NoteDetailTimeline.text()} }
            } else {
                p { {Message::NoteDetailLoginHint.text()} }
                Link { to: Route::Login {}, class: "button button-primary", {Message::Login.text()} }
            }
        }
    }
}

#[component]
fn ThreadReplies(note_id: String, reply_count: i64, remote: bool, initial: FeedPage) -> Element {
    use crate::models::note::MAX_THREAD_REPLY_DEPTH;
    use std::collections::HashMap;

    let state = use_context::<AppState>();
    let mut items = use_signal(|| initial.items);
    let mut cursor = use_signal(|| initial.next_cursor);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut loaded_pages = use_signal(|| 1_usize);
    let mut refresh_needed = use_signal(|| false);
    let root = note_id.clone();
    let changed_counts = use_memo(move || {
        let changed = state.changed_notes.read();
        let root_count = changed
            .get(&root)
            .map_or(reply_count, |note| note.reply_count);
        let mut signature = vec![(root.clone(), root_count)];
        signature.extend(items.read().iter().filter_map(|note| {
            changed
                .get(&note.id)
                .map(|current| (note.id.clone(), current.reply_count))
        }));
        signature
    });
    let mut last_counts = use_signal(|| {
        std::iter::once((note_id.clone(), reply_count))
            .chain(
                items
                    .peek()
                    .iter()
                    .map(|note| (note.id.clone(), note.reply_count)),
            )
            .collect::<Vec<_>>()
    });
    use_effect(move || {
        let counts = changed_counts();
        if counts == *last_counts.peek() {
            return;
        }
        let old: HashMap<_, _> = last_counts.peek().iter().cloned().collect();
        let changed = counts
            .iter()
            .any(|(id, count)| old.get(id).is_some_and(|old| old != count))
            || counts.iter().any(|(id, count)| {
                !old.contains_key(id)
                    && items
                        .peek()
                        .iter()
                        .any(|note| &note.id == id && note.reply_count != *count)
            });
        last_counts.set(counts);
        if changed {
            refresh_needed.set(true);
        }
    });

    let refresh_id = note_id.clone();
    use_effect(move || {
        if !refresh_needed() || busy() {
            return;
        }
        let id = refresh_id.clone();
        let page_count = *loaded_pages.peek();
        refresh_needed.set(false);
        busy.set(true);
        error.set(None);
        spawn(async move {
            let mut fresh = Vec::new();
            let mut next = None;
            let mut seen = std::collections::HashSet::new();
            let mut pages = 0;
            for _ in 0..page_count {
                match api::notes::note_replies(id.clone(), next, Some(true)).await {
                    Ok(page) => {
                        fresh.extend(
                            page.items
                                .into_iter()
                                .filter(|note| seen.insert(note.id.clone())),
                        );
                        next = page.next_cursor;
                        pages += 1;
                        if next.is_none() {
                            break;
                        }
                    }
                    Err(err) => {
                        error.set(Some(err.to_string()));
                        busy.set(false);
                        return;
                    }
                }
            }
            items.set(fresh);
            cursor.set(next);
            loaded_pages.set(pages);
            busy.set(false);
        });
    });

    let fetch_id = note_id.clone();
    let load_more = use_callback(move |()| {
        if busy() {
            return;
        }
        let Some(before) = cursor.peek().clone() else {
            return;
        };
        let id = fetch_id.clone();
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api::notes::note_replies(id, Some(before), Some(true)).await {
                Ok(page) => {
                    let mut loaded = items.write();
                    let seen: std::collections::HashSet<_> =
                        loaded.iter().map(|note| note.id.clone()).collect();
                    loaded.extend(
                        page.items
                            .into_iter()
                            .filter(|note| !seen.contains(&note.id)),
                    );
                    cursor.set(page.next_cursor);
                    loaded_pages += 1;
                }
                Err(err) => error.set(Some(err.to_string())),
            }
            busy.set(false);
        });
    });

    let replies = items.read();
    let mut previous = note_id.as_str();
    let mut depths = HashMap::from([(previous, 0_usize)]);
    let rows = replies.iter().map(|note| {
        let parent = note.reply_to.as_deref();
        let depth = parent
            .and_then(|id| depths.get(id))
            .map_or(1, |depth| depth + 1);
        let show_context = depth > 4 && parent != Some(previous);
        previous = note.id.as_str();
        depths.insert(previous, depth);
        (depth, show_context, note)
    });
    rsx! {
        div { class: "public-notes thread-reply-list",
            if replies.is_empty() {
                p { class: "thread-empty",
                    if remote { {Message::NoteDetailRemoteRepliesEmpty.text()} }
                    else { "아직 답글이 없어요." }
                }
            }
            for (depth, show_context, note) in rows {
                div { key: "{note.id}", class: "thread-reply-item",
                    style: "--reply-indent: {depth.saturating_sub(1).min(3)};",
                    PublicNoteCard { note: note.clone(), thread_card: !show_context }
                    if depth == MAX_THREAD_REPLY_DEPTH && note.reply_count > 0 {
                        Link { class: "load-more", to: Route::NotePage { id: note.public_id.clone() }, "이 글의 답글 더 보기" ArrowDown {} }
                    }
                }
            }
            if let Some(message) = error() { ErrorNotice { message } }
            if let Some(next) = cursor() {
                ThreadMore { key: "{next}", busy: busy(), on_more: load_more }
            }
        }
    }
}

#[component]
fn ThreadMore(busy: bool, on_more: Callback<()>) -> Element {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let auto = {
        use web_sys::{
            js_sys::Array,
            wasm_bindgen::{closure::Closure, JsCast},
            IntersectionObserver, IntersectionObserverEntry,
        };
        type Observer = (
            IntersectionObserver,
            Closure<dyn FnMut(Array, IntersectionObserver)>,
        );
        let storage = use_hook(|| Rc::new(std::cell::RefCell::new(None::<Observer>)));
        let drop_storage = storage.clone();
        use_drop(move || {
            if let Some((observer, _)) = drop_storage.borrow_mut().take() {
                observer.disconnect();
            }
        });
        move |event: MountedEvent| {
            if let Some(element) = event.data().downcast::<web_sys::Element>() {
                let callback = Closure::<dyn FnMut(Array, IntersectionObserver)>::new(
                    move |entries: Array, observer: IntersectionObserver| {
                        if entries
                            .get(0)
                            .dyn_into::<IntersectionObserverEntry>()
                            .is_ok_and(|entry| entry.is_intersecting())
                        {
                            observer.disconnect();
                            on_more.call(());
                        }
                    },
                );
                if let Ok(observer) = IntersectionObserver::new(callback.as_ref().unchecked_ref()) {
                    observer.observe(element);
                    storage.replace(Some((observer, callback)));
                }
            }
        }
    };
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    let auto = |_: MountedEvent| {};
    rsx! {
        button { class: "load-more", disabled: busy, onclick: move |_| on_more.call(()), onmounted: auto,
            if busy { "불러오는 중" } else { "답글 더 보기" } ArrowDown {}
        }
    }
}
#[component]
fn PublicBackLink() -> Element {
    let state = use_context::<AppState>();
    let (to, label) = if state.account.read().is_some() {
        (Route::Timeline {}, Message::NoteDetailTimeline)
    } else {
        (Route::Landing {}, Message::ServerHomeLink)
    };
    rsx! { Link { to, class: "back-link", ArrowLeft {} {label.text()} } }
}

#[component]
pub fn ProfilePage(username: String) -> Element {
    let viewer = (use_context::<AppState>().viewer_revision)();
    rsx! {
        main { class: "public-content detail-page profile-page",
            PublicBackLink {}
            for username in [username] {
                SuspenseBoundary { key: "{viewer}-{username}", fallback: |_| rsx! { Loading {} },
                    ProfileDetail { username }
                }
            }
        }
    }
}

// Server futures suspend again on restart. Keep the resolved profile handle so its
// header stays mounted while the server checks which posts the viewer may read.
#[component]
fn ProfileDetail(username: String) -> Element {
    let state = use_context::<AppState>();
    let fetch_name = username.clone();
    let mut relation_revision = use_signal(|| 0_u64);
    let previous = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(None)));
    let current_scope = use_memo(move || {
        (
            (state.incoming)(),
            relation_revision(),
            (state.profile_pins_revision)(),
            (state.follow_requests_incoming)(),
        )
    });
    let fresh = use_server_future(move || {
        let scope = current_scope();
        let name = fetch_name.clone();
        async move { (scope, api::profile::profile(name, None).await) }
    });
    let resource = match (fresh, previous.get()) {
        (Ok(value), _) => {
            previous.set(Some(value));
            value
        }
        (Err(RenderError::Suspended(_)), Some(value)) => value,
        (Err(error), _) => return Err(error),
    };
    let Some((scope, result)) = resource() else {
        return rsx! { Loading {} };
    };
    let checking_access = scope != current_scope();
    let pin_revision = scope.2;
    match result {
        Err(err) => {
            commit_api_error(&err);
            rsx! {
                document::Meta { name: "robots", content: "noindex" }
                ProfileLookupError { username, error: err, on_resolved: move |_| relation_revision += 1 }
            }
        }
        Ok(profile) => rsx! {
            if !checking_access {
                if let Some(data) = profile.share { ShareHead { data } }
            }
            ProfileHeader {
                user: profile.user,
                bio_html: profile.bio_html,
                relationship: profile.relationship.clone(),
                mention_media: profile.mention_media,
                profile_fields: profile.profile_fields,
                stats: if checking_access { None } else { profile.stats },
                on_change: move |_| relation_revision += 1,
            }
            if checking_access {
                Loading {}
            } else if profile.relationship.as_ref().is_some_and(|rel| rel.blocked) {
                h2 { class: "detail-section-heading", "작성한 글" }
                EmptyState { title: "차단한 계정이에요", description: "이 계정의 글은 숨겨집니다." }
            } else {
                crate::ui::profile_pins::PinnedNotes { notes: profile.pinned_notes }
                h2 { class: "detail-section-heading", "작성한 글" }
                {rsx! { PublicNotes { key: "{profile.relationship:?}-{pin_revision}", initial: profile.notes, source: PublicSource::Profile(username) } }}
            }
        },
    }
}

#[derive(Clone, PartialEq)]
enum PublicSource {
    Profile(String),
}

#[component]
fn PublicNotes(
    initial: FeedPage,
    source: PublicSource,
    #[props(default)] verified_revision: u64,
) -> Element {
    // Public detail pages keep one bounded page and expose explicit pagination.
    let mut older = use_signal(|| None::<(u64, FeedPage)>);

    let page = match older() {
        Some((revision, page)) if revision == verified_revision => page,
        _ => initial,
    };

    let next = page.next_cursor.clone();
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let fetch_source = source.clone();

    let more = move |_| {
        if busy() {
            return;
        }
        let Some(cursor) = next.clone() else {
            return;
        };
        let source = fetch_source.clone();
        busy.set(true);
        error.set(None);

        spawn(async move {
            let result = match source {
                PublicSource::Profile(username) => api::profile::profile(username, Some(cursor))
                    .await
                    .map(|profile| profile.notes),
            };
            match result {
                Ok(result) => older.set(Some((verified_revision, result))),
                Err(err) => error.set(Some(err.to_string())),
            }
            busy.set(false);
        });
    };
    rsx! {
        div { class: "public-notes",
            if page.items.is_empty() {
                p { class: "thread-empty", "표시할 글이 없어요." }
            }
            for note in page.items { PublicNoteCard { key: "{note.id}", note } }
            if let Some(message) = error() { ErrorNotice { message } }
            if page.next_cursor.is_some() { button { class: "load-more", disabled: busy(), onclick: more, if busy() { "불러오는 중" } else { "이전 글" } ArrowDown {} } }
        }
    }
}

#[component]
pub fn NotFound(segments: Vec<String>) -> Element {
    #[cfg(feature = "server")]
    dioxus::fullstack::FullstackContext::commit_http_status(
        dioxus::fullstack::StatusCode::NOT_FOUND,
        None,
    );
    rsx! {
        document::Meta { name: "robots", content: "noindex" }
        main { class: "not-found",
            h1 { "페이지를 찾을 수 없어요" }
            p { "입력한 주소를 확인해 주세요." }
            Link { to: Route::Landing {}, class: "public-home-link", {Message::ServerHomeLink.text()} }
        }
    }
}
