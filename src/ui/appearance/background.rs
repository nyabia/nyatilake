use crate::ui::{i18n::Message, shared::ErrorNotice, AppState};
use dioxus::{html::FileData, prelude::*};

#[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
const MAX_STORED_CHARS: usize = 768 * 1024;
#[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
const JPEG_DATA_PREFIX: &str = "data:image/jpeg;base64,";

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn storage_key(account_id: &str) -> String {
    format!("nyatilake.theme-background.v1.{account_id}")
}

#[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
fn valid_background(url: &str) -> bool {
    if url.len() > MAX_STORED_CHARS {
        return false;
    }
    url.strip_prefix(JPEG_DATA_PREFIX).is_some_and(|payload| {
        let unpadded = payload.trim_end_matches('=');
        !unpadded.is_empty()
            && payload.len().is_multiple_of(4)
            && payload.len() - unpadded.len() <= 2
            && unpadded
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/'))
    })
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn storage() -> Result<web_sys::Storage, Message> {
    web_sys::window()
        .and_then(|window| window.local_storage().ok().flatten())
        .ok_or(Message::SettingsBackgroundStorageError)
}

fn load(_account_id: &str) -> Result<Option<String>, Message> {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    return storage()?
        .get_item(&storage_key(_account_id))
        .map(|url| url.filter(|url| valid_background(url)))
        .map_err(|_| Message::SettingsBackgroundStorageError);
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    Err(Message::SettingsBackgroundStorageError)
}

fn store(_account_id: &str, _image: Option<&str>) -> Result<(), Message> {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        let storage = storage()?;
        let key = storage_key(_account_id);
        match _image {
            Some(url) => storage.set_item(&key, url),
            None => storage.remove_item(&key),
        }
        .map_err(|_| Message::SettingsBackgroundStorageError)?;
        apply_document(_image);
        Ok(())
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    Err(Message::SettingsBackgroundStorageError)
}

async fn decode(_file: &FileData) -> Result<String, Message> {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        let image = crate::ui::image_crop::background_data_url(_file, MAX_STORED_CHARS).await?;
        valid_background(&image)
            .then_some(image)
            .ok_or(Message::SettingsBackgroundUnsupported)
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    Err(Message::SettingsBackgroundUnsupported)
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn apply_document(image: Option<&str>) {
    let Some(root) = super::document_root() else {
        return;
    };
    if let Some(url) = image {
        if root
            .style()
            .set_property("--theme-background-image", &format!("url(\"{url}\")"))
            .is_ok()
        {
            let _ = root.set_attribute("data-theme-background", "");
            return;
        }
    }
    let _ = root.remove_attribute("data-theme-background");
    let _ = root.style().remove_property("--theme-background-image");
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub(in crate::ui) fn apply_account_background(account_id: Option<&str>) {
    let image = account_id.and_then(|account_id| load(account_id).ok().flatten());
    apply_document(image.as_deref());
}

fn is_owner(state: AppState, account_id: &str) -> bool {
    state
        .account
        .peek()
        .as_ref()
        .is_some_and(|account| account.id == account_id)
}

#[component]
pub(in crate::ui) fn BackgroundSettings(account_id: String) -> Element {
    let state = use_context::<AppState>();
    let mut current = use_signal(|| None::<String>);
    let mut draft = use_signal(|| None::<String>);
    let mut ready = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut input_key = use_signal(|| 0_u64);
    let mut status = use_signal(|| None::<Message>);
    let mut error = use_signal(|| None::<Message>);
    use_effect({
        let account_id = account_id.clone();
        move || {
            if !is_owner(state, &account_id) {
                return;
            }
            match load(&account_id) {
                Ok(image) => {
                    current.set(image);
                    ready.set(true);
                }
                Err(message) => error.set(Some(message)),
            }
        }
    });
    let select = use_callback({
        let account_id = account_id.clone();
        move |file: FileData| {
            if busy() || !ready() || !is_owner(state, &account_id) {
                return;
            }
            input_key += 1;
            busy.set(true);
            status.set(None);
            error.set(None);
            let viewer = *state.viewer_revision.peek();
            let account_id = account_id.clone();
            spawn(async move {
                let result = decode(&file).await;
                busy.set(false);
                if *state.viewer_revision.peek() == viewer && is_owner(state, &account_id) {
                    match result {
                        Ok(image) => draft.set(Some(image)),
                        Err(message) => error.set(Some(message)),
                    }
                }
            });
        }
    });
    let save = use_callback(move |save_draft: bool| {
        if busy() || !ready() || !is_owner(state, &account_id) {
            return;
        }
        let result = if save_draft {
            let pending = draft.read();
            let Some(image) = pending.as_deref() else {
                return;
            };
            store(&account_id, Some(image))
        } else {
            store(&account_id, None)
        };
        match result {
            Ok(()) => {
                if save_draft {
                    current.set(draft.write().take());
                } else {
                    draft.set(None);
                    current.set(None);
                }
                error.set(None);
                status.set(Some(if save_draft {
                    Message::SettingsBackgroundSaved
                } else {
                    Message::SettingsBackgroundRemoved
                }));
            }
            Err(message) => {
                status.set(None);
                error.set(Some(message));
            }
        }
    });
    let pending = draft.read();
    let saved = current.read();
    rsx! {
        section { id: "theme-background-settings", class: "settings-card theme-background-settings", aria_labelledby: "theme-background-title",
            h3 { id: "theme-background-title", {Message::SettingsBackground.text()} }
            p { id: "theme-background-hint", class: "section-description", {Message::SettingsBackgroundHint.text()} }
            if let Some(src) = pending.as_ref().or(saved.as_ref()) {
                img { id: "theme-background-preview", src: "{src}", alt: Message::SettingsBackgroundPreview.text() }
            }
            div { class: "theme-background-actions",
                label { class: "button button-small theme-background-picker", "data-disabled": (busy() || !ready()).then_some(""),
                    {Message::SettingsBackgroundChoose.text()}
                    input { id: "theme-background-file", key: "{input_key}", r#type: "file",
                        accept: "image/jpeg,image/png,image/apng,image/webp,image/gif",
                        aria_describedby: "theme-background-hint", disabled: busy() || !ready(),
                        onchange: move |event| {
                            if let Some(file) = event.files().into_iter().next() { select.call(file); }
                        }
                    }
                }
                if pending.is_some() {
                    button { id: "theme-background-save", class: "button button-small button-primary", r#type: "button", disabled: busy(),
                        onclick: move |_| save.call(true), {Message::SettingsBackgroundSave.text()}
                    }
                    button { id: "theme-background-cancel", class: "button button-small", r#type: "button", disabled: busy(),
                        onclick: move |_| { draft.set(None); error.set(None); }, {Message::SettingsBackgroundCancel.text()}
                    }
                } else if saved.is_some() {
                    button { id: "theme-background-remove", class: "button button-small", r#type: "button", disabled: busy(),
                        onclick: move |_| save.call(false), {Message::SettingsBackgroundRemove.text()}
                    }
                }
            }
            div { class: "save-success", role: "status",
                if busy() { {Message::SettingsBackgroundBusy.text()} }
                else if let Some(message) = status() { {message.text()} }
            }
            if let Some(message) = error() { ErrorNotice { message: message.text() } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_storage_accepts_only_bounded_jpeg_data_urls() {
        assert!(valid_background("data:image/jpeg;base64,/9j/"));
        for invalid in [
            "https://example.com/image.jpg",
            "data:image/svg+xml;base64,AAAA",
            "data:image/jpeg;base64,",
            "data:image/jpeg;base64,AAAA\");url(https://example.com/)",
            "data:image/jpeg;base64,A=AA",
        ] {
            assert!(!valid_background(invalid));
        }
        let oversized = "A".repeat(MAX_STORED_CHARS);
        assert!(!valid_background(&format!("{JPEG_DATA_PREFIX}{oversized}")));
    }
}
