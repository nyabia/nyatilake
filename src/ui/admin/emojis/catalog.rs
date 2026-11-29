use super::{editor::SelectedEditor, *};
use lucide_dioxus::{ArrowLeft, ChevronRight, FaceGrinning};

#[derive(Clone, PartialEq)]
pub(super) struct Choice {
    pub name: String,
    pub host: Option<String>,
}

struct Row {
    source: Choice,
    preview: Option<String>,
    category: Option<String>,
}

#[component]
pub(super) fn Catalog(remote: bool) -> Element {
    let mut query = use_signal(String::new);
    let mut cursors = use_signal(Vec::<String>::new);
    let mut selected = use_signal(|| None::<Choice>);
    let mut saved = use_signal(|| None::<String>);
    let mut revision = use_signal(|| 0_u32);
    let mut resource = use_resource(move || {
        revision();
        let q = query.read().trim().to_owned();
        let q = (!q.is_empty()).then_some(q);
        let before = cursors.read().last().cloned();
        async move {
            if remote {
                let page = api::known_remote_emojis(q, before).await?;
                let rows = page
                    .items
                    .into_iter()
                    .map(|item| Row {
                        source: Choice {
                            name: item.name,
                            host: Some(item.host),
                        },
                        preview: item.preview_url,
                        category: None,
                    })
                    .collect::<Vec<_>>();
                Ok::<_, ServerFnError>((rows, page.next_cursor))
            } else {
                let page = api::admin_emojis(before, q).await?;
                let rows = page
                    .emojis
                    .into_iter()
                    .map(|item| Row {
                        preview: Some(format!("/emoji-icons/{}", item.name)),
                        category: item.category,
                        source: Choice {
                            name: item.name,
                            host: None,
                        },
                    })
                    .collect();
                Ok((rows, page.next_cursor))
            }
        }
    });

    if let Some(choice) = selected() {
        return rsx! {
            button { class: "button button-small emoji-back", r#type: "button", onclick: move |_| selected.set(None),
                ArrowLeft {} {Message::EmojiCatalogReturn.text()} }
            SelectedEditor { choice, on_saved: move |name: String| {
                saved.set(Some(if remote { i18n::emoji_imported(&name) } else { i18n::emoji_metadata_saved(&name) }));
                selected.set(None);
                revision += 1;
            } }
        };
    }

    let heading = if remote {
        Message::EmojiRemoteCatalog
    } else {
        Message::EmojiLocalCatalog
    };
    let search = if remote {
        Message::EmojiCatalogSearch
    } else {
        Message::EmojiPickerSearchPlaceholder
    };
    rsx! {
        section { class: "settings-card emoji-browser", aria_label: heading.text(),
            h2 { {heading.text()} }
            if remote { p { class: "section-description", {Message::EmojiRemoteHint.text()} } }
            if let Some(message) = saved() { p { class: "save-success", role: "status", Check {} "{message}" } }
            input { r#type: "search", aria_label: search.text(), placeholder: search.text(), maxlength: "100", value: "{query}",
                oninput: move |e| { query.set(e.value()); cursors.write().clear(); saved.set(None); } }
            match &*resource.read() {
                None => rsx! { p { role: "status", {Message::EmojiLoading.text()} } },
                Some(Err(err)) => rsx! { ErrorNotice { message: error_text(err) }
                    button { class: "button button-small", onclick: move |_| resource.restart(), {Message::EmojiRetry.text()} } },
                Some(Ok((rows, next))) => rsx! {
                    if rows.is_empty() {
                        p { class: "section-description", {if !query.read().is_empty() { Message::EmojiNoResults } else if remote { Message::EmojiRemoteEmpty } else { Message::EmojiCustomEmpty }.text()} }
                    } else {
                        ul { class: "emoji-results",
                            for row in rows {
                                li { key: "{row.source.name}@{row.source.host.as_deref().unwrap_or_default()}",
                                    button { class: "emoji-result", r#type: "button", onclick: {
                                        let source = row.source.clone();
                                        move |_| { saved.set(None); selected.set(Some(source.clone())); }
                                    },
                                        if let Some(src) = &row.preview { img { src: "{src}", loading: "lazy", alt: "", class: "emoji-catalog-image" } }
                                        else { span { class: "emoji-catalog-image", aria_hidden: true, FaceGrinning {} } }
                                        span { class: "emoji-result-name", strong { ":{row.source.name}:" }
                                            if let Some(host) = &row.source.host { small { "{host}" } }
                                            else if let Some(category) = &row.category { small { "{category}" } }
                                        }
                                        span { class: "emoji-result-action", {if remote { Message::EmojiReviewImport } else { Message::EmojiEdit }.text()} ChevronRight {} }
                                    }
                                }
                            }
                        }
                    }
                    div { class: "emoji-pagination",
                        if !cursors.read().is_empty() { button { class: "button button-small", onclick: move |_| { cursors.write().pop(); }, {Message::EmojiPrevious.text()} } }
                        if let Some(next) = next { button { class: "button button-small", onclick: { let next = next.clone(); move |_| cursors.write().push(next.clone()) }, {Message::EmojiNext.text()} } }
                    }
                },
            }
        }
    }
}
