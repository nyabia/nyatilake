use super::{
    areas::InlineComposer,
    composer::publishing::{use_publication_origin, use_publish_feed, TransferStatus},
    i18n::{view_reply_count, Message},
    note_navigation::{profile_link, use_note_link, CardPress, Column, NoteLink, NotePlacement},
    shared::*,
    AppState, Route,
};
mod note_menu;
mod notification_stream;
mod reaction_people;
use crate::{
    api,
    models::{
        account::Account,
        feed::FeedKind,
        note::{Note, ReplyParentBody, Visibility},
        notifications::{Notification, NotificationBody, NotificationNote, NotificationPage},
    },
};
use dioxus::core::current_scope_id;
use dioxus::prelude::Link;
use dioxus::prelude::*;
use lucide_dioxus::*;
pub(super) use note_menu::NoteMenu;
use note_menu::NoteMenuItem;
use notification_stream::{use_stream, use_viewport, Load, Stream, Viewport};
pub(super) use reaction_people::{reaction_people_id, ReactionPeople};
use std::{cell::Cell, rc::Rc};

#[component]
pub fn NoteCard(
    note: Note,
    #[props(default)] expanded: bool,
    #[props(default)] timeline: bool,
    #[props(default)] global: bool,
    #[props(default)] thread_card: bool,
) -> Element {
    let state = use_context::<AppState>();
    use_note_snapshots([
        Some(note.id.as_str()),
        note.renote_target
            .as_deref()
            .map(|original| original.id.as_str()),
    ]);
    // Thread/profile results can beat the create response too. Never correlate by body.
    if let Some(key) = state.matching_publication(&note) {
        let saved = note.clone();
        spawn(async move { state.publish_succeeded(key, saved, true) });
    }
    if state.deleted_notes.read().contains(&note.id) {
        return rsx! { div { class: "deleted-note", "삭제된 글입니다." } };
    }
    let timeline_entry = timeline.then(|| note.id.clone());
    if !note.pure_renote {
        return rsx! { InteractiveNoteCard { key: "{note.id}", note, expanded, timeline_entry, global, thread_card } };
    }
    let Some(original) = available_renote_target(&note, state).cloned() else {
        return rsx! { UnavailableRenote { actor: note.author } };
    };
    rsx! { InteractiveNoteCard { key: "{original.id}", note: original, expanded, renote_actor: note.author, timeline_entry, global, thread_card } }
}

enum RenoteAction {
    Create(Visibility),
    Undo(String),
    Repeat(String),
}

