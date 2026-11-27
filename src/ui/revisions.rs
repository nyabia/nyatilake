use super::{
    i18n::Message,
    pages::commit_api_error,
    shared::{Disclosure, ErrorNotice, Loading},
    AppState, Route,
};
use crate::{api, models::NoteRevision};
use dioxus::prelude::*;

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
    let mut page = use_server_future(move || api::note_revisions(id.clone(), before()))?;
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
        if history.editable && before().is_none() {
            if let Some(current) = history.items.first() {
                EditRevision { key: "{current.revision}", id: history.note_id.clone(), current: current.clone(),
                    on_saved: move |_| { state.refresh(); page.restart(); } }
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

#[component]
fn EditRevision(id: String, current: NoteRevision, on_saved: EventHandler<()>) -> Element {
    let mut body = use_signal(|| current.body.clone());
    let mut cw = use_signal(|| current.cw.clone().unwrap_or_default());
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    rsx! {
        form { class: "settings-card revision-form", onsubmit: move |event| {
            event.prevent_default();
            if busy() { return; }
            busy.set(true); error.set(None);
            let id = id.clone();
            spawn(async move {
                match api::edit_note(id, current.revision, body(), Some(cw())).await {
                    Ok(()) => on_saved.call(()), Err(err) => error.set(Some(err.to_string())),
                }
                busy.set(false);
            });
        },
            label { {Message::RevisionCw.text()} input { maxlength: 200, value: "{cw}", oninput: move |ev| cw.set(ev.value()) } }
            label { {Message::RevisionBody.text()} textarea { maxlength: 5000, rows: 5, value: "{body}", oninput: move |ev| body.set(ev.value()) } }
            p { class: "section-description", {Message::RevisionHint.text()} }
            if let Some(message) = error() { ErrorNotice { message } }
            button { r#type: "submit", class: "button button-primary", disabled: busy(), {Message::RevisionSave.text()} }
        }
    }
}
