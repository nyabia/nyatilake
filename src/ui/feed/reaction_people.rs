use crate::{
    api,
    mfm_view::EmojiInfo,
    models::{
        emoji::local_emoji_name,
        note::{Note, Reaction, ReactionParticipantPage},
    },
    ui::{
        i18n::{reaction_chip_label, Message},
        note_navigation::{local_domain, profile_link},
        shared::{Avatar, DisplayName, ReactionLabel},
    },
};
use dioxus::{core::current_scope_id, prelude::*};
use lucide_dioxus::{Minus, Plus, Users, X};

const REACTION_POPOVER: Asset = asset!(
    "/assets/reaction-people.js",
    AssetOptions::js().with_minify(false)
);

pub(in crate::ui) fn reaction_people_id(note: &Note) -> Option<String> {
    (!note.reactions.is_empty()).then(|| format!("reaction-people-{}", current_scope_id().0))
}

#[derive(Clone, Default, PartialEq)]
enum View {
    #[default]
    Closed,
    #[cfg_attr(
        not(all(feature = "web", target_arch = "wasm32")),
        expect(
            dead_code,
            reason = "Only a browser popover event identifies the inspected emoji"
        )
    )]
    Chip(String),
    All(Option<String>),
}

#[component]
pub(in crate::ui) fn ReactionPeople(
    id: String,
    note_id: String,
    reactions: Vec<Reaction>,
    interactive: bool,
    #[props(default)] busy: bool,
    on_react: Option<EventHandler<Option<String>>>,
) -> Element {
    let mut view = use_signal(View::default);
    let current = view.read();
    let active = match &*current {
        View::Closed => None,
        View::Chip(emoji) => reactions.iter().find(|r| &r.emoji == emoji),
        View::All(emoji) => emoji
            .as_ref()
            .and_then(|emoji| reactions.iter().find(|r| &r.emoji == emoji))
            .or_else(|| reactions.first()),
    };
    let people = Message::ReactionPeople.text();
    let heading = format!("{id}-heading");

    rsx! {
        document::Script { src: REACTION_POPOVER }
        div { class: "reaction-list", role: "group", aria_label: Message::ReactionList.text(),
            for reaction in &reactions {
                button { key: "{reaction.emoji}", class: if reaction.mine { "reaction mine" } else { "reaction" },
                    r#type: "button", disabled: !interactive, "data-reaction-popup": &id, "data-reaction-emoji": &reaction.emoji,
                    "popovertarget": &id, aria_controls: &id, aria_haspopup: "dialog",
                    aria_expanded: matches!(&*current, View::Chip(emoji) if emoji == &reaction.emoji),
                    aria_label: reaction_chip_label(&reaction.emoji, reaction.count),
                    ReactionContent { reaction: reaction.clone() }
                }
            }
            button { class: "icon-button reaction-people-trigger", r#type: "button", disabled: !interactive,
                "data-reaction-popup": &id, "popovertarget": &id, aria_controls: &id, aria_haspopup: "dialog",
                aria_expanded: matches!(&*current, View::All(_)), aria_label: &people, title: &people,
                Users {}
            }
        }
        div { class: "note-action-popover reaction-people-popover", id: &id, "popover": "auto",
            role: "dialog", aria_labelledby: &heading,
            ontoggle: move |event| view.set(popover_view(event)),
            div { class: "reaction-people-heading",
                strong { id: heading, "{people}" }
                button { class: "icon-button", r#type: "button", aria_label: Message::ReactionClose.text(),
                    "data-reaction-close": "true", X {} }
            }
            if matches!(&*current, View::All(_)) {
                div { class: "reaction-people-options", role: "group", aria_label: Message::ReactionChoose.text(),
                    for reaction in &reactions {
                        {let emoji = reaction.emoji.clone();
                        let pressed = active.is_some_and(|active| active.emoji == emoji);
                        rsx! {
                            button { key: "{emoji}", class: if pressed { "reaction mine" } else { "reaction" },
                                r#type: "button", aria_pressed: pressed, aria_label: reaction_chip_label(&emoji, reaction.count),
                                onclick: move |_| view.set(View::All(Some(emoji.clone()))),
                                ReactionContent { reaction: reaction.clone() }
                            }
                        }}
                    }
                }
            }
            if let Some(reaction) = active {
                ReactionPreview { emoji: reaction.emoji.clone(), icon_url: reaction.icon_url.clone() }
                if let Some(react) = on_react.filter(|_| matches!(&*current, View::Chip(_)) && can_toggle(reaction)) {
                    {let choice = (!reaction.mine).then(|| reaction.emoji.clone());
                    let adding = choice.is_some();
                    rsx! {
                        button { class: "text-button reaction-inspect-action", r#type: "button", aria_disabled: busy,
                            onclick: move |_| { if !busy { react.call(choice.clone()); } },
                            if adding { Plus {} {Message::ReactionAdd.text()} }
                            else { Minus {} {Message::ReactionRemove.text()} }
                        }
                    }}
                }
                {rsx! { PeoplePage { key: "{note_id}:{reaction.emoji}:{reaction.count}", note_id: note_id.clone(), emoji: reaction.emoji.clone() } }}
            }
        }
    }
}

