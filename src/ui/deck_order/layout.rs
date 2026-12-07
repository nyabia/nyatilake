use crate::{
    models::deck::{DeckCell, DeckHeight, DeckKind, DeckLayout, DeckWidth},
    ui::{
        i18n::Message,
        note_navigation::{Column, NotePlacement, Workspace},
    },
};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    pub(super) const ALL: [Self; 4] = [Self::Up, Self::Down, Self::Left, Self::Right];

    pub(super) fn label(self) -> String {
        match self {
            Self::Up => Message::DeckUp,
            Self::Down => Message::DeckDown,
            Self::Left => Message::DeckLeft,
            Self::Right => Message::DeckRight,
        }
        .text()
    }
}

#[derive(Clone)]
pub(super) struct CellEdit {
    pub kind: Option<DeckKind>,
    pub width: Option<DeckWidth>,
    pub height: Option<DeckHeight>,
}

impl CellEdit {
    pub(super) fn has_changes(&self) -> bool {
        self.kind.is_some() || self.width.is_some() || self.height.is_some()
    }
}

#[derive(Clone)]
pub(super) enum DeckChange {
    Edit {
        id: String,
        edit: CellEdit,
    },
    Insert {
        anchor: String,
        direction: Direction,
        id: String,
    },
    Move {
        id: String,
        direction: Direction,
    },
    Remove {
        id: String,
    },
    Start {
        id: String,
    },
}

fn position(layout: &DeckLayout, id: &str) -> Option<(usize, usize)> {
    layout.stacks.iter().enumerate().find_map(|(stack, cells)| {
        cells
            .iter()
            .position(|cell| cell.id == id)
            .map(|row| (stack, row))
    })
}

pub(super) fn cells(layout: &DeckLayout) -> impl Iterator<Item = &DeckCell> {
    layout.stacks.iter().flatten()
}

pub(super) fn cell<'a>(layout: &'a DeckLayout, id: &str) -> Option<&'a DeckCell> {
    let (stack, row) = position(layout, id)?;
    Some(&layout.stacks[stack][row])
}

pub(super) fn column_for(kind: &DeckKind) -> Option<Column> {
    Some(match kind {
        DeckKind::Home => Column::Home,
        DeckKind::Local => Column::Local,
        DeckKind::Social => Column::Social,
        DeckKind::Global => Column::Global,
        DeckKind::Notifications => Column::Notifications,
        DeckKind::Empty | DeckKind::Widgets { .. } => return None,
    })
}

pub(super) fn note_cell<'a>(
    layout: &'a DeckLayout,
    place: Option<&NotePlacement>,
) -> Option<&'a DeckCell> {
    if let Some(place) = place {
        if let Some(id) = &place.deck_cell {
            return cell(layout, id).filter(|cell| column_for(&cell.kind) == Some(place.column));
        }
        if place.from == Workspace::Timeline {
            return cells(layout).find(|cell| column_for(&cell.kind) == Some(place.column));
        }
    }
    cells(layout)
        .find(|cell| column_for(&cell.kind).is_some_and(|column| column != Column::Notifications))
}

pub(super) fn can_move(
    layout: &DeckLayout,
    stack: usize,
    row: usize,
    direction: Direction,
) -> bool {
    let height = layout.stacks[stack].len();
    match direction {
        Direction::Up => row > 0,
        Direction::Down => row + 1 < height,
        Direction::Left => stack > 0 || height > 1,
        Direction::Right => stack + 1 < layout.stacks.len() || height > 1,
    }
}

fn empty(id: &str) -> DeckCell {
    DeckCell {
        id: id.to_owned(),
        kind: DeckKind::Empty,
        width: DeckWidth::Auto,
        height: DeckHeight::Fill,
    }
}

fn insert(
    stacks: &mut Vec<Vec<DeckCell>>,
    anchor: (usize, usize),
    direction: Direction,
    cell: DeckCell,
) {
    let (stack, row) = anchor;
    match direction {
        Direction::Up => stacks[stack].insert(row, cell),
        Direction::Down => stacks[stack].insert(row + 1, cell),
        Direction::Left => stacks.insert(stack, vec![cell]),
        Direction::Right => stacks.insert(stack + 1, vec![cell]),
    }
}

fn relocate(stacks: &mut Vec<Vec<DeckCell>>, stack: usize, row: usize, direction: Direction) {
    match direction {
        Direction::Up => stacks[stack].swap(row, row - 1),
        Direction::Down => stacks[stack].swap(row, row + 1),
        Direction::Left | Direction::Right => {
            let cell = stacks[stack].remove(row);
            if let Some(destination) = match direction {
                Direction::Left => stack.checked_sub(1),
                _ => (stack + 1 < stacks.len()).then_some(stack + 1),
            } {
                let rows = &mut stacks[destination];
                rows.insert(row.min(rows.len()), cell);
                if stacks[stack].is_empty() {
                    stacks.remove(stack);
                }
            } else {
                let edge = if direction == Direction::Right {
                    stack + 1
                } else {
                    stack
                };
                stacks.insert(edge, vec![cell]);
            }
        }
    }
}

