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
}

#[component]
pub(super) fn Catalog(q: String) -> Element {
    let nav = navigator();
    let submitted = q.clone();
    let mut cursors = use_signal(Vec::<String>::new);
    let mut selected = use_signal(|| None::<Choice>);
    let mut saved = use_signal(|| None::<String>);
    let mut revision = use_signal(|| 0_u32);
    let mut resource = use_resource(move || {
        revision();
        let q = (!submitted.is_empty()).then(|| submitted.clone());
        let before = cursors.read().last().cloned();
        async move {
            let page = api::emojis::known_remote_emojis(q, before).await?;
            let rows = page
                .items
                .into_iter()
                .map(|item| Row {
                    source: Choice {
                        name: item.name,
                        host: Some(item.host),
                    },
                    preview: item.preview_url,
                })
                .collect::<Vec<_>>();
            Ok::<_, ServerFnError>((rows, page.next_cursor))
        }
    });

    if let Some(choice) = selected() {
        return rsx! {
            button { class: "button button-small emoji-back", r#type: "button", onclick: move |_| selected.set(None),
                ArrowLeft {} {Message::EmojiCatalogReturn.text()} }
            SelectedEditor { choice, on_saved: move |name: String| {
                saved.set(Some(i18n::emoji_imported(&name)));
                selected.set(None);
                revision += 1;
            } }
        };
    }

    let heading = Message::EmojiRemoteCatalog;
    let search = Message::EmojiCatalogSearch;
    rsx! {
        section { class: "settings-card emoji-browser", aria_label: heading.text(),
            h2 { {heading.text()} }
            p { class: "section-description", {Message::EmojiRemoteHint.text()} }
            if let Some(message) = saved() { p { class: "save-success", role: "status", Check {} "{message}" } }
            QuerySearchForm { id: "emoji-remote-search", label: search.text(), initial: q.clone(),
                on_submit: move |q| { nav.push(EmojiQuery { tab: Section::Remote, q, ..Default::default() }.route()); }
            }
            match &*resource.read() {
                None => rsx! { p { role: "status", {Message::EmojiLoading.text()} } },
                Some(Err(err)) => rsx! { ErrorNotice { message: error_text(err) }
                    button { class: "button button-small", onclick: move |_| resource.restart(), {Message::EmojiRetry.text()} } },
                Some(Ok((rows, next))) => rsx! {
                    if rows.is_empty() {
                        p { class: "section-description", {if q.is_empty() { Message::EmojiRemoteEmpty } else { Message::EmojiNoResults }.text()} }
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
                                        }
                                        span { class: "emoji-result-action", {Message::EmojiReviewImport.text()} ChevronRight {} }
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
