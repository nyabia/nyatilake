#[cfg(all(feature = "web", target_arch = "wasm32"))]
use super::caret::textarea;
use super::caret::use_caret_placement;
use crate::{
    api,
    models::search::MentionSuggestion,
    ui::{
        i18n::Message,
        local_domain,
        shared::{unicode_catalog, SuggestionAvatar, UnicodeEmoji},
    },
};
use dioxus::prelude::*;
use std::rc::Rc;

const LIMIT: usize = 5;
#[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
const MAX_COMPLETION_QUERY_BYTES: usize = 254;
#[cfg(all(feature = "web", target_arch = "wasm32"))]
const MENTION_DEBOUNCE_MS: u32 = 120;

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(any(test, all(feature = "web", target_arch = "wasm32"))),
    allow(
        dead_code,
        reason = "autocomplete tokens originate in the web textarea"
    )
)]
enum CompletionKind {
    Account,
    Emoji,
    Mfm { keep_body: bool },
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Completion {
    kind: CompletionKind,
    query: String,
    range: std::ops::Range<u32>,
}

#[derive(PartialEq)]
pub(super) enum Suggestion {
    Account(Box<MentionSuggestion>),
    Custom(String),
    Unicode {
        emoji: &'static str,
        name: &'static str,
    },
    Mfm(&'static str),
}

impl Completion {
    fn is_emoji(&self) -> bool {
        self.kind == CompletionKind::Emoji
    }

    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    fn insertion<'a>(&self, value: &'a str) -> (&'a str, Option<u32>) {
        let CompletionKind::Mfm { keep_body } = self.kind else {
            return (value, None);
        };
        let header_end = value.len() - " ]".len();
        let caret = self.range.start + header_end as u32 + 1;
        let replacement = if keep_body {
            &value[..header_end]
        } else {
            value
        };
        (replacement, Some(caret))
    }
}

impl Suggestion {
    fn value(&self) -> String {
        match self {
            Self::Account(account) => format!("@{} ", account.handle()),
            Self::Custom(name) => format!(":{name}:"),
            Self::Unicode { emoji, .. } => (*emoji).into(),
            Self::Mfm(header) => format!("$[{header} ]"),
        }
    }
}

#[derive(PartialEq)]
pub(super) struct SuggestionMenu {
    token: Completion,
    choices: Vec<Suggestion>,
}

type Menu = Option<Rc<SuggestionMenu>>;

#[derive(Clone, Copy)]
pub(super) struct SuggestionResults {
    mentions: Resource<Menu>,
    local: Memo<Menu>,
    preload: Signal<bool>,
}

impl SuggestionResults {
    pub(super) fn preload(mut self) {
        if !*self.preload.peek() {
            self.preload.set(true);
        }
    }
}

pub(super) enum SuggestionPick {
    AtCaret(String),
    FromMenu {
        menu: Rc<SuggestionMenu>,
        index: usize,
    },
}

impl SuggestionPick {
    pub(super) fn insert(self, editor: &MountedData) -> Option<String> {
        match self {
            Self::AtCaret(value) => insert(editor, &value, None),
            Self::FromMenu { menu, index } => {
                insert(editor, &menu.choices[index].value(), Some(&menu.token))
            }
        }
    }
}

type PickSuggestion = EventHandler<SuggestionPick>;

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

