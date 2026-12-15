use super::{feed::NoteCard, i18n::Message, notices::AccountNotice, route_query, shared::*, Route};
use crate::models::preferences::Notice;
use crate::{
    api,
    models::search::{
        note_search_url, SearchKind, SearchResults, MAX_SEARCH_TERM_CHARS, NOTE_SEARCH_URL_LIMIT,
    },
};
use dioxus::prelude::*;
use lucide_dioxus::{ChevronRight, Globe};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchQuery {
    kind: SearchKind,
    q: String,
}

impl SearchQuery {
    pub(super) fn notes() -> Self {
        Self {
            kind: SearchKind::Notes,
            q: String::new(),
        }
    }
}

#[derive(Debug)]
enum SearchStatus {
    Idle,
    Loading,
    Ready,
    Failed { message: String, retryable: bool },
}

#[derive(Debug)]
struct SearchState {
    results: SearchResults,
    status: SearchStatus,
}

fn remote_handle(term: &str) -> Option<&str> {
    let term = term.trim();
    let handle = term.strip_prefix('@').unwrap_or(term);
    let (user, host) = handle.split_once('@')?;
    if user.is_empty()
        || !user
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
        || !host.contains('.')
        || host.split('.').any(|label| {
            label.is_empty()
                || label.starts_with('-')
                || label.ends_with('-')
                || !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
    {
        return None;
    }
    Some(term)
}

fn search_input_limit(kind: SearchKind) -> usize {
    if kind == SearchKind::Notes {
        NOTE_SEARCH_URL_LIMIT
    } else {
        MAX_SEARCH_TERM_CHARS
    }
}

impl From<&str> for SearchQuery {
    fn from(query: &str) -> Self {
        let mut result = Self::default();
        let mut text = std::borrow::Cow::Borrowed("");
        for (name, value) in route_query::pairs(query) {
            match name.as_ref() {
                "tab" => {
                    result.kind = if value == "notes" {
                        SearchKind::Notes
                    } else {
                        SearchKind::Accounts
                    }
                }
                "q" => text = value,
                _ => {}
            }
        }
        result.q = route_query::bounded_search_term(&text, search_input_limit(result.kind));
        result
    }
}

impl std::fmt::Display for SearchQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let tab = match self.kind {
            SearchKind::Accounts => "accounts",
            SearchKind::Notes => "notes",
        };
        route_query::write_pairs(f, [("tab", tab), ("q", &self.q)])
    }
}

