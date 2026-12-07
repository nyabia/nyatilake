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

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeckKind {
    Empty,
    Home,
    Local,
    Social,
    Global,
    Notifications,
    Widgets {
        name: Option<String>,
        widgets: Vec<String>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum WireKind {
    Empty,
    Home,
    Local,
    Social,
    Global,
    Notifications,
    Widget(String),
    Widgets {
        name: Option<String>,
        widgets: Vec<String>,
    },
}

impl<'de> Deserialize<'de> for DeckKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match WireKind::deserialize(deserializer)? {
            WireKind::Empty => Self::Empty,
            WireKind::Home => Self::Home,
            WireKind::Local => Self::Local,
            WireKind::Social => Self::Social,
            WireKind::Global => Self::Global,
            WireKind::Notifications => Self::Notifications,
            WireKind::Widget(key) => Self::Widgets {
                name: None,
                widgets: vec![key],
            },
            WireKind::Widgets { name, widgets } => Self::Widgets { name, widgets },
        })
    }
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
        let stacks = [
            ("home", Home),
            ("local", Local),
            ("social", Social),
            ("notifications", Notifications),
        ]
        .into_iter()
        .map(|(id, kind)| {
            vec![DeckCell {
                id: id.into(),
                kind,
                width: DeckWidth::Auto,
                height: DeckHeight::Fill,
            }]
        })
        .collect();
        Self { stacks }
    }
}

impl DeckLayout {
    pub const MAX_CELLS: usize = 32;
    pub const MAX_WIDGETS: usize = 8;
    pub const MAX_WIDGET_NAME: usize = 64;
    pub const WIDTH: std::ops::RangeInclusive<u16> = 180..=1600;
    pub const HEIGHT: std::ops::RangeInclusive<u16> = 80..=2000;

    pub fn widget_names(&self, base: &str) -> std::collections::BTreeMap<String, String> {
        let cells = || self.stacks.iter().flatten();
        let mut used: std::collections::HashSet<String> = cells()
            .filter_map(|cell| match &cell.kind {
                DeckKind::Widgets {
                    name: Some(name), ..
                } => Some(name.clone()),
                _ => None,
            })
            .collect();
        let mut next = 1;
        cells()
            .filter_map(|cell| {
                let DeckKind::Widgets { name, .. } = &cell.kind else {
                    return None;
                };
                let resolved = if let Some(name) = name {
                    name.clone()
                } else {
                    loop {
                        let candidate = if next == 1 {
                            base.to_owned()
                        } else {
                            format!("{base} {next}")
                        };
                        next += 1;
                        if used.insert(candidate.clone()) {
                            break candidate;
                        }
                    }
                };
                Some((cell.id.clone(), resolved))
            })
            .collect()
    }

    pub fn next_widget_name(&self, base: &str, excluded_id: &str) -> String {
        let names = self.widget_names(base);
        let mut number = 1;
        loop {
            let candidate = if number == 1 {
                base.to_owned()
            } else {
                format!("{base} {number}")
            };
            if !names
                .iter()
                .any(|(id, name)| id != excluded_id && name == &candidate)
            {
                return candidate;
            }
            number += 1;
        }
    }

    pub fn widget_name_taken(&self, name: &str, excluded_id: &str) -> bool {
        self.widget_names("위젯")
            .iter()
            .any(|(id, existing)| id != excluded_id && existing == name)
    }