fn can_toggle(reaction: &Reaction) -> bool {
    reaction.mine
        || nyatilake_mfm::is_display_emoji(&reaction.emoji)
        || (local_emoji_name(&reaction.emoji).is_some() && reaction.icon_url.is_some())
}

#[component]
fn ReactionContent(reaction: Reaction) -> Element {
    rsx! {
        span { class: "reaction-chip-preview", aria_hidden: true,
            ReactionLabel { emoji: reaction.emoji, icon_url: reaction.icon_url }
        }
        small { aria_hidden: true, "{reaction.count}" }
    }
}

#[component]
fn ReactionPreview(emoji: String, icon_url: Option<String>) -> Element {
    let label = local_emoji_name(&emoji)
        .map(|_| local_domain())
        .filter(|host| !host.is_empty())
        .map(|host| format!("{emoji} · {host}"))
        .unwrap_or_else(|| emoji.clone());
    rsx! {
        EmojiInfo { label, review_key: emoji.strip_prefix(':').and_then(|key| key.strip_suffix(':')).map(str::to_owned),
            glyph: rsx! { ReactionLabel { emoji, icon_url } } }
    }
}

fn popover_view(event: ToggleEvent) -> View {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        use dioxus::web::WebEventExt;
        use web_sys::{wasm_bindgen::JsCast, Element};

        let Some(event) = event
            .data()
            .try_as_web_event()
            .and_then(|event| event.dyn_into::<web_sys::ToggleEvent>().ok())
        else {
            return View::Closed;
        };
        if event.new_state() != "open" {
            return View::Closed;
        }
        event
            .target()
            .and_then(|target| target.dyn_into::<Element>().ok())
            .and_then(|element| element.get_attribute("data-inspect-emoji"))
            .map_or(View::All(None), View::Chip)
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    {
        let _ = event;
        View::Closed
    }
}

#[component]
fn PeoplePage(note_id: String, emoji: String) -> Element {
    let mut page = use_signal(|| None::<ReactionParticipantPage>);
    let mut busy = use_signal(|| false);
    let mut failed = use_signal(|| false);
    let fetch = use_callback(move |before: Option<String>| {
        if *busy.peek() {
            return;
        }
        let note_id = note_id.clone();
        let emoji = emoji.clone();
        busy.set(true);
        failed.set(false);
        spawn(async move {
            match api::notes::reaction_participants(note_id, emoji, before).await {
                Ok(next) => {
                    let mut state = page.write();
                    if let Some(current) = state.as_mut() {
                        current.items.extend(next.items);
                        current.next_cursor = next.next_cursor;
                    } else {
                        *state = Some(next);
                    }
                }
                Err(_) => failed.set(true),
            }
            busy.set(false);
        });
    });
    use_effect(move || fetch.call(None));
    let state = page.read();
    let cursor = state.as_ref().and_then(|page| page.next_cursor.clone());
    rsx! {
        if let Some(current) = state.as_ref() {
            if current.items.is_empty() {
                p { role: "status", {Message::ReactionPeopleEmpty.text()} }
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
        if failed() {
            p { role: "alert", {Message::ReactionPeopleError.text()} }
        }
        if cursor.is_some() || failed() {
            button { class: "load-more", r#type: "button", aria_disabled: busy(), onclick: move |_| fetch.call(cursor.clone()),
                if failed() { {Message::ReactionPeopleRetry.text()} } else { {Message::ReactionPeopleMore.text()} }
            }
        }
        if busy() { p { role: "status", {Message::ReactionPeopleLoading.text()} } }
    }
}
