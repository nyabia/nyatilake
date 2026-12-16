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
    let initial = use_server_future(move || api::notes::note_thread(fetch_id.clone()))?;

    let refreshed = use_resource(move || {
        let revision = ((state.incoming)(), (state.revision)());
        let id = id.clone();
        async move {
            if revision == initial_revision {
                None
            } else {
                Some((revision.0, api::notes::note_thread(id).await))
            }
        }
    });

    let projection = refreshed()
        .flatten()
        .or_else(|| initial().map(|value| (initial_revision.0, value)));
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
                            ThreadReplies { key: "{note_id}", note_id, reply_count, remote, initial: thread.replies, verified_revision }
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
fn ThreadReplies(
    note_id: String,
    reply_count: i64,
    remote: bool,
    initial: FeedPage,
    verified_revision: u64,
) -> Element {
    let state = use_context::<AppState>();
    let observed_id = note_id.clone();

    let current_count = use_memo(move || {
        state
            .changed_notes
            .read()
            .get(&observed_id)
            .map_or(reply_count, |note| note.reply_count)
    });
    let first = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(true)));

    let fetch_id = note_id.clone();
    let refreshed = use_resource(move || {
        let count = current_count();
        (state.revision)();
        let fetch = !first.replace(false) || count != reply_count;
        let id = fetch_id.clone();
        async move {
            if fetch {
                Some((verified_revision, api::notes::note_replies(id, None).await))
            } else {
                None
            }
        }
    });

    let page = match refreshed.read().as_ref().and_then(Option::as_ref) {
        Some((revision, Ok(page))) if *revision == verified_revision => page.clone(),
        Some((revision, Err(err))) if *revision == verified_revision => {
            return rsx! { ErrorNotice { message: err.to_string() } };
        }
        _ => initial,
    };
    if remote && page.items.is_empty() {
        return rsx! { p { class: "search-empty", {Message::NoteDetailRemoteRepliesEmpty.text()} } };
    }
    rsx! { PublicNotes { initial: page, source: PublicSource::Replies(note_id), verified_revision } }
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
    Replies(String),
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

    let replies = matches!(&source, PublicSource::Replies(_));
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
                PublicSource::Replies(id) => api::notes::note_replies(id, Some(cursor)).await,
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
                if replies { p { class: "thread-empty", "아직 답글이 없어요." } }
                else { p { class: "thread-empty", "표시할 글이 없어요." } }
            }
            for note in page.items { PublicNoteCard { key: "{note.id}", note, thread_card: replies } }
            if let Some(message) = error() { ErrorNotice { message } }
            if page.next_cursor.is_some() { button { class: "load-more", disabled: busy(), onclick: more, if busy() { "불러오는 중" } else if replies { "이전 답글" } else { "이전 글" } ArrowDown {} } }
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
