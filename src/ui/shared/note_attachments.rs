use crate::models::Attachment;
use dioxus::prelude::*;
use lucide_dioxus::{ArrowLeft, ArrowRight, X};
use std::rc::Rc;

struct Selection {
    id: String,
    opener: Option<Rc<MountedData>>,
}

fn viewable_image(attachment: &Attachment, revealed: bool) -> bool {
    (!attachment.sensitive || revealed)
        && !attachment.unavailable
        && !attachment.url.is_empty()
        && attachment.mime_type.starts_with("image/")
}

#[component]
pub(in crate::ui) fn NoteAttachments(attachments: Vec<Attachment>) -> Element {
    let mut revealed = use_signal(Vec::<String>::new);
    let mut selection = use_signal(|| None::<Selection>);
    let revealed_now = revealed.read();
    let current = selection.read();
    let gallery = current.as_ref().and_then(|current| {
        let images: Vec<_> = attachments.iter()
            .filter(|attachment| viewable_image(attachment, revealed_now.contains(&attachment.id)))
            .collect();
        let index = images.iter().position(|attachment| attachment.id == current.id)?;
        Some((images, index))
    });
    rsx! {
        div { class: "note-attachments", "data-count": attachments.len(),
            for attachment in &attachments {
                {let id = attachment.id.clone();
                let open_id = id.clone();
                let showing = revealed_now.contains(&id);
                rsx! { NoteAttachment { key: "{id}", attachment: attachment.clone(), revealed: showing,
                    on_reveal: move |_| {
                        let mut ids = revealed.write();
                        if let Some(index) = ids.iter().position(|value| value == &id) {
                            ids.remove(index);
                        } else {
                            ids.push(id.clone());
                        }
                    },
                    on_open: move |opener| selection.set(Some(Selection { id: open_id.clone(), opener }))
                } }}
            }
            if let Some((images, index)) = gallery {
                {let previous = index.checked_sub(1).map(|at| images[at].id.clone());
                let next = images.get(index + 1).map(|attachment| attachment.id.clone());
                rsx! { AttachmentViewer { attachment: images[index].clone(), index, total: images.len(),
                    on_step: move |step| {
                        let target = if step < 0 { &previous } else { &next };
                        if let Some(id) = target {
                            if let Some(viewer) = selection.write().as_mut() { viewer.id.clone_from(id); }
                        }
                    },
                    on_close: move |_| {
                        let opener = selection.write().take().and_then(|viewer| viewer.opener);
                        if let Some(button) = opener {
                            spawn(async move {
                                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                                gloo_timers::future::TimeoutFuture::new(0).await;
                                let _ = button.set_focus(true).await;
                            });
                        }
                    }
                } }}
            }
        }
    }
}

#[component]
fn NoteAttachment(
    attachment: Attachment,
    revealed: bool,
    on_reveal: EventHandler<()>,
    on_open: EventHandler<Option<Rc<MountedData>>>,
) -> Element {
    let mut trigger = use_signal(|| None::<Rc<MountedData>>);
    let visible = !attachment.sensitive || revealed;
    // Try a replacement thumbnail at its new address; don't automatically
    // fetch the viewer rendition when a thumbnail fails.
    let mut broken = use_signal(|| None::<String>);
    let preview = attachment.preview_url.as_deref().filter(|url| !url.is_empty() && *url != attachment.url);
    let source = preview.unwrap_or(&attachment.url).to_owned();
    let fallback = if preview.is_some() { "미리보기를 불러올 수 없어요 · 이미지 열기" } else { "이미지를 불러올 수 없어요 · 이미지 열기" };
    let mark_broken = {
        let source = source.clone();
        use_callback(move |()| broken.set(Some(source.clone())))
    };
    rsx! {
        div { class: "note-attachment",
            if attachment.sensitive {
                button { r#type: "button", class: "text-button", aria_expanded: revealed, onclick: move |_| on_reveal.call(()),
                    if revealed { "민감한 첨부 숨기기" } else { "민감한 첨부 보기" }
                }
            }
            if visible {
                if attachment.unavailable || attachment.url.is_empty() {
                    span { if attachment.alt.is_empty() { "첨부를 볼 수 없습니다." } else { "{attachment.alt} · 첨부를 볼 수 없습니다." } }
                } else if attachment.mime_type.starts_with("image/") {
                    button { r#type: "button", class: "attachment-link", aria_label: if attachment.alt.is_empty() { "첨부 그림 크게 보기" } else { "첨부 그림 크게 보기 · {attachment.alt}" },
                        aria_haspopup: "dialog",
                        onmounted: move |event| trigger.set(Some(event.data())),
                        onclick: move |_| on_open.call(trigger.peek().clone()),
                        if broken.read().as_deref() == Some(source.as_str()) {
                            span { class: "attachment-open-fallback", "{fallback}" }
                        } else {
                            img { src: "{source}", alt: "{attachment.alt}",
                                width: attachment.width, height: attachment.height, loading: "lazy", decoding: "async", referrerpolicy: "no-referrer",
                                onmounted: move |_event| {
                                    #[cfg(all(feature = "web", target_arch = "wasm32"))]
                                    {
                                        use web_sys::wasm_bindgen::JsCast;
                                        if _event.data().downcast::<web_sys::Element>()
                                            .and_then(|e| e.dyn_ref::<web_sys::HtmlImageElement>())
                                            .is_some_and(|img| img.complete() && img.natural_width() == 0) {
                                            mark_broken.call(());
                                        }
                                    }
                                },
                                onerror: move |_| mark_broken.call(())
                            }
                        }
                    }
                } else {
                    if attachment.mime_type.starts_with("video/") {
                        video { src: "{attachment.url}", controls: true, preload: "none", playsinline: true, aria_label: "첨부 동영상" }
                    } else if attachment.mime_type.starts_with("audio/") {
                        audio { src: "{attachment.url}", controls: true, preload: "none", aria_label: "첨부 오디오" }
                    }
                    a { href: "{attachment.url}", download: "", rel: "noopener noreferrer", class: "text-button", if attachment.alt.is_empty() { "첨부 다운로드" } else { "{attachment.alt} 다운로드" } }
                }
            }
        }
    }
}