#[component]
fn InteractiveNoteCard(
    note: Note,
    expanded: bool,
    renote_actor: Option<Account>,
    timeline_entry: Option<String>,
    global: bool,
    thread_card: bool,
) -> Element {
    let state = use_context::<AppState>();
    let overlay = state
        .changed_notes
        .read()
        .get(&note.id)
        .filter(|updated| !global || updated.visibility == Visibility::Public)
        .cloned();
    let note = if let Some(mut updated) = overlay {
        // Never restore a removed parent or reveal the body behind either snapshot's warning.
        updated.reply_parent =
            note.reply_parent
                .zip(updated.reply_parent)
                .and_then(|(listed, fresh)| {
                    if listed.id != fresh.id || listed.visibility != fresh.visibility {
                        None
                    } else if matches!(listed.body, ReplyParentBody::Warning(_)) {
                        Some(listed)
                    } else {
                        Some(fresh)
                    }
                });
        // Generic lookups can contain context outside the global feed's scope.
        if global {
            updated.renote = note.renote;
            updated.reply_to = note.reply_to;
            updated.reply_to_handle = note.reply_to_handle;
        }
        updated
    } else {
        note
    };

    use_visible_note(state, note.id.clone());

    let reveal = use_signal(|| expanded);
    let mut reply_trigger = use_signal(|| None::<Rc<MountedData>>);
    let mut quoting = use_signal(|| false);
    let mut deleting = use_signal(|| false);
    let mut deleted = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);

    let signed_in = (state.account)().is_some();
    let interactive = (state.interactive)();
    let people = reaction_people_id(&note);
    let can_react = interactive && signed_in && note.visibility != Visibility::Specified;
    let id = note.id.clone();
    let app_card = try_use_context::<NotePlacement>().is_some();
    let origin = use_publication_origin();
    let (_, open_note) = use_note_link(id.clone(), note.public_id.clone());
    let renote_popup_id = format!("renote-scope-{}", current_scope_id().0);
    let remote_quote = note.author.host.is_some();
    let card_quote = note.is_mine || note.allow_quotes;
    let home_original = note.visibility == Visibility::Home;
    let actionable =
        (note.visibility.supports_quotes() && !note.pure_renote).then_some(note.visibility);
    let shared = note.my_renote_id.is_some();
    let quote_available = actionable.is_some();
    let home_option = actionable.is_some() && !shared;
    let repeat_id = note.my_renote_id.clone().filter(|_| actionable.is_some());
    let has_share_option = home_option || repeat_id.is_some();
    // Both composer actions require the viewer's own local, non-pure-renote note.
    let can_revise =
        note.is_mine && !note.pure_renote && note.author.host.is_none() && signed_in && interactive;

    let share_note = note.clone();
    let share = use_callback(move |action: RenoteAction| {
        if busy() {
            return;
        }
        let note = share_note.clone();
        busy.set(true);
        error.set(None);
        spawn(async move {
            let result = match action {
                RenoteAction::Create(scope) => api::notes::renote(
                    note.id.clone(),
                    scope,
                    uuid::Uuid::new_v4().to_string(),
                    None,
                )
                .await
                .map(Some),
                RenoteAction::Undo(id) => api::notes::delete_note(id).await.map(|_| None),
                RenoteAction::Repeat(id) => api::notes::renote(
                    note.id.clone(),
                    note.visibility,
                    uuid::Uuid::new_v4().to_string(),
                    Some(id),
                )
                .await
                .map(Some),
            };
            match result {
                Ok(id) => {
                    let mut note = state
                        .changed_notes
                        .peek()
                        .get(&note.id)
                        .cloned()
                        .unwrap_or(note);
                    note.my_renote_id = id;
                    state.note_changed(note);
                    state.refresh();
                }
                Err(err) => error.set(Some(err.to_string())),
            }
            busy.set(false);
        });
    });

    let bookmark_note = note.clone();
    let folder_note = note.clone();
    let bookmark =
        use_callback(move |()| state.bookmark_actions.toggle(state, bookmark_note.clone()));

    let react_id = id.clone();
    let react = use_callback(move |emoji: Option<String>| {
        if busy() {
            return;
        }
        busy.set(true);
        error.set(None);
        let id = react_id.clone();
        spawn(async move {
            match api::notes::set_reaction(id, emoji).await {
                Ok(note) => state.note_changed(note),
                Err(err) => error.set(Some(err.to_string())),
            }
            busy.set(false);
        });
    });

    let mut press = use_signal(CardPress::default);
    if deleted() || state.deleted_notes.read().contains(&id) {
        return rsx! { div { class: "deleted-note", "삭제된 글입니다." } };
    }
    let tab_index = if timeline_entry.is_some() {
        Some("0")
    } else {
        (app_card && !expanded).then_some("-1")
    };

    rsx! {
        article { class: if app_card && !expanded { "note-card app-note-card" } else { "note-card" }, "data-note-id": "{note.id}",
            "data-timeline-entry": timeline_entry, tabindex: tab_index,
            onpointerdown: move |event| press.set(CardPress::start(&event)),
            onclick: move |event| {
                if app_card && !expanded && press.peek().opens_note(&event) { open_note.call(event); }
            },
            if let Some(actor) = renote_actor { RenoteAttribution { actor } }
            if !thread_card {
                if let Some(parent) = &note.reply_parent { ReplyParentContext { note: parent.clone() } }
            }
            NoteHeading { id: note.id.clone(), author: note.author.clone(), public_id: note.public_id.clone(), created_at: note.created_at.clone(), edited: note.edited, visibility: note.visibility, source_url: note.source_url.clone(), site: note.source_site.clone(), detailed: expanded }
            if !note.recipient_handles.is_empty() {
                small {class:"reply-context","수신자 " {note.recipient_handles.iter().map(|h|format!("@{h}")).collect::<Vec<_>>().join(", ")}}
            }

            {note_contents(&note, reveal, !expanded)}

            if let Some(id) = &people {
                ReactionPeople { id: id.clone(), note_id: note.id.clone(), reactions: note.reactions.clone(), interactive,
                    busy: busy(), on_react: can_react.then_some(react) }
            }

            div { class: "note-actions",
                if signed_in || note.visibility != Visibility::Specified {
                    div { class: "note-reply-actions",
                        if signed_in {
                            {let parent = note.clone(); let label = Message::NoteActionReply.text(); rsx! {
                                button { class: "note-action", r#type: "button", title: &label, aria_label: &label,
                                    "data-note-shortcut": "reply",
                                    disabled: !interactive, aria_haspopup: "dialog",
                                    onmounted: move |event| reply_trigger.set(Some(event.data())),
                                    onclick: move |_| state.open_composer(Some(parent.clone()), reply_trigger.peek().clone(), origin.clone()), Reply {} }
                            }}
                        } else {
                            {let label = Message::NoteActionLoginToReply.text(); rsx! {
                                Link { to: Route::Login {}, class: "note-action", title: &label, aria_label: &label, Reply {} }
                            }}
                        }
                        if note.reply_count > 0 {
                            {let label = view_reply_count(note.reply_count); rsx! {
                                NoteLink { id: note.id.clone(), public_id: note.public_id.clone(), class: "note-reply-count", title: label.clone(), aria_label: label, "{note.reply_count}" }
                            }}
                        }
                    }
                }

                if signed_in && (actionable.is_some() || shared || quote_available) {
                    div { class: "renote-actions", role: "group", aria_label: Message::NoteActionShare.text(),
                        if actionable.is_some() || shared {
                            NoteAction { class_name: if shared { "note-action active" } else { "note-action" },
                                label: (match (shared, home_original) {
                                    (true, _) => Message::NoteActionRenoteUndo,
                                    (false, true) => Message::NoteActionRenoteHome,
                                    (false, false) => Message::NoteActionRenotePublic,
                                }).text(),
                                disabled: !interactive || busy(),
                                onclick: {
                                    let existing = note.my_renote_id.clone();
                                    move |_| {
                                        if let Some(id) = &existing {
                                            share.call(RenoteAction::Undo(id.clone()));
                                        } else if let Some(scope) = actionable {
                                            share.call(RenoteAction::Create(scope));
                                        }
                                    }
                                }, Repeat2 {} }
                        }
                        if has_share_option || quote_available {
                            NoteAction { class_name: "note-action renote-scope-trigger",
                                label: (if quote_available { Message::NoteActionRenoteQuoteOptions } else { Message::NoteActionRenoteOptions }).text(),
                                disabled: !interactive || (busy() && !quote_available), popup: renote_popup_id.clone(), shortcut: "renote",
                                aria_controls: &renote_popup_id, ChevronDown {} }
                            ActionPopover { id: renote_popup_id.clone(), class_name: "renote-scope-popover",
                                label: (if quote_available { Message::NoteActionRenoteQuote } else { Message::NoteActionRenote }).text(),
                                if home_option {
                                    NoteMenuItem { label: Message::NoteActionRenoteHome.text(), action: "renote-home", autofocus: !busy(),
                                        disabled: busy(), popup: renote_popup_id.clone(), popup_action: "hide",
                                        onclick: move |_| share.call(RenoteAction::Create(Visibility::Home)), House {} }
                                }
                                if let Some(id) = repeat_id {
                                    NoteMenuItem { label: Message::NoteActionRenoteRepeat.text(), action: "renote-repeat", autofocus: !busy(),
                                        disabled: busy(), popup: renote_popup_id.clone(), popup_action: "hide",
                                        onclick: move |_| share.call(RenoteAction::Repeat(id.clone())), Repeat2 {} }
                                }
                                if quote_available {
                                    NoteMenuItem {
                                        label: (if remote_quote { Message::NoteActionQuoteRemote }
                                            else if card_quote { Message::NoteActionQuote } else { Message::NoteActionQuoteLink }).text(),
                                        action: "renote-quote", autofocus: !has_share_option || busy(), aria_expanded: quoting(),
                                        popup: renote_popup_id.clone(), popup_action: "hide", onclick: move |_| quoting.toggle(),
                                        if remote_quote || card_quote { MessageCircle {} } else { ExternalLink {} }
                                    }
                                }
                            }
                        }
                    }
                }
                if signed_in && note.visibility != Visibility::Specified {
                    ReactionPicker { interactive, busy: busy(), on_pick: move |value| react.call(Some(value)) }
                }
                div { class: "note-secondary-actions",
                    if signed_in {
                        NoteAction {
                            class_name: "note-action note-bookmark",
                            label: if note.bookmarked { Message::NoteActionUnbookmark.text() } else { Message::NoteActionBookmark.text() },
                            aria_pressed: note.bookmarked, disabled: !interactive || busy() || (state.bookmark_actions.pending)(),
                            onclick: move |_| bookmark.call(()), Bookmark {}
                        }
                    }
                    NoteMenu { note_id: note.id.clone(), public_id: note.public_id.clone(), source_url: note.source_url.clone(), interactive,
                        remote_author: note.author.host.is_some(), visibility: note.visibility,
                        on_folders: signed_in.then(|| EventHandler::new(move |trigger| state.bookmark_actions.file_note(Rc::new(folder_note.clone()), trigger))),
                        reaction_people: people,
                        on_delete: note.is_mine.then(|| EventHandler::new(move |_| deleting.set(true))),
                        owned_note: can_revise.then(|| note.clone()) }
                }
            }

            if signed_in && interactive && quote_available && quoting() {
                InlineComposer { quote_id: note.id.clone(), quote_label: if remote_quote {
                    format!("{} 님의 글 인용 또는 원문 링크 공유", note.author.display_name)
                } else if card_quote {
                    format!("{} 님의 글 인용", note.author.display_name)
                } else {
                    format!("{} 님의 원문 링크 공유", note.author.display_name)
                }, on_queued: move |_| quoting.set(false) }
                button { class: "text-button", onclick: move |_| quoting.set(false), "작성 취소" }
            }
            if deleting() {
                div { class: "inline-confirm", span { "이 글을 삭제할까요?" }
                    button { class: "text-button", disabled: busy(), onclick: move |_| deleting.set(false), "취소" }
                    button { class: "text-button danger", disabled: busy(), onclick: move |_| {
                        let id = id.clone(); busy.set(true);
                        spawn(async move { match api::notes::delete_note(id.clone()).await { Ok(()) => { deleted.set(true); state.notes_deleted([id]); state.refresh(); }, Err(err) => error.set(Some(err.to_string())) } busy.set(false); });
                    }, "삭제" }
                }
            }
            if let Some(message) = error() { ErrorNotice { message } }
        }
    }
}

