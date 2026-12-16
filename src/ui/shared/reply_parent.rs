use super::{
    display_name::DisplayNameText,
    note_heading::{use_local_note_domain, use_note_time},
    use_note_snapshots, visibility_label, AvatarSize, AvatarView, EmojiText, Message,
    VisibilityIcon,
};
use crate::{
    mfm_view::ExcerptWithEmojis,
    models::note::{ReplyParentBody, ReplyParentSummary},
    ui::{note_navigation::NoteLink, AppState},
};
use dioxus::prelude::*;

#[component]
pub(in crate::ui) fn ReplyParentContext(
    note: ReplyParentSummary,
    #[props(default)] new_tab: bool,
) -> Element {
    let state = use_context::<AppState>();
    use_note_snapshots([Some(note.id.as_str())]);
    let (label, full_time) = use_note_time(&note.created_at, false);
    let local_domain = use_local_note_domain();
    if state.deleted_notes.read().contains(&note.id) {
        return rsx! {};
    }

    let changes = state.changed_notes.read();
    let latest = changes.get(&note.id);
    if latest.is_some_and(|latest| latest.visibility != note.visibility) {
        return rsx! {};
    }
    let body = latest
        .and_then(|latest| latest.cw.as_deref())
        .map(ReplyParentBody::warning)
        .unwrap_or(note.body);
    let handle = if note.avatar.host.is_none() && !local_domain.is_empty() {
        format!("@{}@{local_domain}", note.handle)
    } else {
        format!("@{}", note.handle)
    };
    let remote_emoji_note_id =
        (note.avatar.host.is_some() && !note.excerpt_emojis.is_empty()).then(|| note.id.clone());
    let content = rsx! {
        AvatarView { subject: note.avatar, size: AvatarSize::Compact }
        span { class: "reply-parent-heading",
            strong { class: "reply-parent-name", title: "{note.display_name}",
                DisplayNameText { name: note.display_name.clone(), name_emojis: note.name_emojis }
            }
            span { class: "reply-parent-handle", title: handle.clone(), "{handle}" }
            time { datetime: note.created_at, title: full_time, "{label}" }
            span { class: "reply-parent-scope", role: "img", title: visibility_label(note.visibility), aria_label: visibility_label(note.visibility),
                VisibilityIcon { value: note.visibility }
            }
        }
        span { class: "reply-parent-excerpt",
            match body {
                ReplyParentBody::Warning(warning) => rsx! {
                    {Message::ReplyParentWarning.text()}
                    if !warning.trim().is_empty() { ": " EmojiText { text: warning } }
                },
                ReplyParentBody::Text(text) if !text.trim().is_empty() => rsx! {
                    ExcerptWithEmojis { text, emojis: note.excerpt_emojis, remote_emoji_note_id }
                },
                _ => rsx! { {Message::ReplyParentEmpty.text()} },
            }
        }
    };
    if new_tab {
        rsx! { Link { to: crate::ui::Route::NotePage { id: note.public_id }, class: "reply-parent",
        new_tab: true, rel: "noopener", title: Message::ReplyParentNewTab.text(), {content} } }
    } else {
        rsx! { NoteLink { id: note.id, public_id: note.public_id, class: "reply-parent", {content} } }
    }
}
