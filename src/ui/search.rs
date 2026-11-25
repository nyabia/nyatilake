use super::{feed::NoteCard, shared::*, AppState, Route};
use crate::{
    api,
    models::{SearchKind, SearchResults},
};
use dioxus::prelude::*;
use lucide_dioxus::{ChevronRight, Globe};

#[component]
pub fn Search() -> Element {
    let state = use_context::<AppState>();
    rsx! {
        document::Title { "검색 · NyatiLake" }
        if (state.account)().is_none() { SignInPrompt {} }
        else { SearchForm {} }
    }
}

#[component]
fn SearchForm() -> Element {
    let state = use_context::<AppState>();
    let mut search_submission = state.search_submission;
    let settings = use_resource(|| async { api::settings().await });

    let mut input = use_signal(|| {
        search_submission
            .peek()
            .as_ref()
            .map(|(term, _)| term.clone())
            .unwrap_or_default()
    });
    let mut kind = use_signal(|| {
        search_submission
            .peek()
            .as_ref()
            .map(|(_, scope)| *scope)
            .unwrap_or_default()
    });

    let mut submitted = use_signal(String::new);
    let mut page = use_signal(SearchResults::default);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);

    let run = use_callback(move |(scope, more): (SearchKind, bool)| {
        if busy() {
            return;
        }
        let term = if more {
            submitted()
        } else {
            input().trim().to_owned()
        };
        let cursor = if more {
            page.peek().next_cursor.clone()
        } else {
            None
        };

        kind.set(scope);
        error.set(None);
        if !more {
            search_submission.set((!term.is_empty()).then(|| (term.clone(), scope)));
            submitted.set(term.clone());
            page.set(SearchResults::default());
        }

        if term.is_empty() {
            return;
        }

        busy.set(true);
        spawn(async move {
            match api::search(term, scope, cursor).await {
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
        });
    });
    use_future(move || async move {
        if !input.peek().is_empty() {
            run.call((kind(), false));
        }
    });
    rsx! {
        section {class:"settings-content search-content",
            h1 { "검색" }
            form { class:"search-form", role:"search", onsubmit:move |event| {event.prevent_default();run.call((kind(),false));},
                label {r#for:"search-term", "검색어"}
                div {
                    input {id:"search-term", r#type:"search", name:"q", placeholder:if kind()==SearchKind::Accounts {"이름 또는 @사용자@서버"} else {"글의 단어"}, required:true, maxlength:"100", value:"{input}", oninput:move |e|input.set(e.value())}
                    button {class:"button button-primary", r#type:"submit", disabled:busy(), "검색"}
                }
            }
            div {class:"feed-tabs search-scopes",role:"group",aria_label:"검색 대상",
                for (scope,label) in [(SearchKind::Accounts,"계정"),(SearchKind::Notes,"글")] {
                    button {r#type:"button",class:if scope==kind() {"selected"} else {""},disabled:busy(),aria_pressed:scope==kind(), onclick:move |_|run.call((scope,false)), "{label}"}
                }
            }
            if let Some(message)=error() { ErrorNotice {message} }
            if busy() {Loading {label:"검색 중"}}
            else if !submitted().is_empty() && error().is_none() && page.read().accounts.is_empty() && page.read().notes.is_empty() {
                p {class:"search-empty",role:"status","검색 결과가 없습니다."}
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
            if kind()==SearchKind::Accounts && !busy() && !submitted().is_empty() && page.read().accounts.is_empty() && settings.read().as_ref().is_some_and(|s|s.as_ref().is_ok_and(|v|v.federation_enabled)) { RemoteProfileLookup {} }
            if page.read().next_cursor.is_some() {
                button {class:"button search-more",r#type:"button",disabled:busy(),onclick:move |_|run.call((kind(),true)), "더 보기"}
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
                match api::resolve_remote_actor(uri).await {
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
