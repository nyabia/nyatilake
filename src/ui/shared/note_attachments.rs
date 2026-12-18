use super::{focus_image_opener, ConcealedAttachment, ImageViewer, Message};
use crate::models::note::Attachment;
use dioxus::prelude::*;
use std::rc::Rc;

struct Selection {
    id: String,
    opener: Option<Rc<MountedData>>,
}

fn available_image(attachment: &Attachment) -> bool {
    !attachment.unavailable
        && !attachment.url.is_empty()
        && attachment.mime_type.starts_with("image/")
}

pub(in crate::ui) fn attachment_ratio(attachment: &Attachment) -> Option<String> {
    let (width, height) = attachment.width.zip(attachment.height)?;
    (width > 0 && height > 0).then(|| format!("--attachment-ratio:{width} / {height}"))
}

fn viewable_image(attachment: &Attachment, toggled: bool) -> bool {
    attachment.sensitive == toggled && available_image(attachment)
}

#[component]
pub(in crate::ui) fn NoteAttachments(attachments: Vec<Attachment>) -> Element {
    let mut toggled = use_signal(Vec::<String>::new);
    let mut selection = use_signal(|| None::<Selection>);
    let changed = toggled.read();
    let current = selection.read();
    let gallery = current.as_ref().and_then(|current| {
        let images: Vec<_> = attachments
            .iter()
            .filter(|attachment| viewable_image(attachment, changed.contains(&attachment.id)))
            .collect();
        let index = images
            .iter()
            .position(|attachment| attachment.id == current.id)?;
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
                rsx! { ImageViewer { url: images[index].url.clone(), preview_url: images[index].preview_url.clone(), download_url: images[index].download_url.clone(), alt: images[index].alt.clone(), index, total: images.len(),
                    on_step: move |step| {
                        let target = if step < 0 { &previous } else { &next };
                        if let Some(id) = target {
                            if let Some(viewer) = selection.write().as_mut() { viewer.id.clone_from(id); }
                        }
                    },
                    on_close: move |_| {
                        let opener = selection.write().take().and_then(|viewer| viewer.opener);
                        if let Some(button) = opener {
                            focus_image_opener(button);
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
    if available_image(&attachment) {
        return rsx! { NoteImageAttachment { attachment, visible, on_toggle, on_open } };
    }

    let ratio = attachment_ratio(&attachment);
    rsx! {
        div { class: "note-attachment", style: ratio,
            if !visible {
                ConcealedAttachment { sensitive: attachment.sensitive, image: attachment.mime_type.starts_with("image/"),
                    blurhash: attachment.blurhash, on_toggle }
            } else if attachment.unavailable || attachment.url.is_empty() {
                span { if attachment.alt.is_empty() { "첨부를 볼 수 없습니다." } else { "{attachment.alt} · 첨부를 볼 수 없습니다." } }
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
                if let Some(download_url) = &attachment.download_url {
                    DownloadLink { href: download_url.clone(), direct: download_url == &attachment.url, class: "text-button",
                        if attachment.alt.is_empty() { "첨부 다운로드" } else { "{attachment.alt} 다운로드" }
                    }
                }
            }
        }
    }
}

#[component]
pub(super) fn DownloadLink(
    href: String,
    direct: bool,
    #[props(default)] class: Option<String>,
    children: Element,
) -> Element {
    let mut pending = use_signal(|| false);
    let mut failed = use_signal(|| false);
    rsx! {
        a { href: "{href}", download: "", rel: "noopener noreferrer", class,
            aria_busy: pending(),
            onclick: move |event| {
                if !direct || !event.modifiers().is_empty() {
                    return;
                }
                event.prevent_default();
                if *pending.peek() {
                    return;
                }
                pending.set(true);
                failed.set(false);
                let href = href.clone();
                spawn(async move {
                    failed.set(download_object(&href).await.is_none());
                    pending.set(false);
                });
            },
            {children}
        }
        if failed() { span { role: "alert", {Message::AttachmentDownloadFailed.text()} } }
    }
}

// Browsers ignore the download attribute on cross-origin responses, including redirects.
async fn download_object(_href: &str) -> Option<()> {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        use crate::{models::note::download_name, ui::preview_url::PreviewUrl};
        use web_sys::{js_sys::futures::JsFuture, wasm_bindgen::JsCast, Blob, HtmlAnchorElement};

        let response = super::fetch_media(_href).await?;
        let url = response.url();
        let file = url.rsplit('/').next()?;
        let id = file.split('.').next()?;
        let blob = JsFuture::from(response.blob().ok()?)
            .await
            .ok()?
            .dyn_into::<Blob>()
            .ok()?;

        let link = web_sys::window()?
            .document()?
            .create_element("a")
            .ok()?
            .dyn_into::<HtmlAnchorElement>()
            .ok()?;
        let object = PreviewUrl(web_sys::Url::create_object_url_with_blob(&blob).ok()?);
        link.set_href(&object.0);
        link.set_download(&download_name(id, &blob.type_()));
        link.click();

        // Keep the object alive until the browser has started the download.
        dioxus::core::spawn_forever(async move {
            gloo_timers::future::TimeoutFuture::new(1000).await;
            drop(object);
        });
        Some(())
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    None
}

#[component]
fn NoteImageAttachment(
    attachment: Attachment,
    visible: bool,
    on_toggle: EventHandler<()>,
    on_open: EventHandler<Option<Rc<MountedData>>>,
) -> Element {
    let mut trigger = use_signal(|| None::<Rc<MountedData>>);
    // Try a replacement thumbnail at its new address; don't automatically
    // fetch the viewer rendition when a thumbnail fails.
    let mut broken = use_signal(|| None::<String>);
    let preview = attachment
        .preview_url
        .as_deref()
        .filter(|url| !url.is_empty() && *url != attachment.url);
    let source = preview.unwrap_or(&attachment.url).to_owned();
    let fallback = if preview.is_some() {
        "미리보기를 불러올 수 없어요 · 이미지 열기"
    } else {
        "이미지를 불러올 수 없어요 · 이미지 열기"
    };
    let mark_broken = {
        let source = source.clone();
        use_callback(move |()| broken.set(Some(source.clone())))
    };
    let id = format!(
        "note-attachment-image-{}",
        dioxus::core::current_scope_id().0
    );

    let ratio = attachment_ratio(&attachment);
    rsx! {
        div { class: "note-attachment", style: ratio,
            div { id: &id,
                if visible {
                    button { r#type: "button", class: "attachment-link", aria_label: if attachment.alt.is_empty() { "첨부 그림 크게 보기" } else { "첨부 그림 크게 보기 · {attachment.alt}" },
                        aria_haspopup: "dialog",
                        onmounted: move |event| trigger.set(Some(event.data())),
                        onclick: move |_| on_open.call(trigger.peek().clone()),
                        if broken.read().as_deref() == Some(source.as_str()) {
                            span { class: "attachment-open-fallback", "{fallback}" }
                        } else {
                            img { src: "{source}", alt: "{attachment.alt}",
                                width: attachment.width, height: attachment.height, loading: "lazy", decoding: "async", referrerpolicy: "no-referrer",
                                onmounted: move |event| {
                                    if let Some(src) = super::failed_image_src(event) { broken.set(Some(src)); }
                                },
                                onerror: move |_| mark_broken.call(())
                            }
                        }
                    }
                }
            }
            ConcealedAttachment {
                sensitive: attachment.sensitive, image: true, revealed: visible,
                alt: attachment.alt, controls: id.clone(), blurhash: attachment.blurhash, on_toggle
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
            download_url: Some("/media/one/download".into()),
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
