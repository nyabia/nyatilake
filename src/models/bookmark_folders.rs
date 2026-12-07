use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BookmarkFolder {
    pub id: String,
    pub name: String,
    pub contains_note: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BookmarkEdit {
    Create {
        name: String,
        note_id: Option<String>,
    },
    Delete {
        folder_id: String,
    },
    Membership {
        folder_id: String,
        note_id: String,
        included: bool,
    },
    Save {
        note_id: String,
        bookmarked: bool,
    },
    Undo {
        token: String,
    },
}
