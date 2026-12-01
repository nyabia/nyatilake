use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeckLayout {
    pub stacks: Vec<Vec<DeckCell>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeckCell {
    pub id: String,
    pub kind: DeckKind,
    pub width: Option<u16>,
    pub height: DeckHeight,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeckKind {
    Empty,
    Home,
    Local,
    Social,
    Notifications,
    Widget(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeckHeight {
    Fill,
    Fit,
    Pixels(u16),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedDeck {
    pub revision: i64,
    pub layout: DeckLayout,
}

impl Default for DeckLayout {
    fn default() -> Self {
        use DeckKind::{Home, Local, Notifications, Social};
        let stacks = [("home", Home), ("local", Local), ("social", Social), ("notifications", Notifications)]
            .into_iter()
            .map(|(id, kind)| vec![DeckCell { id: id.into(), kind, width: None, height: DeckHeight::Fill }])
            .collect();
        Self { stacks }
    }
}

impl DeckLayout {
    pub const MAX_CELLS: usize = 32;
    pub const WIDTH: std::ops::RangeInclusive<u16> = 180..=1600;
    pub const HEIGHT: std::ops::RangeInclusive<u16> = 80..=2000;

    #[cfg(feature = "server")]
    pub(crate) fn valid(&self) -> bool {
        if self.stacks.len() > Self::MAX_CELLS || self.stacks.iter().any(Vec::is_empty) {
            return false;
        }
        let mut ids = std::collections::HashSet::new();
        self.stacks.iter().flatten().all(|cell| {
            ids.len() < Self::MAX_CELLS && !cell.id.is_empty() && cell.id.len() <= 64
                && cell.id.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                && ids.insert(cell.id.as_str())
                && cell.width.is_none_or(|px| Self::WIDTH.contains(&px))
                && !matches!(cell.height, DeckHeight::Pixels(px) if !Self::HEIGHT.contains(&px))
                && !matches!(&cell.kind, DeckKind::Widget(key) if key.is_empty() || key.len() > 384 || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-:/".contains(&b)))
        })
    }
}