fn note_contents(note: &Note, reveal: Signal<bool>, fold_tall: bool) -> Element {
    rsx! {
        if let Some(cw) = &note.cw {
            ContentWarning { title: cw.clone(), revealed: reveal }
        }
        if note.cw.is_none() || reveal() {
            if let Some(title) = &note.title { strong { "{title}" } }
            if !note.text.is_empty() || note.html.is_some() {
                NoteBody {
                    note_id: note.id.clone(), remote: note.author.host.is_some(),
                    text: note.text.clone(), is_mfm: note.is_mfm, body_emojis: note.body_emojis.clone(),
                    html_emojis: note.html_emojis.clone(), html: note.html.clone(),
                    embeds: true, author_host: note.author.host.clone(), fold_tall,
                    mfm_mention_urls: note.mfm_mention_urls.clone(),
                    mention_media: note.mention_media.clone(),
                    extension_properties: note.author.extension_properties.clone(),
                    link_card: note.link_card.clone(),
                }
            }
            if let Some(poll) = &note.poll { NotePollView { key: "{note.id}", note_id: note.id.clone(), remote: note.author.host.is_some(), poll: poll.clone() } }
            if note.text.is_empty() && note.html.is_none() && note.title.is_none() && note.poll.is_none() && !note.has_renote && note.attachments.is_empty() {
                span { "본문이 없는 글" }
            }
            if note.has_renote { SharedNote { preview: note.renote.clone() } }
            if !note.attachments.is_empty() {
                NoteAttachments { attachments: note.attachments.clone() }
            }
        }
    }
}

#[derive(Clone, PartialEq, Props)]
struct NoteActionProps {
    #[props(into)]
    label: String,
    #[props(into, default = "note-action".to_string())]
    class_name: String,
    popup: Option<String>,
    shortcut: Option<&'static str>,
    onclick: Option<EventHandler<MouseEvent>>,
    #[props(extends = GlobalAttributes)]
    #[props(extends = button)]
    attributes: Vec<Attribute>,
    children: Element,
}

#[component]
fn NoteAction(props: NoteActionProps) -> Element {
    rsx! {
        button { class: props.class_name, r#type: "button", title: &props.label, aria_label: &props.label,
            "popovertarget": props.popup,
            "data-note-shortcut": props.shortcut,
            onclick: move |event| { if let Some(handler) = props.onclick { handler.call(event); } },
            ..props.attributes,
            {props.children}
        }
    }
}

#[component]
fn ActionPopover(
    id: String,
    #[props(into)] label: String,
    #[props(default, into)] class_name: String,
    on_toggle: Option<EventHandler<ToggleEvent>>,
    children: Element,
) -> Element {
    let heading_id = format!("{id}-heading");
    rsx! {
        div { class: "note-action-popover {class_name}", id, "popover": "auto", role: "group", aria_labelledby: &heading_id,
            ontoggle: move |event| { if let Some(handler) = on_toggle { handler.call(event); } },
            div { class: "action-popover-heading", id: heading_id, "{label}" }
            {children}
        }
    }
}

#[component]
fn ReactionPicker(interactive: bool, busy: bool, on_pick: EventHandler<String>) -> Element {
    let mut open = use_signal(|| false);
    let id = format!("reaction-picker-{}", current_scope_id().0);
    rsx! {
        NoteAction { label: Message::ReactionAdd.text(), disabled: !interactive, popup: id.clone(), shortcut: "reaction", FaceSlightlySmilingPlus {} }
        ActionPopover { id: id.clone(), class_name: "emoji-picker-popover", label: Message::ReactionChoose.text(), on_toggle: move |event| {
                open.set(popover_open(event));
            },
            if open() {
                EmojiCatalog { popup: id, disabled: busy, on_pick, focus_search: true }
            }
        }
    }
}

