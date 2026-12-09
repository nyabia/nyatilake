use super::attachments::PendingFile;
use crate::models::{
    account::Account,
    compose::{PollDraft, RedraftSeed},
    note::{Note, Visibility},
};
use dioxus::prelude::*;

/// An open redraft of one of the viewer's own notes. The original stays
/// visible until the replacement is published (or explicitly deleted from
/// inside the composer). Kept in `AppState` so closing and reopening the
/// dialog cannot discard typed content or the seed request id.
#[derive(Clone, PartialEq)]
pub struct RedraftSession {
    pub original: Note,
    pub seed: Option<RedraftSeed>,
    pub loading: bool,
    pub error: Option<String>,
    pub deleted: bool,
    /// An early deletion is in flight; the receipt is applied by the
    /// `AppState`-owned task even if the composer unmounts first.
    pub deleting: bool,
    /// Failure of an early deletion, kept with the session so it survives a
    /// close and can be retried without losing the draft.
    pub delete_error: Option<String>,
    /// The server rejected a publish/delete because the original was edited
    /// elsewhere. Reopening refetches the seed (keeping the draft) so the next
    /// attempt carries the current revision.
    pub stale_seed: bool,
}

impl RedraftSession {
    pub fn ready(&self) -> bool {
        self.seed.is_some() && !self.loading && self.error.is_none()
    }