    let name_char = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-');
    let account_char = |ch: char| name_char(ch) || matches!(ch, '@' | ':' | '[' | ']');
    let shortcode_char = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '+');
    let emoji_char = |ch: char| ch.is_alphanumeric() || shortcode_char(ch);
    let function_char = |ch: char| ch.is_ascii_alphanumeric();

    let before = &text[..cursor];
    let rest = &text[cursor..];
    let account_start = before.trim_end_matches(account_char).len();
    let account_candidate = before[account_start..].trim_start_matches('[');
    let emoji_start = before.trim_end_matches(emoji_char).len();
    let function_start = before.trim_end_matches(function_char).len();

    let (kind, start, end) = if let Some(prefix) = before[..function_start].strip_suffix("$[") {
        let tail = rest.trim_start_matches(function_char);
        // Replacing the name could make existing arguments invalid.
        if tail.starts_with('.') {
            return None;
        }
        let closing = if tail.starts_with(" ]") {
            2
        } else {
            usize::from(tail.starts_with(']'))
        };
        let keep_body = closing == 0 && mfm_body_ahead(tail)?;
        (
            CompletionKind::Mfm { keep_body },
            prefix.len(),
            text.len() - tail.len() + closing,
        )
    } else if account_candidate.strip_prefix('@').is_some_and(|handle| {
        let (user, host) = handle.split_once('@').unwrap_or((handle, ""));
        user.chars().all(name_char) && mention_host_tail(host).is_empty()
    }) {
        let start = cursor - account_candidate.len();
        let tail = &text[start + 1..];
        let rest_of_name = tail.trim_start_matches(name_char);
        let rest_of_handle = if let Some(host) = rest_of_name.strip_prefix('@') {
            mention_host_tail(host)
        } else {
            rest_of_name
        };
        let end = text.len() - rest_of_handle.len();
        let end = text[..end].trim_end_matches('.').len().max(cursor);
        (CompletionKind::Account, start, end)
    } else {
        let marker = emoji_start
            .checked_sub(1)
            .filter(|&start| before.as_bytes()[start] == b':')?;
        let suffix = rest.len()
            - if before[marker + 1..].is_ascii() {
                rest.trim_start_matches(shortcode_char).len()
            } else {
                rest.trim_start_matches(emoji_char).len()
            };
        let closing = usize::from(rest[suffix..].starts_with(':'));
        (CompletionKind::Emoji, marker, cursor + suffix + closing)
    };

    let mfm = matches!(kind, CompletionKind::Mfm { .. });
    let marker_len = if mfm { 2 } else { 1 };
    let query = &text[start + marker_len..cursor];
    if query.len() > MAX_COMPLETION_QUERY_BYTES || (query.is_empty() && !mfm) {
        return None;
    }
    Some(Completion {
        kind,
        query: query.to_string(),
        range: text[..start].encode_utf16().count() as u32
            ..text[..end].encode_utf16().count() as u32,
    })
}

#[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
fn mfm_body_ahead(tail: &str) -> Option<bool> {
    if !tail.contains(']') {
        return Some(false);
    }
    let body = tail.strip_prefix(' ')?;
    let mut nested = 0;
    for (index, byte) in body.bytes().enumerate() {
        match byte {
            b'[' => nested += 1,
            b']' if nested == 0 => return Some(true),
            b']' => nested -= 1,
            // Brackets in opaque regions don't determine the function boundary.
            b'`' => return None,
            b'<' if body[index..].starts_with("<plain>") => return None,
            _ => {}
        }
    }
    None
}

#[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
fn mention_host_tail(host: &str) -> &str {
    let after_host = if let Some(ip) = host.strip_prefix('[') {
        let rest =
            ip.trim_start_matches(|ch: char| ch.is_ascii_hexdigit() || matches!(ch, ':' | '.'));
        rest.strip_prefix(']').unwrap_or(rest)
    } else {
        host.trim_start_matches(|ch: char| {
            ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.')
        })
    };
    if let Some(port) = after_host
        .strip_prefix(':')
        .filter(|port| port.as_bytes().first().is_some_and(u8::is_ascii_digit))
    {
        return port.trim_start_matches(|ch: char| ch.is_ascii_digit());
    }
    after_host
}

pub(super) fn current_completion(_editor: &MountedData) -> Option<Completion> {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        let editor = textarea(_editor)?;
        if !editor.matches(":focus").ok()? {
            return None;
        }
        let start = editor.selection_start().ok()??;
        let end = editor.selection_end().ok()??;
        if start == end {
            return completion_at(&editor.value(), start);
        }
    }
    None
}

