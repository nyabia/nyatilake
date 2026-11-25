use super::{shared::*, AppState};
use crate::{api, mfm_view::MfmPreview, models::*};
use dioxus::core::current_scope_id;
mod autocomplete;
use autocomplete::*;
use dioxus::html::FileData;
use dioxus::prelude::*;
use dioxus_primitives::dialog::{DialogContent, DialogDescription, DialogRoot, DialogTitle};
use lucide_dioxus::*;
use std::{collections::BTreeMap, rc::Rc};

const POLL_DURATIONS: [(i64, &str); 4] = [
    (0, "마감 없음"),
    (3600, "1시간"),
    (86400, "하루"),
    (604800, "일주일"),
];

const MEDIA_ACCEPT: &str = ".png,.apng,.jpeg,.jpg,.webp,.gif,.mp4,.mov,.mkv,.webm,.ogg,.oga,.opus,.mp3,image/png,image/apng,image/jpeg,image/webp,image/gif,video/mp4,video/quicktime,video/webm,video/x-matroska,audio/ogg,audio/opus,audio/mpeg";

#[derive(Clone, Copy, PartialEq)]
enum PreviewKind {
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
struct PreviewUrl(String);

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
}

impl Drop for PreviewUrl {
    fn drop(&mut self) {
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        let _ = web_sys::Url::revoke_object_url(&self.0);
    }
}

