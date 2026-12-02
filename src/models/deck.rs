use serde::{Deserialize, Deserializer, Serialize, Serializer};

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
    #[serde(default)]
    pub width: DeckWidth,
    pub height: DeckHeight,
}

/// Wire form of a deck column width: `null` is auto, an integer is a pixel
/// width, and `"fill"` shares the track's leftover space with other fill cells.
/// Older clients decode `width` as `Option<u16>`, so they reject `"fill"`;
/// auto and pixel cells keep their exact previous encoding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeckWidth {
    #[default]
    Auto,
    Fill,
    Pixels(u16),
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum WireWidth {
    Pixels(u16),
    Fill(FillMarker),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum FillMarker {
    Fill,
}

impl Serialize for DeckWidth {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Auto => Option::<WireWidth>::None.serialize(serializer),
            Self::Fill => WireWidth::Fill(FillMarker::Fill).serialize(serializer),
            Self::Pixels(px) => WireWidth::Pixels(*px).serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for DeckWidth {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match Option::<WireWidth>::deserialize(deserializer)? {
            None => Self::Auto,
            Some(WireWidth::Pixels(px)) => Self::Pixels(px),
            Some(WireWidth::Fill(FillMarker::Fill)) => Self::Fill,
        })
    }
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
            .map(|(id, kind)| vec![DeckCell { id: id.into(), kind, width: DeckWidth::Auto, height: DeckHeight::Fill }])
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
                && !matches!(cell.width, DeckWidth::Pixels(px) if !Self::WIDTH.contains(&px))
                && !matches!(cell.height, DeckHeight::Pixels(px) if !Self::HEIGHT.contains(&px))
                && !matches!(&cell.kind, DeckKind::Widget(key) if key.is_empty() || key.len() > 384 || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-:/".contains(&b)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(value: &str) -> DeckCell {
        serde_json::from_str(value).unwrap()
    }

    #[test]
    fn stored_widths_decode_legacy_null_pixels_and_fill() {
        assert_eq!(cell(r#"{"id":"a","kind":"home","width":null,"height":"fill"}"#).width, DeckWidth::Auto);
        assert_eq!(cell(r#"{"id":"a","kind":"home","width":420,"height":"fill"}"#).width, DeckWidth::Pixels(420));
        assert_eq!(cell(r#"{"id":"a","kind":"home","width":"fill","height":"fill"}"#).width, DeckWidth::Fill);
        assert_eq!(cell(r#"{"id":"a","kind":"home","height":"fill"}"#).width, DeckWidth::Auto);
    }

    #[test]
    fn width_round_trips_without_changing_legacy_encodings() {
        let auto = DeckWidth::Auto;
        assert_eq!(serde_json::to_string(&auto).unwrap(), "null");
        let pixels = DeckWidth::Pixels(420);
        assert_eq!(serde_json::to_string(&pixels).unwrap(), "420");
        let fill = DeckWidth::Fill;
        assert_eq!(serde_json::to_string(&fill).unwrap(), "\"fill\"");
        assert_eq!(serde_json::from_str::<DeckWidth>("\"fill\"").unwrap(), DeckWidth::Fill);
        assert!(serde_json::from_str::<DeckWidth>("\"wide\"").is_err());
        assert!(serde_json::from_str::<DeckWidth>("-1").is_err());
        assert!(serde_json::from_str::<DeckWidth>("70000").is_err());
    }

    #[test]
    fn validation_accepts_fill_and_still_bounds_pixel_widths() {
        let mut layout = DeckLayout::default();
        layout.stacks[0][0].width = DeckWidth::Fill;
        assert!(layout.valid());
        layout.stacks[0][0].width = DeckWidth::Pixels(DeckLayout::WIDTH.start() - 1);
        assert!(!layout.valid());
        layout.stacks[0][0].width = DeckWidth::Pixels(*DeckLayout::WIDTH.end());
        assert!(layout.valid());
    }
}
