use super::caret::CaretAnchor;
#[cfg(all(feature = "web", target_arch = "wasm32"))]
use super::caret::{floating_list_size, place_suggestion, textarea};
use crate::{api, models::Account, ui::shared::Avatar};
use dioxus::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(any(test, all(feature = "web", target_arch = "wasm32"))),
    allow(dead_code)
)]
enum CompletionKind {
    Account,
    Emoji,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Completion {
    kind: CompletionKind,
    query: String,
    range: std::ops::Range<u32>,
}

#[derive(Clone, PartialEq)]
pub(super) enum Suggestion {
    Account(Account),
    Emoji(String),
}

impl Completion {
    pub(super) fn is_emoji(&self) -> bool {
        self.kind == CompletionKind::Emoji
    }
}

impl Suggestion {
    fn value(&self) -> String {
        match self {
            Self::Account(account) => format!("@{} ", account.handle()),
            Self::Emoji(name) => format!(":{name}:"),
        }
    }
}

type SuggestionResults = Resource<Option<(Completion, Vec<Suggestion>)>>;
type PickSuggestion = EventHandler<(String, Option<Completion>)>;

#[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
fn completion_at(text: &str, caret: u32) -> Option<Completion> {
    let mut offset = 0;
    let cursor = text
        .char_indices()
        .find_map(|(index, ch)| {
            let here = offset;
            offset += ch.len_utf16() as u32;
            (here == caret).then_some(index)
        })
        .or_else(|| (caret == offset).then_some(text.len()))?;

    let account_char = |ch: char| {
        ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-' | '@' | ':' | '[' | ']')
    };
    let emoji_char = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '+');

    let before = &text[..cursor];
    let rest = &text[cursor..];
    let account_start = before.trim_end_matches(account_char).len();
    let account_candidate = before[account_start..].trim_start_matches('[');
    let emoji_start = before.trim_end_matches(emoji_char).len();

    let (kind, start, end) = if let Some(handle) =
        account_candidate.strip_prefix('@').filter(|handle| {
            let (user, host) = handle.split_once('@').unwrap_or((handle, ""));
            user.chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
                && !host.contains('@')
        }) {
        let rest_of_handle = if handle.contains('@') {
            rest.trim_start_matches(account_char)
        } else {
            rest.trim_start_matches(|ch: char| account_char(ch) && !matches!(ch, ':' | '[' | ']'))
        };
        let end = cursor
            + rest[..rest.len() - rest_of_handle.len()]
                .trim_end_matches('.')
                .len();
        (
            CompletionKind::Account,
            cursor - account_candidate.len(),
            end,
        )
    } else {
        let marker = emoji_start
            .checked_sub(1)
            .filter(|&start| before.as_bytes()[start] == b':')?;
        let suffix = rest.len() - rest.trim_start_matches(emoji_char).len();
        let closing = usize::from(rest[suffix..].starts_with(':'));
        (CompletionKind::Emoji, marker, cursor + suffix + closing)
    };

    let query = &text[start + 1..cursor];
    if query.is_empty() || query.len() > 254 {
        return None;
    }
    Some(Completion {
        kind,
        query: query.to_string(),
        range: text[..start].encode_utf16().count() as u32
            ..text[..end].encode_utf16().count() as u32,
    })
}

pub(super) fn current_completion(_editor: &MountedData) -> Option<Completion> {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        let editor = textarea(_editor)?;
        let start = editor.selection_start().ok()??;
        let end = editor.selection_end().ok()??;
        if start == end {
            return completion_at(&editor.value(), start);
        }
    }
    None
}

pub(super) fn insert(
    _editor: &MountedData,
    _value: &str,
    _token: Option<&Completion>,
) -> Option<String> {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        let editor = textarea(_editor)?;
        let (start, end) = if let Some(token) = _token {
            if current_completion(_editor).as_ref() != Some(token) {
                return None;
            }
            (token.range.start, token.range.end)
        } else {
            (
                editor.selection_start().ok()??,
                editor.selection_end().ok()??,
            )
        };

        let next = editor.value().encode_utf16().nth(end as usize);
        let value = if _token.is_some_and(|token| token.kind == CompletionKind::Account)
            && next
                .and_then(|unit| char::from_u32(unit.into()))
                .is_some_and(char::is_whitespace)
        {
            _value.trim_end()
        } else {
            _value
        };

        editor
            .set_range_text_with_start_and_end_and_mode(value, start, end, "end")
            .ok()?;
        let _ = editor.focus();
        Some(editor.value())
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    None
}

pub(super) async fn fetch_suggestions(
    token: Option<Completion>,
) -> Option<(Completion, Vec<Suggestion>)> {
    let token = token?;
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    gloo_timers::future::TimeoutFuture::new(120).await;
    let choices = match token.kind {
        CompletionKind::Account => api::suggest_mention_accounts(token.query.clone())
            .await
            .ok()?
            .into_iter()
            .take(5)
            .map(Suggestion::Account)
            .collect(),
        CompletionKind::Emoji => api::local_emojis(None, Some(token.query.clone()))
            .await
            .ok()?
            .names
            .into_iter()
            .take(5)
            .map(Suggestion::Emoji)
            .collect(),
    };
    Some((token, choices))
}

pub(super) fn current_suggestions(
    completion: Signal<Option<Completion>>,
    suggestions: SuggestionResults,
) -> Option<(Completion, Vec<Suggestion>)> {
    suggestions()
        .flatten()
        .filter(|(token, choices)| Some(token) == completion.read().as_ref() && !choices.is_empty())
}

pub(super) fn suggestion_dismiss(
    mut query: Signal<Option<Completion>>,
    mut selected: Signal<Option<usize>>,
) {
    if query.peek().is_some() {
        query.set(None);
        selected.set(None);
    }
}

