mod controls;
mod layout;
mod scroll;
mod sync;

use self::{controls::Gear, layout::*, sync::{SyncNotice, use_deck_sync}};
use super::{
    AppState,
    composer::publishing::TransferStatus,
    deck_widgets::WidgetView,
    i18n::{Message, deck_cell_label, deck_gear_label, deck_open_feed},
    note_navigation::{Column, NotePlacement},
    pages::{ColumnIcon, TimelineFeed, TimelineNote},
    shared::{Loading, MobileColumns},
};
use crate::{api, extensions::DeckWidget, models::{DeckCell, DeckHeight, DeckKind, DeckLayout}};
use dioxus::prelude::*;
use lucide_dioxus::{ArrowLeft, LayoutGrid, Plus};
use std::{borrow::Cow, cell::RefCell, cmp::Reverse, rc::Rc};

#[derive(Clone)]
pub(super) struct Viewer {
    state: AppState,
    revision: u64,
    account: Rc<str>,
}

impl PartialEq for Viewer {
    fn eq(&self, other: &Self) -> bool {
        self.revision == other.revision && self.account == other.account
    }
}

impl Viewer {
    pub(super) fn new(state: AppState, revision: u64, account: &str) -> Self {
        Self { state, revision, account: Rc::from(account) }
    }

    fn current(&self) -> bool {
        *self.state.viewer_revision.peek() == self.revision
            && self.state.account.peek().as_ref().is_some_and(|account| account.id.as_str() == self.account.as_ref())
    }
}

#[derive(Clone, PartialEq)]
enum Widgets {
    Loading,
    Failed,
    Ready { items: Rc<Vec<DeckWidget>> },
}

impl Widgets {
    fn find(&self, key: &str) -> Option<&DeckWidget> {
        match self {
            Self::Ready { items } => items.iter().find(|widget| widget.id == key),
            _ => None,
        }
    }
}

fn use_widgets(viewer: Viewer, shown: bool) -> (Widgets, Callback<()>) {
    let extensions = viewer.state.extension_revision;
    let interactive = viewer.state.interactive;
    let mut retry = use_signal(|| 0_u64);
    let mut started = use_signal(|| None);
    let mut result = use_signal(|| None);

    use_effect(use_reactive((&shown,), move |(shown,)| {
        if !shown || !interactive() || !viewer.current() {
            return;
        }
        let request = (extensions(), retry());
        if *started.peek() == Some(request) {
            return;
        }
        started.set(Some(request));
        let viewer = viewer.clone();
        spawn(async move {
            let widgets = api::deck_widgets().await;
            if viewer.current() && (*extensions.peek(), *retry.peek()) == request {
                let widgets = match widgets {
                    Ok(items) => Widgets::Ready { items: Rc::new(items) },
                    Err(_) => Widgets::Failed,
                };
                result.set(Some((request, widgets)));
            }
        });
    }));
    let request = (extensions(), retry());
    let widgets = result.read().as_ref().filter(|(key, _)| *key == request)
        .map_or(Widgets::Loading, |(_, widgets)| widgets.clone());
    (widgets, use_callback(move |_| retry += 1))
}

fn kind_key(kind: &DeckKind) -> Cow<'static, str> {
    match kind {
        DeckKind::Widget(id) => Cow::Owned(format!("widget:{id}")),
        DeckKind::Empty => Cow::Borrowed("empty"),
        _ => Cow::Borrowed(column_for(kind).expect("built-in feed").key()),
    }
}

fn kind_label<'a>(kind: &DeckKind, widgets: &'a Widgets) -> Cow<'a, str> {
    match kind {
        DeckKind::Widget(key) => widgets.find(key).map_or_else(
            || Cow::Owned(Message::DeckWidget.text()), |widget| Cow::Borrowed(widget.label.as_str()),
        ),
        DeckKind::Empty => Cow::Owned(Message::DeckEmpty.text()),
        _ => Cow::Borrowed(column_for(kind).expect("built-in feed").label()),
    }
}

#[derive(Default)]
struct StackKeys {
    next: usize,
    previous: Vec<(usize, Vec<String>)>,
}