    #[cfg(feature = "server")]
    pub(crate) fn valid(&self) -> bool {
        if self.stacks.len() > Self::MAX_CELLS || self.stacks.iter().any(Vec::is_empty) {
            return false;
        }
        let mut ids = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        self.stacks.iter().flatten().all(|cell| {
            ids.len() < Self::MAX_CELLS
                && !cell.id.is_empty()
                && cell.id.len() <= 64
                && cell
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                && ids.insert(cell.id.as_str())
                && !matches!(cell.width, DeckWidth::Pixels(px) if !Self::WIDTH.contains(&px))
                && !matches!(cell.height, DeckHeight::Pixels(px) if !Self::HEIGHT.contains(&px))
                && match &cell.kind {
                    DeckKind::Widgets { name, widgets } => {
                        let valid_name = name.as_ref().is_none_or(|name| {
                            !name.is_empty()
                                && name.trim() == name
                                && name.chars().count() <= Self::MAX_WIDGET_NAME
                                && !name.contains('\0')
                                && names.insert(name.as_str())
                        });
                        let mut keys = std::collections::HashSet::new();
                        valid_name
                            && widgets.len() <= Self::MAX_WIDGETS
                            && widgets.iter().all(|key| {
                                !key.is_empty()
                                    && key.len() <= 384
                                    && key
                                        .bytes()
                                        .all(|b| b.is_ascii_alphanumeric() || b"._-:/".contains(&b))
                                    && keys.insert(key.as_str())
                            })
                    }
                    _ => true,
                }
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
        assert_eq!(
            cell(r#"{"id":"a","kind":"home","width":null,"height":"fill"}"#).width,
            DeckWidth::Auto
        );
        assert_eq!(
            cell(r#"{"id":"a","kind":"home","width":420,"height":"fill"}"#).width,
            DeckWidth::Pixels(420)
        );
        assert_eq!(
            cell(r#"{"id":"a","kind":"home","width":"fill","height":"fill"}"#).width,
            DeckWidth::Fill
        );
        assert_eq!(
            cell(r#"{"id":"a","kind":"home","height":"fill"}"#).width,
            DeckWidth::Auto
        );
    }

    #[test]
    fn width_round_trips_without_changing_legacy_encodings() {
        let auto = DeckWidth::Auto;
        assert_eq!(serde_json::to_string(&auto).unwrap(), "null");
        let pixels = DeckWidth::Pixels(420);
        assert_eq!(serde_json::to_string(&pixels).unwrap(), "420");
        let fill = DeckWidth::Fill;
        assert_eq!(serde_json::to_string(&fill).unwrap(), "\"fill\"");
        assert_eq!(
            serde_json::from_str::<DeckWidth>("\"fill\"").unwrap(),
            DeckWidth::Fill
        );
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
    #[test]
    fn mixed_legacy_and_new_layout_encodes_canonically() {
        let json = r#"{"stacks":[[{"id":"a","kind":{"widget":"ext:missing"},"width":420,"height":"fit"},{"id":"b","kind":{"widgets":{"name":"개인용","widgets":["one","two"]}},"width":"fill","height":"fill"}],[{"id":"c","kind":"home","height":{"pixels":200}},{"id":"d","kind":"global","height":"fill"}]]}"#;
        let layout: DeckLayout = serde_json::from_str(json).unwrap();
        assert_eq!(
            layout.stacks[0][0].kind,
            DeckKind::Widgets {
                name: None,
                widgets: vec!["ext:missing".into()]
            }
        );
        let encoded = serde_json::to_value(&layout).unwrap();
        assert_eq!(
            encoded["stacks"][0][0]["kind"],
            serde_json::json!({"widgets":{"name":null,"widgets":["ext:missing"]}})
        );
        assert_eq!(encoded["stacks"][0][0]["width"], 420);
        assert_eq!(
            encoded["stacks"][0][1]["kind"]["widgets"]["widgets"],
            serde_json::json!(["one", "two"])
        );
        assert_eq!(layout.stacks[1][1].kind, DeckKind::Global);
        assert_eq!(encoded["stacks"][1][1]["kind"], "global");
        assert_eq!(
            serde_json::from_value::<DeckLayout>(encoded).unwrap(),
            layout
        );
    }

    #[test]
    fn names_reserve_explicit_values_and_reuse_gaps() {
        let layout: DeckLayout = serde_json::from_str(
            r#"{"stacks":[[
            {"id":"a","kind":{"widget":"a"},"height":"fill"},
            {"id":"b","kind":{"widgets":{"name":"위젯 2","widgets":[]}},"height":"fill"},
            {"id":"c","kind":{"widget":"c"},"height":"fill"}
        ]]}"#,
        )
        .unwrap();
        let names = layout.widget_names("위젯");
        assert_eq!(names["a"], "위젯");
        assert_eq!(names["b"], "위젯 2");
        assert_eq!(names["c"], "위젯 3");
        assert!(layout.widget_name_taken("위젯 2", "a"));
        assert!(!layout.widget_name_taken("위젯 2", "b"));
        assert_eq!(layout.next_widget_name("위젯", "a"), "위젯");
    }

    #[cfg(feature = "server")]
    #[test]
    fn validation_checks_names_and_ordered_widget_keys() {
        let mut layout = DeckLayout::default();
        layout.stacks[0][0].kind = DeckKind::Widgets {
            name: Some("개인용".into()),
            widgets: vec!["missing:key".into(), "other".into()],
        };
        assert!(layout.valid());
        layout.stacks[1][0].kind = DeckKind::Widgets {
            name: Some("개인용".into()),
            widgets: vec![],
        };
        assert!(!layout.valid());
        for bad in ["", " 공백", "공백 ", "\0", &"가".repeat(65)] {
            layout.stacks[1][0].kind = DeckKind::Widgets {
                name: Some(bad.into()),
                widgets: vec![],
            };
            assert!(!layout.valid());
        }
        layout.stacks[1][0].kind = DeckKind::Widgets {
            name: None,
            widgets: vec!["a".into(), "a".into()],
        };
        assert!(!layout.valid());
        layout.stacks[1][0].kind = DeckKind::Widgets {
            name: None,
            widgets: (0..9).map(|i| i.to_string()).collect(),
        };
        assert!(!layout.valid());
        layout.stacks[1][0].kind = DeckKind::Widgets {
            name: None,
            widgets: vec!["bad key".into()],
        };
        assert!(!layout.valid());
    }
}