fn insert(_editor: &MountedData, _value: &str, _token: Option<&Completion>) -> Option<String> {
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

        let merge_space = _token.is_some_and(|token| token.kind == CompletionKind::Account)
            && editor
                .value()
                .encode_utf16()
                .nth(end as usize)
                .and_then(|unit| char::from_u32(unit.into()))
                .is_some_and(char::is_whitespace);
        let value = if merge_space {
            _value.trim_end()
        } else {
            _value
        };
        let (value, caret) = _token.map_or((value, None), |token| token.insertion(value));

        editor
            .set_range_text_with_start_and_end_and_mode(value, start, end, "end")
            .ok()?;
        if let Some(caret) = caret {
            let _ = editor.set_selection_range(caret, caret);
        }
        let _ = editor.focus();
        Some(editor.value())
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    None
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct LocalEmoji {
    folded: String,
    name: String,
}

// Take a catalog snapshot on mount, not on each query. An ordered index makes
// a custom lookup O(log n + LIMIT), regardless of the server's catalog size.
async fn load_local_catalog() -> Vec<LocalEmoji> {
    let mut index = Vec::new();
    let mut after = None;
    while let Ok(page) = api::emojis::local_emojis(after, None).await {
        index.extend(page.names.into_iter().map(|name| LocalEmoji {
            folded: name.to_ascii_lowercase(),
            name,
        }));
        if page.next_cursor.is_none() {
            break;
        }
        after = page.next_cursor;
    }
    index.sort_unstable();
    index
}

// Within an annotation, match complete terms first and term prefixes second.
// A shortcode like `thumbs_up` also matches the catalog phrase `thumbs up`.
fn keyword_rank(annotations: &str, query: &str) -> u8 {
    let mut rank = 0;
    for (i, _) in annotations.match_indices(query) {
        if i == 0 || annotations.as_bytes()[i - 1] == b' ' {
            if annotations
                .as_bytes()
                .get(i + query.len())
                .is_none_or(|c| matches!(c, b' ' | b':'))
            {
                return 2;
            }
            rank = 1;
        }
    }
    rank
}

fn unicode_choices(query: &str) -> Vec<&'static UnicodeEmoji> {
    let phrase = query
        .contains(['_', '-'])
        .then(|| query.replace(['_', '-'], " "));
    let phrase = phrase.as_deref().filter(|phrase| !phrase.starts_with(' '));
    let mut choices = Vec::with_capacity(LIMIT);
    let mut exact = 0;
    for entry in unicode_catalog() {
        let annotations = entry.annotations();
        let rank = keyword_rank(annotations, query)
            .max(phrase.map_or(0, |phrase| keyword_rank(annotations, phrase)));
        if rank == 2 {
            if choices.len() == LIMIT {
                choices.pop();
            }
            choices.insert(exact, entry);
            exact += 1;
            if exact == LIMIT {
                break;
            }
        } else if rank == 1 && choices.len() < LIMIT {
            choices.push(entry);
        }
    }
    choices
}

fn emoji_choices(query: &str, local: &[LocalEmoji]) -> Vec<Suggestion> {
    let query = query.to_lowercase();
    let start = local.partition_point(|entry| entry.folded.as_str() < query.as_str());
    let mut custom = local[start..]
        .iter()
        .take_while(|entry| entry.folded.starts_with(&query));
    let mut unicode = unicode_choices(&query).into_iter();
    let mut choices = Vec::with_capacity(LIMIT);

    // Stable within each source, custom first on collision, with remaining
    // slots available to either source when the other runs out.
    while choices.len() < LIMIT {
        let local = custom.next();
        let standard = unicode.next();
        if local.is_none() && standard.is_none() {
            break;
        }
        if let Some(local) = local {
            choices.push(Suggestion::Custom(local.name.clone()));
        }
        if let Some(entry) = standard.filter(|_| choices.len() < LIMIT) {
            choices.push(Suggestion::Unicode {
                emoji: &entry.emoji,
                name: &entry.name,
            });
        }
    }
    choices
}

fn mfm_choices(query: &str) -> Vec<Suggestion> {
    nyatilake_mfm::FUNCTION_HEADERS
        .iter()
        .copied()
        .filter(|header| header.starts_with(query))
        .take(LIMIT)
        .map(Suggestion::Mfm)
        .collect()
}

async fn fetch_mentions(token: Completion) -> Menu {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    gloo_timers::future::TimeoutFuture::new(MENTION_DEBOUNCE_MS).await;
    let choices = api::search::suggest_mention_accounts(token.query.clone())
        .await
        .ok()?
        .into_iter()
        .map(|account| Suggestion::Account(Box::new(account)))
        .collect::<Vec<_>>();
    (!choices.is_empty()).then(|| Rc::new(SuggestionMenu { token, choices }))
}