pub(super) fn active_suggestion_id(
    id: &str,
    completion: Signal<Option<Completion>>,
    suggestions: SuggestionResults,
    selected: Signal<Option<usize>>,
) -> Option<String> {
    current_suggestions(completion, suggestions)?;
    selected().map(|index| format!("{id}-{index}"))
}

pub(super) fn handle_suggestion_key(
    event: KeyboardEvent,
    completion: Signal<Option<Completion>>,
    suggestions: SuggestionResults,
    mut selected: Signal<Option<usize>>,
    pick: PickSuggestion,
    dismiss_escape: bool,
) {
    let Some((token, choices)) = current_suggestions(completion, suggestions) else {
        return;
    };

    let current = selected();
    let forward = || Some(current.map_or(0, |index| (index + 1) % choices.len()));
    let backward = || {
        let last = choices.len() - 1;
        Some(current.map_or(last, |index| (index + last) % choices.len()))
    };

    match event.key() {
        Key::ArrowDown => selected.set(forward()),
        Key::ArrowRight if token.kind == CompletionKind::Emoji => selected.set(forward()),
        Key::ArrowUp => selected.set(backward()),
        Key::ArrowLeft if token.kind == CompletionKind::Emoji => selected.set(backward()),
        Key::Enter => {
            // Enter commits text from an active input method before it can pick a suggestion.
            #[cfg(all(feature = "web", target_arch = "wasm32"))]
            {
                use dioxus::web::WebEventExt;
                if event
                    .data()
                    .try_as_web_event()
                    .is_some_and(|event| event.is_composing())
                {
                    return;
                }
            }
            if let Some(choice) = choices.get(current.unwrap_or_default()) {
                pick.call((choice.value(), Some(token)));
            }
        }
        Key::Escape if dismiss_escape => {
            event.stop_propagation();
            suggestion_dismiss(completion, selected);
        }
        _ => return,
    }

    event.prevent_default();
}

#[component]
pub(super) fn SuggestionList(
    id: String,
    token: Completion,
    choices: Vec<Suggestion>,
    #[props(!optional)] selected: Option<usize>,
    on_pick: PickSuggestion,
    #[props(default)] anchor: Option<Signal<Option<CaretAnchor>>>,
) -> Element {
    let emoji = token.is_emoji();
    let anchor_value = anchor.and_then(|anchor| anchor());
    let floating = emoji && anchor_value.is_some();
    // Placement is computed at render time from the caret anchor and the list
    // size estimate in `caret::floating_list_size`. It must not wait for an
    // effect: in this build an effect runs before the list has a box, so a
    // "hidden until placed" style would never clear.
    let placed: Option<(f64, f64)> = if floating {
        anchor_value.and_then(|anchor| {
            #[cfg(all(feature = "web", target_arch = "wasm32"))]
            {
                floating_list_size().and_then(|(width, height)| {
                    place_suggestion(anchor, width, height)
                })
            }
            #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
            {
                let _ = anchor;
                None
            }
        })
    } else {
        None
    };
    let style = if floating {
        if let Some((left, top)) = placed {
            format!("position:fixed;left:{left}px;top:{top}px;")
        } else if let Some(anchor) = anchor_value {
            // If the geometry estimate fails, still show the list under the
            // caret instead of hiding it: a usable list beats a perfect one.
            format!(
                "position:fixed;left:{}px;top:{}px;",
                anchor.x,
                anchor.y + anchor.line_height
            )
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    rsx! {
        ul {
            class: if emoji {
                if floating { "composer-suggestions composer-emoji-suggestions composer-emoji-suggestions-floating" } else { "composer-suggestions composer-emoji-suggestions" }
            } else { "composer-suggestions" },
            id: &id, role: "listbox", aria_label: if emoji { "커스텀 이모지 추천" } else { "계정 추천" },
            aria_orientation: if emoji { "horizontal" } else { "vertical" },
            style,
            for (index, choice) in choices.iter().enumerate() {
                { let value = choice.value(); let token = token.clone();
                let label = emoji.then(|| value.clone());
                rsx! {
                    li { key: "{value}", id: "{id}-{index}", role: "option", aria_selected: Some(index) == selected,
                        aria_label: label,
                        onpointerdown: move |event| event.prevent_default(),
                        onclick: move |_| on_pick.call((value.clone(), Some(token.clone()))),
                        match choice {
                            Suggestion::Account(account) => rsx! {
                                Avatar { account: account.clone() }
                                span { strong { "{account.display_name}" } small { "@{account.handle()}" } }
                            },
                            Suggestion::Emoji(name) => rsx! {
                                img { class: "emoji-catalog-image", src: "/emoji-icons/{name}", alt: "" }
                                span { class: "emoji-catalog-code", aria_hidden: true, ":{name}:" }
                            },
                        }
                    }
                }}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestions_replace_complete_token_at_utf16_caret() {
        let at = completion_at("😀 @test@server.example 뒤", 9).unwrap();
        assert_eq!(at.query, "test@");
        assert_eq!(at.range, 3..23);
        let emoji = completion_at("😀 :smile: 뒤", 6).unwrap();
        assert_eq!(emoji.query, "sm");
        assert_eq!(emoji.range, 3..10);
        assert_eq!(completion_at(":first::se", 10).unwrap().query, "se");
        assert_eq!(completion_at("한글 @read suffix", 8).unwrap().range, 3..8);
        assert_eq!(completion_at("@read 뒤", 5).unwrap().range, 0..5);
        let host = completion_at("@u@[::1]:8181", 12).unwrap();
        assert_eq!(host.query, "u@[::1]:818");
        assert_eq!(host.range, 0..13);
        assert!(completion_at("name@example", 12).is_none());
        assert!(completion_at("https://site", 12).is_none());
    }
}