impl DeckChange {
    pub(super) fn apply(&self, original: &DeckLayout) -> Option<DeckLayout> {
        let mut layout = original.clone();
        let names = original.widget_names(&Message::DeckWidget.text());
        for cell in layout.stacks.iter_mut().flatten() {
            if let DeckKind::Widgets { name, .. } = &mut cell.kind {
                if name.is_none() {
                    *name = names.get(&cell.id).cloned();
                }
            }
        }
        match self {
            Self::Edit { id, edit } => {
                let (stack, row) = position(original, id)?;
                if let Some(kind) = &edit.kind {
                    let mut kind = kind.clone();
                    if let DeckKind::Widgets { name: None, .. } = &kind {
                        let name = layout.next_widget_name(&Message::DeckWidget.text(), id);
                        if let DeckKind::Widgets { name: slot, .. } = &mut kind {
                            *slot = Some(name);
                        }
                    }
                    layout.stacks[stack][row].kind = kind;
                }
                let cell = &mut layout.stacks[stack][row];
                if let Some(width) = edit.width {
                    cell.width = width;
                }
                if let Some(height) = edit.height {
                    cell.height = height;
                }
            }
            Self::Insert {
                anchor,
                direction,
                id,
            } => {
                let anchor = position(original, anchor)?;
                if cells(original).count() >= DeckLayout::MAX_CELLS || cell(original, id).is_some()
                {
                    return None;
                }
                insert(&mut layout.stacks, anchor, *direction, empty(id));
            }
            Self::Move { id, direction } => {
                let (stack, row) = position(original, id)?;
                if !can_move(original, stack, row, *direction) {
                    return None;
                }
                relocate(&mut layout.stacks, stack, row, *direction);
            }
            Self::Remove { id } => {
                let (stack, row) = position(original, id)?;
                layout.stacks[stack].remove(row);
                if layout.stacks[stack].is_empty() {
                    layout.stacks.remove(stack);
                }
            }
            Self::Start { id } if original.stacks.is_empty() => {
                layout = DeckLayout {
                    stacks: vec![vec![empty(id)]],
                };
            }
            Self::Start { .. } => return None,
        }
        (layout != *original).then_some(layout)
    }

