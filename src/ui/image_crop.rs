use super::i18n::Message;
use dioxus::{html::FileData, prelude::*};

#[cfg(all(feature = "web", target_arch = "wasm32"))]
mod browser;
#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub(super) use browser::background_data_url;
#[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
mod format;
#[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
mod geometry;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum CropTarget {
    Avatar,
    Banner,
    Attachment,
}

impl CropTarget {
    fn title(self) -> Message {
        match self {
            Self::Avatar => Message::CropAvatar,
            Self::Banner => Message::CropBanner,
            Self::Attachment => Message::CropAttachment,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Avatar => "avatar",
            Self::Banner => "banner",
            Self::Attachment => "attachment",
        }
    }
}

/// One modal per pending file. Callers key it by the pending selection and account.
#[component]
pub(crate) fn CropEditor(
    file: FileData,
    target: CropTarget,
    max_bytes: u64,
    on_apply: EventHandler<FileData>,
    on_cancel: EventHandler<()>,
) -> Element {
    let mut finished = use_signal(|| false);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let mut dialog = use_signal(|| None::<web_sys::HtmlDialogElement>);

    let finish = use_callback(move |result: Option<FileData>| {
        if *finished.peek() {
            return;
        }
        finished.set(true);
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        if let Some(dialog) = dialog.peek().as_ref() {
            dialog.close();
        }
        match result {
            Some(file) => on_apply.call(file),
            None => on_cancel.call(()),
        }
    });

    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let content = rsx! { browser::EditorBody { file, target, max_bytes, on_finish: finish } };
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    let content = rsx! {
        p { role: "status", {Message::CropUnavailable.text()} }
        CropActions { file, max_bytes, animated: false, on_finish: finish }
    };
    let title = target.title().text();

    rsx! {
        dialog {
            class: "crop-dialog",
            "data-crop-target": target.name(),
            aria_label: title.clone(),
            onmounted: move |_event: MountedEvent| {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                {
                    use web_sys::wasm_bindgen::JsCast;
                    if let Some(element) = _event.data().downcast::<web_sys::Element>()
                        .and_then(|element| element.dyn_ref::<web_sys::HtmlDialogElement>()) {
                        dialog.set(Some(element.clone()));
                        let _ = element.show_modal();
                    }
                }
            },
            oncancel: move |event: Event<CancelData>| {
                event.prevent_default();
                event.stop_propagation();
                finish.call(None);
            },
            onclick: move |event| event.stop_propagation(),
            onkeydown: move |event| event.stop_propagation(),
            div { class: "crop-dialog-inner",
                h2 { "{title}" }
                {content}
            }
        }
    }
}

#[component]
fn CropActions(
    file: FileData,
    max_bytes: u64,
    animated: bool,
    on_finish: EventHandler<Option<FileData>>,
    apply: Option<Element>,
) -> Element {
    let original_fits = file.size() <= max_bytes;
    let original_label = if animated {
        Message::CropAnimatedOriginal
    } else {
        Message::CropOriginal
    };
    rsx! {
        if !original_fits {
            p { class: "crop-note", {Message::CropOriginalTooLarge.text()} }
        }
        div { class: "crop-actions",
            button {
                r#type: "button", "data-crop-action": "cancel", autofocus: true,
                onclick: move |_| on_finish.call(None), {Message::CropCancel.text()}
            }
            button {
                r#type: "button", "data-crop-action": "original", disabled: !original_fits,
                onclick: move |_| on_finish.call(Some(file.clone())), {original_label.text()}
            }
            {apply}
        }
    }
}
