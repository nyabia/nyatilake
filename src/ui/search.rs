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
    let settings = use_resource(|| async { api::settings::settings().await });
    let mut page = use_signal(SearchResults::default);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut submitted = use_signal(|| false);

    let run = use_callback(move |more: bool| {
        if busy() || term.is_empty() {
            return;
        }
        let cursor = if more {
            page.peek().next_cursor.clone()
        } else {
            None
        };
        let term = term.clone();
        error.set(None);
        busy.set(true);
        spawn(async move {
            match api::search::search(term, kind, cursor).await {
                Ok(result) if more => {
                    let mut rows = page.write();
                    rows.accounts.extend(result.accounts);
                    rows.notes.extend(result.notes);
                    rows.next_cursor = result.next_cursor;
                }
                Ok(result) => page.set(result),
                Err(err) => error.set(Some(err.to_string())),
            }
            busy.set(false);
            submitted.set(true);
        });
    });
    use_future(move || async move {
        run.call(false);
    });
    let loading = busy() || (!search.is_empty() && !submitted());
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
            if let Some(message) = error() { ErrorNotice { message } }
            if loading { Loading { label: "검색 중"} }
            else if !search.is_empty() && error().is_none() && page.read().accounts.is_empty() && page.read().notes.is_empty() {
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
            if !page.read().accounts.is_empty() {
                div { class:"search-results",
                    for account in page.read().accounts.iter() {
                        Link {key:"{account.id}", to:Route::AppProfile{username:account.handle()}, class:"search-account",
                            Avatar {account:account.clone()}
                            div { class:"search-account-name", strong {DisplayName { account: account.clone() }} small {"@{account.handle()}"} }
                            span { class:"search-account-arrow", aria_hidden:"true", ChevronRight {} }
                        }
                    }
                }
            }
            if !page.read().notes.is_empty() {
                div { class:"search-results",
                    for note in page.read().notes.iter() {NoteCard {key:"{note.id}",note:note.clone()}}
                }
            }
            if kind == SearchKind::Accounts && !loading && !search.is_empty() && page.read().accounts.is_empty() && settings.read().as_ref().is_some_and(|s| s.as_ref().is_ok_and(|v| v.federation_enabled)) {
                RemoteProfileLookup {}
            }
            if page.read().next_cursor.is_some() {
                button { class: "button search-more", r#type: "button", disabled: busy(), onclick: move |_| run.call(true), "더 보기" }
            }
        }
    }
}

#[component]
pub(super) fn RemoteProfileLookup() -> Element {
    let nav = navigator();
    let mut url = use_signal(String::new);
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
                    Err(err) => error.set(Some(err.to_string())),
                }
                busy.set(false);
            });
        },
            h2 { Globe {} "다른 서버의 계정" }
            label { r#for: "remote-actor", "계정 주소 또는 ActivityPub URL" }
            input { id: "remote-actor", r#type: "text", placeholder:"@사용자@서버", required: true, maxlength: "2048", value: "{url}", oninput: move |e| url.set(e.value()) }
            button { class: "button button-small", r#type: "submit", disabled: busy(), "프로필 열기" }
            if let Some(message) = error() { ErrorNotice { message } }
        }
    }
}
