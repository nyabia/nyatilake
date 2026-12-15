use super::{catalog::Choice, *};
use crate::models::emoji::EmojiMetadata;

#[derive(Clone, PartialEq)]
struct Draft {
    name: String,
    metadata: EmojiMetadataUpdate,
    source_url: Option<String>,
}

impl From<EmojiImport> for Draft {
    fn from(item: EmojiImport) -> Self {
        Self {
            name: item.name,
            source_url: Some(item.url),
            metadata: EmojiMetadataUpdate {
                category: item.category,
                aliases: item.aliases,
                license: item.license,
                allowed_roles: item.allowed_roles,
                sensitive: item.sensitive,
                local_only: item.local_only,
            },
        }
    }
}

impl From<EmojiMetadata> for Draft {
    fn from(item: EmojiMetadata) -> Self {
        Self {
            name: item.name,
            source_url: None,
            metadata: EmojiMetadataUpdate {
                category: item.category,
                aliases: item.aliases,
                license: item.license,
                allowed_roles: item.allowed_roles,
                sensitive: item.sensitive,
                local_only: item.local_only,
            },
        }
    }
}

#[component]
pub(super) fn SelectedEditor(choice: Choice, on_saved: EventHandler<String>) -> Element {
    let mut loaded = use_resource(use_reactive((&choice,), |(source,)| async move {
        match source.host {
            Some(host) => api::emojis::known_remote_emoji(host, source.name)
                .await
                .map(Draft::from),
            None => api::emojis::emoji_metadata(source.name)
                .await
                .map(Draft::from),
        }
    }));
    let state = loaded.read();
    match &*state {
        None => rsx! { p { role: "status", {Message::EmojiLoading.text()} } },
        Some(Err(err)) => rsx! { ErrorNotice { message: error_text(err) }
        button { class: "button", onclick: move |_| loaded.restart(), {Message::EmojiRetry.text()} } },
        Some(Ok(draft)) => rsx! { EditForm { choice, draft: draft.clone(), on_saved } },
    }
}

#[component]
fn EditForm(choice: Choice, draft: Draft, on_saved: EventHandler<String>) -> Element {
    let remote = choice.host.is_some();
    let mut failed = use_signal(|| false);
    let preview = match &choice.host {
        Some(host) => crate::models::emoji::preview_route(host, &choice.name),
        None => format!("/emoji-icons/{}", choice.name),
    };
    let mut name = use_signal(|| draft.name.clone());
    let mut category = use_signal(|| draft.metadata.category.clone().unwrap_or_default());
    let mut aliases = use_signal(|| draft.metadata.aliases.join(", "));
    let license = use_signal(|| draft.metadata.license.clone().unwrap_or_default());
    let mut allowed_roles = use_signal(|| draft.metadata.allowed_roles.join(", "));
    let mut sensitive = use_signal(|| draft.metadata.sensitive);
    let mut local_only = use_signal(|| draft.metadata.local_only);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut catalog = use_context::<AppState>().emoji_catalog;

    let save = {
        let source = choice.clone();
        move |event: FormEvent| {
            event.prevent_default();
            if busy() {
                return;
            }
            let license_value = license();
            let fields = EmojiMetadataUpdate {
                category: nonempty(category()),
                aliases: split_list(&aliases()),
                // A provided empty value explicitly clears the source license.
                license: if remote {
                    Some(license_value)
                } else {
                    nonempty(license_value)
                },
                allowed_roles: split_list(&allowed_roles()),
                sensitive: sensitive(),
                local_only: local_only(),
            };
            let source = source.clone();
            let destination = name();
            let url = draft.source_url.clone();
            busy.set(true);
            error.set(None);
            spawn(async move {
                let result = match source.host {
                    Some(host) => {
                        api::emojis::import_known_emoji(
                            host,
                            source.name,
                            EmojiImport {
                                name: destination,
                                url: url.unwrap_or_default(),
                                category: fields.category,
                                aliases: fields.aliases,
                                license: fields.license,
                                allowed_roles: fields.allowed_roles,
                                sensitive: fields.sensitive,
                                local_only: fields.local_only,
                            },
                        )
                        .await
                    }
                    None => api::emojis::update_emoji_metadata(source.name, fields).await,
                };
                busy.set(false);
                match result {
                    Ok(saved) => {
                        catalog.write().invalidate();
                        on_saved.call(saved.name);
                    }
                    Err(err) => error.set(Some(error_text(&err))),
                }
            });
        }
    };

    rsx! {
        form { class: "settings-card emoji-review", onsubmit: save,
            h2 { {if remote { Message::EmojiReviewImport } else { Message::EmojiMetadata }.text()} }
            crate::mfm_view::EmojiInfo {
                label: format!(":{}:", choice.name),
                by: choice.host.as_ref().map(|host| format!("{} · {host}", Message::EmojiSource.text())),
                glyph: rsx! {
                    if !failed() { img { src: preview, alt: "", onerror: move |_| failed.set(true) } }
                },
            }
            if failed() { p { class: "section-description", role: "status", {Message::EmojiPreviewUnavailable.text()} } }
            if let Some(host) = choice.host {
                button { r#type: "button", class: "button button-small", disabled: busy(), onclick: move |_| {
                    if busy() { return; }
                    let origin = format!("https://{host}");
                    let original = choice.name.clone();
                    error.set(None); busy.set(true);
                    spawn(async move {
                        match api::emojis::remote_emoji_detail(origin, original).await {
                            Ok(detail) => {
                                category.set(detail.category.unwrap_or_default()); aliases.set(detail.aliases.join(", "));
                                allowed_roles.set(detail.allowed_roles.join(", "));
                                sensitive.set(detail.sensitive); local_only.set(detail.local_only);
                            }
                            Err(err) => error.set(Some(error_text(&err))),
                        }
                        busy.set(false);
                    });
                }, {Message::EmojiFetchDetail.text()} }
                label { r#for: "emoji-destination", {Message::EmojiDestination.text()} }
                input { id: "emoji-destination", value: "{name}", maxlength: "100", pattern: "[A-Za-z0-9_]+", required: true,
                    disabled: busy(), oninput: move |e| name.set(e.value()) }
            }
            EmojiMetadataFields { prefix: "emoji-edit", category, aliases, license, allowed_roles, sensitive, local_only, disabled: busy() }
            if let Some(message) = error() { ErrorNotice { message } }
            button { r#type: "submit", class: "button button-primary", disabled: busy(),
                {if remote { Message::EmojiImport } else { Message::EmojiMetadataUpdate }.text()} }
        }
    }
}

fn nonempty(value: String) -> Option<String> {
    (!value.trim().is_empty()).then_some(value)
}
