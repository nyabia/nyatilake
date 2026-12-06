use super::{account::Account, note::Note};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchKind {
    #[default]
    Accounts,
    Notes,
}

pub(crate) const NOTE_SEARCH_URL_LIMIT: usize = 2048;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResults {
    pub accounts: Vec<Account>,
    pub notes: Vec<Note>,
    pub next_cursor: Option<String>,
}
