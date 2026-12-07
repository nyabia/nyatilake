use super::{api, server_status, AppState, CreateNote, PendingFile, PendingSource};
use crate::{
    media_api::UploadRejection,
    models::{
        note::Note,
        note_id::{note_db_id, note_path_id},
    },
    ui::{
        i18n::{publish_upload, Message},
        note_navigation::Column,
        Route,
    },
};
use dioxus::{core::Task, html::FileData, prelude::*, router::RouterContext};
use std::rc::Rc;
use uuid::Uuid;

mod view;
pub(in crate::ui) use view::{PublicationQueue, TransferStatus};
#[cfg(all(feature = "web", target_arch = "wasm32"))]
mod upload;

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
    Create {
        standalone: bool,
        reply: Option<(Rc<Note>, super::draft::ReplyDraft)>,
    },
    Redraft {
        id: String,
        public_id: String,
        original_deleted: bool,
    },
}

impl Target {
    fn original(&self) -> Option<&str> {
        match self {
            Self::Redraft { id, .. } => Some(id),
            Self::Create { .. } => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum UploadIssue {
    Rejected(UploadRejection),
    AccessDenied,
    Temporary,
    Unspecified,
}

impl UploadIssue {
    fn message_key(self) -> &'static str {
        match self {
            Self::Rejected(UploadRejection::FileTooLarge) => "publish-upload-too-large",
            Self::Rejected(UploadRejection::QuotaFull) => "publish-upload-quota-full",
            Self::Rejected(UploadRejection::UnsupportedMedia) => "publish-upload-unsupported",
            Self::AccessDenied => "publish-upload-denied",
            Self::Temporary => "publish-upload-temporary",
            Self::Unspecified => "publish-upload-failed",
        }
    }
}

#[derive(Clone, Copy)]
struct UploadError {
    status: u16,
    rejection: Option<UploadRejection>,
}

impl UploadError {
    const NETWORK: Self = Self {
        status: 0,
        rejection: None,
    };

    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    fn from_server(error: ServerFnError) -> Self {
        match error {
            ServerFnError::ServerError { code, details, .. } => Self {
                status: code,
                rejection: details.and_then(|value| serde_json::from_value(value).ok()),
            },
            _ => Self::NETWORK,
        }
    }

    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    fn from_http(status: u16, body: Option<&str>) -> Self {
        // Dioxus #[post] uses ErrorPayload<ServerFnError>, not the axum
        // IntoResponse impl on ServerFnError. Skip both diagnostic messages.
        #[derive(serde::Deserialize)]
        struct Envelope {
            code: u16,
            data: Data,
        }
        #[derive(serde::Deserialize)]
        enum Data {
            ServerError { code: u16, details: UploadRejection },
        }

        let rejection = body
            .and_then(|body| serde_json::from_str::<Envelope>(body).ok())
            .and_then(
                |Envelope {
                     code,
                     data:
                         Data::ServerError {
                             code: inner,
                             details,
                         },
                 }| (code == status && inner == status).then_some(details),
            );
        Self { status, rejection }
    }

    fn phase(self, ordinal: usize, total: usize) -> Phase {
        use UploadRejection::*;
        let reason = match (self.status, self.rejection) {
            (401 | 412, _) => return Phase::AccountChanged,
            (403, _) => UploadIssue::AccessDenied,
            (413, Some(reason @ (FileTooLarge | QuotaFull))) => UploadIssue::Rejected(reason),
            (400, Some(UnsupportedMedia)) | (415, _) => UploadIssue::Rejected(UnsupportedMedia),
            (0 | 408 | 429 | 500..=599, _) => UploadIssue::Temporary,
            _ => UploadIssue::Unspecified,
        };
        Phase::UploadFailed {
            ordinal,
            total,
            reason,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Queued,
    Uploading {
        ordinal: usize,
        total: usize,
        percent: u8,
    },
    Posting,
    UploadFailed {
        ordinal: usize,
        total: usize,
        reason: UploadIssue,
    },
    PostFailed {
        stale: bool,
    },
    AccountChanged,
}

impl Phase {
    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    fn accepts_progress(self, next: Self) -> bool {
        matches!((self, next), (Self::Uploading { ordinal, percent, .. },
            Self::Uploading { ordinal: active, percent: sent, .. }) if ordinal == active && sent > percent)
    }

    fn failed(self) -> bool {
        matches!(
            self,
            Self::UploadFailed { .. } | Self::PostFailed { .. } | Self::AccountChanged
        )
    }

    fn retryable(self) -> bool {
        matches!(
            self,
            Self::UploadFailed {
                reason: UploadIssue::Temporary
                    | UploadIssue::Unspecified
                    | UploadIssue::Rejected(UploadRejection::QuotaFull),
                ..
            } | Self::PostFailed { stale: false }
                | Self::AccountChanged
        )
    }

    fn text(self) -> String {
        match self {
            Self::Queued => Message::PublishQueued.text(),
            Self::Uploading { percent: 100, .. } => Message::PublishProcessing.text(),
            Self::Uploading { ordinal, total, .. } => {
                publish_upload("publish-uploading", ordinal, total)
            }
            Self::Posting => Message::PublishPosting.text(),
            Self::UploadFailed {
                ordinal,
                total,
                reason,
            } => publish_upload(reason.message_key(), ordinal, total),
            Self::PostFailed { stale: true } => Message::PublishRedraftConflict.text(),
            Self::PostFailed { stale: false } => Message::PublishPostFailed.text(),
            Self::AccountChanged => Message::PublishAccountChanged.text(),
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
            if let PendingSource::Local {
                file,
                uploaded: None,
            } = &selected.source
            {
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
            PendingSource::Stored(attachment)
            | PendingSource::Local {
                uploaded: Some(attachment),
                ..
            } => attachment,
            PendingSource::Local { uploaded: None, .. } => {
                unreachable!("stage every upload before posting")
            }
        };
        let id = &attachment.id;
        if selected.sensitive {
            input.sensitive_attachment_ids.push(id.clone());
        }
        input
            .attachment_alts
            .insert(id.clone(), selected.alt.clone());
        input.attachment_ids.push(id.clone());
    }
    input
}

pub(in crate::ui) struct Publication {
    key: Uuid,
    origin: PublicationOrigin,
    phase: Phase,
    snapshot: Snapshot,
    task: Option<Task>,
}

impl Publication {
    fn next_upload(&mut self) -> Option<Upload> {
        let upload = self.snapshot.next_upload();
        self.phase = upload
            .as_ref()
            .map_or(Phase::Posting, |upload| Phase::Uploading {
                ordinal: upload.index + 1,
                total: upload.total,
                percent: 0,
            });
        upload
    }

    fn request(&self) -> (CreateNote, Target) {
        (
            create_input(&self.snapshot.input, &self.snapshot.files),
            self.snapshot.target.clone(),
        )
    }

    fn original(&self) -> Option<&str> {
        self.snapshot.target.original()
    }
}

pub(in crate::ui) struct FeedHead {
    origin: PublicationOrigin,
    insert: Callback<Note>,
}

pub(in crate::ui) fn use_publish_feed(
    mut state: AppState,
    origin: PublicationOrigin,
    insert: Callback<Note>,
) {
    use_hook(move || {
        state
            .publish_feeds
            .write()
            .push(FeedHead { origin, insert })
    });
    use_drop(move || {
        state
            .publish_feeds
            .write()
            .retain(|head| head.insert != insert)
    });
}

fn owner_uncertain(jobs: &[Publication]) -> bool {
    jobs.iter().any(|job| job.phase == Phase::AccountChanged)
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
        let paused = owner_uncertain(&self.publications.peek());
        self.publications.write().push(Publication {
            key,
            origin,
            phase: if paused {
                Phase::AccountChanged
            } else {
                Phase::Queued
            },
            snapshot: Snapshot {
                input,
                files,
                target,
                router,
                expected_account_id,
            },
            task: None,
        });
        if !paused {
            self.spawn_publish(key);
        }
    }

    pub(in crate::ui) fn clear_publications(mut self) {
        let tasks = std::mem::take(&mut *self.publications.write());
        for task in tasks.into_iter().filter_map(|publication| publication.task) {
            task.cancel();
        }
    }

    pub(in crate::ui) fn has_queued_redraft(self, id: &str) -> bool {
        self.publications
            .peek()
            .iter()
            .any(|publication| publication.original() == Some(id))
    }

    fn with_publication<R>(
        mut self,
        key: Uuid,
        update: impl FnOnce(&mut Publication) -> R,
    ) -> Option<R> {
        self.publications
            .write()
            .iter_mut()
            .find(|publication| publication.key == key)
            .map(update)
    }

    fn spawn_publish(self, key: Uuid) {
        let task = dioxus::core::spawn_forever(async move { self.drive_publish(key).await });
        self.with_publication(key, |publication| publication.task = Some(task));
    }

    fn retry_publish(self, key: Uuid) {
        if owner_uncertain(&self.publications.peek()) {
            // A cookie changed in another tab. Do not redisplay private bytes merely
            // because the stale client-side viewer still matches this draft.
            dioxus::core::spawn_forever(async move {
                if let Ok(Some(account)) = api::auth::current_account().await {
                    self.start_retry(key, Some(&account.id));
                }
            });
        } else {
            self.start_retry(key, None);
        }
    }

    fn start_retry(mut self, key: Uuid, verified_owner: Option<&str>) {
        let mut jobs = self.publications.write();
        let Some(index) = jobs
            .iter()
            .position(|job| job.key == key && job.phase.retryable())
        else {
            return;
        };
        let account = self.account.peek();
        let owner = jobs[index].snapshot.expected_account_id.as_str();
        if !account.as_ref().is_some_and(|viewer| viewer.id == owner) {
            return;
        }
        if owner_uncertain(&jobs) {
            if verified_owner != Some(owner) {
                return;
            }
            for job in jobs
                .iter_mut()
                .filter(|job| job.phase == Phase::AccountChanged)
            {
                job.phase = Phase::PostFailed { stale: false };
            }
        }
        jobs[index].phase = Phase::Queued;
        drop(jobs);
        self.spawn_publish(key);
    }

    fn set_publish_failed(mut self, key: Uuid, phase: Phase) -> bool {
        let mut jobs = self.publications.write();
        let Some(job) = jobs.iter_mut().find(|job| job.key == key) else {
            return false;
        };
        job.phase = phase;
        job.task = None;
        if phase == Phase::AccountChanged {
            // The server rejected this session's owner. Quarantine sibling sends
            // too, preserving their already acknowledged files and request ids.
            for other in jobs.iter_mut().filter(|other| !other.phase.failed()) {
                other.phase = Phase::AccountChanged;
                if let Some(task) = other.task.take() {
                    task.cancel();
                }
            }
        }
        true
    }

    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    fn upload_event(self, key: Uuid, phase: Phase) {
        if self
            .publications
            .peek()
            .iter()
            .find(|job| job.key == key)
            .is_some_and(|job| job.phase.accepts_progress(phase))
        {
            self.with_publication(key, |job| job.phase = phase);
        }
    }

    async fn drive_publish(self, key: Uuid) {
        let expected_account_id = self
            .publications
            .peek()
            .iter()
            .find(|job| job.key == key)
            .map(|job| job.snapshot.expected_account_id.clone());
        let Some(expected_account_id) = expected_account_id else {
            return;
        };

        loop {
            let upload = match self.with_publication(key, Publication::next_upload) {
                Some(Some(upload)) => upload,
                Some(None) => break,
                None => return,
            };
            #[cfg(all(feature = "web", target_arch = "wasm32"))]
            let result = upload::send(&upload, &expected_account_id, self, key).await;
            #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
            let result = crate::media_api::upload_media(
                upload.high_quality,
                Some(expected_account_id.clone()),
                upload.file.into(),
            )
            .await
            .map_err(UploadError::from_server);
            let attachment = match result {
                Ok(attachment) => attachment,
                Err(error) => {
                    self.set_publish_failed(key, error.phase(upload.index + 1, upload.total));
                    return;
                }
            };
            if self
                .with_publication(key, |publication| {
                    publication.snapshot.files[upload.index].set_uploaded(attachment);
                })
                .is_none()
            {
                return;
            }
        }
        let request = self
            .publications
            .peek()
            .iter()
            .find(|job| job.key == key)
            .map(Publication::request);
        if let Some((input, target)) = request {
            self.submit_publication(key, input, target, expected_account_id)
                .await;
        }
    }

    async fn submit_publication(
        self,
        key: Uuid,
        input: CreateNote,
        target: Target,
        expected_account_id: String,
    ) {
        let result = match &target {
            Target::Redraft {
                id,
                original_deleted,
                ..
            } => {
                api::notes::publish_redraft(
                    id.clone(),
                    input,
                    *original_deleted,
                    Some(expected_account_id),
                )
                .await
            }
            Target::Create { .. } => {
                api::notes::create_note(input, Some(expected_account_id)).await
            }
        };
        match result {
            Ok(note) => self.publish_succeeded(key, note, false),
            Err(err) if matches!(server_status(&err), Some(401 | 412)) => {
                self.set_publish_failed(key, Phase::AccountChanged);
            }
            Err(err) => {
                let conflicted = target
                    .original()
                    .filter(|_| server_status(&err) == Some(409));
                let recorded = self.set_publish_failed(
                    key,
                    Phase::PostFailed {
                        stale: conflicted.is_some(),
                    },
                );
                if let Some(id) = conflicted.filter(|_| recorded) {
                    self.mark_redraft_stale(id);
                }
            }
        }
    }

    pub(in crate::ui) fn matching_publication(self, note: &Note) -> Option<Uuid> {
        let receipt = note.own_publish_receipt.as_deref()?;
        let account = self.account.peek();
        let viewer = &account.as_ref()?.id;
        if !note.is_mine || &note.author.id != viewer {
            return None;
        }
        let jobs = self.publications.peek();
        if owner_uncertain(&jobs) {
            return None;
        }
        jobs.iter()
            .find(|job| {
                receipt_matches(
                    viewer,
                    receipt,
                    &job.snapshot.expected_account_id,
                    &job.snapshot.input.request_id,
                )
            })
            .map(|job| job.key)
    }

    pub(in crate::ui) fn publish_succeeded(mut self, key: Uuid, note: Note, reconciled: bool) {
        let jobs = self.publications.peek();
        if owner_uncertain(&jobs) {
            return;
        }
        let Some(index) = jobs.iter().position(|job| job.key == key) else {
            return;
        };
        let same_owner = jobs[index].snapshot.expected_account_id == note.author.id
            && self
                .account
                .peek()
                .as_ref()
                .is_some_and(|viewer| viewer.id == note.author.id);
        drop(jobs);
        if !same_owner {
            self.set_publish_failed(key, Phase::AccountChanged);
            return;
        }
        let job = self.publications.write().remove(index);
        if reconciled {
            if let Some(task) = job.task {
                task.cancel();
            }
        }
        let Snapshot { target, router, .. } = job.snapshot;
        if note.visibility.supports_quotes() {
            self.refresh_quote_settings();
        }
        for head in self
            .publish_feeds
            .peek()
            .iter()
            .filter(|head| head.origin == job.origin)
        {
            head.insert.call(note.clone());
        }

        match target {
            Target::Create {
                standalone: true, ..
            } => {
                self.record_standalone_scope(&note.author.id, note.visibility);
                self.sync_standalone_default(false);
            }
            Target::Redraft { id, public_id, .. } => {
                self.mark_original_gone(&id);
                self.finish_redraft(&id);
                if !*self.composer_open.peek() {
                    let replacement = match router.current::<Route>() {
                        Route::AppNote { id: route_id } if note_db_id(&route_id) == id => {
                            Some(Route::AppNote {
                                id: note_path_id(&note.id),
                            })
                        }
                        Route::NotePage { id: route_id } if route_id == public_id => {
                            Some(Route::NotePage {
                                id: note.public_id.clone(),
                            })
                        }
                        _ => None,
                    };
                    if let Some(route) = replacement {
                        let _ = router.replace(route);
                    }
                }
            }
            Target::Create {
                standalone: false, ..
            } => {}
        }
        self.note_changed(note);
        self.refresh();
    }

    fn can_restore(self, job: &Publication) -> bool {
        if !job.phase.failed()
            || job.phase == Phase::AccountChanged
            || (self.composer_open)()
            || !self
                .account
                .read()
                .as_ref()
                .is_some_and(|account| account.id == job.snapshot.expected_account_id)
        {
            return false;
        }
        match &job.snapshot.target {
            Target::Redraft { .. } => true,
            Target::Create {
                reply: Some((parent, _)),
                ..
            } => {
                if self.reply_draft_target.read().as_deref() == Some(&parent.id) {
                    !self.reply_draft.occupied()
                } else {
                    !self.reply_drafts.read().contains_key(&parent.id)
                }
            }
            Target::Create { reply: None, .. } => !self.composer_draft.occupied(),
        }
    }

    fn restore_publish(mut self, key: Uuid, opener: Option<Rc<MountedData>>) {
        if owner_uncertain(&self.publications.peek()) {
            return;
        }
        if *self.composer_open.peek() {
            return;
        }
        let index = self
            .publications
            .peek()
            .iter()
            .position(|job| job.key == key && self.can_restore(job));
        let Some(index) = index else {
            return;
        };
        let job = self.publications.write().remove(index);
        let snapshot = job.snapshot;

        let id = match snapshot.target {
            Target::Create { reply, .. } => {
                let (draft, parent, recipients) = match reply {
                    Some((parent, recipients)) => {
                        (self.reply_draft, Some((*parent).clone()), recipients)
                    }
                    None => (self.composer_draft, None, Default::default()),
                };
                self.open_composer(parent, opener, job.origin);
                draft.restore_publication(
                    snapshot.input,
                    snapshot.files,
                    recipients,
                    snapshot.expected_account_id,
                );
                return;
            }
            Target::Redraft { id, .. } => id,
        };
        let live = self
            .redraft
            .peek()
            .as_ref()
            .filter(|session| session.original.id == id)
            .map(|session| session.original.clone());
        let original = if let Some(original) = live {
            remember_uploads(&mut self.redraft_draft.files.write(), &snapshot.files);
            original
        } else {
            let mut saved = self.redraft_saved.write();
            let (session, draft) = saved
                .get_mut(&id)
                .expect("queued redraft retains its draft");
            remember_uploads(&mut draft.files, &snapshot.files);
            session.original.clone()
        };
        self.open_redraft(original, opener, job.origin);
    }
}

fn remember_uploads(draft: &mut [PendingFile], staged: &[PendingFile]) {
    for file in staged {
        if let PendingSource::Local {
            file: bytes,
            uploaded: Some(attachment),
        } = &file.source
        {
            if let Some(pending) = draft.iter_mut().find(|pending| {
                pending.key == file.key
                    && pending.high_quality == file.high_quality
                    && pending
                        .local_file()
                        .is_some_and(|current| std::ptr::eq(current.inner(), bytes.inner()))
            }) {
                pending.set_uploaded(attachment.clone());
            }
        }
    }
}

fn receipt_matches(viewer: &str, receipt: &str, owner: &str, request: &str) -> bool {
    viewer == owner && receipt == request
}

pub(in crate::ui) fn use_unload_warning(state: AppState) {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        let mut guard = use_signal(|| None::<unload::Guard>);
        use_effect(move || {
            let unsent = !state.publications.read().is_empty();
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
    use web_sys::{
        wasm_bindgen::{closure::Closure, JsCast},
        BeforeUnloadEvent, Window,
    };

    pub(super) struct Guard(Window, Closure<dyn FnMut(BeforeUnloadEvent)>);

    impl Guard {
        pub(super) fn new() -> Option<Self> {
            let window = web_sys::window()?;
            let callback: Closure<dyn FnMut(BeforeUnloadEvent)> =
                Closure::new(|event: BeforeUnloadEvent| {
                    event.prevent_default();
                    event.set_return_value(" ");
                });
            window
                .add_event_listener_with_callback("beforeunload", callback.as_ref().unchecked_ref())
                .ok()?;
            Some(Self(window, callback))
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.remove_event_listener_with_callback(
                "beforeunload",
                self.1.as_ref().unchecked_ref(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        compose::PollDraft,
        note::{Attachment, Visibility},
    };

    #[test]
    fn late_upload_events_cannot_overwrite_processing_failure_or_next_file() {
        let upload = |ordinal, percent| Phase::Uploading {
            ordinal,
            total: 2,
            percent,
        };
        assert!(upload(1, 30).accepts_progress(upload(1, 100)));
        assert!(!upload(1, 100).accepts_progress(upload(1, 90)));
        assert!(!upload(2, 0).accepts_progress(upload(1, 100)));
        assert!(!UploadError::NETWORK
            .phase(1, 2)
            .accepts_progress(upload(1, 100)));
    }

    #[test]
    fn upload_rejections_require_matching_typed_dioxus_details() {
        let read = |status, body| UploadError::from_http(status, Some(body)).phase(2, 3);
        let failed = |reason| Phase::UploadFailed {
            ordinal: 2,
            total: 3,
            reason,
        };
        let size = r#"{"code":413,"message":"ignored","data":{"ServerError":{"code":413,"message":"ignored","details":"file_too_large"}}}"#;
        let quota = r#"{"code":413,"message":"ignored","data":{"ServerError":{"code":413,"message":"ignored","details":"quota_full"}}}"#;
        let unsupported =
            r#"{"code":400,"data":{"ServerError":{"code":400,"details":"unsupported_media"}}}"#;
        assert!(read(413, size) == failed(UploadIssue::Rejected(UploadRejection::FileTooLarge)));
        assert!(read(413, quota) == failed(UploadIssue::Rejected(UploadRejection::QuotaFull)));
        assert!(
            read(400, unsupported)
                == failed(UploadIssue::Rejected(UploadRejection::UnsupportedMedia))
        );
        assert!(!read(413, size).retryable());
        assert!(read(413, quota).retryable()); // After freeing space, keep acknowledged files.
        for body in [
            "<html>quota_full</html>",
            r#"{"error":"quota_full"}"#,
            r#"{"code":413,"data":{"ServerError":{"code":400,"details":"quota_full"}}}"#,
        ] {
            assert!(read(413, body) == failed(UploadIssue::Unspecified));
        }
        assert!(read(400, quota) == failed(UploadIssue::Unspecified));
        assert!(read(503, quota) == failed(UploadIssue::Temporary));
        assert!(UploadError::NETWORK.phase(2, 3) == failed(UploadIssue::Temporary));
        assert!(read(403, quota) == failed(UploadIssue::AccessDenied));
        for status in [401, 412] {
            assert!(read(status, quota) == Phase::AccountChanged);
        }
    }

    #[test]
    fn concurrent_receipts_are_scoped_to_both_request_and_account() {
        assert!(!receipt_matches(
            "new-account",
            "request-1",
            "old-account",
            "request-1"
        ));
        assert!(!receipt_matches("owner", "request-2", "owner", "request-1"));
        assert!(receipt_matches("owner", "request-2", "owner", "request-2"));
    }

    fn stored(id: &str, alt: &str, sensitive: bool) -> PendingFile {
        PendingFile::stored(Attachment {
            id: id.into(),
            url: format!("/media/{id}"),
            download_url: Some(format!("/media/{id}/download")),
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
            poll: Some(PollDraft {
                choices: vec!["하나".into(), "둘".into()],
                ..Default::default()
            }),
            request_id: "retry-receipt".into(),
            ..Default::default()
        };
        // Deliberately opposite of map order: neither attachment order nor
        // sensitivity is derived from the sorted alt map.
        let staged = [
            stored("z", "첫 첨부", true),
            stored("a", "둘째 첨부", false),
        ];

        let expected = CreateNote {
            attachment_ids: vec!["z".into(), "a".into()],
            sensitive_attachment_ids: vec!["z".into()],
            attachment_alts: [
                ("z".into(), "첫 첨부".into()),
                ("a".into(), "둘째 첨부".into()),
            ]
            .into_iter()
            .collect(),
            ..draft.clone()
        };
        let first = create_input(&draft, &staged);
        assert_eq!(first, expected);
        assert_eq!(create_input(&draft, &staged), first);
    }
}
