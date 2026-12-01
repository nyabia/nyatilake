use crate::{
    models::Attachment,
    ui::{i18n, image_crop_source::stored_image_id, shared::bytes_label},
};
use dioxus::{html::FileData, prelude::*};
use lucide_dioxus::*;
use std::{collections::HashSet, rc::Rc};

pub(super) const MAX_ATTACHMENTS: usize = 4;
pub(super) const MEDIA_ACCEPT: &str = ".png,.apng,.jpeg,.jpg,.webp,.gif,.mp4,.mov,.mkv,.webm,.ogg,.oga,.opus,.mp3,image/png,image/apng,image/jpeg,image/webp,image/gif,video/mp4,video/quicktime,video/webm,video/x-matroska,audio/ogg,audio/opus,audio/mpeg";

#[derive(Clone, Copy, PartialEq)]
pub(super) enum PreviewKind {
    Image,
    Video,
    Audio,
}

impl PreviewKind {
    fn for_file(file: &FileData) -> Option<Self> {
        Self::for_media(file.content_type().as_deref().unwrap_or(""), &file.name())
    }

    fn for_media(mime: &str, name: &str) -> Option<Self> {
        match mime {
            "image/png" | "image/apng" | "image/jpeg" | "image/webp" | "image/gif" => {
                Some(Self::Image)
            }
            "video/mp4" | "video/quicktime" | "video/x-matroska" | "video/matroska"
            | "video/webm" => Some(Self::Video),
            "audio/ogg" | "audio/opus" | "audio/mpeg" | "audio/mp3" => Some(Self::Audio),
            "" | "application/octet-stream" | "application/ogg" | "application/x-matroska" => {
                match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
                    "png" | "apng" | "jpg" | "jpeg" | "webp" | "gif" => Some(Self::Image),
                    "mp4" | "mov" | "mkv" | "webm" => Some(Self::Video),
                    "ogg" | "oga" | "opus" | "mp3" => Some(Self::Audio),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

#[derive(Clone, PartialEq)]
pub(super) enum PendingSource {
    /// A file picked in this composer. Its bytes are still local until the
    /// first successful upload; `uploaded` then avoids uploading it again.
    Local {
        file: FileData,
        uploaded: Option<Attachment>,
    },
    /// An attachment already stored by the server (redraft seed). It has no
    /// local bytes and must never be uploaded again.
    Stored(Attachment),
}

#[derive(PartialEq)]
pub(super) struct PreviewUrl(pub(super) String);

impl PreviewUrl {
    fn for_file(_file: &FileData) -> Option<Rc<Self>> {
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        {
            let file = _file.inner().downcast_ref::<web_sys::File>()?;
            let url = web_sys::Url::create_object_url_with_blob(file).ok()?;
            Some(Rc::new(Self(url)))
        }
        #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
        None
    }

    /// Server URLs are stable, so only blob URLs created here are revoked.
    fn for_attachment(attachment: &Attachment) -> Option<Rc<Self>> {
        let url = attachment
            .preview_url
            .as_ref()
            .filter(|url| !url.is_empty())
            .unwrap_or(&attachment.url);
        (!url.is_empty()).then(|| Rc::new(Self(url.clone())))
    }
}

impl Drop for PreviewUrl {
    fn drop(&mut self) {
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        if self.0.starts_with("blob:") {
            let _ = web_sys::Url::revoke_object_url(&self.0);
        }
    }
}

#[component]
pub(super) fn FilePreview(
    kind: PreviewKind,
    url: String,
    name: String,
    #[props(default)] compact: bool,
) -> Element {
    let mut failed = use_signal(|| false);
    if failed() {
        if compact {
            return rsx! { File {} };
        }
        return rsx! { small { class: "pending-preview", role: "status", "이 브라우저에서 미리보기를 표시할 수 없어요." } };
    }
    match kind {
        PreviewKind::Image => {
            rsx! { img { class: "pending-preview", src: url, alt: name, onerror: move |_| failed.set(true) } }
        }
        PreviewKind::Video => {
            rsx! { video { class: "pending-preview", src: url, controls: !compact, playsinline: true, preload: "metadata", aria_label: "동영상 미리보기 · {name}", onerror: move |_| failed.set(true) } }
        }
        PreviewKind::Audio if compact => rsx! { AudioLines {} },
        PreviewKind::Audio => {
            rsx! { audio { class: "pending-preview", src: url, controls: true, preload: "metadata", aria_label: "오디오 미리듣기 · {name}", onerror: move |_| failed.set(true) } }
        }
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct PendingFile {
    pub(super) key: uuid::Uuid,
    pub(super) source: PendingSource,
    pub(super) kind: PreviewKind,
    pub(super) preview: Option<Rc<PreviewUrl>>,
    pub(super) sensitive: bool,
    /// Per-image opt-in for the larger viewer rendition. Only meaningful for
    /// files picked locally: stored attachments keep their stored rendition.
    pub(super) high_quality: bool,
    pub(super) alt: String,
}

pub(super) struct AttachmentGallery {
    pub(super) images: Vec<(Rc<PreviewUrl>, String)>,
    pub(super) index: usize,
    pub(super) opener: Rc<MountedData>,
}

impl AttachmentGallery {
    pub(super) fn open(
        files: &[PendingFile],
        index: usize,
        revealed: Option<&HashSet<uuid::Uuid>>,
        opener: Rc<MountedData>,
    ) -> Option<Self> {
        let mut start = None;
        let mut images = Vec::new();
        for (at, file) in files.iter().enumerate() {
            if file.sensitive && revealed.is_some_and(|revealed| !revealed.contains(&file.key)) {
                continue;
            }
            let Some(source) = file.viewer_url() else {
                continue;
            };
            if at == index {
                start = Some(images.len());
            }

            let alt = if file.alt.trim().is_empty() { file.name() } else { file.alt.clone() };
            images.push((source, alt));
        }
        Some(Self { images, index: start?, opener })
    }
}

impl PendingFile {
    fn local(file: FileData) -> Option<Self> {
        Some(Self {
            key: uuid::Uuid::new_v4(),
            kind: PreviewKind::for_file(&file)?,
            preview: PreviewUrl::for_file(&file),
            source: PendingSource::Local {
                file,
                uploaded: None,
            },
            sensitive: false,
            high_quality: false,
            alt: String::new(),
        })
    }

    /// Rebuilds an existing server attachment so the composer can keep it
    /// without uploading it again. Unavailable imports stay visible but are
    /// excluded from the submitted attachment list.
    pub(super) fn stored(attachment: Attachment) -> Self {
        let kind = PreviewKind::for_media(&attachment.mime_type, &attachment.url)
            .unwrap_or(PreviewKind::Image);
        let preview = (!attachment.unavailable)
            .then(|| PreviewUrl::for_attachment(&attachment))
            .flatten();
        Self {
            key: uuid::Uuid::new_v4(),
            kind,
            preview,
            sensitive: attachment.sensitive,
            high_quality: false,
            alt: attachment.alt.clone(),
            source: PendingSource::Stored(attachment),
        }
    }

    pub(super) fn name(&self) -> String {
        match &self.source {
            PendingSource::Local { file, .. } => file.name(),
            PendingSource::Stored(attachment) => stored_name(attachment),
        }
    }

    fn can_view_image(&self) -> bool {
        self.kind == PreviewKind::Image && match &self.source {
            PendingSource::Local { .. } => self.preview.is_some(),
            PendingSource::Stored(attachment) => {
                !attachment.unavailable && !attachment.url.is_empty()
                    && PreviewKind::for_media(&attachment.mime_type, &attachment.url) == Some(PreviewKind::Image)
            }
        }
    }

    fn viewer_url(&self) -> Option<Rc<PreviewUrl>> {
        if !self.can_view_image() {
            return None;
        }
        match &self.source {
            PendingSource::Local { .. } => self.preview.clone(),
            PendingSource::Stored(attachment) => Some(Rc::new(PreviewUrl(attachment.url.clone()))),
        }
    }

    /// Human-readable size. Stored attachments may not know their size, in
    /// which case nothing is shown instead of a fake "0 B".
    pub(super) fn size_label(&self) -> Option<String> {
        let size = match &self.source {
            PendingSource::Local { file, .. } => Some(file.size()),
            PendingSource::Stored(attachment) => {
                attachment.size_bytes.map(|size| size.max(0) as u64)
            }
        }?;
        Some(bytes_label(size as i64))
    }

    pub(super) fn local_file(&self) -> Option<&FileData> {
        match &self.source {
            PendingSource::Local { file, .. } => Some(file),
            PendingSource::Stored(_) => None,
        }
    }

    pub(super) fn stored_attachment(&self) -> Option<&Attachment> {
        match &self.source {
            PendingSource::Stored(attachment) => Some(attachment),
            PendingSource::Local { .. } => None,
        }
    }

    pub(super) fn unavailable(&self) -> bool {
        self.stored_attachment().is_some_and(|file| file.unavailable)
    }

    pub(super) fn supports_high_quality(&self) -> bool {
        self.kind == PreviewKind::Image && self.local_file().is_some()
    }

    pub(super) fn set_high_quality(&mut self, value: bool) {
        if let PendingSource::Local { uploaded, .. } = &mut self.source {
            self.high_quality = value;
            // A quality change must re-upload the local bytes.
            *uploaded = None;
        }
    }

    pub(super) fn set_uploaded(&mut self, attachment: Attachment) {
        if let PendingSource::Local { uploaded, .. } = &mut self.source {
            *uploaded = Some(attachment);
        }
    }

    pub(super) fn can_crop(&self, allow_stored: bool) -> bool {
        if self.kind != PreviewKind::Image {
            return false;
        }
        match &self.source {
            PendingSource::Local { .. } => true,
            PendingSource::Stored(file) => allow_stored && !file.unavailable
                && stored_image_id(&file.url) == Some(file.id.as_str())
                && PreviewKind::for_media(&file.mime_type, &file.url) == Some(PreviewKind::Image),
        }
    }

    pub(super) fn replace_with_crop(&mut self, file: FileData) {
        self.preview = PreviewUrl::for_file(&file);
        self.source = PendingSource::Local { file, uploaded: None };
    }

    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    pub(super) fn browser_png(file: web_sys::File) -> Option<Self> {
        let reader = web_sys::FileReader::new().ok()?;
        let preview = web_sys::Url::create_object_url_with_blob(&file)
            .ok()
            .map(|url| Rc::new(PreviewUrl(url)));
        Some(Self {
            key: uuid::Uuid::new_v4(),
            source: PendingSource::Local {
                file: FileData::new(dioxus::web::WebFileData::new(file, reader)),
                uploaded: None,
            },
            kind: PreviewKind::Image,
            preview,
            sensitive: false,
            high_quality: false,
            alt: String::new(),
        })
    }
}

fn stored_name(attachment: &Attachment) -> String {
    if attachment.alt.is_empty() {
        format!("첨부 {}", attachment.id)
    } else {
        attachment.alt.clone()
    }
}

#[component]
pub(super) fn DraftMedia(
    selected: PendingFile,
    #[props(default)] compact: bool,
    on_view: EventHandler<Rc<MountedData>>,
) -> Element {
    let mut trigger = use_signal(|| None::<Rc<MountedData>>);
    let Some(url) = selected.preview.as_ref() else {
        return if compact {
            rsx! { span { aria_hidden: "true", File {} } }
        } else {
            rsx! { span { "{selected.name()}" } }
        };
    };
    if selected.can_view_image() {
        let label = i18n::composer_image_preview(&selected.name());
        rsx! {
            button { class: "composer-image-trigger", r#type: "button", aria_haspopup: "dialog",
                aria_label: label.clone(), title: label,
                onmounted: move |event| trigger.set(Some(event.data())),
                onclick: move |_| {
                    if let Some(opener) = trigger.peek().clone() { on_view.call(opener); }
                },
                FilePreview { key: "{url.0}", kind: selected.kind, url: url.0.clone(), name: String::new(), compact }
            }
        }
    } else if compact {
        rsx! { span { aria_hidden: "true",
            FilePreview { key: "{url.0}", kind: selected.kind, url: url.0.clone(), name: String::new(), compact }
        } }
    } else {
        rsx! {
            FilePreview { key: "{url.0}", kind: selected.kind, url: url.0.clone(), name: selected.name() }
        }
    }
}

#[component]
pub(super) fn DraftAttachment(
    selected: PendingFile,
    revealed: bool,
    on_toggle: EventHandler<()>,
    on_view: EventHandler<Rc<MountedData>>,
) -> Element {
    rsx! {
        div { class: "note-attachment",
            if selected.sensitive && !revealed {
                crate::ui::shared::ConcealedAttachment { sensitive: true,
                    blurhash: selected.stored_attachment().and_then(|file| file.blurhash.clone()), on_reveal: on_toggle }
            } else {
                if selected.sensitive {
                    button { r#type: "button", class: "text-button", aria_expanded: true,
                        onclick: move |_| on_toggle.call(()), {i18n::Message::AttachmentHide.text()} }
                }
                DraftMedia { selected, on_view }
            }
        }
    }
}

pub(super) fn add_files(
    selected: Vec<FileData>,
    mut files: Signal<Vec<PendingFile>>,
    mut error: Signal<Option<String>>,
    invalidate: Callback<()>,
    max_upload_bytes: u64,
) {
    error.set(None);
    let remaining = MAX_ATTACHMENTS.saturating_sub(files.peek().len());
    if selected.len() > remaining {
        error.set(Some("파일은 한 글에 4개까지 첨부할 수 있어요.".into()));
        return;
    }
    for file in selected {
        if file.size() > max_upload_bytes {
            error.set(Some(format!(
                "파일당 {}까지 첨부할 수 있어요.",
                bytes_label(max_upload_bytes as i64)
            )));
            continue;
        }
        let Some(pending) = PendingFile::local(file) else {
            error.set(Some(
                "PNG·JPEG·WebP·GIF, MP4·MOV·MKV·WebM, Ogg·Opus·MP3 파일을 선택해 주세요.".into(),
            ));
            continue;
        };
        files.write().push(pending);
    }
    invalidate.call(());
}