    pub fn request_id(&self) -> Option<&str> {
        self.seed
            .as_ref()
            .map(|seed| seed.input.request_id.as_str())
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct DraftState {
    pub(super) text: Signal<String>,
    pub(super) cw: Signal<String>,
    pub(super) cw_open: Signal<bool>,
    pub(in crate::ui) visibility: Signal<Visibility>,
    pub(super) visibility_chosen: Signal<bool>,
    pub(in crate::ui) allow_quotes: Signal<Option<bool>>,
    pub(in crate::ui) allow_quotes_chosen: Signal<bool>,
    pub(super) files: Signal<Vec<PendingFile>>,
    pub(super) poll: Signal<Option<PollDraft>>,
    pub(in crate::ui) request_id: Signal<Option<String>>,
    pub(super) owner: Signal<Option<String>>,
    pub(super) generation: Signal<u64>,
    pub(super) reply: Signal<ReplyDraft>,
    /// Quote context retained when a failed inline quote is reopened in the modal.
    pub(super) restored_quote: Signal<Option<String>>,
    /// Attachments added while redrafting must not invalidate the seed request
    /// id: the server ties replay and early deletion to that exact value.
    pub(crate) redraft: Signal<bool>,
}

#[derive(Default)]
pub struct DraftValues {
    text: String,
    cw: String,
    cw_open: bool,
    visibility: Visibility,
    visibility_chosen: bool,
    allow_quotes: Option<bool>,
    allow_quotes_chosen: bool,
    pub(super) files: Vec<PendingFile>,
    poll: Option<PollDraft>,
    request_id: Option<String>,
    reply: ReplyDraft,
}

impl DraftValues {
    pub fn has_content(&self) -> bool {
        !self.text.is_empty()
            || !self.cw.is_empty()
            || self.cw_open
            || self.allow_quotes.is_some()
            || !self.files.is_empty()
            || self.poll.is_some()
            || self.reply.manual
            || self.visibility_chosen
    }

    /// Replaces the request id without touching the writing (redraft revision
    /// refresh).
    pub fn adopt_request_id(&mut self, request_id: String) {
        self.request_id = Some(request_id);
    }

    /// Follows a changed original only where the writer did not override the
    /// seed value.
    pub fn adopt_seed_metadata(
        &mut self,
        old_visibility: Visibility,
        old_allow_quotes: Option<bool>,
        visibility: Visibility,
        allow_quotes: Option<bool>,
    ) {
        if self.visibility == old_visibility {
            self.visibility = visibility;
        }
        if !self.allow_quotes_chosen && self.allow_quotes == old_allow_quotes {
            self.allow_quotes = allow_quotes;
        }
    }

    pub fn from_seed(seed: &RedraftSeed) -> Self {
        let input = &seed.input;
        Self {
            text: input.text.clone(),
            cw: input.cw.clone().unwrap_or_default(),
            cw_open: input.cw.is_some(),
            visibility: input.visibility,
            visibility_chosen: false,
            allow_quotes: input.allow_quotes,
            allow_quotes_chosen: false,
            files: seed
                .attachments
                .iter()
                .cloned()
                .map(PendingFile::stored)
                .collect(),
            poll: input.poll.clone(),
            request_id: Some(input.request_id.clone()),
            reply: ReplyDraft::default(),
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct ReplyDraft {
    sender: String,
    local_domain: String,
    prefix: String,
    pub(super) manual: bool,
    pub(super) input: String,
    pub(super) focus_end: bool,
}

impl ReplyDraft {
    fn for_note(note: &Note, account: &Account) -> Self {
        let author = note.author.handle().to_ascii_lowercase();
        let viewer = account.handle().to_ascii_lowercase();
        let mut handles = Vec::new();
        let mut prefix = String::new();
        for handle in std::iter::once(&author).chain(&note.body_mention_handles) {
            if handle == &viewer
                || handles.contains(handle)
                || !nyatilake_mfm::is_valid_acct(handle)
                || (note.visibility == Visibility::Specified
                    && handle != &author
                    && !note
                        .recipient_handles
                        .iter()
                        .any(|member| member.eq_ignore_ascii_case(handle)))
            {
                continue;
            }
            if handles.len() == 32 || prefix.len() + handle.len() + 2 > 4_500 {
                break;
            }
            handles.push(handle.clone());
            prefix.push('@');
            prefix.push_str(handle);
            prefix.push(' ');
        }
        Self {
            focus_end: !prefix.is_empty(),
            sender: viewer,
            local_domain: super::super::local_domain(),
            prefix,
            ..Self::default()
        }
    }

    fn manual_override(&self) -> Option<Vec<String>> {
        self.manual.then(|| {
            self.input
                .split(|ch: char| ch == ',' || ch.is_whitespace())
                .filter(|handle| !handle.is_empty())
                .map(str::to_owned)
                .collect()
        })
    }

    pub(super) fn manual_recipient_fields(
        &self,
        visibility: Visibility,
    ) -> Option<(Vec<String>, Option<Vec<String>>)> {
        let Some(handles) = self.manual_override() else {
            return Some((Vec::new(), None));
        };
        if visibility != Visibility::Specified {
            return Some((Vec::new(), Some(handles)));
        }

        // An old server ignores the new field and can fall back to the original participants.
        if !handles
            .iter()
            .any(|handle| nyatilake_mfm::is_valid_acct(self.handle_key(handle)))
        {
            return None;
        }
        Some((handles, None))
    }

    fn handle_key<'a>(&self, handle: &'a str) -> &'a str {
        let token = handle.trim_start_matches('@');
        token
            .split_once('@')
            .filter(|(_, host)| host.eq_ignore_ascii_case(&self.local_domain))
            .map_or(token, |(name, _)| name)
    }

    pub(super) fn recipients(&self, text: &str, visibility: Visibility) -> Vec<String> {
        let mut handles = self
            .manual_override()
            .unwrap_or_else(|| crate::models::mentions::reply_text_handles(text));
        handles.retain_mut(|handle| {
            let token = self.handle_key(handle);
            if !nyatilake_mfm::is_valid_acct(token)
                || (visibility != Visibility::Specified && token.eq_ignore_ascii_case(&self.sender))
            {
                return false;
            }
            *handle = token.to_ascii_lowercase();
            true
        });
        handles.sort_unstable();
        handles.dedup();
        handles
    }

    pub(super) fn discard_generated_prefix(&mut self, text: &mut String) {
        if !self.prefix.is_empty() && text.starts_with(&self.prefix) {
            text.drain(..self.prefix.len());
        }
        self.prefix.clear();
    }

    pub(super) fn has_body(&self, text: &str) -> bool {
        !text
            .strip_prefix(&self.prefix)
            .unwrap_or(text)
            .trim()
            .is_empty()
    }

    pub(super) fn toggle(&mut self, text: &mut String, visibility: Visibility) {
        if !self.manual {
            let live = self.recipients(text, visibility);
            self.input.clear();
            for handle in live {
                if !self.input.is_empty() {
                    self.input.push(' ');
                }
                self.input.push('@');
                self.input.push_str(&handle);
            }
            if !self.prefix.is_empty() && text.starts_with(&self.prefix) {
                text.replace_range(..self.prefix.len(), "");
            }
        }
        self.manual = !self.manual;
    }
}

impl DraftState {
    pub(super) fn occupied(self) -> bool {
        !self.text.read().is_empty()
            || *self.cw_open.read()
            || !self.cw.read().is_empty()
            || !self.files.read().is_empty()
            || self.poll.read().is_some()
            || self.reply.read().manual
            || *self.visibility_chosen.read()
            || self.allow_quotes.read().is_some()
            || self.restored_quote.read().is_some()
    }

    pub(super) fn restore_publication(
        mut self,
        input: crate::models::compose::CreateNote,
        files: Vec<PendingFile>,
        reply: ReplyDraft,
        owner: String,
    ) {
        let visibility = input.visibility;
        let values = DraftValues {
            text: input.text,
            cw_open: input.cw.is_some(),
            cw: input.cw.unwrap_or_default(),
            visibility,
            visibility_chosen: true,
            allow_quotes: input.allow_quotes,
            files,
            allow_quotes_chosen: input.allow_quotes.is_some(),
            poll: input.poll,
            request_id: Some(input.request_id),
            reply,
        };
        self.load(Some(values), visibility, Some(owner));
        self.restored_quote.set(input.quote_id);
    }

    pub fn clear(mut self) {
        self.redraft.set(false);
        self.load(None, Visibility::Public, None);
    }

    pub(in crate::ui) fn adopt_default(mut self, scope: Visibility, bootstrap: bool) {
        if !*self.visibility_chosen.peek()
            && (bootstrap
                || (self.text.peek().is_empty()
                    && !*self.cw_open.peek()
                    && self.cw.peek().is_empty()
                    && self.files.peek().is_empty()
                    && self.poll.peek().is_none()
                    && self.allow_quotes.peek().is_none()
                    && self.request_id.peek().is_none()))
            && *self.visibility.peek() != scope
        {
            self.visibility.set(scope);
        }
    }

    pub fn load_reply(self, values: Option<DraftValues>, note: &Note, account: &Account) {
        let values = values.unwrap_or_else(|| {
            let reply = ReplyDraft::for_note(note, account);
            DraftValues {
                text: reply.prefix.clone(),
                reply,
                visibility: note.visibility,
                ..Default::default()
            }
        });
        self.load(Some(values), note.visibility, Some(account.id.clone()));
    }

    pub fn load(
        mut self,
        values: Option<DraftValues>,
        visibility: Visibility,
        owner: Option<String>,
    ) {
        self.generation += 1;
        let values = values.unwrap_or_else(|| DraftValues {
            visibility,
            ..Default::default()
        });
        self.restored_quote.set(None);
        self.text.set(values.text);
        self.cw.set(values.cw);
        self.cw_open.set(values.cw_open);
        self.visibility.set(values.visibility);
        self.visibility_chosen.set(values.visibility_chosen);
        self.allow_quotes.set(values.allow_quotes);
        self.allow_quotes_chosen.set(values.allow_quotes_chosen);
        self.files.set(values.files);
        self.poll.set(values.poll);
        self.request_id.set(values.request_id);
        self.reply.set(values.reply);
        self.owner.set(owner);
    }

    pub fn snapshot(self) -> DraftValues {
        let mut reply = self.reply.peek().clone();
        reply.focus_end = false;
        DraftValues {
            text: self.text.peek().clone(),
            cw: self.cw.peek().clone(),
            cw_open: *self.cw_open.peek(),
            visibility: *self.visibility.peek(),
            visibility_chosen: *self.visibility_chosen.peek(),
            allow_quotes: *self.allow_quotes.peek(),
            allow_quotes_chosen: *self.allow_quotes_chosen.peek(),
            files: self.files.peek().clone(),
            poll: self.poll.peek().clone(),
            request_id: self.request_id.peek().clone(),
            reply,
        }
    }

    pub fn new(visibility: Visibility) -> Self {
        Self {
            text: Signal::new(String::new()),
            cw: Signal::new(String::new()),
            cw_open: Signal::new(false),
            visibility: Signal::new(visibility),
            visibility_chosen: Signal::new(false),
            allow_quotes: Signal::new(None),
            allow_quotes_chosen: Signal::new(false),
            files: Signal::new(Vec::new()),
            poll: Signal::new(None),
            request_id: Signal::new(None),
            owner: Signal::new(None),
            generation: Signal::new(0),
            reply: Signal::new(ReplyDraft::default()),
            restored_quote: Signal::new(None),
            redraft: Signal::new(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DraftValues, ReplyDraft};
    use crate::models::note::Visibility;

    #[test]
    fn audience_only_draft_is_kept() {
        assert!(!DraftValues::default().has_content());
        assert!(DraftValues {
            visibility_chosen: true,
            ..Default::default()
        }
        .has_content());
    }

    #[test]
    fn explicit_redraft_quote_choice_survives_seed_refresh() {
        let mut untouched = DraftValues {
            allow_quotes: Some(false),
            ..Default::default()
        };
        untouched.adopt_seed_metadata(
            Visibility::Public,
            Some(false),
            Visibility::Home,
            Some(true),
        );
        assert_eq!(untouched.allow_quotes, Some(true));

        let mut chosen = DraftValues {
            allow_quotes: Some(false),
            allow_quotes_chosen: true,
            ..Default::default()
        };
        chosen.adopt_seed_metadata(
            Visibility::Public,
            Some(false),
            Visibility::Home,
            Some(true),
        );
        assert_eq!(chosen.allow_quotes, Some(false));
    }

    #[test]
    fn changing_auto_mentions_and_manual_overrides_never_restores_deleted_recipients() {
        let mut draft = ReplyDraft {
            prefix: "@writer @old@peer.example ".into(),
            sender: "me".into(),
            local_domain: "lake.example".into(),
            ..ReplyDraft::default()
        };
        assert_eq!(
            draft.recipients(&draft.prefix, Visibility::Home),
            ["old@peer.example", "writer"]
        );

        let mut text = "@writer @new @me@lake.example 안녕하세요".to_owned();
        assert_eq!(draft.recipients(&text, Visibility::Home), ["new", "writer"]);
        assert!(draft.manual_override().is_none());
        draft.toggle(&mut text, Visibility::Home);
        assert_eq!(draft.input, "@new @writer");
        assert_eq!(text, "@writer @new @me@lake.example 안녕하세요");

        draft.input = "@manual".into();
        text = "다른 문장 @typed".into();
        assert_eq!(draft.recipients(&text, Visibility::Home), ["manual"]);
        assert_eq!(draft.manual_override().unwrap(), ["@manual"]);
        draft.toggle(&mut text, Visibility::Home);
        assert_eq!(draft.recipients(&text, Visibility::Home), ["typed"]);
        assert!(draft.manual_override().is_none());

        let mut text = format!("{}안녕하세요", draft.prefix);
        draft.toggle(&mut text, Visibility::Home);
        assert_eq!(text, "안녕하세요");
        draft.toggle(&mut text, Visibility::Home);
        assert!(draft.recipients(&text, Visibility::Home).is_empty());
    }

    #[test]
    fn manual_direct_replies_use_only_nonempty_legacy_recipient_field() {
        let mut draft = ReplyDraft {
            sender: "me".into(),
            local_domain: "lake.example".into(),
            manual: true,
            ..ReplyDraft::default()
        };
        for invalid in ["", "not!valid"] {
            draft.input = invalid.into();
            assert_eq!(draft.manual_recipient_fields(Visibility::Specified), None);
        }
        assert_eq!(
            draft.manual_recipient_fields(Visibility::Home),
            Some((Vec::new(), Some(vec!["not!valid".into()]))),
        );
        draft.input = "@other@peer.example, not!valid".into();
        assert_eq!(
            draft.manual_recipient_fields(Visibility::Specified),
            Some((vec!["@other@peer.example".into(), "not!valid".into()], None)),
        );
        draft.input.clear();
        assert_eq!(
            draft.manual_recipient_fields(Visibility::Public),
            Some((Vec::new(), Some(Vec::new()))),
        );
        draft.manual = false;
        assert_eq!(
            draft.manual_recipient_fields(Visibility::Specified),
            Some((Vec::new(), None)),
        );
    }

    #[test]
    fn specified_reply_keeps_own_handle_when_switching_to_manual_recipients() {
        let mut draft = ReplyDraft {
            sender: "me".into(),
            local_domain: "lake.example".into(),
            ..ReplyDraft::default()
        };
        let mut text = String::from("내게 보내는 답글 @ME@LAKE.EXAMPLE");
        assert_eq!(draft.recipients(&text, Visibility::Specified), ["me"]);
        draft.toggle(&mut text, Visibility::Specified);
        assert_eq!(draft.input, "@me");
        assert_eq!(
            draft.manual_recipient_fields(Visibility::Specified),
            Some((vec!["@me".into()], None)),
        );
    }
}
