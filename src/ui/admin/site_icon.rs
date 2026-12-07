use super::{ErrorNotice, Message};
use crate::{
    api, media_api,
    models::site::SITE_ICON_UPLOAD_LIMIT,
    ui::{i18n, preview_url::PreviewUrl, shared::use_site_info, site_icon, AppState},
};
use dioxus::{html::FileData, prelude::*};
use std::rc::Rc;

#[component]
pub(super) fn SiteIconEditor() -> Element {
    let mut site = use_site_info();
    let state = use_context::<AppState>();
    let limit = (state.max_upload_bytes)().min(SITE_ICON_UPLOAD_LIMIT as u64);
    let mut selected = use_signal(|| None::<(FileData, Option<Rc<PreviewUrl>>)>);
    let mut busy = use_signal(|| false);
    let mut result = use_signal(|| None::<Result<Message, String>>);

    let change = use_callback(move |file: Option<FileData>| {
        if busy() {
            return;
        }
        busy.set(true);
        result.set(None);
        spawn(async move {
            let (response, success) = match file {
                Some(file) => (
                    media_api::upload_site_icon(file.into()).await,
                    Message::AdminIconSaved,
                ),
                None => (
                    api::site::reset_site_icon().await,
                    Message::AdminIconRestored,
                ),
            };
            match response {
                Ok(updated) => {
                    let mut cached = site.write();
                    if let Some(Ok(current)) = cached.as_mut() {
                        current.icon_url = updated.icon_url;
                    } else {
                        *cached = Some(Ok(updated));
                    }
                    selected.set(None);
                    result.set(Some(Ok(success)));
                }
                Err(error) => result.set(Some(Err(match error {
                    ServerFnError::ServerError { message, .. } if !message.is_empty() => message,
                    _ => Message::AdminIconFailed.text(),
                }))),
            }
            busy.set(false);
        });
    });

    let cache = site.read();
    let current = site_icon::configured(&cache);
    let pending = selected.read();
    let preview = pending.as_ref().and_then(|(_, preview)| preview.as_ref());
    let src = preview.map(|url| url.0.as_str()).or(current);
    let disabled = !(state.interactive)() || busy();
    rsx! {
        section { class: "settings-card site-icon-editor", aria_labelledby: "site-icon-heading",
            h2 { id: "site-icon-heading", {Message::AdminIcon.text()} }
            img { class: "site-icon-preview", width: "64", height: "64",
                src: src.map_or_else(|| site_icon::BUILTIN.to_string(), str::to_owned),
                alt: if preview.is_some() { Message::AdminIconPreview.text() } else { Message::AdminIconCurrent.text() } }
            p { class: "section-description", id: "site-icon-hint", {i18n::site_icon_size_message(limit, false)} }
            div { class: "emoji-file-selection",
                label { class: "button button-small profile-image-picker",
                    {Message::AdminIconChoose.text()}
                    input { id: "site-icon-file", r#type: "file", accept: "image/png,image/jpeg,image/webp", disabled,
                        aria_label: Message::AdminIconChoose.text(), aria_describedby: "site-icon-hint",
                        onchange: move |event| {
                            let Some(file) = pick_file(event) else { return };
                            if file.size() > limit {
                                selected.set(None);
                                result.set(Some(Err(i18n::site_icon_size_message(limit, true))));
                                return;
                            }
                            let preview = PreviewUrl::for_file(&file);
                            selected.set(Some((file, preview)));
                            result.set(None);
                        }
                    }
                }
                if let Some((file, _)) = pending.as_ref() { span { "{file.name()}" } }
            }
            div { class: "settings-save",
                button { id: "site-icon-apply", class: "button button-primary", r#type: "button", disabled: disabled || pending.is_none(),
                    onclick: move |_| {
                        if let Some((file, _)) = selected.peek().as_ref() { change.call(Some(file.clone())); }
                    }, {Message::AdminIconApply.text()} }
                button { id: "site-icon-reset", class: "button", r#type: "button", disabled: disabled || current.is_none(),
                    onclick: move |_| change.call(None), {Message::AdminIconReset.text()} }
            }
            if busy() { p { role: "status", {Message::AdminIconBusy.text()} } }
            match result() {
                Some(Ok(message)) => rsx! { p { class: "save-success", role: "status", {message.text()} } },
                Some(Err(message)) => rsx! { ErrorNotice { message } },
                None => rsx! {},
            }
        }
    }
}

fn pick_file(event: FormEvent) -> Option<FileData> {
    let file = event.files().into_iter().next()?;
    // Keep the file in component state, not in the input. Picking the same file
    // again after a failed request or reset must still fire a change event.
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        use dioxus::web::WebEventExt;
        use web_sys::wasm_bindgen::JsCast;
        if let Some(input) = event
            .data()
            .try_as_web_event()
            .and_then(|e| e.target())
            .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
        {
            input.set_value("");
        }
    }
    Some(file)
}