    pub(super) fn focus_target(&self, layout: &DeckLayout) -> String {
        match self {
            Self::Start { id } | Self::Move { id, .. } | Self::Edit { id, .. } => id.clone(),
            Self::Insert { anchor, .. } => anchor.clone(),
            Self::Remove { .. } => cells(layout)
                .next()
                .map_or_else(String::new, |cell| cell.id.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn insert_at(layout: &DeckLayout, anchor: &str, id: &str, direction: Direction) -> DeckLayout {
        DeckChange::Insert {
            anchor: anchor.into(),
            id: id.into(),
            direction,
        }
        .apply(layout)
        .unwrap()
    }

    fn move_to(layout: &DeckLayout, id: &str, direction: Direction) -> Option<DeckLayout> {
        DeckChange::Move {
            id: id.into(),
            direction,
        }
        .apply(layout)
    }

    fn ids(layout: &DeckLayout) -> Vec<Vec<&str>> {
        layout
            .stacks
            .iter()
            .map(|stack| stack.iter().map(|cell| cell.id.as_str()).collect())
            .collect()
    }

    #[test]
    fn insertions_use_the_anchor_row_or_create_a_new_adjacent_stack() {
        let deck = DeckLayout::default();
        let deck = insert_at(&deck, "local", "top", Direction::Up);
        let deck = insert_at(&deck, "local", "bottom", Direction::Down);
        let deck = insert_at(&deck, "bottom", "between", Direction::Right);
        let deck = insert_at(&deck, "top", "left", Direction::Left);
        assert_eq!(
            ids(&deck),
            [
                vec!["home"],
                vec!["left"],
                vec!["top", "local", "bottom"],
                vec!["between"],
                vec!["social"],
                vec!["notifications"]
            ]
        );
        assert!(matches!(
            cell(&deck, "between").unwrap().kind,
            DeckKind::Empty
        ));
    }

    #[test]
    fn moving_across_stacks_cleans_up_empty_stacks_and_can_split_an_outer_stack() {
        let deck = DeckLayout {
            stacks: vec![vec![empty("a")], vec![empty("b"), empty("c")]],
        };
        assert!(move_to(&deck, "a", Direction::Left).is_none());
        let deck = move_to(&deck, "a", Direction::Right).unwrap();
        let deck = move_to(&deck, "a", Direction::Down).unwrap();
        assert_eq!(ids(&deck), [vec!["b", "a", "c"]]);
        let deck = move_to(&deck, "a", Direction::Right).unwrap();
        let deck = move_to(&deck, "c", Direction::Left).unwrap();
        assert_eq!(ids(&deck), [vec!["c"], vec!["b"], vec!["a"]]);
    }

    #[test]
    fn final_removal_can_be_recovered_without_resurrecting_deleted_content() {
        let deck = DeckLayout {
            stacks: vec![vec![empty("last")]],
        };
        let deleted = DeckChange::Remove { id: "last".into() }
            .apply(&deck)
            .unwrap();
        let add = DeckChange::Start { id: "fresh".into() };
        assert!(deleted.stacks.is_empty());
        assert!(add.apply(&deck).is_none());
        assert_eq!(ids(&add.apply(&deleted).unwrap()), [vec!["fresh"]]);
    }

    #[test]
    fn duplicates_open_exact_origin_and_removed_origin_does_not_pick_another_duplicate() {
        let mut deck = DeckLayout {
            stacks: vec![vec![empty("a"), empty("b")]],
        };
        for cell in &mut deck.stacks[0] {
            cell.kind = DeckKind::Local;
        }
        let place = NotePlacement {
            column: Column::Local,
            deck_cell: Some("b".into()),
            from: Workspace::Timeline,
        };
        assert_eq!(note_cell(&deck, Some(&place)).unwrap().id, "b");
        let removed = DeckChange::Remove { id: "b".into() }.apply(&deck).unwrap();
        assert!(note_cell(&removed, Some(&place)).is_none());
        assert_eq!(note_cell(&removed, None).unwrap().id, "a");
    }

    #[test]
    fn retrying_a_size_patch_keeps_remote_kind_and_unchanged_dimension() {
        let mut latest = DeckLayout::default();
        latest.stacks[0][0].kind = DeckKind::Local;
        latest.stacks[0][0].height = DeckHeight::Fit;
        let change = DeckChange::Edit {
            id: "home".into(),
            edit: CellEdit {
                kind: None,
                width: Some(DeckWidth::Pixels(280)),
                height: None,
            },
        };
        let edited = change.apply(&latest).unwrap();
        let cell = cell(&edited, "home").unwrap();
        assert_eq!(cell.kind, DeckKind::Local);
        assert_eq!(cell.height, DeckHeight::Fit);
        assert_eq!(cell.width, DeckWidth::Pixels(280));
    }

    #[test]
    fn widget_names_survive_rename_removal_and_reuse_gaps() {
        fn change(deck: &DeckLayout, id: &str, name: Option<&str>) -> DeckLayout {
            DeckChange::Edit {
                id: id.into(),
                edit: CellEdit {
                    kind: Some(DeckKind::Widgets {
                        name: name.map(str::to_owned),
                        widgets: vec!["missing:key".into()],
                    }),
                    width: None,
                    height: None,
                },
            }
            .apply(deck)
            .unwrap()
        }
        let deck = DeckLayout {
            stacks: vec![vec![empty("a"), empty("b"), empty("c"), empty("d")]],
        };
        let mut deck = change(&deck, "a", None);
        deck.stacks[0][1].width = DeckWidth::Pixels(300);
        deck.stacks[0][1].height = DeckHeight::Fit;
        let deck = change(&deck, "b", None);
        let deck = change(&deck, "a", Some("개인용"));
        assert_eq!(deck.widget_names("위젯")["b"], "위젯 2");
        let deck = change(&deck, "c", None);
        let deck = change(&deck, "d", None);
        let names = deck.widget_names("위젯");
        assert_eq!(names["a"], "개인용");
        assert_eq!(names["b"], "위젯 2");
        assert_eq!(names["c"], "위젯");
        assert_eq!(names["d"], "위젯 3");
        assert_eq!(cell(&deck, "b").unwrap().width, DeckWidth::Pixels(300));
        assert_eq!(cell(&deck, "b").unwrap().height, DeckHeight::Fit);
        let deck = DeckChange::Remove { id: "c".into() }.apply(&deck).unwrap();
        assert_eq!(deck.widget_names("위젯")["b"], "위젯 2");
        assert_eq!(deck.next_widget_name("위젯", ""), "위젯");
    }

    #[test]
    fn editing_legacy_layout_freezes_other_generated_names() {
        let deck: DeckLayout = serde_json::from_str(
            r#"{"stacks":[[
            {"id":"a","kind":{"widget":"a"},"height":"fill"},
            {"id":"b","kind":{"widget":"b"},"height":"fill"}
        ]]}"#,
        )
        .unwrap();
        let deck = DeckChange::Remove { id: "a".into() }.apply(&deck).unwrap();
        assert_eq!(
            cell(&deck, "b").unwrap().kind,
            DeckKind::Widgets {
                name: Some("위젯 2".into()),
                widgets: vec!["b".into()]
            }
        );
    }
}
