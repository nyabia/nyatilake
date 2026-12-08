use super::{i18n::Message, shared::*, AppState};
use crate::{
    api,
    mfm_view::MfmPreview,
    models::{
        compose::{CreateNote, PollDraft},
        mentions::mention_handles,
        note::{Attachment, Note, NoteRevision, Visibility},
    },
};
use dioxus::core::current_scope_id;
mod attachments;
mod autocomplete;
mod caret;
mod crop;
mod draft;
mod edit;
mod plugin;
mod poll;
pub(in crate::ui) mod publishing;
mod transfer;
use attachments::*;
use autocomplete::*;
#[cfg(all(feature = "web", target_arch = "wasm32"))]
use caret::textarea;
use dioxus::prelude::*;
use dioxus_primitives::dialog::{DialogContent, DialogDescription, DialogRoot, DialogTitle};
pub use draft::{DraftState, DraftValues, RedraftSession};
pub(super) use edit::EditSession;
use lucide_dioxus::*;
use plugin::*;
use poll::*;
use std::{collections::HashSet, rc::Rc};
use transfer::*;

#[cfg(all(feature = "web", target_arch = "wasm32"))]
const PREVIEW_STORAGE_KEY: &str = "nyatilake:composer-preview";

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn preview_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn scope_key(account_id: &str) -> String {
    format!("nyatilake:composer-last-scope:{account_id}")
}

pub(super) fn last_scope(account_id: &str) -> Option<Visibility> {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        let value = preview_storage()?.get_item(&scope_key(account_id)).ok()??;
        serde_json::from_str(&value).ok()
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    {
        let _ = account_id;
        None
    }
}