impl StackKeys {
    fn update(&mut self, layout: &DeckLayout) -> Vec<usize> {
        let mut overlap = Vec::new();
        for (old, (key, ids)) in self.previous.iter().enumerate() {
            for (new, stack) in layout.stacks.iter().enumerate() {
                let matched = stack.iter().filter(|cell| ids.contains(&cell.id)).count();
                if matched > 0 { overlap.push((Reverse(matched), old, new, *key)); }
            }
        }
        overlap.sort_unstable();
        let mut taken = vec![false; self.previous.len()];
        let mut keys = vec![None; layout.stacks.len()];
        for (_, old, new, key) in overlap {
            if !taken[old] && keys[new].is_none() {
                taken[old] = true;
                keys[new] = Some(key);
            }
        }
        self.previous = layout.stacks.iter().zip(keys).map(|(stack, key)| {
            let key = key.unwrap_or_else(|| { self.next += 1; self.next });
            (key, stack.iter().map(|cell| cell.id.clone()).collect())
        }).collect();
        self.previous.iter().map(|(key, _)| *key).collect()
    }
}

#[component]
pub(super) fn DeckWorkspace(viewer: Viewer, note_id: Option<String>, placement: Option<NotePlacement>, shown: bool) -> Element {
    let sync = use_deck_sync(viewer.clone(), shown);
    let mut picked = use_signal(|| None::<String>);
    let mut temporary = use_signal(|| None::<Column>);
    let mut jump = use_signal(|| None::<String>);
    let submit_viewer = viewer.clone();
    let on_change = use_callback(move |change: DeckChange| sync.submit(submit_viewer.clone(), change));
    let select = use_callback(move |id: String| {
        if picked.peek().as_ref() != Some(&id) { picked.set(Some(id)); }
    });
    let select_and_jump = use_callback(move |id: String| {
        temporary.set(None);
        select.call(id.clone());
        jump.set(Some(id));
    });
    let mount_track = scroll::use_scroll_watch(select);

    let key_map = use_hook(|| Rc::new(RefCell::new(StackKeys::default())));
    let stack_keys = use_memo(move || sync.saved.read().as_ref().map_or_else(Vec::new, |saved| key_map.borrow_mut().update(&saved.layout)));
    let keys = stack_keys.read();
    let receipt = sync.saved.read();
    let layout = receipt.as_ref().map(|receipt| &receipt.layout);
    let note_target = note_id.as_ref().and_then(|_| note_cell(layout?, placement.as_ref())).map(|cell| cell.id.clone());
    let detail = note_id.is_some();
    let loaded = layout.is_some() || sync.failed_to_load();
    let fallback_note = detail && loaded && note_target.is_none();
    let fallback_feed = (!detail).then(|| temporary()).flatten();
    let track_shown = shown && !fallback_note && fallback_feed.is_none();
    let has_cards = layout.is_some_and(|layout| !layout.stacks.is_empty());
    let (widgets, retry_widgets) = use_widgets(viewer.clone(), track_shown && has_cards);
    let can_add = layout.is_some_and(|layout| cells(layout).count() < DeckLayout::MAX_CELLS);
    let stacks = layout.into_iter().flat_map(|layout| layout.stacks.iter()).zip(keys.iter())
        .scan(1, |number, (stack, key)| {
            let first = *number;
            *number += stack.len();
            Some((stack, key, first))
        });
    let active = layout.and_then(|layout| {
        picked.read().as_deref().and_then(|id| cell(layout, id)).or_else(|| cells(layout).next())
    });
    let active_id = active.map(|cell| cell.id.as_str());
    let active_column = fallback_feed.or_else(|| active.and_then(|cell| column_for(&cell.kind)));
    let editable = sync.editable();
    let mut mobile = use_context::<MobileColumns>();

    use_effect(use_reactive((&shown, &detail, &loaded), move |(shown, detail, loaded)| {
        if !shown || detail || !loaded { return; }
        let Some(column) = (mobile.requested)() else { return; };
        let saved = sync.saved.peek();
        let match_id = saved.as_ref().and_then(|saved| cells(&saved.layout).find(|cell| column_for(&cell.kind) == Some(column))).map(|cell| cell.id.clone());
        mobile.requested.set(None);
        temporary.set(match_id.is_none().then_some(column));
        if let Some(id) = match_id { select_and_jump.call(id); }
    }));
    use_effect(use_reactive((&shown, &detail, &active_column), move |(shown, detail, column)| {
        if shown && !detail && *mobile.current.peek() != column { mobile.current.set(column); }
    }));
    use_effect(use_reactive((&track_shown, &note_target), move |(shown, note_target)| {
        if shown {
            if let Some(id) = note_target.or_else(|| picked.peek().clone()) { select_and_jump.call(id); }
        }
    }));
    use_effect(move || {
        if let Some(id) = jump() {
            jump.set(None);
            scroll::jump(id, false);
        }
    });
    let mut move_focus = sync.focus;
    use_effect(move || {
        if let Some(id) = move_focus() {
            move_focus.set(None);
            if !id.is_empty() { select.call(id.clone()); }
            scroll::jump(id, true);
        }
    });

    let shortcuts = shown && !detail && (viewer.state.interactive)();
    rsx! {
        div { class: "workspace deck-mode", hidden: !shown,
            SyncNotice { sync, viewer }
            if track_shown && !has_cards { TimelineTransferStatus {} }
            if shown && !fallback_note {
                if let Some(layout) = layout {
                    nav { class: "feed-tabs deck-tabs", aria_label: Message::DeckTabs.text(),
                        for (index, cell) in cells(layout).enumerate() {
                            {
                                let id = cell.id.clone();
                                let label = kind_label(&cell.kind, &widgets);
                                let tab_label = deck_cell_label(&label, index + 1);
                                let selected = track_shown && active_id == Some(id.as_str());
                                rsx! {
                                    button { key: "{id}", id: "deck-tab-{id}", r#type: "button", class: if selected { "selected" } else { "" },
                                        title: tab_label.clone(), aria_label: tab_label, aria_pressed: selected,
                                        onclick: move |_| select_and_jump.call(id.clone()),
                                        KindIcon { kind: cell.kind.clone() } span { "{label}" }
                                    }
                                }
                            }
                        }
                        if !detail {
                            for column in [Column::Home, Column::Local, Column::Social] {
                                if !cells(layout).any(|cell| column_for(&cell.kind) == Some(column)) {
                                    {
                                        let label = deck_open_feed(column.label());
                                        let selected = fallback_feed == Some(column);
                                        rsx! {
                                            button { key: "temporary-{column.key()}", r#type: "button", class: if selected { "selected" } else { "" },
                                                title: label.clone(), aria_label: label, aria_pressed: selected,
                                                onclick: move |_| temporary.set(Some(column)),
                                                ColumnIcon { column } span { "{column.label()}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if track_shown && !has_cards {
                        div { class: "deck-empty-layout", "data-timeline-shortcuts": shortcuts.then_some(""),
                            p { {Message::DeckEmptyLayout.text()} }
                            button { id: "deck-start", r#type: "button", class: "button button-primary", disabled: !editable,
                                onclick: move |_| on_change.call(DeckChange::Start { id: uuid::Uuid::new_v4().to_string() }),
                                Plus {} {Message::DeckStart.text()}
                            }
                        }
                    }
                } else if !sync.failed_to_load() {
                    Loading { label: Message::DeckLoading.text() }
                }
            }
            div { id: "deck-track", class: "feed-columns deck-track", hidden: !track_shown || !has_cards,
                "data-timeline-shortcuts": (shortcuts && track_shown && has_cards).then_some(""),
                "data-track-selection": (track_shown && !detail).then_some(""),
                "data-shortcut-key": active_id, onmounted: mount_track,
                if let Some(layout) = layout {
                    for (stack_index, (stack, key, first_number)) in stacks.enumerate() {
                        div { key: "{key}", class: "deck-stack",
                            for (row, cell) in stack.iter().enumerate() {
                                {
                                    let expanded = note_target.as_deref() == Some(cell.id.as_str());
                                    rsx! {
                                        DeckCard { key: "{cell.id}", cell: cell.clone(), number: first_number + row, widgets: widgets.clone(),
                                            editable, can_add,
                                            directions: Direction::ALL.map(|direction| can_move(layout, stack_index, row, direction)),
                                            show_transfer: track_shown && active_id == Some(cell.id.as_str()),
                                            shown: track_shown, note_id: if expanded { note_id.clone() } else { None },
                                            placement: if expanded { placement.clone() } else { None },
                                            select, on_change, retry_widgets,
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if shown && fallback_note {
                if let Some(id) = note_id {
                    div { class: "deck-fallback",
                        TimelineTransferStatus {}
                        TimelineNote { id, column: placement.as_ref().map_or(Column::Home, |place| place.column), placement }
                    }
                }
            }
            if shown {
                if let Some(column) = fallback_feed {
                    div { class: "deck-fallback",
                        header { class: "deck-cell-heading",
                            h2 { ColumnIcon { column } "{column.label()}" }
                            button { r#type: "button", class: "button button-small", onclick: move |_| temporary.set(None),
                                ArrowLeft {} {Message::DeckReturn.text()}
                            }
                        }
                        TimelineTransferStatus {}
                        div { class: "feed-columns", "data-timeline-shortcuts": shortcuts.then_some(""), "data-shortcut-key": column.key(),
                            div { key: "{column.key()}", class: "feed-slot", "data-shortcut-key": column.key(),
                                TimelineFeed { column, active: true, shown: true }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn TimelineTransferStatus() -> Element {
    rsx! { div { class: "timeline-transfer-status", TransferStatus {} } }
}

#[component]
fn KindIcon(kind: DeckKind) -> Element {
    match column_for(&kind) {
        Some(column) => rsx! { ColumnIcon { column } },
        None if kind == DeckKind::Empty => rsx! { LayoutGrid {} },
        None => rsx! { LayoutGrid {} },
    }
}

#[component]
fn DeckCard(
    cell: DeckCell,
    number: usize,
    widgets: Widgets,
    editable: bool,
    can_add: bool,
    directions: [bool; 4],
    shown: bool,
    show_transfer: bool,
    note_id: Option<String>,
    placement: Option<NotePlacement>,
    select: Callback<String>,
    on_change: EventHandler<DeckChange>,
    retry_widgets: EventHandler<()>,
) -> Element {
    let rendering_key = kind_key(&cell.kind);
    let label = kind_label(&cell.kind, &widgets);
    let column = column_for(&cell.kind);
    let mut style = String::new();
    if let Some(width) = cell.width { style = format!("--deck-cell-width:{width}px;"); }
    let height = match cell.height {
        DeckHeight::Fill => "deck-fill",
        DeckHeight::Fit => "deck-fit",
        DeckHeight::Pixels(height) => {
            use std::fmt::Write;
            let _ = write!(style, "--deck-cell-height:{height}px;");
            "deck-fixed"
        }
    };
    let opened = note_id.is_some();
    let pointer_id = cell.id.clone();
    let focus_id = cell.id.clone();
    rsx! {
        section { id: "deck-cell-{cell.id}", class: "feed-slot deck-cell {height}", style, "data-shortcut-key": "{cell.id}",
            onpointerdown: move |_| select.call(pointer_id.clone()), onfocusin: move |_| select.call(focus_id.clone()),
            header { class: "deck-cell-heading",
                h2 { KindIcon { kind: cell.kind.clone() } span { "{label}" } }
                Gear { cell: cell.clone(), label: deck_gear_label(deck_cell_label(&label, number)), widgets: widgets.clone(), editable, can_add, directions, on_change, retry_widgets }
            }
            if show_transfer { TimelineTransferStatus {} }
            div { class: "deck-cell-body",
                if let Some(column) = column {
                    TimelineFeed { key: "{rendering_key}", column, active: shown, shown: shown && !opened, deck_cell: Some(cell.id.clone()) }
                } else if let DeckKind::Widget(key) = &cell.kind {
                    if let Some(widget) = widgets.find(key) {
                        if shown { WidgetView { key: "{widget.id}-{widget.digest}", widget: widget.clone() } }
                    } else {
                        p { class: "deck-cell-placeholder", match widgets {
                            Widgets::Loading => Message::DeckWidgetLoading.text(),
                            Widgets::Failed => Message::DeckWidgetLoadError.text(),
                            Widgets::Ready { .. } => Message::DeckWidgetUnavailable.text(),
                        } }
                    }
                } else {
                    p { class: "deck-cell-placeholder", {Message::DeckEmptyCell.text()} }
                }
                if let Some(id) = note_id {
                    TimelineNote { id, column: column.unwrap_or_default(), placement }
                }
            }
        }
    }
}
