mod diff;

use super::{
    i18n::{revision_comparison, revision_number, Message},
    pages::commit_api_error,
    shared::{ErrorNotice, Loading, NativeDisclosure},
    AppState, Route,
};
use crate::{
    api,
    models::note::{NoteRevision, NoteRevisions},
};
use dioxus::prelude::*;
use lucide_dioxus::{RotateCcwClock, X};
use std::rc::Rc;

type Mounted = Signal<Option<Rc<MountedData>>>;

#[component]
pub(super) fn RevisionLink(id: String) -> Element {
    let state = use_context::<AppState>();
    let interactive = (state.interactive)();
    let mut open = use_signal(|| false);
    let mut trigger: Mounted = use_signal(|| None);
    let href = Route::RevisionPage {
        id: id.clone(),
        before: None,
    }
    .to_string();
    let label = Message::NoteRevisions.text();
    rsx! {
        a { href, class: "note-history-link", title: &label, aria_label: &label,
            aria_haspopup: interactive.then_some("dialog"),
            onmounted: move |event| trigger.set(Some(event.data())),
            onclick: move |event: MouseEvent| {
                if interactive && unmodified_primary_click(&event) {
                    event.prevent_default();
                    event.stop_propagation();
                    open.set(true);
                }
            },
            span { aria_hidden: "true", RotateCcwClock {} }
        }
        if open() {
            RevisionModal { id, trigger, on_close: move |_| open.set(false) }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct ModalActions {
    trigger: Mounted,
    close: EventHandler<()>,
    page: EventHandler<Option<i32>>,
}

#[component]
fn RevisionModal(id: String, trigger: Mounted, on_close: EventHandler<()>) -> Element {
    let state = use_context::<AppState>();
    let mut cursor = use_signal(|| None::<i32>);
    let mut node: Mounted = use_signal(|| None);
    let close = use_callback(move |()| {
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        if let Some(dialog) = node.peek().as_deref().and_then(native_dialog) {
            dialog.close();
        }
        on_close.call(());
    });
    let page = use_callback(move |before| {
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        if let Some(dialog) = node.peek().as_deref().and_then(native_dialog) {
            dialog.set_scroll_top(0);
            if let Ok(Some(heading)) = dialog.query_selector(".revision-dialog-title") {
                focus_without_scroll(&heading);
            }
        }
        cursor.set(before);
    });

    let before = cursor();
    let viewer = (state.viewer_revision)();
    let modal = ModalActions {
        trigger,
        close,
        page,
    };
    rsx! {
        dialog { class: "revision-dialog", aria_label: Message::NoteRevisions.text(),
            onmounted: move |event| {
                let data = event.data();
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                if let Some(dialog) = native_dialog(&data) {
                    if let Some(opener) = trigger.peek().as_deref().and_then(|data| data.downcast::<web_sys::Element>()) {
                        focus_without_scroll(opener);
                    }
                    let _ = dialog.show_modal();
                }
                node.set(Some(data));
            },
            oncancel: move |event: Event<CancelData>| {
                event.prevent_default();
                event.stop_propagation();
                close.call(());
            },
            onclick: move |event| event.stop_propagation(),
            onkeydown: move |event| event.stop_propagation(),
            header { class: "revision-dialog-header",
                h2 { class: "revision-dialog-title", tabindex: "-1", {Message::NoteRevisions.text()} }
                button { class: "button button-small revision-close", r#type: "button", autofocus: true,
                    onclick: move |_| close.call(()),
                    X {} {Message::RevisionClose.text()}
                }
            }
            div { class: "revision-dialog-content",
                for id in [id] {
                    SuspenseBoundary { key: "{viewer}-{id}-{before:?}", fallback: |_| rsx! { Loading {} },
                        RevisionHistory { id, before, modal }
                    }
                }
            }
        }
    }
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn native_dialog(data: &MountedData) -> Option<&web_sys::HtmlDialogElement> {
    use web_sys::wasm_bindgen::JsCast;
    data.downcast::<web_sys::Element>()?.dyn_ref()
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn focus_without_scroll(element: &web_sys::Element) {
    use web_sys::{
        js_sys::{Function, Object, Reflect},
        wasm_bindgen::JsCast,
    };
    if let Ok(focus) = Reflect::get(element, &"focus".into()) {
        if let Some(focus) = focus.dyn_ref::<Function>() {
            let options = Object::new();
            let _ = Reflect::set(&options, &"preventScroll".into(), &true.into());
            let _ = focus.call1(element, &options);
        }
    }
}

fn unmodified_primary_click(event: &MouseEvent) -> bool {
    event.modifiers().is_empty()
        && event.trigger_button() == Some(dioxus::html::input_data::MouseButton::Primary)
}

#[component]
fn RevisionPageLink(id: String, before: Option<i32>, modal: Option<ModalActions>) -> Element {
    let href = Route::RevisionPage { id, before }.to_string();
    let label = if before.is_some() {
        Message::RevisionOlder
    } else {
        Message::RevisionLatest
    };
    rsx! {
        a { class: "button revision-page-link", href,
            onclick: move |event: MouseEvent| {
                if let Some(modal) = modal.filter(|_| unmodified_primary_click(&event)) {
                    event.prevent_default();
                    modal.page.call(before);
                }
            },
            {label.text()}
        }
    }
}

fn older_version(history: &NoteRevisions, index: usize) -> Option<&NoteRevision> {
    let revision = history.items[index].revision;
    if revision <= 0 {
        return None;
    }
    history
        .items
        .get(index + 1)
        .or(history.older_neighbor.as_ref())
        .filter(|older| older.revision == revision - 1)
}

fn version_label(revision: i32) -> String {
    if revision == 0 {
        Message::RevisionOriginal.text()
    } else {
        revision_number(revision)
    }
}

fn snapshot(item: &NoteRevision, history: &NoteRevisions) -> Element {
    let body = if item.body.is_empty() {
        rsx! { p { class: "revision-field-note", {Message::RevisionEmptyValue.text()} } }
    } else {
        rsx! { div { class: "revision-field-text", dir: "auto",
            super::shared::NoteBody { note_id: history.note_id.clone(), remote: history.remote,
                extension_properties: history.extension_properties.clone(), text: item.body.clone(), preview: true }
        } }
    };
    rsx! {
        div { class: "revision-snapshot",
            if let Some(cw) = &item.cw {
                NativeDisclosure { class: "revision-disclosure",
                    label: rsx! {
                        {Message::RevisionWarning.text()} ": "
                        span { dir: "auto", "{cw}" }
                    },
                    {body}
                }
            } else {
                {body}
            }
        }
    }
}

// Comparisons describe actual stored edits, not differences between display plugins.
fn version_entry(
    item: &NoteRevision,
    previous: Option<&NoteRevision>,
    history: &NoteRevisions,
) -> Element {
    let version = version_label(item.revision);
    rsx! {
        li { key: "{item.revision}", class: "revision-version", "data-revision": item.revision,
            header { class: "revision-version-heading",
                strong { "{version}" }
                super::time::DetailTime { value: item.revised_at.clone() }
            }
            if let Some(previous) = previous {
                section { class: "revision-diff", "data-older-revision": previous.revision,
                    h3 { {revision_comparison(&version_label(previous.revision))} }
                    {field_diff(Message::RevisionWarning, previous.cw.as_deref(), item.cw.as_deref())}
                    if previous.cw.is_some() || item.cw.is_some() {
                        NativeDisclosure { class: "revision-disclosure revision-body-diff",
                            label: rsx! { {Message::RevisionRevealDiff.text()} },
                            {field_diff(Message::RevisionBody, Some(&previous.body), Some(&item.body))}
                        }
                    } else {
                        {field_diff(Message::RevisionBody, Some(&previous.body), Some(&item.body))}
                    }
                }
                NativeDisclosure { class: "revision-disclosure revision-version-snapshot",
                    label: rsx! { {Message::RevisionShowVersion.text()} },
                    {snapshot(item, history)}
                }
            } else {
                if item.revision != 0 {
                    p { class: "revision-field-note", {Message::RevisionMissingComparison.text()} }
                }
                {snapshot(item, history)}
            }
        }
    }
}

fn field_diff(label: Message, before: Option<&str>, after: Option<&str>) -> Element {
    let older = before.map(diff::normalized);
    let newer = after.map(diff::normalized);
    let unchanged = older == newer;
    let old_text = older.as_deref().unwrap_or_default();
    let new_text = newer.as_deref().unwrap_or_default();
    let label = label.text();
    rsx! {
        div { class: "revision-field",
            p { class: "revision-field-label", "{label}" }
            if unchanged {
                p { class: "revision-field-note", {Message::RevisionUnchanged.text()} }
                if !new_text.is_empty() {
                    p { class: "revision-field-text", dir: "auto", "{new_text}" }
                }
            } else {
                {diff_text(old_text, new_text, older.is_none())}
            }
        }
    }
}

fn diff_text(older: &str, newer: &str, introduced: bool) -> Element {
    let added = Message::RevisionAdded.text();
    let removed = Message::RevisionRemoved.text();
    let end = Message::RevisionChangeEnd.text();
    rsx! {
        p { class: "revision-field-text", dir: "auto",
            if older.is_empty() && newer.is_empty() {
                {changed_text(&Message::RevisionEmptyValue.text(), if introduced { &added } else { &removed }, &end, introduced)}
            } else {
                for run in diff::compare(older, newer) {
                    match run {
                        diff::Run::Equal(text) => rsx! { "{text}" },
                        diff::Run::Removed(text) => changed_text(text, &removed, &end, false),
                        diff::Run::Added(text) => changed_text(text, &added, &end, true),
                    }
                }
            }
        }
    }
}

fn changed_text(text: &str, label: &str, end: &str, added: bool) -> Element {
    let announces_change = rsx! { span { class: "sr-only", "{label}: " } };
    let end = rsx! { span { class: "sr-only", " {end} " } };
    let whitespace = text.chars().all(char::is_whitespace).then_some("");
    if added {
        rsx! { ins { "data-whitespace": whitespace, {announces_change} "{text}" {end} } }
    } else {
        rsx! { del { "data-whitespace": whitespace, {announces_change} "{text}" {end} } }
    }
}

#[component]
pub(super) fn RevisionPage(id: String, before: Option<i32>) -> Element {
    let state = use_context::<AppState>();
    let viewer = (state.viewer_revision)();
    rsx! {
        document::Meta { name: "robots", content: "noindex" }
        main { class: "public-content detail-page revision-page",
            Link { class: "back-link", to: Route::NotePage { id: id.clone() }, {Message::RevisionBack.text()} }
            h1 { {Message::NoteRevisions.text()} }
            for id in [id] {
                SuspenseBoundary { key: "{viewer}-{id}-{before:?}", fallback: |_| rsx! { Loading {} },
                    RevisionHistory { id, before }
                }
            }
        }
    }
}

#[component]
fn RevisionHistory(id: String, before: Option<i32>, modal: Option<ModalActions>) -> Element {
    let state = use_context::<AppState>();
    let interactive = (state.interactive)();
    let mut trigger = use_signal(|| None::<Rc<MountedData>>);
    let fetch_id = id.clone();
    let page = use_server_future(move || {
        (state.revision)();
        api::notes::note_revisions(fetch_id.clone(), before)
    })?;
    let response = page.read();
    let Some(result) = response.as_ref() else {
        return rsx! { Loading {} };
    };
    let history = match result {
        Ok(page) => page,
        Err(err) => {
            commit_api_error(err);
            return rsx! { ErrorNotice { message: err.to_string() } };
        }
    };
    rsx! {
        if history.editable {
            {
                let note_id = history.note_id.clone();
                let public_id = id.clone();
                rsx! {
                    button { class: "button revision-edit", r#type: "button", aria_haspopup: "dialog", disabled: !interactive,
                        onmounted: move |event| trigger.set(Some(event.data())),
                        onclick: move |_| {
                            let source = if let Some(modal) = modal {
                                modal.close.call(());
                                modal.trigger.peek().clone()
                            } else {
                                trigger.peek().clone()
                            };
                            state.open_edit(note_id.clone(), public_id.clone(), None, source);
                        },
                        {Message::NoteActionEdit.text()}
                    }
                }
            }
        }
        if history.items.is_empty() {
            p { class: "revision-field-note", {Message::RevisionEmptyPage.text()} }
        } else {
            if older_version(history, 0).is_some() {
                p { class: "revision-diff-legend", {Message::RevisionLegend.text()} }
            }
            ol { class: "revision-list", role: "list",
                for (i, item) in history.items.iter().enumerate() {
                    {version_entry(item, older_version(history, i), history)}
                }
            }
        }
        if before.is_some() || history.next_before.is_some() {
            nav { class: "pagination revision-pagination", aria_label: Message::NoteRevisions.text(),
                if before.is_some() {
                    RevisionPageLink { id: id.clone(), before: None, modal }
                }
                if let Some(cursor) = history.next_before {
                    RevisionPageLink { id, before: Some(cursor), modal }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{older_version, NoteRevision, NoteRevisions};

    fn version(revision: i32) -> NoteRevision {
        NoteRevision {
            revision,
            revised_at: String::new(),
            body: format!("본문 {revision}"),
            cw: None,
        }
    }

    #[test]
    fn last_visible_version_can_compare_across_a_page_boundary() {
        let mut history = NoteRevisions {
            note_id: "note".to_owned(),
            remote: false,
            extension_properties: Default::default(),
            editable: false,
            allow_quotes: None,
            items: vec![version(21), version(20), version(19)],
            older_neighbor: Some(version(18)),
            next_before: Some(19),
        };
        assert_eq!(
            older_version(&history, 2).map(|item| item.body.as_str()),
            Some("본문 18")
        );

        history.older_neighbor = None;
        assert!(older_version(&history, 2).is_none());
        history.older_neighbor = Some(version(17));
        assert!(older_version(&history, 2).is_none());

        history.items = vec![version(1), version(0)];
        history.older_neighbor = None;
        history.next_before = None;
        assert_eq!(
            older_version(&history, 0).map(|item| item.revision),
            Some(0)
        );
        assert!(older_version(&history, 1).is_none());
    }
}
