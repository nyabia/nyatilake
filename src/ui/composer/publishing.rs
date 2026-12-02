use super::{api, server_status, AppState, CreateNote, PendingFile, PendingSource};
use crate::{
    models::{note_db_id, note_path_id, Note},
    ui::{i18n::{publish_upload, Message}, note_navigation::Column, Route},
};
use dioxus::{core::Task, html::FileData, prelude::*, router::RouterContext};
use std::rc::Rc;
use uuid::Uuid;

#[derive(Clone, PartialEq)]
pub(in crate::ui) enum PublicationOrigin {
    DeckCell(Rc<str>),
    Feed(Column),
    MobileWidget(Rc<str>),
    Page(Route),
}

pub(in crate::ui) fn use_publication_origin() -> PublicationOrigin {
    try_use_context::<PublicationOrigin>()
        .unwrap_or_else(|| PublicationOrigin::Page(dioxus::router::router().current::<Route>()))
}

#[derive(Clone)]
pub(super) enum Target {
    Create { standalone: bool },
    Redraft { id: String, public_id: String, original_deleted: bool },
}

impl Target {
    fn original(&self) -> Option<&str> {
        match self {
            Self::Redraft { id, .. } => Some(id),
            Self::Create { .. } => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Queued,
    Uploading { ordinal: usize, total: usize },
    Posting,
    UploadFailed { ordinal: usize, total: usize },
    PostFailed { stale: bool },
    AccountChanged,
    Published,
}

impl Phase {
    fn failed(self) -> bool {
        matches!(self, Self::UploadFailed { .. } | Self::PostFailed { .. })
    }

    fn retryable(self) -> bool {
        matches!(self, Self::UploadFailed { .. } | Self::PostFailed { stale: false } | Self::AccountChanged)
    }

    fn text(self) -> String {
        match self {
            Self::Queued => Message::PublishQueued.text(),
            Self::Uploading { ordinal, total } => publish_upload(false, ordinal, total),
            Self::Posting => Message::PublishPosting.text(),
            Self::UploadFailed { ordinal, total } => publish_upload(true, ordinal, total),
            Self::PostFailed { stale: true } => Message::PublishRedraftConflict.text(),
            Self::PostFailed { stale: false } => Message::PublishPostFailed.text(),
            Self::AccountChanged => Message::PublishAccountChanged.text(),
            Self::Published => Message::PublishSucceeded.text(),
        }
    }
}

struct Snapshot {
    input: CreateNote,
    files: Vec<PendingFile>,
    target: Target,
    router: RouterContext,
    expected_account_id: String,
}

struct Upload {
    index: usize,
    total: usize,
    file: FileData,
    high_quality: Option<bool>,
}

impl Snapshot {
    fn next_upload(&self) -> Option<Upload> {
        self.files.iter().enumerate().find_map(|(index, selected)| {
            if let PendingSource::Local { file, uploaded: None } = &selected.source {
                Some(Upload {
                    index,
                    total: self.files.len(),
                    file: file.clone(),
                    high_quality: selected.high_quality.then_some(true),
                })
            } else {
                None
            }
        })
    }
}

fn create_input(draft: &CreateNote, files: &[PendingFile]) -> CreateNote {
    let mut input = draft.clone();
    for selected in files {
        let attachment = match &selected.source {
            PendingSource::Stored(attachment) | PendingSource::Local { uploaded: Some(attachment), .. } => attachment,
            PendingSource::Local { uploaded: None, .. } => unreachable!("stage every upload before posting"),
        };
        let id = &attachment.id;
        if selected.sensitive {
            input.sensitive_attachment_ids.push(id.clone());
        }
        input.attachment_alts.insert(id.clone(), selected.alt.clone());
        input.attachment_ids.push(id.clone());
    }
    input
}

pub(in crate::ui) struct Publication {
    key: Uuid,
    origin: PublicationOrigin,
    phase: Phase,
    snapshot: Option<Snapshot>,
    task: Option<Task>,
}

impl Publication {
    fn next_upload(&mut self) -> Option<Upload> {
        let snapshot = self.snapshot.as_ref().expect("active publication owns its draft");
        let upload = snapshot.next_upload();
        self.phase = upload.as_ref().map_or(Phase::Posting, |upload| Phase::Uploading {
            ordinal: upload.index + 1, total: upload.total,
        });
        upload
    }

    fn request(&self) -> (CreateNote, Target, RouterContext) {
        let snapshot = self.snapshot.as_ref().expect("active publication owns its draft");
        (create_input(&snapshot.input, &snapshot.files), snapshot.target.clone(), snapshot.router)
    }

    fn original(&self) -> Option<&str> {
        self.snapshot.as_ref().and_then(|snapshot| snapshot.target.original())
    }
}

impl AppState {
    pub(super) fn enqueue_publish(
        mut self,
        input: CreateNote,
        mut files: Vec<PendingFile>,
        target: Target,
        origin: PublicationOrigin,
        router: RouterContext,
        expected_account_id: String,
    ) {
        files.retain(|file| !file.unavailable());
        let key = Uuid::new_v4();
        self.publications.write().push(Publication {
            key,
            origin,
            phase: Phase::Queued,
            snapshot: Some(Snapshot { input, files, target, router, expected_account_id }),
            task: None,
        });
        self.spawn_publish(key);
    }

    pub(in crate::ui) fn clear_publications(mut self) {
        let tasks = std::mem::take(&mut *self.publications.write());
        for task in tasks.into_iter().filter_map(|publication| publication.task) {
            task.cancel();
        }
    }

    pub(in crate::ui) fn has_queued_redraft(self, id: &str) -> bool {
        self.publications.peek().iter().any(|publication| publication.original() == Some(id))
    }

    fn with_publication<R>(mut self, key: Uuid, update: impl FnOnce(&mut Publication) -> R) -> Option<R> {
        self.publications.write().iter_mut().find(|publication| publication.key == key).map(update)
    }

    fn spawn_publish(self, key: Uuid) {
        let task = dioxus::core::spawn_forever(async move { self.drive_publish(key).await });
        self.with_publication(key, |publication| publication.task = Some(task));
    }

    fn retry_publish(self, key: Uuid) {
        if self.with_publication(key, |publication| {
            if publication.phase.retryable() {
                publication.phase = Phase::Queued;
                true
            } else {
                false
            }
        }) == Some(true) {
            self.spawn_publish(key);
        }
    }

    fn set_publish_failed(self, key: Uuid, phase: Phase) -> bool {
        self.with_publication(key, |publication| {
            publication.phase = phase;
            publication.task = None;
        }).is_some()
    }

    async fn drive_publish(self, key: Uuid) {
        let expected_account_id = self.publications.peek().iter().find(|job| job.key == key)
            .and_then(|job| job.snapshot.as_ref()).map(|snapshot| snapshot.expected_account_id.clone());
        let Some(expected_account_id) = expected_account_id else {
            return;
        };

        loop {
            let upload = match self.with_publication(key, Publication::next_upload) {
                Some(Some(upload)) => upload,
                Some(None) => break,
                None => return,
            };
            let result = crate::media_api::upload_media(
                upload.high_quality, Some(expected_account_id.clone()), upload.file.into(),
            ).await;
            let attachment = match result {
                Ok(attachment) => attachment,
                Err(err) => {
                    let phase = if server_status(&err) == Some(412) {
                        Phase::AccountChanged
                    } else {
                        Phase::UploadFailed { ordinal: upload.index + 1, total: upload.total }
                    };
                    self.set_publish_failed(key, phase);
                    return;
                }
            };
            if self.with_publication(key, |publication| {
                let snapshot = publication.snapshot.as_mut().expect("active upload owns its draft");
                snapshot.files[upload.index].set_uploaded(attachment);
            }).is_none() {
                return;
            }
        }
        let request = self.publications.peek().iter().find(|job| job.key == key).map(Publication::request);
        if let Some((input, target, router)) = request {
            self.submit_publication(key, input, target, router, expected_account_id).await;
        }
    }

    async fn submit_publication(
        self, key: Uuid, input: CreateNote, target: Target, router: RouterContext, expected_account_id: String,
    ) {
        let result = match &target {
            Target::Redraft { id, original_deleted, .. } => {
                api::publish_redraft(id.clone(), input, *original_deleted, Some(expected_account_id)).await
            }
            Target::Create { .. } => api::create_note(input, Some(expected_account_id)).await,
        };
        match result {
            Ok(note) => self.publish_succeeded(key, target, note, router).await,
            Err(err) if server_status(&err) == Some(412) => {
                self.set_publish_failed(key, Phase::AccountChanged);
            }
            Err(err) => {
                let conflicted = target.original().filter(|_| server_status(&err) == Some(409));
                let recorded = self.set_publish_failed(key, Phase::PostFailed { stale: conflicted.is_some() });
                if let Some(id) = conflicted.filter(|_| recorded) {
                    self.mark_redraft_stale(id);
                }
            }
        }
    }

    async fn publish_succeeded(mut self, key: Uuid, target: Target, note: Note, router: RouterContext) {
        let own_note = self.account.peek().as_ref().is_some_and(|viewer| viewer.id == note.author.id);
        if !own_note {
            self.set_publish_failed(key, Phase::PostFailed { stale: false });
            return;
        }
        if self.with_publication(key, |publication| {
            publication.phase = Phase::Published;
            publication.snapshot = None;
        }).is_none() {
            return;
        }

        match target {
            Target::Create { standalone: true } => {
                self.record_standalone_scope(&note.author.id, note.visibility);
                self.sync_standalone_default(false);
            }
            Target::Redraft { id, public_id, .. } => {
                self.mark_original_gone(&id);
                self.finish_redraft(&id);
                if !*self.composer_open.peek() {
                    let replacement = match router.current::<Route>() {
                        Route::AppNote { id: route_id } if note_db_id(&route_id) == id => {
                            Some(Route::AppNote { id: note_path_id(&note.id) })
                        }
                        Route::NotePage { id: route_id } if route_id == public_id => {
                            Some(Route::NotePage { id: note.public_id.clone() })
                        }
                        _ => None,
                    };
                    if let Some(route) = replacement { let _ = router.replace(route); }
                }
            }
            Target::Create { standalone: false } => {}
        }
        self.note_changed(note);
        self.refresh();

        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        gloo_timers::future::TimeoutFuture::new(4_000).await;
        self.publications.write().retain(|publication| publication.key != key);
    }

    fn recover_redraft(mut self, key: Uuid, opener: Option<std::rc::Rc<MountedData>>) {
        if *self.composer_open.peek() {
            return;
        }
        let mut jobs = self.publications.write();
        let Some(index) = jobs.iter().position(|job| job.key == key && job.phase.failed() && job.original().is_some()) else {
            return;
        };
        let job = jobs.remove(index);
        let snapshot = job.snapshot.expect("failed publish retains its draft");
        drop(jobs);

        let Target::Redraft { id, .. } = snapshot.target else { unreachable!() };
        let live = self.redraft.peek().as_ref().filter(|session| session.original.id == id)
            .map(|session| session.original.clone());
        let original = if let Some(original) = live {
            remember_uploads(&mut self.redraft_draft.files.write(), &snapshot.files);
            original
        } else {
            let mut saved = self.redraft_saved.write();
            let (session, draft) = saved.get_mut(&id).expect("queued redraft retains its draft");
            remember_uploads(&mut draft.files, &snapshot.files);
            session.original.clone()
        };
        self.open_redraft(original, opener, job.origin);
    }
}

fn remember_uploads(draft: &mut [PendingFile], staged: &[PendingFile]) {
    for file in staged {
        if let PendingSource::Local { uploaded: Some(attachment), .. } = &file.source {
            if let Some(pending) = draft.iter_mut().find(|pending| pending.key == file.key) {
                pending.set_uploaded(attachment.clone());
            }
        }
    }
}

#[component]
pub(in crate::ui) fn TransferStatus(origin: PublicationOrigin) -> Element {
    let state = use_context::<AppState>();
    let jobs = state.publications.read();
    let mut publications = jobs.iter().filter(|job| job.origin == origin).peekable();
    if publications.peek().is_none() || state.account.read().is_none() {
        return rsx! {};
    }
    let can_open_composer = !(state.composer_open)();
    rsx! {
        div { class: "timeline-transfer-status",
            ul { class: "publish-transfers", aria_label: Message::PublishStatus.text(), aria_live: "polite",
                for publication in publications {
                    PublishStatusRow { key: "{publication.key}", id: publication.key, phase: publication.phase,
                        recover: publication.phase.failed() && publication.original().is_some(), can_open_composer }
                }
            }
        }
    }
}

#[component]
fn PublishStatusRow(id: Uuid, phase: Phase, recover: bool, can_open_composer: bool) -> Element {
    let state = use_context::<AppState>();
    let mut opener = use_signal(|| None::<std::rc::Rc<MountedData>>);
    rsx! {
        li { class: "publish-transfer", span { {phase.text()} }
            if phase.retryable() {
                button { class: "text-button", r#type: "button", onclick: move |_| state.retry_publish(id), {Message::PublishRetry.text()} }
            }
            if recover {
                button { class: "text-button", r#type: "button", disabled: !can_open_composer,
                    onmounted: move |event| opener.set(Some(event.data())),
                    onclick: move |_| state.recover_redraft(id, opener.peek().clone()), {Message::PublishRedraftRecover.text()}
                }
            }
        }
    }
}

pub(in crate::ui) fn use_unload_warning(state: AppState) {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        let mut guard = use_signal(|| None::<unload::Guard>);
        use_effect(move || {
            let unsent = state.publications.read().iter().any(|publication| publication.snapshot.is_some());
            if unsent != guard.peek().is_some() {
                guard.set(if unsent { unload::Guard::new() } else { None });
            }
        });
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    let _ = state;
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
mod unload {
    use web_sys::{wasm_bindgen::{closure::Closure, JsCast}, BeforeUnloadEvent, Window};

    pub(super) struct Guard(Window, Closure<dyn FnMut(BeforeUnloadEvent)>);

    impl Guard {
        pub(super) fn new() -> Option<Self> {
            let window = web_sys::window()?;
            let callback: Closure<dyn FnMut(BeforeUnloadEvent)> = Closure::new(|event: BeforeUnloadEvent| {
                event.prevent_default();
                event.set_return_value(" ");
            });
            window.add_event_listener_with_callback("beforeunload", callback.as_ref().unchecked_ref()).ok()?;
            Some(Self(window, callback))
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.remove_event_listener_with_callback("beforeunload", self.1.as_ref().unchecked_ref());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Attachment, PollDraft, Visibility};

    fn stored(id: &str, alt: &str, sensitive: bool) -> PendingFile {
        PendingFile::stored(Attachment {
            id: id.into(),
            url: format!("/media/{id}"),
            preview_url: None,
            blurhash: None,
            mime_type: "image/png".into(),
            width: None,
            height: None,
            size_bytes: None,
            unavailable: false,
            sensitive,
            alt: alt.into(),
        })
    }

    #[test]
    fn retries_keep_exact_request_and_original_attachment_order() {
        let draft = CreateNote {
            text: "작성 중인 본문".into(),
            cw: Some("내용 경고".into()),
            visibility: Visibility::Specified,
            reply_to: Some("parent".into()),
            recipient_handles: vec!["recipient".into()],
            poll: Some(PollDraft { choices: vec!["하나".into(), "둘".into()], ..Default::default() }),
            request_id: "retry-receipt".into(),
            ..Default::default()
        };
        // Deliberately opposite of map order: neither attachment order nor
        // sensitivity is derived from the sorted alt map.
        let staged = [stored("z", "첫 첨부", true), stored("a", "둘째 첨부", false)];

        let expected = CreateNote {
            attachment_ids: vec!["z".into(), "a".into()],
            sensitive_attachment_ids: vec!["z".into()],
            attachment_alts: [("z".into(), "첫 첨부".into()), ("a".into(), "둘째 첨부".into())].into_iter().collect(),
            ..draft.clone()
        };
        let first = create_input(&draft, &staged);
        assert_eq!(first, expected);
        assert_eq!(create_input(&draft, &staged), first);
    }
}