// Only the current page and its two neighbours retain DOM nodes. The first
// page is also retained as an anchor, so reopening it cannot move its cursor.
// Cursor/height metadata lets a reader return to older positions without keeping
// an ever-growing copy of the timeline in the browser.
#[derive(Clone, PartialEq)]
struct PageSlot {
    before: Option<String>,
    next: Option<String>,
    notes: Option<Vec<Note>>,
    height_px: f64,
    loading: bool,
    error: Option<(FeedRead, String)>,
    visited: bool,
    version: (u64, u64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FeedRead {
    history: u64,
    head: Option<u64>,
}

impl PageSlot {
    fn new(before: Option<String>) -> Self {
        Self {
            before,
            next: None,
            notes: None,
            height_px: 1500.0,
            loading: false,
            error: None,
            visited: false,
            version: (0, 0),
        }
    }

    fn requested_read(&self, version: (u64, u64), latest: bool) -> Option<FeedRead> {
        let read = FeedRead {
            history: version.0,
            head: latest.then_some(version.1),
        };
        (!self.loading
            && (self.notes.is_none() || self.version.0 != version.0 || latest)
            && !self
                .error
                .as_ref()
                .is_some_and(|(failed, _)| *failed == read))
        .then_some(read)
    }
}

#[derive(Default)]
struct FeedScrollMemory {
    offset: Cell<f64>,
    shown: Cell<bool>,
    generation: Cell<u64>,
    restoring: Cell<bool>,
}

impl FeedScrollMemory {
    fn observe(&self, top: f64) -> bool {
        let scrolling = self.shown.get() && !self.restoring.get();
        if scrolling {
            self.offset.set(top);
        }
        scrolling
    }

    fn reset_to_top(&self) {
        if self.restoring.replace(false) {
            self.generation.set(self.generation.get().wrapping_add(1));
        }
        self.offset.set(0.0);
    }
}

fn use_feed_scroll(shown: bool) -> (EventHandler<MountedEvent>, Rc<FeedScrollMemory>) {
    let memory = use_hook(|| Rc::new(FeedScrollMemory::default()));
    if memory.shown.replace(shown) != shown {
        memory
            .generation
            .set(memory.generation.get().wrapping_add(1));
        memory.restoring.set(shown && memory.offset.get() > 0.0);
    }

    let mut element = use_signal(|| None::<Rc<MountedData>>);
    let stored = memory.clone();

    use_effect(use_reactive((&shown,), move |(shown,)| {
        if let Some(element) = element() {
            if shown && stored.restoring.get() {
                let stored = stored.clone();
                let generation = stored.generation.get();
                let top = stored.offset.get();
                spawn(async move {
                    if stored.generation.get() == generation {
                        let _ = element
                            .scroll(
                                dioxus::html::geometry::PixelsVector2D::new(0.0, top),
                                ScrollBehavior::Instant,
                            )
                            .await;
                        if stored.generation.get() == generation {
                            stored.restoring.set(false);
                        }
                    }
                });
            }
        }
    }));

    (
        EventHandler::new(move |event: MountedEvent| element.set(Some(event.data()))),
        memory,
    )
}

#[component]
pub fn FeedColumn(kind: FeedKind, active: bool, shown: bool) -> Element {
    let (mount_scroll, scroll) = use_feed_scroll(shown);
    let mut state = use_context::<AppState>();
    let mut slots = use_signal(|| vec![PageSlot::new(None)]);
    let mut center = use_signal(|| 0_usize);
    let mut generation = use_signal(|| 0_u64);
    let mut observed = use_signal(|| state.feed_version(kind));
    let mut near_top = use_signal(|| true);
    let mut ceiling = use_signal(|| None::<String>);
    let mut head_dirty = use_signal(|| false);
    let pending_height = use_hook(|| Rc::new(Cell::new(0.0)));
    let scroll_pending_height = pending_height.clone();
    let origin = use_publication_origin();
    let global = kind == FeedKind::Global;
    let public_only = matches!(kind, FeedKind::Local | FeedKind::Global);
    let insert = use_callback(move |note: Note| {
        if public_only && note.visibility != Visibility::Public {
            return;
        }
        if global {
            // Publication responses are not projected for this feed.
            state.global_incoming += 1;
            return;
        }
        let mut pages = slots.write();
        let first = &mut pages[0];
        if first.next.as_ref().is_some_and(|floor| note.id < *floor) {
            return;
        }
        first.error = None;
        insert_saved_note(first.notes.get_or_insert_with(Vec::new), note);
    });
    use_publish_feed(state, origin.clone(), insert);

    use_effect(use_reactive((&active,), move |(active,)| {
        if !active {
            return;
        }
        let version = state.feed_version(kind);
        if version != *observed.peek() {
            observed.set(version);
            head_dirty.set(true);
        }

        let at_top = near_top();
        let current = center();
        let current_generation = generation();
        let snapshot = slots();
        let lower = current.saturating_sub(1);
        let upper = (current + 1).min(snapshot.len().saturating_sub(1));
        let wanted: Vec<_> = snapshot
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| {
                if i < lower || i > upper {
                    return None;
                }
                let latest = i == 0 && at_top && (slot.notes.is_none() || *head_dirty.peek());
                slot.requested_read(version, latest)
                    .map(|read| (i, slot.before.clone(), read))
            })
            .collect();

        if snapshot
            .iter()
            .enumerate()
            .any(|(i, slot)| i != 0 && (i < lower || i > upper) && slot.notes.is_some())
        {
            for (i, slot) in slots.write().iter_mut().enumerate() {
                if i != 0 && (i < lower || i > upper) {
                    slot.notes = None;
                }
            }
        }

        let viewer = *state.viewer_revision.peek();
        for (index, before, read) in wanted {
            {
                let mut pages = slots.write();
                pages[index].loading = true;
                pages[index].error = None;
            }
            let latest = read.head.is_some();
            let query_ceiling = if latest { None } else { ceiling.peek().clone() };
            spawn(async move {
                let mutation_version = *state.note_version.peek();
                let result = api::timeline::feed(kind, before.clone(), query_ceiling).await;

                if *generation.peek() != current_generation
                    || *state.viewer_revision.peek() != viewer
                {
                    return;
                }
                if let Ok(page) = &result {
                    for note in &page.items {
                        if let Some(key) = state.matching_publication(note) {
                            state.publish_succeeded(key, note.clone(), true);
                        }
                    }
                }
                let mut pages = slots.write();
                let Some(slot) = pages.get_mut(index) else {
                    return;
                };
                if slot.before != before {
                    return;
                }
                slot.loading = false;
                // A stale page must not erase a newly acknowledged note.
                if index == 0 && slot.notes.is_some() && version.0 != state.feed_version(kind).0 {
                    return;
                }

                // A reader may have left the live edge while this request was in flight.
                if latest && !*near_top.peek() && slot.notes.is_some() {
                    return;
                }
                match result {
                    Ok(mut page) => {
                        if !global
                            && *state.note_version.peek() == mutation_version
                            && !state.changed_notes.peek().is_empty()
                        {
                            let mut overlays = state.changed_notes.write();
                            for note in &page.items {
                                let displayed = note.renote_target.as_deref().unwrap_or(note);
                                if let Some(cached) = overlays.get_mut(&displayed.id) {
                                    *cached = displayed.clone();
                                }
                            }
                        }
                        let reset_history = latest && slot.visited && slot.next != page.next_cursor;

                        if latest {
                            ceiling.set(page.items.first().map(|note| note.id.clone()));
                            if version == state.feed_version(kind) {
                                head_dirty.set(false);
                            }
                            slot.next = page.next_cursor;
                            slot.visited = true;
                        } else if slot.visited {
                            if let Some(floor) = &slot.next {
                                page.items.retain(|note| note.id >= *floor);
                            }
                            if index == 0 {
                                if let (Some(top), Some(previous)) =
                                    (ceiling.peek().as_ref(), slot.notes.as_mut())
                                {
                                    // A frozen query cannot return this reader's later confirmed posts.
                                    let newer = previous.partition_point(|note| note.id > *top);
                                    page.items.splice(0..0, previous.drain(..newer));
                                }
                            }
                        } else {
                            slot.next = page.next_cursor;
                            slot.visited = true;
                        }

                        slot.notes = Some(page.items);
                        slot.version = version;
                        if reset_history {
                            pages.truncate(1);
                            generation += 1;
                        }
                    }
                    Err(err) => slot.error = Some((read, err.to_string())),
                }
            });
        }
    }));

    let snapshot = slots();
    let lower = center().saturating_sub(1);
    let upper = (center() + 1).min(snapshot.len().saturating_sub(1));
    let top_height: f64 = snapshot.iter().take(lower).map(|slot| slot.height_px).sum();
    let bottom_height: f64 = snapshot
        .iter()
        .skip(upper + 1)
        .map(|slot| slot.height_px)
        .sum();

    let (empty, description) = match kind {
        FeedKind::Home => (
            "홈에 표시할 글이 없어요",
            "팔로우한 계정의 글과 내가 쓴 글이 여기에 표시돼요.",
        ),
        FeedKind::Local => (
            "아직 공개 글이 없어요",
            "이 서버에 올라온 공개 글을 시간순으로 볼 수 있어요.",
        ),
        FeedKind::Social => (
            "소셜에 표시할 글이 없어요",
            "홈과 로컬 타임라인의 글을 함께 볼 수 있어요.",
        ),
        FeedKind::Global => (
            "글로벌에 표시할 공개 글이 아직 없어요",
            "이 서버에 들어온 공개 글을 볼 수 있어요. 팔로우하지 않은 다른 서버 계정의 공개 글도 포함돼요.",
        ),
    };
    let label = Column::from(kind).label();

    rsx! {
        section { class: if active { "feed-column" } else { "feed-column hidden-column" }, aria_label: "{label} 타임라인",
            div { class: "feed-scroll", onmounted: mount_scroll,
                onscroll: move |event| {
                    let top = event.scroll_top();
                    if !scroll.observe(top) { return; }
                    let at_top = top < 8.0;
                    if *near_top.peek() != at_top { near_top.set(at_top); }
                    let mut total = scroll_pending_height.get();
                    let pages = slots.peek();
                    let mut current = 0;
                    for (i, page) in pages.iter().enumerate() { if total <= top { current = i; } total += page.height_px; }
                    let next = if event.scroll_height() as f64 - event.client_height() as f64 - top <= 500.0 { pages.last().and_then(|page| if page.notes.is_some() && !page.loading { page.next.clone() } else { None }) } else { None };
                    let len = pages.len(); drop(pages);
                    if center() != current { center.set(current); }
                    if let Some(cursor) = next { slots.write().push(PageSlot::new(Some(cursor))); if current + 2 >= len { center.set(len.saturating_sub(1)); } }
                },

                div { class: "publish-feed-head", onresize: move |event| {
                    if let Ok(size) = event.get_border_box_size() { pending_height.set(size.height); }
                },
                    if shown { TransferStatus { origin: origin.clone(), public_only } }
                }
                div { style: "height: {top_height}px; overflow-anchor: none", aria_hidden: "true" }
                for (index, slot) in snapshot.iter().enumerate().skip(lower).take(upper - lower + 1) {
                    Fragment { key: "{index}",
                        if let Some(notes) = &slot.notes {
                            MeasuredPage { notes: notes.clone(), global, on_height: move |height: f64| { if slots.peek().get(index).is_some_and(|slot| slot.height_px != height) { slots.write()[index].height_px = height; } } }
                            if notes.is_empty() && index == 0 { EmptyState { title: empty, description } }
                        } else if slot.error.is_none() {
                            div { style: if slot.visited { format!("height: {}px", slot.height_px) } else { "min-height: 11.25rem".into() }, Loading {} }
                        }
                        if let Some((_, message)) = &slot.error {
                            ErrorNotice { message: message.clone() }
                            button { class: "button retry-button", onclick: move |_| { slots.write()[index].error = None; }, "다시 시도" }
                        }
                    }
                }

                div { style: "height: {bottom_height}px; overflow-anchor: none", aria_hidden: "true" }
                if let Some(last) = snapshot.last() {
                    if last.notes.is_some() {
                        if let Some(cursor) = last.next.clone() { button { class: "load-more", r#type: "button", "data-timeline-load-more": "",
                            onclick: move |_| {
                                let pages = slots.peek();
                                if !pages.last().is_some_and(|slot| slot.notes.is_some() && slot.next.as_ref() == Some(&cursor)) { return; }
                                let len = pages.len();
                                drop(pages);
                                slots.write().push(PageSlot::new(Some(cursor.clone())));
                                center.set(len.saturating_sub(1));
                            }, "이전 글 더 보기", ArrowDown {} } }
                        else if !last.notes.as_ref().is_some_and(Vec::is_empty) { p { class: "feed-end", "여기까지 모두 읽었어요." } }
                    }
                }
            }
        }
    }
}

fn insert_saved_note(notes: &mut Vec<Note>, note: Note) {
    if let Err(position) = notes.binary_search_by(|entry| note.id.cmp(&entry.id)) {
        notes.insert(position, note);
    }
}

#[component]
fn MeasuredPage(notes: Vec<Note>, global: bool, on_height: EventHandler<f64>) -> Element {
    rsx! {
        div { class: "feed-page", onresize: move |event| {
            if let Ok(size) = event.get_border_box_size() {
                if size.height > 0.0 {
                    on_height.call(size.height);
                }
            }
        },
            for note in notes { NoteCard { key: "{note.id}", note, timeline: true, global } }
        }
    }
}

#[component]
fn NotificationRows(page: Signal<Option<NotificationPage>>) -> Element {
    let current = page.read();
    rsx! {
        if let Some(current) = current.as_ref() {
            for item in &current.items {
                NotificationRow { key: "{item.id}", item: item.clone(), page }
            }
        }
    }
}

#[derive(Clone)]
struct NotificationFeed {
    viewport: Viewport,
    scroll: Rc<FeedScrollMemory>,
    mount: EventHandler<MountedEvent>,
    stream: Signal<Stream>,
    data: Signal<Option<NotificationPage>>,
    fetch: Callback<Load>,
    recent: Callback<()>,
    marking_read: Signal<bool>,
    visible: Memo<bool>,
}

#[component]
pub(super) fn NotificationFeedScope(shown: bool, children: Element) -> Element {
    let (mount_scroll, scroll) = use_feed_scroll(shown);
    let (viewport, mount_viewport) = use_viewport();
    let mount = use_callback(move |event: MountedEvent| {
        mount_scroll.call(event.clone());
        mount_viewport.call(event);
    });
    let state = use_context::<AppState>();
    let visible = use_memo(use_reactive((&shown,), move |(shown,)| {
        shown && (state.interactive)() && viewport.foreground()
    }));
    let marking_read = use_signal(|| false);
    let (stream, data, fetch) = use_stream(viewport, scroll.clone(), shown, marking_read);

    let recent_scroll = scroll.clone();
    let recent = use_callback(move |()| {
        if !visible() || *marking_read.peek() || stream.peek().loading.is_some() {
            return;
        }
        viewport.jump_to_top(&recent_scroll);
        fetch.call(Load::Recent);
    });
    use_context_provider(|| NotificationFeed {
        viewport,
        scroll,
        mount,
        stream,
        data,
        fetch,
        recent,
        marking_read,
        visible,
    });
    children
}

#[component]
pub(super) fn NotificationRefresh() -> Element {
    let NotificationFeed {
        stream,
        data,
        recent,
        marking_read,
        visible,
        ..
    } = use_context();
    let loading = stream.read().loading;
    let loading_recent = loading == Some(Load::Recent);
    let label = Message::NotificationRecent.text();
    rsx! {
        button { class: "icon-button notification-refresh", r#type: "button",
            aria_label: &label, title: label, aria_busy: loading_recent,
            disabled: !visible() || loading.is_some() || marking_read(),
            onclick: move |_| recent.call(()),
            span { aria_hidden: "true",
                if loading_recent && data.read().is_some() {
                    LoaderCircle { class: "loading-icon" }
                } else { RefreshCw {} }
            }
        }
    }
}

#[component]
pub(super) fn NotificationHeadingActions() -> Element {
    rsx! {
        div { class: "notification-heading-actions",
            NotificationRefresh {}
            ColumnInfo { label: Column::Notifications.label(), kind: ColumnInfoKind::Feed(Column::Notifications) }
        }
    }
}

#[component]
pub(super) fn NotificationsColumn(active: bool, shown: bool) -> Element {
    let shown = active && shown;
    // Deck and tab headers share their scope with the body; other views own their header here.
    if try_use_context::<NotificationFeed>().is_some() {
        rsx! { NotificationsBody { active, shown, standalone: false } }
    } else {
        rsx! {
            NotificationFeedScope { shown,
                NotificationsBody { active, shown, standalone: true }
            }
        }
    }
}

#[component]
fn NotificationsBody(active: bool, shown: bool, standalone: bool) -> Element {
    let NotificationFeed {
        viewport,
        scroll,
        mount,
        stream,
        mut data,
        fetch,
        recent,
        mut marking_read,
        visible,
    } = use_context();
    let state = use_context::<AppState>();
    let origin = use_publication_origin();
    let mut requests_before = use_signal(|| None::<String>);
    let visible = visible();
    let mut requests = use_resource(use_reactive((&visible,), move |(visible,)| {
        let query = visible.then(|| {
            (state.incoming)();
            (state.follow_requests_incoming)();
            (requests_before(), (state.viewer_revision)())
        });
        async move {
            let Some((before, viewer)) = query else {
                return std::future::pending().await;
            };
            let result = api::relationships::follow_requests(before).await;
            if viewer != *state.viewer_revision.peek() {
                return std::future::pending().await;
            }
            #[cfg(all(feature = "web", target_arch = "wasm32"))]
            if let Err(error) = &result {
                state.expire_session(viewer, error);
            }
            result
        }
    }));

    let mut reviewing = use_signal(|| false);
    let mut review_error = use_signal(|| None::<String>);
    let decide = use_callback(move |(request_id, approve): (String, bool)| {
        if *reviewing.peek() {
            return;
        }
        reviewing.set(true);
        review_error.set(None);
        let viewer = *state.viewer_revision.peek();
        spawn(async move {
            let result = api::relationships::respond_follow_request(request_id, approve).await;
            if viewer != *state.viewer_revision.peek() {
                return;
            }
            if let Err(err) = result {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                if state.expire_session(viewer, &err) {
                    return;
                }
                review_error.set(Some(err.to_string()));
            } else {
                requests.restart();
            }
            reviewing.set(false);
        });
    });

    let request_page = requests();
    let no_requests = matches!(&request_page, Some(Ok(page)) if page.items.is_empty());

    let mut mark_error = use_signal(|| None::<String>);
    let mark_read = use_callback(move |()| {
        if *marking_read.peek() || stream.peek().loading.is_some() {
            return;
        }
        let Some(viewer_id) = state
            .account
            .peek()
            .as_ref()
            .map(|account| account.id.clone())
        else {
            return;
        };
        marking_read.set(true);
        mark_error.set(None);
        let viewer = *state.viewer_revision.peek();
        let mut state = state;
        spawn(async move {
            let result = api::notifications::read_notifications(Some(viewer_id)).await;
            if viewer != *state.viewer_revision.peek() {
                return;
            }
            match result {
                Ok(()) => {
                    if let Some(page) = &mut *data.write() {
                        for item in &mut page.items {
                            item.read = true;
                        }
                    }
                    state.notifications_incoming += 1;
                }
                Err(err) => {
                    #[cfg(all(feature = "web", target_arch = "wasm32"))]
                    if state.expire_session(viewer, &err) {
                        return;
                    }
                    mark_error.set(Some(err.to_string()));
                }
            }
            marking_read.set(false);
        });
    });

    let measure_scroll = scroll.clone();
    let measure_content = scroll.clone();

    let notification_stream = stream.read();
    let notification_page = data.read();
    let loading = notification_stream.loading;
    let busy = loading.is_some() || marking_read();
    let scope = current_scope_id().0;
    rsx! {
        section { class: if active { "feed-column notification-column" } else { "feed-column hidden-column" }, aria_label: Column::Notifications.label(),
            if shown && standalone {
                header { class: "column-heading",
                    ColumnTitle { label: Column::Notifications.label(), notifications: true, Bell {} }
                    NotificationHeadingActions {}
                }
            }
            div { class: "feed-scroll", tabindex: "0", onmounted: mount,
                onscroll: move |event| {
                    if scroll.observe(event.scroll_top()) { viewport.observe(&scroll); }
                },
                onresize: move |_| viewport.observe(&measure_scroll),
                div { class: "notification-stream-content", onresize: move |_| viewport.observe(&measure_content),
                if shown { TransferStatus { origin } }

                if (state.unread_notifications)() {
                    div { class: "notification-controls",
                        button { class: "text-button", r#type: "button", disabled: !visible || busy, onclick: move |_| mark_read.call(()),
                            CheckCheck {} {Message::NotificationMarkAll.text()}
                        }
                    }
                }
                if let Some(message) = mark_error() { ErrorNotice { message } }
                if notification_stream.recent_failure.is_some() {
                    ErrorNotice { message: Message::NotificationRecentFailed.text() }
                    button { class: "button retry-button", r#type: "button", disabled: !visible || busy,
                        onclick: move |_| recent.call(()), {Message::NotificationRetry.text()}
                    }
                }
                if let Some(message) = review_error() { ErrorNotice { message } }
                if requests_before().is_some() { button { class: "load-more", onclick: move |_| requests_before.set(None), ArrowUp {} "최근 팔로우 신청으로" } }

                match request_page {
                    Some(Ok(page)) => rsx! {
                        if !page.items.is_empty() {
                            section { aria_labelledby: "follow-requests-heading-{scope}",
                                h3 { class: "follow-requests-heading", id: "follow-requests-heading-{scope}", "받은 팔로우 신청" }
                                for request in page.items {
                                    div { class: "notification", key: "{request.id}",
                                        NotificationContents { actor: request.account.clone(), action: Message::NotificationFollowRequest,
                                            small { class: "notification-request-handle", "@{request.account.handle()}" }
                                            div { class: "notification-request-actions",
                                                button { class: "button button-small", aria_label: format!("@{} 님의 팔로우 신청 승인", request.account.handle()), disabled: reviewing(), onclick: {
                                                    let id = request.id.clone(); move |_| decide.call((id.clone(), true))
                                                }, "승인" }
                                                button { class: "button button-small", aria_label: format!("@{} 님의 팔로우 신청 거절", request.account.handle()), disabled: reviewing(), onclick: move |_| decide.call((request.id.clone(), false)), "거절" }
                                            }
                                        }
                                    }
                                }

                                if let Some(cursor) = page.next_cursor { button { class: "load-more", onclick: move |_| requests_before.set(Some(cursor.clone())), "이전 팔로우 신청", ArrowDown {} } }
                            }
                        }
                    },
                    Some(Err(err)) => rsx! { ErrorNotice { message: format!("팔로우 신청을 불러오지 못했어요. {err}") } button { class: "button retry-button", onclick: move |_| requests.restart(), "신청 다시 불러오기" } },
                    None => rsx! {},
                }

                if loading == Some(Load::Recent) && notification_page.is_none() { Loading {} }
                if let Some(page) = notification_page.as_ref() {
                    if page.items.is_empty() && page.next_cursor.is_none() && no_requests && loading.is_none() {
                        EmptyState { kind: "notifications", title: Message::NotificationEmpty.text(), description: Message::NotificationEmptyDescription.text() }
                    }
                    NotificationRows { page: data }
                    if notification_stream.earlier_failed {
                        ErrorNotice { message: Message::NotificationEarlierFailed.text() }
                    }
                    if page.next_cursor.is_some() {
                        if loading == Some(Load::Earlier) { Loading {} }
                        button { class: "load-more", r#type: "button", aria_disabled: !visible || busy, onclick: move |_| fetch.call(Load::Earlier),
                            if notification_stream.earlier_failed { {Message::NotificationRetry.text()} }
                            else { {Message::NotificationEarlier.text()} ArrowDown {} }
                        }
                    }
                }
                }
            }
        }
    }
}

#[component]
fn NotificationRow(item: Notification, page: Signal<Option<NotificationPage>>) -> Element {
    let state = use_context::<AppState>();
    let page = page.read();
    let note_id = item.note_id.as_deref();
    use_note_snapshots([note_id]);
    if note_id.is_some_and(|id| state.deleted_notes.read().contains(id)) {
        return rsx! {};
    }
    let target = page.as_ref().zip(note_id);
    let full_note = match item.kind.as_str() {
        "reply" => Some(target.and_then(|(page, id)| page.reply_notes.get(id))),
        "quote" => Some(target.and_then(|(page, id)| page.quote_notes.get(id))),
        _ => None,
    };
    if let Some(full_note) = full_note {
        let Some(note) = full_note else {
            return rsx! {};
        };
        // Reuse timeline geometry and leave navigation to the card.
        return rsx! {
            div { class: if item.read { "feed-page notification-note" } else { "feed-page notification-note unread" },
                if !item.read { span { class: "sr-only", {Message::NotificationUnread.text()} " " } }
                NoteCard { note: note.clone() }
            }
        };
    }
    let excerpt =
        target.and_then(|(page, id)| page.notes.get(id).map(|note| (id.to_owned(), note.clone())));
    rsx! { BasicNotification { item, excerpt } }
}

#[component]
fn BasicNotification(item: Notification, excerpt: Option<(String, NotificationNote)>) -> Element {
    let (id, public_id) = excerpt
        .as_ref()
        .map(|(id, note)| (id.clone(), note.public_id.clone()))
        .unwrap_or_default();
    let (_, open_note) = use_note_link(id, public_id);
    let readable = excerpt.is_some();
    let mut press = use_signal(CardPress::default);
    let reaction = item.reaction.map(|emoji| {
        let label = emoji.clone();
        let by = format!("@{}", item.actor.handle());
        let icon_url = item.reaction_icon_url;
        let glyph = rsx! { ReactionLabel { emoji: emoji.clone(), icon_url: icon_url.clone() } };
        rsx! {
            div { class: "notification-reaction",
                crate::mfm_view::EmojiBubble {
                    label,
                    by,
                    review_key: emoji.strip_prefix(':').and_then(|key| key.strip_suffix(':')).map(str::to_owned),
                    glyph,
                    ReactionLabel { emoji, icon_url }
                }
            }
        }
    });
    rsx! {
        div {
            class: match (item.read, readable) {
                (true, true) => "notification notification-clickable",
                (false, true) => "notification unread notification-clickable",
                (true, false) => "notification",
                (false, false) => "notification unread",
            },
            onpointerdown: move |event| press.set(CardPress::start(&event)),
            onclick: move |event| {
                if readable && press.peek().opens_note(&event) { open_note.call(event); }
            },
            NotificationContents { actor: item.actor, action: notification_action(&item.kind), unread: !item.read, created_at: item.created_at,
                if let Some(welcome) = item.welcome.filter(|text| !text.trim().is_empty()) {
                    div { class: "follow-welcome notification-welcome",
                        p { class: "follow-welcome-text", dir: "auto", "{welcome}" }
                    }
                }
                if let Some(reaction) = reaction { {reaction} }
                if let Some((id, note)) = excerpt { NotificationNoteLink { id, note } }
            }
        }
    }
}

#[component]
fn NotificationContents(
    actor: Account,
    action: Message,
    #[props(default)] unread: bool,
    created_at: Option<String>,
    children: Element,
) -> Element {
    let handle = actor.handle();
    let profile = profile_link(handle.clone());
    let icon = match action {
        Message::NotificationFollow | Message::NotificationFollowRequest => {
            Some(rsx! { UserPlus {} })
        }
        Message::NotificationFollowWelcome => Some(rsx! { MessageCircle {} }),
        Message::NotificationMention => Some(rsx! { AtSign {} }),
        Message::NotificationRenote => Some(rsx! { Repeat2 {} }),
        _ => None,
    };
    rsx! {
        div { class: "notification-avatar",
            Link { to: profile.clone(), aria_label: "{actor.display_name} 프로필",
                Avatar { account: actor.clone() }
            }
            if let Some(icon) = icon {
                span { class: "notification-action-icon", aria_hidden: true, {icon} }
            }
        }
        div { class: "notification-content",
            div { class: "notification-heading",
                p { class: "notification-summary",
                    if unread { span { class: "sr-only", {Message::NotificationUnread.text()} " " } }
                    Link { to: profile, title: "@{handle}", strong { DisplayName { account: actor } } }
                    " " {action.text()}
                }
                if let Some(created_at) = created_at { NotificationTime { created_at } }
            }
            {children}
        }
    }
}

#[component]
fn NotificationTime(created_at: String) -> Element {
    let (label, full_time) = use_relative_time(&created_at);
    rsx! { time { class: "notification-time", datetime: created_at, title: full_time, "{label}" } }
}

/// The preview deliberately inherits the note link rather than creating links of its own.
#[component]
fn NotificationNoteLink(id: String, note: NotificationNote) -> Element {
    rsx! {
        NoteLink { id: id.clone(), public_id: note.public_id, class: "notification-excerpt",
            match note.body {
                NotificationBody::Warning(title) => rsx! {
                    div { class: "notification-preview",
                        strong {
                            if title.trim().is_empty() { {Message::NotificationWarning.text()} }
                            else { "{title}" }
                        }
                    }
                },
                NotificationBody::Mfm { text, emojis } if !text.trim().is_empty() => rsx! {
                    div { class: "notification-preview",
                        NoteBody { note_id: id, remote: note.remote, extension_properties: note.extension_properties,
                            text, is_mfm: true, body_emojis: emojis, preview: true }
                    }
                },
                NotificationBody::Html(body) if !body.blocks.is_empty() => rsx! {
                    div { class: "notification-preview",
                        NoteBody { note_id: id, remote: note.remote, extension_properties: note.extension_properties,
                            text: String::new(), html: Some(body), preview: true }
                    }
                },
                NotificationBody::Plain { text, emojis } if !text.trim().is_empty() => rsx! {
                    div { class: "notification-preview notification-preview-plain",
                        NoteBody { note_id: id, remote: note.remote, extension_properties: note.extension_properties,
                            text, html_emojis: emojis, preview: true }
                    }
                },
                _ => rsx! {},
            }
            span { class: "notification-open-note", {Message::NotificationOpenNote.text()} }
        }
    }
}

fn notification_action(kind: &str) -> Message {
    match kind {
        "follow" => Message::NotificationFollow,
        "follow_welcome" => Message::NotificationFollowWelcome,
        "mention" => Message::NotificationMention,
        "renote" => Message::NotificationRenote,
        _ => Message::NotificationReaction,
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn saved(id: &str, text: &str) -> Note {
        serde_json::from_value(serde_json::json!({
            "id": id, "public_id": id, "text": text, "visibility": "home", "created_at": "",
            "attachments": [], "reactions": [], "reply_count": 0, "is_mine": true,
            "author": {"id":"author", "username":"author", "display_name":"Author", "bio":"", "following":false,"is_admin":false}
        })).unwrap()
    }

    #[test]
    fn out_of_order_acks_and_a_page_winning_the_race_render_each_id_once() {
        let mut head = vec![saved("02", "newer server text")];
        insert_saved_note(&mut head, saved("03", "same body"));
        insert_saved_note(&mut head, saved("01", "same body"));
        insert_saved_note(&mut head, saved("02", "stale acknowledgement"));
        assert_eq!(
            head.iter()
                .map(|n| (n.id.as_str(), n.text.as_str()))
                .collect::<Vec<_>>(),
            [
                ("03", "same body"),
                ("02", "newer server text"),
                ("01", "same body")
            ]
        );
    }

    #[test]
    fn an_explicit_jump_overrides_pending_scroll_restoration() {
        let scroll = FeedScrollMemory {
            offset: Cell::new(750.0),
            shown: Cell::new(true),
            restoring: Cell::new(true),
            ..FeedScrollMemory::default()
        };

        scroll.reset_to_top();

        assert_eq!(scroll.offset.get(), 0.0);
        assert!(scroll.observe(10.0));
    }

    #[test]
    fn a_failed_live_edge_read_reopens_on_reconnect_and_new_posts() {
        let mut head = PageSlot::new(None);
        head.notes = Some(vec![saved("01", "already shown")]);
        head.version = (1, 2);

        let first = head.requested_read((1, 3), true).unwrap();
        head.error = Some((first, "offline".into()));
        assert!(head.requested_read((1, 3), true).is_none());

        let reconnect = head.requested_read((2, 3), true).unwrap();
        assert_eq!(reconnect.head, Some(3));
        head.error = Some((reconnect, "connection not ready".into()));
        assert!(head.requested_read((2, 3), true).is_none());
        assert_eq!(head.requested_read((2, 4), true).unwrap().head, Some(4));
    }

    #[test]
    fn a_scrolled_feed_recovers_frozen_history_without_consuming_its_live_head() {
        let mut head = PageSlot::new(None);
        head.notes = Some(vec![saved("01", "still reading")]);
        head.version = (1, 2);

        assert!(head.requested_read((1, 3), false).is_none());
        let reconnect = head.requested_read((2, 3), false).unwrap();
        assert!(reconnect.head.is_none());
        head.error = Some((reconnect, "offline".into()));
        assert!(head.requested_read((2, 4), false).is_none());
        assert_eq!(head.requested_read((2, 4), true).unwrap().head, Some(4));
    }
}