#[component]
pub fn Search(query: SearchQuery) -> Element {
    let nav = navigator();
    let kind = query.kind;
    let term = query.q.clone();
    let search = query.q.clone();
    let federation_enabled = (use_context::<super::AppState>().federation_enabled)();
    let mut state = use_signal(|| SearchState {
        results: SearchResults::default(),
        status: SearchStatus::Idle,
    });

    let run = use_callback(move |cursor: Option<String>| {
        if term.is_empty() || matches!(state.peek().status, SearchStatus::Loading) {
            return;
        }
        state.write().status = SearchStatus::Loading;
        let term = term.clone();
        spawn(async move {
            let continuing = cursor.is_some();
            match api::search::search(term, kind, cursor).await {
                Ok(result) => {
                    let mut state = state.write();
                    if continuing {
                        state.results.accounts.extend(result.accounts);
                        state.results.notes.extend(result.notes);
                        state.results.next_cursor = result.next_cursor;
                    } else {
                        state.results = result;
                    }
                    state.status = SearchStatus::Ready;
                }
                Err(err) => {
                    state.write().status = SearchStatus::Failed {
                        message: request_error_message(&err, Message::SearchFailed),
                        retryable: !matches!(err, ServerFnError::ServerError { code: 400, .. }),
                    };
                }
            }
        });
    });
    use_future(move || async move {
        run.call(None);
    });
    let state_snapshot = state.read();
    let results = &state_snapshot.results;
    let loading = !search.is_empty()
        && matches!(
            state_snapshot.status,
            SearchStatus::Idle | SearchStatus::Loading
        );
    let initial_loading = loading && results.next_cursor.is_none();
    let ready = matches!(state_snapshot.status, SearchStatus::Ready);
    let placeholder = if kind == SearchKind::Accounts {
        "이름 또는 @사용자@서버"
    } else {
        "글의 단어, 글 주소 또는 ActivityPub 주소"
    };
    rsx! {
        section { class: "settings-content search-content",
            h1 { "검색" }
            nav { class: "query-tabs search-scopes", aria_label: "검색 대상",
                for (scope, label) in [(SearchKind::Accounts, "계정"), (SearchKind::Notes, "글")] {
                    Link { class: "query-tab", aria_current: (scope == kind).then_some("page"),
                        to: Route::SearchPage { query: SearchQuery { kind: scope, q: route_query::bounded_search_term(&search, search_input_limit(scope)) } }, "{label}" }
                }
            }
            QuerySearchForm { id: "search-term", label: "검색어", initial: query.q, placeholder, max_chars: search_input_limit(kind),
                on_submit: move |q| { nav.push(Route::SearchPage { query: SearchQuery { kind, q } }); }
            }
            if search.is_empty() {
                p { class: "search-empty", {if kind == SearchKind::Accounts { Message::SearchAccountsGuide } else { Message::SearchNotesGuide }.text()} }
            }
            if initial_loading { Loading { label: "검색 중"} }
            else if !search.is_empty() && ready && results.accounts.is_empty() && results.notes.is_empty() {
                if kind == SearchKind::Notes && note_search_url(search.trim()).is_some() {
                    p { class: "search-empty", role: "status", "이 주소로 열 수 있는 글이 없습니다." }
                    p { "이 서버에 저장되지 않았거나 내 계정으로 볼 수 없는 글일 수 있습니다. 다른 서버에서 받은 링크라면 원래 서버의 주소로도 검색해 보세요." }
                } else {
                    p { class: "search-empty", role: "status", "검색 결과가 없습니다." }
                    if kind == SearchKind::Notes {
                        AccountNotice { notice: Notice::SearchScope, class: "section-description",
                            {Message::SearchScopeHint.text()}
                        }
                    }
                }
            }
            if !results.accounts.is_empty() {
                div { class:"search-results",
                    for account in results.accounts.iter() {
                        Link {key:"{account.id}", to:Route::AppProfile{username:account.handle()}, class:"search-account",
                            Avatar {account:account.clone()}
                            div { class:"search-account-name", strong {DisplayName { account: account.clone() }} small {"@{account.handle()}"} }
                            span { class:"search-account-arrow", aria_hidden:"true", ChevronRight {} }
                        }
                    }
                }
            }
            if !results.notes.is_empty() {
                div { class:"search-results",
                    for note in results.notes.iter() {NoteCard {key:"{note.id}",note:note.clone()}}
                }
            }
            if let SearchStatus::Failed { message, retryable } = &state_snapshot.status {
                div { class: "search-retry",
                    ErrorNotice { message: message.clone() }
                    if *retryable && results.next_cursor.is_none() {
                        button { class: "button", r#type: "button",
                            onclick: move |_| run.call(None),
                            {Message::SearchRetry.text()}
                        }
                    }
                }
            }
            if kind == SearchKind::Accounts && ready && results.accounts.is_empty() && federation_enabled {
                RemoteProfileLookup { initial: remote_handle(&search).unwrap_or_default().to_owned() }
            }
            if let Some(next_cursor) = results.next_cursor.as_ref().filter(|_| !matches!(
                state_snapshot.status, SearchStatus::Failed { retryable: false, .. }
            )) {
                button { class: "button search-more", r#type: "button",
                    onclick: {
                        let cursor = next_cursor.clone();
                        move |_| run.call(Some(cursor.clone()))
                    },
                    aria_disabled: if loading { "true" } else { "false" },
                    if loading {
                        {Message::SearchMoreLoading.text()}
                    } else if matches!(state_snapshot.status, SearchStatus::Failed { .. }) {
                        {Message::SearchRetry.text()}
                    } else {
                        "더 보기"
                    }
                }
            }
        }
    }
}

#[component]
pub(super) fn RemoteProfileLookup(#[props(default)] initial: String) -> Element {
    let nav = navigator();
    let offered = !initial.is_empty();
    let mut url = use_signal(|| initial);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    rsx! {
        form { class: "settings-card", onsubmit: move |event| {
            event.prevent_default();
            if busy() { return; }
            busy.set(true);
            error.set(None);
            let uri = url().trim().to_owned();
            spawn(async move {
                match api::relationships::resolve_remote_actor(uri).await {
                    Ok(account) => { nav.push(Route::AppProfile { username: account.handle() }); }
                    Err(err) => error.set(Some(super::profile_error_message(&err))),
                }
                busy.set(false);
            });
        },
            h2 { Globe {} "다른 서버의 계정" }
            if offered {
                p { class: "section-description", {Message::SearchRemoteOffer.text()} }
            }
            label { r#for: "remote-actor", "계정 주소 또는 ActivityPub URL" }
            input { id: "remote-actor", r#type: "text", placeholder:"@사용자@서버", required: true, maxlength: "2048", value: "{url}", oninput: move |e| url.set(e.value()) }
            button { class: "button button-small", r#type: "submit", disabled: busy(), "프로필 열기" }
            if let Some(message) = error() { ErrorNotice { message } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::remote_handle;

    #[test]
    fn remote_lookup_offer_requires_an_explicit_remote_handle() {
        assert_eq!(
            remote_handle(" @alice@social.example "),
            Some("@alice@social.example")
        );
        assert_eq!(
            remote_handle("alice@social.example"),
            Some("alice@social.example")
        );
        for term in [
            "alice",
            "@alice",
            "alice@localhost",
            "@@social.example",
            "alice@-social.example",
            "alice@social..example",
            "alice@social.example/path",
            "https://social.example/@alice",
            "alice smith@social.example",
        ] {
            assert_eq!(remote_handle(term), None, "{term}");
        }
    }
}
