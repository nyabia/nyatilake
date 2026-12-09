use super::{
    account::{Account, AvatarSubject},
    note::Note,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchKind {
    #[default]
    Accounts,
    Notes,
}

pub(crate) const MAX_SEARCH_TERM_CHARS: usize = 100;
pub(crate) const NOTE_SEARCH_URL_LIMIT: usize = 2048;
#[cfg(feature = "server")]
pub(crate) const MENTION_SUGGESTION_LIMIT: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MentionSuggestion {
    pub username: String,
    pub display_name: String,
    pub avatar: AvatarSubject,
}

impl MentionSuggestion {
    pub fn handle(&self) -> String {
        match &self.avatar.host {
            Some(host) => format!("{}@{host}", self.username),
            None => self.username.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResults {
    pub accounts: Vec<Account>,
    pub notes: Vec<Note>,
    pub next_cursor: Option<String>,
}