#[component]
fn FilePreview(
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
struct PendingFile {
    file: FileData,
    kind: PreviewKind,
    preview: Option<Rc<PreviewUrl>>,
    sensitive: bool,
    alt: String,
    uploaded: Option<Attachment>,
}

#[component]
fn DraftAttachment(selected: PendingFile) -> Element {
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

#[component]
fn DraftPoll(poll: PollDraft) -> Element {
    let duration = POLL_DURATIONS
        .iter()
        .find(|(seconds, _)| *seconds > 0 && Some(*seconds) == poll.expires_in_seconds)
        .map(|(_, label)| *label);
    rsx! {
        section { class: "note-poll", aria_label: "투표 미리보기",
            div { class: "poll-heading",
                span { strong { "투표" } if poll.multiple { " · 복수 선택" } }
                span { class: "poll-status",
                    if let Some(label) = duration { "투표 기간 {label}" } else { "마감 없음" }
                }
            }
            ul { class: "draft-poll-choices",
                for (i, choice) in poll.choices.iter().enumerate() {
                    li { key: "{i}", if choice.trim().is_empty() { "선택지 {i + 1}" } else { "{choice}" } }
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
pub struct DraftState {
    text: Signal<String>,
    cw: Signal<String>,
    cw_open: Signal<bool>,
    visibility: Signal<Visibility>,
    allow_quotes: Signal<bool>,
    files: Signal<Vec<PendingFile>>,
    poll: Signal<Option<PollDraft>>,
    request_id: Signal<Option<String>>,
    preview: Signal<bool>,
    owner: Signal<Option<String>>,
}

#[derive(Default)]
pub struct DraftValues {
    text: String,
    cw: String,
    cw_open: bool,
    visibility: Visibility,
    allow_quotes: bool,
    files: Vec<PendingFile>,
    poll: Option<PollDraft>,
    request_id: Option<String>,
    preview: bool,
}

impl DraftValues {
    pub fn has_content(&self) -> bool {
        !self.text.is_empty()
            || !self.cw.is_empty()
            || !self.files.is_empty()
            || self.poll.is_some()
    }
}

impl DraftState {
    pub fn clear(self) {
        self.load(None, Visibility::Public, None);
    }

    pub fn load(
        mut self,
        values: Option<DraftValues>,
        visibility: Visibility,
        owner: Option<String>,
    ) {
        let values = values.unwrap_or_else(|| DraftValues {
            visibility,
            ..Default::default()
        });
        self.text.set(values.text);
        self.cw.set(values.cw);
        self.cw_open.set(values.cw_open);
        self.visibility.set(values.visibility);
        self.allow_quotes.set(values.allow_quotes);
        self.files.set(values.files);
        self.poll.set(values.poll);
        self.request_id.set(values.request_id);
        self.preview.set(values.preview);
        self.owner.set(owner);
    }

    pub fn snapshot(self) -> DraftValues {
        DraftValues {
            text: self.text.peek().clone(),
            cw: self.cw.peek().clone(),
            cw_open: *self.cw_open.peek(),
            visibility: *self.visibility.peek(),
            allow_quotes: *self.allow_quotes.peek(),
            files: self.files.peek().clone(),
            poll: self.poll.peek().clone(),
            request_id: self.request_id.peek().clone(),
            preview: *self.preview.peek(),
        }
    }

    pub fn new(visibility: Visibility) -> Self {
        Self {
            text: Signal::new(String::new()),
            cw: Signal::new(String::new()),
            cw_open: Signal::new(false),
            visibility: Signal::new(visibility),
            allow_quotes: Signal::new(false),
            files: Signal::new(Vec::new()),
            poll: Signal::new(None),
            request_id: Signal::new(None),
            preview: Signal::new(false),
            owner: Signal::new(None),
        }
    }
}

#[component]
pub fn Composer(
    #[props(default)] parent: Option<Note>,
    #[props(default)] quote_id: Option<String>,
    #[props(default)] quote_label: Option<String>,
    #[props(default)] modal_open: Option<Signal<bool>>,
    #[props(default)] on_posted: EventHandler<Note>,
) -> Element {
    let state = use_context::<AppState>();
    let reply_to = parent.as_ref().map(|note| note.id.clone());
    let parent_visibility = parent
        .as_ref()
        .map_or(Visibility::Public, |note| note.visibility);
    let local = use_hook(|| DraftState::new(parent_visibility));
    let DraftState {
        mut text,
        mut cw,
        mut cw_open,
        mut visibility,
        mut allow_quotes,
        mut files,
        mut poll,
        mut request_id,
        mut preview,
        mut owner,
    } = match (modal_open, &parent) {
        (Some(_), Some(_)) => state.reply_draft,
        (Some(_), None) => state.composer_draft,
        (None, _) => local,
    };

    let mut busy = use_signal(|| false);
    let mut preview_revealed = use_signal(|| false);
    let mut focus_cw = use_signal(|| false);
    let mut editor = use_signal(|| None::<Rc<MountedData>>);
    let mut completion = use_signal(|| None::<Completion>);
    let mut selected = use_signal(|| None::<usize>);
    let completion_id = format!("composer-suggestions-{}", current_scope_id().0);

    let suggestions = use_resource(move || {
        let query = completion();
        async move { fetch_suggestions(query).await }
    });
    let suggest = use_callback(move |()| {
        let next = editor.peek().as_deref().and_then(current_completion);
        if *completion.peek() != next {
            selected.set(None);
            completion.set(next);
        }
    });
    let pick = use_callback(move |(value, token): (String, Option<Completion>)| {
        if busy() {
            return;
        }
        if let Some(next) = editor
            .peek()
            .as_deref()
            .and_then(|editor| insert(editor, &value, token.as_ref()))
        {
            text.set(next);
        }
        suggestion_dismiss(completion, selected);
        request_id.set(None);
    });

    use_effect(move || {
        if modal_open.is_some_and(|open| !open()) {
            suggestion_dismiss(completion, selected);
            editor.set(None);
        }
    });
    let mut progress = use_signal(String::new);
    let mut error = use_signal(|| None::<String>);

    use_effect(move || {
        let account = (state.account)().map(|account| account.id);
        if *owner.peek() != account {
            text.set(String::new());
            cw.set(String::new());
            cw_open.set(false);
            visibility.set(parent_visibility);
            allow_quotes.set(false);
            files.set(Vec::new());
            poll.set(None);
            busy.set(false);
            progress.set(String::new());
            error.set(None);
            request_id.set(None);
            preview.set(false);
            owner.set(account);
        }
    });

    let count = text.read().chars().count();
    let submit_reply = reply_to.clone();
    let submit_quote = quote_id.clone();
    let submit = use_callback(move |()| {
        if busy() {
            return;
        }
        let draft_text = text.peek().clone();
        let draft_poll = poll.peek().clone();
        if draft_text.trim().is_empty() && files.peek().is_empty() && draft_poll.is_none() {
            error.set(Some("글을 쓰거나 파일을 첨부해 주세요.".into()));
            return;
        }

        if draft_text.chars().count() > 5000 {
            error.set(Some("글은 5,000자까지 쓸 수 있어요.".into()));
            return;
        }
        if draft_poll
            .as_ref()
            .is_some_and(|draft| draft.choices.iter().any(|choice| choice.trim().is_empty()))
        {
            error.set(Some("투표 선택지를 모두 입력해 주세요.".into()));
            return;
        }
        let draft_visibility = visibility();
        if draft_visibility == Visibility::Specified
            && parent_visibility != Visibility::Specified
            && mention_handles(&draft_text).is_empty()
        {
            error.set(Some(
                "본문에 다이렉트 수신자의 @계정 또는 @계정@서버를 입력해 주세요.".into(),
            ));
            return;
        }
        busy.set(true);
        error.set(None);

        let id = request_id
            .peek()
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        request_id.set(Some(id.clone()));
        let draft_cw = if cw_open() {
            cw.peek().clone()
        } else {
            String::new()
        };
        let reply_to = submit_reply.clone();
        let quote_id = submit_quote.clone();
        let allow = allow_quotes() && draft_visibility == Visibility::Public;
        let selected_files = files.peek().clone();

        spawn(async move {
            let mut attachment_ids = Vec::new();
            let mut attachment_alts = BTreeMap::new();
            let mut sensitive_attachment_ids = Vec::new();
            for (index, selected) in selected_files.iter().enumerate() {
                let attachment = if let Some(uploaded) = &selected.uploaded {
                    uploaded.clone()
                } else {
                    progress.set(format!(
                        "첨부 업로드 중 · {} / {}",
                        index + 1,
                        selected_files.len()
                    ));
                    match crate::media_api::upload_media(selected.file.clone().into()).await {
                        Ok(attachment) => {
                            if let Some(file) = files.write().get_mut(index) {
                                file.uploaded = Some(attachment.clone());
                            }
                            attachment
                        }
                        Err(err) => {
                            error.set(Some(format!("파일을 올리지 못했어요. {err}")));
                            busy.set(false);
                            progress.set(String::new());
                            return;
                        }
                    }
                };

                if selected.sensitive {
                    sensitive_attachment_ids.push(attachment.id.clone());
                }
                attachment_alts.insert(attachment.id.clone(), selected.alt.clone());
                attachment_ids.push(attachment.id);
            }
            progress.set("글을 올리는 중".into());
            let input = CreateNote {
                recipient_handles: Vec::new(),
                text: draft_text,
                quote_id,
                allow_quotes: allow,
                poll: draft_poll,
                cw: if draft_cw.trim().is_empty() {
                    None
                } else {
                    Some(draft_cw)
                },
                visibility: draft_visibility,
                reply_to,
                attachment_ids,
                attachment_alts,
                sensitive_attachment_ids,
                request_id: id,
            };

            match api::create_note(input).await {
                Ok(note) => {
                    text.set(String::new());
                    allow_quotes.set(false);
                    cw.set(String::new());
                    cw_open.set(false);
                    files.set(Vec::new());
                    poll.set(None);
                    request_id.set(None);
                    preview.set(false);
                    state.note_changed(note.clone());
                    state.refresh();
                    on_posted.call(note);
                }
                Err(err) => error.set(Some(format!(
                    "글을 올리지 못했어요. 작성한 내용은 그대로 남아 있어요. {err}"
                ))),
            }
            busy.set(false);
            progress.set(String::new());
        });
    });

    if (state.account)().is_none() {
        return rsx! { SignInPrompt {} };
    }

    // The controller stays mounted outside DialogRoot. The library can safely
    // unmount hidden form DOM while these draft/upload/request signals survive.
    let content = rsx! {
        form { class: "composer",
            onsubmit: move |event| { event.prevent_default(); submit.call(()); },
            if let Some(label) = quote_label { div { class: "composer-heading", strong { "{label}" } } }
            if modal_open.is_some() {
                header { class: "composer-header",
                    DialogTitle { class: "composer-title",
                        if parent.is_some() { "답글 쓰기" } else { "새 글 쓰기" }
                    }
                    button { class: "text-button composer-preview-toggle", r#type: "button",
                        aria_pressed: preview(),
                        onclick: move |_| { preview.toggle(); suggestion_dismiss(completion, selected); },
                        PanelsTopLeft {} "미리보기"
                    }
                }
            }

            if let Some(note) = parent.as_ref() { ReplyContext { note: note.clone() } }
            div { class: if preview() { "composer-panes preview-open" } else { "composer-panes" },
                div { class: "composer-editor",
                    if visibility() == Visibility::Specified {
                        p { class: "composer-direct-hint",
                            if parent_visibility == Visibility::Specified {
                                "대화 참여자에게 답장합니다. 본문의 @멘션으로 수신자를 지정할 수 있어요."
                            } else {
                                "본문에 @계정 또는 @계정@서버를 입력해 수신자를 지정하세요."
                            }
                        }
                    }
                    if cw_open() {
                        input { class: "cw-title-input", aria_label: "내용 경고 제목", placeholder: "내용 경고 제목", maxlength: "200", value: "{cw}", disabled: busy(),
                            onmounted: move |event| {
                                if focus_cw() {
                                    focus_cw.set(false);
                                    spawn(async move { let _ = event.data().set_focus(true).await; });
                                }
                            },
                            oninput: move |event| {
                                cw.set(event.value());
                                preview_revealed.set(false);
                                request_id.set(None);
                            }
                        }
                    }

                    div { class: "composer-input-wrap",
                        textarea {
                            class: if poll.read().is_some() || !files.read().is_empty() { "composer-input with-extras" } else { "composer-input" },
                            aria_label: if reply_to.is_some() { "답글 내용" } else if quote_id.is_some() { "인용 내용" } else { "새 글 내용" },
                            placeholder: if reply_to.is_some() { "답글을 입력하세요." } else { "무슨 생각을 하고 있나요?" },
                            value: "{text}", rows: "3", disabled: busy(),
                            onmounted: move |event| {
                                let mounted = event.data();
                                editor.set(Some(mounted.clone()));
                                if modal_open.is_some() { spawn(async move {
                                    #[cfg(feature = "web")]
                                    gloo_timers::future::TimeoutFuture::new(0).await;
                                    let _ = mounted.set_focus(true).await;
                                }); }
                            },
                            aria_autocomplete: "list",
                            aria_controls: current_suggestions(completion, suggestions).map(|_| completion_id.clone()),
                            aria_activedescendant: active_suggestion_id(&completion_id, completion, suggestions, selected),
                            oninput: move |event| { text.set(event.value()); request_id.set(None); suggest.call(()); },
                            onclick: move |_| suggest.call(()),
                            onblur: move |_| suggestion_dismiss(completion, selected),
                            onkeyup: move |event| {
                                if matches!(event.key(), Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End) {
                                    suggest.call(());
                                }
                            },

                            onkeydown: move |event| {
                                if event.key() == Key::Enter && (event.modifiers().ctrl() || event.modifiers().meta()) {
                                    event.prevent_default();
                                    submit.call(());
                                } else {
                                    handle_suggestion_key(event, completion, suggestions, selected, pick, modal_open.is_none());
                                }
                            },
                        }
                        if let Some((token, choices)) = current_suggestions(completion, suggestions) {
                            SuggestionList { id: completion_id.clone(), token, choices, selected: selected(), on_pick: pick }
                        }
                    }

                    if let Some(current) = poll() {
                        fieldset { class: "poll-editor", disabled: busy(),
                            legend { "투표" }
                            div { class: "poll-editor-fields",
                                for (index, choice) in current.choices.iter().enumerate() {
                                    label { class: "poll-editor-choice",
                                        span { aria_hidden: "true", "{index + 1}" }
                                        input { value: choice.as_str(), maxlength: 50, required: true,
                                            aria_label: "선택지 {index + 1}", placeholder: "선택지 {index + 1}",
                                            oninput: move |event| {
                                                if let Some(draft) = poll.write().as_mut() {
                                                    draft.choices[index] = event.value();
                                                }
                                                error.set(None);
                                                request_id.set(None);
                                            },
                                        }
                                    }
                                }

                                div { class: "poll-editor-actions",
                                    if current.choices.len() < 10 {
                                        button { class: "text-button", r#type: "button",
                                            onclick: move |_| {
                                                if let Some(draft) = poll.write().as_mut() {
                                                    draft.choices.push(String::new());
                                                }
                                                request_id.set(None);
                                            },
                                            Plus {}
                                            "선택지 추가"
                                        }
                                    }
                                    if current.choices.len() > 2 {
                                        button { class: "text-button", r#type: "button",
                                            onclick: move |_| {
                                                if let Some(draft) = poll.write().as_mut() {
                                                    draft.choices.pop();
                                                }
                                                error.set(None);
                                                request_id.set(None);
                                            },
                                            "마지막 선택지 삭제"
                                        }
                                    }
                                }

                                div { class: "poll-editor-options",
                                    label { class: "composer-checkbox",
                                        input { r#type: "checkbox", checked: current.multiple,
                                            onchange: move |event| {
                                                if let Some(draft) = poll.write().as_mut() {
                                                    draft.multiple = event.checked();
                                                }
                                                request_id.set(None);
                                            },
                                        }
                                        "복수 선택"
                                    }

                                    label { class: "poll-editor-duration",
                                        select { aria_label: "투표 기간",
                                            onchange: move |event| {
                                                if let Some(draft) = poll.write().as_mut() {
                                                    draft.expires_in_seconds = event.value().parse::<i64>().ok().filter(|seconds| *seconds > 0);
                                                }
                                                request_id.set(None);
                                            },
                                            for &(seconds, label) in &POLL_DURATIONS {
                                                option {
                                                    key: "{seconds}",
                                                    value: "{seconds}",
                                                    selected: current.expires_in_seconds.unwrap_or(0) == seconds,
                                                    "{label}"
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    if !files.read().is_empty() {
                        div { class: "pending-files",
                            for (index, selected) in files().into_iter().enumerate() {
                                div { class: "pending-file", key: "{index}-{selected.file.name()}",
                                    div { class: "pending-file-media", aria_hidden: "true",
                                        if let Some(url) = &selected.preview {
                                            FilePreview { key: "{url.0}", kind: selected.kind, url: url.0.clone(), name: String::new(), compact: true }
                                        } else {
                                            File {}
                                        }
                                    }

                                    div { class: "pending-file-detail",
                                        strong { title: "{selected.file.name()} · {bytes_label(selected.file.size() as i64)}", "{selected.file.name()}" }
                                        input { aria_label: "첨부 설명 · {selected.file.name()}", placeholder: "첨부 설명 (선택)", value: "{selected.alt}", maxlength: "1500", disabled: busy(),
                                            oninput: move |event| { if let Some(file) = files.write().get_mut(index) { file.alt = event.value(); } request_id.set(None); }
                                        }
                                        label { class: "composer-checkbox sensitive-choice",
                                            input { r#type: "checkbox", checked: selected.sensitive, disabled: busy(), aria_label: "민감한 미디어로 표시 · {selected.file.name()}", onchange: move |event| {
                                                if let Some(file) = files.write().get_mut(index) { file.sensitive = event.checked(); }
                                                request_id.set(None);
                                            } }
                                            "민감한 미디어"
                                        }
                                    }
                                    button { class: "icon-button", r#type: "button", aria_label: "첨부 제거 · {selected.file.name()}", disabled: busy(), onclick: move |_| { files.write().remove(index); request_id.set(None); }, X {} }
                                }
                            }
                        }
                    }
                }

                if preview() {
                    section { class: "composer-preview", aria_label: "미리보기",
                        if cw_open() && !cw.read().trim().is_empty() {
                            ContentWarning { title: cw(), revealed: preview_revealed }
                        }
                        if !cw_open() || cw.read().trim().is_empty() || preview_revealed() {
                            if !text.read().is_empty() { MfmPreview { text: text() } }
                            else if poll.read().is_none() && files.read().is_empty() {
                                p { class: "muted", "글을 쓰면 여기에 미리보기가 표시돼요." }
                            }
                            if let Some(draft) = poll() { DraftPoll { poll: draft } }
                            if !files.read().is_empty() {
                                div { class: "note-attachments", "data-count": "{files.read().len()}",
                                    for (index, selected) in files().into_iter().enumerate() {
                                        DraftAttachment { key: "{index}-{selected.file.name()}", selected }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if let Some(message) = error() { ErrorNotice { message } }
            if visibility() == Visibility::Public {
                label { class: "composer-checkbox quote-permission",
                    input { r#type: "checkbox", checked: allow_quotes(), disabled: busy(),
                        onchange: move |event| {
                            allow_quotes.set(event.checked());
                            request_id.set(None);
                        },
                    }
                    "다른 사람의 인용 허용"
                }
            }

            div { class: "composer-footer",
                div { class: "composer-tools",
                    label { class: if busy() || files.read().len() >= 4 { "file-picker disabled" } else { "file-picker" }, title: "이미지·동영상·오디오 첨부 · {bytes_label((state.max_upload_bytes)() as i64)}까지",
                        ImagePlus {}
                        span { class: "sr-only", "미디어 첨부" }
                        input { r#type: "file", accept: MEDIA_ACCEPT, multiple: true, aria_label: "미디어 첨부 · 파일당 {bytes_label((state.max_upload_bytes)() as i64)}까지", disabled: busy() || files.read().len() >= 4,
                            onchange: move |event| {
                                let selected = event.files();
                                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                                {
                                    use dioxus::web::WebEventExt;
                                    use web_sys::wasm_bindgen::JsCast;
                                    if let Some(input) = event.data().try_as_web_event().and_then(|e| e.target()).and_then(|e| e.dyn_into::<web_sys::HtmlInputElement>().ok()) {
                                        input.set_value("");
                                    }
                                }

                                error.set(None);
                                let remaining = 4_usize.saturating_sub(files.peek().len());
                                if selected.len() > remaining { error.set(Some("파일은 한 글에 4개까지 첨부할 수 있어요.".into())); return; }
                                for file in selected {
                                    if file.size() > (state.max_upload_bytes)() { error.set(Some(format!("파일당 {}까지 첨부할 수 있어요.", bytes_label((state.max_upload_bytes)() as i64)))); continue; }
                                    let Some(kind) = PreviewKind::for_file(&file) else {
                                        error.set(Some("PNG·JPEG·WebP·GIF, MP4·MOV·MKV·WebM, Ogg·Opus·MP3 파일을 선택해 주세요.".into()));
                                        continue;
                                    };
                                    let preview = PreviewUrl::for_file(&file);
                                    files.write().push(PendingFile { file, kind, preview, sensitive: false, alt: String::new(), uploaded: None });
                                }
                                request_id.set(None);
                            }
                        }
                    }

                    button { class: if cw_open() { "icon-button active" } else { "icon-button" }, r#type: "button", aria_label: "내용 경고", title: "내용 경고", aria_pressed: cw_open(), disabled: busy(),
                        onclick: move |_| {
                            let opening = !cw_open();
                            focus_cw.set(opening);
                            cw_open.set(opening);
                            preview_revealed.set(false);
                            request_id.set(None);
                        },
                        EyeOff {}
                    }
                    button { class: if poll.read().is_some() { "icon-button active" } else { "icon-button" }, r#type: "button", title: "투표", aria_label: "투표 추가 또는 제거",
                        aria_pressed: poll.read().is_some(), disabled: busy(),
                        onclick: move |_| {
                            let next = poll.peek().is_none().then(|| PollDraft {
                                choices: vec![String::new(), String::new()],
                                ..Default::default()
                            });
                            poll.set(next);
                            error.set(None);
                            request_id.set(None);
                        },
                        ListChecks {}
                    }

                    ComposerEmojiPicker { disabled: busy(), on_pick: move |shortcode| pick.call((shortcode, None)) }
                    if modal_open.is_none() {
                        button { class: "icon-button", r#type: "button", title: "미리보기", aria_label: "미리보기",
                            aria_pressed: preview(), onclick: move |_| preview.toggle(), PanelsTopLeft {} }
                    }
                }
                div { class: "composer-submit",
                    VisibilityPicker { value: visibility(), disabled: busy() || matches!(parent_visibility, Visibility::Followers | Visibility::Specified),
                        limited: quote_id.is_some(), on_select: move |value| { visibility.set(value); request_id.set(None); }
                    }
                    small { class: if count > 5000 { "character-count over" } else { "character-count" }, "{count} / 5,000" }
                    button { class: "button button-primary", r#type: "submit", disabled: busy() || (text.read().trim().is_empty() && files.read().is_empty() && poll.read().is_none()) || count > 5000,
                        if busy() { LoaderCircle { class: "loading-icon" } "올리는 중" } else { "게시", ArrowUp {} }
                    }
                }
            }
            if busy() { p { class: "upload-progress", role: "status", "{progress}" } }
        }
    };

    if let Some(mut open) = modal_open {
        rsx! {
            DialogRoot {
                open: open(),
                on_open_change: move |value| {
                    if value {
                        open.set(true);
                    } else if completion.peek().is_some() {
                        suggestion_dismiss(completion, selected);
                    } else if !busy() {
                        state.close_composer();
                    }
                },
                class: "composer-dialog-backdrop",
                inert: (!open()).then_some(""),
                DialogContent { class: if preview() { "composer-dialog preview-open" } else { "composer-dialog" },
                    DialogDescription { class: "sr-only", "글과 첨부 파일을 게시합니다. 닫아도 작성 중인 내용은 남아 있어요." }
                    {content}
                    button { class: "icon-button composer-dialog-close", r#type: "button", aria_label: "작성창 닫기", title: "닫기 · Escape", disabled: busy(), onclick: move |_| state.close_composer(), X {} }
                }
            }
        }
    } else {
        content
    }
}

#[component]
fn VisibilityPicker(
    value: Visibility,
    disabled: bool,
    limited: bool,
    on_select: EventHandler<Visibility>,
) -> Element {
    let id = format!("composer-visibility-{}", current_scope_id().0);
    let scopes = if limited {
        &[Visibility::Public, Visibility::Home][..]
    } else {
        &[
            Visibility::Public,
            Visibility::Home,
            Visibility::Followers,
            Visibility::Specified,
        ]
    };

    rsx! {
        button { class: "visibility-picker-trigger", r#type: "button", disabled,
            title: "공개 범위", aria_label: "공개 범위 · {visibility_label(value)}",
            "popovertarget": &id,
            VisibilityIcon { value }
            span { "{visibility_label(value)}" }
            if !disabled { ChevronDown {} }
        }
        if !disabled {
            div { class: "note-action-popover visibility-picker", id: &id, "popover": "auto",
                onmounted: { let id = id.clone(); move |_| mount_composer_popover(&id) },
                role: "group", aria_label: "공개 범위",
                for &scope in scopes {
                    button { key: "{visibility_label(scope)}",
                        class: "action-popover-option visibility-picker-option",
                        r#type: "button", aria_pressed: scope == value, autofocus: scope == value,
                        "popovertarget": &id, "popovertargetaction": "hide",
                        onclick: move |_| on_select.call(scope),
                        VisibilityIcon { value: scope }
                        span { "{visibility_label(scope)}" }
                        if scope == value { Check {} }
                    }
                }
            }
        }
    }
}

#[component]
fn ReplyContext(note: Note) -> Element {
    let reveal = use_signal(|| false);
    let attachment_count = note.attachments.len();
    rsx! {
        section { class: "composer-reply-context", aria_label: "답글 대상", tabindex: "0",
            div { class: "composer-reply-author",
                Avatar { account: note.author.clone() }
                span { strong { "{note.author.display_name}" } small { "@{note.author.handle()}" } }
                VisibilityIcon { value: note.visibility }
            }
            if let Some(title) = note.cw.as_ref() {
                ContentWarning { title: title.clone(), revealed: reveal }
            }

            if note.cw.is_none() || reveal() {
                if let Some(title) = &note.title { strong { "{title}" } }
                if !note.text.is_empty() || note.html.is_some() {
                    NoteBody {
                        text: note.text, is_mfm: note.is_mfm, body_emojis: note.body_emojis,
                        html_emojis: note.html_emojis, remote_emoji_note_id: note.author.host.as_ref().map(|_| note.id.clone()),
                        html: note.html, author_host: note.author.host.clone(),
                    }
                }
                if let Some(poll) = note.poll {
                    ul { class: "draft-poll-choices", aria_label: "투표 선택지",
                        for (index, choice) in poll.choices.iter().enumerate() {
                            li { key: "{index}", "{choice.text}" }
                        }
                    }
                }
                if note.has_renote { SharedNote { preview: note.renote } }
                if attachment_count > 0 {
                    div { class: "note-attachments", "data-count": attachment_count,
                        for attachment in note.attachments {
                            NoteAttachment { key: "{attachment.id}", attachment }
                        }
                    }
                }
            }
        }
    }
}
