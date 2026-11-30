use super::ActionPopover;
use crate::{
    api,
    models::{Reaction, ReactionParticipantPage},
    ui::{note_navigation::profile_link, shared::{popover_open, Avatar, DisplayName, ReactionLabel}},
};
use dioxus::{core::current_scope_id, prelude::*};
use lucide_dioxus::Users;

#[component]
pub(in crate::ui) fn ReactionPeople(note_id: String, reactions: Vec<Reaction>, interactive: bool) -> Element {
    let popup = format!("reaction-people-{}", current_scope_id().0);
    let mut open = use_signal(|| false);
    let mut selected = use_signal(|| None::<String>);
    let choice = selected.read();
    let active = choice.as_ref().and_then(|choice| reactions.iter().find(|r| &r.emoji == choice))
        .or_else(|| reactions.first());
    rsx! {
        button { class: "text-button reaction-people-trigger", r#type: "button", disabled: !interactive,
            aria_expanded: open(), aria_controls: &popup, "popovertarget": &popup,
            Users {} "리액션한 사람 보기"
        }
        ActionPopover { id: popup.clone(), label: "리액션한 사람", on_toggle: move |event| {
                let opened = popover_open(event);
                if !opened { selected.set(None); }
                open.set(opened);
            },
            button { class: "action-popover-option reaction-people-close", r#type: "button", autofocus: true,
                "popovertarget": &popup, "popovertargetaction": "hide", "닫기"
            }
            if open() {
                div { class: "reaction-people-options", role: "group", aria_label: "리액션 선택",
                    for reaction in &reactions {
                        {let emoji = reaction.emoji.clone();
                        let pressed = active.is_some_and(|active| active.emoji == emoji);
                        rsx! { button { key: "{emoji}", class: if pressed { "reaction mine" } else { "reaction" },
                            r#type: "button", aria_pressed: pressed, aria_label: "{emoji} 리액션",
                            onclick: move |_| selected.set(Some(emoji.clone())),
                            ReactionLabel { emoji: reaction.emoji.clone(), icon_url: reaction.icon_url.clone() }
                            small { "{reaction.count}" }
                        } }}
                    }
                }
                if let Some(reaction) = active {
                    PeoplePage { key: "{note_id}:{reaction.emoji}", note_id: note_id.clone(), emoji: reaction.emoji.clone() }
                }
            }
        }
    }
}

#[component]
fn PeoplePage(note_id: String, emoji: String) -> Element {
    let mut page = use_signal(|| None::<ReactionParticipantPage>);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let fetch = use_callback(move |before: Option<String>| {
        if *busy.peek() { return; }
        let note_id = note_id.clone();
        let emoji = emoji.clone();
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api::reaction_participants(note_id, emoji, before).await {
                Ok(next) => {
                    let mut state = page.write();
                    if let Some(current) = state.as_mut() {
                        current.items.extend(next.items);
                        current.next_cursor = next.next_cursor;
                    } else {
                        *state = Some(next);
                    }
                }
                Err(err) => error.set(Some(err.to_string())),
            }
            busy.set(false);
        });
    });
    use_effect(move || fetch.call(None));
    let state = page.read();
    let cursor = state.as_ref().and_then(|page| page.next_cursor.clone());
    let failure = error();
    rsx! {
        if let Some(current) = state.as_ref() {
            if current.items.is_empty() {
                p { role: "status", "표시할 참여자가 없어요." }
            } else {
                ul { class: "reaction-people-list", role: "list",
                    for account in &current.items {
                        {let handle = account.handle(); rsx! {
                            li { key: "{account.id}",
                                Link { to: profile_link(handle.clone()), class: "reaction-person",
                                    Avatar { account: account.clone() }
                                    span { class: "reaction-person-name",
                                        strong { DisplayName { account: account.clone() } }
                                        small { "@{handle}" }
                                    }
                                }
                            }
                        }}
                    }
                }
            }
        }
        if let Some(message) = &failure {
            p { role: "alert", "{message}" }
        }
        if cursor.is_some() || failure.is_some() {
            button { class: "load-more", r#type: "button", disabled: busy(), onclick: move |_| fetch.call(cursor.clone()),
                if failure.is_some() { "다시 시도" } else { "참여자 더 보기" }
            }
        }
        if busy() { p { role: "status", "참여자를 불러오는 중…" } }
    }
}