pub(super) fn use_completion_suggestions(
    completion: Signal<Option<Completion>>,
    mut selected: Signal<Option<usize>>,
) -> SuggestionResults {
    let preload = use_signal(|| false);
    let emoji_catalog = use_resource(move || {
        let load = preload();
        async move {
            if !load {
                return Vec::new();
            }
            let index = load_local_catalog().await;
            if completion.peek().as_ref().is_some_and(Completion::is_emoji) {
                selected.set(None);
            }
            index
        }
    });
    let mention = use_memo(move || {
        completion
            .read()
            .as_ref()
            .filter(|token| token.kind == CompletionKind::Account)
            .cloned()
    });
    let mentions = use_resource(move || {
        let token = mention();
        async move { fetch_mentions(token?).await }
    });
    let local = use_memo(move || {
        let current = completion.read();
        let token = current.as_ref()?;
        let choices = match token.kind {
            CompletionKind::Account => return None,
            CompletionKind::Emoji => {
                let catalog = emoji_catalog.read();
                emoji_choices(&token.query, catalog.as_deref().unwrap_or_default())
            }
            CompletionKind::Mfm { .. } => mfm_choices(&token.query),
        };
        (!choices.is_empty()).then(|| {
            Rc::new(SuggestionMenu {
                token: token.clone(),
                choices,
            })
        })
    });
    SuggestionResults {
        mentions,
        local,
        preload,
    }
}

pub(super) fn current_suggestions(
    completion: Signal<Option<Completion>>,
    suggestions: SuggestionResults,
) -> Menu {
    let current = completion.read();
    let token = current.as_ref()?;
    let menu = match token.kind {
        CompletionKind::Account => suggestions.mentions.read().as_ref()?.clone(),
        CompletionKind::Emoji | CompletionKind::Mfm { .. } => (suggestions.local)(),
    };
    menu.filter(|menu| menu.token == *token)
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
    menu: Option<&SuggestionMenu>,
    selected: Signal<Option<usize>>,
) -> Option<String> {
    let menu = menu?;
    selected()
        .filter(|&index| index < menu.choices.len())
        .map(|index| format!("{id}-{index}"))
}

pub(super) fn use_suggestion_keys(
    editor: Signal<Option<Rc<MountedData>>>,
    completion: Signal<Option<Completion>>,
    suggestions: SuggestionResults,
    selected: Signal<Option<usize>>,
    pick: PickSuggestion,
) {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        let mut listener = use_signal(|| None::<SuggestionKeys>);
        use_effect(move || {
            let editor = editor.read();
            listener.set(editor.as_deref().and_then(|editor| {
                SuggestionKeys::bind(textarea(editor)?, completion, suggestions, selected, pick)
            }));
        });
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    let _ = (editor, completion, suggestions, selected, pick);
}

