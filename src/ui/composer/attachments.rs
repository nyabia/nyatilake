use crate::{models::Attachment, ui::shared::bytes_label};
use dioxus::{
    html::{bytes::Bytes, FileData, NativeFileData},
    prelude::*,
};
use lucide_dioxus::*;
use std::{future::Future, path::PathBuf, pin::Pin, rc::Rc};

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
        match file.content_type().as_deref().unwrap_or("") {
            "image/png" | "image/apng" | "image/jpeg" | "image/webp" | "image/gif" => {
                Some(Self::Image)
            }
            "video/mp4" | "video/quicktime" | "video/x-matroska" | "video/matroska"
            | "video/webm" => Some(Self::Video),
            "audio/ogg" | "audio/opus" | "audio/mpeg" | "audio/mp3" => Some(Self::Audio),
            "" | "application/octet-stream" | "application/ogg" | "application/x-matroska" => {
                let name = file.name();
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

    fn data_url(data_url: String) -> Rc<Self> {
        Rc::new(Self(data_url))
    }
}

impl Drop for PreviewUrl {
    fn drop(&mut self) {
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        let _ = web_sys::Url::revoke_object_url(&self.0);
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
    pub(super) file: FileData,
    pub(super) kind: PreviewKind,
    pub(super) preview: Option<Rc<PreviewUrl>>,
    pub(super) sensitive: bool,
    pub(super) alt: String,
    pub(super) uploaded: Option<Attachment>,
}

impl PendingFile {
    fn new(file: FileData) -> Option<Self> {
        Some(Self {
            kind: PreviewKind::for_file(&file)?,
            preview: PreviewUrl::for_file(&file),
            file,
            sensitive: false,
            alt: String::new(),
            uploaded: None,
        })
    }

    pub(super) fn png(name: String, bytes: Vec<u8>, data_url: String) -> Self {
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        {
            if let Some(pending) = Self::browser_png(&name, &bytes) {
                return pending;
            }
        }
        Self {
            file: FileData::new(InMemoryFile {
                name,
                bytes: bytes.into(),
                content_type: "image/png",
            }),
            kind: PreviewKind::Image,
            preview: Some(PreviewUrl::data_url(data_url)),
            sensitive: false,
            alt: String::new(),
            uploaded: None,
        }
    }

    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    fn browser_png(name: &str, bytes: &[u8]) -> Option<Self> {
        use web_sys::wasm_bindgen::JsCast;

        let parts = web_sys::js_sys::Array::new();
        parts.push(&web_sys::js_sys::Uint8Array::from(bytes));
        let options = web_sys::FilePropertyBag::new();
        options.set_type("image/png");
        let file =
            web_sys::File::new_with_u8_array_sequence_and_options(&parts, name, &options).ok()?;
        let preview = file
            .dyn_ref::<web_sys::Blob>()
            .and_then(|blob| web_sys::Url::create_object_url_with_blob(blob).ok())
            .map(|url| Rc::new(PreviewUrl(url)));
        let reader = web_sys::FileReader::new().ok()?;
        Some(Self {
            file: FileData::new(dioxus::web::WebFileData::new(file, reader)),
            kind: PreviewKind::Image,
            preview,
            sensitive: false,
            alt: String::new(),
            uploaded: None,
        })
    }
}

#[derive(Clone)]
struct InMemoryFile {
    name: String,
    bytes: Bytes,
    content_type: &'static str,
}

impl NativeFileData for InMemoryFile {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn size(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn last_modified(&self) -> u64 {
        0
    }

    fn path(&self) -> PathBuf {
        PathBuf::from(&self.name)
    }

    fn content_type(&self) -> Option<String> {
        Some(self.content_type.to_string())
    }

    fn read_bytes(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Bytes, dioxus::core::CapturedError>> + 'static>> {
        let bytes = self.bytes.clone();
        Box::pin(async move { Ok(bytes) })
    }

    fn byte_stream(
        &self,
    ) -> Pin<
        Box<
            dyn futures_util::Stream<Item = Result<Bytes, dioxus::core::CapturedError>>
                + Send
                + 'static,
        >,
    > {
        let bytes = self.bytes.clone();
        Box::pin(futures_util::stream::once(async move { Ok(bytes) }))
    }

    fn read_string(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<String, dioxus::core::CapturedError>> + 'static>> {
        let bytes = self.bytes.clone();
        Box::pin(async move { Ok(String::from_utf8_lossy(&bytes).into_owned()) })
    }

    fn inner(&self) -> &dyn std::any::Any {
        self
    }
}

#[component]
pub(super) fn DraftAttachment(selected: PendingFile) -> Element {
    let mut revealed = use_signal(|| false);
    rsx! {
        div { class: "note-attachment",
            if selected.sensitive {
                button { r#type: "button", class: "text-button", aria_expanded: revealed(),
                    onclick: move |_| revealed.toggle(),
                    if revealed() { "민감한 첨부 숨기기" } else { "민감한 첨부 보기" }
                }
            }
            if !selected.sensitive || revealed() {
                if let Some(url) = &selected.preview {
                    FilePreview {
                        key: "{url.0}", kind: selected.kind, url: url.0.clone(),
                        name: selected.alt.clone(),
                    }
                } else {
                    span { "{selected.file.name()}" }
                }
            }
        }
    }
}

pub(super) fn add_files(
    selected: Vec<FileData>,
    mut files: Signal<Vec<PendingFile>>,
    mut error: Signal<Option<String>>,
    mut request_id: Signal<Option<String>>,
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
        let Some(pending) = PendingFile::new(file) else {
            error.set(Some(
                "PNG·JPEG·WebP·GIF, MP4·MOV·MKV·WebM, Ogg·Opus·MP3 파일을 선택해 주세요.".into(),
            ));
            continue;
        };
        files.write().push(pending);
    }
    request_id.set(None);
}
