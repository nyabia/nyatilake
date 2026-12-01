use super::{ConcealedAttachment, ImageViewer, Message};
use crate::models::Attachment;
use dioxus::prelude::*;
use lucide_dioxus::Eye;
use std::rc::Rc;

struct Selection {
    id: String,
    opener: Option<Rc<MountedData>>,
}

fn viewable_image(attachment: &Attachment, toggled: bool) -> bool {
    (attachment.sensitive == toggled)
        && !attachment.unavailable
        && !attachment.url.is_empty()
        && attachment.mime_type.starts_with("image/")
}

#[component]
pub(in crate::ui) fn NoteAttachments(attachments: Vec<Attachment>) -> Element {
    let mut toggled = use_signal(Vec::<String>::new);
    let mut selection = use_signal(|| None::<Selection>);
    let changed = toggled.read();
    let current = selection.read();
    let gallery = current.as_ref().and_then(|current| {
        let images: Vec<_> = attachments.iter()
            .filter(|attachment| viewable_image(attachment, changed.contains(&attachment.id)))
            .collect();
        let index = images.iter().position(|attachment| attachment.id == current.id)?;
        Some((images, index))
    });
    rsx! {
        div { class: "note-attachments", "data-count": attachments.len(),
            for attachment in &attachments {
                {let id = attachment.id.clone();
                let open_id = id.clone();
                let visible = attachment.sensitive == changed.contains(&id);
                rsx! { NoteAttachment { key: "{id}", attachment: attachment.clone(), visible,
                    on_toggle: move |_| {
                        let mut ids = toggled.write();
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
                rsx! { ImageViewer { url: images[index].url.clone(), alt: images[index].alt.clone(), index, total: images.len(),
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
    visible: bool,
    on_toggle: EventHandler<()>,
    on_open: EventHandler<Option<Rc<MountedData>>>,
) -> Element {
    let mut trigger = use_signal(|| None::<Rc<MountedData>>);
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
            if !visible {
                ConcealedAttachment { sensitive: attachment.sensitive,
                    blurhash: attachment.blurhash.clone(), on_reveal: on_toggle }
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
                    button { r#type: "button", class: "attachment-conceal", title: Message::AttachmentHide.text(),
                        aria_label: Message::AttachmentHide.text(), aria_expanded: true,
                        onclick: move |event| { event.stop_propagation(); on_toggle.call(()); }, Eye {}
                    }
                } else {
                    if attachment.sensitive {
                        button { r#type: "button", class: "text-button", aria_expanded: true,
                            onclick: move |_| on_toggle.call(()), {Message::AttachmentHide.text()} }
                    }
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


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gallery_excludes_hidden_missing_and_non_image_attachments() {
        let mut attachment = Attachment {
            id: "one".into(),
            url: "/media/one".into(),
            preview_url: None,
            blurhash: None,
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
        assert!(!viewable_image(&attachment, true));
        attachment.unavailable = true;
        assert!(!viewable_image(&attachment, false));
        attachment.unavailable = false;
        attachment.mime_type = "video/mp4".into();
        assert!(!viewable_image(&attachment, false));
        attachment.mime_type = "image/webp".into();
        attachment.url.clear();
        assert!(!viewable_image(&attachment, false));
    }
}
