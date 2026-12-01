use super::{
    i18n::Message,
    pages::commit_api_error,
    shared::{Disclosure, ErrorNotice, Loading},
    AppState, Route,
};
use crate::api;
use dioxus::prelude::*;
use std::rc::Rc;

#[component]
pub(super) fn RevisionPage(id: String) -> Element {
    let state = use_context::<AppState>();
    let viewer = (state.viewer_revision)();
    rsx! {
        document::Title { {Message::NoteRevisions.text()} }
        document::Meta { name: "robots", content: "noindex" }
        main { class: "public-content detail-page revision-page",
            Link { class: "back-link", to: Route::NotePage { id: id.clone() }, {Message::RevisionBack.text()} }
            h1 { {Message::NoteRevisions.text()} }
            SuspenseBoundary { key: "{viewer}-{id}", fallback: |_| rsx! { Loading {} }, RevisionHistory { id } }
        }
    }
}

#[component]
fn RevisionHistory(id: String) -> Element {
    let state = use_context::<AppState>();
    let mut before = use_signal(|| None);
    let mut trigger = use_signal(|| None::<Rc<MountedData>>);
    let fetch_id = id.clone();
    let page = use_server_future(move || {
        (state.revision)();
        api::note_revisions(fetch_id.clone(), before())
    })?;
    let Some(result) = page() else {
        return rsx! { Loading {} };
    };
    let history = match result {
        Ok(page) => page,
        Err(err) => {
            commit_api_error(&err);
            return rsx! { ErrorNotice { message: err.to_string() } };
        }
    };
    rsx! {
        if history.editable {
            button { class: "button", r#type: "button", aria_haspopup: "dialog", disabled: !(state.interactive)(),
                onmounted: move |event| trigger.set(Some(event.data())),
                onclick: move |_| state.open_edit(history.note_id.clone(), id.clone(), None, trigger.peek().clone()),
                {Message::NoteActionEdit.text()}
            }
        }
        ol { class: "revision-list", for item in history.items {
            li { key: "{item.revision}",
                super::time::DetailTime { value: item.revised_at }
                if let Some(cw) = item.cw { Disclosure { class: "revision-warning", label: cw, p { "{item.body}" } } }
                else { p { "{item.body}" } }
            }
        } }
        nav { class: "pagination",
            if before().is_some() { button { class: "button", onclick: move |_| before.set(None), {Message::RevisionLatest.text()} } }
            if let Some(cursor) = history.next_before { button { class: "button", onclick: move |_| before.set(Some(cursor)), {Message::RevisionOlder.text()} } }
        }
    }
}