// Listen on the textarea itself: the dialog's Tab trap and document Escape
// listener run before delegated Dioxus keyboard handlers.
#[cfg(all(feature = "web", target_arch = "wasm32"))]
struct SuggestionKeys {
    editor: web_sys::HtmlTextAreaElement,
    callback: web_sys::wasm_bindgen::closure::Closure<dyn FnMut(web_sys::KeyboardEvent)>,
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
impl SuggestionKeys {
    fn bind(
        editor: &web_sys::HtmlTextAreaElement,
        completion: Signal<Option<Completion>>,
        suggestions: SuggestionResults,
        mut selected: Signal<Option<usize>>,
        pick: PickSuggestion,
    ) -> Option<Self> {
        use web_sys::wasm_bindgen::{closure::Closure, JsCast};

        let field = editor.clone();
        let callback = Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(
            move |event: web_sys::KeyboardEvent| {
                let key = event.key();
                if event.is_composing() || event.key_code() == 229 {
                    if matches!(key.as_str(), "Escape" | "Tab") {
                        event.stop_propagation();
                    }
                    return;
                }
                if key == "Escape" && completion.peek().is_some() {
                    event.prevent_default();
                    event.stop_propagation();
                    suggestion_dismiss(completion, selected);
                    return;
                }
                if event.ctrl_key() || event.meta_key() || event.alt_key() || event.shift_key() {
                    return;
                }
                if !matches!(
                    key.as_str(),
                    "ArrowDown" | "ArrowUp" | "ArrowLeft" | "ArrowRight" | "Enter" | "Tab"
                ) || !field
                    .next_element_sibling()
                    .is_some_and(|list| list.has_attribute("data-caret-visible"))
                {
                    return;
                }

                let Some(menu) = current_suggestions(completion, suggestions) else {
                    return;
                };
                let SuggestionMenu { token, choices } = menu.as_ref();
                let current = (*selected.peek()).filter(|&index| index < choices.len());
                let last = choices.len() - 1;
                let forward = || Some(current.map_or(0, |index| (index + 1) % choices.len()));
                let backward =
                    || Some(current.map_or(last, |index| (index + last) % choices.len()));
                match key.as_str() {
                    "ArrowDown" => selected.set(forward()),
                    "ArrowUp" => selected.set(backward()),
                    "ArrowRight" if token.is_emoji() => selected.set(forward()),
                    "ArrowLeft" if token.is_emoji() => selected.set(backward()),
                    "Enter" | "Tab" => pick.call(SuggestionPick::FromMenu {
                        menu,
                        index: current.unwrap_or_default(),
                    }),
                    _ => return,
                }
                event.prevent_default();
                event.stop_propagation();
            },
        );
        editor
            .add_event_listener_with_callback("keydown", callback.as_ref().unchecked_ref())
            .ok()?;
        Some(Self {
            editor: editor.clone(),
            callback,
        })
    }
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
impl Drop for SuggestionKeys {
    fn drop(&mut self) {
        use web_sys::wasm_bindgen::JsCast;
        let _ = self
            .editor
            .remove_event_listener_with_callback("keydown", self.callback.as_ref().unchecked_ref());
    }
}

#[component]
pub(super) fn SuggestionList(
    id: String,
    menu: Rc<SuggestionMenu>,
    #[props(!optional)] selected: Option<usize>,
    on_pick: PickSuggestion,
) -> Element {
    let SuggestionMenu { token, choices } = menu.as_ref();
    let emoji = token.is_emoji();
    let local_host = if token.kind == CompletionKind::Account {
        local_domain()
    } else {
        String::new()
    };
    let list_label = match token.kind {
        CompletionKind::Account => "계정 추천".into(),
        CompletionKind::Emoji => "이모지 추천".into(),
        CompletionKind::Mfm { .. } => Message::ComposerMfmSuggestions.text(),
    };
    let place = use_caret_placement(id.clone());
    let unicode_label = Message::EmojiUnicode.text();
    let custom_label = Message::EmojiCustom.text();
    rsx! {
        ul {
            class: match token.kind {
                CompletionKind::Account => "composer-suggestions composer-account-suggestions",
                CompletionKind::Emoji => "composer-suggestions composer-emoji-suggestions",
                CompletionKind::Mfm { .. } => "composer-suggestions",
            },
            id: &id, role: "listbox", aria_label: list_label,
            aria_orientation: if emoji { "horizontal" } else { "vertical" },
            onmounted: place,
            for (index, choice) in choices.iter().enumerate() {
                { let value = choice.value(); let menu = Rc::clone(&menu);
                let label = match choice {
                    Suggestion::Custom(_) => Some(format!("{value} · {custom_label}")),
                    Suggestion::Unicode { emoji, name } => Some(format!("{emoji} · {name} · {unicode_label}")),
                    Suggestion::Account(_) | Suggestion::Mfm(_) => None,
                };
                rsx! {
                    li { key: "{value}", id: "{id}-{index}", role: "option", aria_selected: Some(index) == selected,
                        aria_label: label,
                        onpointerdown: move |event| event.prevent_default(),
                        onclick: move |_| on_pick.call(SuggestionPick::FromMenu { menu: Rc::clone(&menu), index }),
                        match choice {
                            Suggestion::Account(account) => rsx! {
                                SuggestionAvatar { subject: account.avatar.clone() }
                                span { class: "composer-suggestion-account-label",
                                    strong { "{account.display_name}" }
                                    small {
                                        if let Some(host) = account.avatar.host.as_deref().or_else(|| (!local_host.is_empty()).then_some(local_host.as_str())) {
                                            "@{account.username}@{host}"
                                        } else {
                                            "@{account.username}"
                                        }
                                    }
                                }
                            },
                            Suggestion::Custom(name) => rsx! {
                                img { class: "emoji-catalog-image", src: "/emoji-icons/{name}", alt: "" }
                                span { class: "emoji-catalog-code", aria_hidden: true, ":{name}:" }
                            },
                            Suggestion::Unicode { emoji, name } => rsx! {
                                span { class: "composer-unicode-suggestion", aria_hidden: true, "{emoji}" }
                                span { class: "emoji-catalog-code", aria_hidden: true, "{name}" }
                            },
                            Suggestion::Mfm(header) => rsx! { code { "$[{header}]" } },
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
        let before_host = completion_at("@u@[::1]:8181 뒤", 2).unwrap();
        assert_eq!(before_host.range, 0..13);
        let after_account = completion_at("@u@example.com:smile:", 5).unwrap();
        assert_eq!(after_account.range, 0..14);
        let emoji = completion_at("😀 :thumbs_up뒤", 10).unwrap();
        assert_eq!(emoji.range, 3..13);
        let host = completion_at("@u@[::1]:8181", 12).unwrap();
        assert_eq!(host.query, "u@[::1]:818");
        assert_eq!(host.range, 0..13);
        assert!(completion_at("name@example", 12).is_none());
        assert!(completion_at("https://site", 12).is_none());
    }

    #[test]
    fn mfm_completion_filters_supported_names_from_typed_prefix() {
        let open = completion_at("$[", 2).unwrap();
        assert!(!mfm_choices(&open.query).is_empty());
        let token = completion_at("$[sp", 4).unwrap();
        let values: Vec<_> = mfm_choices(&token.query)
            .iter()
            .map(Suggestion::value)
            .collect();
        assert_eq!(values, ["$[spin ]", "$[sparkle ]"]);
        assert!(mfm_choices("search").is_empty());
        assert!(completion_at("$[fg.", 5).is_none());
        assert!(completion_at("$[spin.speed", 12).is_none());
        assert!(completion_at("$[spin 본문", 9).is_none());
    }

    #[test]
    fn mfm_pick_replaces_partial_header_and_leaves_caret_inside_after_unicode() {
        let source = "한글 😀 $[spar]뒤";
        let token = completion_at(source, 10).unwrap();
        let value = mfm_choices(&token.query)
            .into_iter()
            .find(|choice| matches!(choice, Suggestion::Mfm("sparkle")))
            .unwrap()
            .value();
        let (editor, caret) = apply_mfm_pick(source, &token, &value);
        assert_eq!(editor, "한글 😀 $[sparkle ]뒤");
        assert_eq!(caret, 16);

        let source = "한글 😀 $[spa 뒤";
        let token = completion_at(source, 11).unwrap();
        let (editor, caret) = apply_mfm_pick(source, &token, &value);
        assert_eq!(editor, "한글 😀 $[sparkle ] 뒤");
        assert_eq!(caret, 16);
    }

    #[test]
    fn mfm_pick_in_existing_header_keeps_nested_body_and_surrounding_text() {
        let source = "한글 😀 $[spin 앞 $[tada 안] 뒤] 끝";
        let token = completion_at(source, 10).unwrap();
        let value = Suggestion::Mfm("sparkle").value();
        let (editor, caret) = apply_mfm_pick(source, &token, &value);
        assert_eq!(editor, "한글 😀 $[sparkle 앞 $[tada 안] 뒤] 끝");
        assert_eq!(caret, 16);

        assert!(completion_at("한글 😀 $[spin.speed=2s 본문] 끝", 10).is_none());
        assert!(completion_at("한글 😀 $[spin 앞 $[tada 안] 끝", 10).is_none());
    }

    fn apply_mfm_pick(source: &str, token: &Completion, value: &str) -> (String, u32) {
        let (replacement, caret) = token.insertion(value);
        let mut editor: Vec<_> = source.encode_utf16().collect();
        editor.splice(
            token.range.start as usize..token.range.end as usize,
            replacement.encode_utf16(),
        );
        (String::from_utf16(&editor).unwrap(), caret.unwrap())
    }

    #[test]
    fn suggested_mfm_headers_render_when_given_a_body() {
        for header in nyatilake_mfm::FUNCTION_HEADERS {
            let document = nyatilake_mfm::parse(&format!("$[{header} 본문]"));
            assert!(
                matches!(
                    document.nodes.as_slice(),
                    [nyatilake_mfm::Node::Function { .. }]
                ),
                "{header}"
            );
        }
    }

    #[test]
    fn colliding_shortcodes_keep_distinct_insertions() {
        let local = [LocalEmoji {
            folded: "grinning_face".into(),
            name: "Grinning_Face".into(),
        }];
        let choices = emoji_choices("GRINNING_FACE", &local);
        assert_eq!(choices[0].value(), ":Grinning_Face:");
        assert_eq!(choices[1].value(), "😀");
        assert!(!emoji_choices("smile", &[]).iter().any(|choice| {
            matches!(
                choice,
                Suggestion::Unicode {
                    emoji: "☠️", ..
                }
            )
        }));
    }
}