#[component]
fn AttachmentViewer(
    attachment: Attachment,
    index: usize,
    total: usize,
    on_step: EventHandler<isize>,
    on_close: EventHandler<()>,
) -> Element {
    let title = if attachment.alt.is_empty() { "첨부 그림".to_owned() } else { attachment.alt.clone() };
    let has_previous = index > 0;
    let has_next = index + 1 < total;
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let mut native = use_signal(|| None::<web_sys::HtmlDialogElement>);
    let close = use_callback(move |()| {
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        if let Some(dialog) = native.peek().as_ref() {
            dialog.close();
        }
        on_close.call(());
    });
    rsx! {
        dialog { class: "attachment-viewer-backdrop", aria_label: title,
            onmounted: move |_event| {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                {
                    use web_sys::wasm_bindgen::JsCast;
                    if let Some(dialog) = _event.data().downcast::<web_sys::Element>()
                        .and_then(|element| element.dyn_ref::<web_sys::HtmlDialogElement>())
                    {
                        let _ = dialog.show_modal();
                        native.set(Some(dialog.clone()));
                    }
                }
            },
            oncancel: move |event: Event<CancelData>| {
                event.prevent_default();
                close.call(());
            },
            onkeydown: move |event: KeyboardEvent| {
                if total < 2 || !event.modifiers().is_empty() { return; }
                let step = match event.key() {
                    Key::ArrowLeft => -1,
                    Key::ArrowRight => 1,
                    _ => return,
                };
                event.prevent_default();
                event.stop_propagation();
                on_step.call(step);
            },
            onclick: move |event| {
                event.stop_propagation();
                close.call(());
            },
            div { class: "attachment-viewer",
                onclick: move |event| event.stop_propagation(),
                ViewerImage { key: "{attachment.id}:{attachment.url}", url: attachment.url.clone(), alt: attachment.alt }
                div { class: "attachment-viewer-actions",
                    div { class: "attachment-viewer-navigation", role: "group", aria_label: "첨부 이미지 탐색",
                        if total > 1 {
                            button { class: "icon-button", r#type: "button", title: "이전 이미지", aria_label: "이전 이미지",
                                aria_keyshortcuts: "ArrowLeft", aria_disabled: !has_previous, onclick: move |_| on_step.call(-1), ArrowLeft {} }
                        }
                        span { class: "attachment-viewer-position", role: "status", aria_atomic: "true", "이미지 {index + 1} / {total}" }
                        if total > 1 {
                            button { class: "icon-button", r#type: "button", title: "다음 이미지", aria_label: "다음 이미지",
                                aria_keyshortcuts: "ArrowRight", aria_disabled: !has_next, onclick: move |_| on_step.call(1), ArrowRight {} }
                        }
                    }
                    a { class: "button", href: "{attachment.url}", target: "_blank", rel: "noopener noreferrer", "새 탭에서 열기" }
                    button { class: "button button-primary", r#type: "button", autofocus: true, onclick: move |_| close.call(()), X {} "닫기" }
                }
            }
        }
    }
}

#[component]
fn ViewerImage(url: String, alt: String) -> Element {
    let mut failed = use_signal(|| false);
    rsx! {
        figure { class: "attachment-viewer-figure",
            if failed() {
                p { class: "attachment-viewer-caption", role: "status", "원본 그림을 불러오지 못했어요." }
            } else {
                img { class: "attachment-viewer-image", src: "{url}", alt: "{alt}", decoding: "async", referrerpolicy: "no-referrer",
                    onerror: move |_| failed.set(true) }
            }
            if !alt.is_empty() { figcaption { class: "attachment-viewer-caption", "{alt}" } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gallery_excludes_hidden_missing_and_non_image_attachments() {
        let mut attachment = Attachment {
            id: "one".into(),
            url: "/media/one".into(),
            preview_url: None,
            mime_type: "image/webp".into(),
            width: None,
            height: None,
            size_bytes: None,
            unavailable: false,
            sensitive: true,
            alt: String::new(),
        };
        assert!(!viewable_image(&attachment, false));
        assert!(viewable_image(&attachment, true));
        attachment.sensitive = false;
        assert!(viewable_image(&attachment, false));
        attachment.unavailable = true;
        assert!(!viewable_image(&attachment, true));
        attachment.unavailable = false;
        attachment.mime_type = "video/mp4".into();
        assert!(!viewable_image(&attachment, true));
        attachment.mime_type = "image/webp".into();
        attachment.url.clear();
        assert!(!viewable_image(&attachment, true));
    }
}