pub(super) fn store_scope(account_id: &str, scope: Visibility) {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    if let (Some(storage), Ok(value)) = (preview_storage(), serde_json::to_string(&scope)) {
        let _ = storage.set_item(&scope_key(account_id), &value);
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    let _ = (account_id, scope);
}

fn quote_default_scope(scope: Option<Visibility>) -> Option<Visibility> {
    scope.filter(|scope| scope.supports_quotes())
}

fn private_reply_scope_changed(parent: Visibility, chosen: Visibility) -> bool {
    matches!(parent, Visibility::Followers | Visibility::Specified) && chosen != parent
}
fn quote_choice(explicit: Option<bool>, remembered: Option<bool>) -> bool {
    explicit.or(remembered).unwrap_or(true)
}

fn quote_warning_visible(requested: bool, checked: bool, dismissed: Option<bool>) -> bool {
    requested && !checked && dismissed == Some(false)
}

const QUOTE_SCOPE_REQUIRED: &str =
    "인용은 공개 또는 홈으로만 게시할 수 있어요. 공개 범위를 직접 골라 주세요.";
const NEW_SCOPE_REQUIRED: &str =
    "기본 공개 범위를 확인하지 못했어요. 게시하려면 공개 범위를 직접 골라 주세요.";

#[component]
pub fn Composer(
    #[props(default)] parent: Option<Note>,
    #[props(default)] quote_id: Option<String>,
    #[props(default)] quote_label: Option<String>,
    #[props(default)] modal_open: Option<Signal<bool>>,
    #[props(default)] on_queued: EventHandler<()>,
) -> Element {
    let state = use_context::<AppState>();
    let router = dioxus::router::router();
    let inline_origin = publishing::use_publication_origin();

    let edit_target = modal_open.and_then(|_| (state.composer_edit)());
    let edit_active = edit_target.is_some();
    let edit_sessions = edit_active.then(|| state.edit_sessions.read());
    let edit_session = edit_target
        .as_ref()
        .and_then(|id| edit_sessions.as_ref()?.get(id));
    let edit_loaded = edit_session.is_some_and(|session| session.revision.is_some());
    let edit_working = edit_session.is_some_and(|session| session.working);
    let edit_conflict = edit_session.is_some_and(|session| session.conflict);
    let edit_saving = edit_working && edit_loaded && !edit_conflict;

    let redraft_session = if modal_open.is_some() && (state.composer_redraft)() {
        (state.redraft)()
    } else {
        None
    };
    let redraft_active = redraft_session.is_some();
    let reply_to = parent.as_ref().map(|note| note.id.clone());
    let replying = reply_to.is_some();
    let mut reply_target = state.reply_draft_target;

    let parent_visibility = redraft_session.as_ref().map_or_else(
        || {
            parent
                .as_ref()
                .map_or(Visibility::Public, |note| note.visibility)
        },
        |session| session.original.visibility,
    );
    let local = use_hook(|| DraftState::new(parent_visibility));
    let draft = match (modal_open, &parent) {
        _ if edit_active => local,
        (Some(_), Some(_)) => state.reply_draft,
        (Some(_), None) if redraft_active => state.redraft_draft,
        (Some(_), None) => state.composer_draft,
        (None, _) => local,
    };
    let quote_id = quote_id.or_else(|| (draft.restored_quote)());
    let quote_label = quote_label.or_else(|| {
        draft
            .restored_quote
            .read()
            .as_ref()
            .map(|_| Message::PublishQuote.text())
    });
    let quoting = quote_id.is_some();
    let standalone = !replying && !quoting && !redraft_active && !edit_active;
    let DraftState {
        mut text,
        mut cw,
        mut cw_open,
        mut visibility,
        mut visibility_chosen,
        mut allow_quotes,
        mut allow_quotes_chosen,
        mut files,
        mut poll,
        mut request_id,
        mut owner,
        mut reply,
        mut restored_quote,
        ..
    } = draft;

    let editor_text = if edit_active {
        edit_session.map_or_else(String::new, |session| session.text.clone())
    } else {
        text()
    };
    let editor_cw = if edit_active {
        edit_session.map_or_else(String::new, |session| session.cw.clone())
    } else {
        cw()
    };
    let editor_cw_open = if edit_active {
        edit_session.is_some_and(|session| session.cw_open)
    } else {
        cw_open()
    };

    let current_scope = move || {
        if visibility_chosen() {
            Some(visibility())
        } else if quoting {
            quote_default_scope(state.fresh_visibility())
        } else if standalone && !(state.default_visibility_ready)() {
            None
        } else {
            Some(visibility())
        }
    };
    let display_scope = current_scope();
    let scope_message = if quoting {
        QUOTE_SCOPE_REQUIRED
    } else {
        NEW_SCOPE_REQUIRED
    };
    let private_scope_change =
        replying && private_reply_scope_changed(parent_visibility, visibility());
    let reply_mention_count = if replying {
        reply.read().recipients(&text.read()).len()
    } else {
        0
    };

    let mut error = use_signal(|| None::<String>);
    let mut confirm = use_signal(|| None::<RedraftConfirm>);
    let mut preview_revealed = use_signal(|| false);
    let mut image_viewer = use_signal(|| None::<AttachmentGallery>);
    let mut revealed_media = use_signal(HashSet::<uuid::Uuid>::new);
    let mut quote_warning = use_signal(|| false);

    // A reused dialog must not carry transient state into another draft.
    let mut previous_context = use_signal(|| {
        (
            redraft_active,
            redraft_session
                .as_ref()
                .map(|session| session.original.id.clone()),
            edit_target.clone(),
        )
    });

    // Redraft submissions replay with the seed request id; editing text,
    // poll, attachments, or visibility must not mint a new one.
    let invalidate_request = use_callback(move |()| {
        if !edit_active && !*draft.redraft.peek() {
            request_id.set(None);
        }
    });

    let text_target = edit_target.clone();
    let set_editor_text = use_callback(move |value: String| {
        if let Some(id) = &text_target {
            state.update_edit(id, |session| {
                session.text = value;
                session.text_dirty = true;
            });
        } else {
            text.set(value);
            invalidate_request.call(());
        }
    });

    let cw_target = edit_target.clone();
    let set_editor_cw = use_callback(move |value: String| {
        if let Some(id) = &cw_target {
            state.update_edit(id, |session| {
                session.cw = value;
                session.cw_dirty = true;
            });
        } else {
            cw.set(value);
            invalidate_request.call(());
        }
        preview_revealed.set(false);
    });

    let attachment_actions = use_attachment_actions(draft, modal_open, error, invalidate_request);
    use_effect(move || {
        // Switching views or redraft targets reuses this component; errors and
        // prompts from the previous draft must not leak into the next one.
        let key = (
            (state.composer_redraft)(),
            (state.redraft)()
                .as_ref()
                .map(|session| session.original.id.clone()),
            modal_open.and_then(|_| (state.composer_edit)()),
        );
        if *previous_context.peek() != key {
            previous_context.set(key);
            error.set(None);
            confirm.set(None);
            preview_revealed.set(false);
            image_viewer.set(None);
            revealed_media.write().clear();
            quote_warning.set(false);

            // Attachment plugin sessions belong to the draft they were opened
            // for; switching drafts must not carry them over.
            attachment_actions.cancel.call(());
        }
    });

    // Seed loading, retry, and stale-revision refresh all disable the editor;
    // the seed's request id must be final before submission.
    let redraft_not_ready = redraft_session
        .as_ref()
        .is_some_and(|session| !session.ready());
    let redraft_deleting = redraft_session
        .as_ref()
        .is_some_and(|session| session.deleting);
    let input_disabled =
        redraft_not_ready || redraft_deleting || edit_working || (edit_active && !edit_loaded);
    let crop = crop::use_attachment_crop(
        draft,
        modal_open,
        !edit_active
            && !input_disabled
            && attachment_actions.active.read().is_none()
            && image_viewer.read().is_none(),
        error,
        invalidate_request,
    );
    let crop_loading = crop.loading();
    let input_disabled = input_disabled || crop_loading;
    let limited_visibility = quote_id.is_some()
        || redraft_session
            .as_ref()
            .and_then(|session| session.seed.as_ref())
            .is_some_and(|seed| seed.input.quote_id.is_some());

    let cw_target = edit_target.clone();
    let mut focus_cw = use_signal(|| false);
    let toggle_cw = use_callback(move |()| {
        let opening = !editor_cw_open;
        focus_cw.set(opening);
        if let Some(id) = &cw_target {
            state.update_edit(id, |session| {
                session.cw_open = opening;
                session.cw_dirty = true;
            });
        } else {
            cw_open.set(opening);
            invalidate_request.call(());
        }
        preview_revealed.set(false);
    });
    let mut editor = use_signal(|| None::<Rc<MountedData>>);
    let refocus = use_callback(move |()| {
        if let Some(editor) = editor.peek().clone() {
            spawn(async move {
                // Let the closing dialog's focus trap restore first, then move
                // focus back into the composer.
                #[cfg(feature = "web")]
                gloo_timers::future::TimeoutFuture::new(0).await;
                let _ = editor.set_focus(true).await;
            });
        }
    });
    let mut completion = use_signal(|| None::<Completion>);
    let mut selected = use_signal(|| None::<usize>);
    let mut preview_choice = state.composer_preview;
    let preview = move || preview_choice().unwrap_or(false);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    use_effect(move || {
        if preview_choice.peek().is_none() {
            let stored = preview_storage()
                .and_then(|storage| storage.get_item(PREVIEW_STORAGE_KEY).ok().flatten())
                .and_then(|value| value.parse::<bool>().ok());
            preview_choice.set(Some(stored.unwrap_or(false)));
        }
    });
    let toggle_preview = use_callback(move |()| {
        let next = !preview_choice.peek().unwrap_or(false);
        preview_choice.set(Some(next));
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        if let Some(storage) = preview_storage() {
            let _ = storage.set_item(PREVIEW_STORAGE_KEY, if next { "true" } else { "false" });
        }
    });
    use_effect(use_reactive(
        (&editor_cw_open, &editor_cw.trim().is_empty()),
        move |(cw_open, cw_empty)| {
            if (!preview() || (cw_open && !cw_empty && !preview_revealed()))
                && !revealed_media.peek().is_empty()
            {
                revealed_media.write().clear();
            }
        },
    ));

    let mut dragging = use_signal(|| false);
    let completion_id = format!("composer-suggestions-{}", current_scope_id().0);

    let suggestions = use_completion_suggestions(completion, selected);
    let suggest = use_callback(move |()| {
        let editor_ref = editor.peek();
        let next = editor_ref.as_deref().and_then(current_completion);
        if *completion.peek() != next {
            selected.set(None);
            completion.set(next);
        }
    });
    let pick = use_callback(move |(value, token): (String, Option<Completion>)| {
        if input_disabled {
            return;
        }
        if let Some(next) = editor
            .peek()
            .as_deref()
            .and_then(|editor| insert(editor, &value, token.as_ref()))
        {
            set_editor_text.call(next);
        }
        suggestion_dismiss(completion, selected);
    });
    use_suggestion_keys(editor, completion, suggestions, selected, pick);

    use_effect(move || {
        if modal_open.is_some_and(|open| !open()) || attachment_actions.active.read().is_some() {
            suggestion_dismiss(completion, selected);
            editor.set(None);
        }
        if modal_open.is_some_and(|open| !open()) {
            if image_viewer.peek().is_some() {
                image_viewer.set(None);
            }
            if !revealed_media.peek().is_empty() {
                revealed_media.write().clear();
            }
        }
    });

    use_effect(move || {
        if edit_active {
            return;
        }
        let account = (state.account)().map(|account| account.id);
        if *owner.peek() != account {
            // A redraft draft belongs to its stored session, not to the
            // composer's ordinary draft; a viewer change clears the session in
            // `AppState`, so only adopt the owner here instead of wiping seed
            // text that already loaded.
            if *draft.redraft.peek() {
                owner.set(account);
                return;
            }
            text.set(String::new());
            cw.set(String::new());
            cw_open.set(false);
            if draft != state.composer_draft {
                visibility.set(parent_visibility);
            }
            visibility_chosen.set(false);
            if quoting {
                state.refresh_recent_scope();
            }
            allow_quotes.set(None);
            allow_quotes_chosen.set(false);
            files.set(Vec::new());
            poll.set(None);
            error.set(None);
            invalidate_request.call(());
            owner.set(account);
        }
    });

    let count = editor_text.chars().count();
    let submit_reply = reply_to.clone();
    // Modal composers are keyed by account and parent; keep the restoration
    // context without cloning the parent note on every keystroke.
    let submit_parent = use_hook(|| parent.as_ref().map(|note| Rc::new(note.clone())));
    let submit_quote = quote_id.clone();

    // Publishing a redraft atomically replaces the original. The seed request
    // id is the replay/deletion receipt; never regenerate it.
    let publish = use_callback(move |()| {
        if modal_open.is_some_and(|open| !*open.peek())
            || crop.is_active()
            || attachment_actions.active.peek().is_some()
        {
            return;
        }
        let redraft = if *draft.redraft.peek() {
            (state.redraft)()
        } else {
            None
        };
        if let Some(session) = &redraft {
            if !session.ready()
                || session.deleting
                || state.has_queued_redraft(&session.original.id)
            {
                return;
            }
        }
        let Some(draft_visibility) = current_scope() else {
            return;
        };
        if Some(draft_visibility) != display_scope {
            return;
        }
        let Some(expected_account_id) = owner
            .peek()
            .as_ref()
            .filter(|id| {
                state
                    .account
                    .peek()
                    .as_ref()
                    .is_some_and(|account| &account.id == *id)
            })
            .cloned()
        else {
            return;
        };
        let origin = if modal_open.is_some() {
            state
                .composer_origin
                .peek()
                .clone()
                .expect("publishing modal has an origin")
        } else {
            inline_origin.clone()
        };

        let (recipient_handles, reply_recipient_handles) = if let Some(session) = &redraft {
            let seed = session.seed.as_ref().map(|seed| &seed.input);
            if draft_visibility == Visibility::Specified {
                (
                    seed.map(|input| input.recipient_handles.clone())
                        .unwrap_or_default(),
                    None,
                )
            } else {
                (
                    Vec::new(),
                    seed.and_then(|input| input.reply_recipient_handles.clone()),
                )
            }
        } else if submit_reply.is_some() {
            let Some(fields) = reply.peek().manual_recipient_fields(draft_visibility) else {
                error.set(Some(
                    "본문에 수신자를 멘션하거나 사람 아이콘에서 직접 지정해 주세요.".into(),
                ));
                return;
            };
            if private_scope_change
                && draft_visibility != Visibility::Specified
                && fields.1.is_none()
            {
                (fields.0, Some(Vec::new()))
            } else {
                fields
            }
        } else {
            (Vec::new(), None)
        };
        let draft_text = text.peek().clone();
        let draft_poll = poll.peek().clone();
        let draft_cw = cw_open()
            .then(|| cw.peek().clone())
            .filter(|value| !value.trim().is_empty());
        let id = match &redraft {
            Some(session) => match session.request_id() {
                Some(id) => id.to_owned(),
                None => {
                    error.set(Some("원글을 아직 불러오는 중이에요.".into()));
                    return;
                }
            },
            None => request_id
                .peek()
                .clone()
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        };
        if draft_visibility.supports_quotes()
            && allow_quotes.peek().is_none()
            && (state.quote_settings.peek().is_none()
                || *state.quote_settings_pending.peek()
                || *state.quote_settings_failed.peek())
        {
            error.set(Some(Message::QuoteSettingsLoadFailed.text()));
            return;
        }

        let seed = redraft.as_ref().and_then(|session| session.seed.as_ref());
        let input = CreateNote {
            recipient_handles,
            reply_recipient_handles,
            text: draft_text,
            quote_id: seed.map_or_else(|| submit_quote.clone(), |seed| seed.input.quote_id.clone()),
            allow_quotes: draft_visibility.supports_quotes().then(|| {
                quote_choice(
                    *allow_quotes.peek(),
                    (*state.quote_settings.peek()).map(|settings| settings.0),
                )
            }),
            poll: draft_poll,
            cw: draft_cw,
            visibility: draft_visibility,
            reply_to: seed.map_or_else(|| submit_reply.clone(), |seed| seed.input.reply_to.clone()),
            request_id: id,
            ..Default::default()
        };
        quote_warning.set(false);
        let target = redraft.map_or_else(
            || publishing::Target::Create {
                standalone,
                reply: submit_parent
                    .as_ref()
                    .map(|note| (note.clone(), reply.peek().clone())),
            },
            |session| {
                let original_deleted = session.deleted
                    || state.redraft_already_deleted(&session.original.id, &input.request_id);
                publishing::Target::Redraft {
                    id: session.original.id,
                    public_id: session.original.public_id,
                    original_deleted,
                }
            },
        );

        let redrafting = matches!(&target, publishing::Target::Redraft { .. });
        let selected_files = if redrafting {
            // Keep the redraft available for an explicit recovery on revision conflict.
            files.peek().clone()
        } else {
            std::mem::take(&mut *files.write())
        };
        state.enqueue_publish(
            input,
            selected_files,
            target,
            origin,
            router,
            expected_account_id,
        );
        error.set(None);

        if redrafting {
            let mut showing_redraft = state.composer_redraft;
            showing_redraft.set(false);
        } else {
            text.set(String::new());
            cw.set(String::new());
            cw_open.set(false);
            allow_quotes.set(None);
            allow_quotes_chosen.set(false);
            poll.set(None);
            request_id.set(None);
            restored_quote.set(None);
            visibility_chosen.set(false);

            if standalone {
                visibility.set(state.fresh_visibility().unwrap_or_default());
            }
            if replying {
                reply.set(Default::default());
                reply_target.set(None);
            }
        }
        if modal_open.is_some() {
            state.close_composer();
        } else {
            on_queued.call(());
        }
    });

    let submit_edit_target = edit_target.clone();
    let submit = use_callback(move |()| {
        if modal_open.is_some_and(|open| !*open.peek()) {
            return;
        }
        if let Some(id) = &submit_edit_target {
            state.save_edit(id.clone());
            return;
        }
        if crop.is_active() || attachment_actions.active.peek().is_some() {
            return;
        }
        let redraft = if *draft.redraft.peek() {
            (state.redraft)()
        } else {
            None
        };
        if redraft.as_ref().is_some_and(|session| session.deleting) {
            return;
        }
        if redraft
            .as_ref()
            .is_some_and(|session| session.error.is_some())
        {
            error.set(Some(
                "원글을 아직 불러오지 못했어요. 위의 '다시 불러오기'를 눌러 주세요.".into(),
            ));
            return;
        }
        // Also covers a seed refresh in flight (stale revision): the request id
        // is about to change, so submitting now would replay the old one.
        if redraft.as_ref().is_some_and(|session| !session.ready()) {
            return;
        }
        let Some(draft_visibility) = current_scope() else {
            return;
        };
        if Some(draft_visibility) != display_scope {
            return;
        }
        let draft_text = text.peek().clone();
        let draft_poll = poll.peek().clone();
        let usable_files = files.peek().iter().any(|file| !file.unavailable());
        if !reply.peek().has_body(&draft_text) && !usable_files && draft_poll.is_none() {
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
        if draft_visibility == Visibility::Specified
            && replying
            && reply.peek().recipients(&draft_text).is_empty()
        {
            error.set(Some(
                "본문에 수신자를 멘션하거나 사람 아이콘에서 직접 지정해 주세요.".into(),
            ));
            return;
        }
        // A redraft keeps the original visibility, so its direct recipients
        // come from the seed rather than from body mentions.
        // Choosing Specified on a redraft of a public/home original needs
        // mentions just like an ordinary note; a specified original is locked
        // and reuses its stored recipients.
        if draft_visibility == Visibility::Specified
            && !replying
            && parent_visibility != Visibility::Specified
            && mention_handles(&draft_text).is_empty()
        {
            error.set(Some(
                "본문에 다이렉트 수신자의 @계정 또는 @계정@서버를 입력해 주세요.".into(),
            ));
            return;
        }
        // Only the ordinary replacement needs the destructive warning; an
        // early deletion already told the writer the original is gone.
        let needs_warning = redraft.as_ref().is_some_and(|session| {
            !session.deleted
                && !session.request_id().is_some_and(|request| {
                    state.redraft_already_deleted(&session.original.id, request)
                })
        });
        if needs_warning {
            confirm.set(Some(RedraftConfirm::Publish));
        } else {
            publish.call(());
        }
    });

    let delete_now = use_callback(move |()| {
        if crop.is_active() {
            return;
        }
        let Some(session) = (state.redraft)() else {
            return;
        };
        if session.deleted {
            return;
        }
        let Some(request_id) = session.request_id().map(str::to_owned) else {
            return;
        };
        if session.deleting {
            return;
        }
        let original_id = session.original.id.clone();
        let expected_account_id = session.original.author.id.clone();
        error.set(None);
        state.begin_redraft_delete(&original_id);
        // Public/detail layouts unmount the composer as soon as the dialog
        // closes, so the receipt and failure both live in `AppState`; a local
        // signal would be dropped with the composer.
        let generation = state.composer_draft.generation;
        let owner_epoch = *generation.peek();
        dioxus::core::spawn_forever(async move {
            let result = api::notes::delete_redraft_original(
                original_id.clone(),
                request_id.clone(),
                Some(expected_account_id),
            )
            .await;
            if *generation.peek() != owner_epoch {
                return;
            }
            match result {
                Ok(()) => state.mark_redraft_deleted(&original_id, &request_id),
                Err(err) => {
                    let message = err.to_string();
                    if server_status(&err) == Some(409) {
                        state.mark_redraft_stale(&original_id);
                    }
                    state.fail_redraft_delete(
                        &original_id,
                        format!(
                            "원글을 지우지 못했어요. 작성한 내용은 그대로 남아 있어요. {message}"
                        ),
                    );
                }
            }
        });
    });

    let cancel_confirm = use_callback(move |()| {
        confirm.set(None);
        refocus.call(());
    });

    let paste = move |event: ClipboardEvent| {
        if edit_active {
            return;
        }
        if input_disabled || attachment_actions.active.peek().is_some() {
            return;
        }
        let Some((selected_files, has_text)) = paste_files(&event) else {
            return;
        };
        if selected_files.is_empty() {
            return;
        }
        if !has_text {
            event.prevent_default();
        }
        add_files(
            selected_files,
            files,
            error,
            invalidate_request,
            (state.max_upload_bytes)(),
        );
    };

    let drag_enter = move |event: DragEvent| {
        if edit_active {
            return;
        }
        if input_disabled || attachment_actions.active.peek().is_some() {
            return;
        }
        if drag_has_files(&event) {
            event.prevent_default();
            dragging.set(true);
        }
    };
    let drag_over = move |event: DragEvent| {
        if edit_active {
            if drag_has_files(&event) {
                event.prevent_default();
            }
            return;
        }
        if input_disabled || attachment_actions.active.peek().is_some() {
            return;
        }
        if drag_has_files(&event) {
            event.prevent_default();
            dragging.set(true);
        }
    };
    let drag_leave = move |event: DragEvent| {
        if dragging() && drag_left_container(&event) {
            dragging.set(false);
        }
    };
    let on_drop = move |event: DragEvent| {
        if edit_active {
            if drag_has_files(&event) {
                event.prevent_default();
            }
            return;
        }
        if input_disabled || attachment_actions.active.peek().is_some() {
            dragging.set(false);
            return;
        }
        let selected_files = drag_files(&event);
        if selected_files.is_empty() {
            dragging.set(false);
            return;
        }
        event.prevent_default();
        dragging.set(false);
        add_files(
            selected_files,
            files,
            error,
            invalidate_request,
            (state.max_upload_bytes)(),
        );
    };

    let view_target = edit_target.clone();
    let open_image = use_callback(
        move |(index, compact, opener): (usize, bool, Rc<MountedData>)| {
            if crop.is_active() {
                return;
            }
            let revealed = (!compact).then(|| revealed_media.peek());
            let gallery = if let Some(id) = &view_target {
                let sessions = state.edit_sessions.peek();
                sessions.get(id).and_then(|session| {
                    AttachmentGallery::open(
                        session.preview_files.as_deref()?,
                        index,
                        revealed.as_deref(),
                        opener,
                    )
                })
            } else {
                AttachmentGallery::open(&files.peek(), index, revealed.as_deref(), opener)
            };
            if let Some(gallery) = gallery {
                image_viewer.set(Some(gallery));
            }
        },
    );

    if (state.account)().is_none() {
        return rsx! { SignInPrompt {} };
    }
    let draft_files = files.read();
    let preview_files = if edit_active {
        edit_session
            .and_then(|session| session.preview_files.as_deref())
            .unwrap_or_default()
    } else {
        draft_files.as_slice()
    };

    let editor_key = edit_target
        .as_ref()
        .map(|id| format!("{id}-{edit_loaded}"))
        .unwrap_or_default();
    let quote_settings = (state.quote_settings)();
    let editor_allow_quotes = if edit_active {
        edit_session.and_then(|session| session.allow_quotes)
    } else {
        display_scope
            .filter(|scope| scope.supports_quotes())
            .map(|_| quote_choice(allow_quotes(), quote_settings.map(|settings| settings.0)))
    };
    let quote_target = edit_target.clone();

    let edit_notice = edit_session.zip(edit_target).map(|(session, id)| rsx! {
        p { class: "composer-direct-hint", {Message::RevisionHint.text()} }
        edit::EditFederationNotice {}
        if let Some(message) = &session.error {
            ErrorNotice { message: message.clone() }
        }
        if edit_working && !edit_saving {
            Loading {}
        } else if edit_conflict || !edit_loaded {
            button { class: "text-button", r#type: "button",
                onclick: move |_| state.load_edit(id.clone()),
                {if edit_conflict { Message::EditRebase } else { Message::EditRetry }.text()}
            }
        }
        if let Some((latest, author_properties)) = &session.latest {
            Disclosure { class: "composer-revision-preview", label: Message::EditLatest.text(),
                if let Some(cw) = &latest.cw {
                    Disclosure { class: "revision-warning", label: cw.clone(),
                        NoteBody { note_id: session.public_id.clone(), remote: false, text: latest.body.clone(),
                            extension_properties: author_properties.clone(), preview: true }
                    }
                } else {
                    NoteBody { note_id: session.public_id.clone(), remote: false, text: latest.body.clone(),
                        extension_properties: author_properties.clone(), preview: true }
                }
            }
        }
    });

    // The controller stays mounted outside DialogRoot. The library can safely
    // unmount hidden form DOM while these draft/upload/request signals survive.
    let content = rsx! {
        form { class: "composer",
            onsubmit: move |event| { event.prevent_default(); submit.call(()); },
            if let Some(label) = quote_label {
                div { class: "composer-heading", strong { "{label}" }
                    if restored_quote.read().is_some() {
                        button { class: "text-button", r#type: "button", onclick: move |_| {
                            restored_quote.set(None);
                            invalidate_request.call(());
                        }, {Message::PublishRemoveQuote.text()} }
                    }
                }
            }
            if modal_open.is_some() {
                header { class: "composer-header",
                    DialogTitle { class: "composer-title",
                        if edit_active { {Message::NoteActionEdit.text()} }
                        else if redraft_active { "지우고 다시쓰기" } else if parent.is_some() { "답글 쓰기" } else { "새 글 쓰기" }
                    }
                    button { class: "text-button composer-preview-toggle", r#type: "button",
                        aria_pressed: preview(),
                        onclick: move |_| { toggle_preview.call(()); suggestion_dismiss(completion, selected); },
                        PanelsTopLeft {} "미리보기"
                    }
                }
            }

            if let Some(note) = parent.as_ref() { ReplyContext { note: note.clone() } }
            if let Some(session) = redraft_session.as_ref() {
                RedraftContext { session: session.clone(), retry: EventHandler::new(move |_| state.retry_redraft()) }
            }
            {edit_notice}
            div { class: if preview() { "composer-panes preview-open" } else { "composer-panes" },
                div {
                    class: if dragging() { "composer-editor drag-active" } else { "composer-editor" },
                    ondragenter: drag_enter,
                    ondragover: drag_over,
                    ondragleave: drag_leave,
                    ondrop: on_drop,
                    if dragging() {
                        p { class: "composer-drop-hint", role: "status", "여기에 놓아 미디어를 첨부하세요." }
                    }
                    if !edit_active && visibility() == Visibility::Specified {
                        p { class: "composer-direct-hint",
                            if redraft_active && parent_visibility == Visibility::Specified {
                                "원글의 다이렉트 수신자를 그대로 유지합니다."
                            } else if redraft_active {
                                "본문의 @멘션으로 수신자를 지정합니다."
                            } else if reply_to.is_some() {
                                if reply.read().manual { "사람 아이콘에서 지정한 사람에게만 보냅니다." }
                                else { "본문의 @멘션에만 보냅니다. 사람 아이콘으로 직접 지정할 수도 있어요." }
                            } else {
                                "본문에 @계정 또는 @계정@서버를 입력해 수신자를 지정하세요."
                            }
                        }
                    }
                    if private_scope_change && !edit_active {
                        p { class: "composer-direct-hint", role: "status",
                            "답글만 선택한 범위로 공개됩니다. 원글은 그대로이며, 알릴 사람이 있으면 직접 멘션하세요."
                        }
                    }
                    if reply_to.is_some() && reply.read().manual {
                        label { class: "composer-direct-hint",
                            if visibility() == Visibility::Specified { "지정 공개 수신자" }
                            else { "답글 수신자 · 본문의 다른 멘션은 유지됩니다." }
                            input { class: "cw-title-input", r#type: "text", aria_label: "답글 수신자",
                                placeholder: "@계정 또는 @계정@서버", autocomplete: "off", disabled: input_disabled,
                                value: reply.read().input.clone(),
                                onmounted: move |event| {
                                    let field = event.data();
                                    spawn(async move { let _ = field.set_focus(true).await; });
                                },
                                oninput: move |event| { reply.write().input = event.value(); invalidate_request.call(()); }
                            }
                        }
                    }
                    if editor_cw_open {
                        input { class: "cw-title-input", aria_label: "내용 경고 제목", placeholder: "내용 경고 제목", maxlength: "200", value: "{editor_cw}", disabled: input_disabled,
                            onmounted: move |event| {
                                if focus_cw() {
                                    focus_cw.set(false);
                                    spawn(async move { let _ = event.data().set_focus(true).await; });
                                }
                            },
                            oninput: move |event| set_editor_cw.call(event.value()),
                        }
                    }

                    div { key: "{editor_key}", class: "composer-input-wrap",
                        textarea {
                            class: if poll.read().is_some() || !files.read().is_empty() { "composer-input with-extras" } else { "composer-input" },
                            aria_label: if edit_active { Message::EditBody.text() } else if redraft_active { "다시 쓸 글 내용".into() } else if reply_to.is_some() { "답글 내용".into() } else if quote_id.is_some() { "인용 내용".into() } else { "새 글 내용".into() },
                            placeholder: if redraft_active { "원글을 고쳐 새로 써 보세요." } else if reply_to.is_some() { "답글을 입력하세요." } else { "무슨 생각을 하고 있나요?" },
                            value: "{editor_text}", rows: "3", disabled: input_disabled,
                            onfocus: move |_| {
                                if modal_open.is_none() && !draft.occupied() {
                                    state.refresh_quote_settings();
                                }
                            },
                            onmounted: move |event| {
                                let mounted = event.data();
                                editor.set(Some(mounted.clone()));
                                suggestions.preload();
                                let reply_end = reply.peek().focus_end;
                                if reply_end { reply.write().focus_end = false; }
                                if modal_open.is_some() { spawn(async move {
                                    #[cfg(feature = "web")]
                                    gloo_timers::future::TimeoutFuture::new(0).await;
                                    let _ = mounted.set_focus(true).await;
                                    #[cfg(all(feature = "web", target_arch = "wasm32"))]
                                    if reply_end {
                                        if let Some(textarea) = textarea(&mounted) {
                                            let end = textarea.value().encode_utf16().count() as u32;
                                            let _ = textarea.set_selection_range(end, end);
                                        }
                                    }
                                }); }
                            },
                            aria_autocomplete: "list",
                            aria_controls: current_suggestions(completion, suggestions).map(|_| completion_id.clone()),
                            aria_activedescendant: active_suggestion_id(&completion_id, completion, suggestions, selected),
                            oninput: move |event| { set_editor_text.call(event.value()); suggest.call(()); },
                            onclick: move |_| suggest.call(()),
                            onpaste: paste,
                            onselect: move |_| suggest.call(()),
                            onblur: move |_| suggestion_dismiss(completion, selected),
                            onkeyup: move |event| {
                                if matches!(event.key(), Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End | Key::PageUp | Key::PageDown) {
                                    suggest.call(());
                                }
                            },

                            onkeydown: move |event| {
                                if event.key() == Key::Enter && (event.modifiers().ctrl() || event.modifiers().meta()) {
                                    event.prevent_default();
                                    submit.call(());
                                }
                            },
                        }
                        if let Some(menu) = current_suggestions(completion, suggestions) {
                            SuggestionList {
                                id: completion_id.clone(),
                                menu,
                                selected: selected(),
                                on_pick: pick,
                            }
                        }
                    }

                    if !edit_active {
                        PollEditor { poll, disabled: input_disabled, error, invalidate: invalidate_request }
                    }

                    if !draft_files.is_empty() {
                        div { class: "pending-files",
                            for (index, selected) in draft_files.iter().enumerate() {
                                div { class: "pending-file", key: "{selected.key}",
                                    div { class: "pending-file-media",
                                        DraftMedia { selected: selected.clone(), compact: true,
                                            on_view: move |opener| open_image.call((index, true, opener))
                                        }
                                    }

                                    div { class: "pending-file-detail",
                                        strong { title: "{selected.name()}",
                                            "{selected.name()}"
                                            if let Some(size) = selected.size_label() {
                                                span { class: "pending-file-size", " · {size}" }
                                            }
                                        }
                                        if selected.unavailable() {
                                            small { class: "muted", role: "status", "이 서버에서 원본 첨부를 다시 쓸 수 없어요. 빼고 게시합니다." }
                                        } else {
                                            input { aria_label: "첨부 설명 · {selected.name()}", placeholder: "첨부 설명 (선택)", value: "{selected.alt}", maxlength: "1500", disabled: input_disabled,
                                                oninput: move |event| { if let Some(file) = files.write().get_mut(index) { file.alt = event.value(); } invalidate_request.call(()); }
                                            }
                                            label { class: "composer-checkbox sensitive-choice",
                                                input { r#type: "checkbox", checked: selected.sensitive, disabled: input_disabled, aria_label: "민감한 미디어로 표시 · {selected.name()}", onchange: move |event| {
                                                    if let Some(file) = files.write().get_mut(index) { file.sensitive = event.checked(); }
                                                    invalidate_request.call(());
                                                } }
                                                "민감한 미디어"
                                            }
                                            if selected.supports_high_quality() {
                                                label { class: "composer-checkbox high-quality-choice",
                                                    input { r#type: "checkbox", checked: selected.high_quality, disabled: input_disabled, aria_label: "고화질 원본으로 저장 · {selected.name()}", onchange: move |event| {
                                                        if let Some(file) = files.write().get_mut(index) { file.set_high_quality(event.checked()); }
                                                        invalidate_request.call(());
                                                    } }
                                                    "고화질 원본"
                                                }
                                            }
                                            if !edit_active && selected.can_crop(redraft_active) {
                                                {
                                                    let key = selected.key;
                                                    let label = Message::AttachmentCrop.text();
                                                    rsx! {
                                                        button { r#type: "button", class: "text-button", aria_haspopup: "dialog",
                                                            aria_label: "{label} · {selected.name()}", disabled: input_disabled,
                                                            onclick: move |_| crop.open.call(key), "{label}"
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    button { class: "icon-button", r#type: "button", aria_label: "첨부 제거 · {selected.name()}", disabled: input_disabled, onclick: move |_| { files.write().remove(index); invalidate_request.call(()); }, X {} }
                                }
                            }
                        }
                    }
                }

                if preview() {
                    section { class: "composer-preview", aria_label: "미리보기",
                        if editor_cw_open && !editor_cw.trim().is_empty() {
                            ContentWarning { title: editor_cw.clone(), revealed: preview_revealed }
                        }
                        if !editor_cw_open || editor_cw.trim().is_empty() || preview_revealed() {
                            if !editor_text.is_empty() { MfmPreview { text: editor_text.clone() } }
                            else if poll.read().is_none() && preview_files.is_empty() {
                                p { class: "muted", "글을 쓰면 여기에 미리보기가 표시돼요." }
                            }
                            if let Some(draft) = poll() { DraftPoll { poll: draft } }
                            if !preview_files.is_empty() {
                                div { class: "note-attachments", "data-count": preview_files.len(),
                                    for (index, selected) in preview_files.iter().enumerate() {
                                        {
                                            let key = selected.key;
                                            let revealed = revealed_media.read().contains(&key);
                                            rsx! { DraftAttachment { key: "{key}", selected: selected.clone(), revealed,
                                                on_toggle: move |_| {
                                                    let mut seen = revealed_media.write();
                                                    if !seen.remove(&key) { seen.insert(key); }
                                                },
                                                on_view: move |opener| open_image.call((index, false, opener))
                                            } }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if let Some(message) = error() { ErrorNotice { message } }
            if let Some(checked) = editor_allow_quotes {
                label { class: "composer-checkbox quote-permission",
                    input { r#type: "checkbox", checked, disabled: input_disabled,
                        onchange: move |event| {
                            let checked = event.checked();
                            quote_warning.set(!checked);
                            if let Some(id) = &quote_target {
                                state.update_edit(id, |session| {
                                    session.allow_quotes = Some(checked);
                                    session.allow_quotes_dirty = true;
                                });
                            } else {
                                allow_quotes.set(Some(checked));
                                allow_quotes_chosen.set(true);
                                invalidate_request.call(());
                            }
                        },
                    }
                    {Message::QuotePermission.text()}
                }
                if quote_warning_visible(quote_warning(), checked,
                    quote_settings.filter(|_| !(state.quote_settings_pending)() && !(state.quote_settings_failed)())
                        .map(|settings| settings.1)) {
                    div { class: "composer-direct-hint quote-warning", role: "status",
                        span { {Message::QuoteWarning.text()} }
                        button { class: "text-button", r#type: "button", disabled: (state.quote_notice_saving)(),
                            onclick: move |_| state.dismiss_quote_notice(),
                            {Message::QuoteWarningClose.text()}
                        }
                        if (state.quote_notice_error)() {
                            p { role: "alert", {Message::QuoteWarningSaveFailed.text()} }
                        }
                    }
                }
                if quote_warning() && !checked && (state.quote_settings_pending)() {
                    p { class: "composer-direct-hint", role: "status", {Message::QuoteSettingsLoading.text()} }
                }
            }
            if (state.quote_settings_failed)() {
                div { class: "composer-direct-hint", role: "status",
                    span { {Message::QuoteSettingsLoadFailed.text()} }
                    button { class: "text-button", r#type: "button",
                        onclick: move |_| state.refresh_quote_settings(),
                        {Message::QuoteSettingsRetry.text()}
                    }
                }
            }
            if !edit_active && display_scope.is_none() {
                p { class: "composer-direct-hint", role: "status", "{scope_message}" }
            }

            div { class: "composer-footer",
                div { class: "composer-tools",
                    if !edit_active {
                        label { class: if input_disabled || files.read().len() >= MAX_ATTACHMENTS { "file-picker disabled" } else { "file-picker" }, title: "이미지·동영상·오디오 첨부 · {bytes_label((state.max_upload_bytes)() as i64)}까지",
                            ImagePlus {}
                            span { class: "sr-only", "미디어 첨부" }
                            input { r#type: "file", accept: MEDIA_ACCEPT, multiple: true, aria_label: "미디어 첨부 · 파일당 {bytes_label((state.max_upload_bytes)() as i64)}까지", disabled: input_disabled || files.read().len() >= MAX_ATTACHMENTS,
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

                                    add_files(selected, files, error, invalidate_request, (state.max_upload_bytes)());
                                }
                            }
                        }

                        AttachmentActionButtons { actions: attachment_actions, disabled: input_disabled || files.read().len() >= MAX_ATTACHMENTS }
                    }

                    if reply_to.is_some() {
                        button { class: if reply.read().manual { "icon-button active" } else { "icon-button" },
                            r#type: "button", aria_label: "답글 수신자 직접 지정",
                            title: if reply.read().manual { format!("수신자 직접 지정 · {reply_mention_count}명") }
                                else { format!("본문 멘션 · {reply_mention_count}명 (자동)") },
                            aria_pressed: reply.read().manual, disabled: input_disabled,
                            onclick: move |_| {
                                reply.write().toggle(&mut text.write());
                                invalidate_request.call(());
                            },
                            Users {}
                        }
                    }

                    button { class: if editor_cw_open { "icon-button active" } else { "icon-button" }, r#type: "button", aria_label: "내용 경고", title: "내용 경고", aria_pressed: editor_cw_open, disabled: input_disabled,
                        onclick: move |_| toggle_cw.call(()),
                        EyeOff {}
                    }
                    if !edit_active {
                        button { class: if poll.read().is_some() { "icon-button active" } else { "icon-button" }, r#type: "button", title: "투표", aria_label: "투표 추가 또는 제거",
                            aria_pressed: poll.read().is_some(), disabled: input_disabled,
                            onclick: move |_| {
                                let next = poll.peek().is_none().then(|| PollDraft {
                                    choices: vec![String::new(), String::new()],
                                    ..Default::default()
                                });
                                poll.set(next);
                                error.set(None);
                                invalidate_request.call(());
                            },
                            ListChecks {}
                        }
                    }

                    ComposerEmojiPicker { disabled: input_disabled, on_pick: move |shortcode| pick.call((shortcode, None)) }
                    if modal_open.is_none() {
                        button { class: "icon-button", r#type: "button", title: "미리보기", aria_label: "미리보기",
                            aria_pressed: preview(), onclick: move |_| toggle_preview.call(()), PanelsTopLeft {} }
                    }
                }
                if let Some(session) = redraft_session.as_ref() {
                    if session.deleted {
                        small { class: "redraft-status", role: "status", "원글을 지웠어요 · 게시하면 새 글로 남아요" }
                    } else if session.deleting {
                        small { class: "redraft-status", role: "status", "원글을 지우는 중이에요 · 작성한 내용은 그대로예요" }
                    } else if session.ready() {
                        button { class: "text-button danger redraft-delete", r#type: "button", disabled: input_disabled,
                            onclick: move |_| confirm.set(Some(RedraftConfirm::Delete)),
                            Trash {} "먼저 지우기"
                        }
                    }
                    if let Some(message) = session.delete_error.as_ref() {
                        small { class: "redraft-delete-error", role: "alert", "{message}" }
                    }
                }
                div { class: "composer-submit",
                    if !edit_active {
                        VisibilityPicker { value: display_scope,
                            disabled: input_disabled
                                || (redraft_active
                                    && matches!(parent_visibility, Visibility::Followers | Visibility::Specified)),
                            limited: limited_visibility,
                            no_public: redraft_active && parent_visibility == Visibility::Home,
                            on_select: move |value| {
                                visibility.set(value);
                                visibility_chosen.set(true);
                                if replying
                                    && private_reply_scope_changed(parent_visibility, value)
                                {
                                    reply.write().discard_generated_prefix(&mut text.write());
                                }
                                invalidate_request.call(());
                            }
                        }
                    }
                    small { class: if count > 5000 { "character-count over" } else { "character-count" }, "{count} / 5,000" }
                    button { class: "button button-primary", r#type: "submit",
                        disabled: input_disabled || count > 5000 || if edit_active {
                            edit_conflict
                        } else {
                            display_scope.is_none()
                                || (replying && visibility() == Visibility::Specified && reply_mention_count == 0)
                                || (!reply.read().has_body(&text.read()) && !files.read().iter().any(|file| !file.unavailable()) && poll.read().is_none())
                        },
                        if edit_active {
                            if edit_saving {
                                LoaderCircle { class: "loading-icon" } {Message::EditSaving.text()}
                            } else {
                                {Message::RevisionSave.text()} Check {}
                            }
                        } else {
                            if redraft_active { "다시 쓰기" } else { "게시" } ArrowUp {}
                        }
                    }
                }
            }
            if crop_loading { p { class: "upload-progress", role: "status", {Message::CropOriginalLoading.text()} } }
        }
    };
    let confirm_dialog = confirm().map(|kind| {
        let (title, description, action) = match kind {
            RedraftConfirm::Publish => (
                "원글을 지우고 다시 쓸까요?",
                "게시하면 원글이 삭제되고 새 글이 남습니다.",
                "지우고 다시 쓰기",
            ),
            RedraftConfirm::Delete => (
                "원글을 먼저 지울까요?",
                "원글만 삭제하고 작성 중인 내용은 그대로 남겨 둡니다. 나중에 게시하면 새 글이 돼요.",
                "원글 지우기",
            ),
        };
        rsx! {
            DialogTitle { class: "redraft-confirm-title", "{title}" }
            DialogDescription { class: "redraft-confirm-description", "{description}" }
            div { class: "redraft-confirm-actions",
                button { class: "button", r#type: "button", autofocus: true,
                    onclick: move |_| cancel_confirm.call(()), "계속 작성"
                }
                button { class: "button button-primary", r#type: "button",
                    onclick: move |_| {
                        confirm.set(None);
                        match kind {
                            RedraftConfirm::Publish => publish.call(()),
                            RedraftConfirm::Delete => delete_now.call(()),
                        }
                        if modal_open.is_some_and(|open| *open.peek()) { refocus.call(()); }
                    },
                    "{action}"
                }
            }
        }
    });
    let confirming = confirm_dialog.is_some();
    let external_editor = (attachment_actions.active)().map(|invocation| {
        rsx! {
            AttachmentEditor { key: "{invocation.session}", actions: attachment_actions, invocation }
        }
    });
    let editor_open = external_editor.is_some();

    let viewer = image_viewer.read().as_ref().map(|gallery| {
        let index = gallery.index;
        let (url, alt) = &gallery.images[index];
        rsx! {
            ImageViewer { url: url.0.clone(), alt: alt.clone(), index, total: gallery.images.len(),
                on_step: move |step: isize| {
                    if let Some(gallery) = image_viewer.write().as_mut() {
                        if let Some(next) = gallery.index.checked_add_signed(step).filter(|i| *i < gallery.images.len()) {
                            gallery.index = next;
                        }
                    }
                },
                on_close: move |_| {
                    if let Some(gallery) = image_viewer.write().take() {
                        focus_image_opener(gallery.opener);
                    }
                }
            }
        }
    });
    let crop_editor = crop.editor(state, modal_open, (state.max_upload_bytes)());

    if let Some(mut open) = modal_open {
        rsx! {
            DialogRoot {
                open: open(),
                on_open_change: move |value| {
                    if value {
                        open.set(true);
                    } else if image_viewer.peek().is_some() || crop.is_open() {
                        // Escape belongs to the topmost native dialog.
                    } else if attachment_actions.active.peek().is_some() {
                        // The workbench can only be discarded through its explicit close prompt.
                    } else if confirm.peek().is_some() {
                        cancel_confirm.call(());
                    } else if !edit_saving {
                        if redraft_active {
                            state.close_redraft();
                        } else {
                            state.close_composer();
                        }
                    }
                },
                class: if confirming { "redraft-confirm-backdrop" } else if editor_open { "composer-dialog-backdrop attachment-editor-backdrop" } else { "composer-dialog-backdrop" },
                inert: (!open()).then_some(""),
                DialogContent { class: if confirming { "redraft-confirm" } else if editor_open { "attachment-editor-dialog" } else if preview() { "composer-dialog preview-open" } else { "composer-dialog" },
                    if let Some(warning) = confirm_dialog {
                        {warning}
                    } else if let Some(editor) = external_editor {
                        DialogDescription { class: "sr-only", "외부 편집기에서 완료한 그림을 작성 중인 글에 첨부합니다." }
                        {editor}
                    } else {
                        DialogDescription { class: "sr-only",
                            if edit_active { {Message::EditDescription.text()} }
                            else if redraft_active { "원글을 지우고 다시 씁니다. 닫아도 작성 중인 내용은 남아 있어요." }
                            else { "글과 첨부 파일을 게시합니다. 닫아도 작성 중인 내용은 남아 있어요." }
                        }
                        {content}
                        button { class: "icon-button composer-dialog-close", r#type: "button", aria_label: "작성창 닫기", title: "닫기 · Escape", disabled: edit_saving,
                            onclick: move |_| if redraft_active { state.close_redraft(); } else { state.close_composer(); }, X {} }
                        {viewer}
                        {crop_editor}
                    }
                }
            }
        }
    } else if let Some(editor) = external_editor {
        rsx! {
            DialogRoot {
                class: "composer-dialog-backdrop attachment-editor-backdrop",
                open: true,
                DialogContent { class: "attachment-editor-dialog",
                    DialogDescription { class: "sr-only", "외부 편집기에서 완료한 그림을 작성 중인 글에 첨부합니다." }
                    {editor}
                }
            }
        }
    } else {
        rsx! { {content} {viewer} {crop_editor} }
    }
}

/// The HTTP status of a server-function error, for revision/deletion conflicts.
fn server_status(err: &ServerFnError) -> Option<u16> {
    match err {
        ServerFnError::ServerError { code, .. } => Some(*code),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum RedraftConfirm {
    Publish,
    Delete,
}

#[component]
fn RedraftContext(session: RedraftSession, retry: EventHandler<()>) -> Element {
    let reveal = use_signal(|| false);
    let original = session.original;
    rsx! {
        section { class: "composer-reply-context redraft-context", aria_label: "다시 쓸 원글", tabindex: "0",
            div { class: "composer-reply-author",
                Avatar { account: original.author.clone() }
                span { strong { "{original.author.display_name}" } small { "@{original.author.handle()}" } }
                VisibilityIcon { value: original.visibility }
                small { class: if session.deleted { "redraft-badge deleted" } else { "redraft-badge" },
                    if session.deleted { "삭제됨 · 새 글로 남아요" } else { "원글 · 게시하면 교체돼요" }
                }
            }
            if session.loading {
                p { class: "redraft-hint", role: "status", "원글 내용을 불러오는 중이에요." }
            } else if let Some(message) = session.error.as_ref() {
                div { class: "redraft-error", role: "alert",
                    p { "{message}" }
                    button { class: "text-button", r#type: "button", onclick: move |_| retry.call(()), "다시 불러오기" }
                }
            } else if session.stale_seed {
                div { class: "redraft-error", role: "alert",
                    p { "원글이 다른 곳에서 바뀌었어요. 작성한 내용은 그대로 두고 원글 정보만 다시 불러옵니다." }
                    button { class: "text-button", r#type: "button", onclick: move |_| retry.call(()), "원글 정보 새로 고침" }
                }
            } else {
                if let Some(title) = original.cw.as_ref() {
                    ContentWarning { title: title.clone(), revealed: reveal }
                }
                if original.cw.is_none() || reveal() {
                    if !original.text.is_empty() || original.html.is_some() {
                        NoteBody {
                            text: original.text, is_mfm: original.is_mfm, body_emojis: original.body_emojis,
                            html_emojis: original.html_emojis, note_id: original.id.clone(), remote: original.author.host.is_some(),
                            html: original.html, author_host: original.author.host.clone(),
                            mfm_mention_urls: original.mfm_mention_urls,
                            mention_media: original.mention_media,
                            extension_properties: original.author.extension_properties,
                        }
                    }
                    if !original.attachments.is_empty() {
                        NoteAttachments { attachments: original.attachments }
                    }
                }
            }
        }
    }
}

#[component]
fn VisibilityPicker(
    #[props(!optional)] value: Option<Visibility>,
    disabled: bool,
    limited: bool,
    #[props(default)] no_public: bool,
    on_select: EventHandler<Visibility>,
) -> Element {
    let id = format!("composer-visibility-{}", current_scope_id().0);
    let scopes: &[Visibility] = if limited {
        if no_public {
            &[Visibility::Home]
        } else {
            &[Visibility::Public, Visibility::Home]
        }
    } else if no_public {
        &[
            Visibility::Home,
            Visibility::Followers,
            Visibility::Specified,
        ]
    } else {
        &[
            Visibility::Public,
            Visibility::Home,
            Visibility::Followers,
            Visibility::Specified,
        ]
    };
    let label = value.map_or("공개 범위 선택", visibility_label);

    rsx! {
        button { class: "visibility-picker-trigger", r#type: "button", disabled,
            title: "공개 범위", aria_label: "공개 범위 · {label}",
            "popovertarget": &id,
            if let Some(value) = value { VisibilityIcon { value } }
            span { "{label}" }
            if !disabled { ChevronDown {} }
        }
        if !disabled {
            div { class: "note-action-popover visibility-picker", id: &id, "popover": "auto",
                onmounted: { let id = id.clone(); move |_| mount_composer_popover(&id) },
                role: "group", aria_label: "공개 범위",
                for &scope in scopes {
                    button { key: "{visibility_label(scope)}",
                        class: "action-popover-option visibility-picker-option",
                        r#type: "button", aria_pressed: Some(scope) == value,
                        autofocus: scope == value.unwrap_or(scopes[0]),
                        "popovertarget": &id, "popovertargetaction": "hide",
                        onclick: move |_| on_select.call(scope),
                        VisibilityIcon { value: scope }
                        span { "{visibility_label(scope)}" }
                        if Some(scope) == value { Check {} }
                    }
                }
            }
        }
    }
}

#[component]
fn ReplyContext(note: Note) -> Element {
    let reveal = use_signal(|| false);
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
                        html_emojis: note.html_emojis, note_id: note.id.clone(), remote: note.author.host.is_some(),
                        html: note.html, author_host: note.author.host.clone(),
                        mfm_mention_urls: note.mfm_mention_urls,
                        mention_icons: note.mention_icons,
                        extension_properties: note.author.extension_properties,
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
                if !note.attachments.is_empty() {
                    NoteAttachments { attachments: note.attachments }
                }
            }
        }
    }
}

#[cfg(test)]
mod scope_tests {
    use super::{quote_default_scope, Visibility};

    #[test]
    fn quote_does_not_preselect_a_broader_audience() {
        assert_eq!(quote_default_scope(None), None);
        for scope in [Visibility::Followers, Visibility::Specified] {
            assert_eq!(quote_default_scope(Some(scope)), None);
        }
        for scope in [Visibility::Public, Visibility::Home] {
            assert_eq!(quote_default_scope(Some(scope)), Some(scope));
        }
    }

    #[test]
    fn explicit_quote_choices_survive_late_settings_and_notice_requires_uncheck() {
        use super::{quote_choice, quote_warning_visible};
        assert!(quote_choice(None, None));
        assert!(!quote_choice(None, Some(false)));
        assert!(quote_choice(Some(true), Some(false)));
        assert!(!quote_choice(Some(false), Some(true)));
        assert!(!quote_warning_visible(false, false, Some(false)));
        assert!(!quote_warning_visible(true, true, Some(false)));
        assert!(!quote_warning_visible(true, false, None));
        assert!(!quote_warning_visible(true, false, Some(true)));
        assert!(quote_warning_visible(true, false, Some(false)));
    }
}
